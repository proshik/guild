use super::{Attempt, Root, Runtime, reply};
use crate::root::pi_managed::{PiSource, PreparedPi};
use crate::terminal::view::pi::delivery::{self, Outcome};
use gpui::Context;
use guild_session::command::Answer;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

impl Root {
    pub(super) fn resume_stopped_pi(
        &mut self,
        attempt: Attempt,
        prompt: &str,
        front: bool,
        deadline: Instant,
        answer: Sender<Answer>,
        cx: &mut Context<Self>,
    ) {
        // Leave time to persist and send the final receipt before the socket expires.
        let deadline = deadline - Duration::from_millis(250);
        let admitted = (|| {
            let runtime = self.continuation_runtime(attempt.session, cx)?;
            if matches!(runtime, Runtime::Live { .. }) || Instant::now() >= deadline {
                return Err("Pi continuation requires a stopped task and an active caller.".into());
            }
            let record = self
                .desk
                .session(attempt.session)
                .ok_or("Task disappeared")?;
            self.continuation_launch_admission(record)?;
            self.check_managed_pi_launch(attempt.session)?;
            if Self::harness_missing(record.runs).is_some() || Self::pi_floor_missed() {
                return Err("Pi continuation requires an available direct Pi launch.".into());
            }
            if self.pi_launching.contains(&attempt.session) {
                return Err("This Pi session already has a pending launch.".into());
            }
            let native_id = uuid::Uuid::parse_str(&attempt.conversation)
                .map_err(|_| "Invalid managed Pi conversation UUID")?;
            if record.workflow_run.is_some() {
                return Err("workflow_owned: use the retained workflow delivery route".into());
            }
            let record = record.clone();
            let (receipt, fresh) = self.continuation_receipts.reserve(&attempt)?;
            Ok((runtime, record, native_id, receipt, fresh))
        })();
        let (runtime, record, native_id, receipt, fresh) = match admitted {
            Ok(admitted) => admitted,
            Err(error) => {
                let _ = answer.send(reply(Err(error)));
                return;
            }
        };
        if !fresh {
            let _ = answer.send(reply(Ok(receipt)));
            return;
        }
        self.pi_launching.insert(attempt.session);
        let prompt = prompt.to_owned();
        cx.spawn(async move |root, cx| {
            let session = attempt.session;
            let expected_cwd = record.cwd.clone();
            let inspected_record = record.clone();
            let leader = match runtime {
                Runtime::Retained { leader, .. } => leader,
                _ => None,
            };
            let inspection = cx
                .background_executor()
                .spawn(async move {
                    crate::root::workflow::continuation_membership(&inspected_record)?;
                    if let Some(leader) = leader {
                        crate::terminal::ownership::quiescent_session(leader)?;
                    }
                    Ok::<_, String>(())
                })
                .await;
            let stopped = if let Runtime::Retained {
                entity,
                leader: Some(leader),
                ..
            } = runtime
            {
                root.update(cx, |root, cx| {
                    inspection?;
                    if root.continuation_runtime(session, cx)? != runtime
                        || Instant::now() >= deadline
                    {
                        return Err("The retained Pi runtime changed or the caller expired.".into());
                    }
                    let view = root
                        .pi_terminal(session, cx)
                        .filter(|view| view.entity_id() == entity)
                        .ok_or("The retained Pi terminal disappeared.")?;
                    view.update(cx, |view, _| view.release_quiescent(leader))
                })
                .unwrap_or_else(|_| Err("Window closed.".into()))
            } else {
                inspection
            };
            let prepared = cx
                .background_executor()
                .spawn(async move {
                    stopped?;
                    if Instant::now() >= deadline {
                        return Err("Pi continuation expired before preparation.".into());
                    }
                    PreparedPi::prepare(session, &record.cwd, PiSource::Restore(Some(native_id)))
                })
                .await;
            let launch = root.update(cx, |root, cx| -> Result<_, String> {
                let mut prepared = prepared?;
                root.check_managed_pi_launch(session)?;
                let record = root.desk.session(session).ok_or("Task disappeared")?;
                root.continuation_launch_admission(record)?;
                if record.workflow_run.is_some() || root.workflow_holds_task(session) {
                    return Err("workflow_owned: use the retained workflow delivery route".into());
                }
                let controller = attempt.controller.map(|id| id.to_string());
                if root.continuation_attempt(
                    &session.to_string(),
                    &attempt.request_id,
                    &prompt,
                    controller.as_deref(),
                    front,
                )? != attempt
                {
                    return Err("Pi continuation descriptor changed before launch.".into());
                }
                let stopped_runtime = match runtime {
                    Runtime::Retained { entity, epoch, .. } => Runtime::Retained {
                        entity,
                        epoch,
                        leader: None,
                    },
                    _ => runtime.clone(),
                };
                if root.continuation_runtime(session, cx)? != stopped_runtime
                    || Instant::now() >= deadline
                    || prepared.launch.id.to_string() != attempt.conversation
                    || record.cwd != expected_cwd
                {
                    return Err("Pi continuation target changed or the caller expired.".into());
                }
                let leaf = prepared
                    .launch
                    .leaf
                    .clone()
                    .ok_or("Missing restored Pi leaf")?;
                let nonce = prepared.launch.gate.runtime().to_string();
                prepared.require_guarded = true;
                match runtime {
                    Runtime::Closed => {
                        root.reopen_with_prepared_pi(
                            session,
                            None,
                            None,
                            front,
                            Some(prepared),
                            cx,
                        );
                    }
                    Runtime::Retained { entity, leader, .. } => {
                        root.reopen_quiescent_task(
                            session,
                            entity,
                            leader,
                            &attempt.conversation,
                            None,
                            Some(prepared),
                            front,
                            cx,
                        )?;
                    }
                    Runtime::Live { .. } => unreachable!("stopped attempt"),
                }
                let view = root.pi_terminal(session, cx).ok_or("Pi did not launch.")?;
                if view.read(cx).runtime_identity() != Some(nonce.as_str()) {
                    return Err("The reserved Pi runtime did not launch.".into());
                }
                root.continuation_receipts.mark_pi_launched(&attempt)?;
                Ok((nonce, leaf))
            });
            let _ = root.update(cx, |root, _| root.pi_launching.remove(&session));
            let (nonce, leaf) = match launch {
                Ok(Ok(launch)) => launch,
                Ok(Err(error)) => {
                    tracing::debug!(%session, %error, "Stopped Pi launch unavailable");
                    let _ = root.update(cx, |root, _| {
                        let _ = answer.send(reply(
                            root.continuation_receipts
                                .finish_pi_startup(&attempt, Outcome::Unavailable),
                        ));
                    });
                    return;
                }
                Err(_) => return,
            };
            let mut submitted = None;
            while Instant::now() < deadline {
                let Ok(target) = root.update(cx, |root, cx| {
                    let Some(view) = root.pi_terminal(session, cx) else {
                        return Err(());
                    };
                    let terminal = view.read(cx);
                    if terminal.exited() || terminal.runtime_identity() != Some(nonce.as_str()) {
                        return Err(());
                    }
                    Ok(root.pi_live_target(session, cx).ok().filter(|target| {
                        target.binding.runtime == nonce
                            && target.binding.generation == 1
                            && target.binding.session_id == attempt.conversation
                    }))
                }) else {
                    return;
                };
                let Ok(target) = target else { break };
                if let Some(target) = target {
                    let request = attempt.request_id.clone();
                    let leaf = (!leaf.is_empty()).then_some(leaf);
                    submitted = Some(
                        cx.background_executor()
                            .spawn(async move {
                                let outcome = delivery::submit_restored(
                                    &target,
                                    leaf.as_deref(),
                                    &request,
                                    &prompt,
                                    deadline,
                                );
                                (target, outcome)
                            })
                            .await,
                    );
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(25))
                    .await;
            }
            let _ = root.update(cx, |root, cx| {
                let outcome = submitted.map_or(Outcome::Unavailable, |(target, outcome)| {
                    if outcome == Outcome::Started {
                        root.confirm_pi_delivery_start(session, &target, cx);
                    }
                    outcome
                });
                let _ = answer.send(reply(
                    root.continuation_receipts
                        .finish_pi_startup(&attempt, outcome),
                ));
            });
        })
        .detach();
    }
}
