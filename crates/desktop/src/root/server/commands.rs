use super::{Actor, Backend, Client, Error, NotificationPermit, OperationId, Uuid};
use crate::{Root, hooks::server::Asked};
use gpui::Context;
use guild_session::{
    command::{Answer, Command},
    server::commands::Deed,
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

pub(super) struct Delivery {
    boot: Uuid,
    deadline: Instant,
    deed: Deed,
    answer: mpsc::Sender<Answer>,
}

pub(super) struct Pending {
    boot: Uuid,
    operation: OperationId,
    expires: Instant,
    receiving: mpsc::Receiver<Answer>,
    result: Option<Option<Answer>>,
    _permit: NotificationPermit,
}

impl Actor {
    pub(super) fn exchange_commands(&mut self, client: &mut Client) -> Result<(), Error> {
        let boot = client.endpoint().boot;
        self.pending_commands
            .retain(|p| p.boot == boot && Instant::now() < p.expires);
        if !client.commands() {
            return Ok(());
        }
        for i in (0..self.pending_commands.len()).rev() {
            let p = &mut self.pending_commands[i];
            if p.result.is_none() {
                p.result = match p.receiving.try_recv() {
                    Ok(answer) => Some(Some(answer)),
                    Err(mpsc::TryRecvError::Disconnected) => Some(None),
                    Err(mpsc::TryRecvError::Empty) => continue,
                };
            }
            // An interrupted settle leaves the result here, not in the old connection.
            client.settle_command(p.operation, p.result.as_ref().unwrap().as_ref())?;
            self.pending_commands.swap_remove(i);
        }
        let Some(permit) = self.notifications.lock().unwrap().clone() else {
            return Ok(());
        };
        if self.pending_commands.len() >= 16 {
            return Ok(());
        }
        let now = Instant::now();
        let Some(deed) = client.pull_command()? else {
            return Ok(());
        };
        if self
            .pending_commands
            .iter()
            .any(|p| p.operation == deed.operation)
        {
            return Ok(());
        }
        let (answer, receiving) = mpsc::channel();
        self.pending_commands.push(Pending {
            boot,
            operation: deed.operation,
            expires: now + Duration::from_secs(60),
            receiving,
            result: None,
            _permit: permit,
        });
        let _ = self.commands.try_send(Delivery {
            boot,
            deadline: now + Duration::from_secs(10),
            deed,
            answer,
        });
        Ok(())
    }
}

impl Root {
    pub(crate) fn poll_server_commands(&mut self, cx: &mut Context<Self>) {
        loop {
            let Some(backend) = cx.try_global::<Backend>() else {
                return;
            };
            let Some(worker) = &backend.worker else {
                return;
            };
            let Ok(Delivery {
                boot,
                deadline,
                mut deed,
                answer,
            }) = worker.commands.try_recv()
            else {
                return;
            };
            let current =
                matches!(*worker.status.borrow(),super::Connection::Running{boot:id} if id==boot);
            let qualified = deed.terminal.is_none_or(|terminal| {
                let session = terminal.session;
                self.live_server_caller(session, cx) == Some((boot, terminal))
                    && self.desk.session(session).is_some_and(|record| {
                        record.open
                            && match deed.record {
                                Some(owner) => {
                                    owner.project == record.project
                                        && owner.workspace == record.workspace
                                        && record.task == owner.task
                                        && record.server_runtime.as_ref().is_some_and(|r| {
                                            r.boot == boot
                                                && r.terminal == terminal
                                                && r.workspace == record.workspace
                                                && Some(r.harness) == record.runs.harness()
                                                && Some(&r.conversation)
                                                    == deed.conversation.as_ref()
                                        })
                                }
                                None => record.runs == guild_session::Runs::Shell && !record.task,
                            }
                    })
            });
            if backend.draining || !current || !qualified || Instant::now() >= deadline {
                let _ = answer.send(Answer::Refused {
                    because: "The original calling session is no longer attached to this window"
                        .into(),
                });
                continue;
            }
            if let Command::SessionResumeTask { deadline: by, .. } = &mut deed.command {
                *by = Some(deadline);
            }
            if let Command::Workflow { request, caller } = &deed.command
                && let Some(route) = deed.review_route
            {
                self.command_workflow_with_navigation(
                    request,
                    caller.as_deref(),
                    answer,
                    false,
                    Some(route),
                    cx,
                );
                continue;
            }
            self.take_command(
                Asked {
                    command: deed.command,
                    answer,
                },
                cx,
            );
        }
    }
}
