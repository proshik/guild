//! Rendered terminal data, independent of the emulator's grid and parser.

#![allow(missing_docs)] // Private wire vocabulary shared by crates, not a public client API.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    mem::size_of,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Frame {
    /// Begin an immutable baseline. Rows are contiguous from `header.first_row`.
    Begin {
        transfer: Uuid,
        header: Option<Header>,
        rows: usize,
    },
    /// Oversized headers or rows are assembled as one item before decoding.
    Fragment {
        transfer: Uuid,
        item: Item,
        offset: usize,
        data: String,
        last: bool,
    },
    /// A non-empty slice of the transfer's ordered rows, addressed by ordinal.
    Chunk {
        transfer: Uuid,
        offset: usize,
        rows: Vec<Arc<Row>>,
    },
    /// Ends the matching transfer, without implicitly granting input.
    End {
        transfer: Uuid,
        revision: u64,
    },
    Unchanged {
        revision: u64,
    },
    /// Replaces the changed rows, updates the retained range, then commits metadata.
    Delta {
        base: u64,
        header: Header,
        rows: Vec<Arc<Row>>,
    },
    /// The existing chunk protocol, with sparse rows against a validated base.
    DeltaBegin {
        transfer: Uuid,
        base: u64,
        revision: u64,
        header: Option<Header>,
        rows: usize,
    },
}

pub(super) fn decode_frame(json: &str) -> serde_json::Result<(Frame, ScreenMemory)> {
    let decode = ScreenBudget::shared()
        .reserve(json.len().saturating_mul(64))
        .map_err(|_| {
            <serde_json::Error as serde::de::Error>::custom(
                "terminal screen memory budget exceeded",
            )
        })?;
    #[derive(Deserialize)]
    struct Tag {
        kind: Kind,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Kind {
        Chunk,
        Delta,
        #[serde(other)]
        Other,
    }
    // The tagged enum's generic decoder first buffers every row as serde Content.
    let frame = match serde_json::from_str::<Tag>(json)?.kind {
        Kind::Chunk => {
            #[derive(Deserialize)]
            struct Chunk {
                transfer: Uuid,
                offset: usize,
                rows: Vec<Arc<Row>>,
            }
            let Chunk {
                transfer,
                offset,
                rows,
            } = serde_json::from_str(json)?;
            Ok(Frame::Chunk {
                transfer,
                offset,
                rows,
            })
        }
        Kind::Delta => {
            #[derive(Deserialize)]
            struct Delta {
                base: u64,
                header: Header,
                rows: Vec<Arc<Row>>,
            }
            let Delta { base, header, rows } = serde_json::from_str(json)?;
            Ok(Frame::Delta { base, header, rows })
        }
        Kind::Other => serde_json::from_str(json),
    }?;
    Ok((frame, decode))
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    Bell,
    ClipboardStore { text: String },
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Header,
    Row { ordinal: usize },
}

pub const MAX_ITEM_BYTES: usize = super::wire::MAX_BODY;
pub const FRAGMENT_BYTES: usize = 180 * 1024;
pub const TRANSFER_TIMEOUT: Duration = Duration::from_secs(8);
pub const MAX_DELTA_BYTES: usize = super::wire::MAX_BODY;
pub const MAX_COMBINING: usize = 64;
const MAX_RETAINED_SCREEN_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug)]
struct BudgetInner {
    used: AtomicUsize,
    limit: usize,
}

#[derive(Clone, Debug)]
pub struct ScreenBudget(Arc<BudgetInner>);

impl ScreenBudget {
    pub fn new(limit: usize) -> Self {
        Self(Arc::new(BudgetInner {
            used: AtomicUsize::new(0),
            limit,
        }))
    }

    pub fn shared() -> &'static Self {
        static BUDGET: LazyLock<ScreenBudget> =
            LazyLock::new(|| ScreenBudget::new(MAX_RETAINED_SCREEN_BYTES));
        &BUDGET
    }

    pub fn reserve(&self, bytes: usize) -> Result<ScreenMemory, Resync> {
        let mut memory = ScreenMemory {
            budget: self.clone(),
            bytes: 0,
        };
        memory.grow(bytes)?;
        Ok(memory)
    }
}

#[derive(Debug)]
pub struct ScreenMemory {
    budget: ScreenBudget,
    bytes: usize,
}

