//! Narrow native correction delivery; public task/session send authority is unchanged.
use super::*;
use crate::terminal::view::pi::delivery;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Delivery {
    Observed,
    Refused,
    Unknown,
}
impl Delivery {
    pub(super) fn stage(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::Refused => "refused",
            Self::Unknown => "unknown",
        }
    }

    fn pi(outcome: delivery::Outcome, same_owner: bool) -> Self {
        match outcome {
            delivery::Outcome::Started if same_owner => Self::Observed,
            delivery::Outcome::Refused
            | delivery::Outcome::Unavailable
            | delivery::Outcome::FailedBeforeAdmission => Self::Refused,
            _ => Self::Unknown,
        }
    }
}

pub(super) enum Completion {
    Terminal(mpsc::Receiver<Answer>),
    Pi(mpsc::Receiver<Delivery>),
}
impl Completion {
    pub(super) fn poll(&self) -> Option<Delivery> {
        let result = match self {
            Self::Terminal(receive) => receive.try_recv().map(|answer| {
                if matches!(answer, Answer::Sent { .. }) {
                    Delivery::Observed
                } else {
                    Delivery::Unknown
                }
            }),
            Self::Pi(receive) => receive.try_recv(),
        };
        match result {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Delivery::Unknown),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

impl Root {
    pub(super) fn perform_workflow_correction(
        &mut self,
        e: store::correction::Pending,
        previous: Completed,
        cx: &mut Context<Self>,
    ) {
        self.refresh_reconciliation_observations(cx);
        self.refresh_handoff_prompts(cx);
        let valid = self.workflow_parent_binding(&e.origin, cx).is_ok()
            && (e.origin.harness != guild_session::HarnessKind::Pi
                || self.workflow_pi_owner(e.origin.session, cx) == e.origin_pi_owner)
            && self
                .reconciliation_native_permit(e.run, e.native.as_ref(), cx)
                .is_ok()
            && self.workflows.as_ref().is_some_and(|q| {
                q.prompts
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&e.prompt.native.binding.session.to_string())
                    == Some(&e.prompt)
            });
        if valid && !e.verified {
            if let Some(q) = self.workflows.as_mut()
                && q.send
                    .try_send(Work::CorrectionPermitted {
                        previous: Box::new(previous),
                    })
                    .is_err()
            {
                tracing::error!("correction callback lost; retained reservation remains unknown");
            }
            return;
        }
        let mut stage = "refused";
        if valid && e.verified {
            let session = e.prompt.native.binding.session;
            let completion = if e.prompt.native.binding.harness == guild_session::HarnessKind::Pi {
                self.submit_pi_workflow_correction(&e, cx).ok()
            } else {
                let (answer, receive) = mpsc::channel();
                self.submit_agent_prompt(
                    session,
                    &e.text,
                    crate::root::agent_submit::Origin::Command,
                    answer,
                    cx,
                );
                receive
                    .try_recv()
                    .is_err()
                    .then_some(Completion::Terminal(receive))
            };
            if let Some(completion) = completion {
                stage = "submitted";
                if let Some(q) = self.workflows.as_mut() {
                    q.corrections.push((e, completion));
                }
            }
        }
        if let Some(q) = self.workflows.as_mut()
            && q.send
                .try_send(Work::CorrectionSubmitted {
                    previous: Box::new(previous),
                    stage: stage.into(),
                })
                .is_err()
        {
            tracing::error!("correction submission receipt lost; no replay");
        }
    }

    fn submit_pi_workflow_correction(
        &self,
        effect: &store::correction::Pending,
        cx: &mut Context<Self>,
    ) -> Result<Completion, String> {
        let session = effect.prompt.native.binding.session;
        let owner = effect
            .prompt
            .native
            .pi_owner
            .clone()
            .ok_or("Pi correction has no reserved owner")?;
        let target = self.pi_live_target(session, cx)?;
        if self.workflow_pi_owner(session, cx).as_ref() != Some(&owner)
            || self.continuation_receipts.unresolved(
                session,
                guild_session::HarnessKind::Pi,
                &target.binding.session_id,
            )?
        {
            return Err("Pi correction owner changed or a continuation is unresolved".into());
        }
        let (answer, receive) = mpsc::channel();
        let attempt = effect.attempt.to_string();
        let text = effect.text.clone();
        cx.spawn(async move |root, cx| {
            let (target, outcome) = cx
                .background_executor()
                .spawn(async move {
                    let outcome =
                        delivery::submit(&target.socket, &target.binding, &attempt, &text);
                    (target, outcome)
                })
                .await;
            let _ = root.update(cx, |root, cx| {
                let response = Delivery::pi(
                    outcome,
                    root.workflow_pi_owner(session, cx).as_ref() == Some(&owner),
                );
                if response == Delivery::Observed {
                    root.confirm_pi_delivery_start(session, &target, cx);
                }
                let _ = answer.send(response);
            });
        })
        .detach();
        Ok(Completion::Pi(receive))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_correction_requires_start_by_the_expected_owner() {
        use delivery::Outcome;
        assert_eq!(Delivery::pi(Outcome::Started, true), Delivery::Observed);
        assert_eq!(Delivery::pi(Outcome::Started, false), Delivery::Unknown);
        assert_eq!(Delivery::pi(Outcome::Refused, true), Delivery::Refused);
        assert_eq!(Delivery::pi(Outcome::Handled, true), Delivery::Unknown);
        for admitted in [false, true] {
            assert_eq!(
                Delivery::pi(Outcome::Uncertain { admitted }, true),
                Delivery::Unknown
            );
        }
    }
}
