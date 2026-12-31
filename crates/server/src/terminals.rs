use crate::{
    Failure, StartupBoundary,
    managed_input::{CodexRuntime, LiveOwner, NOT_READY, RolloutReads},
    recovery::{self, Stopped},
};
use guild_session::server::{
    client::WorkState,
    commands::{Origin, ROUTE, Record, Route},
    handshake::Endpoint,
};
use guild_session::{
    server::{
        client::{
            AgentInput, AgentReconnect, AgentSnapshot, AgentStatus, Command, Display, ManagedAgent,
            PanelKind, PanelLaunch, PanelStatus, TerminalId,
        },
        rpc,
    },
    status::{Board, Reported},
    transport::WriteGrant,
};
use guild_terminal::terminal::{
    emulator::{
        CleanupReceipt, Emulator, GridSize, InputClock, InputDelivery, Launch, TerminalEvent,
    },
    pi_delivery,
    pi_managed::{BindingAuthority, ManagedPi, PiLaunch, PiSource, prepare_extension},
    pi_status::{Tracker, Witness},
    reply,
};
use portable_pty::CommandBuilder;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_TERMINALS: usize = 32;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(4);
const PI_GRANT_TIMEOUT: Duration = Duration::from_secs(4);

pub(super) struct PiInput {
    pub target: pi_delivery::Target,
    pub pid: u32,
    pub restored_leaf: Option<Option<String>>,
    authority: std::sync::Weak<BindingAuthority>,
    cwd: PathBuf,
    clock: InputClock,
    epoch: u64,
}

impl PiInput {
    pub fn current(&self) -> bool {
        let binding = &self.target.binding;
        let progress = self.clock.progress();
        progress.pending == 0
            && progress.epoch == self.epoch
            && Uuid::parse_str(&binding.session_id).is_ok_and(|id| {
                self.authority.upgrade().is_some_and(|owner| {
                    owner.permits(
                        self.pid,
                        binding.generation,
                        id,
                        &binding.session_file,
                        &self.cwd,
                    )
                })
            })
    }
}

struct PiRuntime {
    tracker: Tracker,
    _adapter: Option<tempfile::TempDir>,
    restored_leaf: Option<Option<String>>,
    authority: Option<Arc<BindingAuthority>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl PiRuntime {
    fn start(
        emulator: &Emulator,
        managed: ManagedPi,
        launch: PiLaunch,
        tracker: Tracker,
        session: guild_session::SessionId,
        adapter: Option<tempfile::TempDir>,
    ) -> Result<Self, Failure> {
        let unavailable = (rpc::ADMISSION_REFUSED, "Pi ownership could not start");
        let pid = emulator.process_id().ok_or(unavailable)?;
        let (authority, stop) = BindingAuthority::new().map_err(|_| unavailable)?;
        let owner = Arc::downgrade(&authority);
        let restored_leaf = matches!(
            launch.conversation(),
            guild_session::Conversation::Resume(_)
        )
        .then(|| launch.leaf.clone());
        let worker = std::thread::Builder::new()
            .name("guild-server-pi-binding".into())
            .spawn(move || {
                let _ = launch.run(managed, session, pid, owner, stop, PI_GRANT_TIMEOUT, |_| {});
            })
            .map_err(|_| unavailable)?;
        Ok(Self {
            tracker,
            _adapter: adapter,
            restored_leaf,
            authority: Some(authority),
            worker: Some(worker),
        })
    }
}

impl Drop for PiRuntime {
    fn drop(&mut self) {
        drop(self.authority.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(crate) fn valid_display(display: &Display) -> bool {
    (display.colours.is_empty() || display.colours.len() == 259)
        && display
            .cell_pixels
            .is_none_or(|size| size.into_iter().all(|n| (1..=120).contains(&n)))
}

pub(crate) fn validate(command: &Command) -> Result<(), Failure> {
    validate_command(command, false)
}

fn validate_command(command: &Command, panel_run: bool) -> Result<(), Failure> {
    const RUN_LINE_BYTES: usize = 64 * 1024;
    let run_line = if panel_run {
        match command.args.as_slice() {
            [flag, _] if flag == "-c" => Some(1),
            [login, flag, _] if login == "-l" && flag == "-c" => Some(2),
            _ => None,
        }
    } else {
        None
    };
    if run_line.is_some_and(|index| command.args[index].len() > RUN_LINE_BYTES) {
        return Err((
            -32602,
            "Run command exceeds the server limit of 65536 bytes",
        ));
    }
    if command.name.is_empty()
        || command.name.len() > 128
        || command.name.chars().any(char::is_control)
        || !absolute_path(&command.cwd)
        || !absolute_path(&command.program)
        || command.path.as_ref().is_some_and(|path| {
            path.len() > 8192
                || path.chars().any(char::is_control)
                || std::env::split_paths(path).any(|part| !part.is_absolute())
        })
        || command.args.len() > 64
        || command
            .args
            .iter()
            .enumerate()
            .any(|(index, arg)| (Some(index) != run_line && arg.len() > 8192) || arg.contains('\0'))
        || !valid_geometry(command.geometry)
        || !valid_display(&command.display)
    {
        return Err((-32602, "invalid terminal command"));
    }
    Ok(())
}

pub(crate) fn valid_geometry([cols, rows]: [u16; 2]) -> bool {
    (2..=512).contains(&cols) && (1..=256).contains(&rows)
}

fn absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|path| path.len() <= 4096 && !path.contains('\0'))
}

pub(crate) struct Terminal {
    pub id: TerminalId,
    pub launch: Option<Route>,
    pub record: Option<Record>,
    pub worktree: Option<PathBuf>,
    pub emulator: Emulator,
    pub name: String,
    pub agent: Option<Agent>,
    job_cleanup: Option<CleanupReceipt>,
    panel: Option<Panel>,
    pub exited: bool,
    agent_exit: Option<portable_pty::ExitStatus>,
    released_quiescent: bool,
    pub view: Option<crate::viewing::View>,
    pub display: Display,
    managed_write: Option<Arc<WriteGrant>>,
    waiting: Vec<reply::Reply>,
    closing: Option<Closing>,
}

pub(crate) struct Agent {
    pub identity: ManagedAgent,
    pub bound: bool,
    pub(super) hook_nonce: Uuid,
    pub(super) network_failure: bool,
    options: guild_session::server::client::ManagedOptions,
    cwd: PathBuf,
    codex: Option<CodexRuntime>,
    pub codex_startup: Option<StartupBoundary>,
    starts: u64,
    turns: u64,
    completion: u64,
    seen: u64,
    notified: u64,
    lost_reports: u64,
    input: InputClock,
    published_input: AgentInput,
    pi: Option<PiRuntime>,
    _claude_settings: Option<tempfile::NamedTempFile>,
}

impl Agent {
    fn report(&mut self, board: &mut Board, id: TerminalId, record: Option<Reported>) -> bool {
        let outcome = board.report(id.session, record);
        if outcome.began {
            self.starts += 1;
        }
        if outcome.ended {
            self.turns += 1;
        }
        if outcome.changed && record == Some(Reported::Done) {
            self.completion += 1;
        }
        outcome.changed
    }
}

struct Closing {
    receipt: Option<Receiver<bool>>,
    deadline: Instant,
    unverified: bool,
}

enum Panel {
    Shell,
    Run {
        cleanup: CleanupReceipt,
        stopping: bool,
    },
}

impl Terminal {
    pub(super) fn is_panel(&self) -> bool {
        self.panel.is_some()
    }

    fn run_cleanup(&self) -> Option<&CleanupReceipt> {
        match &self.panel {
            Some(Panel::Run { cleanup, .. }) => Some(cleanup),
            _ => None,
        }
    }

    fn panel_status(&mut self) -> Result<PanelStatus, Failure> {
        match self.panel.as_ref() {
            Some(Panel::Shell) => Ok(match self.emulator.exit_status() {
                Some(status) => PanelStatus::Finished {
                    code: status.exit_code(),
                },
                None => PanelStatus::Running,
            }),
            Some(Panel::Run { cleanup, stopping }) => Ok(match self.emulator.job_completion() {
                Some(Ok(status)) if cleanup.settled() == Some(true) => {
                    if *stopping {
                        PanelStatus::Stopped
                    } else {
                        PanelStatus::Finished {
                            code: status.exit_code(),
                        }
                    }
                }
                Some(Err(_)) => PanelStatus::Unverified,
                _ => PanelStatus::Running,
            }),
            None => Err((rpc::TERMINAL_NOT_FOUND, "panel terminal is not available")),
        }
    }

    pub(crate) fn known_binding(&self) -> bool {
        self.agent.as_ref().is_some_and(|agent| {
            agent.bound
                || ((self.exited || self.is_closing())
                    && agent.pi.is_some()
                    && agent.identity.conversation.is_some())
        })
    }
    pub(crate) fn send_input(&mut self, bytes: &[u8], grant: Arc<WriteGrant>) -> bool {
        if let Some(active) = &self.managed_write {
            active.revoke();
        }
        !self.exited
            && self.emulator.send_client_input(
                bytes,
                grant,
                self.agent.as_ref().map(|agent| &agent.input),
            )
    }

    pub(super) fn agent_exit_code(&self) -> Option<u32> {
        self.agent_exit.as_ref().map(|exit| exit.exit_code())
    }

    fn stopped_generation(&self, failed: bool) -> Result<Stopped, Failure> {
        let agent = self.agent.as_ref().ok_or(recovery::UNPROVEN)?;
        if self.is_closing()
            || self.agent_exit.is_none()
            || failed && !self.agent_exit_code().is_some_and(|code| code != 0)
        {
            return Err(recovery::UNPROVEN);
        }
        let leader = if self.released_quiescent {
            None
        } else {
            Some(self.emulator.recovery_leader().ok_or(recovery::UNPROVEN)?)
        };
        Ok(Stopped {
            cwd: agent.cwd.clone(),
            leader,
            prefix: agent.options.prefix.clone(),
            resume_required: agent.identity.resume,
        })
    }

