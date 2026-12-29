use super::{Emulator, SharedTerm, events::Title};
use crate::terminal::{program_status, shell_state};
use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{
        TermMode,
        cell::{Cell, Flags, Hyperlink},
        color,
    },
    vte::ansi,
};
use guild_session::{server::screen::*, transport::WriteGrant};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    mem::size_of,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

pub struct RenderSource {
    term: SharedTerm,
    shell: Arc<Mutex<shell_state::ShellState>>,
    revision: Arc<AtomicU64>,
    title: Title,
}

impl Emulator {
    pub fn answer_query(
        &self,
        query: &super::Reply,
        cell_pixels: Option<[u16; 2]>,
        colours: &[[u8; 3]],
    ) -> Option<String> {
        let colour = if matches!(query, super::Reply::Scheme) {
            let &[r, g, b] = colours.get(257)?;
            ansi::Rgb { r, g, b }
        } else if let super::Reply::Colour(index, _) = query {
            let term = self.term.lock().unwrap();
            term.colors()[*index].or_else(|| {
                let &[r, g, b] = colours.get(*index)?;
                Some(ansi::Rgb { r, g, b })
            })?
        } else {
            ansi::Rgb { r: 0, g: 0, b: 0 }
        };
        let area = cell_pixels
            .map(|[width, height]| super::super::reply::text_area(self.size(), (width, height)));
        super::super::reply::answer(query, |_| colour, area)
    }

    pub fn surface_epoch(&self) -> u64 {
        self.shell_state.lock().unwrap().surface_epoch
    }

    pub fn grant_screen(&self, epoch: u64, grant: Arc<WriteGrant>) -> bool {
        let mut shell = self.shell_state.lock().unwrap();
        if shell.surface_epoch != epoch || !grant.is_active() {
            return false;
        }
        if let Some(previous) = shell.input_grant.replace(grant.clone()) {
            previous.revoke();
        }
        self.events.scope_effects(grant);
        true
    }

    pub fn screen_effects(&self, grant: &Arc<WriteGrant>) -> Vec<Effect> {
        self.events.take_effects(grant)
    }

    pub fn render_source(&self) -> RenderSource {
        RenderSource {
            term: self.term.clone(),
            shell: self.shell_state.clone(),
            revision: self.search_revision.clone(),
            title: self.events.title_source(),
        }
    }

    #[cfg(test)]
    pub fn render_cut(&self) -> Screen {
        self.render_source().cut(None, || false).unwrap()
    }
}

enum CapturedRow {
    Retained(Arc<Row>),
    Cells(i64, Vec<Cell>, Vec<shell_state::Span>),
}

impl RenderSource {
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn cut(&self, previous: Option<&Screen>, cancelled: impl Fn() -> bool) -> Option<Screen> {
        self.cut_with_budget(previous, cancelled, ScreenBudget::shared())
    }

