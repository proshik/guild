use crate::{Failure, terminals::Terminals};
use base64::Engine as _;
use guild_session::{
    SessionId,
    overlay::{Board, Content, MAX_TEXT_BYTES, Target},
    server::{client::TerminalId, handshake::PASTE_PART_BYTES, rpc},
    terminal_job::{JobId, JobReceipt, Presentation},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use uuid::Uuid;

const INVALID: Failure = (-32602, "invalid overlay request");
const REFUSED: Failure = (
    rpc::ADMISSION_REFUSED,
    "overlay is unavailable for this session",
);
pub(crate) const COVERED: Failure = (
    rpc::ADMISSION_REFUSED,
    "managed live input is covered by a visible overlay",
);

#[derive(Default)]
pub(crate) struct Overlays {
    board: Board,
    job_scopes: std::collections::HashMap<JobId, Option<SessionId>>,
    upload: Option<Upload>,
    revision: u64,
}

struct Upload {
    transfer: Uuid,
    terminal: TerminalId,
    id: String,
    title: String,
    total: usize,
    bytes: Vec<u8>,
    expires: Instant,
}

#[derive(Deserialize)]
struct Begin {
    session: SessionId,
    id: String,
    title: String,
    total: usize,
}

#[derive(Deserialize)]
struct Part {
    transfer: Uuid,
    offset: usize,
    bytes: String,
}

#[derive(Deserialize)]
struct Entry {
    session: SessionId,
    id: String,
}

impl Overlays {
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn covers(&self, session: SessionId) -> bool {
        self.board.visible(&Target::Session(session)).is_some()
            || self.job_scopes.iter().any(|(&job, &scope)| {
                scope == Some(session) && self.job_presentation(job) == Presentation::Shown
            })
    }

    pub fn terminal_visible(&self, target: &Target) -> bool {
        self.board.ids_at(target).any(|id| {
            self.board.get(id).is_some_and(|entry| {
                entry.visible && matches!(entry.content, Content::Terminal { .. })
            })
        })
    }

    pub fn present_job(
        &mut self,
        job: &JobReceipt,
        session: Option<SessionId>,
        presentation: Presentation,
        terminals: &mut Terminals,
    ) -> Result<(), Failure> {
        let id = format!("terminal-{}", job.id);
        let owner = job.owner.to_string();
        match presentation {
            Presentation::Shown => {
                let target = job.target.clone().ok_or(REFUSED)?;
                if matches!(target, Target::Session(target) if Some(target) != session) {
                    return Err(REFUSED);
                }
                if let Some(session) = session {
                    terminals.revoke_managed_for(session);
                }
                self.board
                    .open(
                        &id,
                        &owner,
                        target,
                        &job.title,
                        Content::Terminal { job: job.id },
                    )
                    .map_err(|_| REFUSED)?;
                self.board.show(&id, &owner).map_err(|_| REFUSED)?;
                self.job_scopes.insert(job.id, session);
            }
            Presentation::Hidden => {
                if !self.job_scopes.contains_key(&job.id) {
                    let target = job.target.clone().ok_or(REFUSED)?;
                    if matches!(target, Target::Session(target) if Some(target) != session) {
                        return Err(REFUSED);
                    }
                    self.board
                        .open_hidden(
                            &id,
                            &owner,
                            target,
                            &job.title,
                            Content::Terminal { job: job.id },
                        )
                        .map_err(|_| REFUSED)?;
                    self.job_scopes.insert(job.id, session);
                }
                self.board.hide(&id, &owner).map_err(|_| REFUSED)?;
            }
            Presentation::Closed => {
                if self.job_scopes.contains_key(&job.id) {
                    self.board.close(&id, &owner).map_err(|_| REFUSED)?;
                    self.job_scopes.remove(&job.id);
                }
            }
        }
        Ok(())
    }

    pub fn job_presentation(&self, job: JobId) -> Presentation {
        if !self.job_scopes.contains_key(&job) {
            return Presentation::Closed;
        }
        match self.board.get(&format!("terminal-{job}")) {
            Some(overlay) if overlay.visible => Presentation::Shown,
            Some(_) => Presentation::Hidden,
            None => Presentation::Closed,
        }
    }

    pub(crate) fn close_session(&mut self, session: SessionId) {
        if self
            .upload
            .as_ref()
            .is_some_and(|upload| upload.terminal.session == session)
        {
            self.upload = None;
        }
        self.board.project_text(session, Vec::new());
        self.job_scopes.retain(|job, scope| {
            if *scope != Some(session) {
                return true;
            }
            let id = format!("terminal-{job}");
            if let Some(owner) = self.board.get(&id).map(|entry| entry.owner.clone()) {
                self.board.close(&id, &owner).expect("current job overlay");
            }
            false
        });
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn detach(&mut self) {
        self.upload = None;
    }

    pub(crate) fn expire(&mut self) {
        if self
            .upload
            .as_ref()
            .is_some_and(|upload| Instant::now() >= upload.expires)
        {
            self.detach();
        }
    }

    pub(crate) fn request(
        &mut self,
        method: &str,
        params: Value,
        terminals: &mut Terminals,
    ) -> Result<Value, Failure> {
        match method {
            "overlay.text.begin" => {
                let request: Begin = serde_json::from_value(params).map_err(|_| INVALID)?;
                if request.total > MAX_TEXT_BYTES
                    || request.id.is_empty()
                    || request.id.len() > 128
                    || request.title.len() > 512
                {
                    return Err(INVALID);
                }
                if self.upload.is_some() {
                    return Err(REFUSED);
                }
                let terminal = terminals.active_session(request.session).ok_or(REFUSED)?;
                let transfer = Uuid::new_v4();
                let upload = Upload {
                    transfer,
                    terminal,
                    id: request.id,
                    title: request.title,
                    total: request.total,
                    bytes: Vec::with_capacity(request.total),
                    expires: Instant::now() + Duration::from_secs(5),
                };
                if request.total == 0 {
                    self.complete(upload, terminals)?;
                } else {
                    self.upload = Some(upload);
                }
                Ok(json!({"transfer": transfer}))
            }
            "overlay.text.part" => {
                let part: Part = serde_json::from_value(params).map_err(|_| INVALID)?;
                if self
                    .upload
                    .as_ref()
                    .is_none_or(|upload| upload.transfer != part.transfer)
                {
                    return Err(REFUSED);
                }
                let mut upload = self.upload.take().unwrap();
                if part.offset != upload.bytes.len()
                    || part.bytes.len() > PASTE_PART_BYTES.div_ceil(3) * 4
                {
                    return Err(INVALID);
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&part.bytes)
                    .map_err(|_| INVALID)?;
                if bytes.is_empty()
                    || bytes.len() > PASTE_PART_BYTES
                    || bytes.len() > upload.total - upload.bytes.len()
                {
                    return Err(INVALID);
                }
                upload.bytes.extend_from_slice(&bytes);
                let complete = upload.bytes.len() == upload.total;
                if complete {
                    self.complete(upload, terminals)?;
                } else {
                    self.upload = Some(upload);
                }
                Ok(json!({"complete": complete}))
            }
            "overlay.list" => {
                let session =
                    serde_json::from_value(params["session"].clone()).map_err(|_| INVALID)?;
                let target = Target::Session(session);
                let text_only = params["text_only"].as_bool().unwrap_or(false);
                let owner = session.to_string();
                let ids = self
                    .board
                    .ids_at(&target)
                    .filter(|id| {
                        self.board.get(id).is_some_and(|entry| {
                            entry.owner == owner
                                && (!text_only || matches!(entry.content, Content::Text { .. }))
                        })
                    })
                    .collect::<Vec<_>>();
                Ok(json!(ids))
            }
            _ => {
                let entry: Entry = serde_json::from_value(params).map_err(|_| INVALID)?;
                let owner = entry.session.to_string();
                let existing = self
                    .board
                    .get(&entry.id)
                    .filter(|overlay| {
                        overlay.target == Target::Session(entry.session) && overlay.owner == owner
                    })
                    .ok_or(REFUSED)?;
                match method {
                    "overlay.get" => return Ok(json!(existing)),
                    "overlay.show" => {
                        terminals.revoke_managed_for(entry.session);
                        self.board.show(&entry.id, &owner)
                    }
                    "overlay.hide" => self.board.hide(&entry.id, &owner),
                    "overlay.close" => {
                        let job = match existing.content {
                            Content::Terminal { job } => Some(job),
                            _ => None,
                        };
                        let result = self.board.close(&entry.id, &owner);
                        if result.is_ok()
                            && let Some(job) = job
                        {
                            self.job_scopes.remove(&job);
                        }
                        result
                    }
                    _ => return Err(INVALID),
                }
                .map_err(|_| REFUSED)?;
                self.revision = self.revision.wrapping_add(1);
                Ok(json!(true))
            }
        }
    }

    fn complete(&mut self, upload: Upload, terminals: &mut Terminals) -> Result<(), Failure> {
        let session = upload.terminal.session;
        if terminals.active_session(session) != Some(upload.terminal) {
            return Err(REFUSED);
        }
        let owner = session.to_string();
        let target = Target::Session(session);
        let text = String::from_utf8(upload.bytes).map_err(|_| INVALID)?;
        if self.board.get(&upload.id).is_none() {
            terminals.revoke_managed_for(session);
        }
        self.board
            .open(
                &upload.id,
                &owner,
                target,
                &upload.title,
                Content::Text { text },
            )
            .map_err(|_| REFUSED)?;
        self.revision = self.revision.wrapping_add(1);
        Ok(())
    }
}
