//! Read-only selection and navigation over retained render rows.
use crate::terminal::{
    emulator::GridSize,
    links::{self, Found},
};
use alacritty_terminal::{
    event::VoidListener,
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionRange, SelectionType},
    term::{
        Config, Term,
        cell::{Cell, Flags, Hyperlink},
    },
};
use guild_session::server::screen::{CommandMark, Position, Row, Screen, Width};
use std::{collections::HashMap, ops::Range, path::PathBuf, sync::Arc};

type Edge = (Position, Side);

#[derive(Default)]
pub(super) struct LocalView {
    selection: Option<(u64, SelectionType, Edge, Edge)>,
    navigation: Option<(u64, usize, Position)>,
}

impl LocalView {
    pub fn clear(&mut self) {
        self.selection = None;
    }

    pub fn begin(&mut self, screen: &Screen, point: Point, side: Side, kind: SelectionType) {
        let edge = (position(screen, point), side);
        self.selection = Some((screen.header.epoch, kind, edge, edge));
    }

    pub fn extend(&mut self, screen: &Screen, point: Point, side: Side) {
        if let Some((epoch, _, _, end)) = &mut self.selection
            && *epoch == screen.header.epoch
        {
            *end = (position(screen, point), side);
        }
    }

    pub fn all(&mut self, screen: &Screen) {
        self.set_range(
            screen,
            (screen.header.first_row, 0),
            (
                screen.rows.last().unwrap().line,
                screen.header.geometry[0] - 1,
            ),
            Side::Right,
        );
    }

    fn set_range(&mut self, screen: &Screen, start: Position, end: Position, side: Side) {
        self.selection = Some((
            screen.header.epoch,
            SelectionType::Simple,
            (start, Side::Left),
            (end, side),
        ));
    }

    pub fn range(&self, screen: &Screen) -> Option<SelectionRange> {
        let (epoch, kind, mut start, mut end) = self.selection?;
        if epoch != screen.header.epoch {
            return None;
        }
        if (start.0, start.1 == Side::Right) > (end.0, end.1 == Side::Right) {
            std::mem::swap(&mut start, &mut end);
        }
        let width = screen.header.geometry[0];
        let first = screen.header.first_row;
        let last = screen.rows.last()?.line;
        if end.0.0 < first || start.0.0 > last {
            return None;
        }
        start = if start.0.0 < first {
            ((first, 0), Side::Left)
        } else {
            start
        };
        end = if end.0.0 > last {
            ((last, width - 1), Side::Right)
        } else {
            end
        };
        let (low, high) = match kind {
            SelectionType::Simple | SelectionType::Block => {
                let index = |((row, col), side): Edge| {
                    (row - first) * i64::from(width)
                        + i64::from(col)
                        + i64::from(side == Side::Right)
                };
                let (lo, hi) = (index(start), index(end));
                if lo >= hi {
                    return None;
                }
                let at = |cell| {
                    (
                        first + cell / i64::from(width),
                        (cell % i64::from(width)) as u16,
                    )
                };
                (at(lo), at(hi - 1))
            }
            SelectionType::Lines => (
                (
                    screen.rows[logical_rows(screen, row_index(screen, start.0.0)).start].line,
                    0,
                ),
                (
                    screen.rows[logical_rows(screen, row_index(screen, end.0.0)).end - 1].line,
                    width - 1,
                ),
            ),
            SelectionType::Semantic => {
                let expand = |value: Position| {
                    let center = row_index(screen, value.0);
                    let logical = logical_rows(screen, center);
                    let window =
                        logical.start.max(center.saturating_sub(16))..logical.end.min(center + 17);
                    let origin = screen.rows[window.start].line;
                    let grid = grid(screen, window, false, || false).unwrap();
                    let p = relative(value, origin);
                    let range = Selection::new(SelectionType::Semantic, p, Side::Left)
                        .to_range(&grid)
                        .unwrap();
                    let at = |p: Point| (origin + i64::from(p.line.0), p.column.0 as u16);
                    (at(range.start), at(range.end))
                };
                (expand(start.0).0, expand(end.0).1)
            }
        };
        Some(SelectionRange::new(
            relative(low, screen.header.viewport_row),
            relative(high, screen.header.viewport_row),
            false,
        ))
    }