    #[expect(
        clippy::mutable_key_type,
        reason = "Link identity excludes its allocation charge"
    )]
    fn cut_with_budget(
        &self,
        previous: Option<&Screen>,
        cancelled: impl Fn() -> bool,
        budget: &ScreenBudget,
    ) -> Option<Screen> {
        let mut workspace = budget.reserve(0).ok()?;
        let (header, rows, commands) = {
            // Keep the parser's grid → shell state order. Clone raw cells here;
            // run formation and encoding must not hold either guard.
            let term = self.term.lock().unwrap();
            let shell = self.shell.lock().unwrap();
            if cancelled() {
                return None;
            }
            let grid = term.grid();
            workspace
                .grow(
                    shell.command_count()
                        * (size_of::<shell_state::Command>() + 8 * size_of::<CommandMark>()),
                )
                .ok()?;
            let first_row = grid.topmost_line().0;
            let cursor = term.cursor_style();
            let mode = *term.mode();
            let header = Header {
                revision: self.revision(),
                epoch: shell.surface_epoch,
                geometry: [grid.columns() as u16, grid.screen_lines() as u16],
                first_row: shell.origin + i64::from(first_row),
                viewport_row: shell.origin,
                cursor: Cursor {
                    position: position(grid.cursor.point, shell.origin),
                    shape: shape(cursor.shape),
                    visible: mode.contains(TermMode::SHOW_CURSOR),
                    blinking: cursor.blinking,
                },
                modes: modes(mode),
                title: self.title.get(),
                cwd: shell.cwd().and_then(|p| p.to_str()).map(str::to_owned),
                integrated: shell.integrated,
                palette: (0..color::COUNT)
                    .filter_map(|n| term.colors()[n].map(|value| (n as u16, rgb(value))))
                    .collect(),
                reports: shell.status_records().all().map(report).collect(),
            };
            let previous = previous.filter(|screen| screen.header.epoch == header.epoch);
            let count = (grid.screen_lines() as i32 - first_row) as usize;
            workspace.grow(count * size_of::<CapturedRow>()).ok()?;
            let mut rows = Vec::with_capacity(count);
            for line in first_row..grid.screen_lines() as i32 {
                if cancelled() {
                    return None;
                }
                let key = shell.origin + i64::from(line);
                // Overwriting a wide glyph in the viewport can clear padding one row above it.
                let retained = previous
                    .filter(|screen| key < screen.header.viewport_row - 1)
                    .and_then(|screen| screen.rows.get((key - screen.header.first_row) as usize));
                rows.push(match retained {
                    Some(row) => CapturedRow::Retained(row.clone()),
                    None => {
                        let spans = shell.locations_in(line);
                        workspace
                            .grow(grid.columns() * size_of::<Cell>() + std::mem::size_of_val(spans))
                            .ok()?;
                        CapturedRow::Cells(
                            key,
                            grid[Line(line)][..Column(grid.columns())].to_vec(),
                            spans.to_vec(),
                        )
                    }
                });
            }
            (header, rows, shell.commands())
        };
        let mut by_row: BTreeMap<i64, Vec<CommandMark>> = BTreeMap::new();
        let at = |point| position(point, header.viewport_row);
        for command in commands {
            let prompt = at(command.prompt);
            by_row.entry(prompt.0).or_default().push(CommandMark {
                prompt,
                input: command.input.map(at),
                output: command.output.map(at),
                end: command.end.map(at),
                status: command.status,
            });
        }
        let mut memory = budget
            .reserve(
                size_of::<Screen>() + header.retained_bytes() + rows.len() * size_of::<Arc<Row>>(),
            )
            .ok()?;
        let mut rendered = Vec::with_capacity(rows.len());
        let mut links = HashMap::new();
        let mut retained_links = HashSet::new();
        for captured in rows {
            if cancelled() {
                return None;
            }
            rendered.push(match captured {
                CapturedRow::Retained(mut retained) => {
                    memory.grow(retained.retained_bytes()).ok()?;
                    for link in retained.runs.iter().filter_map(|run| run.link.as_ref()) {
                        if !retained_links.contains(link) {
                            memory.grow(link.retained_bytes()).ok()?;
                            retained_links.insert(link.clone());
                        }
                    }
                    let commands = by_row.remove(&retained.line).unwrap_or_default();
                    if retained.commands != commands {
                        memory
                            .grow(commands.capacity() * size_of::<CommandMark>())
                            .ok()?;
                        Arc::make_mut(&mut retained).commands = commands;
                    }
                    retained
                }
                CapturedRow::Cells(line, cells, spans) => {
                    let captured_bytes = cells.len() * size_of::<Cell>()
                        + spans.len() * size_of::<shell_state::Span>();
                    let rendered = row(
                        line,
                        cells,
                        spans,
                        by_row.remove(&line).unwrap_or_default(),
                        &mut memory,
                        &mut links,
                        &mut retained_links,
                    )
                    .ok()?;
                    workspace.release(captured_bytes);
                    Arc::new(rendered)
                }
            });
        }
        Some(Screen::charged(header, rendered, memory))
    }
}

