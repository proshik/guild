//! In-memory, boot-scoped receipts for bounded ephemeral mutations.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_EPOCHS: usize = 64;

/// Identify an exact mutation without retaining its launch environment.
pub fn intent_digest(value: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(value).into()
}

/// Server-issued ticket scoped to a qualified caller and one server boot.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct Epoch {
    boot: Uuid,
    serial: Uuid,
}

/// Stable mutation ID, independent of the ID correlating a single RPC reply.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct OperationId {
    epoch: Epoch,
    nonce: Uuid,
}

impl OperationId {
    /// Correlate a native delivery with this operation.
    pub fn nonce(self) -> Uuid {
        self.nonce
    }

    /// Issue a fresh nonce under the server's admission epoch.
    pub fn new(epoch: Epoch) -> Self {
        Self {
            epoch,
            nonce: Uuid::new_v4(),
        }
    }
}

/// The decision is made before a side effect may start.
#[derive(Debug, Eq, PartialEq)]
pub enum Admission<'a> {
    /// The caller now owns one admission and must settle it.
    New,
    /// The exact operation has already been admitted and has not settled.
    Pending,
    /// The original completed response payload, without its RPC reply ID.
    Replay(&'a [u8]),
}

/// Why an operation cannot be newly admitted or recovered.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ReceiptError {
    /// Ticket is expired, foreign or no longer proves the outcome.
    #[error("unknown operation outcome")]
    UnknownOutcome,
    /// One operation ID cannot express two different intentions.
    #[error("operation ID was already used for different arguments")]
    ConflictingIntent,
    /// The bounded book did not have space to reserve the operation.
    #[error("operation receipt capacity exceeded")]
    Full,
}

struct Window {
    caller: Uuid,
    accept_until: Instant,
    replay_until: Instant,
}

/// Receipts share one operation-ID namespace but not admission capacity.
#[derive(Clone, Copy)]
pub enum Pool {
    /// Creating or resizing a terminal.
    Ordinary,
    /// High-frequency PTY input with its own replay budget.
    Input,
    /// Close and Stop do not compete with terminal activity.
    Control,
}

struct Slot {
    intent: Box<[u8]>,
    result_budget: usize,
    pool: Pool,
    outcome: Outcome,
}

impl Slot {
    fn inspect(&self, intent: &[u8]) -> Result<Admission<'_>, ReceiptError> {
        if *self.intent != *intent {
            return Err(ReceiptError::ConflictingIntent);
        }
        match &self.outcome {
            Outcome::Pending => Ok(Admission::Pending),
            Outcome::Settled(result) => Ok(Admission::Replay(result)),
            Outcome::Unknown => Err(ReceiptError::UnknownOutcome),
        }
    }
}

#[derive(Default)]
struct Budget {
    items: usize,
    bytes: usize,
    used_items: usize,
    used_bytes: usize,
}

impl Budget {
    fn reserve(&mut self, bytes: usize) -> Result<(), ReceiptError> {
        if self.used_items >= self.items || bytes > self.bytes - self.used_bytes {
            return Err(ReceiptError::Full);
        }
        self.used_items += 1;
        self.used_bytes += bytes;
        Ok(())
    }

    fn release(&mut self, bytes: usize) {
        self.used_items -= 1;
        self.used_bytes -= bytes;
    }
}

enum Outcome {
    Pending,
    Settled(Box<[u8]>),
    Unknown,
}

/// Serialized by the admission owner. Bytes and slots are charged before dispatch.
pub struct Receipts {
    boot: Uuid,
    windows: HashMap<Epoch, Window>,
    slots: HashMap<OperationId, Slot>,
    retry: Duration,
    pools: [Budget; 3],
}

impl Receipts {
    /// Keep receipts for at least `retry` after admission, with no cross-boot replay.
    pub fn new(boot: Uuid, max_items: usize, max_bytes: usize, retry: Duration) -> Self {
        Self {
            boot,
            windows: HashMap::new(),
            slots: HashMap::new(),
            retry,
            pools: [
                Budget {
                    items: max_items,
                    bytes: max_bytes,
                    ..Budget::default()
                },
                Budget::default(),
                Budget::default(),
            ],
        }
    }

    /// Partition the existing capacity before admitting any mutations.
    pub fn with_reserve(mut self, pool: Pool, items: usize, bytes: usize) -> Self {
        let reserve = pool as usize;
        assert!(self.slots.is_empty() && reserve != Pool::Ordinary as usize);
        assert!(self.pools[reserve].items == 0);
        self.pools[Pool::Ordinary as usize].items -= items;
        self.pools[Pool::Ordinary as usize].bytes -= bytes;
        self.pools[reserve].items = items;
        self.pools[reserve].bytes = bytes;
        self
    }

    /// Reuse a caller's live admission epoch or issue a new one after rotation.
    pub fn issue(&mut self, caller: Uuid, now: Instant) -> Result<Epoch, ReceiptError> {
        self.issue_with_lifetime(caller, now, Duration::ZERO)
            .map(|(epoch, _)| epoch)
    }

