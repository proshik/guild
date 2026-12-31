use crate::{
    root::server::Remote,
    terminal::{
        emulator::{Emulator, GridSize, JobCompletion, SharedTerm, TerminalEvent},
        program_status::{Report, RootChange},
    },
};
use alacritty_terminal::{
    grid::Scroll,
    index::{Column, Line, Point, Side},
    selection::SelectionRange,
    term::TermMode,
};
use guild_session::server::screen::{Modes, Mouse, MouseEncoding};
use portable_pty::ExitStatus;
use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64, mpsc},
    time::Instant,
};

pub(super) enum Source {
    Embedded(Box<Emulator>),
    Server(Remote, super::projected::LocalView),
}

impl From<Emulator> for Source {
    fn from(emulator: Emulator) -> Self {
        Self::Embedded(Box::new(emulator))
    }
}

impl Source {
    pub fn embedded(&self) -> Option<&Emulator> {
        match self {
            Self::Embedded(terminal) => Some(terminal),
            Self::Server(_, _) => None,
        }
    }

    pub fn embedded_mut(&mut self) -> Option<&mut Emulator> {
        match self {
            Self::Embedded(terminal) => Some(terminal),
            Self::Server(_, _) => None,
        }
    }

    pub fn remote(&self) -> Option<&Remote> {
        match self {
            Self::Server(terminal, _) => Some(terminal),
            Self::Embedded(_) => None,
        }
    }

    pub fn term(&self) -> Option<&SharedTerm> {
        self.embedded().map(|terminal| terminal.term())
    }

    pub fn mode(&self) -> TermMode {
        match self {
            Self::Embedded(terminal) => terminal.mode(),
            Self::Server(remote, _) => {
                let snapshot = remote.snapshot();
                snapshot.screen.map_or(TermMode::empty(), |screen| {
                    modes(screen.header.modes, snapshot.live)
                })
            }
        }
    }

    pub fn size(&self) -> GridSize {
        match self {
            Self::Embedded(terminal) => terminal.size(),
            Self::Server(remote, _) => {
                remote
                    .snapshot()
                    .screen
                    .map_or(GridSize::new(80, 24), |screen| {
                        let [cols, rows] = screen.header.geometry;
                        GridSize::new(cols.into(), rows.into())
                    })
            }
        }
    }

    pub fn send(&mut self, bytes: &[u8]) -> bool {
        match self {
            Self::Embedded(terminal) => terminal.send(bytes),
            Self::Server(remote, _) => remote.send(bytes),
        }
    }

    pub fn event_signal(&self) -> Arc<tokio::sync::Notify> {
        match self {
            Self::Embedded(terminal) => terminal.event_signal(),
            Self::Server(remote, _) => remote.wake(),
        }
    }

    pub fn scroll(&mut self, rows: i32) {
        match self {
            Self::Embedded(terminal) => terminal.scroll(rows),
            Self::Server(..) => self.scroll_to(Scroll::Delta(rows)),
        }
    }

