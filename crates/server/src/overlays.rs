use crate::{Failure, terminals::Terminals};
use base64::Engine as _;
use guild_session::{
    SessionId,
    overlay::{Board, Content, MAX_TEXT_BYTES, Target},
    server::{client::TerminalId, handshake::PASTE_PART_BYTES, rpc},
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
    upload: Option<Upload>,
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
    pub(crate) fn covers(&self, session: SessionId) -> bool {
        self.board.visible(&Target::Session(session)).is_some()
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
                let mut ids = self.board.ids_at(&target).collect::<Vec<_>>();
                ids.sort_unstable();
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
                    "overlay.close" => self.board.close(&entry.id, &owner),
                    _ => return Err(INVALID),
                }
                .map_err(|_| REFUSED)?;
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
            .map_err(|_| REFUSED)
    }
}