impl ScreenMemory {
    pub fn grow(&mut self, bytes: usize) -> Result<(), Resync> {
        let budget = &self.budget.0;
        budget
            .used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
                    .filter(|total| *total <= budget.limit)
            })
            .map_err(|_| Resync)?;
        self.bytes += bytes;
        Ok(())
    }

    pub fn release(&mut self, bytes: usize) {
        self.bytes -= bytes;
        self.budget.0.used.fetch_sub(bytes, Ordering::AcqRel);
    }
}

impl Drop for ScreenMemory {
    fn drop(&mut self) {
        self.release(self.bytes);
    }
}

const MAX_HISTORY: i64 = 10_000;
const MAX_COLUMNS: u16 = 512;
const MAX_ROWS: usize = MAX_HISTORY as usize + 256;

#[derive(Debug, thiserror::Error)]
#[error("terminal screen needs a fresh baseline")]
pub struct Resync;

/// A partial snapshot never replaces the most recent complete screen.
pub struct Projection {
    complete: Option<Arc<Screen>>,
    staged: Option<Staged>,
    live: bool,
    budget: ScreenBudget,
}

impl Default for Projection {
    fn default() -> Self {
        Self::with_budget(ScreenBudget::shared().clone())
    }
}

struct Staged {
    id: Uuid,
    count: usize,
    header: Option<Header>,
    rows: Vec<Arc<Row>>,
    fragment: Vec<u8>,
    delta_revision: Option<u64>,
    memory: ScreenMemory,
    reusable: Option<Arc<Screen>>,
    links: HashSet<Arc<Link>>,
}

impl Staged {
    fn accepts_header(&self, header: &Header) -> Result<(), Resync> {
        let count = row_count(header)?;
        match self.delta_revision {
            Some(revision) if self.count <= count && header.revision == revision => Ok(()),
            None if self.count == count => Ok(()),
            _ => Err(Resync),
        }
    }

    fn push_rows(&mut self, offset: usize, mut rows: Vec<Arc<Row>>) -> Result<(), Resync> {
        let header = self.header.as_ref().ok_or(Resync)?;
        if offset != self.rows.len() || rows.is_empty() || rows.len() > self.count - offset {
            return Err(Resync);
        }
        let mut previous = self.rows.last().map(|row| row.line);
        let end = header.viewport_row + i64::from(header.geometry[1]);
        for (i, row) in rows.iter().enumerate() {
            let ordered = if self.delta_revision.is_some() {
                (header.first_row..end).contains(&row.line)
                    && previous.is_none_or(|line| line < row.line)
            } else {
                row.line == header.first_row + (offset + i) as i64
            };
            if !ordered || !valid_row(row, header) {
                return Err(Resync);
            }
            previous = Some(row.line);
        }
        if let Some(old) = &self.reusable
            && old.header.epoch == header.epoch
            && old.header.geometry[0] == header.geometry[0]
        {
            for row in &mut rows {
                let matching = row
                    .line
                    .checked_sub(old.header.first_row)
                    .and_then(|i| usize::try_from(i).ok())
                    .and_then(|i| old.rows.get(i));
                if let Some(existing) = matching.filter(|existing| *existing == row) {
                    *row = existing.clone();
                }
            }
        }
        charge_rows(&self.memory.budget, &mut self.links, &mut rows)?;
        self.rows
            .try_reserve_exact(rows.len())
            .map_err(|_| Resync)?;
        self.rows.extend(rows);
        Ok(())
    }

    fn fragment(
        &mut self,
        item: Item,
        offset: usize,
        data: String,
        last: bool,
    ) -> Result<(), Resync> {
        let expected = if self.header.is_none() {
            Item::Header
        } else if self.rows.len() < self.count {
            Item::Row {
                ordinal: self.rows.len(),
            }
        } else {
            return Err(Resync);
        };
        if item != expected
            || offset != self.fragment.len()
            || data.len() > FRAGMENT_BYTES.div_ceil(3) * 4
        {
            return Err(Resync);
        }
        let _fragment = self.memory.budget.reserve(data.len())?;
        let bytes = STANDARD.decode(data).map_err(|_| Resync)?;
        if bytes.is_empty() || bytes.len() > FRAGMENT_BYTES || bytes.len() > MAX_ITEM_BYTES - offset
        {
            return Err(Resync);
        }
        self.memory.grow(bytes.len())?;
        self.fragment
            .try_reserve_exact(bytes.len())
            .map_err(|_| Resync)?;
        self.fragment.extend(bytes);
        if last {
            let bytes = std::mem::take(&mut self.fragment);
            // A fragmented row has a bounded run/cell matrix, unlike a chunk of rows.
            let decoded_size = match item {
                Item::Header => bytes.len().saturating_mul(64),
                Item::Row { .. } => {
                    bytes.len().saturating_mul(8)
                        + 2 * usize::from(MAX_COLUMNS).pow(2) * size_of::<Glyph>()
                }
            };
            let _decode = self.memory.budget.reserve(decoded_size)?;
            match item {
                Item::Header => {
                    let header: Header = serde_json::from_slice(&bytes).map_err(|_| Resync)?;
                    self.accepts_header(&header)?;
                    self.memory.grow(header.retained_bytes())?;
                    self.header = Some(header);
                }
                Item::Row { ordinal } => {
                    let row = serde_json::from_slice(&bytes).map_err(|_| Resync)?;
                    self.push_rows(ordinal, vec![row])?;
                }
            }
            self.memory.release(bytes.len());
        }
        Ok(())
    }
}