#[expect(
    clippy::mutable_key_type,
    reason = "Link identity excludes its allocation charge"
)]
fn row(
    line: i64,
    cells: Vec<Cell>,
    spans: Vec<shell_state::Span>,
    commands: Vec<CommandMark>,
    memory: &mut ScreenMemory,
    links: &mut HashMap<Hyperlink, Arc<Link>>,
    retained_links: &mut HashSet<Arc<Link>>,
) -> Result<Row, Resync> {
    memory.grow(
        size_of::<Row>()
            + 4 * size_of::<Arc<Row>>()
            + cells.len() * size_of::<Glyph>()
            + commands.capacity() * size_of::<CommandMark>()
            + spans.len() * size_of::<Location>(),
    )?;
    let wrapped = cells
        .last()
        .is_some_and(|cell| cell.flags.contains(Flags::WRAPLINE));
    let mut runs = Vec::new();
    let mut locations = Vec::with_capacity(spans.len());
    // Preserve text and cell widths even when metadata cannot fit in a recovery row.
    let mut string_bytes = MAX_ITEM_BYTES / 2;
    for group in cells.chunk_by(|a, b| style(a) == style(b) && a.hyperlink() == b.hyperlink()) {
        let link = if let Some(link) = group[0].hyperlink()
            && take_wire_string(&mut string_bytes, link.id().len() + link.uri().len())
        {
            if let Some(shared) = links.get(&link) {
                Some(shared.clone())
            } else {
                memory.grow(
                    size_of::<Link>()
                        + link.id().len()
                        + link.uri().len()
                        + 8 * size_of::<Arc<Link>>(),
                )?;
                let value = Link::new(link.id().into(), link.uri().into());
                let value = if let Some(shared) = retained_links.get(&value) {
                    shared.clone()
                } else {
                    let shared = Arc::new(value);
                    retained_links.insert(shared.clone());
                    shared
                };
                links.insert(link, value.clone());
                Some(value)
            }
        } else {
            None
        };
        if runs.len() == runs.capacity() {
            let additional = runs.len().max(1);
            memory.grow(additional * size_of::<Run>())?;
            runs.try_reserve_exact(additional).map_err(|_| Resync)?;
        }
        let mut glyphs = Vec::with_capacity(group.len());
        for cell in group {
            let combining = cell.zerowidth().unwrap_or_default();
            let combining = &combining[..combining.len().min(MAX_COMBINING)];
            memory.grow(std::mem::size_of_val(combining))?;
            glyphs.push(Glyph {
                base: cell.c,
                combining: combining.to_vec(),
                width: width(cell.flags),
            });
        }
        runs.push(Run {
            style: style(&group[0]),
            link,
            cells: glyphs,
        });
    }
    for span in spans {
        if let Some(cwd) = span.cwd.as_deref().and_then(|path| path.to_str())
            && take_wire_string(&mut string_bytes, cwd.len())
        {
            memory.grow(cwd.len())?;
            locations.push(Location {
                start: span.start as u16,
                end: span.end as u16,
                cwd: cwd.into(),
            });
        }
    }
    Ok(Row::new(line, wrapped, runs, locations, commands))
}

fn take_wire_string(remaining: &mut usize, bytes: usize) -> bool {
    let Some(rest) = remaining.checked_sub(bytes.saturating_mul(6)) else {
        return false;
    };
    *remaining = rest;
    true
}

fn position(value: Point, origin: i64) -> Position {
    (origin + i64::from(value.line.0), value.column.0 as u16)
}

fn shape(value: ansi::CursorShape) -> CursorShape {
    match value {
        ansi::CursorShape::Block => CursorShape::Block,
        ansi::CursorShape::Underline => CursorShape::Underline,
        ansi::CursorShape::Beam => CursorShape::Beam,
        ansi::CursorShape::HollowBlock => CursorShape::HollowBlock,
        ansi::CursorShape::Hidden => CursorShape::Hidden,
    }
}

