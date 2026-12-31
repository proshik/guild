//! Local session-server admission and lifetime, independent of Desktop and GPUI.

mod commands;
mod hooks;
mod ide_adapter;
mod jobs;
mod lifetime;
mod managed_input;
mod menu;
mod overlays;
mod peer;
#[cfg(target_os = "macos")]
mod power;
mod recovery;
mod terminals;
mod viewing;
mod work;

use base64::Engine as _;
use guild_session::server::{
    client::{AgentReconnect, Command, Display, ManagedAgent, TerminalId},
    handshake::{
        Capability, Endpoint, Hello, Limits, MAX_PASTE_BYTES, PASTE_PART_BYTES, PASTE_TIMEOUT,
        negotiate,
    },
    local::StateDirectory,
    receipts::{Admission, OperationId, Pool, ReceiptError, Receipts},
    rpc::{self, Outcome, Reply, Request},
    socket::LocalListener,
};
use peer::{Call, Decision, Incoming, Peer, ScreenWork};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io,
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Time allowed for a new interactive Desktop after publication or detach.
pub const GRACE_PERIOD: Duration = Duration::from_secs(60);
const MAX_PEERS: usize = 8;
const DESKTOP_PEER_RESERVE: usize = 2;
const CONTROL_TICK: Duration = Duration::from_millis(20);
const RECEIPT_RETRY: Duration = Duration::from_secs(30);

/// Serve one published endpoint until the interactive grace period expires.
/// Returns after closing the endpoint and joining every connection worker.
pub fn serve(
    listener: LocalListener<'_>,
    state: &StateDirectory,
    endpoint: Endpoint,
    grace: Duration,
) -> io::Result<()> {
    serve_owned(listener, state, endpoint, grace, None, None)
}

/// Serve the local endpoint and supervise its bundled loopback IDE process.
pub fn serve_with_local_ide(
    listener: LocalListener<'_>,
    state: &StateDirectory,
    endpoint: Endpoint,
    grace: Duration,
    binary: &std::path::Path,
) -> io::Result<()> {
    let menu = menu::Menu::start(state.path(), endpoint.boot);
    serve_owned(listener, state, endpoint, grace, Some(binary), menu)
}

fn serve_owned(
    listener: LocalListener<'_>,
    state: &StateDirectory,
    endpoint: Endpoint,
    grace: Duration,
    ide_binary: Option<&std::path::Path>,
    menu: Option<menu::Menu>,
) -> io::Result<()> {
    let ide = ide_binary.and_then(|binary| {
        ide_adapter::Adapter::start(binary, state.path(), endpoint.boot)
            .map_err(|error| eprintln!("session server IDE adapter is unavailable: {error}"))
            .ok()
    });
    listener.set_nonblocking(true)?;
    let hook_listener = listener
        .hooks()
        .and_then(|hooks| {
            hooks.set_nonblocking(true)?;
            Ok(hooks)
        })
        .map_err(|error| eprintln!("session server hook endpoint is unavailable: {error}"))
        .ok();
    let max_peers = MAX_PEERS + usize::from(ide.is_some());
    let (queue, inbox) = mpsc::sync_channel::<Call>(max_peers);
    let mut peers: Vec<Peer> = Vec::new();
    let mut owner = Owner {
        hook_socket: hook_listener
            .as_ref()
            .map(|listener| listener.path().to_owned()),
        state,
        receipts: Receipts::new(endpoint.boot, 5120, 4 * 1024 * 1024, RECEIPT_RETRY)
            .with_reserve(Pool::Control, 64, 128 * 1024)
            .with_reserve(Pool::Input, 4096, 2 * 1024 * 1024),
        endpoint: endpoint.clone(),
        clock: lifetime::Clock::new(state, grace, listener.published_at()),
        interactive: None,
        panel_fence: None,
        opening: None,
        menu_revision: None,
        commands: commands::Commands::new(endpoint.boot),
        lifecycle: commands::Lifecycle::default(),
        terminals: terminals::Terminals::default(),
        ide_enabled: ide_binary.is_some(),
        ide,
        overlays: overlays::Overlays::default(),
        jobs: jobs::Jobs::load(state.path()),
        pending_job: None,
        preparing: None,
        paste: None,
        managed: Vec::new(),
        stopping: None,
    };
    #[cfg(target_os = "macos")]
    let mut power = power::Power::default();
    let run = loop {
        if owner.ide.as_mut().is_some_and(ide_adapter::Adapter::exited) {
            owner.ide = None;
            eprintln!("session server IDE adapter exited; its port will not be replaced");
        }
        if owner.paste.as_ref().is_some_and(|paste| !paste.active()) {
            owner.paste = None;
        }
        owner.overlays.expire();
        owner.reconcile_commands();
        owner.observe_work();
        owner
            .lifecycle
            .capture(&owner.terminals, owner.endpoint.boot);
        #[cfg(target_os = "macos")]
        power.reconcile(owner.stopping.is_none() && owner.terminals.working());
        owner.settle_live();
        if let Some(attachment) = owner.interactive
            && !state
                .qualifies_desktop(attachment.pid, attachment.writer)
                .unwrap_or(false)
        {
            owner.detach(attachment.peer);
            if let Some(peer) = peers.iter().find(|peer| peer.id == attachment.peer) {
                peer.cancel();
            }
        }
        peers.retain(|peer| {
            if peer.ended() {
                owner.detach(peer.id);
                false
            } else {
                true
            }
        });
        owner.settle_job(&peers);
        let now = Instant::now();
        if let Some((peer, expires)) = owner.stopping {
            if now >= expires || !peers.iter().any(|current| current.id == peer) {
                break Ok(());
            }
        } else if owner.clock.poll(state, now) {
            break Ok(());
        }
        if let Some(menu) = &menu
            && owner.stopping.is_none()
        {
            menu.poll(&mut owner, &peers);
            if owner.stopping.is_some() {
                break Ok(());
            }
        }
        let mut accept_error = None;
        for (source, hook_only) in std::iter::once((&listener, false))
            .chain(hook_listener.as_ref().map(|listener| (listener, true)))
        {
            for _ in peers.len()..max_peers {
                match source.accept() {
                    Ok(peer) => {
                        let local_ide = !hook_only
                            && owner.ide.as_ref().is_some_and(|ide| ide.pid() == peer.pid);
                        if peers.len() >= max_peers - DESKTOP_PEER_RESERVE
                            && !local_ide
                            && (hook_only
                                || !state.is_desktop_writer_pid(peer.pid).unwrap_or(false))
                        {
                            continue;
                        }
                        if let Ok(peer) = Peer::start(peer, queue.clone(), hook_only, local_ide) {
                            peers.push(peer);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::PermissionDenied
                                | io::ErrorKind::ConnectionAborted
                                | io::ErrorKind::ConnectionReset
                                | io::ErrorKind::NotConnected
                        ) =>
                    {
                        continue;
                    }
                    Err(error) => {
                        accept_error = Some(error);
                        break;
                    }
                }
            }
        }
        if let Some(error) = accept_error {
            break Err(error);
        }
        let wait = if owner.stopping.is_some() || owner.clock.expired(now) {
            CONTROL_TICK
        } else {
            CONTROL_TICK.min(owner.clock.remaining(now).unwrap_or(CONTROL_TICK))
        };
        if let Ok(call) = inbox.recv_timeout(wait) {
            if owner.stopping.is_none() && owner.clock.poll(state, Instant::now()) {
                break Ok(());
            }
            if Instant::now() >= call.expires {
                continue;
            }
            if let Some(peer) = peers
                .iter_mut()
                .find(|peer| peer.id == call.peer && !peer.ended())
            {
                let decision = match call.request {
                    Incoming::Rpc(request) => owner.dispatch(peer, request, call.expires),
                    Incoming::LaunchChecked(launch, inspected) => {
                        owner.finish_launch(peer, *launch, inspected)
                    }
                    Incoming::LaunchReady(launch, ready) => {
                        Decision::Reply(owner.finish_staged_launch(peer, launch, ready), false)
                    }
                    Incoming::LiveChecked(live, inspected) => {
                        owner.finish_live(peer, *live, inspected, call.expires)
                    }
                    Incoming::TaskChecked(task, reader) => {
                        owner.finish_task(peer, *task, reader, call.expires)
                    }
                    _ if owner.stopping.is_some() => Decision::Hook(503),
                    Incoming::Hook(hook) => hook_reply(owner.terminals.admit_hook(hook, peer.pid)),
                    Incoming::CodexStart(witness) => {
                        let binding = witness.binding;
                        if owner.state.revalidate().is_ok()
                            && owner.terminals.reserve_codex(witness)
                        {
                            Decision::PersistCodex(binding, owner.state.clone())
                        } else {
                            Decision::Hook(403)
                        }
                    }
                    Incoming::CodexEvent(witness, payload, signal) => {
                        hook_reply(owner.terminals.admit_codex_event(witness, payload, signal))
                    }
                    Incoming::CodexPersisted(binding) => {
                        hook_reply(owner.terminals.bind_codex(binding))
                    }
                };
                if let Some((ack, _)) = owner.stopping {
                    if let Some(menu) = &menu {
                        menu.seal();
                    }
                    for peer in &peers {
                        peer.revoke_input();
                        if peer.id != ack {
                            peer.cancel();
                        }
                    }
                }
                if call.response.try_send(decision).is_err()
                    && let Some(peer) = peers.iter().find(|p| p.id == call.peer)
                {
                    owner.detach(peer.id);
                    peer.cancel();
                }
            }
        }
    };
    if let Some(menu) = &menu {
        menu.seal();
    }
    #[cfg(target_os = "macos")]
    drop(power);
    owner.cancel_preparation();
    owner.terminals.clear_views();
    drop(inbox);
    for peer in &peers {
        peer.cancel();
    }
    drop(peers);
    let closed = listener.close();
    let hooks_closed = hook_listener.map_or(Ok(()), LocalListener::close);
    let cleanup = owner.jobs.shutdown(&mut owner.terminals);
    drop(menu);
    run.and(closed).and(hooks_closed).and(cleanup)
}

struct PendingJob {
    peer: Uuid,
    attachment: Uuid,
    operation: OperationId,
    id: rpc::RequestId,
    expires: Instant,
    reserved: Box<jobs::Reserved>,
    reply: mpsc::SyncSender<Reply>,
}

struct Owner<'a> {
    hook_socket: Option<PathBuf>,
    state: &'a StateDirectory,
    endpoint: Endpoint,
    clock: lifetime::Clock,
    interactive: Option<Attachment>,
    panel_fence: Option<PanelFence>,
    opening: Option<menu::Opening>,
    menu_revision: Option<u64>,
    receipts: Receipts,
    lifecycle: commands::Lifecycle,
    commands: commands::Commands,
    terminals: terminals::Terminals,
    ide_enabled: bool,
    ide: Option<ide_adapter::Adapter>,
    overlays: overlays::Overlays,
    jobs: jobs::Jobs,
    pending_job: Option<PendingJob>,
    preparing: Option<work::Preparing>,
    paste: Option<Paste>,
    managed: Vec<PendingDelivery>,
    stopping: Option<(Uuid, Instant)>,
}

struct PanelFence {
    id: Uuid,
    attachment: Uuid,
    terminal: TerminalId,
    connected: peer::ConnectionProof,
}

const PANEL_REVOKED: Failure = (
    rpc::ADMISSION_REFUSED,
    "the source panel no longer permits this operation",
);