impl Projection {
    pub fn with_budget(budget: ScreenBudget) -> Self {
        Self {
            complete: None,
            staged: None,
            live: false,
            budget,
        }
    }

    pub fn current(&self) -> Option<&Screen> {
        self.complete.as_deref()
    }

    pub fn retained(&self) -> Option<Arc<Screen>> {
        self.complete.clone()
    }

    pub fn is_live(&self) -> bool {
        self.live
    }

    /// Disconnect or a framing error makes the last complete screen stale.
    pub fn invalidate(&mut self) {
        self.staged = None;
        self.live = false;
    }

    /// The returned ticket can be acknowledged only after the full transfer is installed.
    pub fn apply(&mut self, frame: Frame) -> Result<Option<(Uuid, u64)>, Resync> {
        let applied = self.apply_frame(frame);
        if applied.is_err() {
            self.invalidate();
        }
        applied
    }

    fn apply_frame(&mut self, frame: Frame) -> Result<Option<(Uuid, u64)>, Resync> {
        match frame {
            Frame::Begin {
                transfer,
                header,
                rows,
            } => self.stage(transfer, header, rows, None)?,
            Frame::DeltaBegin {
                transfer,
                base,
                revision,
                header,
                rows,
            } => {
                self.require_base(base)?;
                if revision <= base {
                    return Err(Resync);
                }
                self.stage(transfer, header, rows, Some(revision))?;
            }
            Frame::Fragment {
                transfer,
                item,
                offset,
                data,
                last,
            } => {
                let pending = self
                    .staged
                    .as_mut()
                    .filter(|stage| stage.id == transfer)
                    .ok_or(Resync)?;
                pending.fragment(item, offset, data, last)?;
            }
            Frame::Chunk {
                transfer,
                offset,
                rows,
            } => {
                let pending = self
                    .staged
                    .as_mut()
                    .filter(|stage| stage.id == transfer && stage.fragment.is_empty())
                    .ok_or(Resync)?;
                pending.push_rows(offset, rows)?;
            }
            Frame::End { transfer, revision } => {
                let stage = self.staged.take().ok_or(Resync)?;
                let header = stage.header.ok_or(Resync)?;
                if stage.id != transfer
                    || stage.count != stage.rows.len()
                    || header.revision != revision
                    || !stage.fragment.is_empty()
                {
                    return Err(Resync);
                }
                let screen = if stage.delta_revision.is_some() {
                    merge_delta(
                        self.complete.as_deref().ok_or(Resync)?,
                        header,
                        stage.rows,
                        &self.budget,
                        Some(stage.memory),
                    )?
                } else {
                    Screen::charged(header, stage.rows, stage.memory)
                };
                self.complete = Some(Arc::new(screen));
                self.live = true;
                return Ok(Some((transfer, revision)));
            }
            Frame::Delta { base, header, rows } => {
                self.complete = Some(Arc::new(merge_delta(
                    self.require_base(base)?,
                    header,
                    rows,
                    &self.budget,
                    None,
                )?));
            }
            Frame::Unchanged { revision } => {
                self.require_base(revision)?;
            }
        }
        Ok(None)
    }

    fn require_base(&self, revision: u64) -> Result<&Screen, Resync> {
        self.complete
            .as_deref()
            .filter(|screen| self.live && screen.header.revision == revision)
            .ok_or(Resync)
    }