fn modes(mode: TermMode) -> Modes {
    let has = |flag| mode.contains(flag);
    Modes {
        alternate_screen: has(TermMode::ALT_SCREEN),
        application_cursor: has(TermMode::APP_CURSOR),
        application_keypad: has(TermMode::APP_KEYPAD),
        bracketed_paste: has(TermMode::BRACKETED_PASTE),
        focus_reporting: has(TermMode::FOCUS_IN_OUT),
        alternate_scroll: has(TermMode::ALTERNATE_SCROLL),
        mouse: if has(TermMode::MOUSE_MOTION) {
            Mouse::Motion
        } else if has(TermMode::MOUSE_DRAG) {
            Mouse::Drag
        } else if has(TermMode::MOUSE_REPORT_CLICK) {
            Mouse::Click
        } else {
            Mouse::Off
        },
        mouse_encoding: if has(TermMode::SGR_MOUSE) {
            MouseEncoding::Sgr
        } else if has(TermMode::UTF8_MOUSE) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Normal
        },
        keyboard: Keyboard {
            disambiguate_escape: has(TermMode::DISAMBIGUATE_ESC_CODES),
            event_types: has(TermMode::REPORT_EVENT_TYPES),
            alternate_keys: has(TermMode::REPORT_ALTERNATE_KEYS),
            all_keys_as_escape: has(TermMode::REPORT_ALL_KEYS_AS_ESC),
            associated_text: has(TermMode::REPORT_ASSOCIATED_TEXT),
        },
    }
}

fn width(flags: Flags) -> Width {
    if flags.contains(Flags::WIDE_CHAR) {
        Width::Wide
    } else if flags.contains(Flags::WIDE_CHAR_SPACER) {
        Width::Continuation
    } else if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
        Width::WrapPadding
    } else {
        Width::Single
    }
}

fn style(cell: &Cell) -> Style {
    let has = |flag| cell.flags.contains(flag);
    let underline = [
        (Flags::UNDERLINE, Underline::Single),
        (Flags::DOUBLE_UNDERLINE, Underline::Double),
        (Flags::UNDERCURL, Underline::Curly),
        (Flags::DOTTED_UNDERLINE, Underline::Dotted),
        (Flags::DASHED_UNDERLINE, Underline::Dashed),
    ]
    .into_iter()
    .find_map(|(flag, kind)| has(flag).then_some(kind))
    .unwrap_or(Underline::None);
    Style {
        fg: color(cell.fg),
        bg: color(cell.bg),
        underline_color: cell.underline_color().map(color),
        inverse: has(Flags::INVERSE),
        bold: has(Flags::BOLD),
        dim: has(Flags::DIM),
        italic: has(Flags::ITALIC),
        hidden: has(Flags::HIDDEN),
        strikeout: has(Flags::STRIKEOUT),
        underline,
    }
}

fn rgb(value: ansi::Rgb) -> [u8; 3] {
    [value.r, value.g, value.b]
}

fn color(value: ansi::Color) -> Color {
    use ansi::NamedColor as N;
    match value {
        ansi::Color::Spec(value) => Color::Rgb(rgb(value)),
        ansi::Color::Indexed(value) => Color::Palette(value),
        ansi::Color::Named(value) => match value {
            N::Foreground => Color::Foreground,
            N::Background => Color::Background,
            N::Cursor => Color::Cursor,
            N::BrightForeground => Color::BrightForeground,
            N::DimForeground => Color::DimForeground,
            N::DimBlack
            | N::DimRed
            | N::DimGreen
            | N::DimYellow
            | N::DimBlue
            | N::DimMagenta
            | N::DimCyan
            | N::DimWhite => Color::Dim((value as usize - N::DimBlack as usize) as u8),
            N::Black
            | N::Red
            | N::Green
            | N::Yellow
            | N::Blue
            | N::Magenta
            | N::Cyan
            | N::White
            | N::BrightBlack
            | N::BrightRed
            | N::BrightGreen
            | N::BrightYellow
            | N::BrightBlue
            | N::BrightMagenta
            | N::BrightCyan
            | N::BrightWhite => Color::Palette(value as u8),
        },
    }
}