struct Paste {
    id: Uuid,
    terminal: TerminalId,
    grant: std::sync::Arc<guild_session::transport::WriteGrant>,
    expires: Instant,
    bytes: Vec<u8>,
    total: usize,
}

impl Paste {
    fn active(&self) -> bool {
        Instant::now() < self.expires && self.grant.is_active()
    }
}

#[derive(Deserialize)]
struct PasteBegin {
    #[serde(flatten)]
    target: Target,
    total: usize,
}

#[derive(Deserialize)]
struct PastePart {
    attachment: Uuid,
    transfer: Uuid,
    offset: usize,
    bytes: String,
}

#[derive(Clone, Copy)]
struct Attachment {
    peer: Uuid,
    pid: u32,
    writer: Uuid,
    work_revision: Option<u64>,
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GuardedStop {
    attachment: Uuid,
    operation: OperationId,
    boot: Uuid,
    inventory_revision: u64,
}

#[derive(Deserialize)]
struct Open {
    attachment: Uuid,
    operation: OperationId,
    command: Command,
    agent: Option<ManagedAgent>,
    record: Option<guild_session::server::commands::Record>,
    previous: Option<AgentReconnect>,
    prompt: Option<String>,
    options: Option<guild_session::server::client::ManagedOptions>,
}

const LAUNCH_EXPIRED: Failure = (
    rpc::ADMISSION_REFUSED,
    "continuation deadline expired before launch",
);

fn launch_budget(deadline_ms: Option<u64>) -> Result<Option<Duration>, Failure> {
    use std::time::{SystemTime, UNIX_EPOCH};
    deadline_ms
        .map(|time| {
            (UNIX_EPOCH + Duration::from_millis(time))
                .duration_since(SystemTime::now())
                .ok()
                .filter(|remaining| !remaining.is_zero())
                .ok_or(LAUNCH_EXPIRED)
        })
        .transpose()
}

impl Open {
    fn deadline_ms(&self) -> Option<u64> {
        self.options.as_ref()?.deadline_ms
    }

    fn retry_target(&self) -> Option<guild_session::server::client::RetryTarget> {
        self.options.as_ref()?.retry
    }

    fn wrapper_prefix(&self) -> Option<&str> {
        self.agent
            .as_ref()
            .filter(|agent| agent.harness != guild_session::HarnessKind::Pi)?;
        let prefix = self.options.as_ref()?.prefix.trim();
        (!prefix.is_empty()).then_some(prefix)
    }

    fn uses_ide(&self) -> bool {
        self.agent
            .as_ref()
            .is_some_and(|agent| agent.harness == guild_session::HarnessKind::Claude)
            && self
                .command
                .program
                .file_name()
                .is_some_and(|name| name == "claude")
    }
}

const IDE_NOT_READY: Failure = (
    rpc::ADMISSION_REFUSED,
    "local IDE adapter is not ready for this Desktop",
);

pub(crate) struct PendingLaunch {
    id: rpc::RequestId,
    open: Open,
    stopped: Option<recovery::Stopped>,
    ide: Option<mpsc::Receiver<()>>,
    claude_hooks: Option<std::path::PathBuf>,
    panel: Option<peer::ConnectionProof>,
}

pub(crate) struct AwaitLaunch {
    id: rpc::RequestId,
    attachment: Uuid,
    operation: OperationId,
    terminal: TerminalId,
    status: std::path::PathBuf,
    deadline_ms: Option<u64>,
    panel: Option<peer::ConnectionProof>,
    opencode: Option<Box<OpenCodeRecheck>>,
}

struct OpenCodeRecheck {
    stopped: recovery::Stopped,
    target: AgentReconnect,
    command: Command,
    options: Option<guild_session::server::client::ManagedOptions>,
    service: Option<guild_terminal::terminal::opencode_service::Witness>,
}

impl AwaitLaunch {
    pub(crate) fn ready(
        &self,
        until: Instant,
        disconnected: impl Fn() -> bool,
    ) -> Result<(), Failure> {
        let now = Instant::now();
        let until =
            launch_budget(self.deadline_ms)?.map_or(until, |remaining| until.min(now + remaining));
        let cancelled = || disconnected() || self.panel.as_ref().is_some_and(|current| !current());
        wait_for_parked_launch(&self.status, until, &cancelled, || {
            if let Some(proof) = &self.opencode {
                let service = proof.stopped.inspect_opencode(
                    &proof.target,
                    &proof.command,
                    proof.options.as_ref(),
                    until,
                    &cancelled,
                )?;
                if service != proof.service {
                    return Err(recovery::UNPROVEN);
                }
            }
            Ok(())
        })
    }
}

fn wait_for_parked_launch(
    status: &std::path::Path,
    until: Instant,
    cancelled: &dyn Fn() -> bool,
    recheck: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    while Instant::now() < until && !cancelled() {
        match std::fs::read(status).as_deref() {
            Ok(b"ready") => {
                recheck()?;
                if cancelled() {
                    return Err(PANEL_REVOKED);
                }
                if Instant::now() >= until {
                    return Err(LAUNCH_EXPIRED);
                }
                return Ok(());
            }
            Ok(b"refused") => return Err(terminals::WRAPPER_REFUSED),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    if cancelled() {
        Err(PANEL_REVOKED)
    } else {
        Err(terminals::WRAPPER_REFUSED)
    }
}

type StartupBoundary = guild_session::codex_transcript::SessionStartBoundary;
type LaunchProof = Result<LaunchWitness, Failure>;

#[derive(Default)]
struct LaunchWitness {
    boundary: Option<StartupBoundary>,
    pi: Option<guild_terminal::terminal::pi_compatible::Prepared>,
    claude: Option<terminals::ClaudeSettings>,
    resume_saved_claude: bool,
    opencode: Option<Box<OpenCodeRecheck>>,
}

impl PendingLaunch {
    pub(crate) fn inspect(&self, until: Instant, disconnected: impl Fn() -> bool) -> LaunchProof {
        let cancelled = || disconnected() || self.panel.as_ref().is_some_and(|current| !current());
        if cancelled() {
            return Err(PANEL_REVOKED);
        }
        let now = Instant::now();
        let until = launch_budget(self.open.deadline_ms())?.map_or(until, |remaining| {
            now + remaining.min(until.saturating_duration_since(now))
        });
        if let Some(ready) = &self.ide {
            let budget = until
                .saturating_duration_since(Instant::now())
                .min(Duration::from_secs(1));
            ready.recv_timeout(budget).map_err(|_| IDE_NOT_READY)?;
        }
        let mut witness = LaunchWitness::default();
        if let Some(hooks) = &self.claude_hooks {
            let command = &self.open.command;
            witness.claude = Some(terminals::ClaudeSettings::prepare(
                &command.args,
                &command.cwd,
                hooks,
            )?);
        }
        if self
            .open
            .agent
            .as_ref()
            .is_some_and(|agent| agent.harness == guild_session::HarnessKind::Pi)
        {
            let command = &self.open.command;
            let path = terminals::launch_path(command.path.as_deref())?;
            witness.pi = guild_terminal::terminal::pi_compatible::Prepared::qualify(
                &command.program,
                &command.cwd,
                &path,
                until,
            );
            if self.open.previous.is_some() && witness.pi.is_none() {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "stopped Pi continuation requires the qualified guarded runtime",
                ));
            }
        }
        if let Some(prefix) = self.open.wrapper_prefix() {
            if prefix.len() > 8192 || prefix.contains('\0') {
                return Err((rpc::ADMISSION_REFUSED, "invalid managed launch prefix"));
            }
            guild_terminal::terminal::launch_prefix::managed_program(prefix)
                .map_err(|reason| (rpc::ADMISSION_REFUSED, reason))?;
        }
        let Some(stopped) = &self.stopped else {
            return Ok(witness);
        };
        let retry_target;
        let target = if let Some(retry) = self.open.retry_target() {
            let agent = self.open.agent.as_ref().expect("qualified retry");
            if !agent.resume {
                witness.resume_saved_claude =
                    stopped.inspect_fresh_retry(&self.open.command, agent, until)?;
                return Ok(witness);
            }
            retry_target = AgentReconnect {
                boot: retry.boot,
                terminal: retry.terminal,
                workspace: agent.workspace,
                harness: agent.harness,
                conversation: agent.conversation.clone().expect("qualified continuation"),
            };
            &retry_target
        } else {
            if !stopped.prefix.is_empty()
                && self
                    .open
                    .options
                    .as_ref()
                    .map(|options| options.prefix.trim())
                    != Some(stopped.prefix.as_str())
            {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "stopped launch cannot verify the required wrapper before replacing the saved screen",
                ));
            }
            self.open.previous.as_ref().expect("qualified source")
        };
        if target.harness == guild_session::HarnessKind::OpenCode {
            let service = stopped.inspect_opencode(
                target,
                &self.open.command,
                self.open.options.as_ref(),
                until,
                &cancelled,
            )?;
            witness.opencode = Some(Box::new(OpenCodeRecheck {
                stopped: stopped.clone(),
                target: target.clone(),
                command: self.open.command.clone(),
                options: self.open.options.clone(),
                service,
            }));
        } else {
            witness.boundary = stopped.inspect(
                target,
                &self.open.command,
                self.open.prompt.is_some(),
                until,
            )?;
        }
        Ok(witness)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveInput {
    attachment: Uuid,
    operation: OperationId,
    target: AgentReconnect,
    epoch: u64,
    prompt: String,
    #[serde(default)]
    restored_pi: bool,
    deadline_ms: Option<u64>,
    fence: Option<Uuid>,
}

impl LiveInput {
    fn intent(&self, verb: &str) -> Vec<u8> {
        let fingerprint = guild_session::resume_handoff::fingerprint(&self.prompt).unwrap();
        serde_json::to_vec(&(
            verb,
            &self.target,
            self.epoch,
            self.restored_pi,
            self.deadline_ms,
            self.fence,
            fingerprint,
        ))
        .unwrap()
    }
}

pub(crate) struct Live {
    id: rpc::RequestId,
    input: LiveInput,
    owner: managed_input::LiveOwner,
}

use guild_terminal::terminal::continuation::ForegroundReader;

pub(crate) struct WrappedTask {
    id: rpc::RequestId,
    input: LiveInput,
    owner: (u32, i32),
}

pub(crate) enum InputPreparation {
    Continuation(Box<Live>),
    Wrapped(Box<WrappedTask>),
}

impl InputPreparation {
    pub(crate) fn inspect(self, until: Instant) -> Incoming {
        match self {
            Self::Continuation(live) => {
                let proof = live.owner.inspect(until);
                Incoming::LiveChecked(live, proof)
            }
            Self::Wrapped(task) => {
                let proof = ForegroundReader::inspect(task.owner, task.input.target.harness, until);
                Incoming::TaskChecked(task, proof)
            }
        }
    }
}

struct PendingDelivery {
    id: rpc::RequestId,
    operation: OperationId,
    terminal: TerminalId,
    grant: std::sync::Arc<guild_session::transport::WriteGrant>,
    expires: Instant,
    task: Option<(u64, u64)>,
    written: bool,
    delivery: PendingInput,
    reply: mpsc::SyncSender<Reply>,
}

enum PendingInput {
    Pty(mpsc::Receiver<guild_terminal::terminal::emulator::InputDelivery>),
    Pi(
        guild_terminal::terminal::pi_delivery::Target,
        mpsc::Receiver<guild_terminal::terminal::pi_delivery::Outcome>,
    ),
}

#[derive(Deserialize)]
struct ReconnectAgent {
    attachment: Uuid,
    #[serde(flatten)]
    target: AgentReconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenAgent {
    attachment: Uuid,
    terminal: TerminalId,
    completion: u64,
}

#[derive(Deserialize)]
struct Notification {
    attachment: Uuid,
    terminal: TerminalId,
    completion: u64,
    operation: OperationId,
}

#[derive(Deserialize)]
struct DesktopProof {
    writer: Uuid,
    boot: Option<Uuid>,
    ticket: Option<Uuid>,
}

#[derive(Deserialize)]
struct AttachmentProof {
    attachment: Uuid,
}

#[derive(Deserialize)]
struct Close {
    #[serde(flatten)]
    target: Target,
    operation: OperationId,
}

#[derive(Deserialize)]
struct Target {
    attachment: Uuid,
    terminal: TerminalId,
}

#[derive(Deserialize)]
struct Next {
    #[serde(flatten)]
    target: Target,
    transfer: Uuid,
    offset: usize,
}

#[derive(Deserialize)]
struct Delta {
    #[serde(flatten)]
    target: Target,
    base: u64,
}

#[derive(Deserialize)]
struct Acknowledge {
    #[serde(flatten)]
    target: Target,
    transfer: Uuid,
    revision: u64,
}

#[derive(Deserialize)]
struct Resize {
    #[serde(flatten)]
    target: Target,
    operation: OperationId,
    geometry: [u16; 2],
    display: Option<Display>,
}

#[derive(Deserialize)]
struct Input {
    #[serde(flatten)]
    target: Target,
    operation: OperationId,
    bytes: String,
}

impl Owner<'_> {
    fn detach(&mut self, peer: Uuid) -> bool {
        if self
            .interactive
            .is_some_and(|attachment| attachment.peer == peer)
        {
            self.interactive = None;
            self.opening = None;
            self.cancel_preparation();
            self.paste = None;
            self.overlays.detach();
            if let Some(ide) = self.ide.as_mut() {
                ide.detach();
            }
            self.terminals.clear_views();
            self.clock.detach(Instant::now());
            true
        } else {
            false
        }
    }