    fn stage(
        &mut self,
        transfer: Uuid,
        header: Option<Header>,
        rows: usize,
        delta_revision: Option<u64>,
    ) -> Result<(), Resync> {
        if rows > MAX_ROWS || (rows == 0 && delta_revision.is_none()) {
            return Err(Resync);
        }
        self.invalidate();
        let memory = self.budget.reserve(
            size_of::<Screen>()
                + header.as_ref().map_or(0, Header::retained_bytes)
                + rows * size_of::<Arc<Row>>(),
        )?;
        let pending = Staged {
            id: transfer,
            count: rows,
            header,
            rows: Vec::new(),
            fragment: Vec::new(),
            delta_revision,
            memory,
            reusable: self.complete.clone(),
            links: HashSet::new(),
        };
        if let Some(header) = &pending.header {
            pending.accepts_header(header)?;
        }
        self.staged = Some(pending);
        Ok(())
    }
}

fn merge_delta(
    previous: &Screen,
    header: Header,
    mut rows: Vec<Arc<Row>>,
    budget: &ScreenBudget,
    staged: Option<ScreenMemory>,
) -> Result<Screen, Resync> {
    if header.revision <= previous.header.revision
        || header.epoch != previous.header.epoch
        || header.geometry != previous.header.geometry
        || header.viewport_row < previous.header.viewport_row
    {
        return Err(Resync);
    }
    let count = row_count(&header)?;
    let memory = if let Some(mut staged) = staged {
        staged.grow((count - rows.len()) * size_of::<Arc<Row>>())?;
        staged
    } else {
        let memory = budget.reserve(
            size_of::<Screen>() + header.retained_bytes() + count * size_of::<Arc<Row>>(),
        )?;
        charge_rows(budget, &mut HashSet::new(), &mut rows)?;
        memory
    };
    let mut changes = rows.into_iter().peekable();
    let mut next = Vec::with_capacity(count);
    for line in header.first_row..header.viewport_row + i64::from(header.geometry[1]) {
        if changes.peek().is_some_and(|row| row.line == line) {
            let row = changes.next().unwrap();
            if !valid_row(&row, &header) {
                return Err(Resync);
            }
            next.push(row);
        } else {
            let index = line
                .checked_sub(previous.header.first_row)
                .and_then(|index| usize::try_from(index).ok())
                .ok_or(Resync)?;
            next.push(previous.rows.get(index).ok_or(Resync)?.clone());
        }
    }
    if changes.next().is_some() {
        return Err(Resync);
    }
    Ok(Screen::charged(header, next, memory))
}

#[expect(
    clippy::mutable_key_type,
    reason = "Link identity excludes its allocation charge"
)]
fn charge_rows(
    budget: &ScreenBudget,
    links: &mut HashSet<Arc<Link>>,
    rows: &mut [Arc<Row>],
) -> Result<(), Resync> {
    for row in rows {
        if row.memory.charged_to(budget) {
            links.extend(row.runs.iter().filter_map(|run| run.link.clone()));
            continue;
        }
        let memory = budget.reserve(row.retained_bytes())?;
        let row = Arc::make_mut(row);
        for link in row.runs.iter_mut().filter_map(|run| run.link.as_mut()) {
            if let Some(other) = links.get(link) {
                *link = other.clone();
            } else {
                if !link.memory.charged_to(budget) {
                    let memory = budget.reserve(link.retained_bytes())?;
                    Arc::make_mut(link).memory = Allocation(Some(memory));
                }
                links.insert(link.clone());
            }
        }
        row.memory = Allocation(Some(memory));
    }
    Ok(())
}

fn row_count(header: &Header) -> Result<usize, Resync> {
    let [cols, rows] = header.geometry;
    let (line, column) = header.cursor.position;
    let history = header
        .viewport_row
        .checked_sub(header.first_row)
        .ok_or(Resync)?;
    let end = header
        .viewport_row
        .checked_add(i64::from(rows))
        .ok_or(Resync)?;
    if !(2..=MAX_COLUMNS).contains(&cols)
        || !(1..=256).contains(&rows)
        || !(0..=MAX_HISTORY).contains(&history)
        || !(header.viewport_row..end).contains(&line)
        || column >= cols
        || header.palette.iter().any(|(index, _)| *index > 268)
    {
        return Err(Resync);
    }
    Ok((i64::from(rows) + history) as usize)
}

fn valid_row(row: &Row, header: &Header) -> bool {
    let cols = header.geometry[0];
    row.runs.iter().all(|run| !run.cells.is_empty())
        && row.runs.iter().map(|run| run.cells.len()).sum::<usize>() == usize::from(cols)
        && row
            .locations
            .iter()
            .all(|span| span.start < span.end && span.end <= cols && span.cwd.starts_with('/'))
        && row
            .commands
            .iter()
            .all(|command| command.prompt.0 == row.line)
}

