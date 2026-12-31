//! Local server startup and the ordered Desktop connection worker.

mod commands;
pub(crate) mod panels;
use crate::terminal::view::TerminalTab;
use gpui::{App, Entity, Global, WeakEntity};
use guild_session::{
    HarnessKind, SessionId, SessionRecord, Settings, WorkspaceId,
    server::{
        client::{
            AgentDelivery, AgentNotification, AgentReceipt, AgentReconnect, AgentSnapshot,
            AgentStatus, AgentSubmission, Client, Command, Display, Error, Inventory, JobArchive,
            JobScope, JobStart, JobView, ManagedAgent, RetryTarget, TerminalId, WorkSnapshot,
        },
        handshake::Endpoint,
        ide::Event,
        lifetime::{Choice as LifetimeChoice, Saved},
        local::{DesktopWriter, LeaseError, Mode, RuntimeLease, StateDirectory},
        receipts::OperationId,
        rpc,
        screen::{Effect, Projection, Screen},
        socket::SocketPath,
    },
    transport::Stop,
};
use guild_terminal::terminal::emulator::CleanupReceipt;
use std::{
    collections::VecDeque,
    io,
    path::Path,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, oneshot, watch};
use uuid::Uuid;

const TICK: Duration = Duration::from_millis(32);
const BACKOFF: Duration = Duration::from_millis(250);
const STARTUP: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(6);
pub(super) const CLOSE_UNKNOWN: &str =
    "The session server could not confirm that the terminal closed.";
const BUNDLE_REPLACEMENT_WAIT: Duration = Duration::from_secs(75);

type InitialConnection = (Client, Arc<Stop>);

/// State qualification takes place before reading any writable preferences.
pub struct DesktopStartup {
    connected: Option<InitialConnection>,
    next_mode: Option<Mode>,
    initial_lifetime: LifetimeChoice,
    state: StateDirectory,
    writer: Arc<DesktopWriter>,
    mode: Result<Mode, io::Error>,
    runtime: Option<Result<RuntimeLease, LeaseError>>,
    panel_views: panels::SavedViews,
}

impl DesktopStartup {
    /// Take the Desktop writer before loading settings or layouts.
    pub fn qualify(path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Self::prepare(path, None)
    }

    pub fn from_menu(path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        use std::io::{IsTerminal, Read};
        if std::io::stdin().is_terminal() {
            return Err("Open Guild requires a private ticket".into());
        }
        let mut bytes = [0; 72];
        std::io::stdin().read_exact(&mut bytes)?;
        let boot = Uuid::try_parse_ascii(&bytes[..36])?;
        let ticket = Uuid::try_parse_ascii(&bytes[36..])?;
        Self::prepare(path, Some((boot, ticket)))
    }

    fn prepare(
        path: &Path,
        menu: Option<(Uuid, Uuid)>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let state = StateDirectory::open(path)?;
        let writer = state.writer()?;
        let saved = writer.mode();
        let next_mode = saved.as_ref().ok().copied();
        let (mode, connected) = if let Some((boot, ticket)) = menu {
            let stop = Stop::new()?;
            let socket = SocketPath::new(&state, Path::new("/tmp"))?;
            let expected = Endpoint::local(&state, env!("CARGO_PKG_VERSION"))?;
            let client = Client::connect_only(
                &socket,
                &expected.identity,
                writer.generation(),
                stop.clone(),
                Some(boot),
                Some(ticket),
            )?;
            (Ok(Mode::ExperimentalServer), Some((client, stop)))
        } else {
            (saved, None)
        };
        let initial_lifetime = state.lifetime().unwrap_or_default().choice;
        let runtime = matches!(mode, Ok(Mode::Standalone)).then(|| state.runtime());
        let panel_views = if matches!(mode, Ok(Mode::ExperimentalServer)) {
            panels::store(&state).load().unwrap_or_default()
        } else {
            panels::SavedViews::default()
        };
        Ok(Self {
            state,
            panel_views,
            initial_lifetime,
            connected,
            next_mode,
            writer: Arc::new(writer),
            mode,
            runtime,
        })
    }

    /// Hold the same writer generation until the final state queue has drained.
    pub fn writer_guard(&self) -> Arc<DesktopWriter> {
        self.writer.clone()
    }

    /// Install the chosen backend before any restored body can start a process.
    pub fn install(mut self, cx: &mut App) {
        let (worker, error) = match &self.mode {
            Ok(Mode::Standalone) => (None, None),
            Ok(Mode::ExperimentalServer) => {
                match Worker::start(
                    self.state.clone(),
                    self.writer.generation(),
                    self.connected.take(),
                ) {
                    Ok(worker) => (Some(worker), None),
                    Err(error) => (None, Some(error.to_string())),
                }
            }
            Err(error) => (None, Some(error.to_string())),
        };
        let (runtime, error) = match self.runtime.take() {
            None => (None, error),
            Some(Ok(lease)) => (Some(lease), None),
            Some(Err(reason)) => (None, Some(reason.to_string())),
        };
        if let Some(error) = &error {
            tracing::warn!(%error, "terminal backend is unavailable");
        }
        crate::system::set_quit_needs_routing(runtime.is_some() || worker.is_some());
        let next_mode = self.next_mode;
        cx.set_global(Backend {
            startup: self,
            next_mode,
            writing_mode: false,
            checking_runtime: false,
            worker,
            error,
            runtime,
            receipts: Vec::new(),
            views: Vec::new(),
            panels_restored: false,
            draining: false,
        });
    }
}

struct Backend {
    startup: DesktopStartup,
    next_mode: Option<Mode>,
    writing_mode: bool,
    checking_runtime: bool,
    worker: Option<Worker>,
    error: Option<String>,
    runtime: Option<RuntimeLease>,
    receipts: Vec<CleanupReceipt>,
    views: Vec<WeakEntity<TerminalTab>>,
    panels_restored: bool,
    draining: bool,
}
impl Global for Backend {}

pub(crate) fn embedded(cx: &App) -> bool {
    cx.try_global::<Backend>()
        .is_none_or(|backend| !backend.draining && backend.runtime.is_some())
}

pub(crate) fn require_embedded(cx: &App) -> Result<(), crate::terminal::emulator::TerminalError> {
    if embedded(cx) {
        Ok(())
    } else {
        let backend = cx.global::<Backend>();
        Err(crate::terminal::emulator::TerminalError::Backend(
            backend.error.clone().unwrap_or_else(|| UNAVAILABLE.into()),
        ))
    }
}

pub(super) fn can_launch(cx: &App, prompted: bool, configured: bool) -> bool {
    embedded(cx)
        || cx.try_global::<Backend>().is_some_and(|b| {
            !b.draining
                && b.worker.as_ref().is_some_and(|w| {
                    w.launches[usize::from(prompted)].load(Ordering::Acquire)
                        && (!configured || w.launches[2].load(Ordering::Acquire))
                        && matches!(*w.status.borrow(), Connection::Running { .. })
                })
        })
}

pub(crate) fn track_launch(cx: &mut App) -> Option<CleanupReceipt> {
    if !cx.has_global::<Backend>() {
        return None;
    }
    let receipts = &mut cx.global_mut::<Backend>().receipts;
    receipts.retain(|receipt| receipt.settled() != Some(true));
    let receipt = CleanupReceipt::default();
    receipts.push(receipt.clone());
    Some(receipt)
}

pub(crate) fn track_view(view: &Entity<TerminalTab>, cx: &mut App) {
    if cx.has_global::<Backend>() {
        let views = &mut cx.global_mut::<Backend>().views;
        views.retain(|view| view.upgrade().is_some());
        views.push(view.downgrade());
    }
}

fn drain_backend(cx: &mut App) -> Option<Box<dyn FnOnce() -> bool + Send>> {
    cx.try_global::<Backend>()?;
    let backend = cx.global_mut::<Backend>();
    backend.draining = true;
    if let Some(worker) = &mut backend.worker {
        // Seal admission before waiting. The last sender drops only after publication or reconciliation.
        worker.notifications.lock().unwrap().take();
        let drained = worker.notifications_drained.take()?;
        return Some(Box::new(move || {
            if drained.recv_timeout(CLOSE_TIMEOUT) == Err(mpsc::RecvTimeoutError::Disconnected) {
                return true;
            }
            tracing::warn!("notification confirmation did not settle before Desktop quit");
            false
        }));
    }
    let runtime = backend.runtime.take()?;
    let receipts = std::mem::take(&mut backend.receipts);
    let views = std::mem::take(&mut backend.views);
    for view in views.into_iter().filter_map(|view| view.upgrade()) {
        view.update(cx, |view, cx| view.hang_up_for_quit(cx));
    }
    Some(Box::new(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        while receipts.iter().any(|receipt| receipt.settled().is_none())
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        if receipts
            .iter()
            .all(|receipt| receipt.settled() == Some(true))
        {
            match runtime.retire() {
                Ok(()) => return true,
                Err(error) => {
                    tracing::warn!(%error, "could not retire the standalone runtime lease")
                }
            }
        } else {
            tracing::warn!("standalone cleanup could not be verified; keeping the runtime witness");
        }
        false
    }))
}

pub(crate) fn needs_quit_cleanup(cx: &App) -> bool {
    cx.try_global::<Backend>().is_some_and(|backend| {
        backend.draining
            || backend.checking_runtime
            || backend.runtime.is_some()
            || backend.worker.is_some()
    })
}

pub(crate) fn quit_after_backend_cleanup(cx: &mut App) -> bool {
    if !needs_quit_cleanup(cx) {
        return false;
    }
    if writing_lifetime(cx) {
        return true;
    }
    let backend = cx.global_mut::<Backend>();
    if !backend.draining {
        backend.draining = true;
        if !backend.checking_runtime {
            finish_backend_quit(cx);
        }
    }
    true
}

fn finish_backend_quit(cx: &mut App) {
    cx.defer(|cx| {
        let Some(finish) = drain_backend(cx) else {
            crate::flush_then_quit(cx);
            return;
        };
        let task = cx.background_executor().spawn(async move { finish() });
        cx.spawn(async move |cx| {
            task.await;
            cx.update(crate::flush_then_quit);
        })
        .detach();
    });
}

#[cfg(feature = "native-policy-probe")]
pub(crate) fn interrupt_preview_connection(cx: &App) {
    let worker = cx
        .global::<Backend>()
        .worker
        .as_ref()
        .expect("server preview");
    if let Some(stop) = worker.connection.lock().unwrap().as_ref() {
        stop.store(true, Ordering::Release);
    }
}

pub(crate) const UNAVAILABLE: &str =
    "This action is unavailable with the selected terminal backend.";

pub(super) struct Startup {
    pub prompt: Option<String>,
    pub deadline: Option<Instant>,
    pub answer: Option<oneshot::Sender<StartupOutcome>>,
    pub source: Option<Arc<PanelAdmission>>,
}

pub(super) enum StartupOutcome {
    Launched,
    Refused(String),
    Unknown,
}

pub(crate) struct ManagedLaunch {
    pub record: SessionRecord,
    pub settings: Settings,
    pub conversation: guild_session::Conversation,
    previous: Option<AgentReconnect>,
    startup: Option<Startup>,
    retry: Option<(RetryTarget, oneshot::Sender<StartupOutcome>)>,
    pub geometry: [u16; 2],
    display: Display,
    pub network: guild_session::network::Network,
    layout_intent: Option<(Uuid, TerminalId)>,
    layout_write: Option<mpsc::Receiver<Result<(), guild_session::StoreError>>>,
}

impl ManagedLaunch {
    fn command(
        &mut self,
        state: &Path,
        client: &mut Client,
        retry: Option<RetryTarget>,
        deadline: Option<Instant>,
    ) -> Result<
        (
            Command,
            ManagedAgent,
            Option<guild_session::server::client::ManagedOptions>,
        ),
        String,
    > {
        use guild_session::{
            Conversation,
            network::Scope,
            server::client::{ManagedOptions, TerminalProxy},
        };
        use std::os::unix::fs::PermissionsExt as _;

        let layout_generation = match self.layout_intent {
            Some((boot, terminal)) if boot == client.endpoint().boot => Some(terminal.generation),
            Some(_) => return Err("The original session server is no longer connected.".into()),
            None => None,
        };
        let harness = self
            .record
            .runs
            .harness()
            .expect("managed launch has a harness");
        let resume = matches!(self.conversation, Conversation::Resume(_));
        let prefix = self.settings.launch_prefixes.get(harness).trim();
        if harness != HarnessKind::Pi {
            guild_terminal::terminal::launch_prefix::managed_program(prefix)?;
        }
        let path = guild_session::login_path::path_or_inherited();
        let program = std::env::split_paths(&path)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(harness.program()))
            .find(|file| {
                file.metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
            .ok_or_else(|| format!("{} is not on the login PATH.", harness.program()))?;
        let environment = self
            .network
            .agent_environment(harness)
            .map_err(str::to_owned)?;
        let direct = environment == guild_session::network::direct_environment();
        let proxy = if environment.is_empty() || direct {
            None
        } else {
            let proxy = self
                .network
                .policy(Scope::Agent)
                .map_err(str::to_owned)?
                .or_else(|| self.network.custom().ok())
                .filter(|proxy| proxy.environment() == environment)
                .ok_or("Experimental server cannot preserve this harness's proxy policy.")?;
            Some(TerminalProxy::new(&proxy))
        };
        let identity = ManagedAgent {
            harness,
            workspace: self.record.workspace,
            resume,
            conversation: (resume || harness == HarnessKind::Claude)
                .then(|| self.conversation.id().to_owned()),
        };
        let retry_inline = if let Some(target) = retry {
            let saved = client
                .retry_options(target)
                .map_err(|error| error.to_string())?;
            if saved.prefix != prefix {
                return Err("Launch prefix changed since this agent failed.".into());
            }
            self.settings.launch_arguments.set(harness, saved.arguments);
            saved.opencode_inline
        } else {
            None
        };
        let (args, opencode_inline) = crate::terminal::view::server_agent_args(
            harness,
            &self.record,
            &self.conversation,
            &self.settings,
            retry_inline.as_deref(),
        )?;
        let deadline_ms = deadline
            .map(guild_session::server::client::agent_deadline_ms)
            .transpose()
            .map_err(|_| "The continuation deadline expired before launch".to_owned())?;
        let claude_hooks = harness == HarnessKind::Claude;
        if claude_hooks {
            crate::hooks::install(&state.join("server-agent-hooks"))
                .map_err(|err| err.to_string())?;
        }
        Ok((
            Command {
                name: harness.program().into(),
                session: Some(self.record.id),
                program,
                path: Some(path),
                args,
                cwd: self.record.cwd.clone(),
                geometry: self.geometry,
                display: self.display.clone(),
                proxy,
            },
            identity,
            (claude_hooks
                || deadline_ms.is_some()
                || retry.is_some()
                || direct
                || !prefix.is_empty()
                || opencode_inline.is_some()
                || layout_generation.is_some()
                || !self
                    .settings
                    .launch_arguments
                    .get(harness)
                    .trim()
                    .is_empty())
            .then(|| ManagedOptions {
                claude_hooks,
                deadline_ms,
                fence: None,
                direct,
                prefix: prefix.into(),
                arguments: self.settings.launch_arguments.get(harness).into(),
                opencode_inline,
                retry,
                layout_generation,
            }),
        ))
    }
}

pub(crate) enum ManagedOpen {
    Admitted(Uuid, TerminalId, HarnessKind, guild_session::WorkspaceId),
    Launch(Box<ManagedLaunch>),
    Reconnect(AgentReconnect),
}

pub(crate) fn agent(cx: &App, managed: ManagedOpen) -> Result<Remote, String> {
    let backend = cx.global::<Backend>();
    let worker = backend
        .worker
        .as_ref()
        .ok_or_else(|| backend.error.clone().unwrap_or_else(|| UNAVAILABLE.into()))?;
    worker.open_view(|slot| {
        #[cfg(test)]
        slot.lose_agent_launch_reply.store(
            LOSE_NEXT_AGENT_LAUNCH_REPLY.replace(false),
            Ordering::Release,
        );
        Request::Managed(managed, slot)
    })
}

impl crate::Root {
    fn managed_launch(
        &self,
        record: &SessionRecord,
        conversation: guild_session::Conversation,
    ) -> ManagedLaunch {
        let size = self.start_size.get();
        ManagedLaunch {
            record: record.clone(),
            settings: self.session_launch_settings(record.id),
            conversation,
            previous: None,
            startup: None,
            retry: None,
            display: crate::terminal::palette::Palette::new(self.theme).display(None),
            geometry: [
                size.cols.clamp(2, 512) as u16,
                size.rows.clamp(1, 256) as u16,
            ],
            network: crate::network::snapshot(),
            layout_intent: None,
            layout_write: None,
        }
    }

    pub(super) fn retry_server_agent(
        &self,
        record: &SessionRecord,
        conversation: guild_session::Conversation,
        target: RetryTarget,
        cx: &App,
    ) -> Result<(Remote, oneshot::Receiver<StartupOutcome>), String> {
        if !can_launch(cx, false, true) {
            return Err(UNAVAILABLE.into());
        }
        let mut launch = self.managed_launch(record, conversation);
        let (send, receive) = oneshot::channel();
        launch.retry = Some((target, send));
        let remote = agent(cx, ManagedOpen::Launch(Box::new(launch)))?;
        Ok((remote, receive))
    }

    fn checkpoint_server_launch(
        &mut self,
        plan: &mut ManagedLaunch,
        cx: &App,
    ) -> Result<(), String> {
        let Some(Connection::Running { boot }) = connection(cx) else {
            return Err(UNAVAILABLE.into());
        };
        if self
            .pending_workspace_move
            .as_ref()
            .is_some_and(|pending| pending.publishing)
            || !self.desk.recovering_workspace_receipt().is_empty()
        {
            return Err("The workspace is still saving a move.".into());
        }
        if plan.record.server_launch_intent.is_some() {
            return Err("The previous launch is not confirmed.".into());
        }
        let terminal = TerminalId {
            session: plan.record.id,
            generation: Uuid::new_v4(),
        };
        #[cfg(test)]
        let terminal = if REFUSE_NEXT_AGENT_LAUNCH.replace(false) {
            TerminalId {
                generation: Uuid::nil(),
                ..terminal
            }
        } else {
            terminal
        };
        self.desk.record_server_launch_intent(boot, terminal);
        let global = self.integrations.state_dir().join("workspace.json");
        let write = match self.checkpoint.save_confirmation(&mut self.desk, &global) {
            Ok(write) => write,
            Err(error) => {
                self.desk.clear_server_launch_intent(boot, terminal);
                return Err(error.to_string());
            }
        };
        plan.layout_intent = Some((boot, terminal));
        plan.layout_write = Some(write);
        Ok(())
    }

