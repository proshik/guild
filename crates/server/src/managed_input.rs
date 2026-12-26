use crate::hooks::Rollout;
use guild_session::{
    SessionId,
    codex_transcript::{Probe, ReadRequest, ReadResult, SessionStartBoundary},
    status::{Latch, Signal, Status},
};
use guild_terminal::terminal::emulator::InputProgress;
use serde_json::Value;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(crate) const NOT_READY: crate::Failure = (
    guild_session::server::rpc::ADMISSION_REFUSED,
    "managed live input is not qualified; no input sent",
);

#[derive(PartialEq)]
pub(crate) struct LiveOwner {
    pub rollout: Arc<Rollout>,
    pub revision: u64,
    pub turn: String,
    pub rollout_end: u64,
    pub leader: u32,
    pub foreground: i32,
    pub conversation: Uuid,
}

impl LiveOwner {
    pub fn inspect(&self, until: Instant) -> Result<SessionStartBoundary, crate::Failure> {
        use guild_terminal::terminal::continuation::{
            inspect_foreground_until, inspect_pinned_until,
        };
        let foreground = || {
            inspect_foreground_until(
                self.leader,
                self.foreground,
                guild_session::HarnessKind::Codex,
                until,
            )
            .map_err(|_| NOT_READY)
        };
        foreground()?;
        inspect_pinned_until(
            &self.conversation.to_string(),
            &self.rollout.path,
            &self.rollout.file,
            Some(self.leader),
            until,
        )
        .map_err(|_| NOT_READY)?;
        foreground()?;
        SessionStartBoundary::capture_pinned(&self.rollout.file)
            .filter(|boundary| {
                boundary.names_file(self.rollout.key) && boundary.ends_at(self.rollout_end)
            })
            .ok_or(NOT_READY)
    }
}

pub(crate) struct CodexRuntime {
    pub conversation: Uuid,
    pub rollout: Arc<Rollout>,
    pub revision: u64,
    pub started_epoch: Option<u64>,
    probe: Probe,
    latch: Latch,
    epoch: Option<u64>,
    read: Option<mpsc::Receiver<Option<ReadResult>>>,
    next_read: Instant,
}

impl CodexRuntime {
    pub fn new(
        conversation: Uuid,
        rollout: Rollout,
        startup: Option<SessionStartBoundary>,
    ) -> Self {
        let mut runtime = Self {
            conversation,
            rollout: Arc::new(rollout),
            revision: 0,
            started_epoch: None,
            probe: Probe::new(guild_session::harness::CodexHarness::home(), None),
            latch: Latch::default(),
            epoch: None,
            read: None,
            next_read: Instant::now(),
        };
        runtime.probe.select(&conversation.to_string());
        if let Some(boundary) = startup.filter(|boundary| boundary.names_file(runtime.rollout.key))
        {
            runtime.submitted(0, boundary);
        }
        runtime
    }

    pub fn submitted(&mut self, epoch: u64, boundary: SessionStartBoundary) {
        self.revision += 1;
        self.epoch = Some(epoch);
        self.read = None;
        self.next_read = Instant::now();
        self.probe.baseline_pinned(
            &self.conversation.to_string(),
            self.rollout.path.clone(),
            boundary,
        );
    }

    pub fn invalidate(&mut self) {
        self.revision += 1;
        self.epoch = None;
        self.read = None;
    }

    pub fn hook(
        &mut self,
        session: SessionId,
        signal: Signal,
        payload: &Value,
        input: InputProgress,
    ) {
        self.revision += 1;
        if let Some(signal) = self.probe.observe_hook(payload, signal, false) {
            self.latch.apply_payload(session, signal, payload);
        }
        if signal == Signal::SessionEnded {
            self.invalidate();
        } else if self.epoch == Some(input.epoch)
            && matches!(
                payload["hook_event_name"].as_str(),
                Some(
                    "UserPromptSubmit"
                        | "PreToolUse"
                        | "PermissionRequest"
                        | "PostToolUse"
                        | "PostToolUseFailure"
                        | "Stop"
                )
            )
            && let Some(turn) = payload["turn_id"]
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
        {
            self.probe.pin_runtime_turn(turn);
        }
    }

    pub fn completion(&self, session: SessionId, input: InputProgress) -> Option<(&str, u64)> {
        if self.epoch != Some(input.epoch)
            || input.pending != 0
            || !matches!(self.latch.observed_status(session), "done" | "idle")
        {
            return None;
        }
        self.probe.pinned_completion_for(input.epoch)
    }

    pub fn tick(&mut self, session: SessionId, input: InputProgress, reads: &mut RolloutReads) {
        if self.epoch != Some(input.epoch) || input.pending != 0 {
            return;
        }
        if let Some(read) = &self.read {
            match read.try_recv() {
                Ok(Some(result)) => {
                    self.read = None;
                    let waiting = matches!(self.latch.status(session), Status::Waiting(_));
                    for event in self.probe.apply(result, waiting) {
                        if event.acknowledges_input(input.epoch) {
                            self.latch
                                .apply_payload(session, event.signal, &event.payload);
                        }
                    }
                    if self
                        .probe
                        .take_runtime_starts_for(input.epoch)
                        .next()
                        .is_some()
                    {
                        self.started_epoch = Some(input.epoch);
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                _ => {
                    self.invalidate();
                    return;
                }
            }
        }
        if Instant::now() >= self.next_read {
            self.next_read = Instant::now() + Duration::from_millis(70);
            let request =
                self.probe
                    .request_for_input(&self.conversation.to_string(), input.epoch, true);
            self.read = reads.start(request, self.rollout.clone());
        }
    }
}

struct ReadJob {
    request: ReadRequest,
    rollout: Arc<Rollout>,
    reply: mpsc::SyncSender<Option<ReadResult>>,
}

#[derive(Default)]
pub(crate) struct RolloutReads(Option<mpsc::SyncSender<ReadJob>>);

impl RolloutReads {
    fn start(
        &mut self,
        request: ReadRequest,
        rollout: Arc<Rollout>,
    ) -> Option<mpsc::Receiver<Option<ReadResult>>> {
        if self.0.is_none() {
            let (queue, inbox) = mpsc::sync_channel::<ReadJob>(8);
            std::thread::Builder::new()
                .name("guild-server-rollout".into())
                .spawn(move || {
                    while let Ok(job) = inbox.recv() {
                        let read = job
                            .request
                            .read_pinned(job.rollout.path.clone(), &job.rollout.file);
                        let _ = job.reply.send(read);
                    }
                })
                .ok()?;
            self.0 = Some(queue);
        }
        let (reply, received) = mpsc::sync_channel(1);
        self.0
            .as_ref()?
            .try_send(ReadJob {
                request,
                rollout,
                reply,
            })
            .ok()?;
        Some(received)
    }
}