    pub(crate) fn live_owner(
        &self,
        target: &AgentReconnect,
        epoch: u64,
    ) -> Result<LiveOwner, Failure> {
        let agent = self
            .agent
            .as_ref()
            .filter(|agent| agent.bound && matches_agent(&agent.identity, target))
            .ok_or(NOT_READY)?;
        let progress = agent.input.progress();
        let runtime = agent.codex.as_ref().ok_or(NOT_READY)?;
        let (turn, rollout_end) = runtime
            .completion(self.id.session, progress)
            .ok_or(NOT_READY)?;
        if self.exited
            || progress.epoch != epoch
            || self.managed_write.is_some()
            || agent.lost_reports != 0
            || !matches!(
                self.emulator
                    .status_root()
                    .and_then(|report| report.reported()),
                Some(Reported::Idle | Reported::Done)
            )
            || self.emulator.input_delivery_failed()
        {
            return Err(NOT_READY);
        }
        Ok(LiveOwner {
            rollout: runtime.rollout.clone(),
            revision: runtime.revision,
            turn: turn.to_owned(),
            rollout_end,
            conversation: runtime.conversation,
            leader: self.emulator.process_id().ok_or(NOT_READY)?,
            foreground: self
                .emulator
                .foreground_process()
                .filter(|pid| *pid > 0)
                .ok_or(NOT_READY)?,
        })
    }

    pub(super) fn reserve_pi_input(
        &mut self,
        target: &AgentReconnect,
        epoch: u64,
        ordinary: bool,
        restored: bool,
        grant: Arc<WriteGrant>,
    ) -> Result<PiInput, Failure> {
        let agent = self
            .agent
            .as_ref()
            .filter(|agent| {
                agent.bound && matches_agent(&agent.identity, target) && agent.lost_reports == 0
            })
            .ok_or(NOT_READY)?;
        let record = self.record.filter(|record| record.task).ok_or(NOT_READY)?;
        let pi = agent.pi.as_ref().ok_or(NOT_READY)?;
        if self.exited
            || self.managed_write.is_some()
            || !matches!(
                pi.tracker.status(),
                "done" | "idle" | "failed" | "cancelled"
            )
            || ordinary && pi.tracker.status() == "idle" && !(record.had_turn || agent.turns > 0)
        {
            return Err(NOT_READY);
        }
        let restored_leaf = if restored {
            if epoch != 0 || agent.turns != 0 || pi.tracker.status() != "idle" {
                return Err(NOT_READY);
            }
            Some(pi.restored_leaf.clone().ok_or(NOT_READY)?)
        } else {
            None
        };
        let authority = pi.authority.as_ref().ok_or(NOT_READY)?;
        let runtime = agent.hook_nonce.to_string();
        let identity = pi
            .tracker
            .usage_binding(&runtime, authority)
            .ok_or(NOT_READY)?
            .identity;
        let input = PiInput {
            target: pi
                .tracker
                .delivery_target(&runtime, &target.conversation, &identity.file)
                .ok_or(NOT_READY)?,
            pid: self.emulator.process_id().ok_or(NOT_READY)?,
            restored_leaf,
            authority: Arc::downgrade(authority),
            cwd: agent.cwd.clone(),
            clock: agent.input.clone(),
            epoch,
        };
        if !input.current() {
            return Err(NOT_READY);
        }
        self.managed_write = Some(grant);
        Ok(input)
    }

    pub(super) fn settle_pi_input(
        &mut self,
        target: &pi_delivery::Target,
        outcome: pi_delivery::Outcome,
    ) -> bool {
        self.managed_write = None;
        let Some(pi) = self.agent.as_mut().and_then(|agent| agent.pi.as_mut()) else {
            return false;
        };
        let previous = pi.tracker.status();
        match outcome {
            pi_delivery::Outcome::Started => pi.tracker.confirm_delivery_start(target),
            pi_delivery::Outcome::Uncertain { .. } => {
                let binding = &target.binding;
                if pi
                    .tracker
                    .delivery_target(&binding.runtime, &binding.session_id, &binding.session_file)
                    .is_some_and(|current| {
                        current.binding == *binding && current.turn == target.turn
                    })
                {
                    pi.tracker.discontinuity();
                }
            }
            _ => {}
        }
        pi.tracker.status() != previous
    }

    pub(super) fn wrapped_reader(&self, target: &AgentReconnect, epoch: u64) -> Option<(u32, i32)> {
        let agent = self
            .agent
            .as_ref()
            .filter(|agent| agent.pi.is_none() && !agent.options.prefix.is_empty())?;
        self.task_reader(agent, target, epoch).ok()
    }

    fn task_reader(
        &self,
        agent: &Agent,
        target: &AgentReconnect,
        epoch: u64,
    ) -> Result<(u32, i32), Failure> {
        if !(agent.bound && matches_agent(&agent.identity, target) && agent.pi.is_none()) {
            return Err(NOT_READY);
        }
        let record = self.record.filter(|r| r.task).ok_or(NOT_READY)?;
        let status = self.emulator.status_root().and_then(|r| r.reported());
        let progress = agent.input.progress();
        if self.exited
            || self.managed_write.is_some()
            || agent.lost_reports != 0
            || progress.epoch != epoch
            || progress.pending != 0
            || !(status == Some(Reported::Done)
                || status == Some(Reported::Idle) && (record.had_turn || agent.turns > 0))
        {
            return Err(NOT_READY);
        }
        let leader = self.emulator.process_id().ok_or(NOT_READY)?;
        let foreground = self
            .emulator
            .foreground_process()
            .filter(|pid| *pid > 0)
            .ok_or(NOT_READY)?;
        Ok((leader, foreground))
    }

    pub(super) fn write_task(
        &mut self,
        target: &AgentReconnect,
        prompt: &str,
        epoch: u64,
        grant: Arc<WriteGrant>,
        reader: Option<guild_terminal::terminal::continuation::ForegroundReader>,
    ) -> Result<(Receiver<InputDelivery>, u64), Failure> {
        let agent = self.agent.as_ref().ok_or(NOT_READY)?;
        let owner = self.task_reader(agent, target, epoch)?;
        if !agent.options.prefix.is_empty()
            && reader.as_ref().is_none_or(|reader| reader.owner() != owner)
        {
            return Err((
                rpc::ADMISSION_REFUSED,
                "automatic send cannot verify the foreground reader of this wrapped runtime; type in its tab",
            ));
        }
        let rx = self
            .emulator
            .send_managed_prompt(prompt, grant.clone(), &agent.input, epoch, owner, reader)
            .ok_or(NOT_READY)?;
        self.managed_write = Some(grant);
        Ok((rx, agent.starts))
    }

    pub(super) fn task_began(&self, starts: u64, epoch: u64) -> bool {
        self.agent.as_ref().is_some_and(|a| {
            a.starts > starts && epoch.checked_add(1) == Some(a.input.progress().epoch)
        })
    }

    pub(crate) fn write_managed(
        &mut self,
        prompt: &str,
        epoch: u64,
        owner: &LiveOwner,
        boundary: StartupBoundary,
        grant: Arc<WriteGrant>,
    ) -> Result<Receiver<InputDelivery>, Failure> {
        let agent = self.agent.as_mut().ok_or(NOT_READY)?;
        let runtime = agent.codex.as_mut().ok_or(NOT_READY)?;
        let received = self
            .emulator
            .send_managed_prompt(
                prompt,
                grant.clone(),
                &agent.input,
                epoch,
                (owner.leader, owner.foreground),
                None,
            )
            .ok_or(NOT_READY)?;
        runtime.submitted(epoch + 1, boundary);
        self.managed_write = Some(grant);
        Ok(received)
    }

    pub(crate) fn settle_managed(&mut self, outcome: InputDelivery) {
        self.managed_write = None;
        if outcome != InputDelivery::Written
            && let Some(runtime) = self.agent.as_mut().and_then(|agent| agent.codex.as_mut())
        {
            runtime.invalidate();
        }
    }

    pub(crate) fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    pub(crate) fn cleanup_unverified(&self) -> bool {
        self.closing.as_ref().is_some_and(|close| close.unverified)
    }

    fn drain_events(&mut self) -> bool {
        self.emulator.flush_stale_sync();
        let mut exited = false;
        for _ in 0..256 {
            match self.emulator.next_event() {
                Some(TerminalEvent::Reply(query)) => self.answer(query),
                Some(TerminalEvent::SchemeChanged { foreground, light }) => {
                    self.emulator.send_scheme_change(foreground, light);
                }
                Some(TerminalEvent::Exited) if self.run_cleanup().is_some() => {}
                Some(TerminalEvent::Exited) => {
                    if let Some(grant) = &self.managed_write {
                        grant.revoke();
                    }
                    self.exited = true;
                    if let Some(agent) = &mut self.agent {
                        agent.codex = None;
                    }
                    exited = true;
                }
                Some(_) => {}
                None => break,
            }
        }
        exited
    }

    fn answer(&mut self, query: reply::Reply) {
        // A palette probe can ask for all 16 ANSI colours plus foreground and
        // background. Jobs without a view must still get independent replies.
        const PROBE_WAITING: usize = 32;
        let limit = if matches!(query, reply::Reply::Size(_)) {
            reply::SIZES_WAITING
        } else {
            PROBE_WAITING
        };
        if let Some(answer) =
            self.emulator
                .answer_query(&query, self.display.cell_pixels, &self.display.colours)
        {
            self.emulator.send(answer.as_bytes());
        } else if self.waiting.len() < limit {
            self.waiting.push(query);
        }
    }

