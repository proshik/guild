use super::{
    Actor, App, Attachment, Backend, Client, Connection, Error, Remote, Request, Slot, TerminalId,
    UNAVAILABLE, Uuid, connection,
};
use crate::terminal::{
    palette::Palette,
    view::{Look, StartSize, TerminalTab, server_view},
};
use crate::{Root, root::run::Run, run::tabs::Invocation};
use gpui::{Context, Entity};
use guild_session::{
    ProjectId,
    server::local::{Mode, StateDirectory},
    store::{Normalise, Store},
};
use guild_session::{
    SessionId,
    network::Scope,
    server::client::{Command, PanelKind, PanelLaunch, PanelStatus, TerminalProxy},
};
use portable_pty::CommandBuilder;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use std::{path::Path, sync::Arc, time::Instant};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub(crate) struct Target {
    pub boot: Uuid,
    pub terminal: TerminalId,
}

pub(in crate::root) const STALE: &str = "The terminal belonged to a previous server.";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Phase {
    Pending,
    Ready(PanelStatus),
    Refused(String),
    Stale,
}

pub(crate) enum Control {
    Stop,
    Clear,
}

impl Remote {
    pub(crate) fn panel(&self) -> Option<(Target, Phase)> {
        self.slot.dock_panel.lock().unwrap().clone()
    }

    pub(crate) fn panel_control(
        &self,
        control: Control,
    ) -> Result<tokio::sync::oneshot::Receiver<Result<(), String>>, String> {
        let (target, _) = self.panel().ok_or_else(|| UNAVAILABLE.to_owned())?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.requests
            .try_send(Request::PanelControl(target, control, tx))
            .map_err(|_| UNAVAILABLE.to_owned())?;
        Ok(rx)
    }
}

