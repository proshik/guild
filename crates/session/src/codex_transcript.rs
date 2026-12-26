//! Exact Codex rollout access. A directory is never a conversation identity.

mod periodic;

use crate::status::Signal;
use periodic::Frame;
use serde_json::Value;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Find a rollout whose filename and metadata both name this conversation.
/// Ambiguous copies are refused; no timestamp or working directory ranks them.
pub fn path(home: &Path, id: &str) -> Option<PathBuf> {
    if uuid::Uuid::parse_str(id).is_err() {
        return None;
    }
    let suffix = format!("-{id}.jsonl");
    let mut found = crate::history::codex::rollouts(&home.join("sessions"))
        .into_iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix))
        })
        .filter(|p| {
            let Ok(file) = std::fs::File::open(p) else {
                return false;
            };
            let mut line = String::new();
            if std::io::BufReader::new(file).read_line(&mut line).is_err() {
                return false;
            }
            serde_json::from_str::<Value>(&line).is_ok_and(|v| {
                v["type"] == "session_meta" && v["payload"]["id"].as_str() == Some(id)
            })
        });
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// Assistant text only, oldest first among the last `count` replies.
/// Read response items only: event messages repeat the same assistant text.
pub fn replies(path: &Path, count: usize) -> Vec<String> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut replies = std::collections::VecDeque::new();
    for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let p = &v["payload"];
        if v["type"] != "response_item" || p["type"] != "message" || p["role"] != "assistant" {
            continue;
        }
        let Some(parts) = p["content"].as_array() else {
            continue;
        };
        let text = parts
            .iter()
            .filter(|p| p["type"] == "output_text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            replies.push_back(text);
            while replies.len() > count {
                replies.pop_front();
            }
        }
    }
    replies.into_iter().collect()
}

/// The plan's limits as a rollout last recorded them: the `rate_limits`
/// of a `token_count` line, as written, and the line's `timestamp`.
#[derive(Debug, Clone, PartialEq)]
pub struct RateLimits {
    /// `{limit_id, primary, secondary, …}`, read by the window.
    pub limits: Value,
    /// When Codex wrote it, RFC 3339.
    pub at: String,
}

/// An authoritative lifecycle signal with its original correlation fields.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    /// What the exact source says happened.
    pub signal: Signal,
    /// Only turn/tool identity; command and output content are excluded.
    pub payload: Value,
    input_epoch: Option<u64>,
    record_start: u64,
}

impl Evidence {
    /// The exact input generation whose observed byte boundary precedes this record.
    pub fn acknowledges_input(&self, epoch: u64) -> bool {
        self.input_epoch == Some(epoch)
    }
}

// Decode only routing policy; tool outputs can be megabytes and are not
// needed for permission status. Serde skips their values without building them.
#[derive(serde::Deserialize)]
struct PolicyRecord {
    #[serde(rename = "type")]
    kind: String,
    payload: PolicyPayload,
}
#[derive(serde::Deserialize)]
struct PolicyPayload {
    turn_id: Option<Value>,
    approvals_reviewer: Option<Value>,
}

/// A regular rollout's byte boundary observed before acknowledging SessionStart.
#[derive(Clone, Copy, Debug)]
pub struct SessionStartBoundary {
    len: u64,
    device: u64,
    inode: u64,
}