    pub fn text(&self, screen: &Screen) -> Option<String> {
        let range = self.range(screen)?;
        let (start, end) = (position(screen, range.start), position(screen, range.end));
        let mut text = String::new();
        let first = row_index(screen, start.0);
        let last = row_index(screen, end.0);
        for row in &screen.rows[first..=last] {
            let from = if row.line == start.0 {
                usize::from(start.1)
            } else {
                0
            };
            let to = if row.line == end.0 {
                usize::from(end.1) + 1
            } else {
                usize::from(screen.header.geometry[0])
            };
            let same_line = from == 0 && to == usize::from(screen.header.geometry[0]);
            let begin = text.len();
            for (column, glyph) in row
                .runs
                .iter()
                .flat_map(|run| &run.cells)
                .enumerate()
                .take(to)
            {
                if column < from && !(column + 1 == from && glyph.width == Width::Wide) {
                    continue;
                }
                if matches!(glyph.width, Width::Single | Width::Wide) {
                    text.push(glyph.base);
                    text.extend(glyph.combining.iter());
                }
            }
            if !row.wrapped && (same_line || row.line != end.0) {
                text.truncate(begin + text[begin..].trim_end_matches(' ').len());
            }
            if row.line != end.0 && !row.wrapped {
                text.push('\n');
            }
        }
        Some(text)
    }

    fn anchor(&self, screen: &Screen, scroll: usize) -> Position {
        self.navigation
            .filter(|&(epoch, at, _)| epoch == screen.header.epoch && at == scroll)
            .map_or_else(
                || {
                    if scroll == 0
                        && let Some(command) = marks(screen).next_back()
                    {
                        return command.prompt;
                    }
                    (screen.header.viewport_row - scroll as i64, 0)
                },
                |(_, _, position)| position,
            )
    }

    pub fn context(
        &self,
        screen: &Screen,
        scroll: usize,
        point: Option<Point>,
    ) -> (bool, bool, bool, Option<i32>) {
        let anchor = self.anchor(screen, scroll);
        let at = point.map_or(anchor, |point| position(screen, point));
        let command = marks(screen).rfind(|mark| mark.prompt <= at);
        (
            marks(screen).any(|mark| mark.prompt < anchor),
            marks(screen).any(|mark| mark.prompt > anchor),
            command.is_some_and(|mark| {
                mark.output
                    .zip(mark.end)
                    .is_some_and(|(start, end)| start < end)
            }),
            command.and_then(|mark| mark.status),
        )
    }

    pub fn navigate(&mut self, screen: &Screen, scroll: &mut usize, older: bool) -> bool {
        if screen.header.modes.alternate_screen || marks(screen).next().is_none() {
            return false;
        }
        let anchor = self.anchor(screen, *scroll);
        let target = if older {
            marks(screen).rfind(|mark| mark.prompt < anchor)
        } else {
            marks(screen).find(|mark| mark.prompt > anchor)
        };
        if let Some(target) = target {
            *scroll = (screen.header.viewport_row - target.prompt.0)
                .clamp(0, screen.header.viewport_row - screen.header.first_row)
                as usize;
            self.navigation = Some((screen.header.epoch, *scroll, target.prompt));
            if let Some(end) = target.output {
                self.set_range(screen, target.prompt, end, Side::Left);
            }
        }
        true
    }

    pub fn select_output(&mut self, screen: &Screen, scroll: usize, point: Option<Point>) -> bool {
        let at = point.map_or_else(
            || self.anchor(screen, scroll),
            |point| position(screen, point),
        );
        let Some((start, end)) = marks(screen)
            .rfind(|mark| mark.prompt <= at)
            .and_then(|mark| mark.output.zip(mark.end))
            .filter(|(start, end)| start < end)
        else {
            return false;
        };
        self.set_range(screen, start, end, Side::Left);
        true
    }
}

