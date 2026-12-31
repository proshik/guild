//! Ordered local Desktop connection. Only its owner calls it, off the UI thread.

#![allow(missing_docs)] // Private client and wire vocabulary shared by crates.

pub mod command;

use super::{
    commands::{Cursor, Record},
    handshake::{
        Capability, Endpoint, GENERATION, HELLO_BYTES, Hello, Identity, Limits, MAX_PASTE_BYTES,
        PASTE_PART_BYTES, PASTE_TIMEOUT, Welcome,
    },
    receipts::{Epoch, OperationId},
    rpc::{self, BorrowedReply, Request, RequestId},
    screen::{
        Effect, Frame, Item, MAX_DELTA_BYTES, Projection, Resync, TRANSFER_TIMEOUT, decode_frame,
    },
    socket::SocketPath,
    wire::{read_length, write_frame},
};
use crate::{
    SessionId,
    transport::{Deadline, Interruptible, Stop},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    io::{self, BufReader, Read},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use uuid::Uuid;

const IO_TIMEOUT: Duration = Duration::from_secs(4);
const REFRESH_EPOCH: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct TerminalId {
    pub session: SessionId,
    pub generation: Uuid,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct JobScope {
    pub caller: TerminalId,
    pub owner: SessionId,
    pub project: crate::ProjectId,
}

#[derive(Deserialize, Serialize)]
pub struct JobStart {
    #[serde(flatten)]
    pub scope: JobScope,
    pub spec: crate::terminal_job::LaunchSpec,
    pub context: Option<crate::terminal_job::LaunchContext>,
    pub proxy: Option<TerminalProxy>,
}

#[derive(Deserialize, Serialize)]
pub struct JobArchive {
    pub source: crate::terminal_job::JobId,
    pub target: crate::overlay::Target,
    pub cover: Option<TerminalId>,
    pub proxy: Option<TerminalProxy>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct JobView {
    #[serde(default)]
    pub revision: u64,
    pub receipt: crate::terminal_job::JobReceipt,
    pub terminal: Option<TerminalId>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum NativeJobAction {
    Show {
        expected_target: Option<crate::overlay::Target>,
        target: crate::overlay::Target,
        cover: Option<TerminalId>,
    },
    Hide,
    Close,
    Cancel,
    Release,
}

#[derive(Deserialize, Serialize)]
pub struct JobPage {
    pub revision: u64,
    pub jobs: Vec<JobView>,
    pub next: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedAgent {
    pub harness: crate::HarnessKind,
    pub workspace: crate::WorkspaceId,
    pub conversation: Option<String>,
    pub resume: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentReconnect {
    pub boot: Uuid,
    pub terminal: TerminalId,
    pub workspace: crate::WorkspaceId,
    pub harness: crate::HarnessKind,
    pub conversation: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentStatus {
    pub terminal: TerminalId,
    pub identity: ManagedAgent,
    pub status: crate::status::Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pi_status: Option<String>,
    #[serde(default)]
    pub observed: bool,
    pub turns: u64,
    pub completion: u64,
    pub seen: u64,
    pub notified: u64,
    pub lost_reports: u64,
    #[serde(default)]
    pub input: AgentInput,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentInput {
    pub epoch: u64,
    pub pending: usize,
    #[serde(default)]
    pub started_epoch: Option<u64>,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(tag = "delivery", rename_all = "snake_case")]
pub enum AgentDelivery {
    Written,
    Uncertain,
    Pi {
        outcome: crate::resume_handoff::PiDelivery,
    },
}

pub struct AgentSubmission {
    ordinary: bool,
    restored_pi: bool,
    deadline_ms: Option<u64>,
    fence: Option<Uuid>,
    target: AgentReconnect,
    operation: OperationId,
    epoch: u64,
    prompt: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct AgentSnapshot {
    pub boot: Uuid,
    pub revision: u64,
    #[serde(deserialize_with = "agent_rows")]
    pub agents: Vec<AgentStatus>,
}

pub struct AgentNotification {
    boot: Uuid,
    terminal: TerminalId,
    pub completion: u64,
    operation: OperationId,
}

pub struct AgentOpen {
    pub receipt: AgentReceipt,
    pub outcome: Result<TerminalId, Error>,
}

pub struct AgentReceipt {
    boot: Uuid,
    operation: OperationId,
    command: Command,
    record: Option<Record>,
    agent: ManagedAgent,
    previous: Option<AgentReconnect>,
    prompt: Option<String>,
    options: Option<ManagedOptions>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedOptions {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub claude_hooks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fence: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub arguments: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_inline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<RetryTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_generation: Option<Uuid>,
}

pub fn agent_deadline_ms(deadline: Instant) -> Result<u64, Error> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or(Error::AgentRuntimeChanged)?;
    let wall = SystemTime::now()
        .checked_add(remaining)
        .ok_or(Error::AgentRuntimeChanged)?;
    u64::try_from(
        wall.duration_since(UNIX_EPOCH)
            .map_err(|_| Error::AgentRuntimeChanged)?
            .as_millis(),
    )
    .map_err(|_| Error::AgentRuntimeChanged)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetryTarget {
    pub boot: Uuid,
    pub terminal: TerminalId,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    pub program: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub geometry: [u16; 2],
    #[serde(default)]
    pub display: Display,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<TerminalProxy>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelKind {
    Shell,
    Run,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PanelLaunch {
    pub boot: Uuid,
    pub terminal: TerminalId,
    pub kind: PanelKind,
    pub command: Command,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub previous: Option<TerminalId>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PanelStatus {
    Running,
    Finished { code: u32 },
    Stopped,
    Unverified,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalProxy {
    address: String,
    bypass: String,
}

impl TerminalProxy {
    pub fn new(proxy: &crate::network::Proxy) -> Self {
        Self {
            address: proxy.url(),
            bypass: proxy.no_proxy(),
        }
    }

    pub fn environment(&self) -> Result<crate::network::Environment, &'static str> {
        use crate::network::{Mode, Network};
        let proxy = Network {
            mode: Mode::Custom,
            address: self.address.clone(),
            bypass: self.bypass.clone(),
            ..Network::default()
        }
        .custom()?;
        Ok(proxy.environment())
    }
}

#[derive(Default, Clone, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Display {
    pub cell_pixels: Option<[u16; 2]>,
    #[serde(default)]
    pub colours: Vec<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Shell,
    Agent(crate::HarnessKind),
    Job,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    Starting,
    Running,
    Working,
    Waiting,
    Idle,
    Failed,
    Closing,
    Unverified,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Work {
    pub id: Uuid,
    pub session: Option<SessionId>,
    pub name: String,
    pub kind: WorkKind,
    pub state: WorkState,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct WorkSnapshot {
    pub boot: Uuid,
    pub inventory_revision: u64,
    pub affected_work: Vec<Work>,
}
impl WorkSnapshot {
    pub fn valid(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        self.affected_work.len() <= 66
            && self.affected_work.iter().all(|row| {
                row.name.len() <= 512
                    && !row.name.chars().any(char::is_control)
                    && ids.insert(row.id)
            })
    }
}

fn inventory_rows<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Entry>, D::Error> {
    projection_rows(d, "agent", |_| true)
}

fn agent_rows<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<AgentStatus>, D::Error> {
    projection_rows(d, "identity", |row| {
        row.get("status").is_none_or(|status| {
            serde_json::from_value::<crate::status::Status>(status.clone()).is_ok()
        })
    })
}

// An unknown agent is not a shell. Skip its row without relaxing the
// ManagedAgent decoder shared with strict launch requests.
fn projection_rows<'de, D, T>(
    d: D,
    key: &str,
    supported: impl Fn(&Value) -> bool,
) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let rows = Vec::<Value>::deserialize(d)?;
    let mut known = Vec::with_capacity(rows.len());
    for mut row in rows.into_iter().filter(supported) {
        if let Some(identity) = row.get_mut(key).and_then(Value::as_object_mut) {
            identity.retain(|key, _| {
                matches!(
                    key.as_str(),
                    "harness" | "workspace" | "conversation" | "resume"
                )
            });
            if identity.get("harness").is_some_and(|kind| {
                serde_json::from_value::<crate::HarnessKind>(kind.clone()).is_err()
            }) {
                continue;
            }
        }
        known.push(serde_json::from_value(row).map_err(serde::de::Error::custom)?);
    }
    Ok(known)
}

#[derive(Deserialize)]
pub struct Change {
    pub cursor: Cursor,
    pub base: Option<Cursor>,
    pub inventory: Inventory,
    pub agents: AgentSnapshot,
}

#[derive(Debug, Deserialize)]
pub struct Inventory {
    pub boot: Uuid,
    pub inventory_revision: u64,
    #[serde(deserialize_with = "inventory_rows")]
    pub sessions: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub agent: Option<ManagedAgent>,
    #[serde(default)]
    pub agent_bound: bool,
    #[serde(default)]
    pub agent_exit_code: Option<u32>,
    #[serde(default)]
    pub agent_network_failure: bool,
    pub terminal: TerminalId,
    pub name: String,
    pub running: bool,
    pub closing: bool,
    #[serde(default)]
    pub cleanup_unverified: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("update Guild on machine {0}")]
    Generation(String),
    #[error("session server returned an unexpected reply")]
    Protocol,
    #[error("session server: {}", .0.message)]
    Refused(rpc::Error),
    #[error(transparent)]
    Resync(#[from] Resync),
    #[error("session server request exceeds the negotiated size limit")]
    RequestTooLarge,
    #[error("could not obtain a current session server admission ticket")]
    AdmissionExpired,
    #[error("this session server does not support large terminal pastes")]
    PasteUnsupported,
    #[error("this session server does not support the configured terminal proxy")]
    ProxyUnsupported,
    #[error("this session server does not support the configured managed launch policy")]
    AgentLaunchPolicyUnsupported,
    #[error("this session server does not support managed runtime admission")]
    AgentOpenUnsupported,
    #[error("this session server does not support managed runtime reconnection")]
    AgentReconnectUnsupported,
    #[error("this session server does not support retained terminal jobs")]
    JobsUnsupported,
    #[error("this session server does not support retained overlays")]
    OverlaysUnsupported,
    #[error("the managed runtime belongs to another server boot")]
    AgentRuntimeChanged,
}

impl Error {
    pub fn definite_refusal(&self) -> bool {
        matches!(
            self,
            Self::Refused(_)
                | Self::RequestTooLarge
                | Self::AdmissionExpired
                | Self::PasteUnsupported
                | Self::ProxyUnsupported
                | Self::AgentOpenUnsupported
                | Self::AgentLaunchPolicyUnsupported
                | Self::AgentReconnectUnsupported
                | Self::JobsUnsupported
                | Self::OverlaysUnsupported
                | Self::AgentRuntimeChanged
        ) && !self.code(rpc::UNKNOWN_OUTCOME)
    }
    pub fn code(&self, code: i32) -> bool {
        matches!(self, Self::Refused(error) if error.code == code)
    }

    pub fn needs_baseline(&self) -> bool {
        matches!(self, Self::Resync(_)) || self.code(rpc::RESYNC_REQUIRED)
    }
}

#[derive(Deserialize)]
pub struct Activation {
    pub token: Uuid,
    pub remaining_ms: u64,
}

pub struct Client {
    wire: Wire,
    endpoint: Endpoint,
    attached: Attached,
    peer_pid: u32,
    delta_parts: bool,
    paste_parts: bool,
    terminal_proxy: bool,
    terminal_retirement: bool,
    lifecycle: bool,
    commands: bool,
    agent_open: bool,
    agent_launch_policy: bool,
    agent_startup: bool,
    overlays: bool,
    jobs: bool,
    agent_live: bool,
    agent_send: bool,
    agent_reconnect: bool,
    activation: bool,
    lifetime: bool,
    agent_projection: bool,
    agent_notification_receipts: bool,
    ide: bool,
    refresh_at: Instant,
    accept_until: Option<Instant>,
}

#[derive(Deserialize)]
struct Issued {
    epoch: Epoch,
    admission_ms: Option<u64>,
}

impl Issued {
    fn deadline(&self, sent_at: Instant) -> Option<Instant> {
        self.admission_ms
            .map(|ms| sent_at + Duration::from_millis(ms.min(30_000)))
    }
}

fn renewal_time(sent_at: Instant, accept_until: Option<Instant>) -> Instant {
    accept_until.map_or(sent_at + REFRESH_EPOCH, |until| until - IO_TIMEOUT * 2)
}

#[derive(Deserialize)]
struct Attached {
    attachment: Uuid,
    #[serde(flatten)]
    issued: Issued,
}

impl Client {
    pub fn connect(
        socket: &SocketPath,
        expected: &Identity,
        writer: Uuid,
        stop: Arc<Stop>,
    ) -> Result<Self, Error> {
        Self::connect_only(socket, expected, writer, stop, None, None)
    }

    pub fn connect_only(
        socket: &SocketPath,
        expected: &Identity,
        writer: Uuid,
        stop: Arc<Stop>,
        boot: Option<Uuid>,
        ticket: Option<Uuid>,
    ) -> Result<Self, Error> {
        let stream = socket.connect(IO_TIMEOUT)?;
        let peer_pid = super::socket::qualify_peer(&stream)?;
        let mut wire = Wire::new(stream, stop)?;
        let welcome: Welcome = wire.call(
            "hello",
            json!(Hello {
                generations: vec![GENERATION],
                build: env!("CARGO_PKG_VERSION").into(),
                capabilities: vec![
                    Capability::TerminalScreenV1,
                    Capability::TerminalDeltaPartsV1,
                    Capability::TerminalPastePartsV1,
                    Capability::TerminalProxyV1,
                    Capability::TerminalPanelV1,
                    Capability::AgentRuntimeV1,
                    Capability::AgentLaunchPolicyV1,
                    Capability::CommandV1,
                    Capability::LifecycleV1,
                ],
                expected: Some(expected.clone()),
            }),
            None,
        )?;
        if welcome.generation != GENERATION {
            return Err(Error::Generation(welcome.endpoint.machine_label));
        }
        if welcome.endpoint.identity != *expected
            || welcome.endpoint.boot.is_nil()
            || boot.is_some_and(|id| id != welcome.endpoint.boot)
            || ticket.is_some()
                && (boot.is_none() || !welcome.methods.iter().any(|m| m == "desktop.activation"))
            || welcome.limits != Limits::V1
            || !welcome.capabilities.contains(&Capability::TerminalScreenV1)
            || ![
                "desktop.attach",
                "terminal.open",
                "terminal.attach",
                "terminal.next",
                "terminal.ack",
                "terminal.delta",
                "terminal.input",
            ]
            .into_iter()
            .all(|method| welcome.methods.iter().any(|m| m == method))
        {
            return Err(Error::Protocol);
        }
        wire.request_bytes = welcome.limits.request_bytes;
        let sent_at = Instant::now();
        let mut proof = json!({"writer":writer});
        if let Some(boot) = boot {
            proof["boot"] = json!(boot);
            proof["ticket"] = json!(ticket);
        }
        let attached: Attached = wire.call("desktop.attach", proof, None)?;
        let accept_until = attached.issued.deadline(sent_at);
        Ok(Self {
            wire,
            endpoint: welcome.endpoint,
            attached,
            peer_pid,
            delta_parts: welcome
                .capabilities
                .contains(&Capability::TerminalDeltaPartsV1),
            paste_parts: welcome
                .capabilities
                .contains(&Capability::TerminalPastePartsV1),
            terminal_proxy: welcome.capabilities.contains(&Capability::TerminalProxyV1),
            terminal_retirement: welcome.methods.iter().any(|m| m == "terminal.retired"),
            agent_startup: welcome
                .methods
                .iter()
                .any(|method| method == "agent.startup"),
            lifecycle: welcome.capabilities.contains(&Capability::LifecycleV1)
                && welcome.methods.iter().any(|m| m == "session.subscribe"),
            commands: welcome.capabilities.contains(&Capability::CommandV1)
                && ["desktop.command", "desktop.settle"]
                    .iter()
                    .all(|method| welcome.methods.iter().any(|m| m == method)),
            agent_launch_policy: welcome
                .capabilities
                .contains(&Capability::AgentLaunchPolicyV1),
            agent_open: welcome.capabilities.contains(&Capability::AgentRuntimeV1)
                && ["agent.open", "agent.receipt"]
                    .iter()
                    .all(|method| welcome.methods.iter().any(|m| m == method)),
            overlays: welcome
                .methods
                .iter()
                .any(|method| method == "overlay.version"),
            jobs: [
                "job.start",
                "job.receipt",
                "job.list",
                "job.native",
                "job.archive.receipt",
            ]
            .iter()
            .all(|method| welcome.methods.iter().any(|m| m == method)),
            agent_send: welcome.capabilities.contains(&Capability::CommandV1)
                && ["agent.send", "agent.sent"]
                    .iter()
                    .all(|name| welcome.methods.iter().any(|m| m == name)),
            agent_live: welcome.capabilities.contains(&Capability::AgentRuntimeV1)
                && [
                    "agent.submit",
                    "agent.delivery",
                    "overlay.text.begin",
                    "overlay.show",
                ]
                .iter()
                .all(|method| welcome.methods.iter().any(|m| m == method)),
            agent_reconnect: welcome.capabilities.contains(&Capability::AgentRuntimeV1)
                && welcome.methods.iter().any(|m| m == "agent.reconnect"),
            activation: welcome.methods.iter().any(|m| m == "desktop.activation"),
            lifetime: ["server.lifetime", "server.applyLifetime"]
                .iter()
                .all(|m| welcome.methods.iter().any(|name| name == m)),
            agent_projection: welcome.capabilities.contains(&Capability::AgentRuntimeV1)
                && ["agent.status", "agent.seen", "agent.notified"]
                    .iter()
                    .all(|method| welcome.methods.iter().any(|m| m == method)),
            agent_notification_receipts: welcome.capabilities.contains(&Capability::AgentRuntimeV1)
                && ["agent.notification", "agent.notification.receipt"]
                    .iter()
                    .all(|method| welcome.methods.iter().any(|m| m == method)),
            ide: ["ide.poll", "ide.answer"]
                .iter()
                .all(|method| welcome.methods.iter().any(|m| m == method)),
            refresh_at: renewal_time(sent_at, accept_until),
            accept_until,
        })
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    /// The process the kernel identified on this socket, not an RPC field.
    pub fn peer_pid(&self) -> u32 {
        self.peer_pid
    }

    pub fn poll_ide(&mut self) -> Result<Vec<super::ide::Event>, Error> {
        if !self.ide {
            return Ok(Vec::new());
        }
        #[derive(Deserialize)]
        struct Events {
            events: Vec<super::ide::Event>,
        }
        let events: Events = self.wire.call(
            "ide.poll",
            json!({"attachment":self.attached.attachment}),
            None,
        )?;
        Ok(events.events)
    }

    pub fn answer_ide(&mut self, connection: u64, id: Value, result: Value) -> Result<(), Error> {
        let accepted: bool = self.wire.call(
            "ide.answer",
            json!(super::ide::Answer {
                attachment: self.attached.attachment,
                connection,
                id,
                result,
            }),
            None,
        )?;
        accepted.then_some(()).ok_or(Error::Protocol)
    }

    /// Revision of the retained overlay board for this server boot.
    pub fn overlay_revision(&mut self) -> Result<Option<u64>, Error> {
        if !self.overlays {
            return Ok(None);
        }
        self.wire
            .call(
                "overlay.version",
                json!({"attachment":self.attached.attachment}),
                None,
            )
            .map(Some)
    }

    /// Apply one of the existing CLI text overlay operations.
    pub fn change_text_overlay(
        &mut self,
        session: SessionId,
        operation: &str,
        id: &str,
        title: &str,
        text: &str,
    ) -> Result<(), Error> {
        if !self.overlays {
            return Err(Error::OverlaysUnsupported);
        }
        let attachment = self.attached.attachment;
        match operation {
            "list" => {}
            "open" => {
                #[derive(Deserialize)]
                struct Begin {
                    transfer: Uuid,
                }
                if text.len() > crate::overlay::MAX_TEXT_BYTES {
                    return Err(Error::RequestTooLarge);
                }
                let Begin { transfer } = self.wire.call("overlay.text.begin", json!({"attachment":attachment,"session":session,"id":id,"title":title,"total":text.len()}), None)?;
                for (index, part) in text.as_bytes().chunks(PASTE_PART_BYTES).enumerate() {
                    let bytes = base64::engine::general_purpose::STANDARD.encode(part);
                    self.wire.call::<Value>("overlay.text.part", json!({"attachment":attachment,"transfer":transfer,"offset":index * PASTE_PART_BYTES,"bytes":bytes}), None)?;
                }
            }
            "show" | "hide" | "close" => {
                self.wire.call::<bool>(
                    &format!("overlay.{operation}"),
                    json!({"attachment":attachment,"session":session,"id":id}),
                    None,
                )?;
            }
            _ => return Err(Error::Protocol),
        }
        Ok(())
    }

    /// Read the retained text surfaces of one session through the qualified Desktop attachment.
    pub fn overlays(&mut self, session: SessionId) -> Result<Vec<crate::overlay::Overlay>, Error> {
        self.session_overlays(session, true)
    }

    pub fn session_overlays(
        &mut self,
        session: SessionId,
        text_only: bool,
    ) -> Result<Vec<crate::overlay::Overlay>, Error> {
        let attachment = self.attached.attachment;
        let ids: Vec<String> = self.wire.call(
            "overlay.list",
            json!({"attachment":attachment,"session":session,"text_only":text_only}),
            None,
        )?;
        if ids.len() > 64 {
            return Err(Error::Protocol);
        }
        ids.into_iter()
            .map(|id| {
                self.wire.call(
                    "overlay.get",
                    json!({"attachment":attachment,"session":session,"id":id}),
                    None,
                )
            })
            .collect()
    }

    pub fn reserve_job_operation(&mut self) -> Result<OperationId, Error> {
        self.jobs.then_some(()).ok_or(Error::JobsUnsupported)?;
        self.operation()
    }

    pub fn job_start(
        &mut self,
        start: &JobStart,
        operation: OperationId,
        receipt: bool,
        by: Instant,
    ) -> Result<JobView, Error> {
        self.wire.call(if receipt { "job.receipt" } else { "job.start" }, json!({
            "attachment": self.attached.attachment, "operation": operation,
            "caller":start.scope.caller, "owner":start.scope.owner, "project":start.scope.project,
            "spec":start.spec, "context":start.context, "proxy":start.proxy,
        }), Some(by))
    }

    pub fn job_archive(
        &mut self,
        archive: &JobArchive,
        operation: OperationId,
        receipt: bool,
        by: Instant,
    ) -> Result<JobView, Error> {
        #[derive(Serialize)]
        struct Request<'a> {
            attachment: Uuid,
            operation: OperationId,
            #[serde(flatten)]
            archive: &'a JobArchive,
        }
        self.wire.call(
            if receipt {
                "job.archive.receipt"
            } else {
                "job.archive"
            },
            json!(Request {
                attachment: self.attached.attachment,
                operation,
                archive
            }),
            Some(by),
        )
    }

    pub fn job_control(
        &mut self,
        scope: JobScope,
        id: crate::terminal_job::JobId,
        operation: &str,
        target: Option<&crate::overlay::Target>,
    ) -> Result<JobView, Error> {
        self.jobs.then_some(()).ok_or(Error::JobsUnsupported)?;
        self.wire.call(
            &format!("job.{operation}"),
            json!({
                "attachment": self.attached.attachment, "caller":scope.caller,
                "owner":scope.owner, "project":scope.project, "job":id, "target": target,
            }),
            None,
        )
    }

    pub fn native_job_control(
        &mut self,
        id: crate::terminal_job::JobId,
        action: NativeJobAction,
    ) -> Result<JobView, Error> {
        self.jobs.then_some(()).ok_or(Error::JobsUnsupported)?;
        #[derive(Serialize)]
        struct Access {
            attachment: Uuid,
            job: crate::terminal_job::JobId,
            #[serde(flatten)]
            action: NativeJobAction,
        }
        self.wire.call(
            "job.native",
            json!(Access {
                attachment: self.attached.attachment,
                job: id,
                action
            }),
            None,
        )
    }

    pub fn job_page(&mut self, since: Option<u64>, offset: usize) -> Result<JobPage, Error> {
        self.jobs.then_some(()).ok_or(Error::JobsUnsupported)?;
        self.wire.call(
            "job.list",
            json!({"attachment":self.attached.attachment,"since":since,"offset":offset}),
            None,
        )
    }

    pub fn activation(&mut self, ack: Option<Uuid>) -> Result<Option<Activation>, Error> {
        if !self.activation {
            return Ok(None);
        }
        self.wire.call(
            "desktop.activation",
            json!({"attachment":self.attached.attachment,"ack":ack}),
            None,
        )
    }

    pub fn work(&mut self) -> Result<WorkSnapshot, Error> {
        let list: WorkSnapshot = self.wire.call(
            "server.work",
            json!({"attachment":self.attached.attachment}),
            None,
        )?;
        if list.boot != self.endpoint.boot || !list.valid() {
            return Err(Error::Protocol);
        }
        Ok(list)
    }

    pub fn supports_agent_launch_policy(&self) -> bool {
        self.agent_launch_policy
    }
    pub fn launch_commands(&self, prompted: bool) -> bool {
        self.commands && self.agent_open && (!prompted || self.agent_startup)
    }
    pub fn commands(&self) -> bool {
        self.commands
    }

    pub fn pull_command(&mut self) -> Result<Option<super::commands::Deed>, Error> {
        self.wire.call(
            "desktop.command",
            json!({"attachment":self.attached.attachment,"boot":self.endpoint.boot}),
            None,
        )
    }

    pub fn settle_command(
        &mut self,
        operation: OperationId,
        answer: Option<&crate::command::Answer>,
    ) -> Result<(), Error> {
        let mut params = json!({
            "attachment": self.attached.attachment, "boot": self.endpoint.boot,
            "operation": operation, "answer": answer,
        });
        if serde_json::to_vec(&params["answer"])?.len() > super::commands::RESULT_BYTES {
            params["answer"] = Value::Null;
        }
        let _: bool = self.wire.call("desktop.settle", params, None)?;
        Ok(())
    }

    pub fn lifecycle(&self) -> bool {
        self.lifecycle
    }

    pub fn next_change(&mut self, cursor: Option<Cursor>) -> Result<Option<Change>, Error> {
        let cut: Option<Change> =
            self.wire
                .call("session.subscribe", json!({"cursor":cursor}), None)?;
        if let Some(cut) = &cut {
            if cut.cursor.boot != self.endpoint.boot
                || cut.inventory.boot != cut.cursor.boot
                || cut.agents.boot != cut.cursor.boot
                || cut.base.is_some_and(|base| {
                    Some(base) != cursor
                        || base.boot != cut.cursor.boot
                        || base.sequence.checked_add(1) != Some(cut.cursor.sequence)
                })
            {
                return Err(Error::Protocol);
            }
        } else if cursor.is_none_or(|cursor| cursor.boot != self.endpoint.boot) {
            return Err(Error::Protocol);
        }
        Ok(cut)
    }

    pub fn inventory(&mut self) -> Result<Inventory, Error> {
        let inventory: Inventory = self.wire.call("session.list", json!({}), None)?;
        if inventory.boot != self.endpoint.boot {
            return Err(Error::Protocol);
        }
        Ok(inventory)
    }

    pub fn agent_snapshot(&mut self) -> Result<Option<AgentSnapshot>, Error> {
        if !self.agent_projection {
            return Ok(None);
        }
        let snapshot: AgentSnapshot = self.wire.call("agent.status", json!({}), None)?;
        if snapshot.boot != self.endpoint.boot {
            return Err(Error::Protocol);
        }
        Ok(Some(snapshot))
    }

    pub fn acknowledge_agent(
        &mut self,
        terminal: TerminalId,
        completion: u64,
        seen: bool,
    ) -> Result<bool, Error> {
        if !self.agent_projection {
            return Err(Error::AgentReconnectUnsupported);
        }
        self.wire.call(
            if seen { "agent.seen" } else { "agent.notified" },
            json!({"attachment": self.attached.attachment, "terminal": terminal, "completion": completion}),
            None,
        )
    }

    pub fn prepare_agent_notification(
        &mut self,
        terminal: TerminalId,
        completion: u64,
    ) -> Result<Option<AgentNotification>, Error> {
        if !self.agent_notification_receipts {
            return Ok(None);
        }
        Ok(Some(AgentNotification {
            boot: self.endpoint.boot,
            terminal,
            completion,
            operation: self.operation()?,
        }))
    }

    pub fn agent_notification(
        &mut self,
        notice: &AgentNotification,
        receipt: bool,
    ) -> Result<bool, Error> {
        if notice.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        self.wire.call(
            if receipt {
                "agent.notification.receipt"
            } else {
                "agent.notification"
            },
            json!({
                "attachment": self.attached.attachment,
                "operation": notice.operation,
                "terminal": notice.terminal,
                "completion": notice.completion,
            }),
            None,
        )
    }

    pub fn reconnect_agent(&mut self, target: &AgentReconnect) -> Result<AgentStatus, Error> {
        if !self.agent_reconnect {
            return Err(Error::AgentReconnectUnsupported);
        }
        if target.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        #[derive(Serialize)]
        struct Reconnect<'a> {
            attachment: Uuid,
            #[serde(flatten)]
            target: &'a AgentReconnect,
        }
        let status: AgentStatus = self.wire.call(
            "agent.reconnect",
            json!(Reconnect {
                attachment: self.attached.attachment,
                target
            }),
            None,
        )?;
        if status.terminal != target.terminal
            || status.identity.workspace != target.workspace
            || status.identity.harness != target.harness
            || status.identity.conversation.as_deref() != Some(target.conversation.as_str())
        {
            return Err(Error::Protocol);
        }
        Ok(status)
    }

    fn operation(&mut self) -> Result<OperationId, Error> {
        let sent_at = Instant::now();
        if sent_at >= self.refresh_at {
            let issued: Issued = self.wire.call(
                "desktop.epoch",
                json!({"attachment": self.attached.attachment}),
                None,
            )?;
            self.accept_until = issued.deadline(sent_at);
            self.refresh_at = renewal_time(sent_at, self.accept_until);
            self.attached.issued = issued;
        }
        if self
            .accept_until
            .is_some_and(|until| until <= Instant::now() + IO_TIMEOUT)
        {
            return Err(Error::AdmissionExpired);
        }
        Ok(OperationId::new(self.attached.issued.epoch))
    }

    pub fn open(&mut self, command: &Command) -> Result<TerminalId, Error> {
        if command.proxy.is_some() && !self.terminal_proxy {
            return Err(Error::ProxyUnsupported);
        }
        #[derive(Deserialize)]
        struct Opened {
            terminal: TerminalId,
        }
        let operation = self.operation()?;
        let opened: Opened = self.wire.call("terminal.open", json!({"attachment": self.attached.attachment, "operation": operation, "command": command}), None)?;
        Ok(opened.terminal)
    }

    pub fn open_panel(&mut self, launch: &PanelLaunch) -> Result<(), Error> {
        if launch.command.proxy.is_some() && !self.terminal_proxy {
            return Err(Error::ProxyUnsupported);
        }
        let mut params = serde_json::to_value(launch)?;
        params["attachment"] = json!(self.attached.attachment);
        params["operation"] = json!(self.operation()?);
        let reply: Value = self.wire.call("terminal.panel.open", params, None)?;
        if reply["terminal"] != json!(launch.terminal) {
            return Err(Error::Protocol);
        }
        Ok(())
    }

    pub fn panel_status(&mut self, boot: Uuid, terminal: TerminalId) -> Result<PanelStatus, Error> {
        self.wire.call(
            "terminal.panel.status",
            json!({
                "attachment": self.attached.attachment, "boot": boot, "terminal": terminal
            }),
            None,
        )
    }

    pub fn stop_panel(&mut self, boot: Uuid, terminal: TerminalId) -> Result<(), Error> {
        self.control_panel("terminal.panel.stop", boot, terminal)
    }

    pub fn clear_panel(&mut self, boot: Uuid, terminal: TerminalId) -> Result<(), Error> {
        self.control_panel("terminal.panel.clear", boot, terminal)
    }

    fn control_panel(
        &mut self,
        method: &str,
        boot: Uuid,
        terminal: TerminalId,
    ) -> Result<(), Error> {
        let operation = self.operation()?;
        self.wire.call::<Value>(method, json!({
            "attachment": self.attached.attachment, "boot": boot, "terminal": terminal, "operation": operation
        }), None)?;
        Ok(())
    }

    /// Launch arguments belong to the qualified writer, never the public inventory.
    pub fn retry_options(&mut self, target: RetryTarget) -> Result<ManagedOptions, Error> {
        if !self.agent_launch_policy {
            return Err(Error::AgentLaunchPolicyUnsupported);
        }
        if target.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        self.wire.call(
            "agent.retry-options",
            json!({"attachment":self.attached.attachment, "target":target}),
            None,
        )
    }

    pub fn launch_record(
        &mut self,
        command: Command,
        agent: ManagedAgent,
        record: Record,
        previous: Option<AgentReconnect>,
        prompt: Option<String>,
        options: Option<ManagedOptions>,
    ) -> Result<AgentOpen, Error> {
        if previous
            .as_ref()
            .is_some_and(|p| p.boot != self.endpoint.boot)
        {
            return Err(Error::AgentRuntimeChanged);
        }
        self.open_managed_agent(
            command,
            agent,
            previous,
            prompt,
            self.commands.then_some(record),
            options,
        )
    }

    pub fn open_agent(
        &mut self,
        command: Command,
        agent: ManagedAgent,
    ) -> Result<AgentOpen, Error> {
        self.open_managed_agent(command, agent, None, None, None, None)
    }

    pub fn resume_agent(
        &mut self,
        command: Command,
        agent: ManagedAgent,
        previous: AgentReconnect,
    ) -> Result<AgentOpen, Error> {
        if previous.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        self.open_managed_agent(command, agent, Some(previous), None, None, None)
    }

    pub fn resume_agent_with_prompt(
        &mut self,
        command: Command,
        agent: ManagedAgent,
        previous: AgentReconnect,
        prompt: String,
    ) -> Result<AgentOpen, Error> {
        if previous.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        self.open_managed_agent(command, agent, Some(previous), Some(prompt), None, None)
    }

    fn open_managed_agent(
        &mut self,
        command: Command,
        agent: ManagedAgent,
        previous: Option<AgentReconnect>,
        prompt: Option<String>,
        record: Option<Record>,
        options: Option<ManagedOptions>,
    ) -> Result<AgentOpen, Error> {
        if options.is_some() && !self.agent_launch_policy {
            return Err(Error::AgentLaunchPolicyUnsupported);
        }
        if !self.agent_open || prompt.is_some() && !self.agent_startup {
            return Err(Error::AgentOpenUnsupported);
        }
        if command.proxy.is_some() && !self.terminal_proxy {
            return Err(Error::ProxyUnsupported);
        }
        let receipt = AgentReceipt {
            boot: self.endpoint.boot,
            operation: self.operation()?,
            command,
            record,
            agent,
            previous,
            prompt,
            options,
        };
        let method = if receipt.prompt.is_some() {
            "agent.startup"
        } else {
            "agent.open"
        };
        let outcome = self.agent_admission(method, &receipt);
        Ok(AgentOpen { receipt, outcome })
    }

    pub fn agent_receipt(&mut self, receipt: &AgentReceipt) -> Result<TerminalId, Error> {
        if !self.agent_open || receipt.prompt.is_some() && !self.agent_startup {
            return Err(Error::AgentOpenUnsupported);
        }
        if receipt.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        self.agent_admission("agent.receipt", receipt)
    }

    fn agent_admission(
        &mut self,
        method: &str,
        receipt: &AgentReceipt,
    ) -> Result<TerminalId, Error> {
        #[derive(Deserialize)]
        struct Opened {
            terminal: TerminalId,
        }
        let opened: Opened = self.wire.call(
            method,
            json!({"attachment": self.attached.attachment, "operation": receipt.operation,
                "command": receipt.command, "record":receipt.record,"agent": receipt.agent, "previous": receipt.previous,
                "prompt": receipt.prompt, "options": receipt.options}),
            None,
        )?;
        if receipt.command.session != Some(opened.terminal.session)
            || opened.terminal.generation.is_nil()
            || receipt
                .options
                .as_ref()
                .and_then(|options| options.layout_generation)
                .is_some_and(|generation| generation != opened.terminal.generation)
        {
            return Err(Error::Protocol);
        }
        Ok(opened.terminal)
    }

    pub fn prepare_agent_submission(
        &mut self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
    ) -> Result<AgentSubmission, Error> {
        if !self.agent_live {
            return Err(Error::AgentOpenUnsupported);
        }
        if target.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        Ok(AgentSubmission {
            ordinary: false,
            restored_pi: false,
            deadline_ms: None,
            fence: None,
            target,
            operation: self.operation()?,
            epoch,
            prompt,
        })
    }

    pub fn prepare_task_send(
        &mut self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
    ) -> Result<AgentSubmission, Error> {
        if !self.agent_send {
            return Err(Error::AgentOpenUnsupported);
        }
        if target.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        Ok(AgentSubmission {
            ordinary: true,
            restored_pi: false,
            deadline_ms: None,
            fence: None,
            target,
            operation: self.operation()?,
            epoch,
            prompt,
        })
    }

    /// Prepare an exact native submission to a freshly restored Pi runtime.
    pub fn prepare_restored_pi_submission(
        &mut self,
        target: AgentReconnect,
        epoch: u64,
        prompt: String,
        deadline: Instant,
    ) -> Result<AgentSubmission, Error> {
        let mut submission = self.prepare_agent_submission(target, epoch, prompt)?;
        submission.deadline_ms = Some(agent_deadline_ms(deadline)?);
        submission.restored_pi = true;
        Ok(submission)
    }

    pub fn fence_submission(
        &self,
        submission: &mut AgentSubmission,
        fence: Uuid,
        deadline: Instant,
    ) -> Result<(), Error> {
        submission.fence = Some(fence);
        submission.deadline_ms = Some(agent_deadline_ms(deadline)?);
        Ok(())
    }

    pub fn panel_fence(
        &self,
        socket: &SocketPath,
        terminal: TerminalId,
        deadline: Instant,
        hold: impl FnOnce(UnixStream) -> bool,
    ) -> Result<Uuid, Error> {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(IO_TIMEOUT);
        if timeout.is_zero() {
            return Err(Error::AgentRuntimeChanged);
        }
        let stream = socket.connect(timeout)?;
        if super::socket::qualify_peer(&stream)? != self.peer_pid || !hold(stream.try_clone()?) {
            return Err(Error::AgentRuntimeChanged);
        }
        let mut wire = Wire::new(stream, Stop::new()?)?;
        let welcome: Welcome = wire.call(
            "hello",
            json!(Hello {
                generations: vec![GENERATION],
                build: env!("CARGO_PKG_VERSION").into(),
                capabilities: vec![Capability::TerminalScreenV1],
                expected: Some(self.endpoint.identity.clone()),
            }),
            Some(deadline),
        )?;
        if welcome.generation != GENERATION || welcome.endpoint != self.endpoint {
            return Err(Error::AgentRuntimeChanged);
        }
        if !welcome
            .methods
            .iter()
            .any(|method| method == "desktop.fence")
        {
            return Err(Error::AgentOpenUnsupported);
        }
        #[derive(Deserialize)]
        struct Registered {
            fence: Uuid,
        }
        let registered: Registered = wire.call(
            "desktop.fence",
            json!({"attachment": self.attached.attachment, "terminal": terminal}),
            Some(deadline),
        )?;
        Ok(registered.fence)
    }

    pub fn submit_agent(&mut self, submission: &AgentSubmission) -> Result<AgentDelivery, Error> {
        self.agent_delivery(
            if submission.ordinary {
                "agent.send"
            } else {
                "agent.submit"
            },
            submission,
        )
    }

    pub fn agent_delivery_receipt(
        &mut self,
        submission: &AgentSubmission,
    ) -> Result<AgentDelivery, Error> {
        self.agent_delivery(
            if submission.ordinary {
                "agent.sent"
            } else {
                "agent.delivery"
            },
            submission,
        )
    }

    fn agent_delivery(
        &mut self,
        method: &str,
        submission: &AgentSubmission,
    ) -> Result<AgentDelivery, Error> {
        if submission.target.boot != self.endpoint.boot {
            return Err(Error::AgentRuntimeChanged);
        }
        let mut params = json!({
            "attachment": self.attached.attachment,
            "operation": submission.operation,
            "target": submission.target,
            "epoch": submission.epoch,
            "prompt": submission.prompt,
        });
        if submission.restored_pi {
            params["restored_pi"] = json!(true);
        }
        if let Some(deadline) = submission.deadline_ms {
            params["deadline_ms"] = json!(deadline);
        }
        if let Some(fence) = submission.fence {
            params["fence"] = json!(fence);
        }
        self.wire.call(method, params, None)
    }

    pub fn input(&mut self, terminal: TerminalId, bytes: &[u8]) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Accepted {
            accepted: bool,
        }
        let operation = self.operation()?;
        let accepted: Accepted = self.wire.call(
            "terminal.input",
            json!({"attachment": self.attached.attachment, "terminal": terminal,
            "operation": operation, "bytes": STANDARD.encode(bytes)}),
            None,
        )?;
        accepted.accepted.then_some(()).ok_or(Error::Protocol)
    }

    /// A large paste is staged before any bytes enter the terminal writer.
    pub fn paste(&mut self, terminal: TerminalId, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() <= Limits::V1.input_bytes {
            return self.input(terminal, bytes);
        }
        if bytes.len() > MAX_PASTE_BYTES {
            return Err(Error::RequestTooLarge);
        }
        if !self.paste_parts {
            return Err(Error::PasteUnsupported);
        }
        #[derive(Deserialize)]
        struct Begun {
            transfer: Uuid,
        }
        #[derive(Deserialize)]
        struct Part {
            accepted: bool,
        }
        let attachment = self.attached.attachment;
        let by = Instant::now() + PASTE_TIMEOUT;
        let begun: Begun = self.wire.call(
            "terminal.paste.begin",
            json!({
                "attachment": attachment, "terminal": terminal, "total": bytes.len()
            }),
            Some(by),
        )?;
        let mut offset = 0;
        for chunk in bytes.chunks(PASTE_PART_BYTES) {
            let part: Part = self.wire.call(
                "terminal.paste.part",
                json!({
                    "attachment": attachment, "transfer": begun.transfer,
                    "offset": offset, "bytes": STANDARD.encode(chunk)
                }),
                Some(by),
            )?;
            offset += chunk.len();
            if part.accepted != (offset == bytes.len()) {
                return Err(Error::Protocol);
            }
        }
        Ok(())
    }

    pub fn resize(
        &mut self,
        terminal: TerminalId,
        geometry: [u16; 2],
        display: &Display,
    ) -> Result<(), Error> {
        let operation = self.operation()?;
        self.wire.call::<Value>(
            "terminal.resize",
            json!({"attachment": self.attached.attachment, "terminal": terminal,
            "operation": operation, "geometry": geometry, "display": display}),
            None,
        )?;
        Ok(())
    }

    pub fn terminal_retired(&mut self, boot: Uuid, terminal: TerminalId) -> Result<bool, Error> {
        if boot != self.endpoint.boot || !self.terminal_retirement {
            return Ok(false);
        }
        self.wire.call(
            "terminal.retired",
            json!({"attachment": self.attached.attachment, "terminal": terminal}),
            None,
        )
    }

    pub fn close(&mut self, terminal: TerminalId) -> Result<(), Error> {
        let operation = self.operation()?;
        self.wire.call::<Value>("terminal.close", json!({"attachment": self.attached.attachment, "terminal": terminal, "operation": operation}), None)?;
        Ok(())
    }

    pub fn lifetime(&mut self) -> Result<Option<super::lifetime::Saved>, Error> {
        if !self.lifetime {
            return Ok(None);
        }
        self.wire
            .call(
                "server.lifetime",
                json!({"attachment": self.attached.attachment,"boot":self.endpoint.boot}),
                None,
            )
            .map(Some)
    }

    pub fn apply_lifetime(&mut self, saved: super::lifetime::Saved) -> Result<(), Error> {
        if !self.lifetime {
            return Err(Error::Protocol);
        }
        let operation = self.operation()?;
        let applied:super::lifetime::Saved=self.wire.call("server.applyLifetime",json!({"attachment":self.attached.attachment,"operation":operation,"boot":self.endpoint.boot,"saved":saved}),None)?;
        (applied == saved).then_some(()).ok_or(Error::Protocol)
    }

    pub fn guarded_stop(&mut self, boot: Uuid, inventory_revision: u64) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct Stopping {
            stopping: bool,
        }
        let operation = self.operation()?;
        let reply: Stopping = self.wire.call(
            "server.stop",
            json!({"attachment": self.attached.attachment, "operation": operation, "boot": boot, "inventory_revision": inventory_revision}),
            None,
        )?;
        reply.stopping.then_some(()).ok_or(Error::Protocol)
    }

    pub fn detach(mut self) -> Result<(), Error> {
        self.wire.call::<Value>("desktop.detach", json!({}), None)?;
        Ok(())
    }

    pub fn baseline(&mut self, terminal: TerminalId, view: &mut Projection) -> Result<(), Error> {
        view.invalidate();
        let result = self.receive_baseline(terminal, view);
        if result.is_err() {
            view.invalidate();
        }
        result
    }

    fn receive_baseline(
        &mut self,
        terminal: TerminalId,
        view: &mut Projection,
    ) -> Result<(), Error> {
        let by = Instant::now() + TRANSFER_TIMEOUT;
        let attachment = self.attached.attachment;
        let (begin, decode) = self.wire.call_with(
            "terminal.attach",
            json!({"attachment": attachment, "terminal": terminal}),
            Some(by),
            |json| Ok(decode_frame(json)?),
        )?;
        let Frame::Begin { transfer, .. } = begin else {
            return Err(Resync.into());
        };
        view.apply(begin)?;
        drop(decode);
        self.finish_transfer(terminal, view, transfer, by, None)
    }

    fn finish_transfer(
        &mut self,
        terminal: TerminalId,
        view: &mut Projection,
        transfer: Uuid,
        by: Instant,
        mut remaining: Option<usize>,
    ) -> Result<(), Error> {
        let attachment = self.attached.attachment;
        let mut offset = 0;
        loop {
            let (frame, _decode) = self.wire.call_with(
                "terminal.next",
                json!({"attachment": attachment, "terminal": terminal, "transfer": transfer, "offset": offset}),
                Some(by),
                |json| {
                    if let Some(remaining) = &mut remaining {
                        *remaining = remaining.checked_sub(json.len()).ok_or(Resync)?;
                    }
                    Ok(decode_frame(json)?)
                },
            )?;
            match &frame {
                Frame::Chunk { rows, .. } => offset += rows.len(),
                Frame::Fragment {
                    item: Item::Row { .. },
                    last: true,
                    ..
                } => offset += 1,
                Frame::Fragment { .. } | Frame::End { .. } => (),
                _ => return Err(Resync.into()),
            }
            if let Some((transfer, revision)) = view.apply(frame)? {
                self.wire.call::<Value>("terminal.ack", json!({"attachment": attachment, "terminal": terminal, "transfer": transfer, "revision": revision}), Some(by))?;
                return Ok(());
            }
        }
    }

    pub fn delta(
        &mut self,
        terminal: TerminalId,
        view: &mut Projection,
        suspend_input: impl FnOnce(),
    ) -> Result<bool, Error> {
        let result = (|| {
            let base = view
                .current()
                .filter(|_| view.is_live())
                .ok_or(Resync)?
                .header
                .revision;
            let by = Instant::now() + TRANSFER_TIMEOUT;
            let ((frame, _decode), length) = self.wire.call_with(
                "terminal.delta",
                json!({"attachment": self.attached.attachment, "terminal": terminal, "base": base}),
                Some(by),
                |json| Ok((decode_frame(json)?, json.len())),
            )?;
            match frame {
                Frame::DeltaBegin { transfer, .. } if self.delta_parts => {
                    suspend_input();
                    view.apply(frame)?;
                    self.finish_transfer(
                        terminal,
                        view,
                        transfer,
                        by,
                        Some(MAX_DELTA_BYTES - length),
                    )?;
                    Ok(true)
                }
                Frame::Delta { .. } | Frame::Unchanged { .. } => {
                    let changed = matches!(frame, Frame::Delta { .. });
                    view.apply(frame)?;
                    Ok(changed)
                }
                _ => Err(Resync.into()),
            }
        })();
        if result.is_err() {
            view.invalidate();
        }
        result
    }

    pub fn effects(&mut self, terminal: TerminalId) -> Result<Vec<Effect>, Error> {
        self.wire.call(
            "terminal.effects",
            json!({"attachment": self.attached.attachment, "terminal": terminal}),
            None,
        )
    }
}

struct Wire {
    input: BufReader<Interruptible<UnixStream>>,
    output: Interruptible<UnixStream>,
    read_by: Deadline,
    write_by: Deadline,
    last: i64,
    request_bytes: usize,
}

impl Wire {
    fn new(socket: UnixStream, stop: Arc<Stop>) -> io::Result<Self> {
        let read_by = Arc::new(Mutex::new(None));
        let write_by = Arc::new(Mutex::new(None));
        Ok(Self {
            input: BufReader::new(
                Interruptible::new(socket.try_clone()?, stop.clone())?
                    .with_deadline(read_by.clone()),
            ),
            output: Interruptible::new(socket, stop)?.with_deadline(write_by.clone()),
            read_by,
            write_by,
            last: 0,
            request_bytes: HELLO_BYTES,
        })
    }

    fn call<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
        by: Option<Instant>,
    ) -> Result<T, Error> {
        self.call_with(method, params, by, |json| Ok(serde_json::from_str(json)?))
    }

    fn call_with<T>(
        &mut self,
        method: &str,
        params: Value,
        by: Option<Instant>,
        decode: impl FnOnce(&str) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let deadline = |now: Instant| (now + IO_TIMEOUT).min(by.unwrap_or(now + IO_TIMEOUT));
        let now = Instant::now();
        if by.is_some_and(|by| by <= now) {
            return Err(io::Error::from(io::ErrorKind::TimedOut).into());
        }
        let id = RequestId::Number(self.last + 1);
        let request = serde_json::to_vec(&Request::new(id.clone(), method, params))?;
        let command = matches!(
            method,
            "command.execute"
                | "command.receipt"
                | "desktop.settle"
                | "desktop.command"
                | "command.runtime"
                | "session.subscribe"
                | "session.list"
        );
        if request.len()
            > if command {
                Limits::V1.body_bytes
            } else {
                self.request_bytes
            }
        {
            return Err(Error::RequestTooLarge);
        }
        self.last += 1;
        *self.write_by.lock().unwrap() = Some(deadline(now));
        write_frame(&mut self.output, &request)?;
        *self.read_by.lock().unwrap() = Some(deadline(Instant::now()));
        let length = read_length(&mut self.input)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        if !command && length > Limits::V1.terminal_frame_bytes {
            return Err(Error::Protocol);
        }
        let mut body = vec![0; length];
        self.input.read_exact(&mut body)?;
        let reply: BorrowedReply<'_> = serde_json::from_slice(&body)?;
        if reply.id != Some(id) {
            return Err(Error::Protocol);
        }
        match (reply.result, reply.error) {
            (Some(result), None) => decode(result.get()),
            (None, Some(error)) => Err(Error::Refused(error)),
            _ => Err(Error::Protocol),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_client() -> (Client, UnixStream) {
        let (desktop, peer) = UnixStream::pair().unwrap();
        let boot = Uuid::new_v4();
        let client = Client {
            wire: Wire::new(desktop, Stop::new().unwrap()).unwrap(),
            endpoint: Endpoint {
                boot,
                identity: Identity {
                    machine: "test".into(),
                    state: "test".into(),
                },
                build: "test".into(),
                machine_label: "test".into(),
            },
            attached: serde_json::from_value(json!({
                "attachment": Uuid::new_v4(),
                "epoch": {"boot": boot, "serial": Uuid::new_v4()}
            }))
            .unwrap(),
            peer_pid: std::process::id(),
            delta_parts: false,
            paste_parts: false,
            terminal_proxy: false,
            terminal_retirement: false,
            lifecycle: false,
            commands: false,
            agent_open: false,
            agent_launch_policy: false,
            agent_startup: false,
            overlays: false,
            jobs: false,
            agent_live: false,
            agent_send: false,
            agent_reconnect: false,
            activation: false,
            lifetime: false,
            agent_projection: false,
            agent_notification_receipts: false,
            ide: false,
            refresh_at: Instant::now() + REFRESH_EPOCH,
            accept_until: None,
        };
        (client, peer)
    }

    #[test]
    fn an_oversized_settlement_reports_uncertainty_without_wedging_the_writer() {
        let (mut client, mut peer) = fixture_client();
        let id = OperationId::new(client.attached.issued.epoch);
        write_frame(&mut peer, br#"{"jsonrpc":"2.0","id":1,"result":true}"#).unwrap();
        let answer = crate::command::Answer::Refused {
            because: "a".repeat(Limits::V1.body_bytes),
        };
        client.settle_command(id, Some(&answer)).unwrap();
        let mut peer = BufReader::new(peer);
        let call: Value =
            serde_json::from_slice(&super::super::wire::read_frame(&mut peer).unwrap().unwrap())
                .unwrap();
        assert_eq!(call["params"]["operation"], json!(id));
        assert_eq!(call["params"]["answer"], Value::Null);
    }

    #[test]
    fn unprompted_launch_does_not_need_startup_or_reconnect() {
        let (mut client, _peer) = fixture_client();
        client.commands = true;
        client.agent_open = true;
        assert!(client.launch_commands(false));
        assert!(!client.launch_commands(true));
        client.agent_startup = true;
        assert!(client.launch_commands(true));
    }

    #[test]
    fn guarded_stop_requires_positive_acknowledgment() {
        for (result, expected) in [
            (json!({"stopping": false}), false),
            (json!({}), false),
            (json!({"stopping": "true"}), false),
            (json!({"stopping": true}), true),
        ] {
            let (mut client, mut peer) = fixture_client();
            let boot = client.endpoint.boot;
            let reply = json!({"jsonrpc": "2.0", "id": 1, "result": result});
            write_frame(&mut peer, &serde_json::to_vec(&reply).unwrap()).unwrap();
            assert_eq!(client.guarded_stop(boot, 1).is_ok(), expected, "{reply}");
        }
    }

    #[test]
    fn an_oversized_first_request_is_not_written_and_the_socket_remains_usable() {
        let (desktop, mut peer) = UnixStream::pair().unwrap();
        let mut wire = Wire::new(desktop, Stop::new().unwrap()).unwrap();
        write_frame(&mut peer, br#"{"jsonrpc":"2.0","id":1,"result":null}"#).unwrap();
        assert!(
            wire.call::<()>(
                "too-large",
                json!("x".repeat(super::super::handshake::HELLO_BYTES)),
                None
            )
            .is_err()
        );
        wire.call::<()>("fixture", Value::Null, None).unwrap();
        let mut peer = BufReader::new(peer);
        let len = read_length(&mut peer).unwrap().unwrap();
        let mut body = vec![0; len];
        peer.read_exact(&mut body).unwrap();
        assert_eq!(
            serde_json::from_slice::<Request>(&body).unwrap().method,
            "fixture"
        );
    }

    #[test]
    fn wire_accepts_an_explicit_null_result_but_not_two_outcomes() {
        for (body, accepted) in [
            (br#"{"jsonrpc":"2.0","id":1,"result":null}"#.as_slice(), true),
            (br#"{"jsonrpc":"2.0","id":1,"result":null,"error":{"code":-32000,"message":"refused"}}"#.as_slice(), false),
        ] {
            let (desktop, mut peer) = UnixStream::pair().unwrap();
            let mut wire = Wire::new(desktop, Stop::new().unwrap()).unwrap();
            write_frame(&mut peer, body).unwrap();
            assert_eq!(wire.call::<()>("fixture", Value::Null, None).is_ok(), accepted);
        }
    }
}
