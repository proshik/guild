use crate::{
    Attachment, Failure, Owner, RECEIPT_RETRY, parse,
    peer::Peer,
    terminals::{Terminal, Terminals},
};
use guild_session::{
    command::{Agent, Answer, Command, ServerConnection, TerminalBackend, kind_word},
    server::{
        commands::{Cursor, Deed, Origin, RESULT_BYTES},
        receipts::{Admission, OperationId, Pool, ReceiptError, Receipts},
        rpc,
    },
    terminal_job::{TerminalCommand, TerminalReply},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::VecDeque, time::Instant};
use uuid::Uuid;

const DENIED: Failure = (rpc::NOT_QUALIFIED, "calling terminal is not qualified");
const UNKNOWN: Failure = (rpc::UNKNOWN_OUTCOME, "unknown operation outcome");
const WINDOW: Failure = (-32011, "WindowRequired");
const FULL: Failure = (rpc::ADMISSION_REFUSED, "command receipt capacity exceeded");

fn receipt_error(error: ReceiptError) -> Failure {
    match error {
        ReceiptError::UnknownOutcome => UNKNOWN,
        ReceiptError::Full => FULL,
        ReceiptError::ConflictingIntent => (
            rpc::OPERATION_CONFLICT,
            "operation ID was already used for different arguments",
        ),
    }
}

pub(super) struct Commands {
    receipts: Receipts,
    ready: Option<Uuid>,
    pending: VecDeque<Pending>,
}

struct Pending {
    operation: OperationId,
    pid: u32,
    writer: Uuid,
    expires: Instant,
    mutation: bool,
    deed: Option<Deed>,
}

impl Commands {
    pub fn new(boot: Uuid) -> Self {
        Self {
            receipts: Receipts::new(boot, 1024, 96 * 1024 * 1024, RECEIPT_RETRY).with_reserve(
                Pool::Control,
                256,
                32 * 1024 * 1024,
            ),
            ready: None,
            pending: VecDeque::new(),
        }
    }
    pub fn busy(&self) -> bool {
        self.pending.iter().any(|p| p.mutation)
    }
}