pub type Position = (i64, u16);

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Screen {
    pub header: Header,
    pub rows: Vec<Arc<Row>>,
    #[serde(skip)]
    _memory: Option<Arc<ScreenMemory>>,
}

impl PartialEq for Screen {
    fn eq(&self, other: &Self) -> bool {
        self.header == other.header && self.rows == other.rows
    }
}

impl Eq for Screen {}

impl Screen {
    pub fn charged(header: Header, rows: Vec<Arc<Row>>, memory: ScreenMemory) -> Self {
        Self {
            header,
            rows,
            _memory: Some(Arc::new(memory)),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Header {
    pub revision: u64,
    pub epoch: u64,
    pub geometry: [u16; 2],
    pub first_row: i64,
    pub viewport_row: i64,
    pub cursor: Cursor,
    pub modes: Modes,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub integrated: bool,
    pub palette: Vec<(u16, [u8; 3])>,
    pub reports: Vec<Report>,
}

impl Header {
    pub fn retained_bytes(&self) -> usize {
        self.title.as_ref().map_or(0, String::capacity)
            + self.cwd.as_ref().map_or(0, String::capacity)
            + self.palette.capacity() * size_of::<(u16, [u8; 3])>()
            + self.reports.capacity() * size_of::<Report>()
            + self
                .reports
                .iter()
                .map(|report| {
                    report.state.capacity()
                        + [
                            &report.id,
                            &report.kind,
                            &report.app,
                            &report.title,
                            &report.message,
                        ]
                        .into_iter()
                        .filter_map(Option::as_ref)
                        .map(String::capacity)
                        .sum::<usize>()
                })
                .sum::<usize>()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Cursor {
    pub position: Position,
    pub shape: CursorShape,
    pub visible: bool,
    pub blinking: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    Block,
    Underline,
    Beam,
    HollowBlock,
    Hidden,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Modes {
    pub alternate_screen: bool,
    pub application_cursor: bool,
    pub application_keypad: bool,
    pub bracketed_paste: bool,
    pub focus_reporting: bool,
    pub alternate_scroll: bool,
    pub mouse: Mouse,
    pub mouse_encoding: MouseEncoding,
    pub keyboard: Keyboard,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mouse {
    Off,
    Click,
    Drag,
    Motion,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseEncoding {
    Normal,
    Utf8,
    Sgr,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Keyboard {
    pub disambiguate_escape: bool,
    pub event_types: bool,
    pub alternate_keys: bool,
    pub all_keys_as_escape: bool,
    pub associated_text: bool,
}

#[derive(Debug, Default)]
struct Allocation(Option<ScreenMemory>);

impl Clone for Allocation {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl Allocation {
    fn charged_to(&self, budget: &ScreenBudget) -> bool {
        self.0
            .as_ref()
            .is_some_and(|memory| Arc::ptr_eq(&memory.budget.0, &budget.0))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Row {
    pub line: i64,
    pub wrapped: bool,
    #[serde(deserialize_with = "decode_columns")]
    pub runs: Vec<Run>,
    pub locations: Vec<Location>,
    pub commands: Vec<CommandMark>,
    #[serde(skip)]
    memory: Allocation,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.line == other.line
            && self.wrapped == other.wrapped
            && self.runs == other.runs
            && self.locations == other.locations
            && self.commands == other.commands
    }
}

impl Eq for Row {}

impl Row {
    pub fn new(
        line: i64,
        wrapped: bool,
        runs: Vec<Run>,
        locations: Vec<Location>,
        commands: Vec<CommandMark>,
    ) -> Self {
        Self {
            line,
            wrapped,
            runs,
            locations,
            commands,
            memory: Allocation::default(),
        }
    }
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            + 4 * size_of::<Arc<Row>>()
            + self.runs.capacity() * size_of::<Run>()
            + self.locations.capacity() * size_of::<Location>()
            + self.commands.capacity() * size_of::<CommandMark>()
            + self
                .locations
                .iter()
                .map(|span| span.cwd.capacity())
                .sum::<usize>()
            + self
                .runs
                .iter()
                .map(|run| {
                    run.cells.capacity() * size_of::<Glyph>()
                        + run
                            .cells
                            .iter()
                            .map(|glyph| glyph.combining.capacity() * size_of::<char>())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }

    pub fn plain_text(&self) -> String {
        self.runs
            .iter()
            .flat_map(|run| &run.cells)
            .filter(|glyph| !matches!(glyph.width, Width::Continuation | Width::WrapPadding))
            .flat_map(|glyph| std::iter::once(glyph.base).chain(glyph.combining.iter().copied()))
            .collect()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Run {
    pub style: Style,
    pub link: Option<Arc<Link>>,
    pub cells: Vec<Glyph>,
}

impl Serialize for Run {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut run = serializer.serialize_struct("Run", 3)?;
        run.serialize_field("style", &self.style)?;
        run.serialize_field("link", &self.link)?;
        if self
            .cells
            .iter()
            .all(|glyph| glyph.width == Width::Single && glyph.combining.is_empty())
        {
            let text: String = self.cells.iter().map(|glyph| glyph.base).collect();
            run.serialize_field("text", &text)?;
        } else {
            run.serialize_field("cells", &self.cells)?;
        }
        run.end()
    }
}

impl<'de> Deserialize<'de> for Run {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Encoded {
            style: Style,
            link: Option<Arc<Link>>,
            text: Option<String>,
            cells: Option<Bounded<Glyph, { MAX_COLUMNS as usize }>>,
        }
        let Encoded {
            style,
            link,
            text,
            cells,
        } = Encoded::deserialize(deserializer)?;
        let cells = match (text, cells) {
            (Some(text), None) if text.chars().count() <= usize::from(MAX_COLUMNS) => text
                .chars()
                .map(|base| Glyph {
                    base,
                    combining: Vec::new(),
                    width: Width::Single,
                })
                .collect(),
            (None, Some(cells)) => cells.0,
            _ => return Err(serde::de::Error::custom("invalid terminal run")),
        };
        Ok(Self { style, link, cells })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Glyph {
    pub base: char,
    #[serde(
        default,
        deserialize_with = "decode_combining",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub combining: Vec<char>,
    pub width: Width,
}

fn decode_columns<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    Bounded::<T, { MAX_COLUMNS as usize }>::deserialize(deserializer).map(|items| items.0)
}

fn decode_combining<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<char>, D::Error> {
    Bounded::<char, MAX_COMBINING>::deserialize(deserializer).map(|items| items.0)
}

struct Bounded<T, const LIMIT: usize>(Vec<T>);

impl<'de, T: Deserialize<'de>, const LIMIT: usize> Deserialize<'de> for Bounded<T, LIMIT> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Sequence<T, const LIMIT: usize>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>, const LIMIT: usize> serde::de::Visitor<'de> for Sequence<T, LIMIT> {
            type Value = Bounded<T, LIMIT>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "a terminal sequence of at most {LIMIT} items")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut sequence: A,
            ) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while items.len() < LIMIT {
                    let Some(item) = sequence.next_element()? else {
                        return Ok(Bounded(items));
                    };
                    items.push(item);
                }
                if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(serde::de::Error::invalid_length(LIMIT + 1, &self));
                }
                Ok(Bounded(items))
            }
        }
        deserializer.deserialize_seq(Sequence(std::marker::PhantomData))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Width {
    Single,
    Wide,
    Continuation,
    WrapPadding,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Option<Color>,
    pub inverse: bool,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub hidden: bool,
    pub strikeout: bool,
    pub underline: Underline,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    Palette(u8),
    Foreground,
    Background,
    Cursor,
    Dim(u8),
    BrightForeground,
    DimForeground,
    Rgb([u8; 3]),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Underline {
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Link {
    pub id: String,
    pub uri: String,
    #[serde(skip)]
    memory: Allocation,
}

impl PartialEq for Link {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.uri == other.uri
    }
}

impl Eq for Link {}

impl std::hash::Hash for Link {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (&self.id, &self.uri).hash(state);
    }
}

impl Link {
    pub fn new(id: String, uri: String) -> Self {
        Self {
            id,
            uri,
            memory: Allocation::default(),
        }
    }
    pub fn retained_bytes(&self) -> usize {
        size_of::<Self>() + self.id.capacity() + self.uri.capacity() + 4 * size_of::<Arc<Link>>()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Location {
    pub start: u16,
    pub end: u16,
    pub cwd: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CommandMark {
    pub prompt: Position,
    pub input: Option<Position>,
    pub output: Option<Position>,
    pub end: Option<Position>,
    pub status: Option<i32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    pub state: String,
    pub id: Option<String>,
    pub kind: Option<String>,
    pub progress: Option<u8>,
    pub app: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
}
