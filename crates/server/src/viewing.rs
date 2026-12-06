use crate::{Failure, Peer, peer::ScreenWork};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use guild_session::{
    server::{
        handshake::Limits,
        rpc,
        screen::{
            FRAGMENT_BYTES, Frame, Item, MAX_DELTA_BYTES, MAX_ITEM_BYTES, Row, Screen,
            ScreenBudget, ScreenMemory, TRANSFER_TIMEOUT,
        },
    },
    transport::WriteGrant,
};
use guild_terminal::terminal::emulator::{Emulator, RenderSource};
use serde_json::{Value, value::RawValue};

type Piece = Box<RawValue>;
use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
    time::Instant,
};
use uuid::Uuid;

pub(crate) const RESYNC: Failure = (
    rpc::RESYNC_REQUIRED,
    "a complete current terminal screen is required",
);
const PAYLOAD_LIMIT: usize = Limits::V1.terminal_frame_bytes - 4096;

#[derive(Default)]
pub(crate) struct View {
    projection: Arc<Mutex<Option<Cut>>>,
    grant: Option<(u64, Arc<WriteGrant>)>,
}

// A rejected transfer can seed immutable history, never an acknowledgment.
enum Cut {
    Active(Transfer),
    Retired(Screen),
}

impl Cut {
    fn into_screen(self) -> Screen {
        match self {
            Self::Active(transfer) => transfer.screen,
            Self::Retired(screen) => screen,
        }
    }
}

struct Transfer {
    transfer: Uuid,
    screen: Screen,
    next: usize,
    ended: bool,
    fragment: Option<Fragments>,
    delta: Option<Parts>,
}

struct Parts {
    rows: Vec<Arc<Row>>,
    expires: Instant,
    remaining: usize,
}

struct Fragments {
    item: Item,
    bytes: Vec<u8>,
    offset: usize,
    _memory: ScreenMemory,
}

impl Fragments {
    fn new(item: Item, value: &impl serde::Serialize) -> Result<Self, Failure> {
        Self::with_budget(item, value, ScreenBudget::shared())
    }

    fn with_budget(
        item: Item,
        value: &impl serde::Serialize,
        budget: &ScreenBudget,
    ) -> Result<Self, Failure> {
        let mut count = Budget::new(MAX_ITEM_BYTES, io::sink());
        serde_json::to_writer(&mut count, value).map_err(|_| RESYNC)?;
        let size = MAX_ITEM_BYTES - count.remaining;
        let memory = budget.reserve(size).map_err(|_| RESYNC)?;
        let mut bytes = Vec::with_capacity(size);
        serde_json::to_writer(Budget::new(size, &mut bytes), value).map_err(|_| RESYNC)?;
        Ok(Self {
            item,
            bytes,
            offset: 0,
            _memory: memory,
        })
    }

    fn next(&mut self, transfer: Uuid) -> (Frame, bool) {
        let end = (self.offset + FRAGMENT_BYTES).min(self.bytes.len());
        let last = end == self.bytes.len();
        let frame = Frame::Fragment {
            transfer,
            item: self.item,
            offset: self.offset,
            data: STANDARD.encode(&self.bytes[self.offset..end]),
            last,
        };
        self.offset = end;
        (frame, last)
    }
}

impl View {
    pub fn begin(&mut self, source: RenderSource) -> ScreenWork {
        if let Some((_, grant)) = self.grant.take() {
            grant.revoke();
        }
        let projection = self.projection.clone();
        Box::new(move |cancelled| {
            let previous = projection.lock().unwrap().take().map(Cut::into_screen);
            let screen = source.cut(previous.as_ref(), cancelled).ok_or(RESYNC)?;
            drop(previous);
            let (transfer, begin) = Transfer::begin(screen, None)?;
            *projection.lock().unwrap() = Some(Cut::Active(transfer));
            Ok(begin)
        })
    }

    pub fn next(&self, transfer: Uuid, offset: usize) -> ScreenWork {
        let projection = self.projection.clone();
        let grant = self.grant.as_ref().map(|(_, grant)| grant.clone());
        Box::new(move |_| {
            let mut projection = projection.lock().unwrap();
            let Some(Cut::Active(current)) = &mut *projection else {
                return Err(RESYNC);
            };
            let multipart = current.delta.is_some();
            let result = if multipart && !grant.as_ref().is_some_and(|grant| grant.is_active()) {
                Err(RESYNC)
            } else {
                current.next(transfer, offset)
            };
            if multipart && result.is_err() {
                if let Some(grant) = grant {
                    grant.revoke();
                }
                *projection = projection.take().map(|cut| Cut::Retired(cut.into_screen()));
            }
            result
        })
    }

