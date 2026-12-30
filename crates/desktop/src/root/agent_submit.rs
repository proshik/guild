//! One terminal submission path for authorized UI gestures and provenance-checked CLI requests.
use super::command::{BEGIN_PATIENCE, Settles};
use crate::{Root, terminal::view::pi::delivery};
use gpui::Context;
use guild_session::{SessionId, command::Answer};
/// Provenance-checked CLI input.
#[derive(Clone, Copy)]
pub(crate) enum Origin {
    Command,
}
impl Origin {
    pub(super) fn refusal(
        self,
        status: &str,
        turned: bool,
        _initial_prompt: bool,
        accepts_submission: bool,
    ) -> Option<&'static str> {
        if !accepts_submission {
            return Some("its terminal is not reading a prompt — look at its tab");
        }
        guild_session::command::refuses_send(true, false, status, turned)
    }
}

impl Root {
    pub(super) fn pi_live_target(
        &self,
        id: SessionId,
        cx: &gpui::App,
    ) -> Result<delivery::Target, String> {
        let unavailable =
            || "Pi live input is unavailable. Type directly in the Pi tab.".to_owned();
        let record = self
            .desk
            .session(id)
            .filter(|record| record.open)
            .ok_or_else(unavailable)?;
        let view = self.pi_terminal(id, cx).ok_or_else(unavailable)?;
        let terminal = view.read(cx);
        let binding = terminal
            .pi_delivery_target(
                record.harness_session.as_deref().ok_or_else(unavailable)?,
                record.pi_session_file.as_deref().ok_or_else(unavailable)?,
            )
            .ok_or_else(unavailable)?;
        if !matches!(
            terminal.pi_status(),
            Some("done" | "idle" | "failed" | "cancelled")
        ) {
            return Err("Pi is busy or waiting for input in its tab.".into());
        }
        if self.tabs.iter().any(|tab| {
            tab.panes.bodies().iter().any(|(pane, body)| {
                body.session() == Some(id)
                    && (self
                        .overlays
                        .visible(&guild_session::overlay::Target::Session(id))
                        .is_some()
                        || self
                            .overlays
                            .visible(&guild_session::overlay::Target::Pane(*pane))
                            .is_some())
            })
        }) {
            return Err("Pi input is covered by an overlay.".into());
        }
        Ok(binding)
    }

    fn submit_pi_agent_prompt(
        &mut self,
        id: SessionId,
        text: &str,
        answer: std::sync::mpsc::Sender<Answer>,
        cx: &mut Context<Self>,
    ) {
        let prepared = (|| {
            let target = self.pi_live_target(id, cx)?;
            if self.continuation_receipts.unresolved(
                id,
                guild_session::HarnessKind::Pi,
                &target.binding.session_id,
            )? {
                return Err("An unresolved Pi continuation still owns delivery.".into());
            }
            Ok(target)
        })();
        let target = match prepared {
            Ok(target) => target,
            Err(because) => {
                let _ = answer.send(Answer::Refused { because });
                return;
            }
        };
        let text = text.to_owned();
        cx.spawn(async move |root, cx| {
            let (target, outcome) = cx
                .background_executor()
                .spawn(async move {
                    let outcome = delivery::submit(
                        &target.socket,
                        &target.binding,
                        &SessionId::new().to_string(),
                        &text,
                    );
                    (target, outcome)
                })
                .await;
            let _ = root.update(cx, |root, cx| {
                let result = if outcome == delivery::Outcome::Started {
                    root.confirm_pi_delivery_start(id, &target, cx);
                    Answer::Sent {
                        session: id.to_string(),
                    }
                } else {
                    Answer::Refused {
                        because: delivery::description(outcome).into(),
                    }
                };
                let _ = answer.send(result);
            });
        })
        .detach();
    }

    pub(super) fn confirm_pi_delivery_start(
        &self,
        id: SessionId,
        target: &delivery::Target,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = self.pi_terminal(id, cx) {
            view.update(cx, |view, _| view.confirm_pi_delivery_start(target));
        }
    }