    pub fn scroll_to(&mut self, to: Scroll) {
        match self {
            Self::Embedded(terminal) => terminal.scroll_to(to),
            Self::Server(remote, _) => {
                let Some(screen) = remote.snapshot().screen else {
                    return;
                };
                let history = (screen.header.viewport_row - screen.header.first_row) as usize;
                let rows = usize::from(screen.header.geometry[1]);
                let current = remote.scroll_for(&screen);
                let next = match to {
                    Scroll::Top => history,
                    Scroll::Bottom => 0,
                    Scroll::PageUp => current.saturating_add(rows),
                    Scroll::PageDown => current.saturating_sub(rows),
                    Scroll::Delta(amount) => current.saturating_add_signed(amount as isize),
                };
                remote.set_scroll(&screen, next);
            }
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        self.scroll_to(Scroll::Bottom);
    }

    pub fn live_cwd(&self) -> Option<PathBuf> {
        match self {
            Self::Embedded(terminal) => terminal.live_cwd(),
            Self::Server(remote, _) => {
                let snapshot = remote.snapshot();
                snapshot
                    .screen
                    .filter(|_| snapshot.live)?
                    .header
                    .cwd
                    .as_deref()
                    .map(PathBuf::from)
            }
        }
    }

    pub fn has_text(&self) -> bool {
        match self {
            Self::Embedded(terminal) => terminal.has_text(),
            Self::Server(remote, _) => remote.snapshot().screen.is_some(),
        }
    }

    pub fn let_go(&mut self) -> Option<mpsc::Receiver<()>> {
        match self {
            Self::Embedded(terminal) => terminal.let_go(),
            Self::Server(remote, _) => {
                remote.close();
                None
            }
        }
    }

    pub fn kill(&mut self) {
        match self {
            Self::Embedded(terminal) => terminal.kill(),
            Self::Server(remote, _) => {
                remote.close();
            }
        }
    }

    pub fn hang_up_for_quit(&mut self) {
        if let Some(terminal) = self.embedded_mut() {
            terminal.hang_up_for_quit();
        }
    }

    // These operations belong to a Desktop-owned process or its local grid.
    pub fn take_status_changes(&self) -> (Vec<RootChange>, u64) {
        self.embedded()
            .map_or_else(Default::default, |terminal| terminal.take_status_changes())
    }
    pub fn status_root(&self) -> Option<Report> {
        self.embedded()?.status_root()
    }
    pub fn process_id(&self) -> Option<u32> {
        self.embedded()?.process_id()
    }
    pub fn foreground_process(&self) -> Option<i32> {
        self.embedded()?.foreground_process()
    }
    pub fn owns_foreground_pid(&self, pid: u32) -> bool {
        self.embedded()
            .is_some_and(|terminal| terminal.owns_foreground_pid(pid))
    }
    pub fn hold_shell_material(&mut self, material: Option<tempfile::TempDir>) {
        if let Some(terminal) = self.embedded_mut() {
            terminal.hold_shell_material(material);
        }
    }
    pub fn set_retire_tag(&mut self, tag: String) {
        if let Some(terminal) = self.embedded_mut() {
            terminal.set_retire_tag(tag);
        }
    }
    pub fn recovery_leader(&self) -> Option<u32> {
        self.embedded()?.recovery_leader()
    }
    pub fn release_quiescent(&mut self, leader: u32) -> Result<(), String> {
        self.embedded_mut()
            .ok_or(crate::root::server::UNAVAILABLE)?
            .release_quiescent(leader)
    }
    pub fn input_delivery_failed(&self) -> bool {
        self.embedded()
            .is_some_and(|terminal| terminal.input_delivery_failed())
    }
    pub fn input_refusal(&self) -> Option<&'static str> {
        self.embedded()?.input_refusal()
    }
    pub fn refuse_oversized_input(&mut self) -> bool {
        self.embedded_mut()
            .is_some_and(|terminal| terminal.refuse_oversized_input())
    }
    pub fn send_before(&mut self, bytes: &[u8], before: impl FnOnce()) -> bool {
        self.embedded_mut()
            .is_some_and(|terminal| terminal.send_before(bytes, before))
    }
    pub fn flush_stale_sync(&self) -> bool {
        self.embedded()
            .is_some_and(|terminal| terminal.flush_stale_sync())
    }
    pub fn flush_completed_sync(&self) -> bool {
        self.embedded()
            .is_some_and(|terminal| terminal.flush_completed_sync())
    }
    pub fn job_completion(&self) -> Option<Result<ExitStatus, String>> {
        self.embedded()?.job_completion()
    }
    pub fn job_completion_handle(&self) -> Option<JobCompletion> {
        self.embedded()?.job_completion_handle()
    }
    pub fn resize(&mut self, size: GridSize) {
        if let Some(terminal) = self.embedded_mut() {
            terminal.resize(size);
        }
    }
    pub fn next_event(&self) -> Option<TerminalEvent> {
        self.embedded()?.next_event()
    }
    pub fn has_pending_events(&self) -> bool {
        self.embedded()
            .is_some_and(|terminal| terminal.has_pending_events())
    }
    pub fn exit_status(&mut self) -> Option<ExitStatus> {
        self.embedded_mut()?.exit_status()
    }
    pub fn failure_tail(&self) -> String {
        self.embedded()
            .map_or_else(String::new, |terminal| terminal.failure_tail())
    }
    pub fn sync_deadline(&self) -> Option<Instant> {
        self.embedded()?.sync_deadline()
    }
    pub fn clear(&mut self) {
        match self {
            Self::Embedded(terminal) => terminal.clear(),
            Self::Server(remote, _) if remote.panel().is_some() => {
                let _ = remote.panel_control(crate::root::server::panels::Control::Clear);
            }
            Self::Server(..) => {}
        }
    }
    pub fn clear_selection(&mut self) {
        match self {
            Self::Embedded(terminal) => terminal.clear_selection(),
            Self::Server(_, local) => local.clear(),
        }
    }
    pub fn selected_text(&self) -> Option<String> {
        match self {
            Self::Embedded(terminal) => terminal.selected_text(),
            Self::Server(remote, local) => local.text(remote.snapshot().screen.as_deref()?),
        }
    }
    pub fn selection_range(&self) -> Option<SelectionRange> {
        match self {
            Self::Embedded(terminal) => terminal.selection_range(),
            Self::Server(remote, local) => local.range(remote.snapshot().screen.as_deref()?),
        }
    }
    pub fn select_all(&mut self) {
        match self {
            Self::Embedded(terminal) => {
                if let Ok(mut term) = terminal.term().lock() {
                    term.selection = Some(crate::terminal::select::all(&term));
                }
            }
            Self::Server(remote, local) => {
                if let Some(screen) = remote.snapshot().screen {
                    local.all(&screen);
                }
            }
        }
        self.grid_changed();
    }
    pub fn begin_selection(
        &mut self,
        point: Point,
        side: Side,
        kind: alacritty_terminal::selection::SelectionType,
    ) {
        match self {
            Self::Embedded(terminal) => {
                if let Ok(mut term) = terminal.term().lock() {
                    term.selection = Some(crate::terminal::select::selection_at(
                        &term, point, side, kind,
                    ));
                }
            }
            Self::Server(remote, local) => {
                if let Some(screen) = remote.snapshot().screen {
                    local.begin(&screen, point, side, kind);
                }
            }
        }
        self.grid_changed();
    }
    pub fn extend_selection(&mut self, point: Point, side: Side) {
        match self {
            Self::Embedded(terminal) => terminal.extend_selection(point, side),
            Self::Server(remote, local) => {
                if let Some(screen) = remote.snapshot().screen {
                    local.extend(&screen, point, side);
                }
            }
        }
    }
    pub fn point_at(&self, line: usize, column: usize) -> Point {
        match self {
            Self::Embedded(terminal) => terminal.point_at(line, column),
            Self::Server(remote, _) => Point::new(
                Line(line as i32 - remote.scroll_offset() as i32),
                Column(column),
            ),
        }
    }
    pub fn command_context(&self, point: Option<Point>) -> (bool, bool, bool, Option<i32>) {
        match self {
            Self::Embedded(terminal) => terminal.command_context(point),
            Self::Server(remote, local) => remote
                .snapshot()
                .screen
                .map_or_else(Default::default, |screen| {
                    local.context(&screen, remote.scroll_for(&screen), point)
                }),
        }
    }
    pub fn navigate_command(&mut self, older: bool) -> bool {
        match self {
            Self::Embedded(terminal) => terminal.navigate_command(older),
            Self::Server(remote, local) => remote.snapshot().screen.is_some_and(|screen| {
                let mut offset = remote.scroll_for(&screen);
                let handled = local.navigate(&screen, &mut offset, older);
                if handled {
                    remote.set_scroll(&screen, offset);
                }
                handled
            }),
        }
    }
    pub fn select_command_output(&mut self, point: Option<Point>) -> bool {
        match self {
            Self::Embedded(terminal) => terminal.select_command_output(point),
            Self::Server(remote, local) => remote.snapshot().screen.is_some_and(|screen| {
                local.select_output(&screen, remote.scroll_for(&screen), point)
            }),
        }
    }
    pub fn output_cwd(&self, from: Point, to: Point) -> Option<PathBuf> {
        match self {
            Self::Embedded(terminal) => terminal.output_cwd(from, to),
            Self::Server(remote, _) => {
                super::projected::cwd(remote.snapshot().screen.as_deref()?, from, to)
            }
        }
    }
    pub fn reveal_projected_match(
        &mut self,
        expected: u64,
        found: Option<&alacritty_terminal::term::search::Match>,
    ) -> Option<Result<bool, ()>> {
        let Self::Server(remote, _) = self else {
            return None;
        };
        Some((|| {
            let (screen, revision) = remote.search_screen().ok_or(())?;
            if revision != expected {
                return Err(());
            }
            let old = remote.scroll_for(&screen);
            if let Some(found) = found {
                let history = (screen.header.viewport_row - screen.header.first_row) as usize;
                let offset = crate::terminal::find::offset_showing(
                    found.start().line.0,
                    usize::from(screen.header.geometry[1]),
                    history,
                    old,
                );
                if offset != old {
                    remote.set_scroll(&screen, offset);
                    return Ok(true);
                }
            }
            Ok(false)
        })())
    }

