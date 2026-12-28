use crate::{
    Failure, Owner, parse,
    terminals::{Terminal, Terminals},
};
use guild_session::{
    command::{Agent, Answer, Command, ServerConnection, TerminalBackend, kind_word},
    server::{
        commands::{Cursor, Origin},
        rpc,
    },
    terminal_job::{TerminalCommand, TerminalReply},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use uuid::Uuid;

const DENIED: Failure = (rpc::NOT_QUALIFIED, "calling terminal is not qualified");

#[derive(Default)]
pub(super) struct Lifecycle {
    revision: Option<(u64, u64)>,
    cuts: VecDeque<(Cursor, Vec<u8>)>,
    bytes: usize,
}

impl Lifecycle {
    pub fn capture(&mut self, terminals: &Terminals, boot: Uuid) {
        let revision = (terminals.revision, terminals.agent_revision);
        if self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        let cursor = Cursor {
            boot,
            sequence: self.cuts.back().map_or(1, |(last, _)| last.sequence + 1),
        };
        let bytes = serde_json::to_vec(&json!({"inventory":terminals.inventory(boot),"agents":terminals.agents(boot),"cursor":cursor})).unwrap();
        self.bytes += bytes.len();
        self.cuts.push_back((cursor, bytes));
        while self.cuts.len() > 32 || self.bytes > 4 * 1024 * 1024 {
            self.bytes -= self.cuts.pop_front().unwrap().1.len();
        }
    }

    pub fn next(&self, params: Value) -> Result<Value, Failure> {
        let cursor: Option<Cursor> = parse(params["cursor"].clone())?;
        let (latest, baseline) = self.cuts.back().unwrap();
        if cursor == Some(*latest) {
            return Ok(Value::Null);
        }
        let next = cursor.and_then(|c| {
            self.cuts
                .iter()
                .find(|(id, _)| id.boot == c.boot && Some(id.sequence) == c.sequence.checked_add(1))
        });
        let mut cut: Value =
            serde_json::from_slice(next.map_or(baseline, |(_, data)| data)).unwrap();
        if next.is_some() {
            cut["base"] = json!(cursor);
        }
        Ok(cut)
    }
}

impl Terminals {
    pub(super) fn inventory(&self, boot: Uuid) -> Value {
        json!({"boot":boot,"inventory_revision":self.revision,"sessions":self.entries.iter().map(|entry|json!({
            "terminal":entry.id,"name":entry.name,"running":!entry.exited,"closing":entry.is_closing(),
            "cleanup_unverified":entry.cleanup_unverified(),"agent":entry.agent.as_ref().map(|agent|&agent.identity),
            "agent_bound":entry.agent.as_ref().is_some_and(|agent|agent.bound),
            "project":entry.record.map(|r|r.project),"worktree":entry.worktree,
        })).collect::<Vec<_>>()})
    }

    fn runtime_agents(&self, boot: Uuid) -> Vec<Agent> {
        let snapshot = self.agents(boot);
        self.entries
            .iter()
            .filter_map(|entry| {
                let session = entry.id.session;
                let status = snapshot.agents.iter().find(|a| a.terminal == entry.id);
                Some(Agent {
                    session: session.to_string(),
                    harness: status.map(|a| a.identity.harness),
                    conversation: status.and_then(|a| a.identity.conversation.clone()),
                    pi_session_file: None,
                    worktree: entry.worktree.clone()?,
                    workspace: entry
                        .record
                        .map(|r| r.workspace.to_string())
                        .or_else(|| status.map(|a| a.identity.workspace.to_string()))
                        .unwrap_or_default(),
                    status: status
                        .and_then(|a| a.pi_status.clone())
                        .unwrap_or_else(|| self.board.observed_status(session).to_owned()),
                    kind: kind_word(self.board.status(session)).map(str::to_owned),
                    turned: entry.record.is_some_and(|r| r.had_turn)
                        || status.is_some_and(|s| s.turns > 0),
                    task: entry.record.is_some_and(|r| r.task),
                    open: !entry.is_closing(),
                    exited: entry.exited,
                    tab: false,
                })
            })
            .collect()
    }
}

impl Owner<'_> {
    fn caller(&self, origin: &Origin) -> Result<Option<&Terminal>, Failure> {
        if origin.boot != self.endpoint.boot {
            return Err(DENIED);
        }
        let Some(id) = origin.terminal else {
            return if origin.proof.is_none() && origin.runtime.is_none() {
                Ok(None)
            } else {
                Err(DENIED)
            };
        };
        let entry = self
            .terminals
            .entries
            .iter()
            .find(|t| t.id == id && !t.exited && !t.is_closing())
            .ok_or(DENIED)?;
        let launch = entry.launch.as_ref().ok_or(DENIED)?;
        if launch.origin.proof != origin.proof
            || launch.origin.runtime != origin.runtime
            || entry.agent.as_ref().is_some_and(|a| {
                !a.bound
                    || a.identity.conversation.is_none()
                    || entry
                        .record
                        .is_none_or(|r| r.workspace != a.identity.workspace)
            })
        {
            return Err(DENIED);
        }
        Ok(Some(entry))
    }

    pub fn runtime_command(&self, params: Value) -> Result<Value, Failure> {
        #[derive(Deserialize)]
        struct Query {
            origin: Origin,
            command: Command,
        }
        let Query { origin, command } = parse(params)?;
        let caller = self.caller(&origin)?;
        if !origin.matches(&command) {
            return Err(DENIED);
        }
        let answer = match command {
            Command::Status if self.interactive.is_none() => Answer::Status {
                projects: vec![],
                terminal_backend: Some(TerminalBackend::ExperimentalServer {
                    connection: ServerConnection::Running {
                        boot: self.endpoint.boot,
                    },
                }),
            },
            Command::AgentList if self.interactive.is_none() => Answer::Agents {
                agents: self.terminals.runtime_agents(self.endpoint.boot),
            },
            Command::Terminal {
                request: TerminalCommand::Status { id },
                ..
            } => {
                let caller = caller.ok_or(DENIED)?;
                match self
                    .jobs
                    .owned(id, caller.id.session)
                    .filter(|r| caller.record.is_none_or(|owner| r.project == owner.project))
                {
                    Some(receipt) => Answer::Terminal {
                        reply: TerminalReply::Job {
                            receipt: Box::new(receipt),
                        },
                    },
                    None => Answer::Refused {
                        because: "No terminal job owned by this caller has that ID".into(),
                    },
                }
            }
            Command::Status | Command::AgentList => return Ok(Value::Null),
            _ => return Err((-32602, "not a runtime query")),
        };
        serde_json::to_value(answer).map_err(|_| (rpc::ADMISSION_REFUSED, "invalid session answer"))
    }
}