    pub(crate) fn submit_agent_prompt(
        &mut self,
        id: SessionId,
        text: &str,
        origin: Origin,
        answer: std::sync::mpsc::Sender<Answer>,
        cx: &mut Context<Self>,
    ) {
        let session = id.to_string();
        let session = session.as_str();
        let refuse = |because: String| {
            let _ = answer.send(Answer::Refused { because });
        };
        if !super::server::embedded(cx) && !self.desk.session(id).is_some_and(|r| r.task) {
            refuse(super::server::UNAVAILABLE.into());
            return;
        }
        let Some(record) = self.desk.session(id) else {
            refuse("Session is no longer open".into());
            return;
        };
        if super::server::embedded(cx)
            && record.runs.harness() == Some(guild_session::HarnessKind::Pi)
        {
            self.submit_pi_agent_prompt(id, text, answer, cx);
            return;
        }
        if !record.open {
            refuse("Session is closed".into());
            return;
        }
        if self.continuation_starts.contains_key(&id) {
            refuse(
                "Managed continuation is awaiting its exact runtime start; inspect its receipt"
                    .into(),
            );
            return;
        }
        let status = self.board.observed_status(id);
        let turned = record.had_turn;
        let record_open = record.open;
        let Some(view) =
            self.tabs
                .iter()
                .flat_map(crate::Tab::bodies)
                .find_map(|body| match body {
                    crate::Body::Terminal { session, view, .. } if *session == id => {
                        Some(view.clone())
                    }
                    _ => None,
                })
        else {
            // Closed — or open in a workspace not restored since the start,
            // which has no tab either: `session resume` brings back both.
            // M13.3: the orchestrator reported on 2026-09-29 had no way back.
            let in_a_tab = self
                .tabs
                .iter()
                .any(|tab| tab.sessions().any(|shown| shown == id));
            refuse(if in_a_tab {
                format!("session {session} is not open in a terminal tab")
            } else if record_open {
                format!(
                    "session {session} has no tab yet — bring it back with `guild session resume {session}`, then send"
                )
            } else {
                format!(
                    "session {session} is closed — bring it back with `guild session resume {session}`, then send"
                )
            });
            return;
        };
        if self
            .pending_settle
            .iter()
            .any(|(settles, _, _)| settles.session() == Some(id))
        {
            refuse("A request is already awaiting delivery".into());
            return;
        }
        if record.runs.harness() != Some(guild_session::HarnessKind::Pi)
            && let Some(because) = origin.refusal(
                status,
                turned,
                view.read(cx).initial_prompt(),
                view.read(cx).accepts_submission(),
            )
        {
            refuse(format!("{session}: {because}"));
            return;
        }
        if view.read(cx).exited() {
            refuse("Agent process has exited".into());
            return;
        }

        if let Some(remote) = view.read(cx).server_view() {
            let Some(target) = remote
                .binding()
                .filter(|t| record.server_runtime.as_ref() == Some(t))
            else {
                refuse(super::server::LIVE_NOT_READY.into());
                return;
            };
            let Some(status) = remote
                .agent_status()
                .filter(|s| s.input.pending == 0 && s.terminal == target.terminal)
            else {
                refuse(super::server::LIVE_NOT_READY.into());
                return;
            };
            if self.continuation_is_covered(id)
                || self
                    .continuation_receipts
                    .unresolved(id, target.harness, &target.conversation)
                    .unwrap_or(true)
            {
                refuse(super::server::LIVE_NOT_READY.into());
                return;
            }
            let by = std::time::Instant::now() + BEGIN_PATIENCE;
            match remote.queue_submission(target, status.input.epoch, text.into(), by, true) {
                Ok(outcome) => self.pending_settle.push((
                    Settles::ServerTurn {
                        session: id,
                        by,
                        outcome,
                    },
                    answer,
                    Answer::Sent {
                        session: session.to_owned(),
                    },
                )),
                Err(because) => refuse(because),
            }
            return;
        }
        let conversation = self
            .desk
            .session(id)
            .and_then(|r| r.harness_session.clone());
        if !view.update(cx, |view, cx| {
            view.submit_baselined(text, conversation.as_deref().map(|c| (c, false)), cx)
        }) {
            refuse(format!("{session}: {}", view.read(cx).submission_refusal()));
            return;
        }
        // The old completion no longer describes the prompt just submitted.
        // Until a hook or rollout witnesses its start, wait/send must see unknown.
        self.forget_status(id);
        self.pending_settle.push((
            Settles::Began {
                session: id,
                by: std::time::Instant::now() + BEGIN_PATIENCE,
            },
            answer,
            Answer::Sent {
                session: session.to_owned(),
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::Origin;
    #[test]
    fn failed_send_requires_a_ready_terminal() {
        assert!(
            Origin::Command
                .refusal("failed", true, false, false)
                .is_some()
        );
        assert_eq!(Origin::Command.refusal("failed", true, false, true), None);
    }
}