impl SessionStartBoundary {
    /// Observe the hook's absolute transcript path on its connection thread.
    pub fn capture(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let meta = std::fs::metadata(path).ok()?;
        meta.is_file().then(|| Self {
            len: meta.len(),
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    /// Take a complete-line boundary on a descriptor already qualified by the caller.
    #[cfg(unix)]
    pub fn capture_pinned(file: &std::fs::File) -> Option<Self> {
        use std::os::unix::fs::FileExt;
        let meta = file.metadata().ok()?;
        let end = meta.len().checked_sub(1)?;
        let mut byte = [0];
        (meta.is_file() && file.read_at(&mut byte, end).ok()? == 1 && byte[0] == b'\n').then_some(
            Self {
                len: meta.len(),
                device: meta.dev(),
                inode: meta.ino(),
            },
        )
    }

    /// Check the source identity without reading the filesystem on the owner loop.
    pub fn names_file(self, key: (u64, u64)) -> bool {
        key == (self.device, self.inode)
    }

    /// Whether the verified file ends where the lifecycle cursor finished.
    pub fn ends_at(self, offset: u64) -> bool {
        self.len == offset
    }

    fn offset_for(self, meta: &std::fs::Metadata) -> Option<u64> {
        (meta.is_file()
            && meta.dev() == self.device
            && meta.ino() == self.inode
            && meta.len() >= self.len)
            .then_some(self.len)
    }
}

/// A cursor owned by one terminal process, never persisted across resume.
pub struct Probe {
    home: PathBuf,
    revision: u64,
    id: Option<String>,
    path: Option<PathBuf>,
    offset: u64,
    baseline: bool,
    pinned: bool,
    pending: Vec<(u64, Evidence)>,
    frame: Frame,
    confirm_at: Option<u64>,
    switch_boundary: Option<SessionStartBoundary>,
    switch_prefix: Option<u64>,
    replay_prefix: Option<u64>,
    input_floor: Option<(u64, u64)>,
    interrupt_boundary: Option<u64>,
    replay_turn: Option<String>,
    turn: Option<String>,
    awaiting_turn_start: bool,
    runtime_turn: Option<String>,
    runtime_starts: Vec<(String, Option<u64>)>,
    disk_start: Option<String>,
    disk_start_epoch: Option<u64>,
    disk_completed: Option<String>,
    settled: bool,
    retired: std::collections::HashSet<String>,
    rate_limits: Option<RateLimits>,
    permission_offset: u64,
    permission_context: Option<(String, bool)>,
}
impl Probe {
    /// Baseline a resumed conversation before its process starts. A new
    /// conversation can be read from its beginning once a hook names it.
    pub fn new(home: PathBuf, resumed: Option<&str>) -> Self {
        let path = resumed.and_then(|id| path(&home, id));
        let offset = path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        let baseline = resumed.is_some() && path.is_none();
        Self {
            home,
            revision: 0,
            id: resumed.map(str::to_owned),
            path,
            offset,
            baseline,
            pinned: false,
            pending: Vec::new(),
            frame: Frame::default(),
            confirm_at: None,
            switch_boundary: None,
            switch_prefix: None,
            replay_prefix: None,
            input_floor: None,
            interrupt_boundary: None,
            replay_turn: None,
            turn: None,
            awaiting_turn_start: false,
            runtime_turn: None,
            runtime_starts: Vec::new(),
            disk_start: None,
            disk_start_epoch: None,
            disk_completed: None,
            settled: false,
            retired: Default::default(),
            rate_limits: None,
            permission_offset: 0,
            permission_context: None,
        }
    }

    /// New, complete lifecycle records from this exact conversation.
    /// Missing files, partial writes and inactivity never become completion.
    pub fn poll(&mut self, id: &str) -> Vec<Signal> {
        self.poll_evidence(id)
            .into_iter()
            .map(|event| event.signal)
            .collect()
    }

    /// Structured lifecycle evidence, with exact tool and turn identities.
    /// Output text is never used as a status signal.
    pub fn poll_evidence(&mut self, id: &str) -> Vec<Evidence> {
        self.poll_runtime_evidence(id, false)
    }

    /// The owning surface supplies its actual human-wait latch. Shared history
    /// cannot answer it or settle the cursor ahead of a local resolution hook.
    pub fn poll_runtime_evidence(&mut self, id: &str, human_wait: bool) -> Vec<Evidence> {
        // An explicit send still takes its synchronous baseline. Its reader
        // starts at the last complete boundary even if a periodic frame was partial.
        let mut request = self.request(id);
        request.offset = self.frame.start.unwrap_or(self.offset);
        request.frame = Frame::default();
        let read = request.read_sync();
        self.apply(read, human_wait)
    }

    /// Prepare an owned read without touching the filesystem. Local hooks and
    /// input can continue changing the reconciliation state while it runs.
    pub fn request(&mut self, id: &str) -> ReadRequest {
        self.select(id);
        ReadRequest {
            home: self.home.clone(),
            id: id.to_owned(),
            revision: self.revision,
            path: self.path.clone(),
            offset: self.offset,
            baseline: self.baseline,
            switch_boundary: self.switch_boundary,
            frame: self.frame.clone(),
            confirm_at: self.confirm_at,
            input: None,
        }
    }

    /// Prepare a periodic read for the current input generation. The caller
    /// supplies a known baseline only for explicitly baselined submissions.
    pub fn request_for_input(&mut self, id: &str, epoch: u64, baselined: bool) -> ReadRequest {
        let mut request = self.request(id);
        let floor = self
            .input_floor
            .filter(|(known, _)| *known == epoch)
            .map(|(_, floor)| floor)
            .or_else(|| {
                (baselined
                    && !self.baseline
                    && self.replay_prefix.is_none()
                    && self.switch_prefix.is_none())
                .then_some(self.offset)
            });
        request.input = Some((epoch, floor));
        request
    }

    /// Reconcile a completed read against the current local lifecycle state.
    pub fn apply(&mut self, read: ReadResult, human_wait: bool) -> Vec<Evidence> {
        if self.revision != read.revision || self.id.as_deref() != Some(&read.id) {
            return Vec::new();
        }
        self.revision += 1;
        if self.path.is_none() {
            self.path = read.path;
        }
        let Some(len) = read.len else {
            return Vec::new();
        };
        if let Some((epoch, floor)) = read.input {
            let floor = floor.filter(|_| len >= self.offset).unwrap_or(len);
            self.input_floor = Some((epoch, floor));
        }
        if let Some(boundary) = self.interrupt_boundary
            && (len < self.offset || len < boundary)
        {
            self.interrupt_boundary = None;
            // Truncation invalidates byte positions for newly read starts,
            // but buffered pre-interrupt starts still belong to the old file.
            self.pending.retain(|(end, event)| {
                let old_start = event.signal == Signal::PromptSubmitted && *end <= boundary;
                if old_start && self.turn.as_deref() == event.payload["turn_id"].as_str() {
                    self.awaiting_turn_start = false;
                }
                !old_start
            });
        }
        if read.periodic {
            self.switch_boundary = None;
        }
        if read.used_switch_boundary {
            self.baseline = false;
        }
        if self.baseline || len < self.offset {
            if self.baseline && read.periodic {
                // The observation can postdate the switch. Only an exact
                // local turn witness can recover lifecycle from this prefix.
                self.switch_prefix = Some(len);
            } else if len < self.offset {
                self.switch_prefix = None;
                self.replay_prefix = None;
            }
            self.offset = len;
            self.frame = Frame::default();
            self.confirm_at = None;
            self.baseline = false;
            self.pending.clear();
            return Vec::new();
        }
        self.offset = read.offset;
        self.frame = read.frame;
        if read.gap.is_some() {
            // A skipped record might have started a newer turn. Drop
            // provisional lifecycle through that gap, retaining fresh records.
            self.pending.clear();
            self.disk_start = None;
            self.disk_start_epoch = None;
            self.disk_completed = None;
        }
        let replay = self.replay_turn.as_deref();
        let prefix = self.replay_prefix;
        let pinned = self.pinned;
        self.pending
            .extend(read.events.into_iter().filter(|(end, event)| {
                read.gap.is_none_or(|gap| *end > gap)
                    && (pinned
                        && event.signal == Signal::PromptSubmitted
                        && event.input_epoch.is_some()
                        || prefix.is_some_and(|prefix| event.record_start >= prefix)
                        || replay
                            .is_none_or(|turn| event.payload["turn_id"].as_str() == Some(turn)))
            }));
        if let Some((_, _, limits)) = read.limits.into_iter().rfind(|(start, turn, _)| {
            prefix.is_some_and(|prefix| *start >= prefix)
                || replay.is_none_or(|replay| turn.as_deref() == Some(replay))
        }) {
            self.rate_limits = Some(limits);
        }
        // Do not expose an old completion halfway through a large backlog
        // whose later records may already start the next turn.
        let at_eof = self.offset >= len && self.frame.start.is_none();
        let needs_confirmation = at_eof
            && read.periodic
            && !human_wait
            && self
                .pending
                .iter()
                .any(|(_, event)| event.signal == Signal::TurnEnded);
        self.confirm_at = (at_eof && needs_confirmation).then_some(self.offset);
        if at_eof && (!needs_confirmation || read.confirmed) {
            self.confirm_at = None;
            self.replay_turn = None;
            self.replay_prefix = None;
            let pending = std::mem::take(&mut self.pending);
            pending
                .into_iter()
                .filter_map(|(end, event)| {
                    if event.signal == Signal::PromptSubmitted
                        && self
                            .interrupt_boundary
                            .is_some_and(|boundary| end <= boundary)
                    {
                        // This complete start was already on disk at Escape.
                        // It cannot clear the locally witnessed interruption.
                        if self.turn.as_deref() == event.payload["turn_id"].as_str() {
                            self.awaiting_turn_start = false;
                        }
                        None
                    } else {
                        // Managed start acknowledgement is independent of status
                        // deduplication. Only a fresh start matching the turn
                        // identified by this runtime's hook can be acknowledged.
                        let event_turn = event.payload["turn_id"].as_str();
                        if self.pinned
                            && event.signal == Signal::PromptSubmitted
                            && let Some(owned) = self.disk_start.as_ref()
                            && self.disk_start_epoch.is_some()
                            && event.input_epoch == self.disk_start_epoch
                            && event_turn != Some(owned.as_str())
                        {
                            self.retired.insert(owned.clone());
                            self.disk_completed = None;
                        }
                        if let Some(turn) = event_turn
                            && !self.retired.contains(turn)
                            && self
                                .runtime_turn
                                .as_deref()
                                .is_none_or(|owned| owned == turn)
                        {
                            if event.signal == Signal::PromptSubmitted {
                                if self.disk_start.as_deref() != Some(turn) {
                                    self.disk_start = Some(turn.to_owned());
                                    self.disk_start_epoch = event.input_epoch;
                                    self.disk_completed = None;
                                }
                                if self.owns_runtime_turn(turn) {
                                    self.runtime_starts
                                        .push((turn.to_owned(), self.disk_start_epoch));
                                }
                            } else if !human_wait
                                && !self.settled
                                && self.disk_start.as_deref() == Some(turn)
                            {
                                if event.signal == Signal::TurnEnded {
                                    self.disk_completed = Some(turn.to_owned());
                                }
                                if matches!(
                                    event.signal,
                                    Signal::Interrupted | Signal::ExecutionFailed
                                ) {
                                    self.disk_completed = None;
                                }
                            }
                        }
                        // Exact tool completions retain Board's request-ID
                        // correlation; generic turn lifecycle cannot answer a wait.
                        ((!human_wait || event.signal == Signal::ToolFinished)
                            && self.accept_disk(&event))
                        .then_some(event)
                    }
                })
                .collect()
        } else {
            Vec::new()
        }
    }

    /// Change the conversation and invalidate any outstanding read.
    pub fn select(&mut self, id: &str) -> bool {
        if self.id.as_deref() == Some(id) {
            return false;
        }
        // A switch inside a live process may reach an old conversation.
        self.revision += 1;
        self.baseline = self.id.is_some();
        self.id = Some(id.to_owned());
        self.path = None;
        self.pinned = false;
        self.permission_offset = 0;
        self.permission_context = None;
        self.offset = 0;
        self.pending.clear();
        self.frame = Frame::default();
        self.confirm_at = None;
        self.switch_boundary = None;
        self.switch_prefix = None;
        self.replay_prefix = None;
        self.input_floor = None;
        self.rate_limits = None;
        self.interrupt_boundary = None;
        self.replay_turn = None;
        self.turn = None;
        self.awaiting_turn_start = false;
        self.runtime_turn = None;
        self.runtime_starts.clear();
        self.disk_start = None;
        self.disk_start_epoch = None;
        self.disk_completed = None;
        self.settled = false;
        self.retired.clear();
        true
    }

    /// Bind an admitted SessionStart to a switch that still needs a baseline.
    /// A duplicate SessionStart cannot move the existing boundary forward.
    pub fn admit_session_start_boundary(&mut self, boundary: SessionStartBoundary) -> bool {
        if !self.baseline || self.switch_boundary.is_some() {
            return false;
        }
        self.switch_boundary = Some(boundary);
        self.revision += 1;
        true
    }

    /// Record a hook without discarding lifecycle records that may already be
    /// on disk. Same-turn starts are delivered once; Stop remains tentative. Old turns
    /// cannot reopen a settled wait. Only a prompt can introduce a hook turn.
    pub fn hook_signal(&mut self, payload: &Value, signal: Signal) -> Option<Signal> {
        self.observe_hook(payload, signal, true)
    }

    /// Reconcile a hook without reading permission policy from disk when called on an owner loop.
    pub fn observe_hook(
        &mut self,
        payload: &Value,
        signal: Signal,
        inspect_permission_policy: bool,
    ) -> Option<Signal> {
        if let Some(id) = payload.get("codex_session").and_then(Value::as_str) {
            self.select(id);
        }
        // Stop is tentative: another hook can block it and continue this turn.
        // Its nonce-authenticated identity may be pinned separately by the owner,
        // but only task_complete on the exact rollout proves completion.
        if matches!(signal, Signal::TurnEnded | Signal::TurnCompleted) {
            return None;
        }
        let Some(turn) = payload.get("turn_id").and_then(Value::as_str) else {
            return Some(signal);
        };
        if (self.baseline || self.switch_prefix.is_some()) && self.turn.is_none() {
            // A live hook names current work even if its completion is already
            // in the resumed file. Retain the EOF baseline without this witness.
            self.admit_replay(turn);
        }
        if self.retired.contains(turn) {
            return None;
        }
        if self.turn.as_deref() != Some(turn) {
            if self.turn.is_some() && signal != Signal::PromptSubmitted {
                return None;
            }
            self.begin_turn(turn);
            self.awaiting_turn_start = true;
        } else if self.settled || signal == Signal::PromptSubmitted {
            return None;
        }
        if matches!(
            signal,
            Signal::TurnEnded | Signal::TurnCompleted | Signal::Interrupted
        ) {
            self.settled = true;
        }
        // PermissionRequest precedes both automatic and user review. It does
        // not prove that a person is being asked. MCP may override the turn's
        // reviewer, so only the built-in command/patch routes qualify here.
        if inspect_permission_policy
            && signal == Signal::PermissionAsked
            && matches!(payload["tool_name"].as_str(), Some("Bash" | "apply_patch"))
            && self.auto_reviews_permissions(turn)
        {
            return None;
        }
        Some(signal)
    }

    fn auto_reviews_permissions(&mut self, turn: &str) -> bool {
        let Some(path) = self.id.as_deref().and_then(|id| path(&self.home, id)) else {
            return false;
        };
        let Ok(mut file) = std::fs::File::open(path) else {
            return false;
        };
        let Ok(meta) = file.metadata() else {
            return false;
        };
        if meta.len() < self.permission_offset {
            self.permission_offset = 0;
            self.permission_context = None;
        }
        if file.seek(SeekFrom::Start(self.permission_offset)).is_err() {
            return false;
        }
        // Context has its own cursor: resume baselines suppress old lifecycle
        // events, but must not forget the policy of the live turn. Read only
        // newly appended complete records and retain the latest explicit policy.
        let mut reader = std::io::BufReader::new(file.take(meta.len() - self.permission_offset));
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
                return false;
            };
            if n == 0 || bytes.last() != Some(&b'\n') {
                break;
            }
            self.permission_offset += n as u64;
            let Ok(record) = serde_json::from_slice::<PolicyRecord>(&bytes) else {
                continue;
            };
            if record.kind == "turn_context" {
                self.permission_context = record
                    .payload
                    .turn_id
                    .as_ref()
                    .and_then(Value::as_str)
                    .map(|id| {
                        (
                            id.to_owned(),
                            record
                                .payload
                                .approvals_reviewer
                                .as_ref()
                                .and_then(Value::as_str)
                                == Some("auto_review"),
                        )
                    });
            }
        }
        self.permission_context
            .as_ref()
            .is_some_and(|(id, auto)| id == turn && *auto)
    }

    fn admit_replay(&mut self, turn: &str) {
        if self.baseline || self.switch_prefix.is_some() {
            self.revision += 1;
            self.baseline = false;
            self.switch_boundary = None;
            self.replay_prefix = self.switch_prefix.take();
            self.offset = 0;
            self.frame = Frame::default();
            self.confirm_at = None;
            self.pending.clear();
        }
        self.replay_turn = Some(turn.to_owned());
    }

    fn begin_turn(&mut self, turn: &str) {
        if self.replay_turn.is_some() {
            self.replay_turn = Some(turn.to_owned());
        }
        if let Some(old) = self.turn.replace(turn.to_owned()) {
            self.retired.insert(old);
        }
        self.settled = false;
    }

    fn accept_disk(&mut self, event: &Evidence) -> bool {
        let Some(turn) = event.payload["turn_id"].as_str() else {
            // Older rollouts have no turn identity; retain their explicit
            // lifecycle contract, never use them for request correlation.
            return event.signal != Signal::ToolFinished;
        };
        if self.retired.contains(turn)
            || self
                .runtime_turn
                .as_deref()
                .is_some_and(|owned| owned != turn)
        {
            return false;
        }
        if event.signal == Signal::PromptSubmitted {
            if self.turn.as_deref() == Some(turn) {
                self.awaiting_turn_start = false;
                return false;
            }
            // A hook already identifies the current turn. Earlier disk starts
            // must be consumed until its start is reached, not replayed as work.
            if self.awaiting_turn_start {
                return false;
            }
            self.begin_turn(turn);
            return true;
        }
        if self.turn.is_none() {
            self.begin_turn(turn);
        }
        if self.turn.as_deref() != Some(turn) || self.settled {
            return false;
        }
        if matches!(event.signal, Signal::TurnEnded | Signal::Interrupted) {
            self.settled = true;
        }
        true
    }

    /// Called only after the owner authenticates the hook's launch nonce.
    pub fn pin_runtime_turn(&mut self, turn: &str) {
        if self.retired.contains(turn) {
            return;
        }
        // A local Stop can be the first surviving hook of an echo-only turn.
        // Bind identity without publishing a status or resolving a human wait.
        if self.turn.is_none() {
            self.admit_replay(turn);
        }
        if self.turn.as_deref().is_none_or(|current| current == turn) {
            self.runtime_turn = Some(turn.to_owned());
            if self.disk_start.as_deref() == Some(turn) {
                self.runtime_starts
                    .push((turn.to_owned(), self.disk_start_epoch));
            }
        }
    }
    /// Completion is available only after both fresh disk start/completion and
    /// the owning runtime's hook identify the same turn, in either arrival order.
    pub fn runtime_completion(&self) -> Option<&str> {
        self.disk_completed
            .as_deref()
            .filter(|turn| self.owns_runtime_turn(turn))
    }
    /// Shared-rollout events alone never establish this relationship.
    pub fn owns_runtime_turn(&self, turn: &str) -> bool {
        self.runtime_turn.as_deref() == Some(turn)
    }
    /// Fresh matching disk starts, including status duplicates of tool-first hooks.
    pub fn take_runtime_starts(&mut self) -> Vec<String> {
        std::mem::take(&mut self.runtime_starts)
            .into_iter()
            .map(|(turn, _)| turn)
            .collect()
    }

    /// Drain managed start receipts belonging to the owning input generation.
    pub fn take_runtime_starts_for(&mut self, epoch: u64) -> impl Iterator<Item = String> {
        std::mem::take(&mut self.runtime_starts)
            .into_iter()
            .filter_map(move |(turn, stamp)| (stamp == Some(epoch)).then_some(turn))
    }

    /// Managed completion requires a start bound to the owning input.
    pub fn runtime_completion_for(&self, epoch: u64) -> Option<&str> {
        self.runtime_completion()
            .filter(|_| self.disk_start_epoch == Some(epoch))
    }

    /// Pair the qualified turn with its complete, reconciled source boundary.
    pub fn pinned_completion_for(&self, epoch: u64) -> Option<(&str, u64)> {
        if !self.pinned
            || self.frame.start.is_some()
            || self.confirm_at.is_some()
            || !self.pending.is_empty()
        {
            return None;
        }
        self.runtime_completion_for(epoch)
            .map(|turn| (turn, self.offset))
    }

    /// Establish a baseline verified off-thread on the exact retained rollout.
    pub fn baseline_pinned(&mut self, id: &str, path: PathBuf, boundary: SessionStartBoundary) {
        let revision = self.revision + 1;
        let mut retired = std::mem::take(&mut self.retired);
        retired.extend(self.turn.take());
        *self = Self::new(self.home.clone(), None);
        self.id = Some(id.into());
        self.path = Some(path);
        self.pinned = true;
        self.offset = boundary.len;
        self.revision = revision;
        self.retired = retired;
    }

    /// A managed submission retires all previously observed turns. Delayed hooks
    /// from the same launch cannot bind an earlier turn to its new input epoch.
    pub fn baseline_managed(&mut self, id: &str) {
        let _ = self.poll(id);
        let mut retired = self.retired.clone();
        retired.extend(self.turn.clone());
        self.baseline(id);
        retired.extend(self.retired.iter().cloned());
        self.retired = retired;
    }

    /// The plan's limits seen since the last look, the latest of them —
    /// read on the same pass as the turns, so a resumed conversation's
    /// come with its first new answer, never from its backlog.
    pub fn take_rate_limits(&mut self) -> Option<RateLimits> {
        self.rate_limits.take()
    }

    /// Snapshot exact rollout bytes already written when local Escape/Ctrl-C
    /// is observed. Complete starts before this boundary cannot undo interrupt;
    /// later starts and explicit newer hooks remain available as new work.
    pub fn local_interrupt(&mut self) {
        // A length sampled before Escape can look like truncation when
        // compared with its newer interrupt boundary. Read again instead.
        self.revision += 1;
        self.disk_completed = None;
        self.interrupt_boundary = self
            .id
            .as_deref()
            .and_then(|id| self.path.clone().or_else(|| path(&self.home, id)))
            .and_then(|file| std::fs::metadata(file).ok())
            .map(|meta| meta.len());
    }

    /// An explicit send baseline supersedes the previous turn on disk.
    /// Hooks use hook_signal instead; they must not discard fresh completions.
    pub fn baseline(&mut self, id: &str) {
        let _ = self.poll(id);
        self.revision += 1;
        if let Some(path) = &self.path
            && let Ok(meta) = std::fs::metadata(path)
        {
            self.offset = meta.len();
        }
        self.pending.clear();
        self.frame = Frame::default();
        self.confirm_at = None;
        self.switch_boundary = None;
        self.switch_prefix = None;
        self.replay_prefix = None;
        self.input_floor = None;
        self.interrupt_boundary = None;
        self.replay_turn = None;
        self.turn = None;
        self.awaiting_turn_start = false;
        self.runtime_turn = None;
        self.runtime_starts.clear();
        self.disk_start = None;
        self.disk_start_epoch = None;
        self.disk_completed = None;
        self.settled = false;
        self.retired.clear();
    }
}

/// The disk cursor snapshot for one background read.
pub struct ReadRequest {
    home: PathBuf,
    id: String,
    revision: u64,
    path: Option<PathBuf>,
    offset: u64,
    baseline: bool,
    switch_boundary: Option<SessionStartBoundary>,
    frame: Frame,
    confirm_at: Option<u64>,
    input: Option<(u64, Option<u64>)>,
}

/// Parsed evidence and cursor progress, still subject to local reconciliation.
pub struct ReadResult {
    id: String,
    revision: u64,
    path: Option<PathBuf>,
    len: Option<u64>,
    offset: u64,
    events: Vec<(u64, Evidence)>,
    limits: Vec<(u64, Option<String>, RateLimits)>,
    frame: Frame,
    periodic: bool,
    confirmed: bool,
    used_switch_boundary: bool,
    gap: Option<u64>,
    input: Option<(u64, Option<u64>)>,
}

impl ReadRequest {
    /// Resolve, open and parse the exact rollout off the window thread.
    pub fn read(self) -> ReadResult {
        self.read_impl(true, None)
    }

