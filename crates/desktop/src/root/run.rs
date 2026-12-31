//! The window's half of a run: starting one, stopping it, and asking
//! what became of it.
//!
//! The model is [`crate::run`] and the console is
//! [`crate::terminal::view::TerminalTab`] — the same terminal a tab has,
//! in a panel. Decision 1 of M8.4 says why the output is a terminal and
//! not lines of our own.
//!
//! **A run belongs to the project, not to the window.** Switching
//! projects leaves it running. Closing a project explicitly closes its runs.
//! Quit stops embedded runs but only detaches from server-owned runs.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::server::panels::{self, Control, Phase};
use gpui::{Context, Entity, Window};
use guild_session::{
    ProjectId, Tool,
    server::{
        client::{PanelKind, PanelStatus},
        local::Mode,
    },
};

use crate::picker::Take;
use crate::root::picker::{Focus, Holds, Scroll};
use crate::run::discover;
use crate::terminal::view::{Look, TerminalTab};
use crate::watch::Batch;
use crate::{Root, run};
// The actions this file's binder handles; see `root::render`.
use crate::actions::*;
use gpui::prelude::*;

#[cfg(test)]
mod tests;

/// What a project declares it can run.
pub(crate) enum Declared {
    /// A thread is finding out; asking again does nothing.
    Asking {
        generation: u64,
        dependencies: std::collections::HashSet<PathBuf>,
    },
    /// What it said, which may be nothing at all.
    Known {
        generation: u64,
        lines: Vec<String>,
        tasks: Vec<run::source::Task>,
        dependencies: std::collections::HashSet<PathBuf>,
    },
}

/// One run of one command, in one project.
pub(crate) struct Run {
    /// The line that was run.
    pub line: String,
    /// The terminal it is drawn in — nothing when it never started.
    pub view: Option<Entity<TerminalTab>>,
    restart: Option<gpui::Task<()>>,
    pub(super) previous_server_view: Option<Entity<TerminalTab>>,
    /// When it started.
    started: Option<Instant>,
    /// When it ended, so the clock stops where the run did.
    ended: Option<Instant>,
    /// What has become of it.
    pub state: run::State,
    /// The whole second last drawn, so the window is woken when the
    /// clock changes rather than ten times a second for a number that
    /// changes once.
    shown: u64,
}

impl Run {
    pub(super) fn restored_server(
        line: String,
        view: Entity<TerminalTab>,
        previous_server_view: Option<Entity<TerminalTab>>,
    ) -> Self {
        Self {
            line,
            view: Some(view),
            previous_server_view,
            restart: None,
            started: None,
            ended: None,
            state: run::State::Running,
            shown: 0,
        }
    }

    /// How long it has been going, or how long it took.
    pub fn taken(&self) -> Option<Duration> {
        self.started
            .map(|started| self.ended.unwrap_or_else(Instant::now) - started)
    }
}

impl Root {
    pub(crate) fn select_run(&mut self, project: ProjectId, id: u64, cx: &mut Context<Self>) {
        if let Some(tabs) = self.runs.get_mut(&project) {
            tabs.select(id);
        }
        self.save_server_panels(project, cx);
        cx.notify();
    }

    fn close_run_now(&mut self, project: ProjectId, id: u64, cx: &mut Context<Self>) {
        let Some(entry) = self.runs.get(&project).and_then(|tabs| tabs.get(id)) else {
            return;
        };
        let current = entry.value.view.clone();
        let views: Vec<_> = current
            .iter()
            .chain(entry.value.previous_server_view.iter())
            .cloned()
            .collect();
        if self.wait_for_panel_close(
            &views,
            move |root, cx| {
                if root
                    .runs
                    .get(&project)
                    .and_then(|tabs| tabs.get(id))
                    .is_some_and(|entry| entry.value.view == current)
                {
                    root.close_run_now(project, id, cx);
                }
            },
            cx,
        ) {
            if let Some(entry) = self
                .runs
                .get_mut(&project)
                .and_then(|tabs| tabs.entries_mut().iter_mut().find(|entry| entry.id == id))
            {
                entry.value.restart.take();
            }
            return;
        }
        if let Some(entry) = self.runs.get_mut(&project).and_then(|tabs| tabs.remove(id)) {
            for view in entry
                .value
                .view
                .into_iter()
                .chain(entry.value.previous_server_view)
            {
                self.release_run_view(&view, cx);
            }
        }
        self.save_server_panels(project, cx);
        cx.notify();
    }