    pub(super) fn open_managed_server_agent(
        &mut self,
        id: SessionId,
        conversation: Option<guild_session::Conversation>,
        restore: bool,
        startup: Option<Startup>,
        cx: &mut gpui::Context<Self>,
    ) -> crate::Body {
        let open = self.desk.session(id).and_then(|record| {
            let harness = record.runs.harness()?;
            if restore {
                if let Some((boot, terminal)) =
                    record.server_admission.or(record.server_launch_intent)
                    && terminal.session == id
                    && record.server_runtime.is_none()
                {
                    return Some(ManagedOpen::Admitted(
                        boot,
                        terminal,
                        harness,
                        record.workspace,
                    ));
                }
                let target = record.server_runtime.as_ref()?;
                if target.terminal.session != id
                    || target.workspace != record.workspace
                    || target.harness != harness
                {
                    return None;
                }
                Some(ManagedOpen::Reconnect(target.clone()))
            } else {
                let conversation = conversation?;
                let previous = match &conversation {
                    guild_session::Conversation::Resume(native)
                        if harness != HarnessKind::Pi || startup.is_some() =>
                    {
                        let target = record.server_runtime.as_ref()?;
                        if target.terminal.session != id
                            || target.workspace != record.workspace
                            || target.harness != harness
                            || target.conversation != *native
                        {
                            return None;
                        }
                        Some(target.clone())
                    }
                    _ => None,
                };
                let mut launch = self.managed_launch(record, conversation);
                launch.previous = previous;
                launch.startup = startup;
                Some(ManagedOpen::Launch(Box::new(launch)))
            }
        });
        let Some(mut open) = open else {
            return crate::Body::Broken {
                session: id,
                reason: "No qualified managed runtime matches this tab.".into(),
            };
        };
        if let ManagedOpen::Launch(plan) = &mut open
            && matches!(plan.conversation, guild_session::Conversation::New(_))
            && plan.record.server_runtime.is_none()
            && plan.record.server_admission.is_none()
            && let Err(reason) = self.checkpoint_server_launch(plan, cx)
        {
            if let Some(answer) = plan
                .startup
                .as_mut()
                .and_then(|startup| startup.answer.take())
            {
                let _ = answer.send(StartupOutcome::Refused(reason.clone()));
            }
            return crate::Body::Broken {
                session: id,
                reason,
            };
        }
        let record = self.desk.session(id).expect("managed session has a record");
        let look = crate::terminal::view::Look::of(&self.settings, self.theme);
        match crate::terminal::view::open_server_agent(
            open,
            &record.cwd,
            look,
            &self.start_size,
            cx,
        ) {
            Ok(view) => {
                let facts = view.read(cx).facts().clone();
                facts.listen(cx.entity_id());
                crate::Body::Terminal {
                    session: id,
                    view,
                    facts,
                }
            }
            Err(reason) => crate::Body::Broken {
                session: id,
                reason,
            },
        }
    }
}

pub(crate) fn shell(
    cx: &App,
    session: SessionId,
    command: Option<Command>,
) -> Result<Remote, String> {
    let backend = cx.global::<Backend>();
    let worker = backend
        .worker
        .as_ref()
        .ok_or_else(|| backend.error.clone().unwrap_or_else(|| UNAVAILABLE.into()))?;
    worker.open(session, command)
}

pub(crate) fn modes(cx: &App) -> (Option<Mode>, Option<Mode>) {
    cx.try_global::<Backend>().map_or(
        (Some(Mode::Standalone), Some(Mode::Standalone)),
        |backend| {
            (
                backend.startup.mode.as_ref().ok().copied(),
                backend.next_mode,
            )
        },
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Connection {
    Connecting,
    Running { boot: Uuid },
    Unverified(String),
}

pub(crate) fn command_status(cx: &App) -> Option<guild_session::command::TerminalBackend> {
    use guild_session::command::{ServerConnection, TerminalBackend};
    match modes(cx).0? {
        Mode::Standalone => Some(TerminalBackend::Standalone),
        Mode::ExperimentalServer => Some(TerminalBackend::ExperimentalServer {
            connection: match connection(cx)? {
                Connection::Connecting => ServerConnection::Connecting,
                Connection::Running { boot } => ServerConnection::Running { boot },
                Connection::Unverified(_) => ServerConnection::Unverified,
            },
        }),
    }
}

pub(crate) fn connection(cx: &App) -> Option<Connection> {
    let backend = cx.try_global::<Backend>()?;
    (modes(cx).0 == Some(Mode::ExperimentalServer)).then(|| {
        backend.worker.as_ref().map_or_else(
            || Connection::Unverified(backend.error.clone().unwrap_or_else(|| UNAVAILABLE.into())),
            |worker| worker.status.borrow().clone(),
        )
    })
}

pub(crate) fn changing_backend(cx: &App) -> bool {
    cx.try_global::<Backend>()
        .is_none_or(|backend| backend.writing_mode || backend.checking_runtime || backend.draining)
}

pub(crate) fn restore_blocked(cx: &App) -> bool {
    cx.try_global::<Backend>().is_some_and(|backend| {
        !matches!(backend.startup.mode, Ok(Mode::ExperimentalServer)) && backend.runtime.is_none()
    })
}

impl crate::Root {
    pub(crate) fn close_remote_terminal(
        &self,
        view: &Entity<TerminalTab>,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(remote) = view.read(cx).server_view() else {
            return false;
        };
        if !self.terminals().contains(view)
            && let Some(result) = remote.close()
        {
            cx.spawn(async move |root, cx| {
                let result = result.await.unwrap_or_else(|_| Err(CLOSE_UNKNOWN.into()));
                if let Err(error) = result {
                    let _ = root.update(cx, |root, cx| {
                        root.warn(error);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        true
    }

    pub(crate) fn check_terminal_restore(&mut self, cx: &mut gpui::Context<Self>) {
        if !restore_blocked(cx) || changing_backend(cx) {
            return;
        }
        let backend = cx.global_mut::<Backend>();
        if !matches!(backend.startup.mode, Ok(Mode::Standalone)) {
            return;
        }
        backend.checking_runtime = true;
        let state = backend.startup.state.clone();
        crate::system::set_quit_needs_routing(true);
        let task = cx
            .background_executor()
            .spawn(async move { state.runtime() });
        cx.spawn(async move |root, cx| {
            let result = task.await;
            cx.update(|cx| {
                let backend = cx.global_mut::<Backend>();
                backend.checking_runtime = false;
                backend.error = match result {
                    Ok(runtime) => {
                        backend.runtime = Some(runtime);
                        None
                    }
                    Err(error) => Some(error.to_string()),
                };
                if backend.draining {
                    finish_backend_quit(cx);
                    return;
                }
                let error = backend.error.clone();
                let _ = root.update(cx, |root, cx| {
                    if let Some(error) = error {
                        root.warn(error);
                    } else {
                        root.finish_terminal_restore(cx);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn observe_session_server(&self, cx: &mut gpui::Context<Self>) {
        let Some(worker) = cx
            .try_global::<Backend>()
            .and_then(|backend| backend.worker.as_ref())
        else {
            return;
        };
        let mut status = worker.status.clone();
        cx.spawn(async move |root, cx| {
            while status.changed().await.is_ok() {
                if root
                    .update(cx, |root, cx| {
                        if matches!(connection(cx), Some(Connection::Running { .. })) {
                            root.session_server_recovery = false;
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn save_next_terminal_mode(&mut self, mode: Mode, cx: &mut gpui::Context<Self>) {
        let Some(backend) = cx.try_global::<Backend>() else {
            return;
        };
        if backend.writing_mode || backend.draining || backend.next_mode == Some(mode) {
            return;
        }
        let writer = backend.startup.writer.clone();
        cx.global_mut::<Backend>().writing_mode = true;
        let task = cx
            .background_executor()
            .spawn(async move { writer.set_mode(mode) });
        cx.spawn(async move |root, cx| {
            let result = task.await;
            let _ = root.update(cx, |root, cx| {
                let backend = cx.global_mut::<Backend>();
                backend.writing_mode = false;
                match result {
                    Ok(()) => backend.next_mode = Some(mode),
                    Err(error) => root.fail(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

type JobSnapshot = (Uuid, u64, Vec<JobView>);
type JobInventory = Arc<Mutex<Option<JobSnapshot>>>;

type NotificationPermit = mpsc::Sender<std::convert::Infallible>;
type NotificationGate = Arc<Mutex<Option<NotificationPermit>>>;

pub(crate) fn initial_lifetime(cx: &App) -> LifetimeChoice {
    cx.try_global::<Backend>()
        .map(|b| b.startup.initial_lifetime)
        .unwrap_or_default()
}

#[derive(Default)]
struct LifetimeState {
    writing: bool,
    pending: Option<Saved>,
    effective: Option<(Uuid, Saved)>,
}

impl LifetimeState {
    fn observe(&mut self, effective: Option<(Uuid, Saved)>) {
        self.effective = effective;
        if effective.is_some_and(|(_, saved)| self.pending == Some(saved)) {
            self.pending = None;
        }
    }
}

type EffectiveLifetime = Arc<Mutex<LifetimeState>>;

fn lifetime_state(cx: &App) -> Option<std::sync::MutexGuard<'_, LifetimeState>> {
    Some(
        cx.try_global::<Backend>()?
            .worker
            .as_ref()?
            .lifetime
            .lock()
            .unwrap(),
    )
}

pub(super) fn writing_lifetime(cx: &App) -> bool {
    lifetime_state(cx).is_some_and(|state| state.writing)
}

pub(crate) fn pending_lifetime(cx: &App) -> Option<Saved> {
    lifetime_state(cx)?.pending
}

pub(crate) fn effective_lifetime(cx: &App) -> Option<(Uuid, Saved)> {
    let (boot, saved) = lifetime_state(cx)?.effective?;
    matches!(connection(cx), Some(Connection::Running { boot: current }) if current == boot)
        .then_some((boot, saved))
}

pub(crate) fn save_lifetime(
    cx: &App,
    choice: LifetimeChoice,
) -> Result<gpui::Task<Result<Saved, String>>, String> {
    effective_lifetime(cx).ok_or(UNAVAILABLE)?;
    let backend = cx.global::<Backend>();
    let lifetime = backend.worker.as_ref().ok_or(UNAVAILABLE)?.lifetime.clone();
    let mut state = lifetime.lock().unwrap();
    if backend.draining || state.writing || state.pending.is_some() {
        return Err(UNAVAILABLE.into());
    }
    state.writing = true;
    drop(state);
    let writer = backend.startup.writer.clone();
    let directory = backend.startup.state.clone();
    Ok(cx.background_executor().spawn(async move {
        let result = writer.set_lifetime(choice);
        // A directory sync can fail after rename. Never repeat the write.
        let published = result
            .as_ref()
            .ok()
            .copied()
            .or_else(|| directory.lifetime().ok().filter(|s| s.choice == choice));
        let mut state = lifetime.lock().unwrap();
        state.writing = false;
        state.pending =
            published.filter(|s| !state.effective.is_some_and(|(_, current)| current == *s));
        result.map_err(|e| e.to_string())
    }))
}

struct Activation {
    boot: Uuid,
    token: Uuid,
    deadline: Instant,
    handled: bool,
}
type ActivationSlot = Arc<Mutex<Option<Activation>>>;

pub(super) fn activate(window: &mut gpui::Window, cx: &mut gpui::Context<crate::Root>) {
    let Some(backend) = cx.try_global::<Backend>().filter(|b| !b.draining) else {
        return;
    };
    let Some(worker) = &backend.worker else {
        return;
    };
    let slot = worker.activation.clone();
    let mut pending = slot.lock().unwrap();
    if let Some(open) = pending.as_mut()
        && !open.handled
        && Instant::now() < open.deadline
        && matches!(*worker.status.borrow(),Connection::Running{boot} if boot==open.boot)
    {
        open.handled = true;
        drop(pending);
        super::quit::bring_forward(window, cx);
    }
}

struct Worker {
    commands: mpsc::Receiver<commands::Delivery>,
    launches: Arc<[AtomicBool; 3]>,
    activation: ActivationSlot,
    lifetime: EffectiveLifetime,
    notifications: NotificationGate,
    notifications_drained: Option<mpsc::Receiver<std::convert::Infallible>>,
    jobs: JobInventory,
    status: watch::Receiver<Connection>,
    requests: mpsc::SyncSender<Request>,
    paste_busy: Arc<AtomicBool>,
    ide: Arc<Mutex<IdeMailbox>>,
    stopping: Arc<AtomicBool>,
    connection: Arc<Mutex<Option<Arc<Stop>>>>,
}

impl Worker {
    fn start(
        state: StateDirectory,
        writer: Uuid,
        connected: Option<InitialConnection>,
    ) -> io::Result<Self> {
        let (worker, actor) = Self::pair(state, writer, connected);
        std::thread::Builder::new()
            .name("guild-desktop-session-server".into())
            .spawn(move || actor.run())?;
        Ok(worker)
    }

    fn pair(
        state: StateDirectory,
        writer: Uuid,
        connected: Option<InitialConnection>,
    ) -> (Self, Actor) {
        let (requests, inbox) = mpsc::sync_channel(128);
        let stopping = Arc::new(AtomicBool::new(false));
        let connection = Arc::new(Mutex::new(None));
        let (report, status) = watch::channel(Connection::Connecting);
        let ide = Arc::new(Mutex::new(IdeMailbox::default()));
        let jobs = Arc::new(Mutex::new(None));
        let (permit, drained) = mpsc::channel();
        let notifications = Arc::new(Mutex::new(Some(permit)));
        let lifetime = EffectiveLifetime::default();
        let activation = ActivationSlot::default();
        let (commands, deliveries) = mpsc::sync_channel(16);
        let launches = Arc::new(std::array::from_fn(|_| AtomicBool::new(false)));
        let worker = Actor {
            launches: launches.clone(),
            commands,
            pending_commands: Vec::new(),
            checkpoint_launches: Vec::new(),
            activation: activation.clone(),
            pinned: connected.as_ref().map(|(c, _)| c.endpoint().boot),
            connected,
            lifetime: lifetime.clone(),
            notifications: notifications.clone(),
            jobs: jobs.clone(),
            jobs_at: None,
            job_lookups: Vec::new(),
            report,
            restart: false,
            state,
            writer,
            inbox,
            stopping: stopping.clone(),
            connection: connection.clone(),
            child: None,
            views: Vec::new(),
            live_lookups: Vec::new(),
            heartbeat: Instant::now(),
            ide: ide.clone(),
        };
        let handle = Self {
            commands: deliveries,
            launches,
            activation,
            lifetime,
            notifications,
            notifications_drained: Some(drained),
            jobs,
            status,
            requests,
            paste_busy: Arc::new(AtomicBool::new(false)),
            ide,
            stopping,
            connection,
        };
        (handle, worker)
    }

    fn open(&self, session: SessionId, command: Option<Command>) -> Result<Remote, String> {
        self.open_view(|slot| Request::Open(session, command, slot))
    }

    fn open_view(&self, build: impl FnOnce(Arc<Slot>) -> Request) -> Result<Remote, String> {
        let slot = Arc::new(Slot::default());
        self.requests
            .try_send(build(slot.clone()))
            .map_err(|_| "The session server cannot accept another request.".to_owned())?;
        Ok(self.remote(slot))
    }

    fn remote(&self, slot: Arc<Slot>) -> Remote {
        Remote {
            slot,
            requests: self.requests.clone(),
            paste_busy: self.paste_busy.clone(),
            scroll_anchor: None,
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(stop) = self.connection.lock().unwrap().as_ref() {
            stop.store(true, Ordering::Release);
        }
    }
}

type ResultSender<T> = oneshot::Sender<Result<T, String>>;

pub(crate) enum Restarted {
    Replacing,
    Changed(WorkSnapshot),
}

pub(crate) fn request_inventory(
    cx: &App,
) -> Result<oneshot::Receiver<Result<WorkSnapshot, String>>, String> {
    request(cx, Request::Inventory)
}

pub(crate) fn request_restart(
    cx: &App,
    inventory: &WorkSnapshot,
) -> Result<oneshot::Receiver<Result<Restarted, String>>, String> {
    request(cx, |answer| {
        Request::Restart(inventory.boot, inventory.inventory_revision, answer)
    })
}

fn request<T>(
    cx: &App,
    make: impl FnOnce(ResultSender<T>) -> Request,
) -> Result<oneshot::Receiver<Result<T, String>>, String> {
    let worker = cx
        .try_global::<Backend>()
        .and_then(|backend| backend.worker.as_ref())
        .ok_or(UNAVAILABLE)?;
    let (answer, result) = oneshot::channel();
    worker
        .requests
        .try_send(make(answer))
        .map_err(|_| UNAVAILABLE)?;
    Ok(result)
}

pub(super) struct TextOverlay {
    pub session: SessionId,
    pub operation: String,
    pub id: String,
    pub title: String,
    pub text: String,
}

type CommandAnswer = mpsc::Sender<guild_session::command::Answer>;

pub(super) fn text_overlay(
    cx: &App,
    action: TextOverlay,
    answer: CommandAnswer,
) -> Result<(), String> {
    let worker = cx
        .try_global::<Backend>()
        .and_then(|backend| backend.worker.as_ref())
        .ok_or(UNAVAILABLE)?;
    worker
        .requests
        .try_send(Request::Overlay(action, answer))
        .map_err(|_| UNAVAILABLE.into())
}

use guild_session::terminal_job::JobId;

pub(super) enum JobLaunch {
    Start(Box<JobStart>),
    Archive(JobArchive),
}

impl JobLaunch {
    fn send(
        &self,
        client: &mut Client,
        operation: OperationId,
        receipt: bool,
        until: Instant,
    ) -> Result<JobView, Error> {
        match self {
            Self::Start(start) => client.job_start(start, operation, receipt, until),
            Self::Archive(archive) => client.job_archive(archive, operation, receipt, until),
        }
    }
}

pub(super) enum JobRequest {
    Launch(JobLaunch),
    Control(
        JobScope,
        JobId,
        &'static str,
        Option<guild_session::overlay::Target>,
    ),
    Native(JobId, guild_session::server::client::NativeJobAction),
}

type JobAnswer = ResultSender<(Uuid, JobView)>;
pub(super) type JobResult = oneshot::Receiver<Result<(Uuid, JobView), String>>;

struct JobLookup {
    boot: Uuid,
    operation: OperationId,
    launch: JobLaunch,
    until: Instant,
    answer: JobAnswer,
}

pub(super) fn request_job(cx: &App, boot: Uuid, job: JobRequest) -> Result<JobResult, String> {
    request(cx, |answer| Request::Job(boot, job, answer))
}

pub(super) fn take_jobs(cx: &App) -> Option<JobSnapshot> {
    cx.try_global::<Backend>()?
        .worker
        .as_ref()?
        .jobs
        .lock()
        .unwrap()
        .take()
}

pub(crate) fn job_screen(cx: &App, boot: Uuid, terminal: TerminalId) -> Result<Remote, String> {
    let worker = cx
        .try_global::<Backend>()
        .and_then(|backend| backend.worker.as_ref())
        .ok_or(UNAVAILABLE)?;
    worker.open_view(|slot| Request::JobScreen(boot, terminal, slot))
}

enum Request {
    Job(Uuid, JobRequest, JobAnswer),
    JobScreen(Uuid, TerminalId, Arc<Slot>),
    Overlay(TextOverlay, CommandAnswer),
    Inventory(ResultSender<WorkSnapshot>),
    Restart(Uuid, u64, ResultSender<Restarted>),
    Open(SessionId, Option<Command>, Arc<Slot>),
    PanelOpen(
        panels::Target,
        Option<Box<guild_session::server::client::PanelLaunch>>,
        Arc<Slot>,
    ),
    RestorePanels(Vec<(panels::Target, Arc<Slot>)>),
    PanelControl(panels::Target, panels::Control, ResultSender<()>),
    Managed(ManagedOpen, Arc<Slot>),
    Input(Weak<Slot>, u64, Vec<u8>, Option<BusyPermit>),
    Live(LiveRequest),
    IdeAnswer(u64, u64, serde_json::Value, serde_json::Value),
}

#[derive(Default)]
struct IdeMailbox {
    generation: u64,
    online: bool,
    events: VecDeque<Event>,
}

impl IdeMailbox {
    fn disconnect(&mut self) {
        if self.online {
            self.generation += 1;
            self.online = false;
            self.events.clear();
        }
    }
}

pub(crate) struct IdeLink {
    mailbox: Arc<Mutex<IdeMailbox>>,
    requests: mpsc::SyncSender<Request>,
    generation: u64,
}

pub(super) fn ide_link(cx: &App) -> Option<IdeLink> {
    let worker = cx.try_global::<Backend>()?.worker.as_ref()?;
    Some(IdeLink {
        mailbox: worker.ide.clone(),
        requests: worker.requests.clone(),
        generation: 0,
    })
}

impl IdeLink {
    pub(super) fn poll(&mut self) -> (bool, Vec<Event>) {
        let mut mailbox = self.mailbox.lock().unwrap();
        let replaced = mailbox.generation != self.generation;
        self.generation = mailbox.generation;
        (replaced, mailbox.events.drain(..).collect())
    }

    pub(super) fn answer(&self, connection: u64, id: serde_json::Value, result: serde_json::Value) {
        let _ = self
            .requests
            .try_send(Request::IdeAnswer(self.generation, connection, id, result));
    }
}

pub(crate) enum LiveOutcome {
    Pi(guild_session::resume_handoff::PiDelivery),
    Written,
    Refused(String),
    Unknown,
}

pub(super) const LIVE_NOT_READY: &str = "managed live input is not qualified; no input sent";

struct LiveRequest {
    ordinary: bool,
    restored_pi: bool,
    slot: Weak<Slot>,
    target: AgentReconnect,
    epoch: u64,
    prompt: String,
    deadline: Instant,
    answer: oneshot::Sender<LiveOutcome>,
    permit: BusyPermit,
    panel: Arc<PanelAdmission>,
}

struct LiveLookup {
    submission: AgentSubmission,
    until: Instant,
    answer: oneshot::Sender<LiveOutcome>,
    _permit: BusyPermit,
}

fn live_outcome(result: Result<AgentDelivery, Error>) -> Result<LiveOutcome, Error> {
    match result {
        Ok(AgentDelivery::Pi { outcome }) => Ok(LiveOutcome::Pi(outcome)),
        Ok(AgentDelivery::Written) => Ok(LiveOutcome::Written),
        Ok(AgentDelivery::Uncertain) | Err(Error::AgentRuntimeChanged) => Ok(LiveOutcome::Unknown),
        Err(Error::Refused(error)) if error.code != rpc::UNKNOWN_OUTCOME => {
            Ok(LiveOutcome::Refused(error.message))
        }
        Err(error) => Err(error),
    }
}

struct BusyPermit(Arc<AtomicBool>);

impl Drop for BusyPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
thread_local! {
    static EXPIRE_NEXT_CLOSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOSE_NEXT_CLOSE_REQUEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LOSE_NEXT_AGENT_LAUNCH_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REFUSE_NEXT_AGENT_LAUNCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct CloseIntent {
    deadline: Instant,
    attempted: bool,
    answer: ResultSender<()>,
}

#[derive(Default)]
enum CloseState {
    #[default]
    Open,
    Pending(CloseIntent),
    Finished,
}

#[derive(Default)]
enum PanelSocket {
    #[default]
    Pending,
    Connected(std::os::unix::net::UnixStream),
    Revoked,
}

#[derive(Default)]
pub(super) struct PanelAdmission(Mutex<PanelSocket>);

impl PanelAdmission {
    fn hold(&self, stream: std::os::unix::net::UnixStream) -> bool {
        let mut socket = self.0.lock().unwrap();
        if !matches!(*socket, PanelSocket::Pending) {
            return false;
        }
        *socket = PanelSocket::Connected(stream);
        true
    }

    pub(super) fn revoked(&self) -> bool {
        matches!(*self.0.lock().unwrap(), PanelSocket::Revoked)
    }

    fn revoke(&self) {
        if let PanelSocket::Connected(stream) =
            std::mem::replace(&mut *self.0.lock().unwrap(), PanelSocket::Revoked)
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }
}

#[derive(Default)]
struct Slot {
    admission: Mutex<Option<(Uuid, TerminalId)>>,
    active: Mutex<Option<(Uuid, TerminalId)>>,
    overlays: Mutex<Option<Vec<guild_session::overlay::Overlay>>>,
    agent_status: Mutex<Option<AgentStatus>>,
    live_input_busy: Arc<AtomicBool>,
    panel: Mutex<Weak<PanelAdmission>>,
    dock_panel: Mutex<Option<(panels::Target, panels::Phase)>>,
    #[cfg(test)]
    lose_panel_launch_reply: AtomicBool,
    #[cfg(test)]
    lose_agent_launch_reply: AtomicBool,
    #[cfg(test)]
    lose_close_request: AtomicBool,
    refused_launch: Mutex<Option<(Uuid, TerminalId)>>,
    agent_ack: Mutex<Option<AgentAck>>,
    chime: AtomicBool,
    #[cfg(test)]
    notification_probe: Mutex<Option<(mpsc::Sender<bool>, mpsc::Receiver<bool>)>>,
    binding: Mutex<Option<AgentReconnect>>,
    retired: AtomicBool,
    close: Mutex<CloseState>,
    paste_notice: Mutex<Option<String>>,
    changed: Arc<Notify>,
    view: Mutex<Snapshot>,
    screen_revision: Arc<AtomicU64>,
    desired: Mutex<Option<Fit>>,
}

#[derive(Clone, Copy)]
struct AgentAck {
    terminal: TerminalId,
    completion: u64,
    seen: bool,
}

#[derive(Default, Clone)]
pub(crate) struct Snapshot {
    pub screen: Option<Arc<Screen>>,
    pub live: bool,
    pub exited: bool,
    failure: Option<crate::terminal::failure::Failure>,
    pub problem: Option<String>,
    pub previous_server: bool,
    generation: u64,
    input_suspended: bool,
    changed: bool,
    effects: VecDeque<Arc<Effect>>,
}

#[derive(Clone, Default, PartialEq)]
struct Fit {
    // A never-painted attachment knows the palette but not its geometry.
    size: Option<[u16; 2]>,
    display: Display,
}

pub(crate) struct Remote {
    slot: Arc<Slot>,
    requests: mpsc::SyncSender<Request>,
    paste_busy: Arc<AtomicBool>,
    scroll_anchor: Option<(u64, i64)>,
}

impl Remote {
    pub(super) fn admission(&self) -> Option<(Uuid, TerminalId)> {
        *self.slot.admission.lock().unwrap()
    }
    pub(super) fn active(&self) -> Option<(Uuid, TerminalId)> {
        *self.slot.active.lock().unwrap()
    }
    pub(super) fn take_overlays(&self) -> Option<Vec<guild_session::overlay::Overlay>> {
        self.slot.overlays.lock().unwrap().take()
    }
    pub(crate) fn agent_status(&self) -> Option<AgentStatus> {
        self.slot.agent_status.lock().unwrap().clone()
    }

    pub(crate) fn acknowledge_agent(&self, status: &AgentStatus, seen: bool) {
        use guild_session::status::Status;
        if !self.slot.view.lock().unwrap().live
            || status.status != Status::Done
            || status.completion <= if seen { status.seen } else { status.notified }
        {
            return;
        }
        *self.slot.agent_ack.lock().unwrap() = Some(AgentAck {
            terminal: status.terminal,
            completion: status.completion,
            seen,
        });
    }

    pub(crate) fn take_agent_chime(&self) -> bool {
        self.slot.chime.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn binding(&self) -> Option<AgentReconnect> {
        self.slot.binding.lock().unwrap().clone()
    }

    pub fn scroll_for(&self, screen: &Screen) -> usize {
        self.scroll_anchor
            .filter(|(epoch, _)| *epoch == screen.header.epoch)
            .map_or(0, |(_, row)| {
                (screen.header.viewport_row
                    - row.clamp(screen.header.first_row, screen.header.viewport_row))
                    as usize
            })
    }

    pub fn set_scroll(&mut self, screen: &Screen, offset: usize) {
        let history = (screen.header.viewport_row - screen.header.first_row) as usize;
        let offset = offset.min(history);
        self.scroll_anchor = (offset > 0).then_some((
            screen.header.epoch,
            screen.header.viewport_row - offset as i64,
        ));
    }

    pub fn scroll_offset(&self) -> usize {
        self.snapshot()
            .screen
            .as_deref()
            .map_or(0, |screen| self.scroll_for(screen))
    }
    pub fn history(&self) -> usize {
        self.snapshot().screen.map_or(0, |screen| {
            (screen.header.viewport_row - screen.header.first_row) as usize
        })
    }

    pub(super) fn project_exit(&self, facts: &crate::terminal::facts::Facts) -> bool {
        let view = self.slot.view.lock().unwrap();
        if !view.exited {
            return false;
        }
        let exited = facts.set_exited();
        facts.set_failure(view.failure) || exited
    }

    pub fn snapshot(&self) -> Snapshot {
        self.slot.view.lock().unwrap().clone()
    }

    #[cfg(feature = "native-policy-probe")]
    pub fn live_fitted_geometry(&self) -> Option<[u16; 2]> {
        let desired = self.slot.desired.lock().unwrap().as_ref()?.size?;
        let snapshot = self.snapshot();
        let actual = snapshot.screen?.header.geometry;
        (snapshot.live && desired == actual).then_some(actual)
    }

    pub fn search_revision(&self) -> Arc<AtomicU64> {
        self.slot.screen_revision.clone()
    }

    pub fn search_screen(&self) -> Option<(Arc<Screen>, u64)> {
        let view = self.slot.view.lock().unwrap();
        Some((
            view.screen.clone()?,
            self.slot.screen_revision.load(Ordering::Acquire),
        ))
    }

    pub fn wake(&self) -> Arc<Notify> {
        self.slot.changed.clone()
    }

    pub fn changed(&self) -> bool {
        std::mem::take(&mut self.slot.view.lock().unwrap().changed)
    }

    pub fn effects(&self) -> VecDeque<Arc<Effect>> {
        std::mem::take(&mut self.slot.view.lock().unwrap().effects)
    }

    pub fn set_display(&self, display: Display) {
        let mut desired = self.slot.desired.lock().unwrap();
        desired.get_or_insert_with(Fit::default).display = display;
    }

    pub fn fit(&mut self, size: [u16; 2], display: Display) {
        let fit = Fit {
            size: Some(size),
            display,
        };
        let mut desired = self.slot.desired.lock().unwrap();
        if desired.as_ref() != Some(&fit) {
            *desired = Some(fit);
        }
    }

    pub(super) fn submit_live(
        &self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
        deadline: Instant,
    ) -> Result<oneshot::Receiver<LiveOutcome>, String> {
        self.queue_submission(target, epoch, prompt, deadline, false)
    }
    pub(super) fn submit_restored_pi(
        &self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
        deadline: Instant,
    ) -> Result<oneshot::Receiver<LiveOutcome>, String> {
        self.enqueue_submission(target, epoch, prompt, deadline, false, true)
    }

    pub(super) fn queue_submission(
        &self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
        deadline: Instant,
        ordinary: bool,
    ) -> Result<oneshot::Receiver<LiveOutcome>, String> {
        self.enqueue_submission(target, epoch, prompt, deadline, ordinary, false)
    }

    fn enqueue_submission(
        &self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
        deadline: Instant,
        ordinary: bool,
        restored_pi: bool,
    ) -> Result<oneshot::Receiver<LiveOutcome>, String> {
        if self.slot.live_input_busy.swap(true, Ordering::AcqRel) {
            return Err(LIVE_NOT_READY.into());
        }
        let permit = BusyPermit(self.slot.live_input_busy.clone());
        let panel = self.panel_admission()?;
        let (answer, result) = oneshot::channel();
        self.requests
            .try_send(Request::Live(LiveRequest {
                ordinary,
                restored_pi,
                slot: Arc::downgrade(&self.slot),
                target,
                epoch,
                prompt,
                deadline,
                answer,
                permit,
                panel,
            }))
            .map_err(|_| UNAVAILABLE.to_owned())?;
        Ok(result)
    }

    pub fn send(&self, bytes: &[u8]) -> bool {
        if bytes.len() > guild_session::server::handshake::Limits::V1.input_bytes {
            return false;
        }
        let state = self.slot.view.lock().unwrap();
        if !state.live || state.exited || state.input_suspended {
            return false;
        }
        self.slot.revoke_panel();
        self.requests
            .try_send(Request::Input(
                Arc::downgrade(&self.slot),
                state.generation,
                bytes.to_vec(),
                None,
            ))
            .is_ok()
    }

    pub fn paste(&self, bytes: Vec<u8>) -> Result<(), &'static str> {
        let view = self.slot.view.lock().unwrap();
        if !view.live || view.exited || view.input_suspended {
            return Err("Terminal paste was not queued: the connection is not current.");
        }
        if self.paste_busy.swap(true, Ordering::AcqRel) {
            return Err("Terminal paste was not queued: another paste is pending.");
        }
        self.slot.revoke_panel();
        self.requests
            .try_send(Request::Input(
                Arc::downgrade(&self.slot),
                view.generation,
                bytes,
                Some(BusyPermit(self.paste_busy.clone())),
            ))
            .map_err(|_| "Terminal paste was not queued: the request queue is unavailable.")
    }

    pub fn take_paste_notice(&self) -> Option<String> {
        self.slot.paste_notice.lock().unwrap().take()
    }

    pub(in crate::root) fn close_pending(&self) -> bool {
        self.slot.close_deadline().is_some()
    }

    pub(super) fn take_refused_launch(&self) -> Option<(Uuid, TerminalId)> {
        self.slot.refused_launch.lock().unwrap().take()
    }

    pub(super) fn retired(&self) -> bool {
        self.slot.retired.load(Ordering::Acquire)
    }

    pub fn close(&self) -> Option<oneshot::Receiver<Result<(), String>>> {
        if self.panel().is_some_and(|(_, phase)| {
            matches!(phase, panels::Phase::Refused(_) | panels::Phase::Stale)
        }) {
            return None;
        }
        let (answer, result) = oneshot::channel();
        let mut close = self.slot.close.lock().unwrap();
        if !matches!(*close, CloseState::Open) {
            return None;
        }
        let deadline = Instant::now() + CLOSE_TIMEOUT;
        #[cfg(test)]
        let deadline = if EXPIRE_NEXT_CLOSE.replace(false) {
            Instant::now()
        } else {
            deadline
        };
        #[cfg(test)]
        self.slot
            .lose_close_request
            .store(LOSE_NEXT_CLOSE_REQUEST.replace(false), Ordering::Release);
        *close = CloseState::Pending(CloseIntent {
            deadline,
            attempted: false,
            answer,
        });
        self.slot.revoke_panel();
        self.slot.publish(None, false, None, Vec::new());
        Some(result)
    }

    pub(super) fn panel_admission(&self) -> Result<Arc<PanelAdmission>, String> {
        self.slot
            .panel_admission()
            .ok_or_else(|| LIVE_NOT_READY.into())
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.slot.revoke_panel();
    }
}

impl Slot {
    fn panel_admission(&self) -> Option<Arc<PanelAdmission>> {
        let close = self.close.lock().unwrap();
        if !matches!(*close, CloseState::Open) {
            return None;
        }
        let mut current = self.panel.lock().unwrap();
        if current.strong_count() != 0 {
            return None;
        }
        let panel = Arc::new(PanelAdmission::default());
        *current = Arc::downgrade(&panel);
        Some(panel)
    }

    fn revoke_panel(&self) {
        if let Some(panel) = self.panel.lock().unwrap().upgrade() {
            panel.revoke();
        }
    }

    fn report_paste(&self, message: String) {
        *self.paste_notice.lock().unwrap() = Some(message);
        self.changed.notify_one();
    }

    fn close_deadline(&self) -> Option<Instant> {
        match &*self.close.lock().unwrap() {
            CloseState::Pending(intent) => Some(intent.deadline),
            _ => None,
        }
    }

    fn admit_close_attempt(&self) -> bool {
        match &mut *self.close.lock().unwrap() {
            CloseState::Pending(intent) => !std::mem::replace(&mut intent.attempted, true),
            _ => false,
        }
    }

    fn refuse_launch(&self, intent: Option<(Uuid, TerminalId)>, reason: String) {
        *self.refused_launch.lock().unwrap() = intent;
        self.finish_close(Ok(()));
        self.publish(None, false, Some(reason), Vec::new());
    }

    fn finish_close(&self, result: Result<(), String>) {
        let retry = result.is_err();
        let mut close = self.close.lock().unwrap();
        let next = if retry {
            CloseState::Open
        } else {
            CloseState::Finished
        };
        if let CloseState::Pending(intent) = std::mem::replace(&mut *close, next) {
            let _ = intent.answer.send(result);
        }
    }

    fn suspend_input(&self) {
        let mut view = self.view.lock().unwrap();
        view.input_suspended = true;
        view.generation = view.generation.wrapping_add(1);
    }

    fn publish(
        &self,
        screen: Option<Arc<Screen>>,
        live: bool,
        problem: Option<String>,
        effects: Vec<Effect>,
    ) {
        let mut view = self.view.lock().unwrap();
        let changed =
            screen.is_some() || live != view.live || problem != view.problem || !effects.is_empty();
        if !changed {
            return;
        }
        if let Some(screen) = screen {
            view.screen = Some(screen);
            self.screen_revision.fetch_add(1, Ordering::Release);
        }
        if view.live != live {
            view.generation = view.generation.wrapping_add(1);
        }
        view.live = live;
        view.input_suspended = false;
        view.problem = problem;
        view.changed = true;
        if !live {
            view.effects.clear();
        } else if view.effects.is_empty() {
            view.effects.extend(effects.into_iter().map(Arc::new));
        }
        self.changed.notify_one();
    }
}

struct Attachment {
    session: SessionId,
    terminal: Option<(Uuid, TerminalId)>,
    open_boot: Option<Uuid>,
    agent: Option<(HarnessKind, WorkspaceId)>,
    lookup: Option<AgentLookup>,
    startup: Option<oneshot::Sender<StartupOutcome>>,
    notification: Option<(AgentNotification, NotificationPermit)>,
    overlays_at: Option<(Uuid, u64)>,
    slot: Arc<Slot>,
    projection: Projection,
    fit: Option<Fit>,
}

enum AgentLookup {
    Admitted(Uuid, TerminalId),
    Receipt(Box<AgentReceipt>),
    Reconnect(AgentReconnect),
    Closing {
        boot: Uuid,
        terminal: TerminalId,
        next_poll: Instant,
        deadline: Instant,
    },
}

impl AgentLookup {
    fn due(&self) -> bool {
        match self {
            Self::Closing { next_poll, .. } => Instant::now() >= *next_poll,
            _ => true,
        }
    }
}

impl Attachment {
    fn refuse_launch(&mut self, intent: Option<(Uuid, TerminalId)>, reason: String) {
        self.slot.refuse_launch(intent, reason.clone());
        self.finish_startup(StartupOutcome::Refused(reason));
    }

    fn finish_startup(&mut self, outcome: StartupOutcome) {
        if let Some(answer) = self.startup.take() {
            let _ = answer.send(outcome);
        }
    }

    fn reconcile(&mut self, inventory: &Inventory) {
        if self.agent.is_none()
            && self.terminal.is_none()
            && self.open_boot.is_none_or(|boot| boot == inventory.boot)
            && let Some(entry) = inventory.sessions.iter().find(|entry| {
                entry.agent.is_none()
                    && entry.terminal.session == self.session
                    && (!entry.closing || self.slot.close_deadline().is_some())
            })
        {
            self.terminal = Some((inventory.boot, entry.terminal));
        }
    }

    fn project_agent(&self, snapshot: &AgentSnapshot) {
        let Some((harness, workspace)) = self.agent else {
            return;
        };
        let Some((boot, terminal)) = self.terminal else {
            return;
        };
        if boot != snapshot.boot {
            return;
        }
        *self.slot.agent_status.lock().unwrap() = snapshot
            .agents
            .iter()
            .find(|agent| {
                agent.terminal == terminal
                    && agent.identity.harness == harness
                    && agent.identity.workspace == workspace
            })
            .cloned();
    }

    fn acknowledge_agent(
        &mut self,
        client: &mut Client,
        notifications: &NotificationGate,
    ) -> Result<(), Error> {
        use guild_session::status::Status;
        if let Some((notice, permit)) = self.notification.take() {
            return self.confirm_notification(client, notice, permit, true);
        }
        let Some(ack) = self.slot.agent_ack.lock().unwrap().take() else {
            return Ok(());
        };
        if self.terminal != Some((client.endpoint().boot, ack.terminal))
            || self.slot.close_deadline().is_some()
            || Arc::strong_count(&self.slot) == 1
            || !self.slot.view.lock().unwrap().live
            || !self
                .slot
                .agent_status
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|status| {
                    status.terminal == ack.terminal
                        && status.completion == ack.completion
                        && status.status == Status::Done
                })
        {
            return Ok(());
        }
        let Some(permit) = notifications.lock().unwrap().clone() else {
            return Ok(());
        };
        if !ack.seen
            && let Some(notice) = client.prepare_agent_notification(ack.terminal, ack.completion)?
        {
            return self.confirm_notification(client, notice, permit, false);
        }
        match client.acknowledge_agent(ack.terminal, ack.completion, ack.seen) {
            Ok(true) => {
                if let Some(status) = self.slot.agent_status.lock().unwrap().as_mut() {
                    if ack.seen {
                        status.seen = ack.completion;
                        status.status = Status::Idle;
                    } else {
                        status.notified = ack.completion;
                        self.slot.chime.store(true, Ordering::Release);
                    }
                }
            }
            Ok(false) => {}
            Err(error) if error.definite_refusal() => {}
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn confirm_notification(
        &mut self,
        client: &mut Client,
        notice: AgentNotification,
        permit: NotificationPermit,
        lookup: bool,
    ) -> Result<(), Error> {
        let reply = client.agent_notification(&notice, lookup);
        #[cfg(test)]
        let reply = if matches!(reply, Ok(true))
            && let Some((received, resume)) = self.slot.notification_probe.lock().unwrap().as_ref()
        {
            received.send(lookup).unwrap();
            if resume.recv_timeout(Duration::from_secs(5)).unwrap() {
                Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())
            } else {
                reply
            }
        } else {
            reply
        };
        match reply {
            Ok(true) => {
                if let Some(status) = self.slot.agent_status.lock().unwrap().as_mut() {
                    status.notified = status.notified.max(notice.completion);
                }
                self.slot.chime.store(true, Ordering::Release);
            }
            Ok(false) => {}
            Err(error)
                if error.definite_refusal() || lookup && error.code(rpc::UNKNOWN_OUTCOME) => {}
            Err(error) => {
                self.notification = Some((notice, permit));
                return Err(error);
            }
        }
        Ok(())
    }

    fn record_binding(&self, inventory: &Inventory) {
        let current = self.terminal.and_then(|(boot, terminal)| {
            inventory.sessions.iter().find(|entry| {
                boot == inventory.boot
                    && entry.terminal == terminal
                    && !entry.closing
                    && !entry.cleanup_unverified
            })
        });
        *self.slot.active.lock().unwrap() = current
            .filter(|entry| entry.running)
            .map(|entry| (inventory.boot, entry.terminal));
        let Some(entry) = current else {
            return;
        };
        if !entry.running {
            let mut view = self.slot.view.lock().unwrap();
            if let Some((harness, workspace)) = self.agent
                && entry
                    .agent
                    .as_ref()
                    .is_some_and(|agent| agent.harness == harness && agent.workspace == workspace)
                && let Some(code) = entry.agent_exit_code.filter(|code| *code != 0)
            {
                view.failure = Some(crate::terminal::failure::Failure {
                    harness,
                    code,
                    network: entry.agent_network_failure,
                });
            }
            if !view.exited {
                view.exited = true;
                view.changed = true;
                view.generation = view.generation.wrapping_add(1);
                self.slot.changed.notify_one();
            }
        }
        let Some((harness, workspace)) = self.agent else {
            return;
        };
        let identity = entry.agent.as_ref().filter(|identity| {
            entry.agent_bound && identity.harness == harness && identity.workspace == workspace
        });
        if let Some(conversation) = identity.and_then(|identity| identity.conversation.as_ref()) {
            *self.slot.binding.lock().unwrap() = Some(AgentReconnect {
                boot: inventory.boot,
                terminal: entry.terminal,
                workspace,
                harness,
                conversation: conversation.clone(),
            });
        }
    }

    fn confirm_retirement(&mut self) {
        self.slot.finish_close(Ok(()));
        self.slot.retired.store(true, Ordering::Release);
        self.lookup = None;
    }

    fn resolve_agent(&mut self, client: &mut Client) -> Result<(), Error> {
        let Some(lookup) = &mut self.lookup else {
            return Ok(());
        };
        let result = match lookup {
            AgentLookup::Admitted(boot, terminal) => {
                let (harness, workspace) = self.agent.expect("managed attachment");
                let inventory = client.inventory()?;
                let entry = inventory.sessions.iter().find(|e| {
                    inventory.boot == *boot
                        && e.terminal == *terminal
                        && !e.closing
                        && !e.cleanup_unverified
                        && e.agent
                            .as_ref()
                            .is_some_and(|a| a.harness == harness && a.workspace == workspace)
                });
                if entry.is_some_and(|e| !e.agent_bound) {
                    // A CLI can need manual input before it binds. Admission proves only the PTY.
                    Ok(*terminal)
                } else if let Some(conversation) = entry
                    .filter(|e| e.agent_bound)
                    .and_then(|e| e.agent.as_ref()?.conversation.clone())
                {
                    client
                        .reconnect_agent(&AgentReconnect {
                            boot: *boot,
                            terminal: *terminal,
                            workspace,
                            harness,
                            conversation,
                        })
                        .map(|a| a.terminal)
                } else {
                    Err(Error::AgentRuntimeChanged)
                }
            }
            AgentLookup::Receipt(receipt) => client.agent_receipt(receipt),
            AgentLookup::Reconnect(target) => {
                client.reconnect_agent(target).map(|agent| agent.terminal)
            }
            AgentLookup::Closing {
                boot,
                terminal,
                next_poll,
                deadline,
            } => {
                if client.terminal_retired(*boot, *terminal)? {
                    self.confirm_retirement();
                } else if client.endpoint().boot != *boot || Instant::now() >= *deadline {
                    self.lookup = None;
                } else {
                    *next_poll = Instant::now() + Duration::from_millis(250);
                }
                return Ok(());
            }
        };
        match result {
            Ok(terminal) => {
                self.terminal = Some((client.endpoint().boot, terminal));
                *self.slot.admission.lock().unwrap() = self.terminal;
                self.finish_startup(StartupOutcome::Launched);
            }
            Err(error) if !error.definite_refusal() && !error.code(rpc::UNKNOWN_OUTCOME) => {
                return Err(error);
            }
            Err(error) => {
                let saved = match lookup {
                    AgentLookup::Admitted(boot, terminal) => Some((*boot, *terminal)),
                    AgentLookup::Reconnect(target) => Some((target.boot, target.terminal)),
                    AgentLookup::Receipt(_) | AgentLookup::Closing { .. } => None,
                };
                if let Some((boot, terminal)) =
                    saved.filter(|(boot, _)| *boot == client.endpoint().boot)
                {
                    let closing = client
                        .inventory()?
                        .sessions
                        .iter()
                        .any(|entry| entry.terminal == terminal && entry.closing);
                    if client.terminal_retired(boot, terminal)? {
                        self.confirm_retirement();
                        return Ok(());
                    }
                    if closing {
                        self.slot
                            .publish(None, false, Some(error.to_string()), Vec::new());
                        let now = Instant::now();
                        self.lookup = Some(AgentLookup::Closing {
                            boot,
                            terminal,
                            next_poll: now + Duration::from_millis(250),
                            deadline: now + CLOSE_TIMEOUT,
                        });
                        return Ok(());
                    }
                }
                self.finish_startup(
                    if error.code(rpc::UNKNOWN_OUTCOME)
                        || matches!(error, Error::AgentRuntimeChanged)
                    {
                        StartupOutcome::Unknown
                    } else {
                        StartupOutcome::Refused(error.to_string())
                    },
                );
                self.slot
                    .publish(None, false, Some(error.to_string()), Vec::new());
            }
        }
        self.lookup = None;
        Ok(())
    }
}

struct Actor {
    commands: mpsc::SyncSender<commands::Delivery>,
    launches: Arc<[AtomicBool; 3]>,
    pending_commands: Vec<commands::Pending>,
    checkpoint_launches: Vec<(ManagedOpen, Arc<Slot>)>,
    activation: ActivationSlot,
    pinned: Option<Uuid>,
    connected: Option<InitialConnection>,
    lifetime: EffectiveLifetime,
    notifications: NotificationGate,
    jobs: JobInventory,
    jobs_at: Option<(Uuid, u64)>,
    job_lookups: Vec<JobLookup>,
    report: watch::Sender<Connection>,
    restart: bool,
    state: StateDirectory,
    writer: Uuid,
    inbox: mpsc::Receiver<Request>,
    stopping: Arc<AtomicBool>,
    connection: Arc<Mutex<Option<Arc<Stop>>>>,
    child: Option<Child>,
    views: Vec<Attachment>,
    live_lookups: Vec<LiveLookup>,
    heartbeat: Instant,
    ide: Arc<Mutex<IdeMailbox>>,
}

impl Actor {
    fn run(mut self) {
        let socket = SocketPath::new(&self.state, Path::new("/tmp"));
        let expected = Endpoint::local(&self.state, env!("CARGO_PKG_VERSION"));
        let mut client = None;
        let mut next_connect = Instant::now();
        let mut launch = self.pinned.is_none();
        let mut launch_until = Instant::now() + BUNDLE_REPLACEMENT_WAIT;
        let mut next_ide_poll = Instant::now();
        let mut latest: Option<guild_session::server::client::Change> = None;
        let mut diagnostic = None;
        while !self.stopping.load(Ordering::Acquire) {
            if self
                .child
                .as_mut()
                .is_some_and(|child| child.try_wait().is_ok_and(|s| s.is_some()))
            {
                self.child = None;
            }
            if self.restart {
                self.restart = false;
                self.pinned = None;
                client = None;
                diagnostic = None;
                self.stale(None);
                self.report.send_replace(Connection::Connecting);
                launch = true;
                launch_until = Instant::now() + BUNDLE_REPLACEMENT_WAIT;
                next_connect = Instant::now();
            }
            if client.is_none() && Instant::now() >= next_connect {
                match (&socket, &expected) {
                    (Ok(socket), Ok(expected)) => {
                        let attempted_launch = std::mem::take(&mut launch);
                        match self.connect(socket, expected, attempted_launch) {
                            Ok(connected) => {
                                tracing::info!(boot = %connected.endpoint().boot, build = %connected.endpoint().build, "Desktop attached to the local session server");
                                for prompted in [false, true] {
                                    self.launches[usize::from(prompted)].store(
                                        connected.launch_commands(prompted),
                                        Ordering::Release,
                                    );
                                }
                                self.launches[2].store(
                                    connected.supports_agent_launch_policy(),
                                    Ordering::Release,
                                );
                                client = Some(connected);
                                self.heartbeat = Instant::now();
                                diagnostic = None;
                            }
                            Err(Error::Io(error))
                                if attempted_launch
                                    && error.kind() == io::ErrorKind::WouldBlock
                                    && Instant::now() < launch_until =>
                            {
                                launch = true;
                                diagnostic = None;
                            }
                            Err(error) => {
                                let error = error.to_string();
                                if diagnostic.as_ref() != Some(&error) {
                                    tracing::warn!(%error, "session server connection not verified");
                                }
                                diagnostic = Some(error);
                            }
                        }
                    }
                    _ => {
                        diagnostic =
                            Some("The local session server endpoint could not be verified.".into())
                    }
                }
                next_connect = Instant::now() + BACKOFF;
            }
            match self.inbox.recv_timeout(TICK) {
                Ok(request) => {
                    if let Err(error) = self.handle(&mut client, request) {
                        diagnostic = Some(error.to_string());
                        client = None;
                    }
                    for _ in 0..15 {
                        if self.restart {
                            break;
                        }
                        let Ok(request) = self.inbox.try_recv() else {
                            break;
                        };
                        if let Err(error) = self.handle(&mut client, request) {
                            diagnostic = Some(error.to_string());
                            client = None;
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if self.restart {
                continue;
            }
            for (open, slot) in std::mem::take(&mut self.checkpoint_launches) {
                if let Err(error) = self.handle(&mut client, Request::Managed(open, slot)) {
                    diagnostic = Some(error.to_string());
                    client = None;
                }
            }
            let mut inventory = None;
            let checked = (|| {
                self.resolve_live(client.as_mut())?;
                self.resolve_jobs(client.as_mut())?;
                if let Some(client) = client.as_mut() {
                    for view in &mut self.views {
                        if view.lookup.as_ref().is_some_and(AgentLookup::due) {
                            // A reconnect can be read-only. Check exit before the first fit or input.
                            self.heartbeat = Instant::now();
                            view.resolve_agent(client)?;
                        }
                    }
                    let boot = client.endpoint().boot;
                    if self.views.iter().any(|view| {
                        view.agent.is_none()
                            && view.terminal.is_none()
                            && view.open_boot.is_none_or(|expected| expected == boot)
                    }) {
                        let current = client.inventory()?;
                        for view in &mut self.views {
                            view.reconcile(&current);
                        }
                        inventory = Some(current);
                    }
                }
                self.refresh_closes(client.as_mut(), inventory)
            })();
            if let Err(error) = checked {
                diagnostic = Some(error.to_string());
                client = None;
            }
            if let Some(connected) = client.as_mut() {
                let checked = (|| {
                    let pending = {
                        let state = self.lifetime.lock().unwrap();
                        state.effective.and(state.pending)
                    };
                    if let Some(saved) = pending {
                        connected.apply_lifetime(saved)?;
                        self.lifetime
                            .lock()
                            .unwrap()
                            .observe(Some((connected.endpoint().boot, saved)));
                        self.report.send_modify(|_| {});
                    }
                    if Instant::now() >= self.heartbeat {
                        let ack = self
                            .activation
                            .lock()
                            .unwrap()
                            .as_ref()
                            .filter(|a| a.handled)
                            .map(|a| a.token);
                        let sent = Instant::now();
                        let next = connected.activation(ack)?;
                        let mut slot = self.activation.lock().unwrap();
                        if next.as_ref().map(|a| a.token) != slot.as_ref().map(|a| a.token) {
                            *slot = next.map(|a| Activation {
                                boot: connected.endpoint().boot,
                                token: a.token,
                                deadline: sent + Duration::from_millis(a.remaining_ms.min(15000)),
                                handled: false,
                            });
                        }
                        drop(slot);
                        self.refresh_overlays(connected)?;
                        self.refresh_jobs(connected)?;
                        if connected.lifecycle() {
                            for _ in 0..32 {
                                let cursor = latest.as_ref().map(|change| change.cursor);
                                let Some(change) = connected.next_change(cursor)? else {
                                    break;
                                };
                                latest = Some(change);
                            }
                            // A new view or a reattached link still needs an unchanged cut.
                            if let Some(change) = &latest {
                                for view in &self.views {
                                    view.record_binding(&change.inventory);
                                    view.project_agent(&change.agents);
                                }
                            }
                        } else {
                            let inventory = connected.inventory()?;
                            for view in &self.views {
                                view.record_binding(&inventory);
                            }
                            if self.views.iter().any(|view| view.agent.is_some())
                                && let Some(snapshot) = connected.agent_snapshot()?
                            {
                                for view in &self.views {
                                    view.project_agent(&snapshot);
                                }
                            }
                        }
                        self.refresh_panels(connected)?;
                        self.heartbeat = Instant::now() + Duration::from_millis(500);
                    }
                    self.refresh(connected)?;
                    if Instant::now() >= next_ide_poll {
                        self.exchange_commands(connected)?;
                        self.poll_ide(connected)?;
                        next_ide_poll = Instant::now() + Duration::from_millis(64);
                    }
                    for view in &mut self.views {
                        view.acknowledge_agent(connected, &self.notifications)?;
                    }
                    Ok::<(), Error>(())
                })();
                if let Err(error) = checked {
                    diagnostic = Some(error.to_string());
                    client = None;
                }
            }
            let status = match &client {
                Some(client) => Connection::Running {
                    boot: client.endpoint().boot,
                },
                None => {
                    self.stale(diagnostic.clone());
                    diagnostic
                        .clone()
                        .map_or(Connection::Connecting, Connection::Unverified)
                }
            };
            self.report.send_if_modified(|previous| {
                if *previous == status {
                    return false;
                }
                *previous = status;
                true
            });
        }
    }

    fn poll_ide(&mut self, client: &mut Client) -> Result<(), Error> {
        if self.ide.lock().unwrap().events.len() >= 32 {
            return Ok(());
        }
        match client.poll_ide() {
            Ok(events) => {
                let mut ide = self.ide.lock().unwrap();
                ide.online = true;
                ide.events.extend(events);
            }
            Err(error) if error.definite_refusal() => self.ide.lock().unwrap().disconnect(),
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn stale(&mut self, diagnostic: Option<String>) {
        *self.activation.lock().unwrap() = None;
        self.lifetime.lock().unwrap().observe(None);
        self.ide.lock().unwrap().disconnect();
        for view in &mut self.views {
            *view.slot.active.lock().unwrap() = None;
            view.projection.invalidate();
            view.fit = None;
            if view.slot.close_deadline().is_none() {
                view.slot
                    .publish(None, false, diagnostic.clone(), Vec::new());
            }
        }
    }

    fn connect(
        &mut self,
        socket: &SocketPath,
        expected: &Endpoint,
        may_launch: bool,
    ) -> Result<Client, Error> {
        let mut waiting_until = None;
        loop {
            let initial = self.connected.take();
            let stop = match &initial {
                Some((_, stop)) => stop.clone(),
                None => Stop::new()?,
            };
            *self.connection.lock().unwrap() = Some(stop.clone());
            if self.stopping.load(Ordering::Acquire) {
                return Err(io::Error::from(io::ErrorKind::Interrupted).into());
            }
            let connected = match initial {
                Some((client, _)) => Ok(client),
                None => Client::connect_only(
                    socket,
                    &expected.identity,
                    self.writer,
                    stop,
                    self.pinned,
                    None,
                ),
            };
            match connected {
                Ok(mut client) => {
                    let effective = if let Some(mut current) = client.lifetime()? {
                        match self.state.lifetime() {
                            Ok(saved) if !saved.revision.is_nil() && saved != current => {
                                client.apply_lifetime(saved)?;
                                current = saved;
                            }
                            Err(error) => {
                                tracing::warn!(%error,"could not read saved server lifetime")
                            }
                            _ => {}
                        }
                        Some((client.endpoint().boot, current))
                    } else {
                        None
                    };
                    self.lifetime.lock().unwrap().observe(effective);
                    return Ok(client);
                }
                Err(Error::Io(error))
                    if may_launch
                        && self.pinned.is_none()
                        && waiting_until.is_none()
                        && error.kind() == io::ErrorKind::NotFound =>
                {
                    self.child = Some(start_server(self.state.path(), &self.stopping)?);
                    waiting_until = Some(Instant::now() + STARTUP);
                }
                Err(error) if waiting_until.is_some_and(|until| Instant::now() < until) => {
                    if self
                        .child
                        .as_mut()
                        .is_some_and(|child| child.try_wait().is_ok_and(|s| s.is_some()))
                    {
                        return Err(error);
                    }
                }
                Err(error) => return Err(error),
            }
            std::thread::park_timeout(Duration::from_millis(20));
        }
    }

    fn resolve_live(&mut self, mut client: Option<&mut Client>) -> Result<(), Error> {
        let mut index = 0;
        while index < self.live_lookups.len() {
            let lookup = &self.live_lookups[index];
            let outcome = if let Some(client) = client.as_deref_mut() {
                match live_outcome(client.agent_delivery_receipt(&lookup.submission)) {
                    Ok(outcome) => outcome,
                    Err(error)
                        if !error.code(rpc::UNKNOWN_OUTCOME) && Instant::now() < lookup.until =>
                    {
                        return Err(error);
                    }
                    Err(_) if Instant::now() >= lookup.until => LiveOutcome::Unknown,
                    Err(_) => {
                        index += 1;
                        continue;
                    }
                }
            } else if Instant::now() >= lookup.until {
                LiveOutcome::Unknown
            } else {
                index += 1;
                continue;
            };
            self.heartbeat = Instant::now();
            let lookup = self.live_lookups.swap_remove(index);
            let _ = lookup.answer.send(outcome);
        }
        Ok(())
    }

    fn register_panel(
        &self,
        client: &Client,
        panel: &PanelAdmission,
        terminal: TerminalId,
        deadline: Instant,
    ) -> Result<Uuid, Error> {
        let socket = SocketPath::new(&self.state, Path::new("/tmp"))?;
        client.panel_fence(&socket, terminal, deadline, |stream| panel.hold(stream))
    }

    fn submit_live(
        &mut self,
        client: Option<&mut Client>,
        request: LiveRequest,
    ) -> Result<(), Error> {
        let LiveRequest {
            ordinary,
            restored_pi,
            slot,
            target,
            epoch,
            prompt,
            deadline,
            answer,
            permit,
            panel,
        } = request;
        let Some(client) = client.filter(|client| client.endpoint().boot == target.boot) else {
            let _ = answer.send(LiveOutcome::Refused(UNAVAILABLE.into()));
            return Ok(());
        };
        if Instant::now() >= deadline
            || !slot.upgrade().is_some_and(|slot| {
                slot.close_deadline().is_none()
                    && slot.active.lock().unwrap().as_ref() == Some(&(target.boot, target.terminal))
                    && slot.view.lock().unwrap().live
                    && slot.binding.lock().unwrap().as_ref() == Some(&target)
            })
        {
            let _ = answer.send(LiveOutcome::Refused(LIVE_NOT_READY.into()));
            return Ok(());
        }
        let terminal = target.terminal;
        let input = if ordinary {
            client.prepare_task_send(target, epoch, prompt)
        } else if restored_pi {
            client.prepare_restored_pi_submission(target, epoch, prompt, deadline)
        } else {
            client.prepare_agent_submission(target, epoch, prompt)
        };
        let mut submission = match input {
            Ok(submission) => submission,
            Err(error) => {
                let _ = answer.send(LiveOutcome::Refused(error.to_string()));
                return if error.definite_refusal() {
                    Ok(())
                } else {
                    Err(error)
                };
            }
        };
        let admitted = self
            .register_panel(client, &panel, terminal, deadline)
            .and_then(|fence| client.fence_submission(&mut submission, fence, deadline));
        if let Err(error) = admitted {
            let _ = answer.send(LiveOutcome::Refused(error.to_string()));
            return Ok(());
        }
        // Refresh before exchanging command replies: the next wait must not
        // observe the previous turn's completion after a successful send.
        self.heartbeat = Instant::now();
        match live_outcome(client.submit_agent(&submission)) {
            Ok(outcome) => {
                let _ = answer.send(outcome);
                Ok(())
            }
            Err(error) => {
                self.live_lookups.push(LiveLookup {
                    submission,
                    until: Instant::now() + CLOSE_TIMEOUT,
                    answer,
                    _permit: permit,
                });
                Err(error)
            }
        }
    }

    fn run_job_request(
        &mut self,
        client: Option<&mut Client>,
        boot: Uuid,
        job: JobRequest,
        answer: JobAnswer,
    ) -> Result<(), Error> {
        let Some(client) = client.filter(|client| client.endpoint().boot == boot) else {
            let _ = answer.send(Err(UNAVAILABLE.into()));
            return Ok(());
        };
        let result = match job {
            JobRequest::Control(scope, id, action, target) => {
                client.job_control(scope, id, action, target.as_ref())
            }
            JobRequest::Native(id, action) => client.native_job_control(id, action),
            JobRequest::Launch(launch) => {
                let operation = match client.reserve_job_operation() {
                    Ok(operation) => operation,
                    Err(error) => {
                        let _ = answer.send(Err(error.to_string()));
                        return if error.definite_refusal() {
                            Ok(())
                        } else {
                            Err(error)
                        };
                    }
                };
                let sent = Instant::now();
                match launch.send(client, operation, false, sent + Duration::from_secs(4)) {
                    Err(error) if !error.definite_refusal() || error.code(rpc::UNKNOWN_OUTCOME) => {
                        self.job_lookups.push(JobLookup {
                            boot,
                            operation,
                            launch,
                            until: sent + Duration::from_secs(8),
                            answer,
                        });
                        return if error.definite_refusal() {
                            Ok(())
                        } else {
                            Err(error)
                        };
                    }
                    result => result,
                }
            }
        };
        match result {
            Ok(job) => {
                let _ = answer.send(Ok((boot, job)));
                Ok(())
            }
            Err(error) => {
                let _ = answer.send(Err(error.to_string()));
                if error.definite_refusal() {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    fn resolve_jobs(&mut self, mut client: Option<&mut Client>) -> Result<(), Error> {
        let mut index = 0;
        while index < self.job_lookups.len() {
            let lookup = &self.job_lookups[index];
            let result = if Instant::now() >= lookup.until
                || client
                    .as_ref()
                    .is_some_and(|c| c.endpoint().boot != lookup.boot)
            {
                Err("The original job outcome is unknown; inspect Terminal Jobs before starting another".into())
            } else if let Some(client) = client.as_deref_mut() {
                match lookup
                    .launch
                    .send(client, lookup.operation, true, lookup.until)
                {
                    Ok(job) => Ok((lookup.boot, job)),
                    Err(error) if error.code(rpc::UNKNOWN_OUTCOME) => {
                        index += 1;
                        continue;
                    }
                    Err(error) if error.definite_refusal() => Err(error.to_string()),
                    Err(error) => return Err(error),
                }
            } else {
                index += 1;
                continue;
            };
            let lookup = self.job_lookups.swap_remove(index);
            let _ = lookup.answer.send(result);
        }
        Ok(())
    }

    fn refresh_jobs(&mut self, client: &mut Client) -> Result<(), Error> {
        let boot = client.endpoint().boot;
        let since = self
            .jobs_at
            .filter(|(known, _)| *known == boot)
            .map(|(_, revision)| revision);
        let first = match client.job_page(since, 0) {
            Ok(first) => first,
            Err(Error::JobsUnsupported) => return Ok(()),
            Err(error) => return Err(error),
        };
        if since == Some(first.revision) {
            return Ok(());
        }
        let mut rows = first.jobs;
        let mut next = first.next;
        while let Some(offset) = next {
            let page = client.job_page(None, offset)?;
            if page.revision != first.revision {
                return Ok(());
            }
            if offset != rows.len() || page.next.is_some_and(|end| end <= offset) {
                return Err(Error::Protocol);
            }
            rows.extend(page.jobs);
            next = page.next;
        }
        self.jobs_at = Some((boot, first.revision));
        *self.jobs.lock().unwrap() = Some((boot, first.revision, rows));
        Ok(())
    }

    fn handle(&mut self, client: &mut Option<Client>, request: Request) -> Result<(), Error> {
        match request {
            Request::Job(boot, job, answer) => {
                return self.run_job_request(client.as_mut(), boot, job, answer);
            }
            Request::JobScreen(boot, terminal, slot) => {
                self.views.push(Attachment {
                    session: terminal.session,
                    terminal: Some((boot, terminal)),
                    open_boot: None,
                    agent: None,
                    lookup: None,
                    startup: None,
                    notification: None,
                    overlays_at: None,
                    slot,
                    projection: Projection::default(),
                    fit: None,
                });
            }
            Request::Overlay(action, answer) => {
                use guild_session::command::Answer;
                let Some(client) = client.as_mut() else {
                    let _ = answer.send(Answer::Refused {
                        because: UNAVAILABLE.into(),
                    });
                    return Ok(());
                };
                let TextOverlay {
                    session,
                    operation,
                    id,
                    title,
                    text,
                } = action;
                let result = client
                    .change_text_overlay(session, &operation, &id, &title, &text)
                    .and_then(|()| client.session_overlays(session, false));
                match result {
                    Ok(overlays) => {
                        for view in &self.views {
                            if view.terminal.is_some_and(|(boot, terminal)| {
                                boot == client.endpoint().boot && terminal.session == session
                            }) {
                                *view.slot.overlays.lock().unwrap() = Some(overlays.clone());
                            }
                        }
                        let _ = answer.send(Answer::Overlays { overlays });
                    }
                    Err(error) => {
                        let _ = answer.send(Answer::Refused {
                            because: error.to_string(),
                        });
                        if !error.definite_refusal() {
                            return Err(error);
                        }
                    }
                }
            }
            Request::Live(request) => return self.submit_live(client.as_mut(), request),
            Request::IdeAnswer(generation, connection, id, result) => {
                let current = self.ide.lock().unwrap().generation;
                if generation == current
                    && let Some(client) = client.as_mut()
                    && let Err(error) = client.answer_ide(connection, id, result)
                    && !error.definite_refusal()
                {
                    return Err(error);
                }
            }
            Request::Inventory(answer) => {
                if let Some(client) = client.as_mut() {
                    match client.work() {
                        Ok(inventory) => {
                            let _ = answer.send(Ok(inventory));
                        }
                        Err(error) => {
                            let _ = answer.send(Err(error.to_string()));
                            return Err(error);
                        }
                    }
                } else {
                    let _ = answer.send(Err(UNAVAILABLE.into()));
                }
            }
            Request::Restart(boot, revision, answer) => {
                if let Some(client) = client.as_mut() {
                    match self.restart_server(client, boot, revision) {
                        Ok(outcome) => {
                            let _ = answer.send(Ok(outcome));
                        }
                        Err(error) => {
                            let _ = answer.send(Err(error.to_string()));
                            return Err(error);
                        }
                    }
                } else {
                    let _ = answer.send(Err(UNAVAILABLE.into()));
                }
            }
            Request::Open(session, command, shared) => {
                // A view can publish Close just before dropping its slot.
                let abandoned = Arc::strong_count(&shared) == 1;
                if shared.close_deadline().is_some() {
                    if command.is_some() {
                        shared.finish_close(Ok(()));
                        return Ok(());
                    }
                } else if abandoned {
                    return Ok(());
                }
                let mut attachment = Attachment {
                    session,
                    terminal: None,
                    open_boot: None,
                    agent: None,
                    lookup: None,
                    startup: None,
                    notification: None,
                    overlays_at: None,
                    slot: shared,
                    projection: Projection::default(),
                    fit: None,
                };
                if let Some(command) = command {
                    let Some(client) = client.as_mut() else {
                        attachment.slot.publish(None, false, Some("The session server is not connected. Open a new shell once it is running.".into()), Vec::new());
                        return Ok(());
                    };
                    let boot = client.endpoint().boot;
                    match client.open(&command) {
                        Ok(terminal) => attachment.terminal = Some((boot, terminal)),
                        Err(error) => {
                            attachment.slot.publish(
                                None,
                                false,
                                Some(error.to_string()),
                                Vec::new(),
                            );
                            if error.definite_refusal() {
                                return Ok(());
                            }
                            attachment.open_boot = Some(boot);
                            self.views.push(attachment);
                            return Err(error);
                        }
                    }
                }
                self.views.push(attachment);
            }
            Request::PanelOpen(target, launch, slot) => {
                self.open_panel(client.as_mut(), target, launch, slot)?;
            }
            Request::RestorePanels(views) => {
                for (target, slot) in views {
                    self.open_panel(None, target, None, slot)?;
                }
            }
            Request::PanelControl(target, control, answer) => {
                let outcome = client
                    .as_mut()
                    .filter(|client| client.endpoint().boot == target.boot)
                    .map(|client| match control {
                        panels::Control::Stop => client.stop_panel(target.boot, target.terminal),
                        panels::Control::Clear => client.clear_panel(target.boot, target.terminal),
                    });
                self.heartbeat = Instant::now();
                match outcome {
                    Some(Ok(())) => {
                        let _ = answer.send(Ok(()));
                    }
                    Some(Err(error)) => {
                        let _ = answer.send(Err(error.to_string()));
                        if !error.definite_refusal() {
                            return Err(error);
                        }
                    }
                    None => {
                        let _ = answer.send(Err(UNAVAILABLE.into()));
                    }
                }
            }
            Request::Managed(mut open, slot) => {
                let closing = slot.close_deadline().is_some();
                if matches!(open, ManagedOpen::Launch(_)) && closing {
                    slot.finish_close(Ok(()));
                    return Ok(());
                }
                if Arc::strong_count(&slot) == 1 && !closing {
                    return Ok(());
                }
                if let ManagedOpen::Launch(plan) = &mut open
                    && let Some(write) = plan.layout_write.take()
                {
                    let reason = match write.try_recv() {
                        Ok(Ok(())) => None,
                        Err(mpsc::TryRecvError::Empty) if self.checkpoint_launches.len() < 128 => {
                            plan.layout_write = Some(write);
                            self.checkpoint_launches.push((open, slot));
                            return Ok(());
                        }
                        Ok(Err(error)) => Some(error.to_string()),
                        Err(_) => {
                            Some("The session's launch checkpoint could not be confirmed.".into())
                        }
                    };
                    if let Some(reason) = reason {
                        if let Some(answer) = plan
                            .startup
                            .as_mut()
                            .and_then(|startup| startup.answer.take())
                        {
                            let _ = answer.send(StartupOutcome::Refused(reason.clone()));
                        }
                        slot.refuse_launch(plan.layout_intent, reason);
                        return Ok(());
                    }
                }
                let (session, harness, workspace) = match &open {
                    ManagedOpen::Admitted(_, terminal, harness, workspace) => {
                        (terminal.session, *harness, *workspace)
                    }
                    ManagedOpen::Launch(plan) => (
                        plan.record.id,
                        plan.record
                            .runs
                            .harness()
                            .expect("managed launch has a harness"),
                        plan.record.workspace,
                    ),
                    ManagedOpen::Reconnect(target) => {
                        (target.terminal.session, target.harness, target.workspace)
                    }
                };
                let mut attachment = Attachment {
                    session,
                    agent: Some((harness, workspace)),
                    terminal: None,
                    open_boot: None,
                    lookup: None,
                    startup: None,
                    notification: None,
                    overlays_at: None,
                    slot,
                    projection: Projection::default(),
                    fit: None,
                };
                match open {
                    ManagedOpen::Admitted(boot, terminal, ..) => {
                        attachment.lookup = Some(AgentLookup::Admitted(boot, terminal));
                    }
                    ManagedOpen::Reconnect(target) => {
                        attachment.lookup = Some(AgentLookup::Reconnect(target));
                    }
                    ManagedOpen::Launch(mut plan) => {
                        let startup = plan.startup.take();
                        let mut source = None;
                        let mut deadline = None;
                        let prompt = startup.and_then(|startup| {
                            source = startup.source;
                            deadline = startup.deadline;
                            attachment.startup = startup.answer;
                            startup.prompt
                        });
                        let retry = plan.retry.take().map(|(target, answer)| {
                            attachment.startup = Some(answer);
                            target
                        });
                        let intent = plan.layout_intent;
                        let Some(client) = client.as_mut() else {
                            attachment.refuse_launch(intent, UNAVAILABLE.into());
                            return Ok(());
                        };
                        let (command, identity, mut options) =
                            match plan.command(self.state.path(), client, retry, deadline) {
                                Ok(launch) => launch,
                                Err(reason) => {
                                    attachment.refuse_launch(intent, reason);
                                    return Ok(());
                                }
                            };
                        let record = guild_session::server::commands::Record {
                            project: plan.record.project,
                            workspace: plan.record.workspace,
                            task: plan.record.task,
                            had_turn: plan.record.had_turn,
                        };
                        if let Some(deadline) = deadline {
                            source = source.or_else(|| attachment.slot.panel_admission());
                            let admitted = source
                                .as_ref()
                                .zip(plan.previous.as_ref())
                                .filter(|(_, target)| target.boot == client.endpoint().boot)
                                .ok_or(Error::AgentRuntimeChanged)
                                .and_then(|(panel, target)| {
                                    self.register_panel(client, panel, target.terminal, deadline)
                                });
                            match admitted {
                                Ok(fence) => {
                                    options.get_or_insert_with(Default::default).fence = Some(fence)
                                }
                                Err(error) => {
                                    let reason = error.to_string();
                                    attachment.refuse_launch(intent, reason);
                                    return Ok(());
                                }
                            }
                        }
                        let outcome = client.launch_record(
                            command,
                            identity,
                            record,
                            plan.previous,
                            prompt,
                            options,
                        );
                        #[cfg(test)]
                        let outcome = outcome.map(|mut open| {
                            if open.outcome.is_ok()
                                && attachment
                                    .slot
                                    .lose_agent_launch_reply
                                    .swap(false, Ordering::AcqRel)
                            {
                                open.outcome =
                                    Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                            }
                            open
                        });
                        match outcome {
                            Ok(open) => match open.outcome {
                                Ok(terminal) => {
                                    attachment.terminal = Some((client.endpoint().boot, terminal));
                                    *attachment.slot.admission.lock().unwrap() =
                                        attachment.terminal;
                                    attachment.finish_startup(StartupOutcome::Launched);
                                }
                                Err(error) if !error.definite_refusal() => {
                                    attachment.lookup =
                                        Some(AgentLookup::Receipt(Box::new(open.receipt)));
                                    self.views.push(attachment);
                                    return Err(error);
                                }
                                Err(error) => {
                                    attachment.refuse_launch(intent, error.to_string());
                                    return Ok(());
                                }
                            },
                            Err(error) => {
                                attachment.refuse_launch(intent, error.to_string());
                                return Ok(());
                            }
                        }
                    }
                }
                self.views.push(attachment);
            }
            Request::Input(slot, generation, bytes, paste) => {
                let Some(slot) = slot.upgrade() else {
                    return Ok(());
                };
                let target = self
                    .views
                    .iter()
                    .find(|view| Arc::ptr_eq(&view.slot, &slot))
                    .and_then(|view| view.terminal);
                let is_current = {
                    let live = slot.view.lock().unwrap();
                    live.live && !live.input_suspended && live.generation == generation
                };
                let (Some(client), Some((boot, terminal))) = (client.as_mut(), target) else {
                    if paste.is_some() {
                        slot.report_paste(
                            "Terminal paste was not queued: the connection changed.".into(),
                        );
                    }
                    return Ok(());
                };
                if !is_current || boot != client.endpoint().boot || slot.close_deadline().is_some()
                {
                    if paste.is_some() {
                        slot.report_paste(
                            "Terminal paste was not queued: the attachment changed.".into(),
                        );
                    }
                    return Ok(());
                }
                if paste.is_some() {
                    if let Err(error) = client.paste(terminal, &bytes) {
                        if error.definite_refusal() {
                            slot.report_paste(format!("Terminal paste was refused: {error}."));
                        } else {
                            slot.report_paste("The session server could not confirm the paste. It was not retried.".into());
                            return Err(error);
                        }
                    }
                } else if let Err(error) = client.input(terminal, &bytes) {
                    if let Some(view) = self
                        .views
                        .iter_mut()
                        .find(|view| Arc::ptr_eq(&view.slot, &slot))
                    {
                        view.projection.invalidate();
                    }
                    slot.publish(None, false, Some(error.to_string()), Vec::new());
                    if !error.definite_refusal() {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    fn refresh_closes(
        &mut self,
        mut client: Option<&mut Client>,
        mut inventory: Option<Inventory>,
    ) -> Result<(), Error> {
        for view in &self.views {
            let Some(deadline) = view.slot.close_deadline() else {
                continue;
            };
            if Instant::now() >= deadline {
                view.slot.finish_close(Err(CLOSE_UNKNOWN.into()));
                continue;
            }
            let Some(client) = client.as_deref_mut() else {
                continue;
            };
            let Some((boot, terminal)) = view.terminal else {
                view.slot.finish_close(Err(CLOSE_UNKNOWN.into()));
                continue;
            };
            if boot != client.endpoint().boot {
                let panel = view.slot.dock_panel.lock().unwrap().is_some();
                view.slot.finish_close(if panel {
                    Ok(())
                } else {
                    Err(CLOSE_UNKNOWN.into())
                });
                continue;
            }
            if self.views.iter().any(|other| {
                other.terminal == view.terminal
                    && Arc::strong_count(&other.slot) > 1
                    && matches!(*other.slot.close.lock().unwrap(), CloseState::Open)
            }) {
                view.slot.finish_close(Ok(()));
                continue;
            }
            if inventory.is_none() {
                inventory = Some(client.inventory()?);
            }
            match inventory
                .as_ref()
                .unwrap()
                .sessions
                .iter()
                .find(|entry| entry.terminal == terminal)
            {
                None => {
                    if client.terminal_retired(boot, terminal)? {
                        view.slot.finish_close(Ok(()));
                    } else {
                        view.slot.finish_close(Err(CLOSE_UNKNOWN.into()));
                    }
                }
                Some(entry) if entry.cleanup_unverified => {
                    view.slot.finish_close(Err(CLOSE_UNKNOWN.into()));
                }
                Some(entry) if entry.closing => (),
                Some(_) if !view.slot.admit_close_attempt() => (),
                #[cfg(test)]
                Some(_) if view.slot.lose_close_request.swap(false, Ordering::AcqRel) => {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
                }
                Some(_) => match client.close(terminal) {
                    Ok(()) => (),
                    Err(error) if error.code(rpc::TERMINAL_NOT_FOUND) => (),
                    Err(error) if error.definite_refusal() => {
                        view.slot.finish_close(Err(error.to_string()));
                    }
                    Err(error) => return Err(error),
                },
            }
        }
        self.views
            .retain(|view| match *view.slot.close.lock().unwrap() {
                CloseState::Open => Arc::strong_count(&view.slot) > 1,
                CloseState::Pending(_) => true,
                CloseState::Finished => false,
            });
        Ok(())
    }

    fn restart_server(
        &mut self,
        client: &mut Client,
        boot: Uuid,
        revision: u64,
    ) -> Result<Restarted, Error> {
        if client.endpoint().boot != boot {
            return client.work().map(Restarted::Changed);
        }
        let exit = ProcessExit::observe(client.peer_pid())?;
        match client.guarded_stop(boot, revision) {
            Ok(()) => {}
            Err(error) if error.code(rpc::INVENTORY_CHANGED) => {
                return client.work().map(Restarted::Changed);
            }
            Err(error) => return Err(error),
        }
        self.stale(None);
        self.report.send_replace(Connection::Connecting);
        exit.wait(&self.stopping)?;
        if !self.state.runtime_is_clear().map_err(io::Error::other)? {
            return Err(io::Error::other("The previous server left an unverified runtime").into());
        }
        self.restart = true;
        Ok(Restarted::Replacing)
    }

    fn refresh_overlays(&mut self, client: &mut Client) -> Result<(), Error> {
        let boot = client.endpoint().boot;
        let Some(revision) = client.overlay_revision()? else {
            return Ok(());
        };
        for view in &mut self.views {
            let Some((known_boot, terminal)) = view.terminal else {
                continue;
            };
            if view.overlays_at == Some((boot, revision)) {
                continue;
            }
            let overlays = if known_boot == boot {
                client.overlays(terminal.session)?
            } else {
                Vec::new()
            };
            *view.slot.overlays.lock().unwrap() = Some(overlays);
            view.overlays_at = Some((boot, revision));
        }
        Ok(())
    }

    fn refresh(&mut self, client: &mut Client) -> Result<(), Error> {
        let boot = client.endpoint().boot;
        for view in &mut self.views {
            if view.slot.close_deadline().is_some() || Arc::strong_count(&view.slot) == 1 {
                continue;
            }
            let slot = &view.slot;
            let Some((owned_boot, terminal)) = view.terminal else {
                if view.agent.is_some() {
                    continue;
                }
                let problem = match view.open_boot {
                    Some(expected) if expected != boot => {
                        "The shell was opened on the previous server."
                    }
                    Some(_) => "The session server could not confirm that the shell opened.",
                    None => "No running server terminal matches this tab.",
                };
                slot.publish(None, false, Some(problem.into()), Vec::new());
                continue;
            };
            if owned_boot != boot {
                slot.view.lock().unwrap().previous_server = true;
                slot.publish(
                    None,
                    false,
                    Some("The terminal belonged to a previous server.".into()),
                    Vec::new(),
                );
                continue;
            }
            if slot
                .dock_panel
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(_, phase)| !matches!(phase, panels::Phase::Ready(_)))
            {
                continue;
            }
            let fit = slot.desired.lock().unwrap().clone();
            let update = (|| {
                let slot = &view.slot;
                let mut changed = !view.projection.is_live();
                if changed {
                    client.baseline(terminal, &mut view.projection)?;
                }
                if let Some(fit) = fit
                    && view.fit.as_ref() != Some(&fit)
                    && !(view.agent.is_some() && slot.view.lock().unwrap().exited)
                {
                    let geometry = view.projection.current().unwrap().header.geometry;
                    let size = fit.size.unwrap_or(geometry);
                    let resized = geometry != size;
                    if resized {
                        slot.publish(None, false, None, Vec::new());
                    }
                    if let Err(error) = client.resize(terminal, size, &fit.display) {
                        if view.agent.is_none() || !error.code(rpc::ADMISSION_REFUSED) {
                            return Err(error);
                        }
                        // The agent can exit between inventory and fit. Do not drop other attachments.
                        view.record_binding(&client.inventory()?);
                        if !slot.view.lock().unwrap().exited {
                            return Err(error);
                        }
                    }
                    view.fit = Some(fit);
                    if resized {
                        client.baseline(terminal, &mut view.projection)?;
                        changed = true;
                    }
                }
                if !changed {
                    changed =
                        client.delta(terminal, &mut view.projection, || slot.suspend_input())?;
                }
                let effects = client.effects(terminal)?;
                let screen = if changed {
                    view.projection.retained()
                } else {
                    None
                };
                slot.publish(screen, true, None, effects);
                Ok::<(), Error>(())
            })();
            if let Err(error) = update {
                view.projection.invalidate();
                view.slot
                    .publish(None, false, Some(error.to_string()), Vec::new());
                if error.code(rpc::TERMINAL_NOT_FOUND) || error.needs_baseline() {
                    continue;
                }
                return Err(error);
            }
        }
        Ok(())
    }
}

struct ProcessExit(std::os::fd::OwnedFd);

impl ProcessExit {
    fn observe(pid: u32) -> io::Result<Self> {
        use std::os::fd::FromRawFd;
        // Register before a successful stop reply can allow the peer to exit.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let owned = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        let change = libc::kevent {
            ident: pid as _,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0
            || unsafe { libc::kevent(fd, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) }
                < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(owned))
    }

    fn wait(&self, stop: &AtomicBool) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let deadline = Instant::now() + STARTUP;
        let interval = libc::timespec {
            tv_sec: 0,
            tv_nsec: 32_000_000,
        };
        while Instant::now() < deadline && !stop.load(Ordering::Acquire) {
            let mut event = std::mem::MaybeUninit::uninit();
            let read = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    &interval,
                )
            };
            if read == 1 {
                let event = unsafe { event.assume_init() };
                if event.flags & libc::EV_ERROR == 0 && event.fflags & libc::NOTE_EXIT != 0 {
                    return Ok(());
                }
                return Err(io::Error::other("Could not verify the session server exit"));
            }
            if read < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
        Err(io::Error::other(
            "The previous server exit could not be verified",
        ))
    }
}

fn start_server(state: &Path, cancel: &AtomicBool) -> io::Result<Child> {
    use guild_session::update::{bundle, installation};
    let desktop = std::env::current_exe()?;
    let (path, stdin) = if let Some(app) = installation::enclosing_app(&desktop) {
        let gate = installation::launch(app).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "The Guild installation is being replaced",
                )
            } else {
                error
            }
        })?;
        let path = bundle::verified_server(app, cancel).map_err(io::Error::other)?;
        (path, Stdio::from(gate))
    } else {
        let path = desktop.with_file_name("guild-server");
        if !cfg!(debug_assertions) || !path.symlink_metadata()?.is_file() {
            return Err(io::Error::other(
                "No verified bundled session server is available",
            ));
        }
        (path, Stdio::null())
    };
    std::process::Command::new(path)
        .args([std::ffi::OsStr::new("--state-dir"), state.as_os_str()])
        .env_remove(guild_session::SESSION_VAR)
        .env_remove(guild_session::SOCKET_VAR)
        .env_remove(guild_session::HOOK_SOCKET_VAR)
        .stdin(stdin)
        .stdout(Stdio::null())
        .spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::{self, Look};
    use portable_pty::CommandBuilder;

    fn parked_server(state: &StateDirectory) -> (Backend, Actor, Uuid) {
        state
            .writer()
            .unwrap()
            .set_mode(Mode::ExperimentalServer)
            .unwrap();
        let startup = DesktopStartup::qualify(state.path()).unwrap();
        let (worker, actor) = Worker::pair(state.clone(), startup.writer.generation(), None);
        let boot = Uuid::new_v4();
        actor.report.send_replace(Connection::Running { boot });
        let backend = Backend {
            startup,
            next_mode: Some(Mode::ExperimentalServer),
            writing_mode: false,
            checking_runtime: false,
            worker: Some(worker),
            error: None,
            runtime: None,
            receipts: vec![],
            views: vec![],
            panels_restored: false,
            draining: false,
        };
        (backend, actor, boot)
    }

    #[gpui::test]
    fn manual_server_watch_projects_bindings_and_activity_without_acknowledging(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext as _;
        use guild_session::{
            Desk, Runs, SessionMode,
            status::{Status, Why},
        };
        if !crate::root::isolation::isolated_test(concat!(
            module_path!(),
            "::manual_server_watch_projects_bindings_and_activity_without_acknowledging"
        )) {
            return;
        }
        let state = StateDirectory::open(&crate::paths::state_dir()).unwrap();
        let (backend, actor, boot) = parked_server(&state);
        cx.update(|cx| cx.set_global(backend));
        let checkout = state.path().join("fixture");
        std::fs::create_dir(&checkout).unwrap();
        let mut desk = Desk::default();
        let project = desk.open_in(desk.active_workspace(), &checkout);
        desk.look_at(Some(project), None);
        let session = desk.add_session(SessionRecord::new(
            "Pi".into(),
            project,
            checkout.clone(),
            Runs::Pi(SessionMode::Terminal),
        ));
        let terminal = TerminalId {
            session,
            generation: Uuid::new_v4(),
        };
        assert!(desk.record_server_admission(boot, terminal));
        let root = cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx));
        root.update(cx, |root, cx| {
            root.set_sound_player(|_| panic!("manual preview played a sound"));
            root.restore_tab(session, cx);
        });
        let Request::Managed(ManagedOpen::Admitted(owner, requested, harness, workspace), slot) =
            actor.inbox.try_recv().unwrap()
        else {
            panic!("expected the original PTY")
        };
        assert_eq!(
            (owner, requested, harness),
            (boot, terminal, HarnessKind::Pi)
        );
        let target = AgentReconnect {
            boot,
            terminal,
            workspace,
            harness,
            conversation: Uuid::new_v4().to_string(),
        };
        *slot.binding.lock().unwrap() = Some(target.clone());
        slot.publish(None, true, None, vec![]);
        let report = |status| {
            *slot.agent_status.lock().unwrap() = Some(AgentStatus {
                terminal,
                identity: ManagedAgent {
                    harness: target.harness,
                    workspace,
                    conversation: Some(target.conversation.clone()),
                    resume: false,
                },
                status,
                observed: true,
                turns: 1,
                completion: u64::from(status == Status::Done),
                seen: 0,
                notified: 0,
                lost_reports: 0,
                pi_status: None,
                input: Default::default(),
            });
        };
        report(Status::Working);
        let window = cx.add_window(|_, _| gpui::Empty);
        window
            .update(cx, |_, window, cx| {
                root.update(cx, |root, cx| root.watch_manual_server(window, cx))
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(
            root.read_with(cx, |root, _| root.status_of(session)),
            Status::Working
        );
        guild_session::flush();
        assert!(checkout.join(".guild/state.json").is_file());
        let saved = guild_session::persist::load(&state.path().join("workspace.json"));
        assert_eq!(
            saved.session(session).unwrap().server_runtime.as_ref(),
            Some(&target)
        );
        for status in [Status::Waiting(Why::Question), Status::Done] {
            report(status);
            cx.executor().advance_clock(crate::watch::LATENCY);
            cx.run_until_parked();
            root.read_with(cx, |root, _| {
                assert_eq!(root.status_of(session), status);
                assert!(
                    !root.integrations.external() && root.hooks.is_none() && root.ide.is_none()
                );
                assert_eq!(root.dock_badge, 0);
            });
            assert!(slot.agent_ack.lock().unwrap().is_none());
        }

        #[derive(Clone, Default, serde::Deserialize)]
        struct Slow;
        impl guild_session::store::Normalise for Slow {}
        impl serde::Serialize for Slow {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                std::thread::sleep(std::time::Duration::from_millis(350));
                serializer.serialize_unit()
            }
        }
        guild_session::flush();
        let mut late = target.clone();
        late.conversation = Uuid::new_v4().to_string();
        *slot.binding.lock().unwrap() = Some(late.clone());
        guild_session::Store::new(state.path().join("slow.json"))
            .save_soon(&Slow)
            .unwrap();
        cx.quit();
        let physical: guild_session::project_state::ProjectState =
            serde_json::from_slice(&std::fs::read(checkout.join(".guild/state.json")).unwrap())
                .unwrap();
        assert_eq!(
            physical
                .sessions
                .iter()
                .find(|s| s.id == session)
                .unwrap()
                .server_runtime
                .as_ref(),
            Some(&late)
        );
    }

    #[gpui::test]
    fn deferred_quit_rechecks_lifetime_after_saving_quick_note(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        if !crate::root::isolation::isolated_test(concat!(
            module_path!(),
            "::deferred_quit_rechecks_lifetime_after_saving_quick_note"
        )) {
            return;
        }
        let state = StateDirectory::open(&crate::paths::state_dir()).unwrap();
        let (backend, actor, _) = parked_server(&state);
        let checkout = tempfile::tempdir().unwrap();
        let mut desk = guild_session::Desk::default();
        let project = desk.open_in(desk.active_workspace(), checkout.path());
        desk.look_at(Some(project), None);
        cx.executor().allow_parking();
        cx.update(|cx| {
            crate::editor::init(cx);
            crate::actions::install(cx);
            cx.set_global(backend);
        });
        let root = cx.new(|cx| {
            let mut root = crate::Root::diagnostic(desk, state.path().into(), cx);
            root.active_project = Some(project);
            root.isolated_render = true;
            root
        });
        let (_, cx) = cx.add_window_view(|w, cx| gpui_component::Root::new(root.clone(), w, cx));
        cx.update(|w, cx| {
            w.activate_window();
            w.simulate_next_frame(cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-cmd-n");
        cx.run_until_parked();
        let note = state
            .path()
            .join("scratches")
            .join(crate::scratch::NOTE.to_string());
        let quits = std::rc::Rc::new(std::cell::Cell::new(0));
        for (writing, expected) in [(true, "x"), (false, "xx")] {
            cx.simulate_keystrokes("x");
            cx.update(|w, cx| {
                root.update(cx, |root, cx| {
                    assert!(root.dirty_scratches(cx, |_| true));
                    let count = quits.clone();
                    assert!(!root.may_quit_then(w, cx, move |_| count.set(count.get() + 1)));
                    assert!(root.asking);
                    actor.lifetime.lock().unwrap().writing = writing;
                });
            });
            cx.run_until_parked();
            assert_eq!(std::fs::read_to_string(&note).unwrap(), expected);
            assert_eq!(
                quits.get(),
                usize::from(!writing),
                "deferred Quit while writing={writing}"
            );
            root.read_with(cx, |root, cx| {
                assert!(!root.asking && !root.dirty_scratches(cx, |_| true));
                if writing {
                    let saving = root.ui().text(crate::i18n::Text::LifetimeSaving);
                    assert!(root.notices.visible().any(|(_, n)| n.text == saving));
                }
            });
            actor.lifetime.lock().unwrap().writing = false;
        }
    }

    #[gpui::test]
    fn custom_lifetime_keys_and_quit_with_a_stalled_connection(cx: &mut gpui::TestAppContext) {
        use gpui::{AppContext as _, px};
        use guild_session::server::lifetime::Unit;
        if !crate::root::isolation::isolated_test(concat!(
            module_path!(),
            "::custom_lifetime_keys_and_quit_with_a_stalled_connection"
        )) {
            return;
        }
        let state = StateDirectory::open(&crate::paths::state_dir()).unwrap();
        let (backend, actor, boot) = parked_server(&state);
        actor
            .lifetime
            .lock()
            .unwrap()
            .observe(Some((boot, Saved::default())));
        let mut root = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            crate::editor::init(cx);
            crate::actions::install(cx);
            cx.set_global(backend);
            let entity =
                cx.new(|cx| crate::Root::diagnostic(Default::default(), state.path().into(), cx));
            entity.update(cx, |root, cx| {
                root.isolated_render = true;
                root.open_settings_at(crate::view::settings::Section::Terminal, cx);
            });
            root = Some(entity.clone());
            gpui_component::Root::new(entity, window, cx)
        });
        let root = root.unwrap();
        cx.simulate_resize(gpui::size(px(1160.), px(900.)));
        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            cx.run_until_parked();
            let bounds = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("missing {id}"));
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
        };
        let draft = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| root.read(cx).lifetime.draft.clone())
        };
        use crate::view::settings::choices::Value as Setting;
        cx.update(|_, cx| {
            root.update(cx, |root, cx| {
                assert_eq!(root.settings_choices(Setting::Lifetime(None)).len(), 5);
                root.take_setting(Setting::Lifetime(None), cx);
                root.take_setting(Setting::LifetimeUnit(Unit::Hours), cx);
                assert_eq!(root.lifetime.draft, Some(("1".into(), Unit::Hours)));
                assert_eq!(
                    state.lifetime().unwrap(),
                    Saved::default(),
                    "editing is not Apply"
                );
                root.take_setting(Setting::Lifetime(Some(LifetimeChoice::Hour)), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(draft(cx), None);
        let hour = state.lifetime().unwrap();
        assert_eq!(hour.choice, LifetimeChoice::Hour);
        actor.lifetime.lock().unwrap().observe(Some((boot, hour)));
        actor.report.send_modify(|_| {});
        click(cx, "setting-lifetime");
        click(cx, "menu-item-3");
        cx.simulate_keystrokes("cmd-a 0 enter");
        assert_eq!(draft(cx), Some(("0".into(), Unit::Hours)));
        cx.simulate_keystrokes("cmd-a 1 2 escape");
        assert_eq!(draft(cx), None);
        click(cx, "setting-lifetime");
        click(cx, "menu-item-3");
        cx.simulate_keystrokes("cmd-a 2 4");
        click(cx, "lifetime-unit");
        click(cx, "menu-item-2");
        assert_eq!(draft(cx), Some(("24".into(), Unit::Days)));
        assert_eq!(state.lifetime().unwrap(), hour);
        assert!(
            cx.update(|window, cx| crate::text_field::focused(window, cx)),
            "field lost focus"
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let saved = state.lifetime().unwrap();
        assert_eq!(Some(saved.choice), LifetimeChoice::custom("24", Unit::Days));
        assert_eq!(draft(cx), None);
        assert_eq!(cx.update(|_, cx| pending_lifetime(cx)), Some(saved));
        let observe = |observed: Option<Saved>| {
            actor
                .lifetime
                .lock()
                .unwrap()
                .observe(observed.map(|saved| (boot, saved)));
            actor.report.send_replace(if observed.is_some() {
                Connection::Running { boot }
            } else {
                Connection::Connecting
            });
        };
        observe(Some(saved));
        observe(None);
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| pending_lifetime(cx)),
            None,
            "an ACK followed by disconnect is not pending"
        );
        observe(Some(saved));
        let file = state.path().join("server-lifetime.json");
        let previous = file.with_extension("previous");
        std::fs::rename(&file, &previous).unwrap();
        std::fs::create_dir(&file).unwrap();
        let never = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                root.update(cx, |root, cx| {
                    root.take_setting(
                        crate::view::settings::choices::Value::Lifetime(Some(
                            LifetimeChoice::Never,
                        )),
                        cx,
                    );
                    assert!(writing_lifetime(cx));
                    assert!(
                        !root.may_close_window(window, cx),
                        "quit accepted an unsaved timeout"
                    );
                    assert!(quit_after_backend_cleanup(cx));
                    assert!(!cx.global::<Backend>().draining);
                })
            });
            cx.run_until_parked();
            assert!(!cx.update(|_, cx| writing_lifetime(cx)));
        };
        never(cx);
        assert_eq!(cx.update(|_, cx| pending_lifetime(cx)), None);
        assert_eq!(
            cx.update(|_, cx| effective_lifetime(cx)),
            Some((boot, saved))
        );
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&previous, &file).unwrap();
        assert_eq!(state.lifetime().unwrap(), saved);
        never(cx);
        let committed = state.lifetime().unwrap();
        assert_eq!(committed.choice, LifetimeChoice::Never);
        observe(None);
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| pending_lifetime(cx)), Some(committed));
        assert!(
            cx.update(|window, cx| root.update(cx, |root, cx| root.may_close_window(window, cx)))
        );
        observe(Some(committed));
        assert_eq!(cx.update(|_, cx| pending_lifetime(cx)), None);
        assert_eq!(state.lifetime().unwrap(), committed);
        cx.run_until_parked();
        click(cx, "setting-lifetime");
        click(cx, "menu-item-3");
        cx.simulate_keystrokes("cmd-a 4 2");
        click(cx, "apply-lifetime");
        assert_eq!(
            Some(state.lifetime().unwrap().choice),
            LifetimeChoice::custom("42", Unit::Minutes)
        );
    }

    #[test]
    fn an_unconfirmed_open_reconciles_only_its_own_session_on_the_original_boot() {
        use guild_session::server::client::Entry;
        let boot = Uuid::new_v4();
        let session = SessionId::new();
        let terminal = TerminalId {
            session,
            generation: Uuid::new_v4(),
        };
        let mut attachment = Attachment {
            session,
            open_boot: Some(boot),
            agent: None,
            lookup: None,
            startup: None,
            notification: None,
            overlays_at: None,
            terminal: None,
            slot: Arc::new(Slot::default()),
            projection: Projection::default(),
            fit: None,
        };
        let inventory = |observed, id, closing| Inventory {
            boot: observed,
            inventory_revision: 1,
            sessions: vec![Entry {
                agent: None,
                agent_bound: false,
                agent_exit_code: None,
                agent_network_failure: false,
                terminal: id,
                name: "Shell".into(),
                running: true,
                closing,
                cleanup_unverified: false,
            }],
        };
        attachment.reconcile(&inventory(Uuid::new_v4(), terminal, false));
        attachment.reconcile(&inventory(
            boot,
            TerminalId {
                session: SessionId::new(),
                ..terminal
            },
            false,
        ));
        attachment.reconcile(&inventory(boot, terminal, true));
        let mut managed: Inventory = serde_json::from_value(serde_json::json!({
            "boot": boot, "inventory_revision": 1,
            "sessions": [{"terminal": terminal, "name": "Claude", "running": true,
                "closing": false, "cleanup_unverified": false, "agent": {
                    "harness": "claude", "workspace": Uuid::new_v4(),
                    "conversation": Uuid::new_v4().to_string(), "resume": false
                }}]
        }))
        .unwrap();
        let final_screen = &mut managed;
        final_screen.sessions[0].running = false;
        final_screen.sessions[0].agent_bound = true;
        let agent = final_screen.sessions[0].agent.as_ref().unwrap();
        attachment.agent = Some((agent.harness, agent.workspace));
        attachment.terminal = Some((boot, terminal));
        attachment.record_binding(final_screen);
        assert_eq!(
            attachment
                .slot
                .binding
                .lock()
                .unwrap()
                .as_ref()
                .map(|b| b.terminal),
            Some(terminal),
            "a first observation after exit still qualifies the exact final screen"
        );
        attachment.terminal = None;
        attachment.agent = None;
        attachment.slot = Arc::new(Slot::default());
        attachment.reconcile(&managed);
        assert!(
            attachment.terminal.is_none(),
            "shell restore cannot recover a managed process"
        );
        attachment.reconcile(&inventory(boot, terminal, false));
        assert_eq!(attachment.terminal, Some((boot, terminal)));
        attachment
            .slot
            .publish(None, false, Some("disconnected".into()), Vec::new());
        let mut exit = inventory(boot, terminal, false);
        exit.sessions[0].running = false;
        exit.boot = Uuid::new_v4();
        attachment.record_binding(&exit);
        exit.boot = boot;
        exit.sessions[0].terminal.generation = Uuid::new_v4();
        attachment.record_binding(&exit);
        exit.sessions[0].terminal = terminal;
        exit.sessions[0].closing = true;
        attachment.record_binding(&exit);
        exit.sessions.clear();
        attachment.record_binding(&exit);
        assert!(!attachment.slot.view.lock().unwrap().exited);
    }

    #[test]
    fn isolated_managed_server_tabs_reattach_all_four_harnesses() {
        run_managed_tabs_fixture(false, false, false);
    }

    #[test]
    #[ignore = "requires an isolated host with no external OpenCode holder"]
    fn isolated_server_resumes_stopped_opencode_without_other_holders() {
        run_managed_tabs_fixture(true, false, false);
    }

    #[test]
    fn isolated_common_api_launch_and_guarded_send() {
        run_managed_tabs_fixture(false, true, false);
    }

    #[test]
    fn isolated_managed_launch_preserves_configured_options() {
        run_managed_tabs_fixture(false, false, true);
    }

    #[test]
    fn failed_managed_retry_replaces_only_the_admitted_pane_after_reattach() {
        for kind in ["claude", "codex", "opencode"] {
            isolated_tabs(false, false, false, kind, "fresh");
            if kind != "opencode" {
                isolated_tabs(false, false, false, kind, "bound");
            }
        }
    }

    #[test]
    fn retry_continues_claude_history_saved_before_session_start() {
        isolated_tabs(false, false, false, "claude", "history");
    }

    #[test]
    fn lost_agent_launch_reply_reattaches_on_the_same_boot() {
        isolated_tabs(false, false, false, "claude", "layout-launch");
    }

    #[test]
    fn a_saved_launch_intent_survives_an_older_tab_strip() {
        isolated_tabs(false, false, false, "claude", "layout-old-strip");
    }

    #[test]
    fn a_lost_launch_reply_recovers_from_the_global_copy_after_checkout_write_failure() {
        isolated_tabs(false, false, false, "claude", "layout-global-only");
    }

    #[test]
    fn a_saved_bound_launch_survives_an_older_tab_strip() {
        isolated_tabs(false, false, false, "claude", "layout-old-strip-bound");
    }

    #[test]
    fn a_definitely_refused_launch_can_be_closed_without_a_server_receipt() {
        isolated_tabs(false, false, false, "claude", "layout-refused");
    }

    #[test]
    fn a_launch_cannot_run_when_neither_checkpoint_copy_can_commit() {
        isolated_tabs(false, false, false, "claude", "layout-no-checkpoint");
    }

    #[test]
    fn confirmed_agent_close_is_not_restored_from_an_older_layout() {
        isolated_tabs(false, false, false, "claude", "layout-close");
    }

    #[test]
    fn replacement_desktop_observes_close_cleanup_that_was_still_pending() {
        isolated_tabs(false, false, false, "claude", "layout-close-pending");
    }

    #[test]
    fn a_close_lost_before_the_effect_does_not_hide_a_live_agent() {
        isolated_tabs(false, false, false, "claude", "layout-close-not-sent");
    }

    #[test]
    fn an_unconfirmed_agent_close_keeps_its_project() {
        isolated_tabs(false, false, false, "claude", "layout-project-close");
    }

    #[test]
    fn an_uncertain_close_request_is_not_replayed_after_reconnect() {
        isolated_tabs(false, false, false, "claude", "layout-close-wire-lost");
    }

    #[test]
    fn an_unqualified_layout_identity_does_not_attach_or_close_an_agent() {
        for scenario in ["layout-wrong-boot", "layout-unknown-generation"] {
            isolated_tabs(false, false, false, "claude", scenario);
        }
    }

    #[test]
    fn a_broken_server_placeholder_does_not_discard_its_saved_placement() {
        isolated_tabs(false, false, false, "claude", "layout-broken-view");
    }

    #[test]
    fn retry_adopts_the_replacement_after_renaming_its_pane() {
        isolated_tabs(false, false, false, "claude", "rename");
    }

    fn run_managed_tabs_fixture(resume_opencode: bool, common: bool, configured: bool) {
        isolated_tabs(resume_opencode, common, configured, "", "");
    }

    fn isolated_tabs(
        resume_opencode: bool,
        common: bool,
        configured: bool,
        kind: &str,
        retry: &str,
    ) {
        let fixture = tempfile::Builder::new()
            .prefix("gld-ms-")
            .tempdir_in("/tmp")
            .unwrap();
        let dir = fixture.path();
        for child in ["bin", "scripts", "home", "state", "project", "zdot", "xdg"] {
            std::fs::create_dir(dir.join(child)).unwrap();
        }
        std::fs::write(dir.join("project/.owned-gld-012-fixture"), []).unwrap();
        for name in ["claude", "codex", "opencode", "pi"] {
            let script = dir.join("scripts").join(name);
            std::fs::write(
                &script,
                include_bytes!("../../tests/fixtures/server-harness.py"),
            )
            .unwrap();
            crate::fixture_script::install(
                &dir.join("bin").join(name),
                &format!("exec /usr/bin/python3 '{}' \"$@\"\n", script.display()),
            );
        }
        if common {
            use std::os::unix::fs::{PermissionsExt, symlink};
            let bin = dir.join("bin");
            let dist = dir.join("@earendil-works/pi-coding-agent/dist");
            std::fs::create_dir_all(dist.join("bundle")).unwrap();
            let bundled = dist.join("bundle/cli.js");
            std::fs::write(&bundled, "#!/bin/sh\nif [ \"$1\" = --version ]; then printf 'pi 99.0.0\\n'; exit 0; fi\nexit 93\n").unwrap();
            std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::write(dist.join("cli.js"), "fixture").unwrap();
            std::fs::remove_file(bin.join("pi")).unwrap();
            symlink(&bundled, bin.join("pi")).unwrap();
            let node = bin.join("node");
            std::fs::write(
                &node,
                r#"#!/bin/sh
case "$1" in */runtime.mjs) test -s "$1" || exit 94;; *) exit 95;; esac
shift
if [ "$1" = --check ]; then
    test -f "$2" || exit 96
    printf 'guild-pi-guarded-input-v1\n'
    exit 0
fi
shift
exec /usr/bin/python3 -I "$(dirname "$0")/../scripts/pi" "$@"
"#,
            )
            .unwrap();
            std::fs::set_permissions(node, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "root::server::tests::managed_server_tabs_fixture",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("HOME", dir.join("home"))
            .env(
                "PATH",
                format!(
                    "{}:/usr/bin:/bin:/usr/sbin:/sbin",
                    dir.join("bin").display()
                ),
            )
            .env("SHELL", if common { "/bin/zsh" } else { "/bin/sh" })
            .env("ZDOTDIR", dir.join("zdot"))
            .env("XDG_CONFIG_HOME", dir.join("xdg"))
            .env_remove("GUILD_SERVER_ROUTE")
            .env_remove("GUILD_RUNTIME")
            .env("CODEX_HOME", dir.join("home/.codex"))
            .env("CLAUDE_CONFIG_DIR", dir.join("home/.claude"))
            .env("GUILD_STATE_DIR", dir.join("state"))
            .env("GUILD_NO_GLOBAL_HOOKS", "1")
            .env_remove("GUILD_SOCKET")
            .env_remove("GUILD_SESSION")
            .env_remove("GUILD_HOOK_SOCKET")
            .env("GUILD_MANAGED_SERVER_FIXTURE", dir)
            .env(
                "GLD105_LAYOUT",
                if retry.starts_with("layout-") {
                    retry
                } else {
                    ""
                },
            )
            .env(
                "GLD103_RETRY",
                if retry.starts_with("layout-") {
                    ""
                } else {
                    retry
                },
            )
            .env("GLD103_KIND", kind)
            .env("GUILD_COMMON_FIXTURE", if common { "1" } else { "0" })
            .env(
                "GLD103_CAPTURE_OPTIONS",
                if common || configured { "1" } else { "0" },
            )
            .env("GLD103_EXPECT_OPTIONS", if configured { "1" } else { "0" })
            .env("OPENCODE_CONFIG_CONTENT", r#"{"share":"disabled"}"#)
            .env(
                "GUILD_TEST_STOPPED_OPENCODE",
                if resume_opencode { "1" } else { "0" },
            )
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[gpui::test]
    #[ignore = "run by isolated_managed_server_tabs_reattach_all_four_harnesses"]
    fn managed_server_tabs_fixture(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use guild_session::{Desk, Runs, SessionMode, status::Status};
        use std::sync::atomic::AtomicUsize;

        static CHIMES: AtomicUsize = AtomicUsize::new(0);
        fn sound(name: &str) {
            assert_eq!(name, "Glass");
            CHIMES.fetch_add(1, Ordering::Relaxed);
        }

        struct Server(Child);
        impl Drop for Server {
            fn drop(&mut self) {
                if self.0.try_wait().ok().flatten().is_none() {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
        }
        fn until<T>(mut take: impl FnMut() -> Option<T>, why: &str) -> T {
            let end = Instant::now() + Duration::from_secs(8);
            loop {
                if let Some(value) = take() {
                    return value;
                }
                assert!(Instant::now() < end, "{why}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let dir =
            std::path::PathBuf::from(std::env::var_os("GUILD_MANAGED_SERVER_FIXTURE").unwrap());
        let checkout = dir.join("project").canonicalize().unwrap();
        let state = StateDirectory::open(&dir.join("state")).unwrap();
        state
            .writer()
            .unwrap()
            .set_mode(Mode::ExperimentalServer)
            .unwrap();
        let binary = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("guild-server");
        assert!(
            binary.is_file(),
            "build guild-server before running the Desktop fixture"
        );
        let mut server = Server(
            std::process::Command::new(&binary)
                .arg("--state-dir")
                .arg(state.path())
                .spawn()
                .unwrap(),
        );
        let socket = SocketPath::new(&state, Path::new("/tmp")).unwrap();
        // Desktop owns the first hello, so the readiness probe sends no frames.
        until(
            || match socket.connect(Duration::from_millis(10)) {
                Ok(_) => Some(()),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound
                            | io::ErrorKind::PermissionDenied
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    None
                }
                Err(error) => panic!("fixture server connect: {error}"),
            },
            "fixture server did not accept a qualified connection",
        );
        let mut desk = Desk::default();
        let project = desk.open_in(desk.active_workspace(), &checkout);
        let layout = std::env::var("GLD105_LAYOUT").unwrap();
        let unread = (layout == "layout-unknown-generation").then(|| {
            use guild_session::project_state::{self, OpenTab, ProjectState, SeatState, Shows};
            let path = dir.join("unread");
            std::fs::create_dir(&path).unwrap();
            let workspace = desk.add_workspace("Unopened fixture", None).unwrap();
            let project = desk.open_in(workspace, &path);
            let mut record = guild_session::SessionRecord::new(
                "Unread".into(),
                project,
                path.clone(),
                Runs::Shell,
            );
            record.workspace = workspace;
            let id = record.id;
            project_state::save(
                &path,
                &ProjectState {
                    sessions: vec![record],
                    seats: [(
                        workspace,
                        SeatState {
                            tabs: vec![OpenTab::showing(Shows::Session(id))],
                            active: Some(0),
                            ..Default::default()
                        },
                    )]
                    .into(),
                    ..Default::default()
                },
            )
            .unwrap();
            let path = path.canonicalize().unwrap();
            (path, dir.join("unread-away"), id)
        });
        desk.look_at(Some(project), None);
        cx.update(|cx| DesktopStartup::qualify(state.path()).unwrap().install(cx));
        let boot = until(
            || {
                cx.update(|cx| match connection(cx) {
                    Some(Connection::Running { boot }) => Some(boot),
                    _ => None,
                })
            },
            "Desktop did not attach to the fixture server",
        );
        // Run the deterministic disk task before Root subscribes to the OS worker's watch.
        let write = cx.update(|cx| save_lifetime(cx, LifetimeChoice::Hour).unwrap());
        cx.run_until_parked();
        let saved = until(
            || {
                cx.update(|cx| {
                    effective_lifetime(cx)
                        .filter(|(id, saved)| *id == boot && saved.choice == LifetimeChoice::Hour)
                })
            },
            "lifetime not acknowledged",
        )
        .1;
        drop(write);
        assert_eq!(state.lifetime().unwrap(), saved);
        until(
            || {
                std::fs::read_dir(dir.join("home/.claude/ide"))
                    .ok()?
                    .flatten()
                    .any(|entry| entry.path().extension().is_some_and(|ext| ext == "lock"))
                    .then_some(())
            },
            "the isolated IDE adapter never announced its port",
        );
        cx.update(crate::editor::init);
        let first = cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx));
        let runs = [
            Runs::Claude(SessionMode::Terminal),
            Runs::Codex(SessionMode::Terminal),
            Runs::OpenCode(SessionMode::Terminal),
            Runs::Pi(SessionMode::Terminal),
        ];
        let retry = std::env::var("GLD103_RETRY").unwrap();
        if !layout.is_empty() {
            let closing_pending = layout == "layout-close-pending";
            let closing = layout == "layout-close" || closing_pending;
            let old_strip = matches!(
                layout.as_str(),
                "layout-old-strip" | "layout-old-strip-bound"
            );
            let global_only = layout == "layout-global-only";
            let lost_launch =
                global_only || matches!(layout.as_str(), "layout-launch" | "layout-old-strip");
            let refused = layout == "layout-refused";
            let no_checkpoint = layout == "layout-no-checkpoint";
            cx.executor().allow_parking();
            let global = state.path().join("workspace.json");
            let project_state = guild_session::project_state::dir(&checkout).join("state.json");
            if no_checkpoint || global_only {
                for path in std::iter::once(&project_state).chain(no_checkpoint.then_some(&global))
                {
                    for destination in [path.clone(), path.with_extension("json.bak")] {
                        std::fs::create_dir_all(&destination).unwrap();
                        std::fs::write(destination.join("blocked"), []).unwrap();
                    }
                }
            }
            let id = first.update(cx, |root, cx| {
                if !no_checkpoint {
                    root.restore_tabs(cx);
                }
                LOSE_NEXT_AGENT_LAUNCH_REPLY.set(lost_launch);
                REFUSE_NEXT_AGENT_LAUNCH.set(refused);
                root.open_tab_with_selection(
                    project,
                    Runs::Claude(SessionMode::Terminal),
                    Some("original startup text".to_owned()),
                    true,
                    None,
                    cx,
                )
                .unwrap()
            });
            if no_checkpoint || refused {
                until(
                    || {
                        first.read_with(cx, |root, cx| {
                            let body = root
                                .tabs
                                .iter()
                                .flat_map(crate::Tab::bodies)
                                .find(|body| body.session() == Some(id))?;
                            assert!(
                                !checkout.join("layout-starts").exists(),
                                "the harness ran without a durable launch intent"
                            );
                            match body {
                                crate::Body::Broken { .. } => Some(()),
                                crate::Body::Terminal { view, .. } => {
                                    view.read(cx).server_view()?.snapshot().problem.map(|_| ())
                                }
                                _ => panic!("not a launch view"),
                            }
                        })
                    },
                    "the uncommitted launch did not settle",
                );
                if refused {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let tab = root
                            .tabs
                            .iter()
                            .find(|tab| tab.sessions().any(|session| session == id))
                            .unwrap()
                            .id;
                        root.close_tab(tab, cx);
                        assert!(
                            root.tabs
                                .iter()
                                .all(|tab| !tab.sessions().any(|session| session == id)),
                            "a definite refusal stranded the tab waiting for a nonexistent runtime"
                        );
                        let record = root.desk.session(id).unwrap();
                        assert!(!record.open && record.server_launch_intent.is_none());
                    });
                }
                drop(first);
                cx.update(|cx| drop(cx.remove_global::<Backend>()));
                let endpoint = Endpoint::local(&state, "fixture").unwrap();
                let writer = until(|| state.writer().ok(), "writer stayed held");
                let mut client = Client::connect(
                    &socket,
                    &endpoint.identity,
                    writer.generation(),
                    Stop::new().unwrap(),
                )
                .unwrap();
                assert!(client.inventory().unwrap().sessions.is_empty());
                let work = client.work().unwrap();
                client
                    .guarded_stop(work.boot, work.inventory_revision)
                    .unwrap();
                assert!(until(|| server.0.try_wait().unwrap(), "server did not stop").success());
                return;
            }
            let witness = checkout.join(".gld012-claude-startup.json");
            let launched: serde_json::Value = until(
                || {
                    first.read_with(cx, |root, cx| {
                        let body = root
                            .tabs
                            .iter()
                            .flat_map(crate::Tab::bodies)
                            .find(|body| body.session() == Some(id))
                            .unwrap();
                        let crate::Body::Terminal { view, .. } = body else {
                            panic!("the original Desktop did not create a terminal")
                        };
                        let remote = view.read(cx).server_view().unwrap();
                        let snapshot = remote.snapshot();
                        if let Some(problem) = snapshot.problem {
                            assert_eq!(problem, "unexpected end of file", "initial launch");
                        }
                        if snapshot.exited {
                            let screen: Vec<_> = snapshot
                                .screen
                                .iter()
                                .flat_map(|screen| &screen.rows)
                                .map(|row| row.plain_text())
                                .collect();
                            panic!("stand-in exited before startup: {screen:?}");
                        }
                    });
                    serde_json::from_slice(&std::fs::read(&witness).ok()?).ok()
                },
                "the original server did not launch the stand-in",
            );
            assert_eq!(launched["prompt"], "original startup text");
            let bound = (!lost_launch).then(|| {
                until(
                    || {
                        first.update(cx, |root, cx| {
                            root.poll_status(cx);
                            root.desk.session(id)?.server_runtime.clone()
                        })
                    },
                    "the open layout never recorded its exact runtime",
                )
            });
            if layout == "layout-project-close" {
                first.update(cx, |root, cx| {
                    EXPIRE_NEXT_CLOSE.set(true);
                    root.close_project_now(project, cx);
                    assert!(!EXPIRE_NEXT_CLOSE.replace(false));
                    assert!(
                        root.desk.project(project).is_some(),
                        "the project was dismissed before its terminal close settled"
                    );
                });
            }
            let close_wire_lost = layout == "layout-close-wire-lost";
            if layout == "layout-close-not-sent" || close_wire_lost {
                let view = first.update(cx, |root, cx| {
                    let tab = root
                        .tabs
                        .iter()
                        .find(|tab| tab.sessions().any(|held| held == id))
                        .unwrap();
                    let Some(crate::Body::Terminal { view, .. }) = tab.body() else {
                        panic!("target is not a terminal")
                    };
                    let view = view.clone();
                    let tab = tab.id;
                    EXPIRE_NEXT_CLOSE.set(!close_wire_lost);
                    LOSE_NEXT_CLOSE_REQUEST.set(close_wire_lost);
                    root.close_tab(tab, cx);
                    assert!(!EXPIRE_NEXT_CLOSE.replace(false));
                    assert!(!LOSE_NEXT_CLOSE_REQUEST.replace(false));
                    view
                });
                if close_wire_lost {
                    until(
                        || {
                            view.read_with(cx, |view, _| {
                                (!view.server_view().unwrap().close_pending()).then_some(())
                            })
                        },
                        "the interrupted Close did not settle",
                    );
                }
            }
            let global = state.path().join("workspace.json");
            guild_session::store::flush();
            if global_only {
                assert!(project_state.is_dir());
                assert!(project_state.with_extension("json.bak").is_dir());
            }
            if old_strip {
                use guild_session::project_state::{self, OpenTab, SeatState, Shows};
                let workspace = first.read_with(cx, |root, _| root.desk.active_workspace());
                let mut project_state = project_state::load(&checkout);
                project_state.set_seat(
                    workspace,
                    workspace,
                    SeatState {
                        tabs: vec![OpenTab::showing(Shows::Settings)],
                        active: Some(0),
                        ..Default::default()
                    },
                );
                project_state::save(&checkout, &project_state).unwrap();
            }
            let unread_bytes = unread.as_ref().map(|(path, away, _)| {
                let bytes =
                    std::fs::read(guild_session::project_state::dir(path).join("state.json"))
                        .unwrap();
                std::fs::rename(path, away).unwrap();
                bytes
            });
            let mut saved = guild_session::persist::load(&global);
            if let Some((_, _, unread_id)) = unread {
                assert!(
                    saved.session(unread_id).is_none(),
                    "the second project must be unread"
                );
            }
            let record = saved.session(id).expect("the layout saved the session");
            if layout != "layout-close-not-sent" {
                assert!(record.open);
            }
            assert_eq!(record.server_runtime, bound);
            assert!(record.server_admission.is_none());
            first.update(cx, |root, cx| root.stop_every_process(cx));
            drop(first);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
            let endpoint = Endpoint::local(&state, "fixture").unwrap();
            let writer = until(|| state.writer().ok(), "first Desktop writer stayed held");
            let mut client = Client::connect(
                &socket,
                &endpoint.identity,
                writer.generation(),
                Stop::new().unwrap(),
            )
            .unwrap();
            let inventory = client.inventory().unwrap();
            assert_eq!(inventory.boot, boot);
            assert_eq!(inventory.sessions.len(), 1);
            let original = inventory.sessions[0].terminal;
            assert_eq!(original.session, id);
            assert!(inventory.sessions[0].running);
            if closing {
                assert_eq!(bound.as_ref().unwrap().terminal, original);
                // Commit the server effect without giving any Desktop a chance to save the close.
                client.close(original).unwrap();
                if closing_pending {
                    assert!(
                        client
                            .inventory()
                            .unwrap()
                            .sessions
                            .iter()
                            .any(|entry| entry.terminal == original && entry.closing)
                    );
                } else {
                    until(
                        || {
                            client
                                .inventory()
                                .unwrap()
                                .sessions
                                .is_empty()
                                .then_some(())
                        },
                        "the original server did not finish closing the PTY",
                    );
                }
            }
            client.detach().unwrap();
            drop(writer);
            let broken_view = layout == "layout-broken-view";
            let unqualified = broken_view
                || matches!(
                    layout.as_str(),
                    "layout-wrong-boot" | "layout-unknown-generation"
                );
            if broken_view {
                let mut records = saved.take_sessions();
                let record = records.iter_mut().find(|record| record.id == id).unwrap();
                record.server_runtime.as_mut().unwrap().workspace =
                    guild_session::WorkspaceId::new();
                saved.absorb_sessions(records);
            } else if unqualified {
                let mut wrong = bound.clone().unwrap();
                if layout == "layout-wrong-boot" {
                    wrong.boot = Uuid::new_v4();
                } else {
                    wrong.terminal.generation = Uuid::new_v4();
                }
                assert!(saved.record_server_runtime(wrong));
            }
            let startup = until(
                || DesktopStartup::qualify(state.path()).ok(),
                "writer stayed held",
            );
            let second = cx.update(|cx| {
                startup.install(cx);
                cx.new(|cx| crate::Root::diagnostic(saved, state.path().into(), cx))
            });
            until(
                || {
                    cx.update(|cx| matches!(connection(cx), Some(Connection::Running { boot: actual }) if actual == boot).then_some(()))
                },
                "the replacement Desktop did not attach to the original boot",
            );
            second.update(cx, |root, cx| root.restore_tabs(cx));
            if closing_pending {
                until(
                    || {
                        second.read_with(cx, |root, cx| {
                            root.tabs.iter().flat_map(crate::Tab::bodies).find_map(
                                |body| match body {
                                    crate::Body::Terminal { session, view, .. }
                                        if *session == id =>
                                    {
                                        view.read(cx).server_view()?.snapshot().problem.map(|_| ())
                                    }
                                    _ => None,
                                },
                            )
                        })
                    },
                    "the replacement did not see the runtime while cleanup was pending",
                );
            }
            if closing {
                until(
                    || {
                        second.update(cx, |root, cx| {
                            root.poll_status(cx);
                            (!root.desk.session(id)?.open).then_some(())
                        })
                    },
                    "the Desktop kept the confirmed closed runtime open",
                );
            } else if unqualified {
                until(
                    || {
                        second.update(cx, |root, cx| {
                            root.poll_status(cx);
                            let body = root
                                .tabs
                                .iter()
                                .flat_map(crate::Tab::bodies)
                                .find(|body| body.session() == Some(id))?;
                            assert!(root.desk.session(id).unwrap().open);
                            match body {
                                crate::Body::Broken { .. } => Some(()),
                                crate::Body::Terminal { view, .. } => {
                                    let remote = view.read(cx).server_view().unwrap();
                                    assert!(remote.admission().is_none());
                                    assert!(!remote.snapshot().live);
                                    remote.snapshot().problem.is_some().then_some(())
                                }
                                _ => panic!("the unknown runtime was replaced by another view"),
                            }
                        })
                    },
                    "the unqualified attachment did not settle as unavailable",
                );
                second.update(cx, |root, cx| {
                    let tab = root
                        .tabs
                        .iter()
                        .find(|tab| tab.sessions().any(|held| held == id))
                        .unwrap();
                    if broken_view {
                        assert!(matches!(tab.body(), Some(crate::Body::Broken { .. })));
                    }
                    let tab = tab.id;
                    root.close_tab(tab, cx);
                    assert!(
                        root.tabs.iter().any(|open| open.id == tab),
                        "Close discarded the only placement without confirming the runtime outcome"
                    );
                    assert!(root.desk.session(id).unwrap().open);
                });
            } else {
                let target =
                    until(
                        || {
                            second.update(cx, |root, cx| {
                                root.poll_status(cx);
                                let view = root.tabs.iter().flat_map(crate::Tab::bodies).find_map(
                                    |body| match body {
                                        crate::Body::Terminal { session, view, .. }
                                            if *session == id =>
                                        {
                                            view.read(cx).server_view()
                                        }
                                        _ => None,
                                    },
                                )?;
                                view.snapshot().live.then_some(())?;
                                root.desk
                                    .session(id)
                                    .filter(|record| record.open)?
                                    .server_runtime
                                    .clone()
                            })
                        },
                        "the live, same-boot agent lost its Desktop attachment",
                    );
                assert_eq!(target.boot, boot);
                assert_eq!(target.terminal, original);
                assert_eq!(
                    target.conversation,
                    launched["conversation"].as_str().unwrap()
                );
            }
            second.update(cx, |root, cx| {
                root.restore_tabs(cx);
                root.restore_tab(id, cx);
                if old_strip {
                    assert!(
                        root.tabs
                            .iter()
                            .flat_map(crate::Tab::bodies)
                            .any(|body| matches!(body, crate::Body::Settings { .. }))
                    );
                }
                assert_eq!(
                    root.tabs
                        .iter()
                        .flat_map(crate::Tab::sessions)
                        .filter(|held| *held == id)
                        .count(),
                    usize::from(!closing)
                );
                root.stop_every_process(cx);
            });
            assert_eq!(
                std::fs::read_to_string(checkout.join("layout-starts"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
            drop(second);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
            guild_session::store::flush();
            if let Some((path, away, unread_id)) = unread {
                assert!(!path.exists(), "the unopened project was rewritten");
                std::fs::rename(away, &path).unwrap();
                assert_eq!(
                    std::fs::read(guild_session::project_state::dir(&path).join("state.json"))
                        .unwrap(),
                    unread_bytes.unwrap()
                );
                assert!(
                    guild_session::persist::load(&global)
                        .session(unread_id)
                        .unwrap()
                        .open
                );
            }
            let writer = until(|| state.writer().ok(), "writer stayed held after reattach");
            let endpoint = Endpoint::local(&state, "fixture").unwrap();
            let mut client = Client::connect(
                &socket,
                &endpoint.identity,
                writer.generation(),
                Stop::new().unwrap(),
            )
            .unwrap();
            let inventory = client.inventory().unwrap();
            assert_eq!(inventory.sessions.len(), usize::from(!closing));
            if !closing {
                assert_eq!(inventory.sessions[0].terminal, original);
                assert!(inventory.sessions[0].running);
            }
            let work = client.work().unwrap();
            client
                .guarded_stop(work.boot, work.inventory_revision)
                .unwrap();
            assert!(until(|| server.0.try_wait().unwrap(), "server did not stop").success());
            return;
        }
        if !retry.is_empty() {
            cx.executor().allow_parking();
            let run = runs
                .into_iter()
                .find(|run| {
                    run.harness().unwrap().program() == std::env::var("GLD103_KIND").unwrap()
                })
                .unwrap();
            let kind = run.harness().unwrap();
            let bound = retry == "bound";
            let prompt = (kind == HarnessKind::Claude).then(|| "original task".to_owned());
            let prefix = "env GLD103_WRAPPED='same wrapper'";
            let id = first.update(cx, |root, cx| {
                root.settings.launch_prefixes.set(kind, prefix.into());
                root.settings
                    .launch_arguments
                    .set(kind, "--fixture 'saved arguments'".into());
                root.settings.codex_sandbox = false;
                root.settings.codex_command_approvals = false;
                root.open_tab_with_selection(project, run, prompt, true, None, cx)
                    .unwrap()
            });
            let desk = until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let record = root.desk.session(id)?;
                        (if bound {
                            record.server_runtime.is_some()
                        } else {
                            record.server_admission.is_some()
                        })
                        .then(|| root.desk.clone())
                    })
                },
                "no server identity",
            );
            first.update(cx, |root, cx| root.stop_every_process(cx));
            drop(first);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
            let second = cx.update(|cx| {
                DesktopStartup::qualify(state.path()).unwrap().install(cx);
                cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx))
            });
            second.update(cx, |root, cx| root.restore_tab(id, cx));
            let (tab, pane, old, facts) = until(
                || {
                    second.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let tab = root.tabs.iter().find(|t| t.session() == Some(id))?;
                        let crate::Body::Terminal { view, facts, .. } = tab.body()? else {
                            panic!("not a terminal")
                        };
                        let remote = view.read(cx).server_view()?;
                        let snapshot = remote.snapshot();
                        if !facts.exited()
                            || !snapshot.live
                            || !snapshot
                                .screen?
                                .rows
                                .iter()
                                .any(|row| row.plain_text().contains("retry-final-output"))
                        {
                            return None;
                        }
                        assert!(!remote.send(b"ignored\n"));
                        assert_eq!(
                            facts.failure().map(|f| (f.harness, f.code)),
                            Some((kind, 127)),
                            "lost failed generation after reattach"
                        );
                        Some((tab.id, tab.panes.focused(), view.entity_id(), facts.clone()))
                    })
                },
                "no retained output",
            );
            let window = cx.add_window(|_, _| gpui::Empty);
            if !bound && kind == HarnessKind::Codex {
                let original = second.read_with(cx, |root, _| root.desk.clone());
                window
                    .update(cx, |_, window, cx| {
                        second.update(cx, |root, cx| {
                            root.settings.launch_prefixes.set(kind, prefix.into());
                            root.retry_harness(tab, pane, window, cx);
                            assert!(facts.retrying());
                            root.desk
                                .record_harness_session(id, "different-conversation".into());
                        })
                    })
                    .unwrap();
                let ui = second.read_with(cx, |root, _| root.ui());
                cx.simulate_prompt_answer(ui.text(crate::i18n::Text::HarnessRetry));
                cx.run_until_parked();
                assert!(!facts.retrying());
                second.update(cx, |root, _| root.desk = original);
                assert_eq!(
                    std::fs::read_to_string(checkout.join("attempts.jsonl"))
                        .unwrap()
                        .lines()
                        .count(),
                    1
                );
            }
            for changed in [true, false] {
                window
                    .update(cx, |_, window, cx| {
                        second.update(cx, |root, cx| {
                            root.settings
                                .launch_prefixes
                                .set(kind, if changed { "env NEW=1" } else { prefix }.into());
                            root.settings.launch_arguments.set(kind, "--changed".into());
                            root.settings.codex_sandbox = true;
                            root.settings.codex_command_approvals = true;
                            root.retry_harness(tab, pane, window, cx);
                            root.retry_harness(tab, pane, window, cx);
                            if !changed && retry == "rename" {
                                assert!(facts.retrying());
                                root.desk.rename_session(id, "renamed during launch");
                            }
                        })
                    })
                    .unwrap();
                until(
                    || {
                        cx.executor().advance_clock(Duration::from_millis(20));
                        cx.run_until_parked();
                        if cx.has_pending_prompt() {
                            assert!(!bound && kind != HarnessKind::Claude);
                            let ui = second.read_with(cx, |root, _| root.ui());
                            cx.simulate_prompt_answer(ui.text(crate::i18n::Text::HarnessRetry));
                        }
                        (!facts.retrying()).then_some(())
                    },
                    "retry never settled",
                );
                second.update(cx, |root, cx| {
                    root.poll_status(cx);
                    let body = root
                        .tabs
                        .iter()
                        .find(|t| t.id == tab)
                        .unwrap()
                        .panes
                        .body_of(pane)
                        .unwrap();
                    let crate::Body::Terminal { session, view, .. } = body else {
                        panic!("lost original pane")
                    };
                    assert_eq!(*session, id);
                    if !changed && retry == "rename" {
                        assert_eq!(
                            root.desk.session(id).unwrap().name.as_deref(),
                            Some("renamed during launch")
                        );
                    }
                    assert_eq!(
                        view.entity_id() == old,
                        changed,
                        "{kind:?} {retry}, changed={changed}"
                    );
                    if changed {
                        assert!(
                            view.read(cx)
                                .server_view()
                                .unwrap()
                                .snapshot()
                                .screen
                                .unwrap()
                                .rows
                                .iter()
                                .any(|row| row.plain_text().contains("retry-final-output"))
                        );
                        assert_eq!(
                            std::fs::read_to_string(checkout.join("attempts.jsonl"))
                                .unwrap()
                                .lines()
                                .count(),
                            1
                        );
                    }
                });
            }
            if bound || retry == "history" {
                until(
                    || {
                        cx.executor().advance_clock(Duration::from_millis(20));
                        cx.run_until_parked();
                        second.update(cx, |root, cx| {
                            root.poll_status(cx);
                            let crate::Body::Terminal { facts, .. } = root
                                .tabs
                                .iter()
                                .find(|t| t.id == tab)?
                                .panes
                                .body_of(pane)?
                            else {
                                return None;
                            };
                            (facts.failure().is_some()
                                && root.desk.session(id)?.server_admission.is_some())
                            .then_some(())
                        })
                    },
                    "interrupted resume did not retain its own failed screen",
                );
                window
                    .update(cx, |_, window, cx| {
                        second.update(cx, |root, cx| root.retry_harness(tab, pane, window, cx))
                    })
                    .unwrap();
            }
            until(
                || {
                    cx.executor().advance_clock(Duration::from_millis(20));
                    cx.run_until_parked();
                    checkout.join("replacement-ready").is_file().then_some(())
                },
                "no qualified replacement",
            );
            let attempts = std::fs::read_to_string(checkout.join("attempts.jsonl"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                attempts.len(),
                if bound || retry == "history" { 3 } else { 2 },
                "{attempts:?}"
            );
            if bound || retry == "history" {
                assert_eq!(attempts[2]["args"], attempts[1]["args"]);
                assert_ne!(attempts[2]["runtime"], attempts[1]["runtime"]);
            }
            assert_eq!(attempts[1]["session"], id.to_string());
            assert_eq!(attempts[1]["wrapper"], "same wrapper");
            assert_ne!(attempts[0]["runtime"], attempts[1]["runtime"]);
            let args: Vec<String> = serde_json::from_value(attempts[1]["args"].clone()).unwrap();
            assert!(args.iter().any(|arg| arg == "saved arguments"), "{args:?}");
            assert!(!args.iter().any(|arg| matches!(
                arg.as_str(),
                "original task" | "--changed" | "danger-full-access" | "never"
            )));
            if kind == HarnessKind::Codex {
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--sandbox", "workspace-write"])
                );
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--ask-for-approval", "on-request"])
                );
            }
            let resumes = bound || retry == "history";
            assert_eq!(
                args.iter().any(|a| a == "resume" || a == "--resume"),
                resumes
            );
            if retry == "history" {
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--resume", &id.to_string()])
                );
            }
            if kind == HarnessKind::Claude && !bound {
                let replacement = until(
                    || {
                        second.update(cx, |root, cx| {
                            root.poll_status(cx);
                            let crate::Body::Terminal { view, .. } = root
                                .tabs
                                .iter()
                                .find(|t| t.id == tab)?
                                .panes
                                .body_of(pane)?
                            else {
                                return None;
                            };
                            let remote = view.read(cx).server_view()?;
                            let runtime = root.desk.session(id)?.server_runtime.as_ref()?;
                            (remote.snapshot().live
                                && remote.active() == Some((boot, runtime.terminal)))
                            .then(|| view.clone())
                        })
                    },
                    "replacement never attached",
                );
                replacement.update(cx, |view, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string("manual λ".into()));
                    view.paste(cx);
                    view.on_key(
                        &gpui::KeyDownEvent {
                            keystroke: gpui::Keystroke::parse("enter").unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        },
                        cx,
                    );
                });
                let input = until(
                    || {
                        std::fs::read_to_string(checkout.join("replacement-input"))
                            .ok()
                            .filter(|text| text.ends_with('\n'))
                    },
                    "no manual input to replacement",
                );
                assert_eq!(input, "manual λ\n");
            }
            second.update(cx, |root, cx| root.stop_every_process(cx));
            drop(second);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
            let writer = state.writer().unwrap();
            let expected = Endpoint::local(&state, "fixture").unwrap();
            let mut client = until(
                || {
                    Client::connect(
                        &socket,
                        &expected.identity,
                        writer.generation(),
                        Stop::new().unwrap(),
                    )
                    .ok()
                },
                "no control client",
            );
            let inventory = client.work().unwrap();
            client
                .guarded_stop(inventory.boot, inventory.inventory_revision)
                .unwrap();
            assert!(until(|| server.0.try_wait().unwrap(), "server did not stop").success());
            return;
        }
        let configured = std::env::var("GLD103_EXPECT_OPTIONS").as_deref() == Ok("1");
        if configured {
            std::fs::write(checkout.join("claude-policy.json"), r#"{"permissions":{"deny":["Bash"]},"hooks":{"SessionStart":[{"matcher":"fixture","hooks":[]}]}}"#).unwrap();
        }
        let mut starting = first.update(cx, |root, cx| {
            root.theme = crate::theme::Theme::light();
            for runs in runs {
                if configured {
                    let harness = runs.harness().unwrap();
                    root.settings
                        .launch_prefixes
                        .set(harness, "env GLD103_WRAPPED='literal λ $HOME'".into());
                    let arguments = match harness {
                        HarnessKind::Claude => {
                            "--model default --effort low --settings claude-policy.json"
                        }
                        HarnessKind::Codex => "--model default --sandbox read-only -a never",
                        HarnessKind::OpenCode => "",
                        HarnessKind::Pi => "--provider fallback --model default --thinking low",
                    };
                    root.settings
                        .launch_arguments
                        .set(harness, arguments.into());
                    root.settings.codex_sandbox = true;
                    root.settings.codex_command_approvals = true;
                    root.open_tab_with_selection(
                        project,
                        runs,
                        None,
                        true,
                        Some(guild_session::harness::LaunchSelection {
                            model: Some("fixture/selected".into()),
                            effort: Some("high".into()),
                        }),
                        cx,
                    )
                    .unwrap();
                    root.settings.launch_prefixes.set(harness, String::new());
                    root.settings.launch_arguments.set(harness, String::new());
                } else {
                    root.open_tab(project, runs, cx);
                }
            }
            if std::env::var("GUILD_COMMON_FIXTURE").as_deref() == Ok("1") {
                let from = root.desk.active_workspace();
                let to = root.desk.add_workspace("Elsewhere", None).unwrap();
                assert!(
                    root.start_workspace_move(from, to, vec![project], None, None, cx)
                        .is_err_and(|reason| reason.contains("server agent")),
                    "a move must not orphan a launching agent"
                );
            }
            root.desk.clone()
        });
        let saved = until(
            || {
                first.update(cx, |root, cx| {
                    root.poll_status(cx);
                    for body in root.tabs.iter().flat_map(crate::Tab::bodies) {
                        if let crate::Body::Terminal { view, session, .. } = body {
                            let snapshot = view.read(cx).server_view().unwrap().snapshot();
                            assert!(
                                !snapshot.exited && snapshot.problem.is_none(),
                                "fixture launch {session}: exited={}, problem={:?}",
                                snapshot.exited,
                                snapshot.problem
                            );
                        }
                    }
                    let saved: Vec<_> = root
                        .desk
                        .sessions()
                        .filter_map(|session| session.server_runtime.clone())
                        .collect();
                    (saved.len() == 4).then_some(saved)
                })
            },
            "some managed tabs never recorded their bound conversation",
        );
        let markers = |targets: &[AgentReconnect]| {
            targets
                .iter()
                .map(|target| {
                    let path = checkout.join(format!(".gld012-{}.json", target.harness.program()));
                    let witness: serde_json::Value =
                        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                    assert_eq!(witness["conversation"], target.conversation);
                    assert_eq!(target.boot, boot);
                    witness
                })
                .collect::<Vec<_>>()
        };
        let before = markers(&saved);
        if configured {
            for (target, witness) in saved.iter().zip(&before) {
                assert_eq!(
                    witness["wrapper"], "literal λ $HOME",
                    "{:?}",
                    target.harness
                );
                let args: Vec<String> = serde_json::from_value(witness["args"].clone()).unwrap();
                let option = |name| {
                    args.windows(2)
                        .rev()
                        .find(|pair| pair[0] == name)
                        .map(|pair| pair[1].as_str())
                };
                match target.harness {
                    HarnessKind::Claude => {
                        assert_eq!(option("--model"), Some("fixture/selected"));
                        assert_eq!(option("--effort"), Some("high"));
                        assert_eq!(args.iter().filter(|arg| *arg == "--settings").count(), 1);
                        assert_eq!(
                            witness["settings"]["permissions"]["deny"],
                            serde_json::json!(["Bash"])
                        );
                        let hooks = witness["settings"]["hooks"]["SessionStart"]
                            .as_array()
                            .unwrap();
                        assert_eq!(hooks[0]["matcher"], "fixture");
                        assert!(hooks.len() > 1);
                    }
                    HarnessKind::Codex => {
                        assert_eq!(option("--model"), Some("fixture/selected"));
                        assert_eq!(option("--sandbox"), Some("workspace-write"));
                        assert_eq!(option("--ask-for-approval"), Some("on-request"));
                        assert!(!args.iter().any(|arg| arg == "read-only" || arg == "never"));
                        assert!(
                            args.windows(2)
                                .any(|pair| pair == ["-c", "model_reasoning_effort=\"high\""])
                        );
                    }
                    HarnessKind::OpenCode => {
                        assert_eq!(witness["model"], "fixture/selected#high");
                        assert_eq!(witness["share"], "disabled");
                    }
                    HarnessKind::Pi => {
                        assert_eq!(option("--model"), Some("fixture/selected"));
                        assert_eq!(option("--thinking"), Some("high"));
                        assert!(
                            !args.iter().any(|arg| matches!(
                                arg.as_str(),
                                "--provider" | "default" | "low"
                            ))
                        );
                    }
                }
            }
        }
        if std::env::var("GUILD_COMMON_FIXTURE").as_deref() == Ok("1") {
            let caller = saved
                .iter()
                .find(|t| t.harness == HarnessKind::Claude)
                .unwrap()
                .terminal
                .session;
            let run =
                |cx: &mut gpui::TestAppContext, caller: SessionId, args: &[&str], code: i32| {
                    let route =
                        std::fs::read_to_string(checkout.join(format!(".route-{caller}"))).unwrap();
                    let origin: serde_json::Value = serde_json::from_str(&route).unwrap();
                    let mut child = std::process::Command::new(
                        std::env::current_exe()
                            .unwrap()
                            .parent()
                            .unwrap()
                            .parent()
                            .unwrap()
                            .join("guild"),
                    )
                    .current_dir(&checkout)
                    .args(args)
                    .arg("--json")
                    .env("GUILD_SESSION", caller.to_string())
                    .env("GUILD_RUNTIME", origin["runtime"].as_str().unwrap())
                    .env("GUILD_STATE_DIR", state.path())
                    .env("GUILD_SERVER_ROUTE", route)
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                    until(
                        || {
                            first.update(cx, |root, cx| {
                                root.poll_status(cx);
                                root.poll_workflows(cx);
                            });
                            child.try_wait().unwrap()
                        },
                        &format!("CLI did not settle: {args:?}"),
                    );
                    let out = child.wait_with_output().unwrap();
                    assert_eq!(out.status.code(), Some(code), "{args:?}: {out:?}");
                    serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
                };
            let legacy = dir.join("legacy");
            first.update(cx, |root, _| root.attach_test_hooks(&legacy));
            let mut child = std::process::Command::new(binary.with_file_name("guild"))
                .args(["workspace", "create", "Unauthorized", "--json"])
                .env("GUILD_SOCKET", legacy.join("h.sock"))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            until(
                || {
                    first.update(cx, |root, cx| root.poll_status(cx));
                    child.try_wait().unwrap()
                },
                "legacy command did not settle",
            );
            let output = child.wait_with_output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert_eq!(
                first.read_with(cx, |root, _| root.desk.workspaces().len()),
                2
            );
            first.update(cx, |root, _| {
                root.settings.launch_arguments.claude =
                    "--model 'cli fixture' --effort high".into();
            });
            let started = run(
                cx,
                caller,
                &[
                    "session",
                    "new",
                    "--harness",
                    "claude",
                    "--prompt",
                    "--literal λ $HOME",
                ],
                0,
            );
            let target = started["session"].as_str().unwrap();
            let id = target.parse().unwrap();
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        (root.desk.session(id)?.server_runtime.is_some()
                            && root.status_of(id) == Status::Done)
                            .then_some(())
                    })
                },
                "task did not finish its first turn",
            );
            let witness: serde_json::Value = serde_json::from_slice(
                &std::fs::read(checkout.join(".gld012-claude-startup.json")).unwrap(),
            )
            .unwrap();
            let argv: Vec<String> = serde_json::from_value(witness["args"].clone()).unwrap();
            assert!(
                argv.windows(2)
                    .any(|pair| pair == ["--model", "cli fixture"])
            );
            assert!(argv.windows(2).any(|pair| pair == ["--effort", "high"]));
            assert_eq!(witness["prompt"], "--literal λ $HOME");
            first.update(cx, |root, _| root.settings.launch_arguments.claude.clear());
            assert_eq!(
                run(cx, id, &["session", "new", "--prompt", "another"], 1)["answer"],
                "refused"
            );
            assert_eq!(
                run(
                    cx,
                    caller,
                    &["agent", "send", target, "--prompt", "next λ"],
                    0
                )["answer"],
                "sent"
            );
            let agents = run(cx, caller, &["agent", "list"], 0);
            let row = agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["session"] == target)
                .unwrap();
            assert_eq!(
                row["status"], "working",
                "agent wait must not see the previous completion"
            );
            std::fs::write(checkout.join(".ask-question"), []).unwrap();
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        matches!(root.status_of(id), Status::Waiting(_)).then_some(())
                    })
                },
                "task did not ask its question",
            );
            assert_eq!(
                run(
                    cx,
                    caller,
                    &["agent", "send", target, "--prompt", "not an answer"],
                    1
                )["answer"],
                "refused"
            );
            assert_eq!(
                std::fs::read_to_string(checkout.join(".sent")).unwrap(),
                "\x1b[200~next λ\x1b[201~\n"
            );
            let workflow = run(cx, caller, &["workflow", "capabilities"], 0);
            assert!(
                !workflow["reply"]["operations"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|op| op == "recover")
            );
            assert_eq!(workflow["answer"], "workflow");
            assert_eq!(
                run(cx, caller, &["agent", "stop", target], 0)["answer"],
                "done"
            );
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        (!root.desk.session(id)?.open
                            && root.tabs.iter().all(|t| !t.sessions().any(|s| s == id)))
                        .then_some(())
                    })
                },
                "task did not close",
            );
            let resumed = run(cx, caller, &["session", "resume", target], 0);
            assert_eq!(resumed["answer"], "resumed");
            assert_eq!(resumed["session"], target);
            let marker = checkout.join(".gld012-claude-resumed.json");
            let witness: serde_json::Value = until(
                || serde_json::from_slice(&std::fs::read(&marker).ok()?).ok(),
                "resume did not reach the original transcript",
            );
            assert_eq!(witness["conversation"], target);
            std::fs::write(checkout.join(".fixture-detached-exit"), []).unwrap();
            let old = until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        root.tabs.iter().find_map(|tab| {
                            tab.panes
                                .bodies()
                                .into_iter()
                                .find_map(|(pane, body)| match body {
                                    crate::Body::Terminal {
                                        session,
                                        view,
                                        facts,
                                    } if *session == id && facts.exited() => {
                                        Some((tab.id, pane, view.entity_id()))
                                    }
                                    _ => None,
                                })
                        })
                    })
                },
                "Claude did not retain its exited pane",
            );
            let task = checkout.join("claude-continuation.txt");
            std::fs::write(&task, "Claude retained λ").unwrap();
            assert_eq!(
                run(
                    cx,
                    caller,
                    &[
                        "session",
                        "resume",
                        target,
                        "--request-id",
                        "claude-retained",
                        "--from-file",
                        task.to_str().unwrap()
                    ],
                    0
                )["receipt"]["state"],
                "launched"
            );
            let marker = checkout.join(".gld012-claude-resumed-startup.json");
            let witness: serde_json::Value = until(
                || serde_json::from_slice(&std::fs::read(&marker).ok()?).ok(),
                "Claude startup did not reach the retained conversation",
            );
            assert_eq!(witness["conversation"], target);
            assert_eq!(witness["prompt"], "Claude retained λ");
            assert!(first.read_with(cx, |root, _| root.tabs.iter().find(|tab| tab.id == old.0).and_then(|tab| tab.panes.body_of(old.1)).is_some_and(|body| matches!(body, crate::Body::Terminal {session, view, ..} if *session == id && view.entity_id() != old.2))));

            let parked = checkout.join(".parked-claude");
            let release = checkout.join(".release-claude");
            let rc = dir.join("zdot/.zshrc");
            std::fs::remove_file(checkout.join(".gld012-claude-startup.json")).unwrap();
            std::fs::remove_file(checkout.join(".gld012-claude-resumed.json")).unwrap();
            std::fs::remove_file(&marker).unwrap();
            first.update(cx, |root, _| {
                root.settings.launch_prefixes.claude = "/usr/bin/env".into()
            });
            let source = run(
                cx,
                caller,
                &[
                    "session",
                    "new",
                    "--harness",
                    "claude",
                    "--prompt",
                    "Claude close witness",
                ],
                0,
            );
            let source = source["session"].as_str().unwrap();
            let source_id: SessionId = source.parse().unwrap();
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        (root.status_of(source_id) == Status::Done
                            && root.desk.session(source_id)?.server_runtime.is_some())
                        .then_some(())
                    })
                },
                "Claude source never bound",
            );
            assert_eq!(
                run(cx, caller, &["agent", "stop", source], 0)["answer"],
                "done"
            );
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        (!root.desk.session(source_id)?.open).then_some(())
                    })
                },
                "Claude source did not close",
            );
            assert_eq!(
                run(cx, caller, &["session", "resume", source], 0)["answer"],
                "resumed"
            );
            let source_tab = until(
                || {
                    first.update(cx, |root, cx| {
                root.poll_status(cx);
                root.tabs.iter().find_map(|tab| tab.bodies().any(|body| matches!(body,
                    crate::Body::Terminal { session, facts, .. } if *session == source_id && facts.exited()
                )).then_some(tab.id))
            })
                },
                "Claude source did not stop with a retained pane",
            );
            std::fs::write(
                &rc,
                format!(
                    r#"
if [[ -n $GUILD_RUNTIME ]]; then
    touch '{}'
    while [[ ! -f '{}' ]]; do /bin/sleep .01; done
fi
"#,
                    parked.display(),
                    release.display()
                ),
            )
            .unwrap();
            let (reply, result) = std::sync::mpsc::channel();
            first.update(cx, |root, cx| {
                root.command_resume_task(
                    source,
                    "claude-close-before-grant",
                    "must not launch",
                    Some(&caller.to_string()),
                    false,
                    None,
                    reply,
                    cx,
                );
            });
            until(
                || {
                    first.update(cx, |root, cx| root.poll_status(cx));
                    if let Ok(answer) = result.try_recv() {
                        panic!("Claude settled before reaching its parked PTY: {answer:?}");
                    }
                    parked.exists().then_some(())
                },
                "Claude replacement did not reach its parked PTY",
            );
            let closed = Instant::now();
            first.update(cx, |root, cx| root.close_tab(source_tab, cx));
            let answer = until(
                || {
                    first.update(cx, |root, cx| root.poll_status(cx));
                    result.try_recv().ok()
                },
                "closing the source did not revoke the Claude launch",
            );
            assert!(
                matches!(answer, guild_session::command::Answer::Refused { .. }),
                "{answer:?}"
            );
            assert!(closed.elapsed() < Duration::from_secs(2));
            std::fs::write(&release, []).unwrap();
            std::fs::remove_file(rc).unwrap();
            first.update(cx, |root, _| root.settings.launch_prefixes.claude.clear());
            assert!(!marker.exists());

            let pi = run(
                cx,
                caller,
                &[
                    "session",
                    "new",
                    "--harness",
                    "pi",
                    "--prompt",
                    "Pi initial λ",
                ],
                0,
            );
            let pi_target = pi["session"].as_str().unwrap();
            let pi_id = pi_target.parse().unwrap();
            let ready = |cx: &mut gpui::TestAppContext| {
                first.update(cx, |root, cx| {
                    root.poll_status(cx);
                    (root.status_of(pi_id) == Status::Done)
                        .then(|| root.desk.session(pi_id)?.server_runtime.clone())
                        .flatten()
                })
            };
            let original = until(|| ready(cx), "Pi startup did not complete");
            let pi_view = first.read_with(cx, |root, _| {
                root.tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == pi_id => {
                            Some(view.clone())
                        }
                        _ => None,
                    })
                    .unwrap()
            });
            let hold = checkout.join(".hold-pi-inspect");
            let inspecting = checkout.join(".pi-inspecting");
            for (manual, budget) in [
                (true, Duration::from_secs(4)),
                (false, Duration::from_millis(750)),
            ] {
                std::fs::write(&hold, []).unwrap();
                let mut outcome = pi_view.read_with(cx, |view, _| {
                    let remote = view.server_view().unwrap();
                    remote
                        .submit_live(
                            original.clone(),
                            remote.agent_status().unwrap().input.epoch,
                            "must not submit".into(),
                            Instant::now() + budget,
                        )
                        .unwrap()
                });
                until(
                    || inspecting.exists().then_some(()),
                    "Pi did not begin its native Inspect",
                );
                if manual {
                    pi_view.read_with(cx, |view, _| {
                        let remote = view.server_view().unwrap();
                        assert!(remote.send(b"manual-key\n"));
                        remote.paste(b"manual-paste\n".to_vec()).unwrap();
                    });
                }
                let began = Instant::now();
                let result = until(|| outcome.try_recv().ok(), "Pi input never settled");
                assert!(began.elapsed() < Duration::from_secs(2));
                assert!(!matches!(
                    result,
                    LiveOutcome::Written
                        | LiveOutcome::Pi(guild_session::resume_handoff::PiDelivery::Started)
                ));
                assert!(!checkout.join(".native-pi-input").exists());
                std::fs::remove_file(&hold).unwrap();
                until(
                    || (!inspecting.exists()).then_some(()),
                    "Pi did not release its Inspect fixture",
                );
                if manual {
                    until(
                        || {
                            let text =
                                std::fs::read_to_string(checkout.join(".manual-pi-input")).ok()?;
                            (text == "manual-key\nmanual-paste\n").then_some(())
                        },
                        "manual key and paste did not each reach the PTY once",
                    );
                }
            }
            drop(pi_view);
            assert_eq!(
                run(
                    cx,
                    caller,
                    &["agent", "send", pi_target, "--prompt", "Pi send λ"],
                    0
                )["answer"],
                "sent"
            );
            until(|| ready(cx), "Pi ordinary send did not settle");
            let path = checkout.join("pi-continuation.txt");
            std::fs::write(&path, "Pi live λ").unwrap();
            let resume = |cx: &mut gpui::TestAppContext, key| {
                run(
                    cx,
                    caller,
                    &[
                        "session",
                        "resume",
                        pi_target,
                        "--request-id",
                        key,
                        "--from-file",
                        path.to_str().unwrap(),
                    ],
                    0,
                )
            };
            let live = resume(cx, "pi-live");
            assert_eq!(live["receipt"]["pi_delivery"], "started", "{live}");
            assert_eq!(live["receipt"]["turn_started"], true);
            assert_eq!(resume(cx, "pi-live"), live);
            until(|| ready(cx), "Pi live continuation did not settle");
            let entity = first.update(cx, |root, cx| {
                let view = root
                    .tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == pi_id => {
                            Some(view)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(view.read(cx).server_view().unwrap().send(b"exit\n"));
                view.entity_id()
            });
            until(
                || {
                    first.update(cx, |root, cx| {
                root.poll_status(cx);
                root.tabs.iter().flat_map(crate::Tab::bodies).any(|body| {
                    matches!(body, crate::Body::Terminal { view, facts, .. } if view.entity_id() == entity && facts.exited())
                }).then_some(())
            })
                },
                "Pi did not leave a retained screen",
            );
            let (expired, result) = std::sync::mpsc::channel();
            first.update(cx, |root, cx| {
                root.command_resume_task(
                    pi_target,
                    "pi-expired",
                    "expired prompt",
                    Some(&caller.to_string()),
                    false,
                    Some(Instant::now()),
                    expired,
                    cx,
                );
            });
            assert!(matches!(
                result.try_recv(),
                Ok(guild_session::command::Answer::Refused { .. })
            ));
            assert!(!checkout.join(".gld012-pi-resumed.json").exists());
            std::fs::write(&path, "Pi restored λ").unwrap();
            let restored = resume(cx, "pi-restored");
            assert_eq!(restored["receipt"]["pi_launched"], true, "{restored}");
            assert_eq!(restored["receipt"]["pi_delivery"], "started", "{restored}");
            assert_eq!(restored["receipt"]["turn_started"], true);
            let replacement = until(|| ready(cx), "Pi restored continuation did not settle");
            assert_ne!(replacement.terminal, original.terminal);
            assert_eq!(replacement.conversation, original.conversation);
            assert_eq!(
                std::fs::read_to_string(checkout.join(".native-pi-input")).unwrap(),
                "Pi send λ\nPi live λ\nPi restored λ\n"
            );
            let tab = first.update(cx, |root, cx| {
                let tab = root
                    .tabs
                    .iter()
                    .find(|tab| tab.sessions().any(|id| id == pi_id))
                    .unwrap();
                let view = tab
                    .bodies()
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == pi_id => {
                            Some(view)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert!(view.read(cx).server_view().unwrap().send(b"exit\n"));
                tab.id
            });
            until(
                || {
                    first.update(cx, |root, cx| {
                root.poll_status(cx);
                root.tabs.iter().find(|candidate| candidate.id == tab)?.bodies().any(|body| {
                    matches!(body, crate::Body::Terminal { session, facts, .. } if *session == pi_id && facts.exited())
                }).then_some(())
            })
                },
                "replacement did not stop",
            );
            let marker = checkout.join(".gld012-pi-resumed.json");
            std::fs::remove_file(&marker).unwrap();
            let (reply, answer) = std::sync::mpsc::channel();
            first.update(cx, |root, cx| {
                root.command_resume_task(
                    pi_target,
                    "pi-abandoned",
                    "do not submit",
                    Some(&caller.to_string()),
                    false,
                    None,
                    reply,
                    cx,
                );
            });
            until(
                || marker.is_file().then_some(()),
                "second replacement was not admitted",
            );
            first.update(cx, |root, cx| root.close_tab(tab, cx));
            let answer = until(
                || {
                    first.update(cx, |root, cx| root.poll_status(cx));
                    answer.try_recv().ok()
                },
                "abandoned replacement did not settle",
            );
            let answer = serde_json::to_value(answer).unwrap();
            assert_eq!(answer["receipt"]["pi_delivery"], "unavailable", "{answer}");
            let mut observer =
                std::io::BufReader::new(socket.connect(Duration::from_secs(2)).unwrap());
            observer
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut rpc = |method: &str, params: serde_json::Value| {
                let frame =
                    serde_json::json!({"jsonrpc":"2.0", "id":1, "method":method, "params":params});
                guild_session::server::wire::write_frame(
                    observer.get_mut(),
                    &serde_json::to_vec(&frame).unwrap(),
                )
                .unwrap();
                let reply: serde_json::Value = serde_json::from_slice(
                    &guild_session::server::wire::read_frame(&mut observer)
                        .unwrap()
                        .unwrap(),
                )
                .unwrap();
                assert!(reply.get("error").is_none(), "{reply}");
                reply["result"].clone()
            };
            rpc(
                "hello",
                serde_json::json!({"generations":[1], "build":"fixture"}),
            );
            let admission = first.read_with(cx, |root, cx| {
                root.tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == pi_id => {
                            view.read(cx).server_view()?.admission()
                        }
                        _ => None,
                    })
                    .expect("the admitted replacement lost its pane")
            });
            assert_ne!(
                admission.1, replacement.terminal,
                "Close left the pane on the retired predecessor"
            );
            let inventory = rpc("session.list", serde_json::json!({}));
            assert!(
                inventory["sessions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| {
                        entry["terminal"] == serde_json::to_value(admission.1).unwrap()
                            && entry["running"] == true
                    }),
                "the admitted replacement was lost when closing its predecessor: {inventory}"
            );
            assert_eq!(
                std::fs::read_to_string(checkout.join(".native-pi-input")).unwrap(),
                "Pi send λ\nPi live λ\nPi restored λ\n"
            );
            std::fs::remove_file(checkout.join(".gld012-pi-startup.json")).unwrap();
            let closing = run(
                cx,
                caller,
                &[
                    "session",
                    "new",
                    "--harness",
                    "pi",
                    "--prompt",
                    "Pi close witness",
                ],
                0,
            );
            let closing_id: SessionId = closing["session"].as_str().unwrap().parse().unwrap();
            let (tab, view, target) = until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        if root.status_of(closing_id) != Status::Done {
                            return None;
                        }
                        let target = root.desk.session(closing_id)?.server_runtime.clone()?;
                        root.tabs.iter().find_map(|tab| {
                            tab.bodies().find_map(|body| match body {
                                crate::Body::Terminal { session, view, .. }
                                    if *session == closing_id =>
                                {
                                    Some((tab.id, view.clone(), target.clone()))
                                }
                                _ => None,
                            })
                        })
                    })
                },
                "new Pi pane did not become ready",
            );
            std::fs::write(&hold, []).unwrap();
            let mut pending = view.read_with(cx, |view, _| {
                let remote = view.server_view().unwrap();
                remote
                    .submit_live(
                        target,
                        remote.agent_status().unwrap().input.epoch,
                        "do not submit after pane close".into(),
                        Instant::now() + Duration::from_secs(4),
                    )
                    .unwrap()
            });
            drop(view);
            until(
                || inspecting.exists().then_some(()),
                "Pi did not Inspect before closing its pane",
            );
            first.update(cx, |root, cx| root.close_tab(tab, cx));
            assert!(matches!(
                until(
                    || pending.try_recv().ok(),
                    "closed pane input did not settle"
                ),
                LiveOutcome::Pi(guild_session::resume_handoff::PiDelivery::Refused)
            ));
            std::fs::remove_file(&hold).unwrap();
            assert_eq!(
                std::fs::read_to_string(checkout.join(".native-pi-input")).unwrap(),
                "Pi send λ\nPi live λ\nPi restored λ\n"
            );
            first.update(cx, |root, cx| root.stop_every_process(cx));
            drop(first);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
            return;
        }
        {
            use guild_session::server::wire::{read_frame, write_frame};
            use serde_json::{Value, json};
            let mut observer =
                std::io::BufReader::new(socket.connect(Duration::from_secs(2)).unwrap());
            observer
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut rpc = |method: &str, params: Value| {
                let message = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
                write_frame(observer.get_mut(), &serde_json::to_vec(&message).unwrap()).unwrap();
                let reply: Value =
                    serde_json::from_slice(&read_frame(&mut observer).unwrap().unwrap()).unwrap();
                assert!(reply.get("error").is_none(), "{reply}");
                reply["result"].clone()
            };
            rpc(
                "hello",
                json!({"build":"fixture","generations":[1],"capabilities":["command.v1"]}),
            );
            let epoch = rpc("command.epoch", json!({"origin":{"boot":boot}}));
            let params = json!({"origin":{"boot":boot},"operation":{"epoch":epoch["epoch"],"nonce":Uuid::new_v4()},"command":{"command":"workspace_create","name":"After reconnect","select":false}});
            assert_eq!(
                rpc("command.execute", params.clone()),
                json!({"pending":true})
            );
            until(
                || {
                    first.update(cx, |root, cx| {
                        root.poll_status(cx);
                        if root.desk.workspaces().len() != 2 {
                            return None;
                        }
                        let worker = cx.global::<Backend>().worker.as_ref().unwrap();
                        worker
                            .connection
                            .lock()
                            .unwrap()
                            .as_ref()
                            .unwrap()
                            .store(true, Ordering::Release);
                        Some(())
                    })
                },
                "window did not create the workspace",
            );
            let answer = until(
                || {
                    let answer = rpc("command.receipt", params.clone());
                    (answer["pending"] != true).then_some(answer)
                },
                "same writer did not reconcile",
            );
            assert_eq!(answer["answer"], "workspace_created");
            assert_eq!(rpc("command.execute", params), answer);
            assert_eq!(
                first.read_with(cx, |root, _| root.desk.workspaces().len()),
                2
            );
        }
        let expect_colours = |expected: &[u8]| {
            let actual = until(
                || {
                    let bytes = std::fs::read(checkout.join(".fixture-colours")).ok()?;
                    (bytes.len() >= expected.len()).then_some(bytes)
                },
                "unpainted managed terminal did not receive its palette",
            );
            assert_eq!(actual, expected);
        };
        expect_colours(b"\x1b]11;rgb:f8f8/fafa/fcfc\x07");
        let reporting = saved
            .iter()
            .find(|target| target.harness == HarnessKind::Claude)
            .unwrap()
            .terminal
            .session;
        first.update(cx, |root, cx| {
            root.window_focused = false;
            let terminal = root
                .tabs
                .iter()
                .flat_map(crate::Tab::bodies)
                .find_map(|body| match body {
                    crate::Body::Terminal { session, view, .. } if *session == reporting => {
                        view.read(cx).server_view()
                    }
                    _ => None,
                })
                .unwrap();
            assert!(terminal.send(b"fixture-status\n"));
        });
        until(
            || {
                checkout
                    .join(".fixture-status-blocked")
                    .exists()
                    .then_some(())
            },
            "fixture did not report a question through its PTY",
        );
        until(
            || {
                first.update(cx, |root, cx| {
                    root.poll_status(cx);
                    (root.status_of(reporting)
                        == guild_session::status::Status::Waiting(
                            guild_session::status::Why::Question,
                        ))
                    .then_some(())
                })
            },
            "Desktop did not project the server-owned question",
        );
        first.update(cx, |root, cx| {
            for target in &saved {
                let (answer, result) = mpsc::channel();
                root.submit_agent_prompt(target.terminal.session, "must not reach the PTY", super::super::agent_submit::Origin::Command, answer, cx);
                assert!(matches!(result.try_recv(), Ok(guild_session::command::Answer::Refused { because }) if because == UNAVAILABLE));
            }
            root.stop_every_process(cx);
        });
        let desk = guild_session::persist::load(&state.path().join("workspace.json"));
        assert_eq!(
            desk.sessions()
                .filter(|record| record.server_runtime.is_some())
                .count(),
            4
        );
        drop(first);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        let expected = Endpoint::local(&state, "fixture").unwrap();
        let connect = |writer: &DesktopWriter| {
            until(
                || {
                    Client::connect(
                        &socket,
                        &expected.identity,
                        writer.generation(),
                        Stop::new().unwrap(),
                    )
                    .ok()
                },
                "could not attach the fixture client",
            )
        };
        let reporting_status = |client: &mut Client| {
            client
                .agent_snapshot()
                .unwrap()
                .unwrap()
                .agents
                .into_iter()
                .find(|status| status.terminal.session == reporting)
                .unwrap()
        };
        std::fs::write(checkout.join(".fixture-status-finish"), []).unwrap();
        {
            let writer = state.writer().unwrap();
            let mut client = connect(&writer);
            let done = until(
                || {
                    let status = reporting_status(&mut client);
                    (status.status == Status::Done).then_some(status)
                },
                "server did not retain the completion without Desktop",
            );
            assert_eq!(
                (done.turns, done.completion, done.seen, done.notified),
                (1, 1, 0, 0)
            );
            client.detach().unwrap();
        }
        let restore = |desk, cx: &mut gpui::TestAppContext| {
            let desktop = cx.update(|cx| {
                DesktopStartup::qualify(state.path()).unwrap().install(cx);
                cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx))
            });
            desktop.update(cx, |root, cx| {
                root.theme = crate::theme::Theme::dark();
                root.window_focused = false;
                root.set_sound_player(sound);
                for target in &saved {
                    root.restore_tab(target.terminal.session, cx);
                }
            });
            desktop
        };
        // Simulate the first quit before Desktop received any conversation bindings.
        for target in &saved {
            assert!(starting.record_server_admission(boot, target.terminal));
            assert!(
                starting
                    .session(target.terminal.session)
                    .unwrap()
                    .server_runtime
                    .is_none()
            );
        }
        let second = restore(starting, cx);
        until(
            || {
                second.read_with(cx, |root, cx| {
                    let attached = root
                        .tabs
                        .iter()
                        .flat_map(crate::Tab::bodies)
                        .filter_map(|body| {
                            let crate::Body::Terminal { view, .. } = body else {
                                return None;
                            };
                            let terminal = view.read(cx);
                            let remote = terminal.server_view()?;
                            remote.snapshot().live.then(|| remote.binding()).flatten()
                        })
                        .collect::<Vec<_>>();
                    saved
                        .iter()
                        .all(|target| attached.contains(target))
                        .then_some(())
                })
            },
            "replacement Desktop did not project the four original runtimes",
        );
        expect_colours(b"\x1b]11;rgb:f8f8/fafa/fcfc\x07\x1b[?997;1n");
        second.update(cx, |root, cx| {
            root.settings.theme_mode = Some(crate::theme::Mode::Light);
            root.apply_theme_in_effect(true, cx);
        });
        expect_colours(b"\x1b]11;rgb:f8f8/fafa/fcfc\x07\x1b[?997;1n\x1b[?997;2n");
        until(
            || {
                second.update(cx, |root, cx| {
                    root.poll_status(cx);
                    (root.status_of(reporting) == Status::Done
                        && root.desk.session(reporting).unwrap().had_turn
                        && CHIMES.load(Ordering::Relaxed) == 1)
                        .then_some(())
                })
            },
            "replacement Desktop did not project and notify the detached completion",
        );
        assert_eq!(markers(&saved), before);
        assert!(server.0.try_wait().unwrap().is_none());
        second.update(cx, |root, cx| root.stop_every_process(cx));
        drop(second);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        {
            let writer = state.writer().unwrap();
            let mut client = connect(&writer);
            let status = reporting_status(&mut client);
            assert_eq!(status.status, Status::Done);
            assert_eq!((status.seen, status.notified), (0, 1));
            client.detach().unwrap();
        }

        let desk = guild_session::persist::load(&state.path().join("workspace.json"));
        assert!(desk.session(reporting).unwrap().had_turn);
        let third = restore(desk, cx);
        let project_status = |desktop: &gpui::Entity<crate::Root>,
                              cx: &mut gpui::TestAppContext,
                              status| {
            until(
                || {
                    desktop.update(cx, |root, cx| {
                        root.poll_status(cx);
                        assert_eq!(CHIMES.load(Ordering::Relaxed), 1, "completion chimed twice");
                        (root.status_of(reporting) == status).then_some(())
                    })
                },
                "Desktop did not project the expected completion state",
            );
        };
        project_status(&third, cx, Status::Done);
        third.update(cx, |root, cx| {
            let tab = root
                .tabs
                .iter()
                .find(|tab| tab.sessions().any(|id| id == reporting))
                .unwrap()
                .id;
            root.show_tab(tab, cx);
            assert!(root.fronts_on_screen().contains(&tab));
            root.poll_status(cx);
            assert_eq!(
                root.status_of(reporting),
                Status::Done,
                "an unfocused front is unread"
            );
            root.window_focused = true;
        });
        project_status(&third, cx, Status::Idle);
        third.update(cx, |root, cx| root.stop_every_process(cx));
        drop(third);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        let writer = state.writer().unwrap();
        let mut client = connect(&writer);
        let status = reporting_status(&mut client);
        assert_eq!(status.status, Status::Idle);
        assert_eq!(
            (
                status.turns,
                status.completion,
                status.seen,
                status.notified
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(client.peer_pid(), server.0.id());
        client.detach().unwrap();
        drop(writer);

        let desk = guild_session::persist::load(&state.path().join("workspace.json"));
        let quitting = restore(desk, cx);
        let view = quitting.read_with(cx, |root, _| {
            root.tabs
                .iter()
                .flat_map(crate::Tab::bodies)
                .find_map(|body| match body {
                    crate::Body::Terminal { session, view, .. } if *session == reporting => {
                        Some(view.clone())
                    }
                    _ => None,
                })
                .unwrap()
        });
        until(
            || {
                view.read_with(cx, |view, _| {
                    view.server_view().unwrap().snapshot().live.then_some(())
                })
            },
            "Desktop did not reattach before quit test",
        );
        assert!(view.read_with(cx, |view, _| {
            view.server_view().unwrap().send(b"fixture-status\n")
        }));
        let completion = until(
            || {
                view.read_with(cx, |view, _| {
                    view.server_view()
                        .unwrap()
                        .agent_status()
                        .filter(|status| status.status == Status::Done && status.completion == 2)
                })
            },
            "second completion did not reach Desktop",
        );
        view.read_with(cx, |view, _| {
            view.server_view()
                .unwrap()
                .acknowledge_agent(&completion, false)
        });
        until(
            || {
                view.read_with(cx, |view, _| {
                    view.server_view()
                        .unwrap()
                        .slot
                        .chime
                        .load(Ordering::Acquire)
                        .then_some(())
                })
            },
            "server did not confirm the second notification",
        );
        quitting.update(cx, |root, cx| root.stop_every_process(cx));
        assert_eq!(
            CHIMES.load(Ordering::Relaxed),
            2,
            "quit dropped a server-confirmed notification"
        );
        drop(view);
        drop(quitting);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        for (number, lose_reply) in [(3, true), (4, false)] {
            let desk = guild_session::persist::load(&state.path().join("workspace.json"));
            let quitting = restore(desk, cx);
            let view = quitting.read_with(cx, |root, _| {
                root.tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == reporting => {
                            Some(view.clone())
                        }
                        _ => None,
                    })
                    .unwrap()
            });
            until(
                || {
                    quitting.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let remote = view.read(cx).server_view()?;
                        (remote.snapshot().live && remote.agent_status()?.notified == number - 1)
                            .then_some(())
                    })
                },
                "replacement did not retain the notification cursor",
            );
            assert_eq!(CHIMES.load(Ordering::Relaxed), number as usize - 1);
            assert!(view.read_with(cx, |view, _| {
                view.server_view().unwrap().send(b"fixture-status\n")
            }));
            let status = until(
                || {
                    view.read_with(cx, |view, _| {
                        view.server_view()?
                            .agent_status()
                            .filter(|row| row.completion == number)
                    })
                },
                "completion not observed",
            );
            let (reported, received) = mpsc::channel();
            let (resume, paused) = mpsc::channel();
            view.read_with(cx, |view, _| {
                let remote = view.server_view().unwrap();
                *remote.slot.notification_probe.lock().unwrap() = Some((reported, paused));
                remote.acknowledge_agent(&status, false);
            });
            assert!(!received.recv_timeout(Duration::from_secs(5)).unwrap());
            let finish = cx
                .update(drain_backend)
                .expect("quit must wait for the outstanding confirmation");
            resume.send(lose_reply).unwrap();
            if lose_reply {
                resume.send(false).unwrap();
            }
            assert!(finish());
            quitting.update(cx, |root, cx| root.stop_every_process(cx));
            assert_eq!(
                CHIMES.load(Ordering::Relaxed),
                number as usize,
                "quit lost in-flight notification (lost reply: {lose_reply})"
            );
            if lose_reply {
                assert!(
                    received.try_recv().unwrap(),
                    "mutation repeated instead of receipt lookup"
                );
            }
            drop(view);
            drop(quitting);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
        }
        let writer = state.writer().unwrap();
        let mut client = connect(&writer);
        assert_eq!(reporting_status(&mut client).notified, 4);
        let inventory = client.inventory().unwrap();
        assert_eq!(inventory.sessions.len(), 4);
        if configured {
            let previous = saved
                .iter()
                .find(|target| target.harness == HarnessKind::Claude)
                .unwrap();
            client.close(previous.terminal).unwrap();
            until(
                || {
                    client
                        .inventory()
                        .unwrap()
                        .sessions
                        .iter()
                        .all(|row| row.terminal != previous.terminal)
                        .then_some(())
                },
                "wrapped fixture did not retire",
            );
            let attempted = client
                .resume_agent(
                    Command {
                        name: "claude".into(),
                        session: Some(previous.terminal.session),
                        program: dir.join("bin/claude"),
                        path: None,
                        args: vec!["--resume".into(), previous.conversation.clone()],
                        cwd: checkout.clone(),
                        geometry: [40, 10],
                        display: Display::default(),
                        proxy: None,
                    },
                    ManagedAgent {
                        harness: previous.harness,
                        workspace: previous.workspace,
                        conversation: Some(previous.conversation.clone()),
                        resume: true,
                    },
                    previous.clone(),
                )
                .unwrap();
            assert!(
                attempted
                    .outcome
                    .is_err_and(|error| error.to_string().contains("required wrapper"))
            );
            assert!(!checkout.join(".gld012-claude-resumed.json").exists());
            let replacement = client
                .launch_record(
                    Command {
                        name: "claude".into(),
                        session: Some(previous.terminal.session),
                        program: dir.join("bin/claude"),
                        path: Some(guild_session::login_path::path_or_inherited()),
                        args: vec![
                            "--resume".into(),
                            previous.conversation.clone(),
                            "--settings".into(),
                            crate::hooks::install(&state.path().join("server-agent-hooks"))
                                .unwrap()
                                .settings
                                .to_str()
                                .unwrap()
                                .to_owned(),
                        ],
                        cwd: checkout.clone(),
                        geometry: [40, 10],
                        display: Display::default(),
                        proxy: None,
                    },
                    ManagedAgent {
                        harness: previous.harness,
                        workspace: previous.workspace,
                        conversation: Some(previous.conversation.clone()),
                        resume: true,
                    },
                    guild_session::server::commands::Record {
                        project,
                        workspace: previous.workspace,
                        task: false,
                        had_turn: true,
                    },
                    Some(previous.clone()),
                    None,
                    Some(guild_session::server::client::ManagedOptions {
                        prefix: "env GLD103_WRAPPED='literal λ $HOME'".into(),
                        ..Default::default()
                    }),
                )
                .unwrap();
            let terminal = replacement.outcome.unwrap();
            assert_ne!(terminal, previous.terminal);
            assert_eq!(
                client.agent_receipt(&replacement.receipt).unwrap(),
                terminal
            );
            let resumed = until(
                || {
                    let bytes = std::fs::read(checkout.join(".gld012-claude-resumed.json")).ok()?;
                    serde_json::from_slice::<serde_json::Value>(&bytes).ok()
                },
                "qualified wrapped continuation never started",
            );
            assert_eq!(resumed["wrapper"], "literal λ $HOME");
            assert_eq!(resumed["conversation"], previous.conversation);
            assert!(resumed["prompt"].is_null());
            let inventory = client.work().unwrap();
            client
                .guarded_stop(inventory.boot, inventory.inventory_revision)
                .unwrap();
            assert!(until(|| server.0.try_wait().unwrap(), "server did not stop").success());
            return;
        }
        let stopped: Vec<_> = saved
            .iter()
            .filter(|target| target.harness != HarnessKind::Pi)
            .collect();
        for target in &stopped {
            client.close(target.terminal).unwrap();
        }
        until(
            || (client.inventory().unwrap().sessions.len() == 1).then_some(()),
            "close did not verify retirement of the three original PTYs",
        );
        client.detach().unwrap();
        drop(writer);

        let resume_opencode = std::env::var_os("GUILD_TEST_STOPPED_OPENCODE").as_deref()
            == Some(std::ffi::OsStr::new("1"));
        let _foreign = (!resume_opencode).then(|| {
            let holder = dir.join("opencode");
            std::fs::write(
                &holder,
                "printf ready > holder-ready; IFS= read -r keep
",
            )
            .unwrap();
            let mut command = std::process::Command::new("/bin/sh");
            command
                .arg(holder)
                .current_dir(&checkout)
                .stdin(std::process::Stdio::piped());
            let foreign = guild_session::process::ProcessGroup::spawn(&mut command).unwrap();
            until(
                || checkout.join("holder-ready").is_file().then_some(()),
                "foreign fixture did not start",
            );
            foreign
        });
        let mut desk = guild_session::persist::load(&state.path().join("workspace.json"));
        for target in &stopped {
            desk.close_session(target.terminal.session);
        }
        let reopened = cx.update(|cx| {
            DesktopStartup::qualify(state.path()).unwrap().install(cx);
            cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx))
        });
        until(
            || {
                cx.update(|cx| {
                    matches!(connection(cx), Some(Connection::Running { .. })).then_some(())
                })
            },
            "replacement Desktop did not acquire the writer before resume",
        );
        reopened.update(cx, |root, cx| {
            for target in &stopped {
                assert!(
                    root.reopen_into(target.terminal.session, None, true, cx)
                        .is_some()
                );
            }
        });
        until(
            || {
                reopened.update(cx, |root, cx| {
                    root.poll_status(cx);
                    stopped
                        .iter()
                        .all(|previous| {
                            let session = previous.terminal.session;
                            let body = root
                                .tabs
                                .iter()
                                .flat_map(crate::Tab::bodies)
                                .find(|body| body.session() == Some(session));
                            let problem = match body {
                                Some(crate::Body::Broken { reason, .. }) => Some(reason.clone()),
                                Some(crate::Body::Terminal { view, .. }) => {
                                    view.read(cx).server_view().unwrap().snapshot().problem
                                }
                                _ => None,
                            };
                            if !resume_opencode && previous.harness == HarnessKind::OpenCode {
                                return problem.is_some_and(|message| {
                                    assert!(
                                        message.contains("OpenCode has another process holder"),
                                        "{message}"
                                    );
                                    true
                                });
                            }
                            assert!(
                                problem.is_none(),
                                "resume {:?} {session}: {problem:?}",
                                previous.harness
                            );
                            root.desk
                                .session(session)
                                .unwrap()
                                .server_runtime
                                .as_ref()
                                .is_some_and(|active| {
                                    active.boot == previous.boot
                                        && active.terminal != previous.terminal
                                        && active.conversation == previous.conversation
                                })
                        })
                        .then_some(())
                })
            },
            "Desktop did not settle the exact stopped conversations",
        );
        for previous in stopped {
            if !resume_opencode && previous.harness == HarnessKind::OpenCode {
                assert!(!checkout.join(".gld012-opencode-resumed.json").exists());
                continue;
            }
            let pid = |suffix: &str| {
                let path = checkout.join(format!(
                    ".gld012-{}{suffix}.json",
                    previous.harness.program()
                ));
                let witness: serde_json::Value =
                    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
                assert_eq!(witness["conversation"], previous.conversation);
                witness["pid"].as_u64().unwrap()
            };
            assert_ne!(pid(""), pid("-resumed"));
        }
        reopened.update(cx, |root, cx| root.stop_every_process(cx));
        drop(reopened);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        let writer = state.writer().unwrap();
        let mut client = connect(&writer);
        let inventory = client.inventory().unwrap();
        assert_eq!(
            inventory.sessions.len(),
            if resume_opencode { 4 } else { 3 }
        );
        let mut desk = guild_session::persist::load(&state.path().join("workspace.json"));
        let codex = desk
            .sessions()
            .filter_map(|record| record.server_runtime.clone())
            .find(|target| target.harness == HarnessKind::Codex)
            .unwrap();
        client.close(codex.terminal).unwrap();
        until(
            || {
                (!client
                    .inventory()
                    .unwrap()
                    .sessions
                    .iter()
                    .any(|entry| entry.terminal == codex.terminal))
                .then_some(())
            },
            "Codex did not retire before startup",
        );
        client.detach().unwrap();
        drop(writer);
        desk.close_session(codex.terminal.session);
        desk.mark_task(codex.terminal.session);
        let hook_dir = dir.join("cli-hooks");
        let root = cx.update(|cx| {
            DesktopStartup::qualify(state.path()).unwrap().install(cx);
            let root = cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx));
            root.update(cx, |root, _| root.attach_test_hooks(&hook_dir));
            root
        });
        until(
            || {
                cx.update(|cx| {
                    matches!(connection(cx), Some(Connection::Running { .. })).then_some(())
                })
            },
            "Desktop did not attach for CLI startup",
        );
        let cli = std::env::var_os("GUILD_TEST_CLI")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("guild")
            });
        let operator = serde_json::to_string(&guild_session::server::commands::Route {
            state: state.path().into(),
            identity: guild_session::server::handshake::Endpoint::local(&state, "fixture")
                .unwrap()
                .identity,
            pid: server.0.id(),
            origin: guild_session::server::commands::Origin {
                boot,
                terminal: None,
                proof: None,
                runtime: None,
            },
        })
        .unwrap();
        let agent_cli = |desktop: &gpui::Entity<crate::Root>,
                         cx: &mut gpui::TestAppContext,
                         session: SessionId,
                         wait: Option<i32>| {
            let mut command = std::process::Command::new(&cli);
            command.arg("agent");
            if wait.is_some() {
                command.args(["wait", &session.to_string(), "--timeout", "0"]);
            } else {
                command.arg("list");
            }
            let mut child = command
                .arg("--json")
                .env("GUILD_SERVER_ROUTE", &operator)
                .env("GUILD_STATE_DIR", state.path())
                .env_remove("GUILD_SESSION")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            until(
                || {
                    desktop.update(cx, |root, cx| root.poll_status(cx));
                    child.try_wait().unwrap()
                },
                "agent CLI did not answer",
            );
            let out = child.wait_with_output().unwrap();
            assert_eq!(out.status.code(), Some(wait.unwrap_or(0)), "{out:?}");
            let response: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            if wait.is_some() {
                response
            } else {
                response["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["session"] == session.to_string())
                    .unwrap()
                    .clone()
            }
        };
        let prompt_file = dir.join("prompt.txt");
        let prompt = "--literal λ $HOME";
        std::fs::write(&prompt_file, prompt).unwrap();
        let mut invoke = |request_id: &str| {
            let mut child = std::process::Command::new(&cli)
                .args([
                    "session",
                    "resume",
                    &codex.terminal.session.to_string(),
                    "--request-id",
                    request_id,
                    "--from-file",
                ])
                .arg(&prompt_file)
                .arg("--json")
                .env("GUILD_SERVER_ROUTE", &operator)
                .env("GUILD_STATE_DIR", state.path())
                .env_remove("GUILD_SESSION")
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            until(
                || {
                    root.update(cx, |root, cx| root.poll_status(cx));
                    child.try_wait().unwrap()
                },
                "public resume did not answer",
            );
            child.wait_with_output().unwrap()
        };
        let first = invoke("server-startup");
        assert!(
            first.status.success(),
            "{} {}",
            String::from_utf8_lossy(&first.stdout),
            String::from_utf8_lossy(&first.stderr)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
        assert_eq!(receipt["receipt"]["state"], "launched", "{receipt}");
        let startup = checkout.join(".gld012-codex-resumed-startup.json");
        let witness: serde_json::Value = until(
            || {
                std::fs::read(&startup)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            },
            "startup prompt did not reach its PTY",
        );
        assert_eq!(witness["prompt"], prompt);
        assert_eq!(witness["conversation"], codex.conversation);
        let second = invoke("server-startup");
        assert!(
            second.status.success(),
            "{}",
            String::from_utf8_lossy(&second.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&second.stdout).unwrap(),
            receipt
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(startup).unwrap()).unwrap(),
            witness
        );
        std::fs::write(checkout.join(".fixture-startup-turn"), []).unwrap();
        let live_prompt = "live λ $HOME";
        std::fs::write(&prompt_file, live_prompt).unwrap();
        let mut serial = 0;
        let (key, live_receipt) = until(
            || {
                serial += 1;
                let key = format!("server-live-{serial}");
                let output = invoke(&key);
                let response: serde_json::Value = serde_json::from_slice(&output.stdout)
                    .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
                if !output.status.success() {
                    assert_eq!(
                        response["because"], "managed live input is not qualified; no input sent",
                        "{response}"
                    );
                    return None;
                }
                Some((key, response))
            },
            "qualified live input never reached the task",
        );
        assert_eq!(live_receipt["receipt"]["state"], "submitted");
        assert!(
            !live_receipt["receipt"]["turn_started"]
                .as_bool()
                .unwrap_or_default()
        );
        let written = checkout.join(".gld012-codex-live");
        let expected = format!("\u{1b}[200~{live_prompt}\u{1b}[201~\n");
        until(
            || {
                (std::fs::read_to_string(&written).as_deref().ok() == Some(expected.as_str()))
                    .then_some(())
            },
            "live prompt did not reach its original PTY",
        );
        let duplicate = invoke(&key);
        assert!(duplicate.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&duplicate.stdout).unwrap(),
            live_receipt
        );
        assert_eq!(std::fs::read_to_string(written).unwrap(), expected);
        let caller = codex.terminal.session.to_string();
        let route = std::fs::read_to_string(checkout.join(format!(".route-{caller}"))).unwrap();
        let origin: serde_json::Value = serde_json::from_str(&route).unwrap();
        let mut command = |kind: &str, args: &[&str]| -> serde_json::Value {
            let mut child = std::process::Command::new(&cli)
                .arg(kind)
                .args(args)
                .arg("--json")
                .env("GUILD_SERVER_ROUTE", &route)
                .env("GUILD_STATE_DIR", state.path())
                .env("GUILD_RUNTIME", origin["runtime"].as_str().unwrap())
                .env("GUILD_SESSION", &caller)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            until(
                || {
                    root.update(cx, |root, cx| root.poll_status(cx));
                    child.try_wait().unwrap()
                },
                "public command did not answer",
            );
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice(&output.stdout).unwrap()
        };
        command(
            "overlay",
            &[
                "open",
                "fixture-text",
                "--title",
                "Fixture text",
                "--from-file",
                prompt_file.to_str().unwrap(),
            ],
        );
        command("overlay", &["hide", "fixture-text"]);
        let visible_file = dir.join("overlay.txt");
        let visible_text = "Still here λ\nSecond line";
        std::fs::write(&visible_file, visible_text).unwrap();
        command(
            "overlay",
            &[
                "open",
                "fixture-visible",
                "--title",
                "Visible fixture",
                "--from-file",
                visible_file.to_str().unwrap(),
            ],
        );
        let job_dir = dir.join("job-config");
        std::fs::create_dir(&job_dir).unwrap();
        let spec = job_dir.join("spec.json");
        std::fs::write(&spec, serde_json::to_vec(&serde_json::json!({
            "version":1,"request_id":"public-job","program":"/bin/sh","cwd":job_dir,
            "target":{"kind":"session","id":caller},"title":"Retained fixture job",
            "args":["-c","printf '%s\\n' \"$$\" >> launches; printf 'public-job-output\\n'; while [ ! -f release ]; do sleep .01; done; exit 7"]
        })).unwrap()).unwrap();
        let started = command(
            "terminal",
            &["start", "--from-file", spec.to_str().unwrap()],
        );
        let receipt = &started["reply"]["receipt"];
        assert_eq!(receipt["state"], "running", "{started}");
        let job = receipt["id"].as_str().unwrap();
        let duplicate = command(
            "terminal",
            &["start", "--from-file", spec.to_str().unwrap()],
        );
        assert_eq!(duplicate["reply"]["receipt"]["id"], job);
        let hidden = command("terminal", &["hide", job]);
        assert_eq!(hidden["reply"]["receipt"]["presentation"], "hidden");
        assert_eq!(hidden["reply"]["receipt"]["state"], "running");
        let expected_overlays = [
            ("fixture-text", "Fixture text", live_prompt, false),
            ("fixture-visible", "Visible fixture", visible_text, true),
        ];
        let assert_overlays = |desktop: &gpui::Entity<crate::Root>,
                               cx: &mut gpui::TestAppContext| {
            let overlays = until(
                || {
                    desktop.update(cx, |root, cx| {
                        root.poll_status(cx);
                        expected_overlays
                            .iter()
                            .map(|(id, _, _, _)| root.overlays.get(id).cloned())
                            .collect::<Option<Vec<_>>>()
                    })
                },
                "Desktop did not project both text overlays",
            );
            for ((id, title, text, visible), overlay) in expected_overlays.iter().zip(overlays) {
                assert_eq!(overlay.title, *title, "{id}");
                assert_eq!(overlay.visible, *visible, "{id}");
                assert_eq!(
                    overlay.content,
                    guild_session::overlay::Content::Text {
                        text: (*text).into()
                    },
                    "{id}"
                );
            }
        };
        assert_overlays(&root, cx);
        let pi = saved
            .iter()
            .find(|target| target.harness == HarnessKind::Pi)
            .unwrap();
        let pi_id = pi.terminal.session;
        root.update(cx, |root, cx| {
            root.window_focused = false;
            root.restore_tab(pi_id, cx);
        });
        let drive_pi = |input: &[u8], expected: &str, cx: &mut gpui::TestAppContext| {
            until(
                || {
                    root.read_with(cx, |root, cx| {
                        root.tabs
                            .iter()
                            .flat_map(crate::Tab::bodies)
                            .find_map(|body| {
                                let crate::Body::Terminal { session, view, .. } = body else {
                                    return None;
                                };
                                let remote = view.read(cx).server_view()?;
                                (*session == pi_id && remote.snapshot().live && remote.send(input))
                                    .then_some(())
                            })
                    })
                },
                "Pi fixture did not accept input",
            );
            until(
                || {
                    let row = agent_cli(&root, cx, pi_id, None);
                    (row["status"] == expected).then_some(row)
                },
                "agent list did not project Pi status",
            )
        };
        for (command, status, code) in [
            ("abort\n", "cancelled", 1),
            ("fail\n", "failed", 1),
            ("finish\n", "done", 0),
        ] {
            drive_pi(b"begin\n", "working", cx);
            let row = drive_pi(command.as_bytes(), status, cx);
            assert_eq!(row["conversation"], pi.conversation);
            assert_eq!(row["turned"], true);
            assert_eq!(agent_cli(&root, cx, pi_id, Some(code))["status"], status);
        }
        root.update(cx, |root, cx| root.stop_every_process(cx));
        drop(root);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));

        let desk = guild_session::persist::load(&state.path().join("workspace.json"));
        let replacement = cx.update(|cx| {
            DesktopStartup::qualify(state.path()).unwrap().install(cx);
            cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx))
        });
        let replacement_hooks = dir.join("replacement-hooks");
        replacement.update(cx, |root, cx| {
            root.window_focused = false;
            root.attach_test_hooks(&replacement_hooks);
            root.restore_tab(pi_id, cx);
        });
        let pi_done = until(
            || {
                replacement.update(cx, |root, cx| {
                    root.poll_status(cx);
                    root.tabs
                        .iter()
                        .flat_map(crate::Tab::bodies)
                        .find_map(|body| {
                            let crate::Body::Terminal { session, view, .. } = body else {
                                return None;
                            };
                            let status = view.read(cx).server_view()?.agent_status()?;
                            (*session == pi_id && status.status == Status::Done).then_some(status)
                        })
                })
            },
            "replacement Desktop did not retain Pi completion",
        );
        assert_eq!((pi_done.turns, pi_done.completion, pi_done.seen), (3, 1, 0));
        assert_eq!(
            agent_cli(&replacement, cx, pi_id, Some(0))["status"],
            "done"
        );
        let group = (pi.workspace, checkout.clone());
        let pi_view = replacement.read_with(cx, |root, _| {
            assert!(root.active_groups.since(&group).is_some());
            root.tabs
                .iter()
                .flat_map(crate::Tab::bodies)
                .find_map(|body| match body {
                    crate::Body::Terminal { session, view, .. } if *session == pi_id => {
                        Some(view.clone())
                    }
                    _ => None,
                })
                .unwrap()
        });
        assert!(pi_view.read_with(cx, |tab, _| tab.server_view().unwrap().send(b"exit\n")));
        until(
            || {
                replacement.update(cx, |root, cx| root.poll_status(cx));
                pi_view.read_with(cx, |tab, _| {
                    let remote = tab.server_view().unwrap();
                    (tab.exited()
                        && remote.snapshot().screen.is_some_and(|screen| {
                            screen
                                .rows
                                .iter()
                                .any(|row| row.plain_text().contains("pi-final-output"))
                        }))
                    .then_some(())
                })
            },
            "open tab did not retain the final output and confirmed Pi exit",
        );
        let ended = agent_cli(&replacement, cx, pi_id, None);
        assert_eq!(ended["open"], true);
        assert_eq!(ended["exited"], true);
        assert_eq!(agent_cli(&replacement, cx, pi_id, Some(6))["exited"], true);
        assert!(replacement.read_with(cx, |root, _| root.active_groups.since(&group).is_none()));
        drop(pi_view);
        replacement.update(cx, |root, cx| {
            root.restore_tab(codex.terminal.session, cx);
            root.restore_tab(reporting, cx);
        });
        assert_overlays(&replacement, cx);
        use guild_session::{overlay::Target, server::client::NativeJobAction};
        let job_id = Uuid::parse_str(job).unwrap();
        let owner = serde_json::from_value::<SessionId>(receipt["owner"].clone()).unwrap();
        let (pane, stream) = until(
            || {
                replacement.update(cx, |root, cx| {
                    root.poll_status(cx);
                    let tab = root
                        .tabs
                        .iter()
                        .find(|tab| tab.session() == Some(codex.terminal.session))?;
                    root.live_server_caller(codex.terminal.session, cx)?;
                    let (_, job) = root.terminal_jobs.server_job(&job_id)?;
                    Some((tab.panes.focused(), job.terminal?))
                })
            },
            "Codex pane or retained stream not attached",
        );
        let window = cx.add_window(|_, _| gpui::Empty);
        window
            .update(cx, |_, window, cx| {
                replacement.update(cx, |root, cx| {
                    root.reattach_terminal_job(&job_id, Target::Pane(pane), window, cx)
                        .unwrap();
                });
            })
            .unwrap();
        let check_pane = |desktop: &gpui::Entity<crate::Root>,
                          visible: bool,
                          cx: &mut gpui::TestAppContext| {
            until(
                || {
                    desktop.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let (_, row) = root.terminal_jobs.server_job(&job_id)?;
                        assert_eq!((row.receipt.owner, row.terminal), (owner, Some(stream)));
                        if row.receipt.target != Some(Target::Pane(pane)) {
                            return None;
                        }
                        let holders: Vec<_> = root
                            .tabs
                            .iter()
                            .filter(|tab| tab.panes.ids().contains(&pane))
                            .collect();
                        assert_eq!(holders.len(), 1, "retained job lost its single-pane target");
                        assert_eq!(
                            holders[0].panes.body_of(pane)?.session(),
                            Some(codex.terminal.session)
                        );
                        let overlay = root.overlays.get(&format!("terminal-{job_id}"))?;
                        assert_eq!(overlay.target, Target::Pane(pane));
                        assert_eq!(overlay.owner, owner.to_string());
                        if overlay.visible != visible {
                            return None;
                        }
                        if visible {
                            let view = root.terminal_jobs.terminal(&job_id)?.read(cx);
                            let screen = view.server_view()?.snapshot().screen?;
                            if !screen
                                .rows
                                .iter()
                                .any(|row| row.plain_text().contains("public-job-output"))
                            {
                                return None;
                            }
                        }
                        Some(())
                    })
                },
                "native job was not projected onto its saved pane",
            );
        };
        check_pane(&replacement, true, cx);
        replacement.update(cx, |root, cx| {
            root.store_tabs();
            root.stop_every_process(cx);
        });
        drop(replacement);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));

        std::fs::write(checkout.join(".fixture-detached-exit"), []).unwrap();
        let desk = guild_session::persist::load(&state.path().join("workspace.json"));
        let claude = desk
            .session(reporting)
            .unwrap()
            .server_runtime
            .clone()
            .unwrap();
        {
            let writer = state.writer().unwrap();
            let mut client = connect(&writer);
            until(
                || {
                    client
                        .inventory()
                        .unwrap()
                        .sessions
                        .into_iter()
                        .find(|entry| entry.terminal == claude.terminal && !entry.running)
                },
                "Claude did not exit while detached",
            );
            let status = reporting_status(&mut client);
            assert_eq!((status.completion, status.seen, status.notified), (1, 0, 0));
            client.detach().unwrap();
        }
        let before = CHIMES.load(Ordering::Relaxed);
        for pass in 0..2 {
            let desk = guild_session::persist::load(&state.path().join("workspace.json"));
            let hooks = dir.join(format!("exited-hooks-{pass}"));
            let restored = cx.update(|cx| {
                DesktopStartup::qualify(state.path()).unwrap().install(cx);
                cx.new(|cx| crate::Root::diagnostic(desk, state.path().into(), cx))
            });
            restored.update(cx, |root, cx| {
                root.window_focused = false;
                root.set_sound_player(sound);
                root.attach_test_hooks(&hooks);
                root.restore_tabs(cx);
            });
            check_pane(&restored, pass == 0, cx);
            if pass == 0 {
                restored.update(cx, |root, cx| {
                    root.request_native_terminal(job_id, NativeJobAction::Hide, cx)
                        .unwrap()
                });
                check_pane(&restored, false, cx);
            }
            for (target, text, turns) in [
                (pi, "pi-final-output", 3),
                (&claude, "claude-final-output", 1),
            ] {
                let id = target.terminal.session;
                until(
                    || {
                        restored.update(cx, |root, cx| {
                            root.poll_status(cx);
                            let tab =
                                root.tabs
                                    .iter()
                                    .flat_map(crate::Tab::bodies)
                                    .find_map(|body| match body {
                                        crate::Body::Terminal { session, view, .. }
                                            if *session == id =>
                                        {
                                            Some(view.read(cx))
                                        }
                                        _ => None,
                                    })?;
                            let remote = tab.server_view()?;
                            let snapshot = remote.snapshot();
                            assert!(
                                snapshot.problem.is_none(),
                                "exited screen unavailable: {:?}",
                                snapshot.problem
                            );
                            if !snapshot.live {
                                return None;
                            }
                            assert!(!remote.send(b"ignored\n"));
                            assert!(remote.paste(b"ignored".to_vec()).is_err());
                            assert!(remote.active().is_none());
                            let status = remote.agent_status()?;
                            assert_eq!(status.terminal, target.terminal);
                            assert_eq!(
                                status.identity.conversation.as_ref(),
                                Some(&target.conversation)
                            );
                            assert_eq!(
                                (status.status, status.turns, status.completion, status.seen),
                                (Status::Done, turns, 1, 0)
                            );
                            (tab.exited()
                                && status.notified == 1
                                && snapshot
                                    .screen?
                                    .rows
                                    .iter()
                                    .any(|r| r.plain_text().contains(text)))
                            .then_some(())
                        })
                    },
                    "lost final screen or completion on Desktop restore",
                );
                let row = agent_cli(&restored, cx, id, Some(6));
                assert_eq!(row["exited"], true);
                assert_eq!(row["status"], "done");
            }
            restored.update(cx, |root, cx| root.stop_every_process(cx));
            assert_eq!(CHIMES.load(Ordering::Relaxed), before + 1);
            drop(restored);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
        }
        let writer = state.writer().unwrap();
        let mut client = connect(&writer);
        for target in [pi, &claude] {
            let mut stale = target.clone();
            stale.terminal.generation = Uuid::new_v4();
            assert!(client.reconnect_agent(&stale).is_err());
            let mut projection = Projection::default();
            client.baseline(target.terminal, &mut projection).unwrap();
            assert!(client.input(target.terminal, b"no").is_err());
            assert!(
                client
                    .resize(target.terminal, [2, 1], &Display::default())
                    .is_err()
            );
            client.close(target.terminal).unwrap();
            until(
                || {
                    (!client
                        .inventory()
                        .unwrap()
                        .sessions
                        .iter()
                        .any(|row| row.terminal == target.terminal))
                    .then_some(())
                },
                "exited terminal close was not verified",
            );
            assert!(client.reconnect_agent(target).is_err());
        }
        let mut unbound = Desk::default();
        let project = unbound.open_in(unbound.active_workspace(), &checkout);
        unbound.look_at(Some(project), None);
        let id = unbound.add_session(guild_session::SessionRecord::new(
            "Codex".into(),
            project,
            checkout.clone(),
            Runs::Codex(SessionMode::Terminal),
        ));
        let terminal = client
            .open_agent(
                Command {
                    name: "Codex".into(),
                    session: Some(id),
                    program: "/bin/sh".into(),
                    path: None,
                    args: vec![
                        "-c".into(),
                        "echo once >> unbound-starts; echo unbound-final; exit 7".into(),
                    ],
                    cwd: checkout.clone(),
                    geometry: [40, 10],
                    display: Display::default(),
                    proxy: None,
                },
                ManagedAgent {
                    harness: HarnessKind::Codex,
                    workspace: unbound.active_workspace(),
                    conversation: None,
                    resume: false,
                },
            )
            .unwrap()
            .outcome
            .unwrap();
        until(
            || {
                client
                    .inventory()
                    .unwrap()
                    .sessions
                    .into_iter()
                    .find(|e| e.terminal == terminal && !e.running && !e.agent_bound)
            },
            "fixture unexpectedly bound",
        );
        assert!(unbound.record_server_admission(boot, terminal));
        let waiting_dir = checkout.join("waiting");
        std::fs::create_dir(&waiting_dir).unwrap();
        std::fs::write(waiting_dir.join(".owned-gld-012-fixture"), []).unwrap();
        let waiting = unbound.add_session(guild_session::SessionRecord::new(
            "Waiting".into(),
            project,
            waiting_dir.clone(),
            Runs::Codex(SessionMode::Terminal),
        ));
        let workspace = unbound.active_workspace();
        let approval = r#"
            echo once >> starts
            echo waiting-for-approval
            read -r answer
            test "$answer" = approve || exit 1
            exec /usr/bin/python3 "$1" --no-daemon
        "#;
        let live = client
            .open_agent(
                Command {
                    name: "Waiting".into(),
                    session: Some(waiting),
                    program: "/bin/sh".into(),
                    path: None,
                    args: vec![
                        "-c".into(),
                        approval.into(),
                        "fixture".into(),
                        dir.join("scripts/codex").to_str().unwrap().into(),
                    ],
                    cwd: waiting_dir.clone(),
                    geometry: [40, 10],
                    display: Display::default(),
                    proxy: None,
                },
                ManagedAgent {
                    harness: HarnessKind::Codex,
                    workspace,
                    conversation: None,
                    resume: false,
                },
            )
            .unwrap()
            .outcome
            .unwrap();
        assert!(unbound.record_server_admission(boot, live));
        let guessed = AgentReconnect {
            boot,
            terminal: live,
            harness: HarnessKind::Codex,
            workspace,
            conversation: Uuid::new_v4().to_string(),
        };
        assert!(client.reconnect_agent(&guessed).is_err());
        client.detach().unwrap();
        drop(writer);
        for opening in 0..2 {
            let startup = until(
                || match DesktopStartup::qualify(state.path()) {
                    Ok(startup) => Some(startup),
                    Err(error)
                        if matches!(error.downcast_ref::<LeaseError>(), Some(LeaseError::Busy)) =>
                    {
                        None
                    }
                    Err(error) => panic!("Desktop could not reattach: {error}"),
                },
                "previous Desktop writer did not finish draining",
            );
            let restored = cx.update(|cx| {
                startup.install(cx);
                cx.new(|cx| crate::Root::diagnostic(unbound, state.path().into(), cx))
            });
            restored.update(cx, |root, cx| root.restore_tab(id, cx));
            until(
                || {
                    restored.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let remote = root
                            .tabs
                            .iter()
                            .flat_map(crate::Tab::bodies)
                            .find_map(|body| match body {
                                crate::Body::Terminal { session, view, .. } if *session == id => {
                                    view.read(cx).server_view()
                                }
                                _ => None,
                            })
                            .expect("managed tab did not restore");
                        let screen = remote.snapshot();
                        assert!(
                            screen.problem.is_none(),
                            "unbound restore: {:?}",
                            screen.problem
                        );
                        if !screen.live
                            || !screen
                                .screen?
                                .rows
                                .iter()
                                .any(|r| r.plain_text().contains("unbound-final"))
                        {
                            return None;
                        }
                        assert!(
                            screen.exited
                                && remote.binding().is_none()
                                && remote.active().is_none()
                        );
                        assert_eq!(remote.admission(), Some((boot, terminal)));
                        assert!(!remote.send(b"no"));
                        assert!(remote.paste(b"no".to_vec()).is_err());
                        let record = root.desk.session(id).unwrap();
                        assert!(
                            record.harness_session.is_none() && record.server_runtime.is_none()
                        );
                        Some(())
                    })
                },
                "unbound final screen never arrived",
            );
            let view = restored.update(cx, |root, cx| {
                root.restore_tab(waiting, cx);
                root.tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .find_map(|body| match body {
                        crate::Body::Terminal { session, view, .. } if *session == waiting => {
                            Some(view.clone())
                        }
                        _ => None,
                    })
                    .unwrap()
            });
            until(
                || {
                    restored.update(cx, |root, cx| {
                        root.poll_status(cx);
                        let remote = view.read(cx).server_view().unwrap();
                        let screen = remote.snapshot();
                        assert!(
                            screen.problem.is_none(),
                            "waiting restore: {:?}",
                            screen.problem
                        );
                        if !screen.live
                            || !screen
                                .screen?
                                .rows
                                .iter()
                                .any(|r| r.plain_text().contains("waiting-for-approval"))
                        {
                            return None;
                        }
                        assert_eq!(remote.active(), Some((boot, live)));
                        assert_eq!(remote.admission(), Some((boot, live)));
                        assert!(!screen.exited && remote.binding().is_none());
                        let record = root.desk.session(waiting).unwrap();
                        assert!(
                            record.server_runtime.is_none() && record.harness_session.is_none()
                        );
                        Some(())
                    })
                },
                "live unbound screen never arrived",
            );
            if opening == 0 {
                for (owner, target, harness, space) in [
                    (Uuid::new_v4(), live, HarnessKind::Codex, workspace),
                    (
                        boot,
                        TerminalId {
                            generation: Uuid::new_v4(),
                            ..live
                        },
                        HarnessKind::Codex,
                        workspace,
                    ),
                    (boot, live, HarnessKind::Claude, workspace),
                    (
                        boot,
                        live,
                        HarnessKind::Codex,
                        guild_session::WorkspaceId::new(),
                    ),
                ] {
                    let wrong = cx.update(|cx| {
                        super::agent(cx, ManagedOpen::Admitted(owner, target, harness, space))
                            .unwrap()
                    });
                    until(
                        || wrong.snapshot().problem,
                        "mismatched admission not refused",
                    );
                    assert!(wrong.snapshot().screen.is_none() && wrong.active().is_none());
                    assert!(wrong.binding().is_none() && !wrong.send(b"no"));
                }
            } else {
                let mut reply = view.read_with(cx, |view, _| {
                    view.server_view()
                        .unwrap()
                        .submit_live(
                            guessed.clone(),
                            0,
                            "automatic".into(),
                            Instant::now() + Duration::from_secs(4),
                        )
                        .unwrap()
                });
                assert!(
                    matches!(until(|| reply.try_recv().ok(), "missing managed refusal"), LiveOutcome::Refused(reason) if reason == LIVE_NOT_READY)
                );
                assert!(
                    view.read_with(cx, |view, _| view.server_view().unwrap().send(b"approve\r"))
                );
                let bound = until(
                    || {
                        restored.update(cx, |root, cx| {
                            root.poll_status(cx);
                            root.desk.session(waiting)?.server_runtime.clone()
                        })
                    },
                    "manual approval did not lead to binding",
                );
                let marker: serde_json::Value = until(
                    || {
                        serde_json::from_slice(
                            &std::fs::read(waiting_dir.join(".gld012-codex.json")).ok()?,
                        )
                        .ok()
                    },
                    "missing conversation marker after binding",
                );
                assert_eq!(
                    (bound.boot, bound.terminal, bound.workspace, bound.harness),
                    (boot, live, workspace, HarnessKind::Codex)
                );
                assert_eq!(marker["conversation"], bound.conversation);
            }
            drop(view);
            unbound = restored.update(cx, |root, cx| {
                root.stop_every_process(cx);
                root.desk.clone()
            });
            drop(restored);
            cx.update(|cx| drop(cx.remove_global::<Backend>()));
        }
        assert_eq!(
            std::fs::read_to_string(waiting_dir.join("starts")).unwrap(),
            "once\n"
        );
        assert_eq!(
            std::fs::read_to_string(checkout.join("unbound-starts")).unwrap(),
            "once\n"
        );
        let writer = state.writer().unwrap();
        let mut client = connect(&writer);
        assert!(
            client
                .resize(terminal, [2, 1], &Display::default())
                .is_err()
        );
        let running = client
            .job_page(None, 0)
            .unwrap()
            .jobs
            .into_iter()
            .find(|row| row.receipt.id.to_string() == job)
            .unwrap();
        assert_eq!(
            running.receipt.state,
            guild_session::terminal_job::JobState::Running
        );
        assert_eq!(
            running.receipt.presentation,
            guild_session::terminal_job::Presentation::Hidden
        );
        std::fs::write(job_dir.join("release"), []).unwrap();
        let exited = until(
            || {
                client
                    .job_page(None, 0)
                    .unwrap()
                    .jobs
                    .into_iter()
                    .find(|row| {
                        row.receipt.id == running.receipt.id && row.receipt.state.is_terminal()
                    })
            },
            "detached job did not settle",
        );
        assert_eq!(exited.terminal, running.terminal);
        assert_eq!(exited.receipt.exit_code, Some(7));
        assert_eq!(
            std::fs::read_to_string(job_dir.join("launches"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        let inventory = client.work().unwrap();
        client
            .guarded_stop(inventory.boot, inventory.inventory_revision)
            .unwrap();
        assert!(until(|| server.0.try_wait().unwrap(), "server did not stop").success());
    }

    #[gpui::test]
    fn project_dock_and_run_use_the_selected_server(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;
        use guild_session::{Desk, Tool};
        let home = tempfile::tempdir().unwrap();
        if !crate::root::isolation::isolated_test_with(
            concat!(
                module_path!(),
                "::project_dock_and_run_use_the_selected_server"
            ),
            &[
                ("HOME", home.path().as_os_str()),
                ("ZDOTDIR", home.path().as_os_str()),
                ("SHELL", std::ffi::OsStr::new("/bin/sh")),
                ("GLD104_CURRENT", std::ffi::OsStr::new("desktop")),
            ],
        ) {
            return;
        }
        cx.executor().allow_parking();

        struct Fixture(Child);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if self.0.try_wait().ok().flatten().is_none() {
                    let _ = self.0.kill();
                    let _ = self.0.wait();
                }
            }
        }
        #[track_caller]
        fn until<T>(mut check: impl FnMut() -> Option<T>) -> T {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                if let Some(found) = check() {
                    return found;
                }
                assert!(Instant::now() < deadline, "server fixture did not settle");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let fixture = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(&fixture.path().join("state")).unwrap();
        let mut desk = Desk::default();
        let paths = ["first", "second"].map(|name| {
            let path = fixture.path().join(name);
            std::fs::create_dir(&path).unwrap();
            path.canonicalize().unwrap()
        });
        let projects = paths
            .each_ref()
            .map(|path| desk.open_in(desk.active_workspace(), path));
        state
            .writer()
            .unwrap()
            .set_mode(Mode::ExperimentalServer)
            .unwrap();
        let binary = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("guild-server");
        let launch_server = || {
            Fixture(
                std::process::Command::new(&binary)
                    .arg("--state-dir")
                    .arg(state.path())
                    .env("GLD104_CURRENT", "server")
                    .env("GLD104_REMOVED", "server-only")
                    .spawn()
                    .unwrap(),
            )
        };
        let mut server = launch_server();
        let socket = SocketPath::new(&state, Path::new("/tmp")).unwrap();
        until(|| socket.connect(Duration::from_millis(10)).ok());
        let root = cx.update(|cx| {
            DesktopStartup::qualify(state.path()).unwrap().install(cx);
            cx.new(|cx| crate::Root::from_state(Settings::default(), desk.clone(), cx))
        });
        until(|| {
            cx.update(|cx| matches!(connection(cx), Some(Connection::Running { .. })).then_some(()))
        });
        root.update(cx, |root, cx| {
            root.select_project(projects[0], cx);
            root.reveal_tool(Tool::Terminal, cx);
            root.poll_runs(cx);
            root.ensure_panel_terminals(cx);
            assert!(
                root.active_panel_terminal().is_none(),
                "rendering a saved visible dock must not start a shell"
            );
            root.hide_dock(root.docks().dock_of(Tool::Terminal), cx);
        });
        let mut shell_targets = Vec::new();
        for (index, project) in projects.into_iter().enumerate() {
            let view = root.update(cx, |root, cx| {
                root.select_project(project, cx);
                if index == 0 {
                    root.show_tool(Tool::Terminal, cx);
                } else {
                    root.reveal_tool(Tool::Terminal, cx);
                    root.new_panel_terminal(cx);
                }
                let view = root.active_panel_terminal().expect("dock shell was not routed to the server");
                let path = root.desk.project(project).unwrap().path.clone();
                root.start_invocation(project, crate::run::tabs::Invocation {
                    cwd: path,
                    line: "printf '%s:%s' \"$GLD104_CURRENT\" \"${GLD104_REMOVED-unset}\" > run-env; printf x >> starts; while [ ! -f release ]; do /bin/sleep .02; done; printf '%s\\n' \"${PWD##*/}\"; exit 37".into(),
                    task: Some(crate::run::source::Identity {
                        source: "justfile".into(), runner: crate::run::source::Runner::Just, name: "same".into(),
                    }),
                }, cx);
                assert!(root.active_run().is_some(), "Run was not routed to the server");
                view
            });
            let target = until(|| {
                view.read_with(cx, |view, _| {
                    let remote = view.server_view()?;
                    remote.snapshot().live.then(|| remote.panel().unwrap().0)
                })
            });
            assert!(view.read_with(cx, |view, _| {
                view.server_view()
                    .unwrap()
                    .send(b"printf y >> shell-input; printf '%s:%s' \"$GLD104_CURRENT\" \"${GLD104_REMOVED-unset}\" > shell-env\n")
            }));
            shell_targets.push(target);
        }
        for path in &paths {
            until(|| {
                (std::fs::read(path.join("starts")).ok()? == b"x"
                    && std::fs::read(path.join("shell-input")).ok()? == b"y")
                    .then_some(())
            });
        }
        for path in &paths {
            for file in ["run-env", "shell-env"] {
                let observed = until(|| {
                    std::fs::read_to_string(path.join(file))
                        .ok()
                        .filter(|line| !line.is_empty())
                });
                assert_eq!(
                    observed, "desktop:unset",
                    "new launch inherited the server's environment: {file}"
                );
            }
        }
        use guild_session::server::client::PanelStatus;
        let active_runs = until(|| {
            root.update(cx, |root, cx| {
                root.poll_runs(cx);
                let running = |project| {
                    let remote = root
                        .runs
                        .get(&project)?
                        .active()?
                        .value
                        .view
                        .as_ref()?
                        .read(cx)
                        .server_view()?;
                    let (target, phase) = remote.panel()?;
                    (phase == panels::Phase::Ready(PanelStatus::Running)).then_some(target)
                };
                Some([running(projects[0])?, running(projects[1])?])
            })
        });
        root.update(cx, |root, cx| {
            root.select_project(projects[0], cx);
            root.hide_dock(root.docks().dock_of(Tool::Terminal), cx);
            panels::LOSE_NEXT_LAUNCH_REPLY.set(true);
            root.rerun(cx);
            root.rerun(cx);
        });
        let replacement = until(|| {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            root.update(cx, |root, cx| {
                root.poll_runs(cx);
                let remote = root.active_run()?.view.as_ref()?.read(cx).server_view()?;
                let (target, phase) = remote.panel()?;
                if target == active_runs[0]
                    || phase != panels::Phase::Ready(PanelStatus::Running)
                    || !remote.snapshot().live
                {
                    return None;
                }
                let unchanged = root
                    .runs
                    .get(&projects[1])?
                    .active()?
                    .value
                    .view
                    .as_ref()?
                    .read(cx)
                    .server_view()?
                    .panel()?;
                assert_eq!(
                    unchanged,
                    (active_runs[1], panels::Phase::Ready(PanelStatus::Running))
                );
                assert_eq!(target.boot, active_runs[0].boot);
                assert_eq!(target.terminal.session, active_runs[0].terminal.session);
                Some(target)
            })
        });
        assert!(!panels::LOSE_NEXT_LAUNCH_REPLY.get());
        let run_targets = [replacement, active_runs[1]];
        for (path, starts) in paths.iter().zip([b"xx".as_slice(), b"x"]) {
            until(|| (std::fs::read(path.join("starts")).ok()? == starts).then_some(()));
        }
        root.update(cx, |root, cx| root.stop_every_process(cx));
        drop(root);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        guild_session::store::flush();
        for path in &paths {
            std::fs::write(path.join("release"), []).unwrap();
        }
        let startup = until(|| DesktopStartup::qualify(state.path()).ok());
        let root = cx.update(|cx| {
            startup.install(cx);
            cx.new(|cx| crate::Root::from_state(Settings::default(), desk.clone(), cx))
        });
        until(|| {
            cx.update(|cx| matches!(connection(cx), Some(Connection::Running { .. })).then_some(()))
        });
        root.update(cx, |root, cx| {
            let (saturated, _receiver) = mpsc::sync_channel(0);
            let requests = |cx: &mut gpui::App, queue| {
                std::mem::replace(
                    &mut cx.global_mut::<Backend>().worker.as_mut().unwrap().requests,
                    queue,
                )
            };
            let original = requests(cx, saturated);
            root.poll_runs(cx);
            requests(cx, original);
            assert!(
                !panels::restored(cx),
                "a full queue must not consume saved panel views"
            );
        });
        for (((project, text), target), run_target) in projects
            .into_iter()
            .zip(["first", "second"])
            .zip(shell_targets.iter().copied())
            .zip(run_targets)
        {
            until(|| {
                root.update(cx, |root, cx| {
                    root.poll_runs(cx);
                    let shell = root
                        .panel_terminals
                        .get(&project)?
                        .active()?
                        .value
                        .read(cx)
                        .server_view()?;
                    assert_eq!(
                        shell.panel()?.0,
                        target,
                        "restore must use the same shell generation"
                    );
                    if !shell.snapshot().live {
                        return None;
                    }
                    let run = &root.runs.get(&project)?.active()?.value;
                    let remote = run.view.as_ref()?.read(cx).server_view()?;
                    assert_eq!(
                        remote.panel()?.0,
                        run_target,
                        "restore must not replace a Run generation"
                    );
                    let screen = remote.snapshot().screen?;
                    assert!(
                        run.taken().is_none(),
                        "a reattached Run must not measure from the new window"
                    );
                    (run.state == crate::run::State::Finished { code: 37 }
                        && screen
                            .rows
                            .iter()
                            .any(|row| row.plain_text().trim() == text))
                    .then_some(())
                })
            });
        }
        for (path, starts) in paths.iter().zip([b"xx".as_slice(), b"x"]) {
            assert_eq!(std::fs::read(path.join("starts")).unwrap(), starts);
            assert_eq!(std::fs::read(path.join("shell-input")).unwrap(), b"y");
        }
        let project = projects[1];
        let shell_view = root.update(cx, |root, cx| {
            let entry = root.panel_terminals[&project].active().unwrap();
            let (id, view) = (entry.id, entry.value.clone());
            EXPIRE_NEXT_CLOSE.set(true);
            root.close_panel_terminal(project, id, cx);
            assert!(!EXPIRE_NEXT_CLOSE.get());
            view
        });
        until(|| {
            shell_view.read_with(cx, |view, _| {
                let remote = view.server_view().unwrap();
                (!remote.close_pending() && remote.snapshot().live).then_some(())
            })
        });
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            assert_eq!(
                root.panel_terminals[&project]
                    .active()
                    .map(|entry| &entry.value),
                Some(&shell_view),
                "unconfirmed Close must retain the exact live terminal"
            );
            assert!(
                shell_view
                    .read(cx)
                    .server_view()
                    .unwrap()
                    .send(b"printf z >> after-timeout\n")
            );
        });
        until(|| (std::fs::read(paths[1].join("after-timeout")).ok()? == b"z").then_some(()));
        drop(shell_view);
        root.update(cx, |root, cx| root.stop_every_process(cx));
        drop(root);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        guild_session::store::flush();
        let mut workspace_desk = desk.clone();
        let extra_workspace = workspace_desk
            .add_workspace("Second fixture", None)
            .unwrap();
        assert!(workspace_desk.move_projects(desk.active_workspace(), extra_workspace, &[project]));
        let startup = until(|| DesktopStartup::qualify(state.path()).ok());
        let root = cx.update(|cx| {
            startup.install(cx);
            cx.new(|cx| crate::Root::from_state(Settings::default(), workspace_desk, cx))
        });
        until(|| {
            cx.update(|cx| matches!(connection(cx), Some(Connection::Running { .. })).then_some(()))
        });
        root.update(cx, |root, cx| {
            assert!(!panels::restored(cx));
            root.delete_workspace_now(extra_workspace, cx);
            assert!(
                root.desk.holders(project).contains(&extra_workspace),
                "workspace deletion must retain the project until terminal close is confirmed"
            );
        });
        until(|| {
            cx.run_until_parked();
            root.read_with(cx, |root, _| {
                (root.desk.workspace(extra_workspace).is_none()
                    && root.desk.project(project).is_none())
                .then_some(())
            })
        });
        root.update(cx, |root, cx| root.stop_every_process(cx));
        drop(root);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        let writer = until(|| state.writer().ok());
        let endpoint = Endpoint::local(&state, "fixture").unwrap();
        let mut client = until(|| {
            Client::connect(
                &socket,
                &endpoint.identity,
                writer.generation(),
                Stop::new().unwrap(),
            )
            .ok()
        });
        let inventory = client.inventory().unwrap();
        for target in [shell_targets[1], run_targets[1]] {
            assert!(
                !inventory
                    .sessions
                    .iter()
                    .any(|entry| entry.terminal == target.terminal),
                "closing the project before the first poll must retire its saved generations"
            );
        }
        assert!(
            inventory
                .sessions
                .iter()
                .any(|entry| entry.terminal == shell_targets[0].terminal && entry.running)
        );
        let work = client.work().unwrap();
        client
            .guarded_stop(work.boot, work.inventory_revision)
            .unwrap();
        assert!(until(|| server.0.try_wait().unwrap()).success());
        drop((client, writer));
        guild_session::store::flush();
        let mut server = launch_server();
        until(|| socket.connect(Duration::from_millis(10)).ok());
        let root = cx.update(|cx| {
            DesktopStartup::qualify(state.path()).unwrap().install(cx);
            cx.new(|cx| crate::Root::from_state(Settings::default(), desk, cx))
        });
        until(|| {
            cx.update(|cx| {
                matches!(connection(cx), Some(Connection::Running { boot }) if boot != work.boot)
                    .then_some(())
            })
        });
        root.update(cx, |root, cx| {
            root.select_project(projects[0], cx);
            root.reveal_tool(Tool::Terminal, cx);
            root.rerun(cx);
            assert_eq!(
                root.runs.get(&projects[0]).unwrap().entries().len(),
                1,
                "Rerun before the first poll must not duplicate a restored editor task"
            );
            root.ensure_panel_terminals(cx);
            assert!(
                root.active_panel_terminal().is_none(),
                "restoring an old boot must not launch a new shell"
            );
        });
        root.update(cx, |root, cx| {
            let selected_target = |root: &crate::Root, cx: &gpui::App| {
                root.active_run()
                    .unwrap()
                    .view
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .server_view()
                    .unwrap()
                    .panel()
                    .unwrap()
                    .0
            };
            assert_eq!(selected_target(root, cx), run_targets[0]);
            root.rerun(cx);
            assert_eq!(
                selected_target(root, cx),
                run_targets[0],
                "Rerun must not lose its stale predecessor and turn into a fresh launch"
            );
            root.stop_every_process(cx);
        });
        drop(root);
        cx.update(|cx| drop(cx.remove_global::<Backend>()));
        let writer = until(|| state.writer().ok());
        let mut client = until(|| {
            Client::connect(
                &socket,
                &endpoint.identity,
                writer.generation(),
                Stop::new().unwrap(),
            )
            .ok()
        });
        assert!(
            client.inventory().unwrap().sessions.is_empty(),
            "stale targets must not start a shell or Run on a replacement boot"
        );
        let work = client.work().unwrap();
        client
            .guarded_stop(work.boot, work.inventory_revision)
            .unwrap();
        assert!(until(|| server.0.try_wait().unwrap()).success());
    }

    #[gpui::test]
    fn standalone_retires_after_live_and_previously_closed_ptys(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(dir.path()).unwrap();
        let (live, stopped, pids, finish) = cx.update(|cx| {
            DesktopStartup::qualify(dir.path()).unwrap().install(cx);
            let look = || Look::of(&Default::default(), Default::default());
            let command = || {
                let mut command = CommandBuilder::new("/bin/sleep");
                command.arg("30");
                command
            };
            let closed = view::open_command(command(), dir.path(), look(), None, cx).unwrap();
            let live = view::open_command(command(), dir.path(), look(), None, cx).unwrap();
            let stopped = view::open_job(command(), dir.path(), look(), cx).unwrap();
            let pids = [&closed, &live, &stopped].map(|view| view.read(cx).process_id().unwrap());
            drop(closed);
            (live, stopped, pids, drain_backend(cx).unwrap())
        });
        assert!(finish(), "all three PTYs must be confirmed gone");
        for pid in pids {
            assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
            assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        }
        state.runtime().unwrap().retire().unwrap();
        cx.update(|cx| {
            assert!(require_embedded(cx).is_err());
            drop((live, stopped));
        });
    }

    #[gpui::test]
    fn dropping_runtime_without_cleanup_proof_fences_next_writer(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        drop(DesktopStartup::qualify(dir.path()).unwrap());
        let state = StateDirectory::open(dir.path()).unwrap();
        assert!(matches!(state.runtime(), Err(LeaseError::Unverified)));
        cx.update(|cx| {
            DesktopStartup::qualify(dir.path()).unwrap().install(cx);
            assert!(require_embedded(cx).is_err());
            let writer = &cx.global::<Backend>().startup.writer;
            writer.set_mode(Mode::Standalone).unwrap();
        });
    }

    #[gpui::test]
    fn a_live_runtime_fences_standalone_shells_and_jobs(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(dir.path()).unwrap();
        let runtime = state.runtime().unwrap();
        let startup = DesktopStartup::qualify(dir.path()).unwrap();
        assert_eq!(startup.writer.mode().unwrap(), Mode::Standalone);
        cx.update(|cx| {
            startup.install(cx);
            let look = || Look::of(&Default::default(), Default::default());
            let command = || {
                let mut command = CommandBuilder::new("/bin/sh");
                command.args(["-c", "exit 0"]);
                command
            };
            assert!(view::open_command(command(), dir.path(), look(), None, cx).is_err());
            assert!(view::open_job(command(), dir.path(), look(), cx).is_err());
            let backend = cx.global::<Backend>();
            assert!(
                backend
                    .startup
                    .writer
                    .set_mode(Mode::ExperimentalServer)
                    .is_ok()
            );
            assert!(backend.startup.writer.set_mode(Mode::Standalone).is_ok());
        });
        runtime.retire().unwrap();
    }
}
