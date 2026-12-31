//! Version and feature negotiation after the transport has qualified the peer.

use super::wire;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Generation spoken by the first session server.
pub const GENERATION: u16 = 1;

/// Upper bound on the initial, unauthenticated RPC frame.
pub const HELLO_BYTES: usize = 16 * 1024;

/// Decoded bytes in one staged paste, including any bracketed framing.
pub const MAX_PASTE_BYTES: usize = 8 * 1024 * 1024;
/// Decoded bytes of one paste part; its base64 RPC fits the ordinary limit.
pub const PASTE_PART_BYTES: usize = 16 * 1024;
/// Total time for a staged paste before its grant and bytes are discarded.
pub const PASTE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// Capabilities are independent of the base protocol generation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Capability {
    /// Rendered terminal snapshots and typed deltas, not PTY output.
    #[serde(rename = "terminal.screen.v1")]
    TerminalScreenV1,
    /// Atomic continuation of an oversized typed terminal delta.
    #[serde(rename = "terminal.delta.parts.v1")]
    TerminalDeltaPartsV1,
    /// Stage a large paste and submit it once under a single input grant.
    #[serde(rename = "terminal.paste.parts.v1")]
    TerminalPastePartsV1,
    /// A shell launch can carry Guild's resolved terminal proxy policy.
    #[serde(rename = "terminal.proxy.v1")]
    TerminalProxyV1,
    /// Desktop dock shells and supervised Run terminals.
    #[serde(rename = "terminal.panel.v1")]
    TerminalPanelV1,
    /// Server-owned managed harness launch and identity.
    #[serde(rename = "agent.runtime.v1")]
    AgentRuntimeV1,
    /// Managed launch accepts the qualified Desktop's configured policy.
    #[serde(rename = "agent.launch-policy.v1")]
    AgentLaunchPolicyV1,
    /// Resumable runtime inventory and agent changes.
    #[serde(rename = "session.lifecycle.v1")]
    LifecycleV1,
    /// Commands from a qualified local launch.
    #[serde(rename = "command.v1")]
    CommandV1,
    /// An optional capability this build cannot use.
    #[serde(other)]
    Unknown,
}

/// Stable identity of the qualified host and canonical state directory.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Identity {
    /// Stable machine identity, not the human-facing hostname.
    pub machine: String,
    /// State directory identity, not an alias path supplied by the peer.
    pub state: String,
}

/// Identifies a server instance within an endpoint identity.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Endpoint {
    /// Host and state identity for reattachment.
    pub identity: Identity,
    /// Human-facing name of the local machine.
    pub machine_label: String,
    /// Server build for version-skew diagnostics.
    pub build: String,
    /// Fresh on every server process start.
    pub boot: Uuid,
}

/// Parameters of the first request on a new stream.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Hello {
    /// Wire generations the client can speak.
    pub generations: Vec<u16>,
    /// Client build for version-skew diagnostics.
    pub build: String,
    /// Optional capabilities the client can use.
    #[serde(default)]
    pub capabilities: Vec<Capability>,
    /// Prior qualified endpoint, when reconnecting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<Identity>,
}

/// Upper bounds advertised to the peer for this generation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Limits {
    /// Complete frame header including the terminating blank line.
    pub header_bytes: usize,
    /// Generic frame body.
    pub body_bytes: usize,
    /// Encoded body of an individual terminal screen frame.
    pub terminal_frame_bytes: usize,
    /// Encoded body of one ordinary request after hello.
    #[serde(default = "ordinary_request_limit")]
    pub request_bytes: usize,
    /// Decoded bytes of one terminal input operation.
    pub input_bytes: usize,
}

const fn ordinary_request_limit() -> usize {
    256 * 1024
}

impl Limits {
    /// Limits the server actually enforces for generation 1.
    pub const V1: Self = Self {
        header_bytes: wire::MAX_HEADER,
        body_bytes: wire::MAX_BODY,
        terminal_frame_bytes: 256 * 1024,
        request_bytes: ordinary_request_limit(),
        input_bytes: 16 * 1024,
    };
}

/// The negotiated result of `hello`, before any session action.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Welcome {
    /// Common wire generation.
    pub generation: u16,
    /// Intersection of requested and supported features.
    pub capabilities: Vec<Capability>,
    /// Available method names, independent of this peer's authorization to call them.
    pub methods: Vec<String>,
    /// Live endpoint and boot.
    pub endpoint: Endpoint,
    /// Bounds for subsequent operations.
    pub limits: Limits,
}

/// A hello that cannot start a session connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum HandshakeError {
    /// No common wire generation; no operation may be admitted.
    #[error("no common session server protocol generation")]
    IncompatibleGeneration,
    /// A reconnect cannot silently use a different endpoint.
    #[error("session server endpoint identity changed")]
    UnexpectedEndpoint,
    /// Invalid or out-of-bounds handshake data.
    #[error("invalid session server hello")]
    InvalidHello,
}

/// Negotiate protocol and features without granting a role or input rights.
pub fn negotiate(
    hello: &Hello,
    endpoint: &Endpoint,
    supported: &[Capability],
    methods: &[&str],
) -> Result<Welcome, HandshakeError> {
    if hello.generations.len() > 16
        || hello.capabilities.len() > 32
        || hello.build.is_empty()
        || hello.build.len() > 128
        || hello.build.chars().any(char::is_control)
    {
        return Err(HandshakeError::InvalidHello);
    }
    if !hello.generations.contains(&GENERATION) {
        return Err(HandshakeError::IncompatibleGeneration);
    }
    if hello
        .expected
        .as_ref()
        .is_some_and(|id| id != &endpoint.identity)
    {
        return Err(HandshakeError::UnexpectedEndpoint);
    }
    let capabilities = supported
        .iter()
        .copied()
        .filter(|cap| *cap != Capability::Unknown && hello.capabilities.contains(cap))
        .collect();
    Ok(Welcome {
        generation: GENERATION,
        capabilities,
        methods: methods.iter().map(|&name| name.to_owned()).collect(),
        endpoint: endpoint.clone(),
        limits: Limits::V1,
    })
}