    fn dispatch(&mut self, peer: &mut Peer, request: Request, expires: Instant) -> Decision {
        if self.stopping.is_some() {
            return Decision::Reply(
                answer(
                    request.id,
                    Err((rpc::ADMISSION_REFUSED, "session server is stopping")),
                ),
                true,
            );
        }
        if !peer.greeted {
            let mut capabilities = vec![
                Capability::CommandV1,
                Capability::LifecycleV1,
                Capability::TerminalScreenV1,
                Capability::TerminalDeltaPartsV1,
                Capability::TerminalPastePartsV1,
                Capability::TerminalProxyV1,
                Capability::TerminalPanelV1,
            ];
            if self.hook_socket.is_some() {
                capabilities.extend([Capability::AgentRuntimeV1, Capability::AgentLaunchPolicyV1]);
            }
            let welcome = if request.method == "hello" {
                match serde_json::from_value::<Hello>(request.params) {
                    Ok(hello)
                        if !hello
                            .generations
                            .contains(&guild_session::server::handshake::GENERATION) =>
                    {
                        return Decision::Reply(
                            Reply::error(
                                Some(request.id),
                                rpc::HANDSHAKE_REFUSED,
                                format!("update Guild on machine {}", self.endpoint.machine_label),
                            ),
                            true,
                        );
                    }
                    Ok(hello) => negotiate(
                        &hello,
                        &self.endpoint,
                        &capabilities,
                        &[
                            "session.list",
                            "session.subscribe",
                            "command.runtime",
                            "command.epoch",
                            "command.execute",
                            "command.receipt",
                            "desktop.command",
                            "desktop.settle",
                            "agent.open",
                            "agent.startup",
                            "agent.submit",
                            "agent.send",
                            "agent.sent",
                            "agent.delivery",
                            "agent.receipt",
                            "agent.reconnect",
                            "agent.retry-options",
                            "agent.status",
                            "agent.seen",
                            "agent.notified",
                            "agent.notification",
                            "agent.notification.receipt",
                            "job.start",
                            "job.list",
                            "job.native",
                            "job.archive",
                            "job.archive.receipt",
                            "job.receipt",
                            "job.status",
                            "job.show",
                            "job.hide",
                            "job.close",
                            "job.cancel",
                            "overlay.version",
                            "overlay.text.begin",
                            "overlay.text.part",
                            "overlay.list",
                            "overlay.get",
                            "overlay.show",
                            "overlay.hide",
                            "overlay.close",
                            "ide.status",
                            "ide.poll",
                            "ide.answer",
                            "desktop.attach",
                            "desktop.fence",
                            "desktop.detach",
                            "desktop.activation",
                            "desktop.epoch",
                            "terminal.open",
                            "terminal.panel.open",
                            "terminal.panel.status",
                            "terminal.panel.stop",
                            "terminal.panel.clear",
                            "terminal.close",
                            "terminal.retired",
                            "terminal.resize",
                            "terminal.input",
                            "terminal.paste.begin",
                            "terminal.paste.part",
                            "terminal.attach",
                            "terminal.next",
                            "terminal.ack",
                            "terminal.delta",
                            "terminal.detach",
                            "terminal.effects",
                            "server.work",
                            "server.stop",
                            "server.lifetime",
                            "server.applyLifetime",
                        ],
                    )
                    .map(|welcome| {
                        peer.commands = welcome.capabilities.contains(&Capability::CommandV1);
                        peer.lifecycle = welcome.capabilities.contains(&Capability::LifecycleV1);
                        peer.delta_parts = welcome
                            .capabilities
                            .contains(&Capability::TerminalDeltaPartsV1);
                        peer.paste_parts = welcome
                            .capabilities
                            .contains(&Capability::TerminalPastePartsV1);
                        peer.terminal_proxy =
                            welcome.capabilities.contains(&Capability::TerminalProxyV1);
                        peer.terminal_panel =
                            welcome.capabilities.contains(&Capability::TerminalPanelV1);
                        peer.agent_runtime =
                            welcome.capabilities.contains(&Capability::AgentRuntimeV1);
                        peer.agent_launch_policy = welcome
                            .capabilities
                            .contains(&Capability::AgentLaunchPolicyV1);
                        json!(welcome)
                    })
                    .map_err(|_| (rpc::HANDSHAKE_REFUSED, "incompatible session server hello")),
                    Err(_) => Err((-32602, "invalid hello parameters")),
                }
            } else {
                Err((rpc::HELLO_REQUIRED, "hello must be the first request"))
            };
            peer.greeted = welcome.is_ok();
            return Decision::Reply(answer(request.id, welcome), !peer.greeted);
        }
        let id = request.id;
        let params = request.params;
        let method = request.method.as_str();
        match method {
            "server.lifetime" | "server.applyLifetime" => {
                let checked = (|| {
                    let attachment = self.qualified(peer, parse(params["attachment"].clone())?)?;
                    if parse::<Uuid>(params["boot"].clone())? != self.endpoint.boot {
                        return Err((rpc::NOT_QUALIFIED, "server boot changed"));
                    }
                    Ok(attachment.writer)
                })();
                let writer = match checked {
                    Ok(w) => w,
                    Err(err) => return Decision::Reply(answer(id, Err(err)), false),
                };
                if method == "server.lifetime" {
                    return Decision::Reply(answer(id, Ok(json!(self.clock.saved))), false);
                }
                #[derive(Deserialize)]
                struct Apply {
                    operation: OperationId,
                    saved: guild_session::server::lifetime::Saved,
                }
                let apply: Apply = match parse(params) {
                    Ok(req) => req,
                    Err(err) => return Decision::Reply(answer(id, Err(err)), false),
                };
                let saved = apply.saved;
                let intent = serde_json::to_vec(&(method, self.endpoint.boot, saved)).unwrap();
                let reply = self.mutate(
                    id,
                    writer,
                    apply.operation,
                    &intent,
                    Pool::Control,
                    |owner| {
                        if saved.revision.is_nil() {
                            return Err((-32602, "missing saved revision"));
                        }
                        owner.clock.set(saved, Instant::now());
                        Ok(json!(saved))
                    },
                );
                return Decision::Reply(reply, false);
            }
            "server.stop" => {
                let reply = self.stop(peer, id, params);
                return Decision::Reply(reply, self.stopping.is_some());
            }
            "terminal.open" | "agent.open" | "agent.startup" | "agent.receipt" => {
                return self.open(peer, id, params, method);
            }
            "job.start" | "job.receipt" | "job.archive" | "job.archive.receipt" => {
                return self.start_job(peer, id, params, method, expires);
            }
            "agent.notification" | "agent.notification.receipt" if peer.agent_runtime => {
                return Decision::Reply(
                    self.notify_agent(peer, id, params, method.ends_with(".receipt")),
                    false,
                );
            }
            "agent.send" | "agent.sent" if peer.commands && peer.agent_runtime => {
                return self.send_task(peer, id, params, method == "agent.sent", expires);
            }
            "agent.submit" | "agent.delivery" if peer.agent_runtime => {
                return self.live(peer, id, params, method == "agent.delivery", expires);
            }
            "terminal.panel.open" | "terminal.panel.stop" | "terminal.panel.clear"
                if peer.terminal_panel =>
            {
                return Decision::Reply(self.panel_mutation(peer, id, params, method), false);
            }
            "terminal.resize" => return Decision::Reply(self.resize(peer, id, params), false),
            "terminal.close" => {
                return Decision::Reply(self.close_terminal(peer, id, params), false);
            }
            "terminal.input" => return Decision::Reply(self.input(peer, id, params), false),
            _ => {}
        }
        let result = match method {
            "terminal.retired" => (|| {
                let target: Target = parse(params)?;
                self.qualified(peer, target.attachment)?;
                Ok(json!(self.terminals.closed(target.terminal)))
            })(),
            "desktop.fence" => self.register_panel_fence(peer, params),
            "overlay.version" => (|| {
                let proof: AttachmentProof = parse(params)?;
                self.qualified(peer, proof.attachment)?;
                Ok(json!(self.overlays.revision()))
            })(),
            "overlay.text.begin" | "overlay.text.part" | "overlay.list" | "overlay.get"
            | "overlay.show" | "overlay.hide" | "overlay.close" => (|| {
                let attachment = parse(params["attachment"].clone())?;
                self.qualified(peer, attachment)?;
                let result = self.overlays.request(method, params, &mut self.terminals)?;
                if matches!(method, "overlay.show" | "overlay.hide" | "overlay.close") {
                    self.jobs.sync_presentation(&self.overlays);
                }
                Ok(result)
            })(),
            "job.native" => (|| {
                let access: jobs::NativeAccess = parse(params)?;
                self.qualified(peer, access.attachment)?;
                self.jobs
                    .native(access, &mut self.terminals, &mut self.overlays)
            })(),
            "job.list" => (|| {
                let proof: AttachmentProof = parse(params.clone())?;
                self.qualified(peer, proof.attachment)?;
                let since = parse(params["since"].clone())?;
                let offset = parse(params["offset"].clone())?;
                Ok(json!(self.jobs.page(since, offset)))
            })(),
            "job.status" | "job.show" | "job.hide" | "job.close" | "job.cancel" => (|| {
                let request: jobs::Access = parse(params)?;
                self.qualified(peer, request.attachment)?;
                self.jobs
                    .access(method, request, &mut self.terminals, &mut self.overlays)
            })(),
            "ide.bridge" => self.poll_ide_adapter(peer, params),
            "ide.status" | "ide.poll" | "ide.answer" => self.desktop_ide(peer, method, params),
            "terminal.panel.status" if peer.terminal_panel => (|| {
                let target = self.panel_target(peer, &params)?;
                Ok(json!(self.terminals.panel_status(target)?))
            })(),
            "terminal.attach" => return screen(id, self.subscribe(peer, params)),
            "terminal.next" => return screen(id, self.next(peer, params)),
            "terminal.delta" => return screen(id, self.delta(peer, params)),
            "terminal.detach" => self.unsubscribe(peer, params),
            "terminal.paste.begin" if peer.paste_parts => self.begin_paste(peer, params),
            "terminal.paste.part" if peer.paste_parts => self.paste_part(peer, params),
            "terminal.ack" => self.acknowledge(peer, params),
            "terminal.effects" => self.effects(peer, params),
            "agent.retry-options" if peer.agent_launch_policy => (|| {
                #[derive(Deserialize)]
                struct Request {
                    attachment: Uuid,
                    target: guild_session::server::client::RetryTarget,
                }
                let Request { attachment, target } = parse(params)?;
                self.qualified(peer, attachment)?;
                if self.endpoint.boot != target.boot {
                    return Err(recovery::UNPROVEN);
                }
                Ok(json!(self.terminals.retry_options(target.terminal)?))
            })(),
            "agent.reconnect" if peer.agent_runtime => (|| {
                let ReconnectAgent { attachment, target } = parse(params)?;
                self.qualified(peer, attachment)?;
                if self.endpoint.boot != target.boot {
                    return Err((rpc::TERMINAL_NOT_FOUND, "managed runtime is not available"));
                }
                Ok(json!(self.terminals.reconnect_agent(&target)?))
            })(),
            "agent.status" if peer.agent_runtime => {
                Ok(json!(self.terminals.agents(self.endpoint.boot)))
            }
            "agent.seen" | "agent.notified" if peer.agent_runtime => {
                self.advance_agent_cursor(peer, params, method == "agent.notified")
            }
            "server.work" => (|| {
                let proof: AttachmentProof = parse(params)?;
                self.qualified(peer, proof.attachment)?;
                let cut = self.work()?;
                self.interactive.as_mut().unwrap().work_revision = Some(cut.inventory_revision);
                Ok(json!(cut))
            })(),
            "session.list" => Ok(self.terminals.inventory(self.endpoint.boot)),
            "session.subscribe" if peer.lifecycle => self.lifecycle.next(params),
            "command.runtime" if peer.commands => self.runtime_command(params),
            "command.epoch" | "command.execute" | "command.receipt" if peer.commands => {
                self.command(method, params)
            }
            "desktop.command" | "desktop.settle" if peer.commands => {
                self.desktop_command(peer, method, params)
            }
            "desktop.activation" => (|| {
                #[derive(Deserialize)]
                struct Poll {
                    attachment: Uuid,
                    ack: Option<Uuid>,
                }
                let poll: Poll = parse(params)?;
                self.qualified(peer, poll.attachment)?;
                Ok(self.activation(poll.attachment, poll.ack))
            })(),
            "desktop.attach" => self.attach(peer, params),
            "desktop.epoch" => self.refresh_epoch(peer, params),
            "desktop.detach" => {
                if self.detach(peer.id) {
                    return Decision::Reply(answer(id, Ok(Value::Null)), true);
                } else {
                    Err((rpc::NOT_QUALIFIED, "connection has no Desktop attachment"))
                }
            }
            _ => Err((-32601, "method unavailable on this session server")),
        };
        Decision::Reply(answer(id, result), false)
    }

