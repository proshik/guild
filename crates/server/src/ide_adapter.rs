use crate::Failure;
use guild_session::server::{
    ide::{Answer, Event, Exchange, Reply},
    rpc,
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    io,
    path::Path,
    process::{Child, Command, Stdio},
};
use uuid::Uuid;

const MAX_PARKED: usize = 32;
const STALE: Failure = (
    rpc::ADMISSION_REFUSED,
    "IDE request no longer belongs to this Desktop",
);

pub(crate) struct Adapter {
    child: Child,
    port: Option<u16>,
    applied: Option<Uuid>,
    waiting: Option<(Uuid, std::sync::mpsc::SyncSender<()>)>,
    queued: VecDeque<Event>,
    parked: Vec<(u64, Value)>,
    answers: VecDeque<Answer>,
}

impl Adapter {
    pub fn start(binary: &Path, state: &Path, boot: Uuid) -> io::Result<Self> {
        Ok(Self {
            child: Command::new(binary)
                .arg("--session-server")
                .arg(state)
                .arg(boot.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()?,
            port: None,
            applied: None,
            waiting: None,
            queued: VecDeque::new(),
            parked: Vec::new(),
            answers: VecDeque::new(),
        })
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn ready(&self, attachment: Uuid) -> bool {
        self.applied == Some(attachment)
    }

    pub fn wait_for(&mut self, attachment: Uuid) -> Option<std::sync::mpsc::Receiver<()>> {
        // Only the interactive peer can launch, with one request in flight.
        if self.ready(attachment) {
            return None;
        }
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        self.waiting = Some((attachment, send));
        Some(receive)
    }

    pub fn detach(&mut self) {
        self.waiting = None;
        self.applied = None;
        self.queued.clear();
        self.parked.clear();
        self.answers.clear();
    }

    pub fn poll(&mut self) -> Option<Event> {
        self.queued.pop_front()
    }

    pub fn answer(&mut self, answer: Answer) -> Result<(), Failure> {
        let index = self
            .parked
            .iter()
            .position(|(connection, id)| *connection == answer.connection && *id == answer.id)
            .ok_or(STALE)?;
        if self.answers.len() == MAX_PARKED {
            return Err(STALE);
        }
        self.parked.swap_remove(index);
        self.answers.push_back(answer);
        Ok(())
    }

    pub fn exchange(
        &mut self,
        request: Exchange,
        attachment: Option<Uuid>,
    ) -> Result<Reply, Failure> {
        if request.port == 0 || self.port.is_some_and(|port| port != request.port) {
            return Err(STALE);
        }
        self.port = Some(request.port);
        self.applied = request
            .applied
            .filter(|applied| Some(*applied) == attachment);
        if self.waiting.as_ref().is_some_and(|(id, _)| self.ready(*id))
            && let Some((_, sender)) = self.waiting.take()
        {
            let _ = sender.try_send(());
        }
        let mut routed = false;
        if let Some(event) = request.event
            && let Some(current) = attachment
            && event.attachment() == Some(current)
        {
            match &event.event {
                Event::Ask { connection, id, .. }
                    if self.parked.len() < MAX_PARKED
                        && self.queued.len() < MAX_PARKED
                        && !self.parked.contains(&(*connection, id.clone())) =>
                {
                    self.parked.push((*connection, id.clone()));
                    self.queued.push_back(event.event);
                    routed = true;
                }
                Event::Gone { connection } => {
                    self.parked.retain(|(candidate, _)| candidate != connection);
                    self.answers
                        .retain(|answer| &answer.connection != connection);
                    self.queued.retain(|event| !matches!(event, Event::Ask {connection: candidate, ..} if candidate == connection));
                    if self.queued.len() < MAX_PARKED {
                        self.queued.push_back(event.event);
                    }
                }
                _ => {}
            }
        }
        Ok(Reply {
            routed,
            attachment,
            answer: self.answers.pop_front(),
        })
    }
}

impl Drop for Adapter {
    fn drop(&mut self) {
        if self.child.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