impl Owner<'_> {
    pub(super) fn reconcile_commands(&mut self) {
        let now = Instant::now();
        let commands = &mut self.commands;
        commands.pending.retain(|p| {
            if now < p.expires
                && self
                    .state
                    .qualifies_desktop(p.pid, p.writer)
                    .unwrap_or(false)
            {
                return true;
            }
            let _ = commands.receipts.finish(p.operation, &[]);
            if p.mutation {
                self.terminals.revision += 1;
            }
            false
        });
    }

    fn command_desktop(&self) -> Option<Attachment> {
        self.interactive.filter(|a| {
            self.commands.ready == Some(a.id)
                && self
                    .state
                    .qualifies_desktop(a.pid, a.writer)
                    .unwrap_or(false)
        })
    }

    fn without_desktop(&self, command: &Command) -> Result<Value, Failure> {
        let answer = match command {
            Command::Status => Answer::Status {
                projects: vec![],
                terminal_backend: Some(TerminalBackend::ExperimentalServer {
                    connection: ServerConnection::Running {
                        boot: self.endpoint.boot,
                    },
                }),
            },
            Command::AgentList => Answer::Agents {
                agents: self.terminals.runtime_agents(self.endpoint.boot),
            },
            _ => return Err(WINDOW),
        };
        serde_json::to_value(answer).map_err(|_| (rpc::ADMISSION_REFUSED, "invalid session answer"))
    }

    pub(super) fn command(&mut self, method: &str, mut params: Value) -> Result<Value, Failure> {
        let origin: Origin = parse(params["origin"].take())?;
        let caller = self.caller(&origin)?;
        let key = origin.terminal.map_or(Uuid::nil(), |t| t.generation);
        let now = Instant::now();
        if method == "command.epoch" {
            let (epoch, admission) = self
                .commands
                .receipts
                .issue_with_lifetime(key, now, crate::peer::IO_TIMEOUT)
                .map_err(receipt_error)?;
            return Ok(
                json!({"epoch":epoch,"admission_ms":admission.as_millis(),"retry_ms":RECEIPT_RETRY.as_millis()}),
            );
        }
        let operation = parse(params["operation"].take())?;
        let command: Command = parse(params["command"].take())?;
        if !origin.matches(&command) {
            return Err(DENIED);
        }
        let intent = serde_json::to_vec(&command).map_err(|_| DENIED)?;
        match self
            .commands
            .receipts
            .lookup(key, operation, &intent, now)
            .map_err(receipt_error)?
        {
            Admission::Replay(bytes) => return serde_json::from_slice(bytes).map_err(|_| UNKNOWN),
            Admission::Pending => return Ok(json!({"pending":true})),
            Admission::New if method == "command.receipt" => return Err(UNKNOWN),
            Admission::New => {}
        }
        // The attachment can change between command.runtime and command.execute.
        let Some(attachment) = self.command_desktop() else {
            let answer = self.without_desktop(&command)?;
            let bytes = serde_json::to_vec(&answer)
                .map_err(|_| (rpc::ADMISSION_REFUSED, "invalid session answer"))?;
            if bytes.len() > RESULT_BYTES {
                return Err(FULL);
            }
            let receipts = &mut self.commands.receipts;
            receipts
                .admit(key, operation, &intent, bytes.len(), now)
                .map_err(receipt_error)?;
            receipts.finish(operation, &bytes).map_err(receipt_error)?;
            return Ok(answer);
        };
        let record = caller.and_then(|t| t.record);
        if record.is_some_and(|r| r.task)
            && matches!(
                command,
                Command::AgentSend { .. }
                    | Command::AgentStop { .. }
                    | Command::WorktreeRemove { .. }
                    | Command::SessionResumeTask { .. }
                    | Command::SessionNew {
                        prompt: Some(_),
                        ..
                    }
                    | Command::SessionNewInGroup {
                        prompt: Some(_),
                        ..
                    }
                    | Command::WorktreeCreate {
                        prompt: Some(_),
                        ..
                    }
            )
        {
            return Ok(json!(Answer::Refused {
                because: "A task cannot start or steer another task or remove a worktree".into()
            }));
        }
        let mutation = !matches!(
            command,
            Command::AgentList
                | Command::Status
                | Command::WorkspaceList
                | Command::WorktreeList
                | Command::GroupCheck { .. }
                | Command::Terminal {
                    request: TerminalCommand::Capabilities | TerminalCommand::Status { .. },
                    ..
                }
                | Command::Workflow {
                    request: guild_session::workflow::WorkflowCommand::Capabilities { .. }
                        | guild_session::workflow::WorkflowCommand::Status { .. },
                    ..
                }
        );
        let conversation = caller.and_then(|t| t.agent.as_ref()?.identity.conversation.clone());
        let review_route = match &command {
            Command::Workflow {
                request: guild_session::workflow::WorkflowCommand::Review { .. },
                ..
            } => {
                let parent = caller
                    .filter(|t| t.record.is_some_and(|r| !r.task))
                    .ok_or(DENIED)?;
                parent.launch.clone()
            }
            _ => None,
        };
        let deed = Deed {
            operation,
            review_route,
            terminal: origin.terminal,
            record,
            conversation,
            command,
        };
        if self.commands.pending.len() >= 16 || intent.len() > RESULT_BYTES - 8192 {
            return Err(FULL);
        }
        self.commands
            .receipts
            .admit_from(
                if mutation {
                    Pool::Control
                } else {
                    Pool::Ordinary
                },
                key,
                operation,
                &intent,
                RESULT_BYTES,
                now,
            )
            .map_err(receipt_error)?;
        self.commands.pending.push_back(Pending {
            operation,
            pid: attachment.pid,
            writer: attachment.writer,
            expires: now + RECEIPT_RETRY * 2,
            mutation,
            deed: Some(deed),
        });
        if mutation {
            self.terminals.revision += 1;
        }
        Ok(json!({"pending":true}))
    }

    pub(super) fn desktop_command(
        &mut self,
        peer: &Peer,
        method: &str,
        mut params: Value,
    ) -> Result<Value, Failure> {
        let attachment = self.qualified(peer, parse(params["attachment"].take())?)?;
        if parse::<Uuid>(params["boot"].take())? != self.endpoint.boot {
            return Err(DENIED);
        }
        let commands = &mut self.commands;
        if method == "desktop.command" {
            commands.ready = Some(attachment.id);
            let next = commands
                .pending
                .iter_mut()
                .filter(|p| p.writer == attachment.writer)
                .find_map(|p| p.deed.take());
            return Ok(json!(next));
        }
        let operation: OperationId = parse(params["operation"].take())?;
        let reply: Option<Answer> = parse(params["answer"].take())?;
        let bytes = reply
            .map(|answer| serde_json::to_vec(&answer).unwrap())
            .filter(|bytes| bytes.len() <= RESULT_BYTES)
            .unwrap_or_default();
        let Some(at) = commands
            .pending
            .iter()
            .position(|p| p.operation == operation)
        else {
            // The acknowledgement can be lost after the result reached the book.
            return Ok(json!(commands.receipts.finish(operation, &bytes).is_ok()));
        };
        let pending = &commands.pending[at];
        if pending.writer != attachment.writer || pending.deed.is_some() {
            return Err(DENIED);
        }
        commands
            .receipts
            .finish(operation, &bytes)
            .map_err(receipt_error)?;
        if commands.pending.remove(at).unwrap().mutation {
            self.terminals.revision += 1;
        }
        Ok(json!(true))
    }
}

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
        while self.cuts.len() > 1 && (self.cuts.len() > 32 || self.bytes > 4 * 1024 * 1024) {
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
            "agent_bound":entry.known_binding(),
            "agent_exit_code":entry.agent_exit_code(),
            "agent_network_failure":entry.agent.as_ref().is_some_and(|agent| agent.network_failure),
            "project":entry.record.map(|r|r.project),"worktree":entry.worktree,
        })).collect::<Vec<_>>()})
    }

    fn runtime_agents(&self, boot: Uuid) -> Vec<Agent> {
        let snapshot = self.agents(boot);
        self.entries
            .iter()
            .filter(|entry| !entry.is_panel())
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
            Command::Status | Command::AgentList => {
                return if self.command_desktop().is_some() {
                    Ok(Value::Null)
                } else {
                    self.without_desktop(&command)
                };
            }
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
            _ => return Err((-32602, "not a runtime query")),
        };
        serde_json::to_value(answer).map_err(|_| (rpc::ADMISSION_REFUSED, "invalid session answer"))
    }
}