fn report(value: &program_status::Report) -> Report {
    use program_status::{Kind, State};
    Report {
        state: match value.state {
            State::Idle => "idle",
            State::Working => "working",
            State::Done => "done",
            State::Blocked => "blocked",
            State::Error => "error",
            State::Clear => "clear",
        }
        .into(),
        id: value.id.clone(),
        kind: value.kind.map(|kind| {
            match kind {
                Kind::Permission => "permission",
                Kind::Question => "question",
                Kind::Auth => "auth",
            }
            .into()
        }),
        progress: value.progress,
        app: value.app.clone(),
        title: value.title.clone(),
        message: value.msg.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::emulator::{GridSize, Launch};
    use std::time::{Duration, Instant};

    fn fixture(output: &str, geometry: GridSize) -> Emulator {
        let project = tempfile::tempdir().unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.args([
            "-c",
            "printf '%s\\033]2;ready\\007' \"$1\"; read -r _",
            "sh",
            output,
        ]);
        let emulator =
            Emulator::spawn_server(command, project.path(), geometry, Launch::default()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while emulator.render_source().title.get().as_deref() != Some("ready") {
            assert!(
                Instant::now() < deadline,
                "terminal did not reach the fixture marker"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        emulator
    }

    #[test]
    fn the_server_bounds_combining_marks_on_the_wide_cell_at_the_wrap_edge() {
        let marks = "\u{301}".repeat(MAX_COMBINING + 1);
        let emulator = fixture(&format!("界{marks}Z"), GridSize::new(2, 2));
        let term = emulator.term.lock().unwrap();
        let first = &term.grid()[Line(0)][Column(0)];
        assert_eq!(first.c, '界');
        assert_eq!(first.zerowidth().unwrap().len(), MAX_COMBINING);
        assert!(
            term.grid()[Line(0)][Column(1)]
                .flags
                .contains(Flags::WIDE_CHAR_SPACER)
        );
        assert_eq!(term.grid()[Line(1)][Column(0)].c, 'Z');
        drop(term);
        let screen = emulator.render_cut();
        assert_eq!(screen.rows[0].runs[0].cells[0].width, Width::Wide);
        assert_eq!(
            screen.rows[0].runs[0].cells[0].combining.len(),
            MAX_COMBINING
        );
    }

    #[test]
    fn a_full_cut_releases_raw_rows_as_it_builds_the_replacement() {
        let output = format!("{}\n", "x".repeat(80)).repeat(12);
        let emulator = fixture(&output, GridSize::new(80, 4));
        let source = emulator.render_source();
        let capacity = 128 * 1024;
        let ample = ScreenBudget::new(capacity);
        let expected = source.cut_with_budget(None, || false, &ample).unwrap();
        assert!(expected.rows.len() >= 12);
        let remaining = (0..=capacity)
            .rev()
            .find(|&bytes| ample.reserve(bytes).is_ok())
            .unwrap();
        let workspace = expected.rows.len() * size_of::<CapturedRow>() + 3 * 80 * size_of::<Cell>();
        let small = ScreenBudget::new(capacity - remaining + workspace);
        let actual = source.cut_with_budget(None, || false, &small).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn rendering_keeps_one_link_allocation_for_distinct_styles() {
        let emulator = fixture(
            "\x1b]8;id=guide;https://example.com/guide\x07a\x1b[1mb\x1b[22mc\x1b]8;;\x07",
            GridSize::new(8, 2),
        );
        let screen = emulator.render_cut();
        let runs = &screen.rows[0].runs;
        assert!(runs[1].style.bold);
        let first = runs[0].link.as_ref().unwrap();
        assert_eq!(first.uri, "https://example.com/guide");
        assert!(Arc::ptr_eq(first, runs[1].link.as_ref().unwrap()));
        assert!(Arc::ptr_eq(first, runs[2].link.as_ref().unwrap()));
    }
}