    /// Rotate early when the live ticket cannot cover a caller's round trips.
    pub fn issue_with_lifetime(
        &mut self,
        caller: Uuid,
        now: Instant,
        minimum: Duration,
    ) -> Result<(Epoch, Duration), ReceiptError> {
        self.expire(now);
        if let Some((&epoch, window)) = self
            .windows
            .iter()
            .filter(|(_, w)| {
                w.caller == caller && w.accept_until.saturating_duration_since(now) > minimum
            })
            .max_by_key(|(_, w)| w.accept_until)
        {
            return Ok((epoch, window.accept_until - now));
        }
        if self.windows.len() == MAX_EPOCHS {
            return Err(ReceiptError::Full);
        }
        let epoch = Epoch {
            boot: self.boot,
            serial: Uuid::new_v4(),
        };
        self.windows.insert(
            epoch,
            Window {
                caller,
                accept_until: now + self.retry,
                replay_until: now + self.retry * 2,
            },
        );
        Ok((epoch, self.retry))
    }

    /// Read an exact receipt without ever reserving a vacant slot.
    pub fn inspect(
        &self,
        caller: Uuid,
        id: OperationId,
        intent: &[u8],
        now: Instant,
    ) -> Result<Admission<'_>, ReceiptError> {
        self.windows
            .get(&id.epoch)
            .filter(|window| window.caller == caller && now < window.replay_until)
            .ok_or(ReceiptError::UnknownOutcome)?;
        let slot = self.slots.get(&id).ok_or(ReceiptError::UnknownOutcome)?;
        slot.inspect(intent)
    }

    /// Distinguish an unused, admissible key from an expired or foreign one
    /// before checking the availability of the executor.
    pub fn lookup(
        &self,
        caller: Uuid,
        id: OperationId,
        intent: &[u8],
        now: Instant,
    ) -> Result<Admission<'_>, ReceiptError> {
        if !self.slots.contains_key(&id)
            && self
                .windows
                .get(&id.epoch)
                .is_some_and(|w| w.caller == caller && now < w.accept_until)
        {
            return Ok(Admission::New);
        }
        self.inspect(caller, id, intent, now)
    }

    /// Reserve before doing work. `intent` encodes the validated method, target and arguments.
    pub fn admit(
        &mut self,
        caller: Uuid,
        id: OperationId,
        intent: &[u8],
        result_budget: usize,
        now: Instant,
    ) -> Result<Admission<'_>, ReceiptError> {
        self.admit_from(Pool::Ordinary, caller, id, intent, result_budget, now)
    }

    /// Admit a mutation from its own pool, with replay shared across pools.
    pub fn admit_from(
        &mut self,
        pool: Pool,
        caller: Uuid,
        id: OperationId,
        intent: &[u8],
        result_budget: usize,
        now: Instant,
    ) -> Result<Admission<'_>, ReceiptError> {
        self.expire(now);
        let window = self
            .windows
            .get(&id.epoch)
            .filter(|w| w.caller == caller && now < w.replay_until)
            .ok_or(ReceiptError::UnknownOutcome)?;
        match self.slots.entry(id) {
            std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut().inspect(intent),
            std::collections::hash_map::Entry::Vacant(slot) => {
                if now >= window.accept_until {
                    return Err(ReceiptError::UnknownOutcome);
                }
                let charge = intent
                    .len()
                    .checked_add(result_budget)
                    .ok_or(ReceiptError::Full)?;
                self.pools[pool as usize].reserve(charge)?;
                slot.insert(Slot {
                    intent: intent.into(),
                    result_budget,
                    pool,
                    outcome: Outcome::Pending,
                });
                Ok(Admission::New)
            }
        }
    }

    /// Settle an admission without changing its intent or its reserved capacity.
    pub fn finish(&mut self, id: OperationId, result: &[u8]) -> Result<(), ReceiptError> {
        let slot = self
            .slots
            .get_mut(&id)
            .ok_or(ReceiptError::UnknownOutcome)?;
        if matches!(&slot.outcome, Outcome::Settled(bytes) if **bytes==*result) {
            return Ok(());
        }
        if !matches!(slot.outcome, Outcome::Pending) {
            return Err(ReceiptError::ConflictingIntent);
        }
        if result.len() > slot.result_budget {
            slot.outcome = Outcome::Unknown;
            return Err(ReceiptError::UnknownOutcome);
        }
        self.pools[slot.pool as usize].used_bytes -= slot.result_budget - result.len();
        slot.result_budget = result.len();
        slot.outcome = Outcome::Settled(result.into());
        Ok(())
    }

    fn expire(&mut self, now: Instant) {
        self.windows.retain(|_, window| now < window.replay_until);
        self.slots.retain(|operation, slot| {
            if self.windows.contains_key(&operation.epoch)
                || matches!(slot.outcome, Outcome::Pending)
            {
                true
            } else {
                self.pools[slot.pool as usize].release(slot.intent.len() + slot.result_budget);
                false
            }
        });
    }
}