    pub fn delta(
        &self,
        emulator: &Emulator,
        base: u64,
        multipart: bool,
    ) -> Result<ScreenWork, Failure> {
        let grant = self.grant(emulator.surface_epoch()).ok_or(RESYNC)?;
        let source = emulator.render_source();
        let projection = self.projection.clone();
        Ok(Box::new(move |cancelled| {
            let mut projection = projection.lock().unwrap();
            let Some(Cut::Active(view)) = &mut *projection else {
                return Err(RESYNC);
            };
            let result = view.delta(&source, base, multipart, cancelled);
            if result.is_err() {
                grant.revoke();
                *projection = projection.take().map(|cut| Cut::Retired(cut.into_screen()));
            }
            result
        }))
    }

    pub fn acknowledge(
        &mut self,
        peer: &Peer,
        transfer: Uuid,
        revision: u64,
        emulator: &Emulator,
    ) -> Result<Value, Failure> {
        // One request per peer: no screen work can be in flight during its ack.
        let mut projection = self.projection.try_lock().map_err(|_| RESYNC)?;
        let Some(Cut::Active(view)) = &mut *projection else {
            return Err(RESYNC);
        };
        let epoch = view.screen.header.epoch;
        if !view.ended
            || view.transfer != transfer
            || view.screen.header.revision != revision
            || epoch != emulator.surface_epoch()
        {
            return Err(RESYNC);
        }
        if let Some(parts) = &view.delta {
            if Instant::now() >= parts.expires
                || !self
                    .grant
                    .as_ref()
                    .is_some_and(|(_, grant)| grant.is_active())
            {
                return Err(RESYNC);
            }
            // Keep effects and already-admitted writes scoped to the same lease.
            view.delta = None;
            return Ok(Value::Null);
        }
        if self.grant.is_none() {
            let grant = Arc::new(
                WriteGrant::new()
                    .map_err(|_| (rpc::ADMISSION_REFUSED, "terminal input is unavailable"))?,
            );
            if !peer.register_grant(&grant) || !emulator.grant_screen(epoch, grant.clone()) {
                return Err(RESYNC);
            }
            self.grant = Some((epoch, grant));
        }
        Ok(Value::Null)
    }

    pub fn grant(&self, epoch: u64) -> Option<Arc<WriteGrant>> {
        let (granted_epoch, grant) = self.grant.as_ref()?;
        if *granted_epoch != epoch || !grant.is_active() {
            return None;
        }
        let projection = self.projection.try_lock().ok()?;
        match &*projection {
            Some(Cut::Active(view)) if view.ended && view.delta.is_none() => Some(grant.clone()),
            _ => None,
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        if let Some((_, grant)) = &self.grant {
            grant.revoke();
        }
    }
}

impl Transfer {
    fn begin(
        screen: Screen,
        delta: Option<(u64, Vec<Arc<Row>>)>,
    ) -> Result<(Self, Piece), Failure> {
        let transfer = Uuid::new_v4();
        let begin = |header| match &delta {
            Some((base, rows)) => payload(Frame::DeltaBegin {
                transfer,
                base: *base,
                revision: screen.header.revision,
                header,
                rows: rows.len(),
            }),
            None => payload(Frame::Begin {
                transfer,
                header,
                rows: screen.rows.len(),
            }),
        };
        let (begin, fragment) = match begin(Some(screen.header.clone())) {
            Ok(frame) => (frame, None),
            Err(_) => (
                begin(None)?,
                Some(Fragments::new(Item::Header, &screen.header)?),
            ),
        };
        Ok((
            Self {
                transfer,
                screen,
                next: 0,
                ended: false,
                fragment,
                delta: delta.map(|(_, rows)| Parts {
                    rows,
                    expires: Instant::now() + TRANSFER_TIMEOUT,
                    remaining: MAX_DELTA_BYTES - begin.get().len(),
                }),
            },
            begin,
        ))
    }

    pub fn next(&mut self, transfer: Uuid, offset: usize) -> Result<Piece, Failure> {
        if transfer != self.transfer
            || offset != self.next
            || self
                .delta
                .as_ref()
                .is_some_and(|parts| Instant::now() >= parts.expires || self.ended)
        {
            return Err(RESYNC);
        }
        let frame = self.part(offset)?;
        if let Some(parts) = &mut self.delta {
            parts.remaining = parts
                .remaining
                .checked_sub(frame.get().len())
                .ok_or(RESYNC)?;
        }
        Ok(frame)
    }

    fn part(&mut self, offset: usize) -> Result<Piece, Failure> {
        let transfer = self.transfer;
        if self.fragment.is_some() {
            return self.next_fragment();
        }
        let rows = self
            .delta
            .as_ref()
            .map_or(self.screen.rows.as_slice(), |parts| &parts.rows);
        if self.ended || offset == rows.len() {
            self.ended = true;
            return payload(Frame::End {
                transfer,
                revision: self.screen.header.revision,
            });
        }
        let mut bytes = Vec::new();
        write!(
            bytes,
            r#"{{"kind":"chunk","transfer":"{transfer}","offset":{offset},"rows":["#
        )
        .unwrap();
        let mut end = offset;
        for row in &rows[offset..] {
            let checkpoint = bytes.len();
            if checkpoint == PAYLOAD_LIMIT - 2 {
                break;
            }
            if end != offset {
                bytes.push(b',');
            }
            let room = PAYLOAD_LIMIT - bytes.len() - 2;
            if serde_json::to_writer(Budget::new(room, &mut bytes), row).is_err() {
                bytes.truncate(checkpoint);
                break;
            }
            end += 1;
        }
        if end == offset {
            self.fragment = Some(Fragments::new(
                Item::Row { ordinal: offset },
                &rows[offset],
            )?);
            return self.next_fragment();
        }
        bytes.extend_from_slice(b"]}");
        self.next = end;
        json_payload(bytes)
    }