    fn poll_ide_adapter(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let request: guild_session::server::ide::Exchange = parse(params)?;
        let ide = self
            .ide
            .as_mut()
            .filter(|ide| ide.pid() == peer.pid && request.boot == self.endpoint.boot)
            .ok_or((
                rpc::NOT_QUALIFIED,
                "connection is not the session server's IDE adapter",
            ))?;
        let attachment = self
            .interactive
            .filter(|attachment| {
                self.state
                    .qualifies_desktop(attachment.pid, attachment.writer)
                    .unwrap_or(false)
            })
            .map(|attachment| attachment.id);
        if attachment.is_none() {
            ide.detach();
        }
        let response = ide.exchange(request, attachment)?;
        peer.mark_attached();
        Ok(json!(response))
    }

    fn desktop_ide(&mut self, peer: &Peer, method: &str, params: Value) -> Result<Value, Failure> {
        let proof: AttachmentProof = parse(params.clone())?;
        self.qualified(peer, proof.attachment)?;
        let ide = self.ide.as_mut().ok_or((
            rpc::ADMISSION_REFUSED,
            "session server IDE adapter is unavailable",
        ))?;
        match method {
            "ide.status" => Ok(json!({"port": ide.port(), "ready": ide.ready(proof.attachment)})),
            "ide.poll" => Ok(json!({"events": ide.poll().into_iter().collect::<Vec<_>>()})),
            "ide.answer" => {
                ide.answer(parse(params)?)?;
                Ok(json!(true))
            }
            _ => unreachable!(),
        }
    }

    fn send_task(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        params: Value,
        lookup: bool,
        expires: Instant,
    ) -> Decision {
        let prepare = (|| {
            let input: LiveInput = parse(params)?;
            let attachment = self.qualified(peer, input.attachment)?;
            if input.restored_pi
                || input.target.boot != self.endpoint.boot
                || guild_session::resume_handoff::validate("send", &input.prompt).is_err()
            {
                return Err(managed_input::NOT_READY);
            }
            let intent = input.intent("agent.send");
            let receipt =
                self.receipts
                    .lookup(attachment.writer, input.operation, &intent, Instant::now());
            if lookup || !matches!(receipt, Ok(Admission::New)) {
                return Ok(Decision::Reply(recorded(id.clone(), receipt), false));
            }
            if self.overlays.covers(input.target.terminal.session) {
                return Err(overlays::COVERED);
            }
            if input.target.harness == guild_session::HarnessKind::Pi {
                return Ok(self.admit_pi(peer, id.clone(), input, true, expires));
            }
            if let Ok(entry) = self.terminals.get(input.target.terminal)
                && let Some(owner) = entry.wrapped_reader(&input.target, input.epoch)
            {
                return Ok(Decision::PrepareInput(InputPreparation::Wrapped(Box::new(
                    WrappedTask {
                        id: id.clone(),
                        input,
                        owner,
                    },
                ))));
            }
            Ok(self.admit_task(peer, id.clone(), input, None, expires))
        })();
        prepare.unwrap_or_else(|error| Decision::Reply(answer(id, Err(error)), false))
    }

    fn finish_task(
        &mut self,
        peer: &Peer,
        task: WrappedTask,
        reader: Option<ForegroundReader>,
        expires: Instant,
    ) -> Decision {
        self.admit_task(peer, task.id, task.input, reader, expires)
    }

    fn admit_task(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        input: LiveInput,
        reader: Option<ForegroundReader>,
        expires: Instant,
    ) -> Decision {
        let admit = (|| {
            let attachment = self.qualified(peer, input.attachment)?;
            if self.stopping.is_some() {
                return Err(managed_input::NOT_READY);
            }
            if self.overlays.covers(input.target.terminal.session) {
                return Err(overlays::COVERED);
            }
            let admission = self.receipts.admit_from(
                Pool::Input,
                attachment.writer,
                input.operation,
                &input.intent("agent.send"),
                1024,
                Instant::now(),
            );
            if !matches!(admission, Ok(Admission::New)) {
                return Ok(Decision::Reply(recorded(id.clone(), admission), false));
            }
            let terminal = input.target.terminal;
            let delivery = (|| {
                let grant = self.panel_write_grant(peer, &input)?;
                let (delivery, starts) = self.terminals.get(terminal)?.write_task(
                    &input.target,
                    &input.prompt,
                    input.epoch,
                    grant.clone(),
                    reader,
                )?;
                Ok((delivery, starts, grant))
            })();
            match delivery {
                Ok((delivery, starts, grant)) => {
                    let (reply, wait) = mpsc::sync_channel(1);
                    self.terminals.revision += 1;
                    self.managed.push(PendingDelivery {
                        id: id.clone(),
                        operation: input.operation,
                        terminal,
                        grant,
                        expires,
                        delivery: PendingInput::Pty(delivery),
                        reply,
                        task: Some((starts, input.epoch)),
                        written: false,
                    });
                    Ok(Decision::WaitReceipt(wait))
                }
                Err(error) => Ok(Decision::Reply(
                    self.finish_mutation(id.clone(), input.operation, Err(error)),
                    false,
                )),
            }
        })();
        admit.unwrap_or_else(|error| Decision::Reply(answer(id, Err(error)), false))
    }

    fn panel_write_grant(
        &mut self,
        peer: &Peer,
        input: &LiveInput,
    ) -> Result<std::sync::Arc<guild_session::transport::WriteGrant>, Failure> {
        let panel = self.take_panel_fence(input.fence, input.attachment, input.target.terminal)?;
        let deadline =
            launch_budget(input.deadline_ms)?.map(|remaining| Instant::now() + remaining);
        let grant =
            guild_session::transport::WriteGrant::new().map_err(|_| managed_input::NOT_READY)?;
        let grant = std::sync::Arc::new(grant.qualified(std::sync::Arc::new(move || {
            deadline.is_none_or(|until| Instant::now() < until)
                && panel.as_ref().is_none_or(|current| current())
        })));
        peer.register_grant(&grant)
            .then_some(grant)
            .ok_or(managed_input::NOT_READY)
    }