    pub(crate) fn resize(&mut self, geometry: [u16; 2], display: Option<Display>) {
        let size = GridSize::new(geometry[0].into(), geometry[1].into());
        if self.emulator.size() != size {
            self.view = None;
            self.emulator.resize(size);
        }
        if let Some(mut display) = display {
            if display.colours.is_empty() {
                display.colours = std::mem::take(&mut self.display.colours);
            } else if let Some(&previous) = self.display.colours.get(257) {
                let light = reply::light_background(display.colours[257]);
                if !self.exited && light != reply::light_background(previous) {
                    self.emulator.colour_scheme_changed(light);
                }
            }
            self.display = display;
            for query in std::mem::take(&mut self.waiting) {
                self.answer(query);
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Terminals {
    pub entries: Vec<Terminal>,
    pub revision: u64,
    pub(super) agent_revision: u64,
    pub(super) board: Board,
    rollout_reads: RolloutReads,
    retired: std::collections::VecDeque<Retired>,
    closed: std::collections::VecDeque<TerminalId>,
    staged: Option<Staged>,
    failed_starts: Vec<CleanupReceipt>,
    unverified_start: bool,
}

struct Staged {
    terminal: Terminal,
    predecessor: Option<(TerminalId, Stopped)>,
    gate: guild_terminal::terminal::launch_prefix::Gate,
    cleanup: CleanupReceipt,
}

pub(super) const WRAPPER_REFUSED: Failure = (
    rpc::ADMISSION_REFUSED,
    "launch prefix could not be qualified in its terminal",
);

struct Retired {
    terminal: TerminalId,
    identity: ManagedAgent,
    cwd: PathBuf,
    prefix: String,
}

fn matches_agent(identity: &ManagedAgent, target: &AgentReconnect) -> bool {
    identity.workspace == target.workspace
        && identity.harness == target.harness
        && identity.conversation.as_deref() == Some(target.conversation.as_str())
}

pub(super) fn managed_shell() -> String {
    std::env::var("SHELL")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/bin/sh".into())
}

pub(super) fn launch_path(path: Option<&str>) -> Result<std::ffi::OsString, Failure> {
    let path = path
        .map(std::ffi::OsString::from)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let exe =
        std::env::current_exe().map_err(|_| (rpc::ADMISSION_REFUSED, "server path unavailable"))?;
    let directory = exe
        .parent()
        .ok_or((rpc::ADMISSION_REFUSED, "server path unavailable"))?;
    std::env::join_paths(
        std::iter::once(directory.to_owned())
            .chain(std::env::split_paths(&path).filter(|part| part != directory)),
    )
    .map_err(|_| (rpc::ADMISSION_REFUSED, "invalid CLI path"))
}

pub(super) fn launch_network(
    command: &Command,
    options: Option<&guild_session::server::client::ManagedOptions>,
) -> Result<guild_session::network::Environment, Failure> {
    if options.is_some_and(|options| options.direct) {
        if command.proxy.is_some() {
            return Err((
                rpc::ADMISSION_REFUSED,
                "conflicting terminal proxy policies",
            ));
        }
        return Ok(guild_session::network::direct_environment());
    }
    command
        .proxy
        .as_ref()
        .map(|proxy| proxy.environment())
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| (rpc::ADMISSION_REFUSED, "invalid terminal proxy policy"))
}

pub(crate) struct ClaudeSettings {
    argument: std::ops::Range<usize>,
    file: tempfile::NamedTempFile,
}

impl ClaudeSettings {
    pub(super) fn prepare(args: &[String], cwd: &Path, hooks: &Path) -> Result<Self, Failure> {
        use serde_json::{Map, Value};
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt as _;

        const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
        const INVALID: Failure = (
            rpc::ADMISSION_REFUSED,
            "Claude settings could not be combined with the required Guild hooks",
        );
        let read = |path: &Path| -> Result<Map<String, Value>, Failure> {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| INVALID)?;
            if !file.metadata().is_ok_and(|meta| meta.is_file()) {
                return Err(INVALID);
            }
            let mut bytes = Vec::new();
            file.take(MAX_SETTINGS_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| INVALID)?;
            if bytes.len() as u64 > MAX_SETTINGS_BYTES {
                return Err(INVALID);
            }
            serde_json::from_slice(&bytes).map_err(|_| INVALID)
        };
        let mut source = None;
        let mut arguments = args.iter().enumerate();
        while let Some((index, arg)) = arguments.next() {
            if arg == "--" {
                break;
            }
            let (range, value) = if arg == "--settings" {
                let (_, value) = arguments.next().ok_or(INVALID)?;
                (index..index + 2, value.as_str())
            } else if let Some(value) = arg.strip_prefix("--settings=") {
                (index..index + 1, value)
            } else {
                continue;
            };
            if source.is_some() || value.is_empty() || value.starts_with("--") {
                return Err(INVALID);
            }
            source = Some((range, value));
        }
        let (argument, mut settings) = match source {
            Some((range, value)) if value.trim_start().starts_with('{') => {
                (range, serde_json::from_str(value).map_err(|_| INVALID)?)
            }
            Some((range, value)) => (range, read(&cwd.join(value))?),
            None => (0..0, Map::new()),
        };
        if settings
            .get("disableAllHooks")
            .is_some_and(|value| value != &Value::Bool(false))
        {
            return Err(INVALID);
        }
        let mut guild = read(hooks)?;
        let Value::Object(guild_hooks) = guild.remove("hooks").ok_or(INVALID)? else {
            return Err(INVALID);
        };
        for (key, value) in guild {
            settings.entry(key).or_insert(value);
        }
        let hooks = settings
            .entry("hooks")
            .or_insert_with(|| Value::Object(Map::new()));
        let hooks = hooks.as_object_mut().ok_or(INVALID)?;
        for (event, groups) in guild_hooks {
            let Value::Array(groups) = groups else {
                return Err(INVALID);
            };
            let existing = hooks
                .entry(event)
                .or_insert_with(|| Value::Array(Vec::new()));
            existing.as_array_mut().ok_or(INVALID)?.extend(groups);
        }
        let mut file = tempfile::Builder::new()
            .prefix("guild-claude-")
            .suffix(".json")
            .tempfile()
            .map_err(|_| INVALID)?;
        serde_json::to_writer(file.as_file_mut(), &settings).map_err(|_| INVALID)?;
        file.flush().map_err(|_| INVALID)?;
        Ok(Self { argument, file })
    }
}

pub(crate) struct LaunchEnvironment<'a> {
    pub endpoint: &'a Endpoint,
    pub record: Option<Record>,
    pub pi_prompt: Option<&'a str>,
    pub pi_adapter: Option<guild_terminal::terminal::pi_compatible::Prepared>,
    pub claude_settings: Option<ClaudeSettings>,
    pub hook_socket: Option<&'a Path>,
    pub state: &'a Path,
    pub ide_port: Option<u16>,
    pub options: Option<&'a guild_session::server::client::ManagedOptions>,
}

impl Terminals {
    #[cfg(target_os = "macos")]
    pub(super) fn working(&self) -> bool {
        self.entries
            .iter()
            .any(|t| !t.exited && self.work_state(t) == WorkState::Working)
    }

    fn work_state(&self, t: &Terminal) -> WorkState {
        if t.cleanup_unverified()
            || t.run_cleanup()
                .is_some_and(|receipt| receipt.settled() == Some(false))
        {
            WorkState::Unverified
        } else if t.is_closing() || matches!(t.panel, Some(Panel::Run { stopping: true, .. })) {
            WorkState::Closing
        } else if let Some(agent) = &t.agent {
            match self.board.reported(t.id.session) {
                Some(Reported::Working) => WorkState::Working,
                Some(Reported::Blocked(_)) => WorkState::Waiting,
                Some(Reported::Error) => WorkState::Failed,
                Some(Reported::Idle | Reported::Done) => WorkState::Idle,
                None if !agent.bound => WorkState::Starting,
                None => WorkState::Running,
            }
        } else {
            WorkState::Running
        }
    }

    pub(super) fn work(&self) -> Result<Vec<guild_session::server::client::Work>, Failure> {
        use guild_session::server::client::{Work, WorkKind};
        if !self.failed_starts.is_empty() || self.unverified_start {
            return Err((rpc::ADMISSION_REFUSED, "launch cleanup is unverified"));
        }
        Ok(self
            .entries
            .iter()
            .filter(|t| t.job_cleanup.is_none() && (!t.exited || t.is_closing()))
            .map(|t| {
                let state = self.work_state(t);
                Work {
                    id: t.id.generation,
                    session: Some(t.id.session),
                    kind: t
                        .agent
                        .as_ref()
                        .map_or(WorkKind::Shell, |a| WorkKind::Agent(a.identity.harness)),
                    name: t.name.clone(),
                    state,
                }
            })
            .collect())
    }

    fn check_live_capacity(&self, predecessor: Option<TerminalId>) -> Result<(), Failure> {
        let live = self
            .entries
            .iter()
            .filter(|entry| {
                Some(entry.id) != predecessor
                    && (!entry.exited
                        || !entry
                            .job_cleanup
                            .as_ref()
                            .is_some_and(|cleanup| cleanup.settled() == Some(true)))
            })
            .count();
        let reserved = usize::from(self.staged.as_ref().is_some_and(|staged| {
            !self.entries.iter().any(|entry| {
                staged
                    .predecessor
                    .as_ref()
                    .is_some_and(|(id, _)| *id == entry.id)
            })
        }));
        if live + self.failed_starts.len() + reserved >= MAX_TERMINALS {
            return Err((rpc::ADMISSION_REFUSED, "terminal capacity exceeded"));
        }
        Ok(())
    }

    pub(crate) fn stopped(&mut self, target: &AgentReconnect) -> Result<Stopped, Failure> {
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == target.terminal)
        {
            if !entry.known_binding()
                || !entry
                    .agent
                    .as_ref()
                    .is_some_and(|agent| matches_agent(&agent.identity, target))
            {
                return Err(recovery::UNPROVEN);
            }
            return entry.stopped_generation(false);
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.id.session == target.terminal.session)
        {
            return Err(recovery::UNPROVEN);
        }
        self.retired
            .iter()
            .find(|record| {
                record.terminal == target.terminal && matches_agent(&record.identity, target)
            })
            .map(|record| Stopped {
                cwd: record.cwd.clone(),
                leader: None,
                prefix: record.prefix.clone(),
                resume_required: true,
            })
            .ok_or(recovery::UNPROVEN)
    }

    pub(super) fn retry_options(
        &mut self,
        terminal: TerminalId,
    ) -> Result<&guild_session::server::client::ManagedOptions, Failure> {
        let entry = self.get(terminal)?;
        entry.stopped_generation(true)?;
        let agent = entry.agent.as_ref().ok_or(recovery::UNPROVEN)?;
        Ok(&agent.options)
    }