pub(in crate::root) fn open(
    builder: &CommandBuilder,
    cwd: &Path,
    kind: PanelKind,
    previous: Option<Target>,
    look: Look,
    cx: &mut App,
) -> Result<Entity<TerminalTab>, String> {
    let Some(Connection::Running { boot }) = connection(cx) else {
        return Err(UNAVAILABLE.into());
    };
    if previous.is_some_and(|old| old.boot != boot) {
        return Err(STALE.into());
    }
    let target = Target {
        boot,
        terminal: TerminalId {
            session: previous.map_or_else(SessionId::new, |old| old.terminal.session),
            generation: Uuid::new_v4(),
        },
    };
    let (program, args) = builder.get_argv().split_first().expect("a shell command");
    let args = args
        .iter()
        .map(|arg| {
            arg.to_str()
                .map(str::to_owned)
                .ok_or_else(|| "A shell argument is not UTF-8.".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let start = StartSize::default();
    let size = start.get();
    let scope = match kind {
        PanelKind::Shell => Scope::Terminal,
        PanelKind::Run => Scope::Tools,
    };
    let proxy = crate::network::policy(scope).map_err(str::to_owned)?;
    let launch = PanelLaunch {
        boot,
        terminal: target.terminal,
        kind,
        previous: previous.map(|old| old.terminal),
        command: Command {
            name: match kind {
                PanelKind::Shell => "Shell",
                PanelKind::Run => "Run",
            }
            .into(),
            session: Some(target.terminal.session),
            program: program.into(),
            args,
            cwd: cwd.into(),
            path: None,
            geometry: [size.cols as u16, size.rows as u16],
            display: Palette::new(look.theme).display(None),
            proxy: proxy.as_ref().map(TerminalProxy::new),
        },
        env: builder
            .iter_full_env_as_str()
            .filter(|(key, _)| !key.starts_with("GUILD_"))
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
    };
    view(target, Some(Box::new(launch)), cwd, look, cx)
}

#[cfg(test)]
thread_local! {
    pub(super) static LOSE_NEXT_LAUNCH_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn view(
    target: Target,
    launch: Option<Box<PanelLaunch>>,
    cwd: &Path,
    look: Look,
    cx: &mut App,
) -> Result<Entity<TerminalTab>, String> {
    let worker = cx
        .try_global::<Backend>()
        .and_then(|backend| backend.worker.as_ref())
        .ok_or_else(|| UNAVAILABLE.to_owned())?;
    let remote = worker.open_view(|slot| {
        *slot.dock_panel.lock().unwrap() = Some((target, Phase::Pending));
        #[cfg(test)]
        if launch.is_some() && LOSE_NEXT_LAUNCH_REPLY.replace(false) {
            slot.lose_panel_launch_reply
                .store(true, super::Ordering::Release);
        }
        Request::PanelOpen(target, launch, slot)
    })?;
    Ok(server_view(remote, cwd, look, &StartSize::default(), cx))
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub(super) struct SavedViews(BTreeMap<ProjectId, SavedProject>);
impl Normalise for SavedViews {}

#[derive(Clone, Deserialize, Serialize)]
struct SavedProject {
    path: PathBuf,
    shells: Option<SavedTabs<SavedShell>>,
    runs: SavedTabs<SavedRun>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedTabs<T> {
    entries: Vec<T>,
    selected: Option<usize>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedShell {
    target: Target,
    cwd: PathBuf,
}

#[derive(Clone, Deserialize, Serialize)]
struct SavedRun {
    invocation: Invocation,
    target: Target,
    previous: Option<Target>,
}

pub(super) fn store(state: &StateDirectory) -> Store<SavedViews> {
    Store::new(state.path().join("dock-runtime-views.json"))
}

pub(in crate::root) fn restored(cx: &App) -> bool {
    cx.try_global::<Backend>()
        .is_some_and(|backend| backend.panels_restored)
}

fn target(view: &Entity<TerminalTab>, cx: &App) -> Option<Target> {
    let (target, phase) = view.read(cx).server_view()?.panel()?;
    (!matches!(phase, Phase::Refused(_))).then_some(target)
}

impl Root {
    pub(in crate::root) fn wait_for_server_close(
        &self,
        views: &[Entity<TerminalTab>],
        done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let remotes: Vec<_> = views
            .iter()
            .filter_map(|view| {
                let remote = view.read(cx).server_view()?;
                remote
                    .panel()
                    .is_none_or(|(_, phase)| !matches!(phase, Phase::Refused(_) | Phase::Stale))
                    .then_some(remote)
            })
            .collect();
        if remotes
            .iter()
            .any(|remote| remote.slot.close_deadline().is_some())
        {
            return true;
        }
        let answers: Vec<_> = remotes.into_iter().filter_map(Remote::close).collect();
        if answers.is_empty() {
            return false;
        }
        let held = views.to_vec();
        cx.spawn(async move |root, cx| {
            let mut failure = None;
            for answer in answers {
                if let Err(error) = answer
                    .await
                    .unwrap_or_else(|_| Err(super::CLOSE_UNKNOWN.into()))
                {
                    failure = Some(error);
                }
            }
            let _ = root.update(cx, |root, cx| {
                drop(held);
                if let Some(error) = failure {
                    root.warn(error);
                    cx.notify();
                } else {
                    done(root, cx);
                }
            });
        })
        .detach();
        true
    }

    pub(in crate::root) fn dock_runtime_views_of(
        &self,
        project: ProjectId,
    ) -> Vec<Entity<TerminalTab>> {
        self.panel_terminals
            .get(&project)
            .into_iter()
            .flat_map(|tabs| tabs.entries().iter().map(|entry| entry.value.clone()))
            .chain(self.runs.get(&project).into_iter().flat_map(|tabs| {
                tabs.entries().iter().flat_map(|entry| {
                    entry
                        .value
                        .view
                        .iter()
                        .chain(entry.value.previous_server_view.iter())
                        .cloned()
                })
            }))
            .collect()
    }

    pub(in crate::root) fn saved_panel_targets(&self, project: ProjectId, cx: &App) -> bool {
        cx.try_global::<Backend>()
            .and_then(|backend| backend.startup.panel_views.0.get(&project))
            .is_some_and(|saved| {
                !saved.runs.entries.is_empty()
                    || saved
                        .shells
                        .as_ref()
                        .is_some_and(|shells| !shells.entries.is_empty())
            })
    }

    pub(in crate::root) fn restore_server_panels(&mut self, cx: &mut Context<Self>) {
        let Some(Connection::Running { boot }) = connection(cx) else {
            return;
        };
        let backend = cx.global::<Backend>();
        if backend.panels_restored {
            return;
        }
        let Some(worker) = &backend.worker else {
            return;
        };
        let saved = backend.startup.panel_views.0.clone();
        let mut remotes = std::collections::HashMap::new();
        let mut attachments = Vec::new();
        for (project, saved) in &saved {
            if !self
                .desk
                .project(*project)
                .is_some_and(|p| p.path == saved.path)
            {
                continue;
            }
            let targets = saved
                .shells
                .iter()
                .flat_map(|shells| {
                    shells
                        .entries
                        .iter()
                        .map(|shell| shell.target)
                        .filter(|target| target.boot == boot)
                })
                .chain(saved.runs.entries.iter().flat_map(|run| {
                    std::iter::once(run.target).chain(run.previous.filter(|old| old.boot == boot))
                }));
            for target in targets {
                remotes.entry(target).or_insert_with(|| {
                    let slot = Arc::new(Slot::default());
                    *slot.dock_panel.lock().unwrap() = Some((target, Phase::Pending));
                    attachments.push((target, slot.clone()));
                    worker.remote(slot)
                });
            }
        }
        if !attachments.is_empty()
            && worker
                .requests
                .try_send(Request::RestorePanels(attachments))
                .is_err()
        {
            return;
        }
        cx.global_mut::<Backend>().panels_restored = true;
        let mut attach = |target, cwd: &Path, look, cx: &mut App| {
            let remote = remotes.remove(&target)?;
            Some(server_view(remote, cwd, look, &StartSize::default(), cx))
        };
        for (project, saved) in saved {
            if !self
                .desk
                .project(project)
                .is_some_and(|p| p.path == saved.path)
            {
                continue;
            }
            let look = || Look::of(&self.settings, self.theme);
            if let Some(shells) = saved.shells {
                let mut tabs = crate::terminal_panel::TerminalTabs::default();
                let mut selected = None;
                for (index, shell) in shells.entries.into_iter().enumerate() {
                    if let Some(shell) = attach(shell.target, &shell.cwd, look(), cx) {
                        Self::hear_terminal_input(&shell, cx);
                        let id = tabs.add(shell);
                        if Some(index) == shells.selected {
                            selected = Some(id);
                        }
                    }
                }
                if let Some(id) = selected {
                    tabs.select(id);
                }
                self.panel_terminals.insert(project, tabs);
                self.panel_terminal_front = None;
            }
            let mut tabs = crate::run::tabs::RunTabs::default();
            let mut selected = None;
            let selected_index = saved.runs.selected;
            for (index, saved) in saved.runs.entries.into_iter().enumerate() {
                let Some(current) = attach(saved.target, &saved.invocation.cwd, look(), cx) else {
                    continue;
                };
                Self::hear_terminal_input(&current, cx);
                let previous = saved
                    .previous
                    .and_then(|previous| attach(previous, &saved.invocation.cwd, look(), cx));
                if let Some(previous) = &previous {
                    Self::hear_terminal_input(previous, cx);
                }
                let entry = Run::restored_server(saved.invocation.line.clone(), current, previous);
                let id = tabs.insert(saved.invocation, entry);
                if Some(index) == selected_index {
                    selected = Some(id);
                }
            }
            if let Some(id) = selected {
                tabs.select(id);
            }
            if !tabs.entries().is_empty() {
                self.runs.insert(project, tabs);
            }
        }
        cx.notify();
    }

    pub(in crate::root) fn save_server_panels(
        &mut self,
        project: ProjectId,
        cx: &mut Context<Self>,
    ) {
        if super::modes(cx).0 != Some(Mode::ExperimentalServer) || !restored(cx) {
            return;
        }
        let Some(path) = self.desk.project(project).map(|p| p.path.clone()) else {
            return;
        };
        let shells = self.panel_terminals.get(&project).map(|tabs| {
            let mut selected = None;
            let mut entries = Vec::new();
            for entry in tabs.entries() {
                let Some(target) = target(&entry.value, cx) else {
                    continue;
                };
                if tabs.active().is_some_and(|active| active.id == entry.id) {
                    selected = Some(entries.len());
                }
                entries.push(SavedShell {
                    target,
                    cwd: entry.value.read(cx).cwd().to_owned(),
                });
            }
            SavedTabs { entries, selected }
        });
        let mut runs = SavedTabs {
            entries: Vec::new(),
            selected: None,
        };
        if let Some(tabs) = self.runs.get(&project) {
            for entry in tabs.entries() {
                let previous = entry
                    .value
                    .previous_server_view
                    .as_ref()
                    .and_then(|view| target(view, cx));
                let current = entry.value.view.as_ref().and_then(|view| target(view, cx));
                let Some(target) = current.or(previous) else {
                    continue;
                };
                if tabs.active().is_some_and(|active| active.id == entry.id) {
                    runs.selected = Some(runs.entries.len());
                }
                runs.entries.push(SavedRun {
                    invocation: entry.invocation.clone(),
                    target,
                    previous: previous.filter(|old| *old != target),
                });
            }
        }
        let backend = cx.global_mut::<Backend>();
        if shells.is_none() && runs.entries.is_empty() {
            backend.startup.panel_views.0.remove(&project);
        } else {
            backend
                .startup
                .panel_views
                .0
                .insert(project, SavedProject { path, shells, runs });
        }
        if let Err(error) = store(&backend.startup.state).save_soon(&backend.startup.panel_views) {
            self.warn(error.to_string());
        }
    }
}

impl Actor {
    pub(super) fn open_panel(
        &mut self,
        client: Option<&mut Client>,
        target: Target,
        launch: Option<Box<PanelLaunch>>,
        slot: Arc<Slot>,
    ) -> Result<(), Error> {
        let is_launch = launch.is_some();
        if is_launch && slot.close_deadline().is_some() {
            slot.finish_close(Ok(()));
            return Ok(());
        }
        if Arc::strong_count(&slot) == 1 && slot.close_deadline().is_none() {
            return Ok(());
        }
        let mut result = Ok(());
        if let Some(launch) = launch {
            let Some(client) = client else {
                slot.panel_phase(Phase::Refused(UNAVAILABLE.into()));
                return Ok(());
            };
            if client.endpoint().boot != target.boot {
                slot.panel_phase(Phase::Stale);
                return Ok(());
            }
            result = client.open_panel(&launch);
            #[cfg(test)]
            if result.is_ok() && slot.lose_panel_launch_reply.load(super::Ordering::Acquire) {
                result = Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset).into());
            }
            if let Err(error) = &result
                && error.definite_refusal()
            {
                slot.panel_phase(Phase::Refused(error.to_string()));
                return Ok(());
            }
        }
        self.views.push(Attachment {
            session: target.terminal.session,
            terminal: Some((target.boot, target.terminal)),
            open_boot: None,
            agent: None,
            lookup: None,
            startup: None,
            notification: None,
            overlays_at: None,
            slot,
            projection: Default::default(),
            fit: None,
        });
        self.heartbeat = Instant::now();
        result
    }

    pub(super) fn refresh_panels(&self, client: &mut Client) -> Result<(), Error> {
        for view in &self.views {
            let panel = view.slot.dock_panel.lock().unwrap().clone();
            let Some((target, phase)) = panel else {
                continue;
            };
            if view.slot.close_deadline().is_some() {
                continue;
            }
            if client.endpoint().boot != target.boot {
                view.slot.panel_phase(Phase::Stale);
                continue;
            }
            if !matches!(phase, Phase::Pending | Phase::Ready(PanelStatus::Running)) {
                continue;
            }
            let phase = match client.panel_status(target.boot, target.terminal) {
                Ok(status) => Phase::Ready(status),
                Err(error) if error.code(guild_session::server::rpc::TERMINAL_NOT_FOUND) => {
                    Phase::Refused(error.to_string())
                }
                Err(error) => return Err(error),
            };
            view.slot.panel_phase(phase);
        }
        Ok(())
    }
}

impl Slot {
    fn panel_phase(&self, next: Phase) {
        let changed = {
            let mut panel = self.dock_panel.lock().unwrap();
            let (_, phase) = panel.as_mut().expect("dock terminal slot");
            if *phase == next {
                return;
            }
            *phase = next.clone();
            next
        };
        if let Some(error) = match &changed {
            Phase::Refused(error) => Some(error.clone()),
            Phase::Stale => Some(STALE.into()),
            _ => None,
        } {
            self.finish_close(Ok(()));
            self.publish(None, false, Some(error), Vec::new());
        } else {
            let mut snapshot = self.view.lock().unwrap();
            snapshot.exited = matches!(
                changed,
                Phase::Ready(PanelStatus::Finished { .. } | PanelStatus::Stopped)
            );
            snapshot.changed = true;
            snapshot.generation = snapshot.generation.wrapping_add(1);
            self.changed.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root::server::{CloseIntent, CloseState};

    #[test]
    fn a_definite_launch_refusal_settles_a_concurrent_close() {
        let (answer, mut result) = tokio::sync::oneshot::channel();
        let slot = Slot::default();
        *slot.dock_panel.lock().unwrap() = Some((
            Target {
                boot: Uuid::new_v4(),
                terminal: TerminalId {
                    session: SessionId::new(),
                    generation: Uuid::new_v4(),
                },
            },
            Phase::Pending,
        ));
        *slot.close.lock().unwrap() = CloseState::Pending(CloseIntent {
            deadline: Instant::now(),
            attempted: false,
            answer,
        });

        slot.panel_phase(Phase::Refused("launch refused".into()));

        assert_eq!(result.try_recv(), Ok(Ok(())));
    }
}