    /// Read through an already qualified rollout descriptor, not a new pathname lookup.
    /// A replacement or removal before or during this read invalidates the result.
    #[cfg(unix)]
    pub fn read_pinned(self, path: PathBuf, file: &std::fs::File) -> Option<ReadResult> {
        use std::os::unix::fs::MetadataExt;

        let metadata = file.metadata().ok()?;
        let same_file = |path: &Path| {
            std::fs::symlink_metadata(path).is_ok_and(|current| {
                current.is_file()
                    && current.dev() == metadata.dev()
                    && current.ino() == metadata.ino()
            })
        };
        if metadata.len() < self.offset || !same_file(&path) {
            return None;
        }
        let read = self.read_impl(true, Some((path.clone(), file.try_clone().ok()?)));
        (read.len.is_some_and(|len| len >= metadata.len()) && same_file(&path)).then_some(read)
    }

    fn read_sync(self) -> ReadResult {
        self.read_impl(false, None)
    }

    /// Reservation key. The configured home and exact conversation identify
    /// the source before any filesystem lookup can begin.
    pub fn source(&self) -> (&Path, &str) {
        (&self.home, &self.id)
    }

    fn read_impl(self, periodic: bool, pinned: Option<(PathBuf, std::fs::File)>) -> ReadResult {
        // Leave one byte to check whether the observed boundary splits a line.
        let mut budget = periodic::PASS_BYTES
            - u64::from(
                periodic
                    && self
                        .switch_boundary
                        .is_some_and(|boundary| boundary.len > 0),
            );
        let (path, file) = if let Some((path, file)) = pinned {
            (Some(path), Some(file))
        } else if periodic && (self.path.is_none() || self.switch_boundary.is_some()) {
            periodic::open_exact(&self.home, &self.id, &mut budget)
                .map_or((None, None), |(path, file)| (Some(path), Some(file)))
        } else {
            let path = self.path.or_else(|| path(&self.home, &self.id));
            let file = path
                .as_ref()
                .and_then(|path| std::fs::File::open(path).ok());
            (path, file)
        };
        let mut result = ReadResult {
            path,
            id: self.id,
            revision: self.revision,
            len: None,
            offset: self.offset,
            events: Vec::new(),
            limits: Vec::new(),
            frame: self.frame,
            periodic,
            confirmed: false,
            used_switch_boundary: false,
            gap: None,
            input: self.input,
        };
        if let Some(file) = file
            && let Ok(meta) = file.metadata()
        {
            let len = meta.len();
            result.len = Some(len);
            // This observation happens in a later job. It is deliberately
            // conservative about growth before the check. A writer can still
            // append after the check and before the window sees the result.
            result.confirmed = self.confirm_at == Some(len) && self.offset == len;
            if periodic
                && self.baseline
                && let Some(boundary) = self.switch_boundary
            {
                result.used_switch_boundary = result.start_at(&file, &meta, boundary);
            }
            if (!self.baseline || result.used_switch_boundary) && len >= result.offset {
                if periodic {
                    result.read_bounded(file, budget.min(len - result.offset));
                } else {
                    result.read_sync_lines(file);
                }
            }
        }
        result
    }
}

impl ReadResult {
    fn read_sync_lines(&mut self, mut file: std::fs::File) {
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut reader = std::io::BufReader::new(file);
        let mut bytes = Vec::new();
        let start = self.offset;
        while self.offset - start < periodic::PASS_BYTES {
            bytes.clear();
            let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
                break;
            };
            if n == 0 || bytes.last() != Some(&b'\n') {
                break;
            }
            let record_start = self.offset;
            self.offset += n as u64;
            self.decode_line(&bytes, record_start);
        }
    }