    fn admit_pi(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        input: LiveInput,
        ordinary: bool,
        expires: Instant,
    ) -> Decision {
        use guild_terminal::terminal::pi_delivery;

        let admit = (|| {
            let attachment = self.qualified(peer, input.attachment)?;
            let native_deadline = if let Some(millis) = input.deadline_ms {
                use std::time::{SystemTime, UNIX_EPOCH};
                let now = Instant::now();
                let wall = UNIX_EPOCH
                    .checked_add(Duration::from_millis(millis))
                    .ok_or(managed_input::NOT_READY)?;
                let remaining = wall
                    .duration_since(SystemTime::now())
                    .map_err(|_| managed_input::NOT_READY)?;
                now + remaining.min(expires.saturating_duration_since(now))
            } else {
                expires
            }
            .min(expires - Duration::from_millis(100));
            if self.stopping.is_some() || Instant::now() >= native_deadline {
                return Err(managed_input::NOT_READY);
            }
            let terminal = input.target.terminal;
            if self.overlays.covers(terminal.session) {
                return Err(overlays::COVERED);
            }
            let grant = std::sync::Arc::new(
                guild_session::transport::WriteGrant::new()
                    .map_err(|_| managed_input::NOT_READY)?,
            );
            if !peer.register_grant(&grant) {
                return Err(managed_input::NOT_READY);
            }
            let connected = peer
                .input_connection()
                .map_err(|_| managed_input::NOT_READY)?;
            let method = if ordinary {
                "agent.send"
            } else {
                "agent.submit"
            };
            let admission = self.receipts.admit_from(
                Pool::Input,
                attachment.writer,
                input.operation,
                &input.intent(method),
                1024,
                Instant::now(),
            );
            if !matches!(admission, Ok(Admission::New)) {
                return Ok(Decision::Reply(recorded(id.clone(), admission), false));
            }
            let panel = match self.take_panel_fence(input.fence, attachment.id, terminal) {
                Ok(panel) => panel,
                Err(error) => {
                    return Ok(Decision::Reply(
                        self.finish_mutation(id.clone(), input.operation, Err(error)),
                        false,
                    ));
                }
            };
            let destination = match self.terminals.get(terminal).and_then(|entry| {
                entry.reserve_pi_input(
                    &input.target,
                    input.epoch,
                    ordinary,
                    input.restored_pi,
                    grant.clone(),
                )
            }) {
                Ok(destination) => destination,
                Err(error) => {
                    return Ok(Decision::Reply(
                        self.finish_mutation(id.clone(), input.operation, Err(error)),
                        false,
                    ));
                }
            };
            let (reply, wait) = mpsc::sync_channel(1);
            let (outcome_tx, delivery) = mpsc::channel();
            self.terminals.revision += 1;
            self.managed.push(PendingDelivery {
                id: id.clone(),
                operation: input.operation,
                terminal,
                grant: grant.clone(),
                expires,
                task: None,
                written: false,
                delivery: PendingInput::Pi(destination.target.clone(), delivery),
                reply,
            });
            Ok(Decision::DeliverPi(
                Box::new(move || {
                    let outcome = pi_delivery::submit_qualified(
                        &destination.target,
                        &input.operation.nonce().to_string(),
                        &input.prompt,
                        destination
                            .restored_leaf
                            .as_ref()
                            .map(|leaf| leaf.as_deref()),
                        native_deadline,
                        pi_delivery::Guard {
                            grant: &grant,
                            pid: destination.pid,
                            current: &|| {
                                connected()
                                    && panel.as_ref().is_none_or(|current| current())
                                    && destination.current()
                            },
                        },
                    );
                    let _ = outcome_tx.send(outcome);
                }),
                wait,
            ))
        })();
        admit.unwrap_or_else(|error| Decision::Reply(answer(id, Err(error)), false))
    }

    fn live(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        params: Value,
        receipt_only: bool,
        expires: Instant,
    ) -> Decision {
        let reply = |id, result| Decision::Reply(answer(id, result), false);
        let input: LiveInput = match parse(params) {
            Ok(input) => input,
            Err(error) => return reply(id, Err(error)),
        };
        let attachment = match self.qualified(peer, input.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return reply(id, Err(error)),
        };
        if guild_session::resume_handoff::validate("live", &input.prompt).is_err() {
            return reply(id, Err((-32602, "invalid managed input")));
        }
        if input.target.boot != self.endpoint.boot
            || input.restored_pi && input.target.harness != guild_session::HarnessKind::Pi
        {
            return reply(id, Err(managed_input::NOT_READY));
        }
        let receipt = self.receipts.inspect(
            attachment.writer,
            input.operation,
            &input.intent("agent.submit"),
            Instant::now(),
        );
        if receipt_only || !matches!(receipt, Err(ReceiptError::UnknownOutcome)) {
            return Decision::Reply(recorded(id, receipt), false);
        }
        if input.target.harness == guild_session::HarnessKind::Pi {
            return self.admit_pi(peer, id, input, false, expires);
        }
        match self
            .terminals
            .get(input.target.terminal)
            .and_then(|entry| entry.live_owner(&input.target, input.epoch))
        {
            Ok(_) if self.overlays.covers(input.target.terminal.session) => {
                reply(id, Err(overlays::COVERED))
            }
            Ok(owner) => Decision::PrepareInput(InputPreparation::Continuation(Box::new(Live {
                id,
                input,
                owner,
            }))),
            Err(error) => reply(id, Err(error)),
        }
    }

    fn finish_live(
        &mut self,
        peer: &Peer,
        live: Live,
        proof: Result<StartupBoundary, Failure>,
        expires: Instant,
    ) -> Decision {
        let Live { id, input, owner } = live;
        let boundary = match proof {
            Ok(boundary) => boundary,
            Err(error) => return Decision::Reply(answer(id, Err(error)), false),
        };
        let prepared = (|| {
            let attachment = self.qualified(peer, input.attachment)?;
            if self.stopping.is_some() || input.target.boot != self.endpoint.boot {
                return Err(managed_input::NOT_READY);
            }
            if self.overlays.covers(input.target.terminal.session) {
                return Err(overlays::COVERED);
            }
            let entry = self.terminals.get(input.target.terminal)?;
            if entry.live_owner(&input.target, input.epoch)? != owner {
                return Err(managed_input::NOT_READY);
            }
            Ok(attachment)
        })();
        let attachment = match prepared {
            Ok(value) => value,
            Err(error) => return Decision::Reply(answer(id, Err(error)), false),
        };
        let admission = self.receipts.admit_from(
            Pool::Input,
            attachment.writer,
            input.operation,
            &input.intent("agent.submit"),
            1024,
            Instant::now(),
        );
        if !matches!(admission, Ok(Admission::New)) {
            return Decision::Reply(recorded(id, admission), false);
        }
        let delivery = (|| {
            let grant = self.panel_write_grant(peer, &input)?;
            let delivery = self.terminals.get(input.target.terminal)?.write_managed(
                &input.prompt,
                input.epoch,
                &owner,
                boundary,
                grant.clone(),
            )?;
            Ok((delivery, grant))
        })();
        match delivery {
            Ok((delivery, grant)) => {
                let (reply, wait) = mpsc::sync_channel(1);
                self.terminals.revision += 1;
                self.managed.push(PendingDelivery {
                    task: None,
                    written: false,
                    id,
                    operation: input.operation,
                    terminal: input.target.terminal,
                    grant,
                    expires,
                    delivery: PendingInput::Pty(delivery),
                    reply,
                });
                Decision::WaitReceipt(wait)
            }
            Err(error) => {
                Decision::Reply(self.finish_mutation(id, input.operation, Err(error)), false)
            }
        }
    }

    fn settle_live(&mut self) {
        use guild_terminal::terminal::emulator::InputDelivery;
        let mut index = 0;
        while index < self.managed.len() {
            let pending = &mut self.managed[index];
            let delivery = match &pending.delivery {
                PendingInput::Pty(delivery) => delivery,
                PendingInput::Pi(target, delivery) => {
                    use guild_terminal::terminal::pi_delivery::Outcome;
                    let outcome = match delivery.try_recv() {
                        Ok(outcome) => outcome,
                        Err(mpsc::TryRecvError::Empty) if Instant::now() < pending.expires => {
                            index += 1;
                            continue;
                        }
                        Err(_) => {
                            pending.grant.revoke();
                            delivery
                                .try_recv()
                                .unwrap_or(Outcome::Uncertain { admitted: false })
                        }
                    };
                    if self
                        .terminals
                        .get(pending.terminal)
                        .is_ok_and(|terminal| terminal.settle_pi_input(target, outcome))
                    {
                        self.terminals.board.report(pending.terminal.session, None);
                        self.terminals.agent_revision += 1;
                    }
                    let pending = self.managed.swap_remove(index);
                    self.terminals.revision += 1;
                    let result = Ok(json!({"delivery":"pi", "outcome":outcome}));
                    let reply = self.finish_mutation(pending.id, pending.operation, result);
                    let _ = pending.reply.try_send(reply);
                    continue;
                }
            };
            let mut outcome = if pending.written {
                InputDelivery::Written
            } else {
                match delivery.try_recv() {
                    Ok(outcome) => outcome,
                    Err(mpsc::TryRecvError::Empty) if Instant::now() < pending.expires => {
                        index += 1;
                        continue;
                    }
                    Err(_) => {
                        pending.grant.revoke();
                        delivery.try_recv().unwrap_or(InputDelivery::Uncertain)
                    }
                }
            };
            if outcome == InputDelivery::Written
                && let Some((starts, epoch)) = pending.task
                && !self
                    .terminals
                    .get(pending.terminal)
                    .is_ok_and(|t| t.task_began(starts, epoch))
            {
                if Instant::now() < pending.expires {
                    pending.written = true;
                    index += 1;
                    continue;
                }
                outcome = InputDelivery::Uncertain;
            }
            let pending = self.managed.swap_remove(index);
            self.terminals.revision += 1;
            if let Ok(terminal) = self.terminals.get(pending.terminal) {
                terminal.settle_managed(outcome);
            }
            let result = match outcome {
                InputDelivery::Written => Ok(json!({"delivery":"written"})),
                InputDelivery::Refused => Err(managed_input::NOT_READY),
                InputDelivery::Uncertain => Ok(json!({"delivery":"uncertain"})),
            };
            let reply = self.finish_mutation(pending.id, pending.operation, result);
            let _ = pending.reply.try_send(reply);
        }
    }

    fn start_job(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        params: Value,
        method: &str,
        expires: Instant,
    ) -> Decision {
        enum Launch {
            Start(Box<jobs::Start>),
            Archive(jobs::Archive),
        }
        let reply = |message| Decision::Reply(message, false);
        let parsed = if method.starts_with("job.archive") {
            parse(params).map(Launch::Archive)
        } else {
            parse(params).map(|start| Launch::Start(Box::new(start)))
        };
        let request = match parsed {
            Ok(request) => request,
            Err(error) => return reply(answer(id, Err(error))),
        };
        let (attachment, operation, intent) = match &request {
            Launch::Start(request) => (
                request.attachment,
                request.operation,
                serde_json::to_vec(&(
                    "job.start",
                    request.scope,
                    &request.spec,
                    &request.context,
                    &request.proxy,
                ))
                .unwrap(),
            ),
            Launch::Archive(request) => (
                request.attachment,
                request.operation,
                serde_json::to_vec(&("job.archive", &request.request)).unwrap(),
            ),
        };
        let writer = match self.qualified(peer, attachment) {
            Ok(attachment) => attachment.writer,
            Err(error) => return reply(answer(id, Err(error))),
        };
        let now = Instant::now();
        let prior = self.receipts.inspect(writer, operation, &intent, now);
        if method.ends_with(".receipt") || !matches!(prior, Err(ReceiptError::UnknownOutcome)) {
            return reply(self.job_outcome(recorded(id, prior)));
        }
        if self.pending_job.is_some() {
            return reply(answer(
                id,
                Err((
                    rpc::ADMISSION_REFUSED,
                    "another terminal job is being reserved",
                )),
            ));
        }
        match self
            .receipts
            .admit_from(Pool::Ordinary, writer, operation, &intent, 1024, now)
        {
            Ok(Admission::New) => {}
            prior => {
                let recorded = recorded(id, prior);
                return reply(self.job_outcome(recorded));
            }
        }
        let launch = match request {
            Launch::Start(start) => self.jobs.reserve(&mut self.terminals, *start),
            Launch::Archive(archive) => {
                self.jobs
                    .archive(&mut self.terminals, &mut self.overlays, archive)
            }
        };
        let result = match launch {
            Ok(jobs::Launch::Reserved(reserved)) => {
                let (send, receive) = mpsc::sync_channel(1);
                self.pending_job = Some(PendingJob {
                    peer: peer.id,
                    attachment,
                    operation,
                    id,
                    expires,
                    reserved,
                    reply: send,
                });
                return Decision::WaitReceipt(receive);
            }
            Ok(jobs::Launch::Existing(job)) => Ok(json!(job)),
            Err(error) => Err(error),
        };
        let finished = self.finish_mutation(id, operation, result);
        reply(self.job_outcome(finished))
    }