fn marks(screen: &Screen) -> impl DoubleEndedIterator<Item = &CommandMark> {
    screen.rows.iter().flat_map(|row| &row.commands)
}

pub(super) fn relative((row, col): Position, origin: i64) -> Point {
    Point::new(Line((row - origin) as i32), Column(usize::from(col)))
}

fn position(screen: &Screen, point: Point) -> Position {
    (
        screen.header.viewport_row + i64::from(point.line.0),
        point.column.0 as u16,
    )
}

fn row_index(screen: &Screen, row: i64) -> usize {
    (row - screen.header.first_row).clamp(0, screen.rows.len() as i64 - 1) as usize
}

fn logical_rows(screen: &Screen, center: usize) -> Range<usize> {
    let mut first = center;
    let mut end = center + 1;
    while first > 0 && screen.rows[first - 1].wrapped {
        first -= 1;
    }
    while end < screen.rows.len() && screen.rows[end - 1].wrapped {
        end += 1;
    }
    first..end
}

/// Materialize only the rows an existing read-only Alacritty algorithm needs, without a parser or PTY.
pub(in crate::terminal) fn grid(
    screen: &Screen,
    rows: Range<usize>,
    with_links: bool,
    cancel: impl Fn() -> bool,
) -> Option<Term<VoidListener>> {
    let cols = usize::from(screen.header.geometry[0]);
    let mut grid = Term::new(
        Config::default(),
        &GridSize::new(cols, rows.len().max(2)),
        VoidListener,
    );
    let mut links = HashMap::new();
    for (line, row) in screen.rows[rows].iter().enumerate() {
        if cancel() {
            return None;
        }
        let target = &mut grid.grid_mut()[Line(line as i32)];
        let mut col = 0;
        for run in &row.runs {
            let link = if with_links {
                run.link.as_ref().map(|link| {
                    links
                        .entry(Arc::as_ptr(link))
                        .or_insert_with(|| Hyperlink::new(Some(&link.id), link.uri.clone()))
                        .clone()
                })
            } else {
                None
            };
            for glyph in &run.cells {
                let mut cell = Cell {
                    c: glyph.base,
                    flags: match glyph.width {
                        Width::Single => Flags::empty(),
                        Width::Wide => Flags::WIDE_CHAR,
                        Width::Continuation => Flags::WIDE_CHAR_SPACER,
                        Width::WrapPadding => Flags::LEADING_WIDE_CHAR_SPACER,
                    },
                    ..Cell::default()
                };
                for &ch in &glyph.combining {
                    cell.push_zerowidth(ch);
                }
                cell.set_hyperlink(link.clone());
                target[Column(col)] = cell;
                col += 1;
            }
        }
        target[Column(cols - 1)]
            .flags
            .set(Flags::WRAPLINE, row.wrapped);
    }
    Some(grid)
}

pub(super) fn link(
    screen: &Screen,
    point: Point,
    joined_exists: impl FnOnce(&Found) -> bool,
) -> Option<Found> {
    let at = position(screen, point);
    let center = row_index(screen, at.0);
    let logical = logical_rows(screen, center);
    let rows = logical
        .start
        .saturating_sub(2)
        .max(center.saturating_sub(32))
        ..(logical.end + 2).min(screen.rows.len()).min(center + 33);
    let origin = screen.rows[rows.start].line;
    let shift = (origin - screen.header.viewport_row) as i32;
    let grid = grid(screen, rows, true, || false)?;
    links::at(&grid, relative(at, origin), |found| {
        joined_exists(&found.clone().shift_lines(shift))
    })
    .map(|found| found.shift_lines(shift))
}