    fn decode_line(&mut self, bytes: &[u8], start: u64) {
        let Ok(v) = serde_json::from_slice::<Value>(bytes) else {
            return;
        };
        if v["type"] != "event_msg" {
            return;
        }
        let payload = &v["payload"];
        let signal = match payload["type"].as_str() {
            Some("task_started") => Some(Signal::PromptSubmitted),
            Some("task_complete") => Some(Signal::TurnEnded),
            Some("turn_aborted") => Some(Signal::Interrupted),
            Some("item_completed")
                if payload["thread_id"].as_str() == Some(self.id.as_str())
                    && matches!(
                        payload["item"]["type"].as_str(),
                        Some("CommandExecution" | "FileChange" | "McpToolCall")
                    )
                    && matches!(
                        payload["item"]["status"].as_str(),
                        Some("completed" | "failed" | "declined")
                    )
                    && payload["item"]["id"].as_str().is_some() =>
            {
                Some(Signal::ToolFinished)
            }
            Some("token_count") => {
                if let Some(limits) = rate_limits(&v) {
                    self.limits.push((
                        start,
                        payload["turn_id"].as_str().map(str::to_owned),
                        limits,
                    ));
                }
                None
            }
            _ => None,
        };
        if let Some(signal) = signal {
            // Retain only routing, never the command or its private output.
            let mut identity = serde_json::json!({"turn_id":payload["turn_id"]});
            if signal == Signal::ToolFinished {
                identity["tool_use_id"] = payload["item"]["id"].clone();
            }
            self.events.push((
                self.offset,
                Evidence {
                    signal,
                    payload: identity,
                    record_start: start,
                    input_epoch: self.input.and_then(|(epoch, floor)| {
                        floor.filter(|floor| start >= *floor).map(|_| epoch)
                    }),
                },
            ));
        }
    }
}

// Other limit IDs are separate buckets and cannot replace the plan's limits.
fn rate_limits(record: &Value) -> Option<RateLimits> {
    let limits = &record["payload"]["rate_limits"];
    if !limits.is_object() || limits["limit_id"].as_str().is_some_and(|id| id != "codex") {
        return None;
    }
    Some(RateLimits {
        limits: limits.clone(),
        at: record["timestamp"].as_str()?.to_owned(),
    })
}
