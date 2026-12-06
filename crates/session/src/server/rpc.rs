//! The request/reply envelope of the private JSON-RPC 2.0 connection.

use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};

#[derive(Deserialize)]
pub(super) struct BorrowedReply<'a> {
    #[serde(rename = "jsonrpc")]
    _version: Version,
    pub id: Option<RequestId>,
    #[serde(borrow, default, deserialize_with = "present_result")]
    pub result: Option<&'a RawValue>,
    pub error: Option<Error>,
}

fn present_result<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<&'de RawValue>, D::Error> {
    Deserialize::deserialize(d).map(Some)
}

/// Frame a previously sized screen payload without round-tripping it through `Value`.
pub fn encode_raw_success(id: RequestId, result: &RawValue) -> serde_json::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Encoded<'a> {
        jsonrpc: Version,
        id: RequestId,
        result: &'a RawValue,
    }
    serde_json::to_vec(&Encoded {
        jsonrpc: Version::Two,
        id,
        result,
    })
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
enum Version {
    #[serde(rename = "2.0")]
    Two,
}

/// Correlates a reply, never authorizes a retry of a mutation.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RequestId {
    /// Integral JSON-RPC ID.
    Number(i64),
    /// String ID supplied by the client.
    String(String),
}

/// One client request with an ID; the local client protocol does not use batches.
#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    jsonrpc: Version,
    /// Reply correlation ID.
    pub id: RequestId,
    /// Negotiated operation name.
    pub method: String,
    /// Method-specific parameters.
    #[serde(default)]
    pub params: Value,
}

impl Request {
    /// Construct a version 2.0 request with structured parameters.
    pub fn new(id: RequestId, method: &str, params: Value) -> Self {
        Self {
            jsonrpc: Version::Two,
            id,
            method: method.to_string(),
            params,
        }
    }
}

/// The owner's answer to one request.
#[derive(Debug, Deserialize, Serialize)]
pub struct Reply {
    jsonrpc: Version,
    /// Null on a malformed request that cannot be associated with an ID.
    pub id: Option<RequestId>,
    /// Exactly one success value or RPC error.
    #[serde(flatten)]
    pub outcome: Outcome,
}

impl Reply {
    /// Answer successfully without changing the request ID.
    pub fn success(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: Version::Two,
            id: Some(id),
            outcome: Outcome::Success { result },
        }
    }

    /// Report a stable error code and payload-free diagnostic.
    pub fn error(id: Option<RequestId>, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: Version::Two,
            id,
            outcome: Outcome::Error {
                error: Error {
                    code,
                    message: message.into(),
                },
            },
        }
    }
}

/// The mutually exclusive success and failure forms of a reply.
#[derive(Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Outcome {
    /// Method returned a result.
    Success {
        /// Method-specific result.
        result: Value,
    },
    /// Method refused or did not complete.
    Error {
        /// Stable error code and user-safe message.
        error: Error,
    },
}

/// Protocol-level error returned by a peer.
#[derive(Debug, Deserialize, Serialize)]
pub struct Error {
    /// JSON-RPC standard or Guild server error code.
    pub code: i32,
    /// Diagnostic excluding private request payloads.
    pub message: String,
}

/// A request other than hello arrived before negotiation.
pub const HELLO_REQUIRED: i32 = -32001;
/// A claimed interactive or mutation role is not qualified.
pub const NOT_QUALIFIED: i32 = -32002;
/// A different interactive Desktop is already attached.
pub const DESKTOP_BUSY: i32 = -32003;
/// Negotiation produced an incompatible generation or endpoint.
pub const HANDSHAKE_REFUSED: i32 = -32004;
/// Bounded admission capacity is exhausted or a request could not be recovered.
pub const ADMISSION_REFUSED: i32 = -32005;
/// A retry no longer proves an outcome and must not start another effect.
pub const UNKNOWN_OUTCOME: i32 = -32006;
/// The same operation ID was submitted with different arguments.
pub const OPERATION_CONFLICT: i32 = -32007;
/// The referenced runtime is not owned by this boot.
pub const TERMINAL_NOT_FOUND: i32 = -32008;
/// The attachment has no complete, current terminal screen.
pub const RESYNC_REQUIRED: i32 = -32009;
/// The confirmed boot or the affected inventory changed before admission closed.
pub const INVENTORY_CHANGED: i32 = -32010;