    pub(super) fn failed_retry(
        &mut self,
        terminal: TerminalId,
        requested: &ManagedAgent,
        options: &guild_session::server::client::ManagedOptions,
    ) -> Result<Stopped, Failure> {
        let entry = self.get(terminal).map_err(|_| recovery::UNPROVEN)?;
        let agent = entry.agent.as_ref().ok_or(recovery::UNPROVEN)?;
        if agent.identity.workspace != requested.workspace
            || agent.identity.harness != requested.harness
            || agent.identity.conversation != requested.conversation
            // An admitted resume can fail before its first binding hook. Only a
            // verified continuation of that exact history may replace it.
            || (agent.bound || agent.identity.resume) != requested.resume
                && !(agent.identity.harness == guild_session::HarnessKind::Claude
                    && !agent.bound
                    && agent.identity.resume
                    && !requested.resume)
            || agent.pi.is_some()
            || !agent.bound
                && agent.identity.conversation.is_none()
                && entry.record.is_some_and(|record| record.task)
        {
            return Err(recovery::UNPROVEN);
        }
        if agent.options.arguments != options.arguments
            || agent.options.opencode_inline != options.opencode_inline
        {
            return Err((
                rpc::ADMISSION_REFUSED,
                "retry launch settings do not match the failed generation",
            ));
        }
        if agent.options.prefix != options.prefix.trim() {
            return Err((
                rpc::ADMISSION_REFUSED,
                "launch prefix changed since this agent failed",
            ));
        }
        entry.stopped_generation(true)
    }

    fn release_predecessor(
        &mut self,
        replacement: Option<(TerminalId, &Stopped)>,
    ) -> Result<(), Failure> {
        if let Some((terminal, checked)) = replacement
            && let Some(leader) = checked.leader
        {
            let entry = self.get(terminal).map_err(|_| recovery::UNPROVEN)?;
            entry
                .emulator
                .release_quiescent(leader)
                .map_err(|_| recovery::UNPROVEN)?;
            entry.released_quiescent = true;
        }
        Ok(())
    }