    pub(crate) fn close_run_asking(
        &mut self,
        project: ProjectId,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.runs.get(&project).and_then(|tabs| tabs.get(id)) else {
            return;
        };
        if entry.value.state.is_over() {
            self.close_run_now(project, id, cx);
            return;
        }
        let title = format!(
            "{}: {}",
            self.ui().text(crate::i18n::Text::RunClosePrompt),
            entry.value.line
        );
        let answers = [
            gpui::PromptButton::new(self.ui().text(crate::i18n::Text::RunStopAndClose)),
            gpui::PromptButton::cancel(self.ui().text(crate::i18n::Text::Cancel)),
        ];
        let confirmed = entry.value.view.clone();
        let answer = window.prompt(gpui::PromptLevel::Warning, &title, None, &answers, cx);
        cx.spawn(async move |root, cx| {
            if answer.await == Ok(0) {
                let _ = root.update(cx, |root, cx| {
                    if root
                        .runs
                        .get(&project)
                        .and_then(|tabs| tabs.get(id))
                        .is_some_and(|entry| entry.value.view == confirmed)
                    {
                        root.close_run_now(project, id, cx);
                    }
                });
            }
        })
        .detach();
    }

    /// The run of the project in front, if it has one.
    pub(crate) fn active_run(&self) -> Option<&Run> {
        self.active_project
            .and_then(|id| self.runs.get(&id))
            .and_then(|tabs| tabs.active())
            .map(|entry| &entry.value)
    }

    /// A typed command captures its project directory at launch.
    pub(crate) fn start_run(&mut self, line: String, cx: &mut Context<Self>) {
        let Some(project) = self.active_project else {
            return;
        };
        let Some(cwd) = self.desk.project(project).map(|p| p.path.clone()) else {
            return;
        };
        self.start_invocation(
            project,
            run::tabs::Invocation {
                cwd,
                line,
                task: None,
            },
            cx,
        );
    }