pub(super) fn cwd(screen: &Screen, from: Point, to: Point) -> Option<PathBuf> {
    let (start, end) = (position(screen, from), position(screen, to));
    let at = row_index(screen, start.0);
    fn find(row: &Row, lo: u16, hi: u16) -> Option<&guild_session::server::screen::Location> {
        row.locations
            .iter()
            .find(|span| span.start <= lo && span.end > hi)
    }
    let first = find(
        &screen.rows[at],
        start.1,
        if start.0 == end.0 {
            end.1
        } else {
            screen.header.geometry[0] - 1
        },
    )?;
    for row in &screen.rows[at + 1..row_index(screen, end.0) + 1] {
        if find(
            row,
            0,
            if row.line == end.0 {
                end.1
            } else {
                screen.header.geometry[0] - 1
            },
        )
        .is_none_or(|span| span.cwd != first.cwd)
        {
            return None;
        }
    }
    Some(PathBuf::from(&first.cwd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use guild_terminal::terminal::emulator::{Emulator, Launch};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64},
    };
    use std::time::{Duration, Instant};

    fn screen() -> Screen {
        let fixture = tempfile::tempdir().unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.args(["-c", r#"printf '\033]133;A\007\033]133;B\007first12345needle\r\n\033]133;C\007界é\r\n\033]133;D;0\007\033]133;A\007\033]8;id=local;file:///fixture.rs\007cl\033[1mic\033[22mk\033]8;;\007\r\n\033]2;projection-ready\007'; read ignored"#]);
        let term = Emulator::spawn_with(
            command,
            fixture.path(),
            GridSize::new(12, 3),
            Launch::default(),
            false,
        )
        .unwrap();
        let source = term.render_source();
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let frame = source.cut(None, || false).unwrap();
            if frame.header.title.as_deref() == Some("projection-ready") {
                return frame;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn retained_projection_keeps_wrap_wide_glyph_links_and_command_positions() {
        let screen = screen();
        let mut client = LocalView::default();
        client.all(&screen);
        let text = client.text(&screen).unwrap();
        assert!(text.contains("first12345needle\n界é\nclick"), "{text:?}");
        let (at, mark) = screen
            .rows
            .iter()
            .flat_map(|row| row.commands.iter().map(|mark| (row.line, mark)))
            .next()
            .unwrap();
        assert_eq!(mark.status, Some(0));
        assert!(client.select_output(
            &screen,
            0,
            Some(relative((at, 0), screen.header.viewport_row))
        ));
        assert!(client.text(&screen).unwrap().contains("界é"));
        let mut scroll = 0;
        assert!(client.navigate(&screen, &mut scroll, true));
        assert!(scroll > 0);
        let row = screen
            .rows
            .iter()
            .find(|row| row.plain_text().starts_with("click"))
            .unwrap();
        let ordinal = (row.line - screen.header.first_row) as usize;
        let text_only = grid(&screen, ordinal..ordinal + 1, false, || false).unwrap();
        assert!(text_only.grid()[Line(0)][Column(2)].hyperlink().is_none());
        let linked = grid(&screen, ordinal..ordinal + 1, true, || false).unwrap();
        let first = linked.grid()[Line(0)][Column(0)].hyperlink().unwrap();
        let styled = linked.grid()[Line(0)][Column(2)].hyperlink().unwrap();
        assert!(std::ptr::eq(first.uri(), styled.uri()));
        let point = relative((row.line, 2), screen.header.viewport_row);
        let found = link(&screen, point, |_| true).unwrap();
        assert!(found.covers(point));
        assert!(
            matches!(found.target, links::Target::File { path, .. } if path == std::path::Path::new("/fixture.rs"))
        );

        let found = crate::terminal::find_worker::search_projection(
            Arc::new(screen),
            1,
            Arc::new(AtomicU64::new(1)),
            Arc::new(AtomicBool::new(false)),
            crate::terminal::find::Query {
                text: "needle".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(found.matches.len(), 1);
        assert!(found.matches[0].start().line < found.matches[0].end().line);
    }
}