    pub(crate) fn open(
        &mut self,
        command: Command,
        mut agent: Option<ManagedAgent>,
        environment: LaunchEnvironment<'_>,
        replacement: Option<(TerminalId, &Stopped)>,
    ) -> Result<TerminalId, Failure> {
        let LaunchEnvironment {
            endpoint,
            record,
            pi_prompt,
            pi_adapter,
            claude_settings,
            hook_socket,
            state,
            ide_port,
            options,
        } = environment;
        let predecessor = replacement.map(|(terminal, _)| terminal);
        self.check_live_capacity(predecessor)?;
        let session = command.session.unwrap_or_default();
        let pi = agent
            .as_ref()
            .is_some_and(|agent| agent.harness == guild_session::HarnessKind::Pi);
        let prefix = options.map_or("", |options| options.prefix.as_str());
        let shell = managed_shell();
        let options_refused = (
            rpc::ADMISSION_REFUSED,
            "configured managed launch policy could not be verified",
        );
        if let Some(options) = options {
            use std::os::unix::fs::PermissionsExt as _;
            let kind = agent.as_ref().ok_or(options_refused)?.harness;
            if prefix.len() > 8192
                || options.arguments.len() > 64 * 1024
                || options.arguments.contains('\0')
                || prefix.contains('\0')
                || command
                    .program
                    .file_name()
                    .is_none_or(|name| name != kind.program())
                || !command
                    .program
                    .metadata()
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
                || options.opencode_inline.as_deref().is_some_and(|inline| {
                    kind != guild_session::HarnessKind::OpenCode
                        || inline.len() > 64 * 1024
                        || inline.contains('\0')
                        || !serde_json::from_str::<serde_json::Value>(inline)
                            .is_ok_and(|value| value.is_object())
                })
            {
                return Err(options_refused);
            }
        }
        let pi_environment = if pi {
            use guild_terminal::terminal::pi_options;
            if options.is_some() {
                pi_options::validate_arguments(&command.args).map_err(|_| {
                    (
                        rpc::ADMISSION_REFUSED,
                        "invalid configured Pi launch arguments",
                    )
                })?;
            }
            pi_options::environment(prefix).map_err(|_| {
                (
                    rpc::ADMISSION_REFUSED,
                    "invalid configured Pi launch environment",
                )
            })?
        } else {
            use guild_terminal::terminal::launch_prefix;
            launch_prefix::managed_program(prefix)
                .map_err(|reason| (rpc::ADMISSION_REFUSED, reason))?;
            Vec::new()
        };
        let check_opencode = replacement.is_some()
            && agent
                .as_ref()
                .is_some_and(|a| a.resume && a.harness == guild_session::HarnessKind::OpenCode);
        let gate = if !pi
            && (check_opencode
                || !prefix.trim().is_empty()
                || options.is_some_and(|o| o.fence.is_some()))
        {
            if self.staged.is_some() {
                return Err(WRAPPER_REFUSED);
            }
            Some(
                guild_terminal::terminal::launch_prefix::Gate::new()
                    .map_err(|_| WRAPPER_REFUSED)?,
            )
        } else {
            None
        };
        let record = if options.is_some_and(|options| options.retry.is_some()) {
            let entry = self.get(predecessor.ok_or(recovery::UNPROVEN)?)?;
            entry.record.map(|mut record| {
                record.had_turn |= entry.agent.as_ref().is_some_and(|agent| agent.turns > 0);
                record
            })
        } else {
            record
        };
        if let Some(agent) = &agent {
            if self.unverified_start
                || !self.failed_starts.is_empty()
                || agent.resume && !pi && replacement.is_none()
            {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "managed launch quiescence is unverified",
                ));
            }
            if agent.conversation.as_ref().is_some_and(|conversation| {
                self.entries.iter().any(|entry| {
                    Some(entry.id) != predecessor
                        && entry.agent.as_ref().is_some_and(|existing| {
                            existing.identity.harness == agent.harness
                                && existing.identity.conversation.as_ref() == Some(conversation)
                        })
                })
            }) {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "conversation already has a terminal runtime",
                ));
            }
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.id.session == session && Some(entry.id) != predecessor)
        {
            return Err((
                rpc::ADMISSION_REFUSED,
                "session already has a terminal runtime",
            ));
        }
        let id = TerminalId {
            session,
            generation: options
                .and_then(|options| options.layout_generation)
                .unwrap_or_else(Uuid::new_v4),
        };
        if id.generation.is_nil() || Some(id) == predecessor || self.closed.contains(&id) {
            return Err((rpc::ADMISSION_REFUSED, "terminal generation is not fresh"));
        }
        let claude = agent
            .as_ref()
            .is_some_and(|agent| agent.harness == guild_session::HarnessKind::Claude);
        let codex = command.program.file_name().is_some_and(|n| n == "codex");
        let network = launch_network(&command, options)?;
        let mut builder = CommandBuilder::new(command.program);
        if let Some(inline) = options.and_then(|options| options.opencode_inline.as_deref()) {
            builder.env("OPENCODE_CONFIG_CONTENT", inline);
        }
        for (key, value) in pi_environment {
            builder.env(key, value);
        }
        if claude {
            builder.env_remove("CLAUDE_CODE_SSE_PORT");
        }
        if let Some(port) = ide_port {
            builder.arg("--ide");
            builder.env("CLAUDE_CODE_SSE_PORT", port.to_string());
        }
        let mut args: Vec<std::ffi::OsString> = command.args.into_iter().map(Into::into).collect();
        let claude_settings = claude_settings.map(|settings| {
            args.splice(
                settings.argument,
                ["--settings".into(), settings.file.path().into()],
            );
            settings.file
        });
        builder.args(args);
        let path = launch_path(command.path.as_deref())?;
        builder.env("PATH", &path);
        let managed_cwd = agent
            .as_ref()
            .map(|_| command.cwd.canonicalize())
            .transpose()
            .map_err(|_| {
                (
                    rpc::ADMISSION_REFUSED,
                    "managed working directory is unavailable",
                )
            })?;
        if replacement.is_some_and(|(_, checked)| managed_cwd.as_ref() != Some(&checked.cwd)) {
            return Err(recovery::UNPROVEN);
        }
        let pi = if pi {
            let refused = (
                rpc::ADMISSION_REFUSED,
                "Pi launch ownership could not be proven",
            );
            let hook = hook_socket.ok_or(refused)?;
            let agent = agent.as_mut().unwrap();
            let source = if agent.resume {
                let id = agent
                    .conversation
                    .take()
                    .and_then(|id| Uuid::parse_str(&id).ok())
                    .ok_or(refused)?;
                PiSource::Restore(Some(id))
            } else {
                PiSource::Fresh
            };
            let managed = ManagedPi::open(state).map_err(|_| refused)?;
            // The journal must see the exited leader gone, not merely quiescent.
            self.release_predecessor(replacement)?;
            let launch = managed
                .prepare(session, &command.cwd, source)
                .map_err(|_| refused)?;
            builder.args(launch.session_args());
            let (material, cwd, delivery) = prepare_extension(
                &mut builder,
                &session.to_string(),
                &launch.gate.runtime().to_string(),
                &launch.cwd,
                hook,
                pi_prompt,
                Some(&launch),
            )
            .map_err(|_| refused)?;
            let executable = std::env::current_exe().map_err(|_| refused)?;
            let adapter = pi_adapter.map(|adapter| adapter.apply(&mut builder));
            let mut wrapper = vec![executable.into_os_string()];
            wrapper.extend(launch.gate.wrapper_args(&launch.lease, PI_GRANT_TIMEOUT));
            builder.get_argv_mut().splice(..0, wrapper);
            Some((
                managed,
                launch,
                material,
                Tracker::new(cwd, delivery),
                adapter,
            ))
        } else {
            None
        };
        let hook_nonce = agent.as_ref().map(|_| {
            pi.as_ref()
                .map_or_else(Uuid::new_v4, |(_, launch, ..)| launch.gate.runtime())
        });
        let route = Route {
            state: state.to_owned(),
            identity: endpoint.identity.clone(),
            pid: std::process::id(),
            origin: Origin {
                boot: endpoint.boot,
                terminal: Some(id),
                proof: Some(Uuid::new_v4()),
                runtime: hook_nonce,
            },
        };
        let selector = serde_json::to_string(&route)
            .map_err(|_| (rpc::ADMISSION_REFUSED, "invalid command route"))?;
        for name in [
            guild_session::SOCKET_VAR,
            guild_session::HOOK_SOCKET_VAR,
            "GUILD_RUNTIME",
            "GUILD_IDENTITY_DIR",
        ] {
            builder.env_remove(name);
        }
        builder.env(guild_session::SESSION_VAR, session.to_string());
        builder.env(ROUTE, &selector);
        builder.env("GUILD_STATE_DIR", state);
        if let Some(nonce) = hook_nonce {
            let hook_socket = hook_socket.ok_or((
                rpc::ADMISSION_REFUSED,
                "managed hook endpoint is unavailable",
            ))?;
            builder.env(guild_session::HOOK_SOCKET_VAR, hook_socket);
            builder.env("GUILD_RUNTIME", nonce.to_string());
            if codex
                && agent
                    .as_ref()
                    .is_some_and(|a| a.harness == guild_session::HarnessKind::Codex)
            {
                let mut flags = Vec::new();
                for (key, value) in [
                    (ROUTE, selector),
                    (guild_session::SESSION_VAR, session.to_string()),
                    ("GUILD_RUNTIME", nonce.to_string()),
                    ("GUILD_STATE_DIR", state.to_string_lossy().into_owned()),
                    ("PATH", path.to_string_lossy().into_owned()),
                ] {
                    flags.push(std::ffi::OsString::from("-c"));
                    flags.push(
                        format!(
                            "shell_environment_policy.set.{key}={}",
                            serde_json::to_string(&value).unwrap()
                        )
                        .into(),
                    );
                }
                builder.get_argv_mut().splice(1..1, flags);
            }
        }
        for (key, value) in &network {
            if let Some(value) = value {
                builder.env(key, value);
            } else {
                builder.env_remove(key);
            }
        }
        let material =
            guild_terminal::terminal::shell_integration::prepare(&mut builder).map_err(|_| {
                (
                    rpc::ADMISSION_REFUSED,
                    "terminal shell integration could not start",
                )
            })?;
        if pi.is_none() && gate.is_none() {
            self.release_predecessor(replacement)?;
        }
        let cleanup = CleanupReceipt::default();
        self.failed_starts.push(cleanup.clone());
        let mut emulator = Emulator::spawn_harness_with(
            builder,
            &command.cwd,
            GridSize::new(command.geometry[0].into(), command.geometry[1].into()),
            Launch {
                hostname: endpoint.machine_label.clone(),
                cleanup: Some(cleanup.clone()),
                ..Default::default()
            },
            |builder| {
                guild_terminal::terminal::launch_prefix::wrap_managed_with_gate(
                    builder,
                    if pi.is_some() { "" } else { prefix },
                    &command.cwd,
                    &shell,
                    &network,
                    gate.as_ref(),
                )
                .map_err(guild_terminal::terminal::emulator::TerminalError::Pty)
            },
        )
        .map_err(|_| (rpc::ADMISSION_REFUSED, "terminal could not start"))?;
        let pi = pi
            .map(|(managed, launch, material, tracker, adapter)| {
                emulator.hold_launch_material(material);
                PiRuntime::start(&emulator, managed, launch, tracker, session, adapter)
            })
            .transpose()?;
        self.failed_starts.pop();
        emulator.hold_shell_material(material);
        let agent = agent.zip(hook_nonce).map(|(identity, hook_nonce)| Agent {
            identity,
            bound: false,
            hook_nonce,
            options: guild_session::server::client::ManagedOptions {
                prefix: prefix.trim().into(),
                retry: None,
                fence: None,
                ..options.cloned().unwrap_or_default()
            },
            network_failure: false,
            cwd: managed_cwd.expect("managed launch has a checkout"),
            codex: None,
            codex_startup: None,
            starts: 0,
            turns: 0,
            completion: 0,
            seen: 0,
            notified: 0,
            lost_reports: 0,
            input: Default::default(),
            published_input: Default::default(),
            _claude_settings: claude_settings,
            pi,
        });
        let terminal = Terminal {
            id,
            emulator,
            name: command.name,
            launch: Some(route),
            record,
            worktree: Some(command.cwd),
            agent,
            job_cleanup: None,
            panel: None,
            exited: false,
            agent_exit: None,
            released_quiescent: false,
            view: None,
            display: command.display,
            managed_write: None,
            waiting: Vec::new(),
            closing: None,
        };
        if let Some(gate) = gate {
            self.staged = Some(Staged {
                terminal,
                predecessor: replacement.map(|(id, stopped)| (id, stopped.clone())),
                gate,
                cleanup,
            });
        } else {
            self.publish(terminal, predecessor);
        }
        Ok(id)
    }

    fn publish(&mut self, terminal: Terminal, predecessor: Option<TerminalId>) {
        let session = terminal.id.session;
        if let Some(predecessor) = predecessor {
            self.entries.retain(|entry| entry.id != predecessor);
            self.board.forget(session);
        }
        self.retired
            .retain(|entry| entry.terminal.session != session);
        self.agent_revision += u64::from(terminal.agent.is_some());
        self.entries.push(terminal);
        self.revision += 1;
    }

    pub(super) fn set_startup_boundary(
        &mut self,
        id: TerminalId,
        boundary: StartupBoundary,
    ) -> Result<(), Failure> {
        let terminal = if self
            .staged
            .as_ref()
            .is_some_and(|staged| staged.terminal.id == id)
        {
            &mut self.staged.as_mut().unwrap().terminal
        } else {
            self.get(id)?
        };
        if let Some(agent) = terminal.agent.as_mut() {
            agent.codex_startup = Some(boundary);
        }
        Ok(())
    }

    pub(super) fn staged_status(&self, id: TerminalId) -> Option<PathBuf> {
        let staged = self
            .staged
            .as_ref()
            .filter(|staged| staged.terminal.id == id)?;
        Some(staged.gate.status())
    }

    pub(super) fn cancel_staged(&mut self) {
        if let Some(staged) = self.staged.take() {
            self.failed_starts.push(staged.cleanup);
        }
    }

    pub(super) fn admit_staged(
        &mut self,
        id: TerminalId,
        qualified: impl Fn() -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let Some(mut staged) = self.staged.take().filter(|staged| staged.terminal.id == id) else {
            return Err(WRAPPER_REFUSED);
        };
        self.failed_starts.push(staged.cleanup);
        let predecessor = staged
            .predecessor
            .as_ref()
            .map(|(id, stopped)| (*id, stopped));
        if let Some((id, checked)) = predecessor {
            if let Some(entry) = self.entries.iter().find(|entry| entry.id == id) {
                if entry.stopped_generation(false).as_ref() != Ok(checked) {
                    return Err(recovery::UNPROVEN);
                }
            } else if !self.retired.iter().any(|entry| entry.terminal == id) {
                return Err(recovery::UNPROVEN);
            }
        }
        if staged.terminal.exited || staged.terminal.emulator.exit_status().is_some() {
            return Err(WRAPPER_REFUSED);
        }
        qualified()?;
        self.release_predecessor(predecessor)?;
        qualified()?;
        staged.gate.grant().map_err(|_| WRAPPER_REFUSED)?;
        staged
            .terminal
            .emulator
            .hold_launch_material(staged.gate.into_directory());
        self.failed_starts.pop();
        self.publish(staged.terminal, predecessor.map(|(id, _)| id));
        Ok(())
    }

    pub(super) fn open_panel(
        &mut self,
        launch: PanelLaunch,
        hostname: &str,
    ) -> Result<(), Failure> {
        let PanelLaunch {
            terminal,
            command,
            kind,
            env,
            previous,
            ..
        } = launch;
        validate_command(&command, kind == PanelKind::Run)?;
        if command.session != Some(terminal.session)
            || terminal.generation.is_nil()
            || command.path.is_some()
            || env.len() > 256
            || env
                .iter()
                .map(|(key, value)| key.len() + value.len())
                .sum::<usize>()
                > 64 * 1024
            || env.iter().any(|(key, value)| {
                key.is_empty()
                    || key.len() > 128
                    || key.starts_with("GUILD_")
                    || key.contains(['=', '\0'])
                    || value.len() > 8192
                    || value.contains('\0')
            })
            || previous.is_some_and(|old| {
                kind != PanelKind::Run || old.session != terminal.session || old == terminal
            })
        {
            return Err((-32602, "invalid dock terminal launch"));
        }
        if self
            .entries
            .iter()
            .any(|entry| entry.id.session == terminal.session && Some(entry.id) != previous)
        {
            return Err((rpc::ADMISSION_REFUSED, "dock terminal identity is in use"));
        }
        if let Some(old) = previous {
            let old = self.get(old)?;
            if !matches!(old.panel, Some(Panel::Run { .. }))
                || old.worktree.as_ref() != Some(&command.cwd)
                || !matches!(
                    old.panel_status()?,
                    PanelStatus::Finished { .. } | PanelStatus::Stopped
                )
            {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "previous run cleanup is not confirmed",
                ));
            }
        }
        self.check_live_capacity(previous)?;
        if !command.cwd.is_dir() {
            return Err((rpc::ADMISSION_REFUSED, "terminal directory is unavailable"));
        }
        let mut builder = CommandBuilder::new(&command.program);
        builder.args(&command.args);
        builder.env_clear();
        for (key, value) in env {
            builder.env(key, value);
        }
        for (key, value) in launch_network(&command, None)? {
            if let Some(value) = value {
                builder.env(key, value);
            } else {
                builder.env_remove(key);
            }
        }
        let material = if kind == PanelKind::Shell {
            guild_terminal::terminal::shell_integration::prepare(&mut builder).map_err(|_| {
                (
                    rpc::ADMISSION_REFUSED,
                    "terminal shell integration could not start",
                )
            })?
        } else {
            None
        };
        let cleanup = CleanupReceipt::default();
        self.failed_starts.push(cleanup.clone());
        let size = GridSize::new(command.geometry[0].into(), command.geometry[1].into());
        let options = Launch {
            hostname: hostname.to_owned(),
            cleanup: Some(cleanup.clone()),
            ..Default::default()
        };
        let (emulator, panel) = match kind {
            PanelKind::Shell => (
                Emulator::spawn_server(builder, &command.cwd, size, options),
                Panel::Shell,
            ),
            PanelKind::Run => (
                Emulator::spawn_with(builder, &command.cwd, size, options, true),
                Panel::Run {
                    cleanup,
                    stopping: false,
                },
            ),
        };
        let mut emulator =
            emulator.map_err(|_| (rpc::ADMISSION_REFUSED, "terminal could not start"))?;
        self.failed_starts.pop();
        emulator.hold_shell_material(material);
        if let Some(old) = previous {
            self.entries.retain(|entry| entry.id != old);
        }
        self.entries.push(Terminal {
            id: terminal,
            emulator,
            name: command.name,
            display: command.display,
            launch: None,
            record: None,
            worktree: Some(command.cwd),
            agent: None,
            job_cleanup: None,
            panel: Some(panel),
            exited: false,
            agent_exit: None,
            released_quiescent: false,
            view: None,
            managed_write: None,
            waiting: Vec::new(),
            closing: None,
        });
        self.revision += 1;
        Ok(())
    }

    pub(super) fn panel_status(&mut self, id: TerminalId) -> Result<PanelStatus, Failure> {
        let terminal = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && entry.is_panel())
            .ok_or((rpc::TERMINAL_NOT_FOUND, "panel terminal is not available"))?;
        if terminal.is_closing() {
            return Ok(if terminal.cleanup_unverified() {
                PanelStatus::Unverified
            } else {
                PanelStatus::Running
            });
        }
        terminal.panel_status()
    }

    pub(super) fn stop_panel(&mut self, id: TerminalId) -> Result<(), Failure> {
        let entry = self.get(id)?;
        let status = entry.panel_status()?;
        let Some(Panel::Run { stopping, .. }) = &mut entry.panel else {
            return Err((rpc::ADMISSION_REFUSED, "not a Run terminal"));
        };
        if status == PanelStatus::Running && !*stopping {
            *stopping = true;
            entry.emulator.kill();
            self.revision += 1;
        }
        Ok(())
    }

    pub(super) fn clear_panel(&mut self, id: TerminalId) -> Result<(), Failure> {
        let entry = self.get(id)?;
        if entry.panel.is_none() {
            return Err((rpc::TERMINAL_NOT_FOUND, "panel terminal is not available"));
        }
        entry.emulator.clear();
        Ok(())
    }

    pub(crate) fn open_job(
        &mut self,
        spec: &guild_session::terminal_job::LaunchSpec,
        proxy: guild_session::network::Environment,
        hostname: &str,
    ) -> Result<TerminalId, Failure> {
        self.check_live_capacity(None)?;
        let id = TerminalId {
            session: guild_session::SessionId::new(),
            generation: Uuid::new_v4(),
        };
        let mut builder = CommandBuilder::new(&spec.program);
        builder.args(&spec.args);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GUILD_") {
                builder.env_remove(key);
            }
        }
        for (key, value) in proxy {
            if let Some(value) = value {
                builder.env(key, value);
            } else {
                builder.env_remove(key);
            }
        }
        for (key, value) in &spec.env {
            builder.env(key, value);
        }
        let cleanup = CleanupReceipt::default();
        self.failed_starts.push(cleanup.clone());
        let emulator = Emulator::spawn_with(
            builder,
            &spec.cwd,
            GridSize::new(80, 24),
            Launch {
                hostname: hostname.to_owned(),
                cleanup: Some(cleanup.clone()),
                ..Default::default()
            },
            true,
        )
        .map_err(|_| (rpc::ADMISSION_REFUSED, "terminal job could not start"))?;
        self.failed_starts.pop();
        self.entries.push(Terminal {
            id,
            name: spec.title.clone(),
            launch: None,
            record: None,
            worktree: None,
            emulator,
            agent: None,
            job_cleanup: Some(cleanup),
            panel: None,
            exited: false,
            agent_exit: None,
            released_quiescent: false,
            view: None,
            display: Display::default(),
            managed_write: None,
            waiting: Vec::new(),
            closing: None,
        });
        self.revision += 1;
        Ok(id)
    }

    pub(crate) fn admit_hook(&mut self, hook: crate::hooks::Hook, peer_pid: u32) -> bool {
        use guild_session::HarnessKind;

        let Some(index) = self.entries.iter().position(|entry| {
            entry.id.session == hook.guild_session && !entry.exited && !entry.is_closing()
        }) else {
            return false;
        };
        let Some(agent) = self.entries[index].agent.as_ref() else {
            return false;
        };
        if agent.hook_nonce != hook.guild_runtime
            || hook.agent_id.is_some()
            || hook.codex_session.is_some()
        {
            return false;
        }
        if let Some(report) = hook.pi_event {
            if hook.session_id.is_some()
                || hook.hook_event_name.is_some()
                || hook.oc_session.is_some()
                || hook.opencode_event.is_some()
                || report.pid != peer_pid
                || self.entries[index].emulator.process_id() != Some(peer_pid)
            {
                return false;
            }
            let terminal = &mut self.entries[index];
            let agent = terminal.agent.as_mut().unwrap();
            let Some(pi) = agent.pi.as_mut() else {
                return false;
            };
            if !pi
                .authority
                .as_ref()
                .is_some_and(|owner| report.permitted_by(owner))
            {
                return false;
            }
            match pi.tracker.witness(report) {
                Witness::Ignored => return false,
                Witness::Pending => {}
                Witness::Bound(identity) => {
                    if let Some(grant) = &terminal.managed_write {
                        grant.revoke();
                    }
                    self.revision += 1;
                    agent.identity.conversation = Some(identity.id);
                    agent.bound = true;
                    self.board.forget(terminal.id.session);
                    if let Some(idle) = terminal.emulator.status_root().filter(|root| {
                        root.state == guild_terminal::terminal::program_status::State::Idle
                    }) {
                        pi.tracker.report(Some(&idle));
                    }
                }
                Witness::Unbound => {
                    if let Some(grant) = &terminal.managed_write {
                        grant.revoke();
                    }
                    self.revision += 1;
                    agent.bound = false;
                    self.board.forget(terminal.id.session);
                }
                Witness::Report(record) => {
                    if agent.report(&mut self.board, terminal.id, Some(record)) {
                        self.revision += 1;
                    }
                }
            }
            self.agent_revision += 1;
            return true;
        }
        match agent.identity.harness {
            HarnessKind::Claude => {
                let event = hook.hook_event_name.as_deref();
                let accepted = hook.oc_session.is_none()
                    && hook.opencode_event.is_none()
                    && event.is_some_and(|event| !event.is_empty() && event.len() <= 64)
                    && hook.session_id.is_some()
                    && hook.session_id == agent.identity.conversation;
                if accepted && event == Some("SessionStart") && !agent.bound {
                    self.entries[index].agent.as_mut().unwrap().bound = true;
                    self.revision += 1;
                    self.agent_revision += 1;
                }
                accepted
            }
            HarnessKind::OpenCode => {
                if hook.hook_event_name.is_some()
                    || !matches!(hook.opencode_event.as_deref(), Some("prompt" | "session"))
                    || hook.session_id.as_deref() != Some(hook.guild_session.to_string().as_str())
                {
                    return false;
                }
                let Some(conversation) = hook.oc_session.filter(|id| {
                    id.len() <= 256
                        && id.strip_prefix("ses_").is_some_and(|suffix| {
                            !suffix.is_empty()
                                && suffix.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
                                })
                        })
                }) else {
                    return false;
                };
                if let Some(bound) = &agent.identity.conversation {
                    if *bound != conversation {
                        return false;
                    }
                    if !agent.bound {
                        self.entries[index].agent.as_mut().unwrap().bound = true;
                        self.revision += 1;
                        self.agent_revision += 1;
                    }
                    return true;
                }
                if self.entries.iter().any(|entry| {
                    entry.agent.as_ref().is_some_and(|other| {
                        other.identity.harness == HarnessKind::OpenCode
                            && other.identity.conversation.as_ref() == Some(&conversation)
                    })
                }) {
                    return false;
                }
                let agent = self.entries[index].agent.as_mut().unwrap();
                agent.identity.conversation = Some(conversation);
                agent.bound = true;
                self.revision += 1;
                self.agent_revision += 1;
                true
            }
            HarnessKind::Codex | HarnessKind::Pi => false,
        }
    }

    pub(crate) fn reserve_codex(&mut self, witness: crate::hooks::CodexWitness) -> bool {
        let binding = witness.binding;
        let conversation = binding.conversation.to_string();
        if self
            .entries
            .iter()
            .filter(|entry| entry.id.session != binding.session)
            .any(|entry| {
                entry.agent.as_ref().is_some_and(|agent| {
                    agent.identity.harness == guild_session::HarnessKind::Codex
                        && (agent
                            .codex
                            .as_ref()
                            .is_some_and(|runtime| runtime.conversation == binding.conversation)
                            || agent.identity.conversation.as_deref()
                                == Some(conversation.as_str()))
                })
            })
        {
            return false;
        }
        let Some(agent) = self.codex_binding(binding) else {
            return false;
        };
        if agent.cwd != witness.cwd
            || agent.codex.as_ref().is_some_and(|runtime| {
                runtime.conversation != binding.conversation
                    || runtime.rollout.as_ref() != &witness.rollout
            })
            || agent
                .identity
                .conversation
                .as_ref()
                .is_some_and(|id| *id != conversation)
        {
            return false;
        }
        if agent.codex.is_none() {
            agent.codex = Some(CodexRuntime::new(
                binding.conversation,
                witness.rollout,
                agent.codex_startup.take(),
            ));
        }
        true
    }

    pub(crate) fn admit_codex_event(
        &mut self,
        witness: crate::hooks::CodexWitness,
        payload: serde_json::Value,
        signal: guild_session::status::Signal,
    ) -> bool {
        let binding = witness.binding;
        let Some(terminal) = self.codex_terminal(binding) else {
            return false;
        };
        let agent = terminal.agent.as_mut().unwrap();
        let Some(runtime) = agent.codex.as_mut().filter(|runtime| {
            agent.bound
                && agent.cwd == witness.cwd
                && runtime.conversation == binding.conversation
                && runtime.rollout.as_ref() == &witness.rollout
        }) else {
            return false;
        };
        if let Some(grant) = &terminal.managed_write {
            grant.revoke();
        }
        runtime.hook(binding.session, signal, &payload, agent.input.progress());
        true
    }

    pub(crate) fn bind_codex(&mut self, binding: crate::hooks::CodexBinding) -> bool {
        let Some(agent) = self.codex_binding(binding) else {
            return false;
        };
        if !agent
            .codex
            .as_ref()
            .is_some_and(|runtime| runtime.conversation == binding.conversation)
        {
            return false;
        }
        if !agent.bound {
            agent.identity.conversation = Some(binding.conversation.to_string());
            agent.bound = true;
            self.revision += 1;
            self.agent_revision += 1;
        }
        true
    }

    fn codex_binding(&mut self, binding: crate::hooks::CodexBinding) -> Option<&mut Agent> {
        self.codex_terminal(binding)?.agent.as_mut()
    }

    fn codex_terminal(&mut self, binding: crate::hooks::CodexBinding) -> Option<&mut Terminal> {
        self.entries.iter_mut().find(|entry| {
            entry.id.session == binding.session
                && !entry.exited
                && !entry.is_closing()
                && entry.agent.as_ref().is_some_and(|agent| {
                    agent.identity.harness == guild_session::HarnessKind::Codex
                        && agent.hook_nonce == binding.runtime
                })
        })
    }

    pub(crate) fn active_session(&self, session: guild_session::SessionId) -> Option<TerminalId> {
        self.entries
            .iter()
            .find(|entry| entry.id.session == session && !entry.exited && !entry.is_closing())
            .map(|entry| entry.id)
    }

    pub(crate) fn revoke_managed_for(&self, session: guild_session::SessionId) {
        for entry in &self.entries {
            if entry.id.session == session
                && let Some(grant) = &entry.managed_write
            {
                grant.revoke();
            }
        }
    }

    pub(crate) fn agents(&self, boot: Uuid) -> AgentSnapshot {
        AgentSnapshot {
            boot,
            revision: self.agent_revision,
            agents: self
                .entries
                .iter()
                .filter_map(|entry| Some(self.agent_status(entry.id, entry.agent.as_ref()?)))
                .collect(),
        }
    }

    pub(crate) fn reconnect_agent(&self, target: &AgentReconnect) -> Result<AgentStatus, Failure> {
        let agent = self
            .entries
            .iter()
            .find(|entry| {
                entry.id == target.terminal && !entry.is_closing() && entry.known_binding()
            })
            .and_then(|entry| entry.agent.as_ref())
            .filter(|agent| matches_agent(&agent.identity, target))
            .ok_or((rpc::TERMINAL_NOT_FOUND, "managed runtime is not available"))?;
        Ok(self.agent_status(target.terminal, agent))
    }

    fn agent_status(&self, terminal: TerminalId, agent: &Agent) -> AgentStatus {
        AgentStatus {
            terminal,
            identity: agent.identity.clone(),
            status: self.board.status(terminal.session),
            pi_status: agent.pi.as_ref().map(|pi| pi.tracker.status().to_owned()),
            observed: self.board.reported(terminal.session).is_some(),
            turns: agent.turns,
            completion: agent.completion,
            seen: agent.seen,
            notified: agent.notified,
            lost_reports: agent.lost_reports,
            input: agent.published_input,
        }
    }

    pub(crate) fn advance_agent_cursor(
        &mut self,
        id: TerminalId,
        completion: u64,
        notified: bool,
    ) -> Result<bool, Failure> {
        let agent = self
            .entries
            .iter_mut()
            .find(|entry| entry.id == id && !entry.is_closing())
            .and_then(|entry| entry.agent.as_mut())
            .ok_or((rpc::TERMINAL_NOT_FOUND, "managed runtime is not available"))?;
        if notified {
            if completion <= agent.notified || completion > agent.completion {
                return Ok(false);
            }
            agent.notified = completion;
        } else {
            if completion != agent.completion || !self.board.seen(id.session) {
                return Ok(false);
            }
            agent.seen = completion;
        }
        self.agent_revision += 1;
        Ok(true)
    }

    pub(crate) fn get(&mut self, id: TerminalId) -> Result<&mut Terminal, Failure> {
        self.entries
            .iter_mut()
            .find(|entry| entry.id == id && !entry.is_closing())
            .ok_or((rpc::TERMINAL_NOT_FOUND, "terminal runtime is not available"))
    }

    pub(crate) fn release_job(&mut self, id: TerminalId) -> Result<(), Failure> {
        let entry = self.get(id)?;
        if !entry
            .job_cleanup
            .as_ref()
            .is_some_and(|receipt| receipt.settled() == Some(true))
        {
            return Err((rpc::ADMISSION_REFUSED, "terminal job cleanup is unverified"));
        }
        self.entries.retain(|entry| entry.id != id);
        self.revision += 1;
        Ok(())
    }

    pub(crate) fn closed(&self, id: TerminalId) -> bool {
        self.closed.contains(&id)
    }

    pub(crate) fn close(&mut self, id: TerminalId) -> Result<(), Failure> {
        let entry = self.get(id)?;
        if entry.job_cleanup.is_some() {
            return Err((
                rpc::ADMISSION_REFUSED,
                "use terminal job controls for this stream",
            ));
        }
        if let Some(grant) = &entry.managed_write {
            grant.revoke();
        }
        entry.view = None;
        entry.closing = Some(Closing {
            deadline: Instant::now() + CLEANUP_TIMEOUT,
            receipt: if entry.run_cleanup().is_some() {
                // The supervisor needs the PTY to stay open until it verifies cleanup.
                entry.emulator.kill();
                None
            } else {
                entry.emulator.let_go_verified()
            },
            unverified: false,
        });
        self.revision += 1;
        Ok(())
    }

    pub(crate) fn clear_views(&mut self) {
        for entry in &mut self.entries {
            if let Some(grant) = &entry.managed_write {
                grant.revoke();
            }
            entry.view = None;
        }
    }

    fn settle_failed_starts(&mut self) {
        self.failed_starts
            .retain(|receipt| match receipt.settled() {
                None => true,
                Some(verified) => {
                    self.unverified_start |= !verified;
                    false
                }
            });
    }

    pub(crate) fn tick(
        &mut self,
        mut closed: impl FnMut(guild_session::SessionId),
        mut changed: impl FnMut(&Self),
    ) {
        self.settle_failed_starts();
        if let Some(staged) = &mut self.staged {
            staged.terminal.drain_events();
        }
        let mut i = 0;
        while i < self.entries.len() {
            let terminal = &mut self.entries[i];
            let run_cleanup = terminal
                .run_cleanup()
                .map(|receipt| receipt.settled().ok_or(TryRecvError::Empty));
            if let Some(closing) = &mut terminal.closing {
                let result =
                    run_cleanup.or_else(|| closing.receipt.as_ref().map(Receiver::try_recv));
                match result {
                    Some(Ok(true)) => {
                        let terminal = &self.entries[i];
                        if self.closed.len() == MAX_TERMINALS * 2 {
                            self.closed.pop_front();
                        }
                        self.closed.push_back(terminal.id);
                        if let Some(agent) = &terminal.agent {
                            if terminal.known_binding() {
                                if self.retired.len() == MAX_TERMINALS * 2 {
                                    self.retired.pop_front();
                                }
                                self.retired.push_back(Retired {
                                    terminal: terminal.id,
                                    identity: agent.identity.clone(),
                                    cwd: agent.cwd.clone(),
                                    prefix: agent.options.prefix.clone(),
                                });
                            }
                            self.board.forget(terminal.id.session);
                            self.agent_revision += 1;
                        }
                        closed(terminal.id.session);
                        self.entries.remove(i);
                        self.revision += 1;
                        continue;
                    }
                    Some(Err(TryRecvError::Empty)) if Instant::now() < closing.deadline => {}
                    _ => {
                        if result != Some(Err(TryRecvError::Empty)) {
                            closing.receipt = None;
                        }
                        if !closing.unverified {
                            closing.unverified = true;
                            self.revision += 1;
                        }
                    }
                }
                i += 1;
                continue;
            }
            if terminal.drain_events() {
                self.revision += 1;
            }
            if !terminal.exited
                && run_cleanup == Some(Ok(true))
                && terminal
                    .emulator
                    .job_completion()
                    .is_some_and(|result| result.is_ok())
            {
                terminal.exited = true;
                self.revision += 1;
            }
            if terminal.exited
                && terminal.agent.is_some()
                && terminal.agent_exit.is_none()
                && let Some(exit) = terminal.emulator.exit_status()
            {
                if exit.exit_code() != 0
                    && let Some(agent) = &mut terminal.agent
                {
                    agent.network_failure = guild_terminal::terminal::failure::Failure::derive(
                        Some(agent.identity.harness),
                        Some(exit.exit_code()),
                        &terminal.emulator.failure_tail(),
                    )
                    .is_some_and(|failure| failure.network);
                }
                terminal.agent_exit = Some(exit);
                self.revision += 1;
            }
            if let Some(agent) = &mut terminal.agent {
                let progress = agent.input.progress();
                if let Some(runtime) = &mut agent.codex {
                    runtime.tick(terminal.id.session, progress, &mut self.rollout_reads);
                }
                let input = AgentInput {
                    epoch: progress.epoch,
                    pending: progress.pending,
                    started_epoch: agent
                        .codex
                        .as_ref()
                        .and_then(|runtime| runtime.started_epoch),
                };
                if input != agent.published_input {
                    agent.published_input = input;
                    self.agent_revision += 1;
                }
                let (changes, lost) = terminal.emulator.take_status_changes();
                if lost != 0 {
                    if let Some(grant) = &terminal.managed_write {
                        grant.revoke();
                    }
                    agent.lost_reports += lost;
                    self.board.report(terminal.id.session, None);
                    self.revision += 1;
                    self.agent_revision += 1;
                    if let Some(pi) = &mut agent.pi {
                        pi.tracker.discontinuity();
                        i += 1;
                        continue;
                    }
                }
                for change in changes {
                    let terminal = &mut self.entries[i];
                    let agent = terminal.agent.as_mut().unwrap();
                    let record = if let Some(pi) = &mut agent.pi {
                        let Some(report) = pi.tracker.report(change.record.as_ref()) else {
                            continue;
                        };
                        Some(report)
                    } else {
                        change.record.as_ref().and_then(|record| record.reported())
                    };
                    if !matches!(record, Some(Reported::Idle | Reported::Done))
                        && let Some(grant) = &terminal.managed_write
                    {
                        grant.revoke();
                    }
                    if agent.report(&mut self.board, terminal.id, record) {
                        self.revision += 1;
                        self.agent_revision += 1;
                        changed(self);
                    }
                }
            }
            i += 1;
        }
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + CLEANUP_TIMEOUT;
        let mut jobs = Vec::new();
        let receipts = self
            .entries
            .iter_mut()
            .filter_map(|terminal| {
                terminal.view = None;
                if let Some(cleanup) = terminal
                    .job_cleanup
                    .take()
                    .or_else(|| terminal.run_cleanup().cloned())
                {
                    terminal.emulator.hang_up_for_quit();
                    jobs.push(cleanup);
                    return None;
                }
                Some(match terminal.closing.take() {
                    Some(closing) => (closing.receipt, closing.deadline),
                    None => (terminal.emulator.let_go_verified(), deadline),
                })
            })
            .collect::<Vec<_>>();
        self.entries.clear();
        let mut confirmed = true;
        for (receipt, deadline) in receipts {
            confirmed &= receipt.is_some_and(|receipt| {
                receipt.recv_timeout(deadline.saturating_duration_since(Instant::now())) == Ok(true)
            });
        }
        self.failed_starts.extend(jobs);
        while !self.failed_starts.is_empty() {
            self.settle_failed_starts();
            if self.failed_starts.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !confirmed || self.unverified_start || !self.failed_starts.is_empty() {
            return Err(unverified_cleanup());
        }
        Ok(())
    }
}

