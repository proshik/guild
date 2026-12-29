//! Launch identity and lifecycle cursors. Neither is a Desktop attachment.
#![allow(missing_docs)]

use super::{client::TerminalId, handshake::Identity};
use crate::{ProjectId, WorkspaceId, command::Command};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

pub const ROUTE: &str = "GUILD_SERVER_ROUTE";
// Leave room for the RPC and the qualified settlement envelope.
pub const RESULT_BYTES: usize = super::handshake::Limits::V1.body_bytes - 1024;

#[derive(Clone, Deserialize, Serialize)]
pub struct Route {
    pub state: PathBuf,
    pub identity: Identity,
    pub pid: u32,
    #[serde(flatten)]
    pub origin: Origin,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Origin {
    pub boot: Uuid,
    pub terminal: Option<TerminalId>,
    pub proof: Option<Uuid>,
    pub runtime: Option<Uuid>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Record {
    pub project: ProjectId,
    pub workspace: WorkspaceId,
    pub task: bool,
    pub had_turn: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Cursor {
    pub boot: Uuid,
    pub sequence: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Deed {
    pub operation: super::receipts::OperationId,
    pub terminal: Option<TerminalId>,
    pub record: Option<Record>,
    pub conversation: Option<String>,
    pub command: Command,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_route: Option<Route>,
}

impl Origin {
    pub fn matches(&self, command: &Command) -> bool {
        let caller = match command {
            Command::Workflow { caller, .. }
            | Command::Terminal { caller, .. }
            | Command::Overlay { caller, .. }
            | Command::WorktreeOpen { caller, .. }
            | Command::WorktreeCreate { caller, .. }
            | Command::WorktreeRemove { caller, .. }
            | Command::SessionNew { caller, .. }
            | Command::SessionNewInGroup { caller, .. }
            | Command::GroupCheck { caller, .. }
            | Command::GroupManage { caller, .. }
            | Command::RepoMove { caller, .. }
            | Command::SessionResume { caller, .. }
            | Command::SessionResumeTask { caller, .. }
            | Command::SessionContinuationStatus { caller, .. }
            | Command::AgentSend { caller, .. } => caller,
            Command::Status
            | Command::WorktreeList
            | Command::WorkspaceList
            | Command::WorkspaceCreate { .. }
            | Command::WorkspaceSelect { .. }
            | Command::AgentList
            | Command::AgentStop { .. } => return true,
        };
        *caller == self.terminal.map(|id| id.session.to_string())
    }
}