    fn settle_job(&mut self, peers: &[Peer]) {
        let Some(pending) = &self.pending_job else {
            return;
        };
        let saved = match pending.reserved.saved.try_recv() {
            Ok(result) => result.is_ok(),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => false,
        };
        let pending = self.pending_job.take().expect("checked pending job");
        let admitted = self.stopping.is_none()
            && Instant::now() < pending.expires
            && peers
                .iter()
                .find(|peer| peer.id == pending.peer)
                .is_some_and(|peer| self.qualified(peer, pending.attachment).is_ok());
        let result = self
            .jobs
            .settle_launch(
                &mut self.terminals,
                &mut self.overlays,
                &self.endpoint.machine_label,
                *pending.reserved,
                saved,
                admitted,
            )
            .map(|job| json!(job));
        let finished = self.finish_mutation(pending.id, pending.operation, result);
        let _ = pending.reply.try_send(self.job_outcome(finished));
    }

    fn job_outcome(&self, reply: Reply) -> Reply {
        match reply.outcome {
            Outcome::Success { result } => answer(
                reply.id.expect("job response has a request ID"),
                parse(result).and_then(|job| self.jobs.view(job)),
            ),
            _ => reply,
        }
    }

    fn notify_agent(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        params: Value,
        receipt: bool,
    ) -> Reply {
        let notice: Notification = match parse(params) {
            Ok(notice) => notice,
            Err(error) => return answer(id, Err(error)),
        };
        let writer = match self.qualified(peer, notice.attachment) {
            Ok(attachment) => attachment.writer,
            Err(error) => return answer(id, Err(error)),
        };
        let intent =
            serde_json::to_vec(&("agent.notification", notice.terminal, notice.completion))
                .unwrap();
        if receipt {
            return recorded(
                id,
                self.receipts
                    .inspect(writer, notice.operation, &intent, Instant::now()),
            );
        }
        self.mutate(
            id,
            writer,
            notice.operation,
            &intent,
            Pool::Control,
            |owner| {
                Ok(json!(owner.terminals.advance_agent_cursor(
                    notice.terminal,
                    notice.completion,
                    true
                )?))
            },
        )
    }

    fn advance_agent_cursor(
        &mut self,
        peer: &Peer,
        params: Value,
        notified: bool,
    ) -> Result<Value, Failure> {
        let seen: SeenAgent = parse(params)?;
        self.qualified(peer, seen.attachment)?;
        Ok(json!(self.terminals.advance_agent_cursor(
            seen.terminal,
            seen.completion,
            notified
        )?))
    }

    fn register_panel_fence(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let target: Target = parse(params)?;
        let owner = self
            .interactive
            .filter(|owner| {
                owner.id == target.attachment
                    && owner.peer != peer.id
                    && self
                        .state
                        .qualifies_desktop(peer.pid, owner.writer)
                        .unwrap_or(false)
            })
            .ok_or(PANEL_REVOKED)?;
        if !peer.connected()
            || self
                .panel_fence
                .as_ref()
                .is_some_and(|fence| fence.attachment == owner.id && (fence.connected)())
        {
            return Err(PANEL_REVOKED);
        }
        let id = Uuid::new_v4();
        self.panel_fence = Some(PanelFence {
            id,
            attachment: owner.id,
            terminal: target.terminal,
            connected: peer.input_connection().map_err(|_| PANEL_REVOKED)?,
        });
        peer.mark_attached();
        Ok(json!({"fence": id}))
    }

    fn take_panel_fence(
        &mut self,
        id: Option<Uuid>,
        attachment: Uuid,
        terminal: TerminalId,
    ) -> Result<Option<peer::ConnectionProof>, Failure> {
        let Some(id) = id else { return Ok(None) };
        let matches = self.panel_fence.as_ref().is_some_and(|fence| {
            fence.id == id && fence.attachment == attachment && fence.terminal == terminal
        });
        if !matches {
            return Err(PANEL_REVOKED);
        }
        let connected = self.panel_fence.take().expect("matched fence").connected;
        if !connected() {
            return Err(PANEL_REVOKED);
        }
        Ok(Some(connected))
    }

    fn qualified(&self, peer: &Peer, id: Uuid) -> Result<Attachment, Failure> {
        self.interactive
            .filter(|attachment| {
                attachment.peer == peer.id
                    && attachment.id == id
                    && self
                        .state
                        .qualifies_desktop(peer.pid, attachment.writer)
                        .unwrap_or(false)
                    && peer.connected()
            })
            .ok_or((
                rpc::NOT_QUALIFIED,
                "connection has no current Desktop attachment",
            ))
    }

    fn subscribe(&mut self, peer: &Peer, params: Value) -> Result<ScreenWork, Failure> {
        let target: Target = parse(params)?;
        self.qualified(peer, target.attachment)?;
        let entry = self.terminals.get(target.terminal)?;
        let source = entry.emulator.render_source();
        Ok(entry
            .view
            .get_or_insert_with(Default::default)
            .begin(source))
    }

    fn unsubscribe(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let target: Target = parse(params)?;
        self.qualified(peer, target.attachment)?;
        self.terminals.get(target.terminal)?.view = None;
        Ok(Value::Null)
    }

    fn refresh_epoch(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let proof: AttachmentProof = parse(params)?;
        let attachment = self.qualified(peer, proof.attachment)?;
        let (epoch, admission) = self
            .receipts
            .issue_with_lifetime(attachment.writer, Instant::now(), peer::IO_TIMEOUT * 2)
            .map_err(|_| (rpc::ADMISSION_REFUSED, "admission unavailable"))?;
        Ok(
            json!({"epoch":epoch, "retry_ms":RECEIPT_RETRY.as_millis(), "admission_ms": admission.as_millis()}),
        )
    }

    fn panel_target(&self, peer: &Peer, params: &Value) -> Result<TerminalId, Failure> {
        self.qualified(peer, parse(params["attachment"].clone())?)?;
        if parse::<Uuid>(params["boot"].clone())? != self.endpoint.boot {
            return Err((rpc::NOT_QUALIFIED, "server boot changed"));
        }
        parse(params["terminal"].clone())
    }

    fn panel_mutation(
        &mut self,
        peer: &Peer,
        id: rpc::RequestId,
        mut params: Value,
        method: &str,
    ) -> Reply {
        use guild_session::server::client::PanelLaunch;
        let request = (|| {
            let target = self.panel_target(peer, &params)?;
            let attachment = parse(params["attachment"].take())?;
            let writer = self.qualified(peer, attachment)?.writer;
            let operation = parse(params["operation"].take())?;
            let fields = params.as_object_mut().expect("qualified panel parameters");
            fields.remove("attachment");
            fields.remove("operation");
            let intent =
                serde_json::to_vec(&(method, &params)).expect("serializable panel request");
            Ok((
                writer,
                operation,
                target,
                guild_session::server::receipts::intent_digest(&intent),
            ))
        })();
        let (writer, operation, target, intent) = match request {
            Ok(request) => request,
            Err(error) => return answer(id, Err(error)),
        };
        let pool = if method == "terminal.panel.open" {
            Pool::Ordinary
        } else {
            Pool::Control
        };
        self.mutate(id, writer, operation, &intent, pool, |owner| match method {
            "terminal.panel.open" => {
                let launch: PanelLaunch = parse(params)?;
                if launch.command.proxy.is_some() && !peer.terminal_proxy {
                    return Err((
                        rpc::ADMISSION_REFUSED,
                        "terminal proxy policy was not negotiated",
                    ));
                }
                owner
                    .terminals
                    .open_panel(launch, &owner.endpoint.machine_label)?;
                Ok(json!({"terminal":target}))
            }
            "terminal.panel.stop" => {
                owner.terminals.stop_panel(target)?;
                Ok(json!({}))
            }
            _ => {
                owner.terminals.clear_panel(target)?;
                Ok(json!({}))
            }
        })
    }

    fn close_terminal(&mut self, peer: &Peer, id: rpc::RequestId, params: Value) -> Reply {
        let close: Close = match parse(params) {
            Ok(close) => close,
            Err(error) => return answer(id, Err(error)),
        };
        let attachment = match self.qualified(peer, close.target.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return answer(id, Err(error)),
        };
        let intent = serde_json::to_vec(&("terminal.close", close.target.terminal)).unwrap();
        self.mutate(
            id,
            attachment.writer,
            close.operation,
            &intent,
            Pool::Control,
            |owner| {
                owner.terminals.close(close.target.terminal)?;
                Ok(json!({"closing":true}))
            },
        )
    }

    fn next(&mut self, peer: &Peer, params: Value) -> Result<ScreenWork, Failure> {
        let next: Next = parse(params)?;
        self.qualified(peer, next.target.attachment)?;
        let view = self
            .terminals
            .get(next.target.terminal)?
            .view
            .as_ref()
            .ok_or(viewing::RESYNC)?;
        Ok(view.next(next.transfer, next.offset))
    }

    fn acknowledge(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let ack: Acknowledge = parse(params)?;
        self.qualified(peer, ack.target.attachment)?;
        let entry = self.terminals.get(ack.target.terminal)?;
        entry.view.as_mut().ok_or(viewing::RESYNC)?.acknowledge(
            peer,
            ack.transfer,
            ack.revision,
            &entry.emulator,
        )
    }

    fn effects(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let target: Target = parse(params)?;
        self.qualified(peer, target.attachment)?;
        let entry = self.terminals.get(target.terminal)?;
        let grant = entry
            .view
            .as_ref()
            .and_then(|view| view.grant(entry.emulator.surface_epoch()))
            .ok_or(viewing::RESYNC)?;
        Ok(json!(entry.emulator.screen_effects(&grant)))
    }

    fn delta(&mut self, peer: &Peer, params: Value) -> Result<ScreenWork, Failure> {
        let delta: Delta = parse(params)?;
        self.qualified(peer, delta.target.attachment)?;
        let entry = self.terminals.get(delta.target.terminal)?;
        let result = entry.view.as_ref().ok_or(viewing::RESYNC)?.delta(
            &entry.emulator,
            delta.base,
            peer.delta_parts,
        );
        if result.is_err() {
            entry.view = None;
        }
        result
    }

    fn resize(&mut self, peer: &Peer, id: rpc::RequestId, params: Value) -> Reply {
        let resize: Resize = match parse(params) {
            Ok(resize) => resize,
            Err(error) => return answer(id, Err(error)),
        };
        let attachment = match self.qualified(peer, resize.target.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return answer(id, Err(error)),
        };
        if !terminals::valid_geometry(resize.geometry)
            || resize
                .display
                .as_ref()
                .is_some_and(|display| !terminals::valid_display(display))
        {
            return answer(id, Err((-32602, "invalid terminal geometry or display")));
        }
        let intent = serde_json::to_vec(&(
            "terminal.resize",
            resize.target.terminal,
            resize.geometry,
            &resize.display,
        ))
        .unwrap();
        self.mutate(
            id,
            attachment.writer,
            resize.operation,
            &intent,
            Pool::Ordinary,
            |owner| {
                let entry = owner.terminals.get(resize.target.terminal)?;
                if entry.exited && entry.agent.is_some() {
                    return Err((
                        rpc::ADMISSION_REFUSED,
                        "the final agent screen is read-only",
                    ));
                }
                if entry
                    .view
                    .as_ref()
                    .and_then(|view| view.grant(entry.emulator.surface_epoch()))
                    .is_none()
                {
                    return Err(viewing::RESYNC);
                }
                entry.resize(resize.geometry, resize.display);
                Ok(Value::Null)
            },
        )
    }