    fn next_fragment(&mut self) -> Result<Piece, Failure> {
        let fragments = self.fragment.as_mut().unwrap();
        let (frame, last) = fragments.next(self.transfer);
        if last {
            if matches!(fragments.item, Item::Row { .. }) {
                self.next += 1;
            }
            self.fragment = None;
        }
        payload(frame)
    }

    fn delta(
        &mut self,
        source: &RenderSource,
        base: u64,
        multipart: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Piece, Failure> {
        if self.screen.header.revision != base {
            return Err(RESYNC);
        }
        if source.revision() == base {
            return payload(Frame::Unchanged { revision: base });
        }
        let screen = source.cut(Some(&self.screen), cancelled).ok_or(RESYNC)?;
        if screen.header.epoch != self.screen.header.epoch
            || screen.header.geometry != self.screen.header.geometry
        {
            return Err(RESYNC);
        }
        let rows = screen
            .rows
            .iter()
            .filter(|row| {
                let index = row.line - self.screen.header.first_row;
                self.screen
                    .rows
                    .get(index as usize)
                    .is_none_or(|previous| !Arc::ptr_eq(previous, row) && previous != *row)
            })
            .cloned()
            .collect();
        let delta = Frame::Delta {
            base,
            header: screen.header.clone(),
            rows,
        };
        match payload(&delta) {
            Err(_) if multipart => {
                let Frame::Delta { rows, .. } = delta else {
                    unreachable!()
                };
                let (transfer, begin) = Self::begin(screen, Some((base, rows)))?;
                *self = transfer;
                Ok(begin)
            }
            reply => {
                self.screen = screen;
                reply
            }
        }
    }
}

fn payload(frame: impl serde::Serialize) -> Result<Piece, Failure> {
    let mut bytes = Vec::new();
    serde_json::to_writer(Budget::new(PAYLOAD_LIMIT, &mut bytes), &frame).map_err(|_| RESYNC)?;
    json_payload(bytes)
}

fn json_payload(bytes: Vec<u8>) -> Result<Piece, Failure> {
    RawValue::from_string(String::from_utf8(bytes).map_err(|_| RESYNC)?).map_err(|_| RESYNC)
}

struct Budget<W> {
    remaining: usize,
    writer: W,
}

impl<W: Write> Budget<W> {
    fn new(remaining: usize, writer: W) -> Self {
        Self { remaining, writer }
    }
}

impl<W: Write> Write for Budget<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::other("terminal frame exceeds budget"));
        }
        let written = self.writer.write(bytes)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use guild_terminal::terminal::emulator::{GridSize, Launch};
    use std::time::{Duration, Instant};

    #[test]
    fn a_fresh_baseline_reuses_immutable_history_from_its_previous_cut() {
        let project = tempfile::tempdir().unwrap();
        let mut shell = portable_pty::CommandBuilder::new("/bin/sh");
        shell.args([
            "-c",
            "printf 'old\\nsecond\\nthird\\nfourth\\nfifth\\n\\033]2;ready\\007'; read -r _",
        ]);
        let emulator = Emulator::spawn_with(
            shell,
            project.path(),
            GridSize::new(40, 2),
            Launch::default(),
            false,
        )
        .unwrap();
        let mut view = View::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        let witness = loop {
            view.begin(emulator.render_source())(&|| false).unwrap();
            let state = view.projection.lock().unwrap();
            let Some(Cut::Active(transfer)) = &*state else {
                panic!("baseline did not start");
            };
            let screen = &transfer.screen;
            if screen.header.title.as_deref() == Some("ready") {
                assert!(screen.header.first_row < screen.header.viewport_row - 1);
                break screen.rows[0].clone();
            }
            assert!(Instant::now() < deadline);
            drop(state);
            std::thread::sleep(Duration::from_millis(5));
        };
        view.begin(emulator.render_source())(&|| false).unwrap();
        let state = view.projection.lock().unwrap();
        let Some(Cut::Active(transfer)) = &*state else {
            panic!("replacement baseline did not start");
        };
        let fresh = &transfer.screen.rows[0];
        assert_eq!(fresh, &witness);
        assert!(
            Arc::ptr_eq(fresh, &witness),
            "baseline rebuilt immutable history"
        );
    }
}