    pub(crate) fn start_invocation(
        &mut self,
        project: ProjectId,
        invocation: run::tabs::Invocation,
        cx: &mut Context<Self>,
    ) {
        if super::server::modes(cx).0 == Some(Mode::ExperimentalServer) {
            self.start_server_invocation(project, invocation, cx);
            return;
        }
        if let Err(error) = super::server::require_embedded(cx) {
            self.fail(error.to_string());
            cx.notify();
            return;
        }
        let Some(mut command) = run::command(&invocation.line) else {
            return;
        };
        if let Err(error) =
            crate::network::apply_pty(&mut command, guild_session::network::Scope::Tools)
        {
            self.fail(error.to_string());
            return;
        }
        // Rerun may replace a grid only after its supervisor completed. Wait
        // asynchronously and keep one coalesced restart owned by that entry.
        if let Some((id, view)) = self
            .runs
            .get(&project)
            .and_then(|tabs| tabs.find(&invocation))
            .and_then(|entry| entry.value.view.clone().map(|v| (entry.id, v)))
            && view.read(cx).job_completion().is_none()
        {
            view.update(cx, |terminal, cx| terminal.hang_up_for_quit(cx));
            let pending = view.clone();
            let task = cx.spawn(async move |root, cx| {
                loop {
                    let finished = cx.update(|cx| pending.read(cx).job_completion().is_some());
                    if finished {
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                }
                let _ = root.update(cx, |root, cx| {
                    if root
                        .runs
                        .get(&project)
                        .and_then(|tabs| tabs.get(id))
                        .and_then(|e| e.value.view.as_ref())
                        .is_some_and(|v| v == &pending)
                    {
                        root.start_invocation(project, invocation, cx);
                    }
                });
            });
            if let Some(entry) = self
                .runs
                .get_mut(&project)
                .and_then(|tabs| tabs.entries_mut().iter_mut().find(|entry| entry.id == id))
            {
                entry.value.restart = Some(task);
            }
            return;
        }
        let line = invocation.line.clone();
        let look = Look::of(&self.settings, self.theme);
        let (view, state) =
            match crate::terminal::view::open_job(command, &invocation.cwd, look, cx) {
                Ok(view) => {
                    Self::hear_terminal_input(&view, cx);
                    (Some(view), run::State::Running)
                }
                Err(err) => {
                    // In the window as well as in the panel: a person who
                    // pressed a button and got nothing has no reason to look
                    // at a panel that still says what it said before.
                    let reason = err.to_string();
                    self.fail(self.ui().notice_run_failed(&line, &reason));
                    (None, run::State::Failed { reason })
                }
            };

        self.remember_invocation(project, &invocation);

        self.runs.entry(project).or_default().insert(
            invocation,
            Run {
                line,
                view,
                restart: None,
                previous_server_view: None,
                started: Some(Instant::now()),
                ended: None,
                state,
                shown: 0,
            },
        );
        cx.notify();
    }

    fn start_server_invocation(
        &mut self,
        project: ProjectId,
        invocation: run::tabs::Invocation,
        cx: &mut Context<Self>,
    ) {
        self.restore_server_panels(cx);
        if !panels::restored(cx) {
            self.warn("Run terminals are not ready to restore.".into());
            cx.notify();
            return;
        }
        let Some(command) = run::command(&invocation.line) else {
            return;
        };
        let existing = self
            .runs
            .get(&project)
            .and_then(|tabs| tabs.find(&invocation));
        if existing.is_some_and(|entry| entry.value.restart.is_some()) {
            return;
        }
        let previous = existing.and_then(|entry| {
            let view = entry.value.view.as_ref()?;
            let remote = view.read(cx).server_view()?;
            let (target, phase) = remote.panel()?;
            Some((
                entry.id,
                view.clone(),
                target,
                phase,
                remote.panel_is_closing(),
            ))
        });
        if let Some((id, view, target, phase, closing)) = &previous {
            if *closing {
                return;
            }
            if matches!(phase, Phase::Stale)
                || matches!(super::server::connection(cx), Some(super::server::Connection::Running { boot }) if boot != target.boot)
            {
                self.fail(panels::STALE.into());
                cx.notify();
                return;
            }
            match phase {
                Phase::Pending if existing.is_some_and(|entry| entry.value.started.is_none()) => {
                    self.wait_to_rerun(project, *id, invocation, view.clone(), None, cx);
                    return;
                }
                Phase::Pending => return,
                Phase::Ready(PanelStatus::Running) if matches!(super::server::connection(cx), Some(super::server::Connection::Running { boot }) if boot == target.boot) =>
                {
                    let answer = view
                        .read(cx)
                        .server_view()
                        .unwrap()
                        .panel_control(Control::Stop);
                    match answer {
                        Ok(answer) => self.wait_to_rerun(
                            project,
                            *id,
                            invocation,
                            view.clone(),
                            Some(answer),
                            cx,
                        ),
                        Err(error) => self.fail(error),
                    }
                    return;
                }
                Phase::Ready(PanelStatus::Unverified) => {
                    self.fail("Previous Run cleanup could not be verified.".into());
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        let previous = previous.filter(|(_, _, _, phase, _)| !matches!(phase, Phase::Refused(_)));
        let look = Look::of(&self.settings, self.theme);
        let started = panels::open(
            &command,
            &invocation.cwd,
            PanelKind::Run,
            previous.as_ref().map(|(_, _, target, _, _)| *target),
            look,
            cx,
        );
        self.remember_invocation(project, &invocation);
        let (view, state, previous_server_view) = match started {
            Ok(view) => {
                Self::hear_terminal_input(&view, cx);
                (
                    Some(view),
                    run::State::Running,
                    previous.map(|(_, view, _, _, _)| view),
                )
            }
            Err(reason) => {
                self.fail(self.ui().notice_run_failed(&invocation.line, &reason));
                if previous.is_some() {
                    cx.notify();
                    return;
                }
                (None, run::State::Failed { reason }, None)
            }
        };
        self.runs.entry(project).or_default().insert(
            invocation.clone(),
            Run {
                line: invocation.line,
                view,
                state,
                restart: None,
                previous_server_view,
                started: Some(Instant::now()),
                ended: None,
                shown: 0,
            },
        );
        self.save_server_panels(project, cx);
        cx.notify();
    }

    fn wait_to_rerun(
        &mut self,
        project: ProjectId,
        id: u64,
        invocation: run::tabs::Invocation,
        view: Entity<TerminalTab>,
        answer: Option<tokio::sync::oneshot::Receiver<Result<(), String>>>,
        cx: &mut Context<Self>,
    ) {
        let task = cx.spawn(async move |root, cx| {
            let attaching = answer.is_none();
            if let Some(answer) = answer {
                let _ = answer.await;
            }
            let deadline = Instant::now() + Duration::from_secs(8);
            let retry = loop {
                let phase = cx.update(|cx| {
                    view.read(cx)
                        .server_view()
                        .and_then(|remote| remote.panel())
                        .map(|(_, phase)| phase)
                });
                match phase {
                    Some(Phase::Ready(PanelStatus::Finished { .. } | PanelStatus::Stopped)) => {
                        break true;
                    }
                    Some(Phase::Ready(PanelStatus::Running)) if attaching => break true,
                    Some(Phase::Pending | Phase::Ready(PanelStatus::Running))
                        if Instant::now() < deadline => {}
                    _ => break false,
                }
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
            };
            let _ = root.update(cx, |root, cx| {
                if let Some(entry) = root
                    .runs
                    .get_mut(&project)
                    .and_then(|tabs| tabs.entries_mut().iter_mut().find(|entry| entry.id == id))
                    && entry.value.view.as_ref() == Some(&view)
                {
                    entry.value.restart.take();
                    if retry {
                        root.start_server_invocation(project, invocation, cx);
                    } else {
                        root.warn("Previous Run cleanup could not be verified.".into());
                        cx.notify();
                    }
                }
            });
        });
        if let Some(entry) = self
            .runs
            .get_mut(&project)
            .and_then(|tabs| tabs.entries_mut().iter_mut().find(|entry| entry.id == id))
        {
            entry.value.restart = Some(task);
        }
    }

    fn remember_invocation(&mut self, project: ProjectId, invocation: &run::tabs::Invocation) {
        let line = if invocation.task.is_some() {
            format!(
                "cd {} && {}",
                run::source::shell_line(&[invocation.cwd.to_string_lossy().into_owned()]),
                invocation.line
            )
        } else {
            invocation.line.clone()
        };
        self.remember_command(project, &line);
    }

    fn release_run_view(&self, view: &Entity<TerminalTab>, cx: &mut Context<Self>) {
        if !self.close_remote_terminal(view, cx) {
            view.update(cx, |view, cx| view.hang_up_for_quit(cx));
        }
    }

    /// Run the last command of the project in front, if it has one.
    pub(crate) fn rerun(&mut self, cx: &mut Context<Self>) {
        if super::server::modes(cx).0 == Some(Mode::ExperimentalServer) {
            self.restore_server_panels(cx);
            if !panels::restored(cx) {
                self.warn("Run terminals are not ready to restore.".into());
                cx.notify();
                return;
            }
        }
        let Some(project) = self.active_project else {
            return;
        };
        if let Some(invocation) = self
            .runs
            .get(&project)
            .and_then(|tabs| tabs.active())
            .map(|entry| entry.invocation.clone())
        {
            self.start_invocation(project, invocation, cx);
        } else if let Some(line) = self.last_command() {
            self.start_run(line, cx);
        }
    }

    /// What Run repeats: the run on screen, or the last one this project
    /// was asked to make.
    pub(crate) fn last_command(&self) -> Option<String> {
        let project = self.active_project?;
        if let Some(run) = self.active_run() {
            return Some(run.line.clone());
        }
        self.commands.get(&project)?.last.clone()
    }

    /// Keep a command with its project, in the window and on the disk.
    ///
    /// The map is the cache the panel reads every frame — the shape
    /// `panel_state` has, and for the same reason — and `.guild/` is
    /// where it survives a restart.
    fn remember_command(&mut self, project: ProjectId, line: &str) {
        let commands = self.commands.entry(project).or_default();
        commands.remember(line);
        let commands = commands.clone();

        let Some(path) = self.desk.project(project).map(|p| p.path.clone()) else {
            return;
        };
        let mut state = guild_session::project_state::load(&path);
        state.commands = commands;
        if let Err(err) = guild_session::project_state::save(&path, &state) {
            tracing::warn!(project = %path.display(), %err, "the command was not remembered");
        }
    }

    /// Stop the run in front, and keep what it printed.
    ///
    /// **The terminal is not dropped.** The first version of this dropped
    /// it — the emulator owns the pty and its `Drop` kills and reaps, so
    /// the process did die — and the panel went blank in the same breath:
    /// a person presses Stop while *reading* the output, and taking it
    /// away is a worse answer than not stopping at all. The window
    /// showed it within a minute of the button existing. The process is
    /// killed through the terminal instead, which keeps the grid.
    ///
    /// It says *stopped*, which is ours to know because we are what
    /// stopped it: task 0 measured the alternative, and a killed process
    /// reports exit code 1 — exactly what a command that genuinely failed
    /// with 1 reports.
    pub(crate) fn stop_run(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.active_project else {
            return;
        };
        if let Some(entry) = self
            .runs
            .get_mut(&project)
            .and_then(|tabs| tabs.active_mut())
            && entry.value.restart.take().is_some()
        {
            cx.notify();
        }
        let Some(view) = self
            .runs
            .get(&project)
            .and_then(|tabs| tabs.active())
            .map(|entry| &entry.value)
            .and_then(|run| (!run.state.is_over()).then(|| run.view.clone()).flatten())
        else {
            return;
        };
        if let Some(remote) = view.read(cx).server_view() {
            match remote.panel_control(Control::Stop) {
                Ok(answer) => cx
                    .spawn(async move |root, cx| {
                        if let Ok(Err(reason)) = answer.await {
                            let _ = root.update(cx, |root, cx| {
                                root.warn(reason);
                                cx.notify();
                            });
                        }
                    })
                    .detach(),
                Err(reason) => {
                    self.warn(reason);
                    cx.notify();
                }
            }
            return;
        }
        view.update(cx, |terminal, cx| {
            terminal.stop(cx);
            terminal.hang_up_for_quit(cx);
        });

        let Some(run) = self
            .runs
            .get_mut(&project)
            .and_then(|tabs| tabs.active_mut())
            .map(|entry| &mut entry.value)
        else {
            return;
        };
        run.state = match view.read(cx).job_completion() {
            Some(Err(reason)) => run::State::Failed { reason },
            _ => run::State::Stopped,
        };
        run.ended = Some(Instant::now());
        cx.notify();
    }

    /// Empty the panel's screen and its history, as the terminal's own
    /// `cmd-shift-k` does for a tab.
    pub(crate) fn clear_run(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.active_run().and_then(|run| run.view.clone()) else {
            return;
        };
        view.update(cx, |terminal, cx| terminal.clear(cx));
        cx.notify();
    }

    /// Ask every live run how it is getting on, on the watch loop's
    /// clock.
    ///
    /// The exit code comes from the child rather than from the pty
    /// closing: the two are different instants, and only one of them
    /// carries a number.
    pub(crate) fn poll_runs(&mut self, cx: &mut Context<Self>) {
        self.restore_server_panels(cx);
        self.poll_panel_launches(cx);
        let mut changed_views = std::collections::BTreeSet::new();
        let mut moved = false;
        let mut failed = Vec::new();
        let mut clock_changed = false;
        let shown_project = self
            .active_project
            .filter(|_| self.tool_is_up(Tool::Output));
        for (project, run) in self.runs.iter_mut().flat_map(|(project, tabs)| {
            tabs.entries_mut()
                .iter_mut()
                .map(move |entry| (*project, &mut entry.value))
        }) {
            if run.state.is_over() {
                continue;
            }
            if let Some((_, phase)) = run
                .view
                .as_ref()
                .and_then(|view| view.read(cx).server_view())
                .and_then(|remote| remote.panel())
            {
                let state = match phase {
                    Phase::Pending => None,
                    Phase::Stale => {
                        run.previous_server_view.take();
                        Some(run::State::Failed {
                            reason: panels::STALE.into(),
                        })
                    }
                    Phase::Ready(status) => {
                        if run.previous_server_view.take().is_some() {
                            changed_views.insert(project);
                        }
                        match status {
                            PanelStatus::Running => None,
                            PanelStatus::Finished { code } => Some(run::State::Finished { code }),
                            PanelStatus::Stopped => Some(run::State::Stopped),
                            PanelStatus::Unverified => Some(run::State::Failed {
                                reason: "Run cleanup could not be verified.".into(),
                            }),
                        }
                    }
                    Phase::Refused(reason) => {
                        failed.push((run.line.clone(), reason.clone()));
                        run.view = run.previous_server_view.take();
                        changed_views.insert(project);
                        moved = true;
                        if run.view.is_some() {
                            continue;
                        }
                        Some(run::State::Failed { reason })
                    }
                };
                if let Some(state) = state {
                    run.state = state;
                    run.ended = Some(Instant::now());
                    moved = true;
                    continue;
                }
            }
            if let Some(view) = &run.view
                && let Some(result) = view.read(cx).job_completion()
            {
                run.state = match result {
                    Ok(status) => run::State::Finished {
                        code: status.exit_code(),
                    },
                    Err(reason) => run::State::Failed { reason },
                };
                run.ended = Some(Instant::now());
                moved = true;
                continue;
            }
            // The clock, and only when the second it shows has changed:
            // a silent `cargo build` writes nothing for a minute, and
            // the elapsed time still has to count.
            if let Some(seconds) = run.taken().map(|taken| taken.as_secs())
                && seconds != run.shown
            {
                run.shown = seconds;
                clock_changed |= shown_project == Some(project);
            }
        }
        for project in changed_views {
            self.save_server_panels(project, cx);
        }
        for (line, reason) in failed {
            self.fail(self.ui().notice_run_failed(&line, &reason));
        }
        if moved {
            cx.notify();
        } else if clock_changed {
            // Elapsed text belongs to Output. Root notification would invalidate
            // every cached region, including unrelated projects and terminals.
            let part = crate::view::region::Part::Dock(self.docks().dock_of(Tool::Output));
            if let Some(region) = self.regions.get(&part) {
                region.update(cx, |_, cx| cx.notify());
            }
        }
    }

    /// Every terminal in the window: the tabs' and the Output panel's.
    ///
    /// One list, because a setting has to reach all of them — a run left
    /// on the old palette after a theme change is the most visible way a
    /// theme can be half applied, and the walk that missed it would be
    /// the walk over tabs alone.
    pub(crate) fn terminals(&self) -> Vec<Entity<TerminalTab>> {
        self.tabs
            .iter()
            .flat_map(crate::Tab::bodies)
            .filter_map(|body| match body {
                crate::Body::Terminal { view, .. } => Some(view.clone()),
                _ => None,
            })
            .chain(
                self.runs
                    .values()
                    .flat_map(|tabs| tabs.entries())
                    .filter_map(|entry| entry.value.view.clone()),
            )
            .chain(
                self.panel_terminals
                    .values()
                    .flat_map(|tabs| tabs.entries().iter().map(|entry| entry.value.clone())),
            )
            .chain(self.terminal_jobs.views())
            .collect()
    }

    /// Ask what this project declares, once, off the window's thread.
    ///
    /// Called when the Output panel is drawn. Discovery reads source files on
    /// a bounded worker and never runs a project executable.
    pub(crate) fn ensure_declared(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        if !self.integrations.external() {
            return;
        }
        if self.declared.contains_key(&project) {
            return;
        }
        let Some(path) = self.desk.project(project).map(|p| p.path.clone()) else {
            return;
        };
        self.discover(project, path, cx);
    }

    /// What the project declares, from the last answer. Empty while it is
    /// being asked for, which is a few milliseconds and reads as a list
    /// that is simply short.
    pub(crate) fn declared_commands(&self, project: ProjectId) -> &[String] {
        match self.declared.get(&project) {
            Some(Declared::Known { lines, .. }) => lines,
            _ => &[],
        }
    }

    pub fn declared_tasks(&self, project: ProjectId) -> &[run::source::Task] {
        match self.declared.get(&project) {
            Some(Declared::Known { tasks, .. }) => tasks,
            _ => &[],
        }
    }

    /// The `justfile` or the `package.json` changed under us — an agent
    /// in the next tab writes them like anything else — so the list is
    /// asked for again.
    pub(crate) fn rediscover(&mut self, project: ProjectId, batch: &Batch, cx: &mut Context<Self>) {
        let dependencies = match self.declared.get(&project) {
            Some(Declared::Asking { dependencies, .. } | Declared::Known { dependencies, .. }) => {
                Some(dependencies)
            }
            None => None,
        };
        let asking = matches!(self.declared.get(&project), Some(Declared::Asking { .. }));
        let declares = batch.files().iter().any(|file| {
            discover::relevant(file)
            || dependencies.is_some_and(|paths| paths.contains(file))
            // A newly found import may change before the in-flight catalogue
            // publishes its dependency set. Supersede that ask as well.
            || asking
        }) || (batch.files().is_empty()
            && batch.directories().iter().any(|directory| {
                dependencies
                    .is_some_and(|paths| paths.iter().any(|path| path.starts_with(directory)))
            }));
        if !declares {
            return;
        }
        let Some(path) = self.desk.project(project).map(|p| p.path.clone()) else {
            return;
        };
        self.discover(project, path, cx);
        let views: Vec<_> = self
            .tabs
            .iter()
            .filter(|t| t.project == project)
            .flat_map(crate::Tab::bodies)
            .filter_map(|body| match body {
                crate::Body::File {
                    tab,
                    origin: crate::Origin::Project,
                    ..
                } => Some(tab.clone()),
                _ => None,
            })
            .collect();
        for view in views {
            view.update(cx, |file, cx| file.discover_tasks(cx));
        }
    }

    /// One ask, on a thread, landing back on the window.
    fn discover(&mut self, project: ProjectId, path: PathBuf, cx: &mut Context<Self>) {
        let generation = match self.declared.get(&project) {
            Some(
                Declared::Asking { generation: g, .. } | Declared::Known { generation: g, .. },
            ) => g + 1,
            None => 1,
        };
        let dependencies = match self.declared.remove(&project) {
            Some(Declared::Asking { dependencies, .. } | Declared::Known { dependencies, .. }) => {
                dependencies
            }
            None => Default::default(),
        };
        self.declared.insert(
            project,
            Declared::Asking {
                generation,
                dependencies,
            },
        );
        cx.spawn(async move |root, cx| {
            let catalogue = cx
                .background_executor()
                .spawn(async move { discover::catalogue(&path) })
                .await;
            root.update(cx, |root, cx| {
                if !matches!(root.declared.get(&project), Some(Declared::Asking { generation: g, .. }) if *g == generation) || root.desk.project(project).is_none() { return; }
                let discover::Catalogue { tasks, dependencies, .. } = catalogue;
                let lines = tasks.iter().map(run::source::Task::chooser_label).collect();
                root.declared.insert(project, Declared::Known { generation, lines, tasks, dependencies });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Kill every process the window owns, before it goes.
    ///
    /// **A run outlived `cmd-q`.** GPUI's quit is `NSApplication
    /// terminate:`, and nothing guarantees an entity is dropped on the
    /// way out — so the `Drop` that owns the pty never ran, and `just
    /// slow` was still counting with no window to show it. The window
    /// showed it the first time the panel could start something long
    /// enough to notice.
    ///
    /// Every terminal, not only the runs: a tab's `claude` has always had
    /// the same hole, and it is worse there — an orphan mid-turn goes on
    /// spending money with nothing to read it. `--resume` is the way back
    /// to that conversation, and it starts a new process anyway.
    pub(crate) fn stop_every_process(&mut self, cx: &mut Context<Self>) {
        self.scoped_settings.stopped = true;
        if self.take_confirmed_agent_chimes(cx) {
            self.sound_player.play("Glass");
        }
        for tabs in self.runs.values_mut() {
            for entry in tabs.entries_mut() {
                entry.value.restart.take();
            }
        }
        // Drop cancels and joins the clone before application shutdown.
        self.clone_project = None;
        self.terminal_jobs.shutdown(cx);
        // A hangup, as a terminal closing gives, not Stop's SIGKILL: a
        // shell passes it to its jobs, and a job put in the background —
        // `npm run dev &` — no longer outlives Guild. M5.14 review.
        for view in self.terminals() {
            view.update(cx, |terminal, cx| terminal.hang_up_for_quit(cx));
        }
        // The language servers go the same way, and they are the
        // heaviest thing the window starts.
        self.stop_every_server();
        // And every search thread, which is a walk of a tree nobody is
        // waiting for any more.
        self.stop_every_search();
        // And every index thread, and a popup's walk — a thread too. M8.9.
        self.stop_every_index();
        self.picker = None;
        // And the IDE socket, whose `Drop` takes the lock file with it:
        // a lock naming a port nothing listens on is a `claude` that
        // fails to connect and says nothing about why.
        self.ide = None;
    }

    /// Forget a project's run when the project is closed: the emulator's
    /// `Drop` kills the process, so nobody has to find `just check` in
    /// Activity Monitor.
    pub(crate) fn forget_run(&mut self, project: ProjectId, cx: &mut Context<Self>) {
        if let Some(tabs) = self.runs.remove(&project) {
            for entry in tabs.entries() {
                for view in entry
                    .value
                    .view
                    .iter()
                    .chain(entry.value.previous_server_view.iter())
                {
                    self.release_run_view(view, cx);
                }
            }
            self.save_server_panels(project, cx);
        }
    }
}

impl Root {
    /// What the Run action and button do: run the last command, or open
    /// the list when there is not one yet.
    ///
    /// **Never a refusal.** A gesture that returns silently is the shape
    /// of bug `cmd-k` shipped with — the button greyed itself and
    /// explained in a tooltip, and the stroke did neither.
    pub(crate) fn run_or_choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // You pressed run: you want to see it.
        self.reveal_tool(Tool::Output, cx);
        match self.last_command() {
            Some(_) => self.rerun(cx),
            None => self.open_run_picker(window, cx),
        }
    }

    /// Open the list, or close it if it is what is open.
    pub(crate) fn toggle_run_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.picker.as_ref().map(|open| &open.holds),
            Some(Holds::Run)
        ) {
            self.close_picker(Focus::Back, window, cx);
            return;
        }
        self.open_run_picker(window, cx);
    }

    /// The list, hanging from the command. Its keys are its own card's —
    /// without the focus a letter typed at it would reach the terminal
    /// behind — and a row is lit from the moment it opens, because `enter`
    /// is the gesture this list exists for.
    fn open_run_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = self.active_project {
            self.ensure_declared(project, cx);
        }
        self.open_picker(
            Holds::Run,
            self.active_project,
            Scroll::children(),
            window,
            cx,
        );
    }

    /// The rows the list is showing: what was typed, what was run here,
    /// what the project declares.
    pub(crate) fn run_rows(&self) -> Vec<run::Row> {
        if !matches!(
            self.picker.as_ref().map(|open| &open.holds),
            Some(Holds::Run)
        ) {
            return Vec::new();
        }
        let Some(project) = self.active_project else {
            return Vec::new();
        };
        let recent = self
            .commands
            .get(&project)
            .map(|commands| commands.recent.clone())
            .unwrap_or_default();
        run::rows(
            self.picker_query(),
            &recent,
            self.declared_commands(project),
        )
    }

    /// `enter`, and a click on a row: run it. The focus goes back to what
    /// the list was opened over — a run opens nothing that would take it.
    pub(crate) fn run_take(
        &mut self,
        row: usize,
        _take: Take,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(line) = self.run_rows().get(row).map(|row| row.line.clone()) else {
            return;
        };
        self.close_picker(Focus::Back, window, cx);
        if let Some(project) = self.active_project
            && let Some(task) = self
                .declared_tasks(project)
                .iter()
                .find(|task| task.chooser_label() == line)
                .cloned()
        {
            self.open_file(&task.identity.source, window, cx);
            if let Some(crate::Body::File { tab, .. }) = self.active_body() {
                let view = tab.clone();
                view.update(cx, |file, cx| {
                    file.activate_task(vec![task], false, window, cx)
                });
            }
            return;
        }
        self.start_run(line, cx);
    }
}

impl Root {
    /// The handlers for the Output panel's run, and clearing a terminal.
    ///
    /// One of seven binders the window's `render` pipes its root element
    /// through. They were one chain of sixty-nine in `root::render`, and
    /// M8.8 cut six branches that each had to add to it — one file, one
    /// conflict site, six times. A handler now goes in the file that owns
    /// the subject, beside the method it calls.
    pub(crate) fn bind_run(&self, root: gpui::Div, cx: &mut Context<Root>) -> gpui::Div {
        root.on_action(
            cx.listener(|root, _: &crate::actions::Run, window, cx| root.run_or_choose(window, cx)),
        )
        .on_action(cx.listener(|root, _: &StopRun, _window, cx| root.stop_run(cx)))
        .on_action(cx.listener(|root, _: &ClearRun, _window, cx| root.clear_run(cx)))
        .on_action(cx.listener(|root, _: &ClearTerminal, _window, cx| root.clear_terminal(cx)))
    }
}