    fn begin_paste(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let begin: PasteBegin = parse(params)?;
        self.qualified(peer, begin.target.attachment)?;
        if begin.total <= Limits::V1.input_bytes || begin.total > MAX_PASTE_BYTES {
            return Err((-32602, "invalid paste size"));
        }
        if self.paste.as_ref().is_some_and(Paste::active) {
            return Err((
                rpc::ADMISSION_REFUSED,
                "a terminal paste is already pending",
            ));
        }
        let entry = self.terminals.get(begin.target.terminal)?;
        let grant = entry
            .view
            .as_ref()
            .and_then(|view| view.grant(entry.emulator.surface_epoch()))
            .ok_or(viewing::RESYNC)?;
        if entry.exited {
            return Err((rpc::ADMISSION_REFUSED, "terminal paste was not queued"));
        }
        let id = Uuid::new_v4();
        self.paste = Some(Paste {
            id,
            terminal: begin.target.terminal,
            grant,
            expires: Instant::now() + PASTE_TIMEOUT,
            bytes: Vec::new(),
            total: begin.total,
        });
        Ok(json!({"transfer": id}))
    }

    fn paste_part(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let part: PastePart = parse(params)?;
        self.qualified(peer, part.attachment)?;
        let Some(mut paste) = self
            .paste
            .take()
            .filter(|paste| paste.id == part.transfer && paste.active())
        else {
            return Err((
                rpc::ADMISSION_REFUSED,
                "terminal paste is no longer pending",
            ));
        };
        let entry = self.terminals.get(paste.terminal)?;
        let grant = entry
            .view
            .as_ref()
            .and_then(|view| view.grant(entry.emulator.surface_epoch()))
            .filter(|grant| std::sync::Arc::ptr_eq(grant, &paste.grant))
            .ok_or(viewing::RESYNC)?;
        if part.offset != paste.bytes.len() || part.bytes.len() > PASTE_PART_BYTES.div_ceil(3) * 4 {
            return Err((-32602, "invalid terminal paste part"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(part.bytes)
            .ok()
            .filter(|bytes| {
                !bytes.is_empty()
                    && bytes.len() <= PASTE_PART_BYTES
                    && bytes.len() <= paste.total - paste.bytes.len()
            })
            .ok_or((-32602, "invalid terminal paste bytes"))?;
        paste.bytes.extend_from_slice(&bytes);
        let complete = paste.bytes.len() == paste.total;
        if !complete {
            self.paste = Some(paste);
        } else if !entry.send_input(&paste.bytes, grant) {
            return Err((rpc::ADMISSION_REFUSED, "terminal paste was not queued"));
        } else {
            self.terminals.revision += 1;
        }
        Ok(json!({"accepted": complete}))
    }

    fn input(&mut self, peer: &Peer, id: rpc::RequestId, params: Value) -> Reply {
        let input: Input = match parse(params) {
            Ok(input) => input,
            Err(error) => return answer(id, Err(error)),
        };
        let attachment = match self.qualified(peer, input.target.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return answer(id, Err(error)),
        };
        let limit = Limits::V1.input_bytes;
        let decoded = (input.bytes.len() <= limit.div_ceil(3) * 4)
            .then(|| {
                base64::engine::general_purpose::STANDARD
                    .decode(&input.bytes)
                    .ok()
            })
            .flatten()
            .filter(|bytes| !bytes.is_empty() && bytes.len() <= limit);
        let Some(bytes) = decoded else {
            return answer(id, Err((-32602, "invalid terminal input bytes")));
        };
        let intent =
            serde_json::to_vec(&("terminal.input", input.target.terminal, input.bytes)).unwrap();
        self.mutate(
            id,
            attachment.writer,
            input.operation,
            &intent,
            Pool::Input,
            |owner| {
                let entry = owner.terminals.get(input.target.terminal)?;
                let epoch = entry.emulator.surface_epoch();
                let grant = entry
                    .view
                    .as_ref()
                    .and_then(|view| view.grant(epoch))
                    .ok_or(viewing::RESYNC)?;
                if !entry.send_input(&bytes, grant) {
                    return Err((rpc::ADMISSION_REFUSED, "terminal input was not queued"));
                }
                owner.terminals.revision += 1;
                Ok(json!({"accepted": true}))
            },
        )
    }

    fn stop(&mut self, peer: &Peer, id: rpc::RequestId, params: Value) -> Reply {
        let stop: GuardedStop = match parse(params) {
            Ok(stop) => stop,
            Err(error) => return answer(id, Err(error)),
        };
        let attachment = match self.qualified(peer, stop.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return answer(id, Err(error)),
        };
        let intent =
            serde_json::to_vec(&("server.stop", stop.boot, stop.inventory_revision)).unwrap();
        self.mutate(
            id,
            attachment.writer,
            stop.operation,
            &intent,
            Pool::Control,
            |owner| owner.begin_stop(peer.id, stop.boot, stop.inventory_revision),
        )
    }

    fn open(&mut self, peer: &Peer, id: rpc::RequestId, params: Value, method: &str) -> Decision {
        let reply = |id, outcome| Decision::Reply(answer(id, outcome), false);
        let Ok(open) = serde_json::from_value::<Open>(params) else {
            return reply(id, Err((-32602, "invalid terminal open")));
        };
        let attachment = match self.qualified(peer, open.attachment) {
            Ok(attachment) => attachment,
            Err(error) => return reply(id, Err(error)),
        };
        let managed = method != "terminal.open";
        if managed != open.agent.is_some() || !managed && open.command.path.is_some() {
            return reply(id, Err((-32602, "invalid managed launch parameters")));
        }
        if open.options.is_some() && !(managed && peer.agent_launch_policy) {
            return reply(
                id,
                Err((
                    rpc::ADMISSION_REFUSED,
                    "managed launch policy was not negotiated",
                )),
            );
        }
        let claude_hooks = open
            .options
            .as_ref()
            .is_some_and(|options| options.claude_hooks);
        if claude_hooks && !open.uses_ide() {
            return reply(id, Err((-32602, "invalid managed Claude settings")));
        }
        if let Some(agent) = &open.agent {
            if !peer.agent_runtime {
                return reply(
                    id,
                    Err((rpc::ADMISSION_REFUSED, "managed runtime was not negotiated")),
                );
            }
            let requires_conversation =
                agent.resume || agent.harness == guild_session::HarnessKind::Claude;
            if open.command.session.is_none()
                || agent.workspace.is_nil()
                || requires_conversation != agent.conversation.is_some()
                || agent.conversation.as_ref().is_some_and(|conversation| {
                    conversation.is_empty()
                        || conversation.len() > 256
                        || conversation.chars().any(char::is_control)
                })
            {
                return reply(id, Err((-32602, "invalid managed launch identity")));
            }
        }
        if open.record.is_some_and(|record| {
            !peer.commands
                || record.workspace.is_nil()
                || open
                    .agent
                    .as_ref()
                    .is_none_or(|a| a.workspace != record.workspace)
        }) {
            return reply(id, Err((-32602, "invalid launch record")));
        }
        let startup =
            method == "agent.startup" || method == "agent.receipt" && open.prompt.is_some();
        if startup != open.prompt.is_some()
            || open.prompt.as_deref().is_some_and(|prompt| {
                use guild_session::HarnessKind;
                !open.agent.as_ref().is_some_and(|agent| {
                    if agent.resume {
                        matches!(
                            agent.harness,
                            HarnessKind::Claude | HarnessKind::Codex | HarnessKind::OpenCode
                        )
                    } else {
                        open.record.is_some_and(|r| r.task) && peer.commands
                    }
                }) || open.command.args.len() > 62
                    || guild_session::resume_handoff::validate("startup", prompt).is_err()
            })
        {
            return reply(id, Err((-32602, "invalid managed startup prompt")));
        }
        if open.command.proxy.is_some() && !peer.terminal_proxy {
            return reply(
                id,
                Err((
                    rpc::ADMISSION_REFUSED,
                    "terminal proxy policy was not negotiated",
                )),
            );
        }
        if let Err(error) = terminals::validate(&open.command) {
            return reply(id, Err(error));
        }
        let verb = if startup {
            "agent.startup"
        } else if managed {
            "agent.open"
        } else {
            "terminal.open"
        };
        let intent = if let Some(prompt) = &open.prompt {
            let fingerprint = guild_session::resume_handoff::fingerprint(prompt).unwrap();
            serde_json::to_vec(&(
                verb,
                &open.command,
                &open.agent,
                &open.previous,
                open.record,
                &open.options,
                fingerprint,
            ))
            .unwrap()
        } else {
            serde_json::to_vec(&(
                verb,
                &open.command,
                &open.agent,
                &open.previous,
                open.record,
                &open.options,
            ))
            .unwrap()
        };
        if method == "agent.receipt" {
            return Decision::Reply(
                recorded(
                    id,
                    self.receipts.inspect(
                        attachment.writer,
                        open.operation,
                        &intent,
                        Instant::now(),
                    ),
                ),
                false,
            );
        }
        let admission = self.receipts.admit_from(
            Pool::Ordinary,
            attachment.writer,
            open.operation,
            &intent,
            1024,
            Instant::now(),
        );
        if !matches!(admission, Ok(Admission::New)) {
            return Decision::Reply(recorded(id, admission), false);
        }
        let panel = match open.options.as_ref().and_then(|options| options.fence) {
            Some(fence) => match open
                .previous
                .as_ref()
                .ok_or(PANEL_REVOKED)
                .and_then(|target| {
                    self.take_panel_fence(Some(fence), attachment.id, target.terminal)
                }) {
                Ok(panel) => panel,
                Err(error) => {
                    return Decision::Reply(
                        self.finish_mutation(id, open.operation, Err(error)),
                        false,
                    );
                }
            },
            None => None,
        };
        let stopped = match self.launch_source(&open) {
            Ok(stopped) => stopped,
            Err(error) => {
                return Decision::Reply(
                    self.finish_mutation(id, open.operation, Err(error)),
                    false,
                );
            }
        };
        let ide = self
            .ide
            .as_mut()
            .filter(|_| open.uses_ide())
            .and_then(|adapter| adapter.wait_for(open.attachment));
        if stopped.is_some()
            || ide.is_some()
            || claude_hooks
            || open.wrapper_prefix().is_some()
            || open
                .agent
                .as_ref()
                .is_some_and(|agent| agent.harness == guild_session::HarnessKind::Pi)
        {
            self.prepare(&open, &id);
            return Decision::PrepareLaunch(Box::new(PendingLaunch {
                id,
                open,
                stopped,
                ide,
                panel,
                claude_hooks: claude_hooks.then(|| {
                    self.state
                        .path()
                        .join("server-agent-hooks/claude-settings.json")
                }),
            }));
        }
        let operation = open.operation;
        let result = self
            .launch(open, None, LaunchWitness::default(), None)
            .map(|terminal| json!({"terminal": terminal}));
        Decision::Reply(self.finish_mutation(id, operation, result), false)
    }

    fn launch_source(&mut self, open: &Open) -> Result<Option<recovery::Stopped>, Failure> {
        if let Some(retry) = open.retry_target() {
            let agent = open.agent.as_ref().ok_or(recovery::UNPROVEN)?;
            if retry.boot != self.endpoint.boot
                || Some(retry.terminal.session) != open.command.session
                || open.previous.is_some()
                || open.prompt.is_some()
                || agent.harness == guild_session::HarnessKind::Pi
            {
                return Err(recovery::UNPROVEN);
            }
            let options = open.options.as_ref().expect("retry has managed options");
            return self
                .terminals
                .failed_retry(retry.terminal, agent, options)
                .map(Some);
        }
        let Some(agent) = open.agent.as_ref().filter(|agent| {
            agent.resume
                && (agent.harness != guild_session::HarnessKind::Pi || open.previous.is_some())
        }) else {
            return if open.previous.is_none() {
                Ok(None)
            } else {
                Err((-32602, "unexpected stopped agent source"))
            };
        };
        let target = open.previous.as_ref().ok_or(recovery::UNPROVEN)?;
        if target.boot != self.endpoint.boot
            || Some(target.terminal.session) != open.command.session
            || target.workspace != agent.workspace
            || target.harness != agent.harness
            || Some(target.conversation.as_str()) != agent.conversation.as_deref()
        {
            return Err(recovery::UNPROVEN);
        }
        self.terminals.stopped(target).map(Some)
    }

    fn finish_launch(
        &mut self,
        peer: &Peer,
        launch: PendingLaunch,
        inspected: LaunchProof,
    ) -> Decision {
        let PendingLaunch {
            id,
            open,
            stopped,
            panel,
            ..
        } = launch;
        let operation = open.operation;
        let attachment = open.attachment;
        let deadline_ms = open.deadline_ms();
        if !self.preparing(operation) {
            return Decision::Reply(answer(id, Err(recovery::UNPROVEN)), false);
        }
        let mut opencode = None;
        let result = inspected.and_then(|mut witness| {
            self.qualified(peer, attachment)?;
            if self.stopping.is_some() || !peer.connected() {
                return Err(recovery::UNPROVEN);
            }
            if panel.as_ref().is_some_and(|current| !current()) {
                return Err(PANEL_REVOKED);
            }
            opencode = witness.opencode.take();
            self.launch(open, stopped.as_ref(), witness, panel.as_deref())
        });
        if let Ok(terminal) = result
            && let Some(status) = self.terminals.staged_status(terminal)
        {
            return Decision::AwaitLaunch(AwaitLaunch {
                id,
                attachment,
                operation,
                terminal,
                status,
                deadline_ms,
                panel,
                opencode,
            });
        }
        self.finish_preparation(operation);
        Decision::Reply(
            self.finish_mutation(
                id,
                operation,
                result.map(|terminal| json!({"terminal": terminal})),
            ),
            false,
        )
    }

    fn finish_staged_launch(
        &mut self,
        peer: &Peer,
        launch: AwaitLaunch,
        ready: Result<(), Failure>,
    ) -> Reply {
        let AwaitLaunch {
            id,
            attachment,
            operation,
            terminal,
            deadline_ms,
            panel,
            ..
        } = launch;
        if !self.finish_preparation(operation) {
            return answer(id, Err(recovery::UNPROVEN));
        }
        let result = self.qualified(peer, attachment).and_then(|_| {
            launch_budget(deadline_ms)?;
            ready?;
            if !peer.connected() || self.stopping.is_some() {
                return Err(terminals::WRAPPER_REFUSED);
            }
            let connection = peer.input_connection().map_err(|_| PANEL_REVOKED)?;
            self.terminals.admit_staged(terminal, || {
                if !connection() || panel.as_ref().is_some_and(|current| !current()) {
                    return Err(PANEL_REVOKED);
                }
                launch_budget(deadline_ms)?;
                Ok(())
            })?;
            Ok(json!({"terminal": terminal}))
        });
        if result.is_err() {
            self.terminals.cancel_staged();
        }
        self.finish_mutation(id, operation, result)
    }

    fn launch(
        &mut self,
        mut open: Open,
        stopped: Option<&recovery::Stopped>,
        witness: LaunchWitness,
        panel: Option<&(dyn Fn() -> bool + Send + Sync)>,
    ) -> Result<TerminalId, Failure> {
        let LaunchWitness {
            boundary,
            pi,
            claude,
            resume_saved_claude,
            ..
        } = witness;
        let replacement = if let Some(stopped) = stopped {
            if self.launch_source(&open)?.as_ref() != Some(stopped) {
                return Err(recovery::UNPROVEN);
            }
            let terminal = open
                .retry_target()
                .map(|target| target.terminal)
                .or_else(|| open.previous.as_ref().map(|target| target.terminal))
                .expect("qualified predecessor");
            Some((terminal, stopped))
        } else {
            None
        };
        if resume_saved_claude {
            let agent = open.agent.as_mut().expect("qualified Claude retry");
            let conversation = agent
                .conversation
                .as_deref()
                .expect("qualified conversation");
            let args = &mut open.command.args;
            let mut session = None;
            for (i, arg) in args.iter().enumerate().take_while(|(_, arg)| *arg != "--") {
                let flag = arg.split('=').next().unwrap_or(arg);
                match flag {
                    "--session-id"
                        if arg == flag
                            && session.is_none()
                            && args.get(i + 1).is_some_and(|id| id == conversation) =>
                    {
                        session = Some(i)
                    }
                    "--session-id" | "--resume" | "-r" | "--continue" | "-c" => {
                        return Err(recovery::UNPROVEN);
                    }
                    _ => {}
                }
            }
            args[session.ok_or(recovery::UNPROVEN)?] = "--resume".into();
            agent.resume = true;
        }
        if let Some(agent) = &open.agent
            && agent.harness != guild_session::HarnessKind::Pi
            && let Some(prompt) = open.prompt.take()
        {
            let flag = if agent.harness == guild_session::HarnessKind::OpenCode {
                "--prompt"
            } else {
                "--"
            };
            open.command.args.extend([flag.into(), prompt]);
        }
        let ide_port = if self.ide_enabled && open.uses_ide() {
            Some(
                self.ide
                    .as_ref()
                    .filter(|adapter| adapter.ready(open.attachment))
                    .and_then(ide_adapter::Adapter::port)
                    .ok_or(IDE_NOT_READY)?,
            )
        } else {
            None
        };
        launch_budget(open.deadline_ms())?;
        if panel.is_some_and(|current| !current()) {
            return Err(PANEL_REVOKED);
        }
        let terminal = self.terminals.open(
            open.command,
            open.agent,
            terminals::LaunchEnvironment {
                endpoint: &self.endpoint,
                record: open.record,
                pi_prompt: open.prompt.as_deref(),
                pi_adapter: pi,
                claude_settings: claude,
                hook_socket: self.hook_socket.as_deref(),
                state: self.state.path(),
                ide_port,
                options: open.options.as_ref(),
            },
            replacement,
        )?;
        if let Some(boundary) = boundary {
            self.terminals.set_startup_boundary(terminal, boundary)?;
        }
        Ok(terminal)
    }

    fn mutate(
        &mut self,
        id: rpc::RequestId,
        writer: Uuid,
        operation: OperationId,
        intent: &[u8],
        pool: Pool,
        run: impl FnOnce(&mut Self) -> Result<Value, Failure>,
    ) -> Reply {
        let now = Instant::now();
        let result_budget = match pool {
            Pool::Input => 256,
            Pool::Ordinary | Pool::Control => 1024,
        };
        let admission =
            self.receipts
                .admit_from(pool, writer, operation, intent, result_budget, now);
        match admission {
            Ok(Admission::New) => {}
            existing => return recorded(id, existing),
        }
        let result = run(self);
        self.finish_mutation(id, operation, result)
    }

    fn finish_mutation(
        &mut self,
        id: rpc::RequestId,
        operation: OperationId,
        result: Result<Value, Failure>,
    ) -> Reply {
        let reply = answer(id.clone(), result);
        let data = serde_json::to_vec(&reply.outcome).expect("serializable RPC outcome");
        if self.receipts.finish(operation, &data).is_err() {
            return answer(id, Err((rpc::UNKNOWN_OUTCOME, "unknown operation outcome")));
        }
        reply
    }

    fn attach(&mut self, peer: &Peer, params: Value) -> Result<Value, Failure> {
        let proof = serde_json::from_value::<DesktopProof>(params)
            .map_err(|_| (-32602, "invalid Desktop proof"))?;
        if !self
            .state
            .qualifies_desktop(peer.pid, proof.writer)
            .unwrap_or(false)
        {
            return Err((
                rpc::NOT_QUALIFIED,
                "connection is not the current Desktop writer",
            ));
        }
        if self.interactive.is_some() {
            return Err((
                rpc::DESKTOP_BUSY,
                "an interactive Desktop is already attached",
            ));
        }
        if self.clock.expired(Instant::now()) {
            return Err((rpc::ADMISSION_REFUSED, "session server is closing"));
        }
        let (epoch, admission) = self
            .receipts
            .issue_with_lifetime(proof.writer, Instant::now(), peer::IO_TIMEOUT * 2)
            .map_err(|_| (rpc::ADMISSION_REFUSED, "admission unavailable"))?;
        let id = Uuid::new_v4();
        if proof.boot.is_some_and(|boot| boot != self.endpoint.boot)
            || proof.ticket.is_some() && proof.boot.is_none()
        {
            return Err((rpc::NOT_QUALIFIED, "session server boot changed"));
        }
        self.admit_open(proof.ticket, id)?;
        self.clock.attach();
        self.interactive = Some(Attachment {
            peer: peer.id,
            pid: peer.pid,
            writer: proof.writer,
            work_revision: None,
            id,
        });
        peer.mark_attached();
        Ok(
            json!({"attachment": id, "epoch": epoch, "retry_ms": RECEIPT_RETRY.as_millis(), "admission_ms": admission.as_millis()}),
        )
    }
}

type Failure = (i32, &'static str);

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, Failure> {
    serde_json::from_value(params).map_err(|_| (-32602, "invalid request parameters"))
}

fn screen(id: rpc::RequestId, work: Result<ScreenWork, Failure>) -> Decision {
    match work {
        Ok(work) => Decision::Screen(id, work),
        Err(error) => Decision::Reply(answer(id, Err(error)), false),
    }
}

fn hook_reply(admitted: bool) -> Decision {
    Decision::Hook(if admitted { 204 } else { 403 })
}

fn recorded(id: rpc::RequestId, receipt: Result<Admission<'_>, ReceiptError>) -> Reply {
    let failure = match receipt {
        Ok(Admission::Replay(saved)) => {
            let outcome = serde_json::from_slice::<Outcome>(saved).expect("recorded RPC outcome");
            return match outcome {
                Outcome::Success { result } => Reply::success(id, result),
                Outcome::Error { error } => Reply::error(Some(id), error.code, error.message),
            };
        }
        Ok(Admission::Pending) => (rpc::UNKNOWN_OUTCOME, "operation is still pending"),
        Ok(Admission::New) | Err(ReceiptError::UnknownOutcome) => {
            (rpc::UNKNOWN_OUTCOME, "unknown operation outcome")
        }
        Err(ReceiptError::ConflictingIntent) => (
            rpc::OPERATION_CONFLICT,
            "operation ID was already used for different arguments",
        ),
        Err(ReceiptError::Full) => (
            rpc::ADMISSION_REFUSED,
            "operation receipt capacity exceeded",
        ),
    };
    answer(id, Err(failure))
}

fn answer(id: rpc::RequestId, result: Result<Value, Failure>) -> Reply {
    match result {
        Ok(value) => Reply::success(id, value),
        Err((code, message)) => Reply::error(Some(id), code, message),
    }
}