    pub fn search_revision(&self) -> Arc<AtomicU64> {
        match self {
            Self::Embedded(terminal) => terminal.search_revision(),
            Self::Server(remote, _) => remote.search_revision(),
        }
    }

    #[cfg(feature = "adaptive-terminal-refresh")]
    pub fn visual_demand(&self) -> Option<Arc<crate::terminal::emulator::demand::Demand>> {
        self.embedded()?.visual_demand()
    }
    #[cfg(feature = "adaptive-terminal-refresh")]
    pub fn set_adaptive_enabled(&self, enabled: bool) {
        if let Some(terminal) = self.embedded() {
            terminal.set_adaptive_enabled(enabled);
        }
    }
    #[cfg(feature = "adaptive-terminal-refresh")]
    pub fn wake_current(&self) {
        if let Some(terminal) = self.embedded() {
            terminal.wake_current();
        }
    }
    pub fn grid_changed(&self) {
        if let Some(terminal) = self.embedded() {
            terminal.grid_changed();
        }
    }
}

fn modes(modes: Modes, live: bool) -> TermMode {
    let mut mode = TermMode::empty();
    for (bit, enabled) in [
        (TermMode::ALT_SCREEN, modes.alternate_screen),
        (TermMode::APP_CURSOR, modes.application_cursor),
        (TermMode::APP_KEYPAD, modes.application_keypad),
        (TermMode::BRACKETED_PASTE, modes.bracketed_paste),
        (TermMode::FOCUS_IN_OUT, modes.focus_reporting),
        (TermMode::ALTERNATE_SCROLL, modes.alternate_scroll),
        (
            TermMode::DISAMBIGUATE_ESC_CODES,
            modes.keyboard.disambiguate_escape,
        ),
        (TermMode::REPORT_EVENT_TYPES, modes.keyboard.event_types),
        (
            TermMode::REPORT_ALTERNATE_KEYS,
            modes.keyboard.alternate_keys,
        ),
        (
            TermMode::REPORT_ALL_KEYS_AS_ESC,
            modes.keyboard.all_keys_as_escape,
        ),
        (
            TermMode::REPORT_ASSOCIATED_TEXT,
            modes.keyboard.associated_text,
        ),
    ] {
        mode.set(bit, enabled);
    }
    if live {
        mode |= match modes.mouse {
            Mouse::Off => TermMode::empty(),
            Mouse::Click => TermMode::MOUSE_REPORT_CLICK,
            Mouse::Drag => TermMode::MOUSE_DRAG,
            Mouse::Motion => TermMode::MOUSE_MOTION,
        };
        mode |= match modes.mouse_encoding {
            MouseEncoding::Normal => TermMode::empty(),
            MouseEncoding::Utf8 => TermMode::UTF8_MOUSE,
            MouseEncoding::Sgr => TermMode::SGR_MOUSE,
        };
    }
    mode
}