fn unverified_cleanup() -> io::Error {
    io::Error::other("terminal process cleanup is unverified")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_scheme_does_not_follow_a_foreground_job_back_to_the_shell() {
        check_foreground_return(false);
        check_foreground_return(true);
    }

    fn check_foreground_return(buffered: bool) {
        let cwd = tempfile::tempdir().unwrap();
        let mut terminals = Terminals::default();
        if buffered {
            std::fs::write(cwd.path().join("buffer"), []).unwrap();
        }
        let script = r#"
import os, signal, time, tty
signal.alarm(15)
signal.signal(signal.SIGTTOU, signal.SIG_IGN)
tty.setraw(0)
child = os.fork()
if child == 0:
    os.setpgrp()
    os.tcsetpgrp(0, os.getpgrp())
    signal.alarm(15)
    frame = b'\x1b[?2026h' if os.path.exists('buffer') else b''
    os.write(1, frame + b'\x1b[?2031hsubscribed')
    while not os.path.exists('leave'):
        time.sleep(.005)
    os._exit(1)
os.waitpid(child, 0)
os.tcsetpgrp(0, os.getpgrp())
open('shell-ready', 'x').close()
with open('received', 'wb', buffering=0) as f:
    while True:
        byte = os.read(0, 1)
        f.write(byte)
        if byte == b'!': break
"#;
        let command = Command {
            program: "/usr/bin/python3".into(),
            path: None,
            cwd: cwd.path().into(),
            name: "Shell".into(),
            session: None,
            args: vec!["-I".into(), "-c".into(), script.into()],
            geometry: [40, 5],
            display: Default::default(),
            proxy: None,
        };
        let id = terminals
            .open(
                command,
                None,
                LaunchEnvironment {
                    endpoint: &Endpoint::local(
                        &guild_session::server::local::StateDirectory::open(cwd.path()).unwrap(),
                        "fixture",
                    )
                    .unwrap(),
                    record: None,
                    pi_prompt: None,
                    pi_adapter: None,
                    claude_settings: None,
                    hook_socket: None,
                    state: cwd.path(),
                    ide_port: None,
                    options: None,
                },
                None,
            )
            .unwrap();
        let terminal = terminals.get(id).unwrap();
        let wait = |ready: &dyn Fn() -> bool| {
            let until = Instant::now() + Duration::from_secs(10);
            while !ready() {
                assert!(Instant::now() < until, "foreground fixture timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        if buffered {
            wait(&|| terminal.emulator.sync_deadline().is_some());
        } else {
            wait(&|| {
                terminal
                    .emulator
                    .term()
                    .lock()
                    .unwrap()
                    .grid()
                    .display_iter()
                    .map(|cell| cell.c)
                    .collect::<String>()
                    .contains("subscribed")
            });
        }
        terminal.emulator.colour_scheme_changed(true);
        std::fs::write(cwd.path().join("leave"), []).unwrap();
        wait(&|| cwd.path().join("shell-ready").exists());
        if buffered {
            wait(&|| terminal.emulator.flush_stale_sync());
        }
        terminal.emulator.colour_scheme_changed(false);
        terminals.tick(|_| unreachable!(), |_| {});
        assert!(terminals.get(id).unwrap().emulator.send(b"!"));
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            let bytes = std::fs::read(cwd.path().join("received")).unwrap_or_default();
            if bytes.ends_with(b"!") || Instant::now() >= until {
                assert_eq!(bytes, b"!");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        terminals.stop().unwrap();
    }

    #[test]
    fn colour_scheme_waits_for_display_then_changes_without_resizing() {
        let cwd = tempfile::tempdir().unwrap();
        let mut terminals = Terminals::default();
        let script = r"stty raw -echo
            printf '\033[?2031h\033]11;?\007\033[?996n\033[5n\033[c'
            exec dd bs=1 of=answers 2>/dev/null";
        let spec = serde_json::from_value(serde_json::json!({
            "version": 1, "request_id": "palette-probe", "program": "/bin/sh",
            "args": ["-c", script], "cwd": cwd.path(),
            "target": {"kind": "pane", "id": guild_session::PaneId::new()}
        }))
        .unwrap();
        let id = terminals.open_job(&spec, Vec::new(), "fixture").unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        let independent = "\x1b[0n\x1b[?6c";
        loop {
            terminals.tick(|_| unreachable!(), |_| {});
            let actual = std::fs::read_to_string(cwd.path().join("answers")).unwrap_or_default();
            if actual.len() >= independent.len() || Instant::now() >= until {
                assert_eq!(actual, independent, "DSR and DA1 must not wait for a view");
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let display = |bg| {
            let mut colours = vec![[0; 3]; 259];
            colours[257] = bg;
            Some(Display {
                colours,
                cell_pixels: None,
            })
        };
        let terminal = terminals.get(id).unwrap();
        terminal.resize([80, 24], display([248, 250, 252]));
        terminal.resize([80, 24], display([248, 250, 252]));
        terminal.resize([80, 24], display([25, 26, 28]));
        terminal.resize([80, 24], display([248, 250, 252]));
        let expected = format!(
            "{independent}\x1b]11;rgb:f8f8/fafa/fcfc\x07\x1b[?997;2n\x1b[?997;1n\x1b[?997;2n"
        );
        loop {
            terminals.tick(|_| unreachable!(), |_| {});
            let actual = std::fs::read_to_string(cwd.path().join("answers")).unwrap_or_default();
            if actual.len() >= expected.len() || Instant::now() >= until {
                assert_eq!(actual, expected);
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        terminals.stop().unwrap();
    }

    #[test]
    fn an_unverified_close_does_not_invalidate_a_neighboring_terminal() {
        let cwd = tempfile::tempdir().unwrap();
        let command = || Command {
            program: "/bin/sh".into(),
            path: None,
            cwd: cwd.path().into(),
            name: "Shell".into(),
            session: None,
            args: vec!["-c".into(), "read -r _".into()],
            geometry: [40, 5],
            display: Default::default(),
            proxy: None,
        };
        let mut terminals = Terminals::default();
        let closed = terminals
            .open(
                command(),
                None,
                LaunchEnvironment {
                    endpoint: &Endpoint::local(
                        &guild_session::server::local::StateDirectory::open(cwd.path()).unwrap(),
                        "fixture",
                    )
                    .unwrap(),
                    record: None,
                    pi_prompt: None,
                    pi_adapter: None,
                    claude_settings: None,
                    hook_socket: None,
                    state: cwd.path(),
                    ide_port: None,
                    options: None,
                },
                None,
            )
            .unwrap();
        let neighbor = terminals
            .open(
                command(),
                None,
                LaunchEnvironment {
                    endpoint: &Endpoint::local(
                        &guild_session::server::local::StateDirectory::open(cwd.path()).unwrap(),
                        "fixture",
                    )
                    .unwrap(),
                    record: None,
                    pi_prompt: None,
                    pi_adapter: None,
                    claude_settings: None,
                    hook_socket: None,
                    state: cwd.path(),
                    ide_port: None,
                    options: None,
                },
                None,
            )
            .unwrap();
        let pid = terminals.get(neighbor).unwrap().emulator.process_id();
        terminals.close(closed).unwrap();
        let (failed, receipt) = std::sync::mpsc::channel();
        failed.send(false).unwrap();
        terminals.entries[0].closing.as_mut().unwrap().receipt = Some(receipt);
        let closing_revision = terminals.revision;
        terminals.tick(
            |_| panic!("unverified close retired session overlays"),
            |_| {},
        );
        assert!(terminals.entries[0].is_closing());
        assert!(terminals.entries[0].cleanup_unverified());
        assert_eq!(terminals.revision, closing_revision + 1);
        assert!(pid.is_some());
        assert_eq!(terminals.get(neighbor).unwrap().emulator.process_id(), pid);
        assert!(
            terminals.stop().is_err(),
            "shutdown must not claim verified cleanup"
        );
    }
}
