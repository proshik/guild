//! Bounded periodic rollout reads. The window never waits on the workers.

use guild_session::codex_transcript::{ReadRequest, ReadResult};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};

const WORKERS: usize = 2;
const QUEUED_READS: usize = 32;

type ResultSlot = Mutex<Option<ReadResult>>;
type Source = (PathBuf, String);
type Job = (Source, ReadRequest, Weak<ResultSlot>);

fn active_sources() -> &'static Mutex<HashSet<Source>> {
    static ACTIVE: OnceLock<Mutex<HashSet<Source>>> = OnceLock::new();
    ACTIVE.get_or_init(Mutex::default)
}

struct Reservation(Source);

impl Drop for Reservation {
    fn drop(&mut self) {
        active_sources().lock().unwrap().remove(&self.0);
    }
}

pub(super) struct Pending(Arc<ResultSlot>);

impl Pending {
    /// A busy source is skipped. Only queue pressure stops admission for peers.
    pub(super) fn start(request: ReadRequest) -> Result<Option<Self>, ()> {
        let (home, id) = request.source();
        let source = (home.to_path_buf(), id.to_owned());
        let Ok(mut active) = active_sources().try_lock() else {
            return Ok(None);
        };
        if active.contains(&source) {
            return Ok(None);
        }
        let slot = Arc::new(Mutex::new(None));
        workers()
            .try_send((source.clone(), request, Arc::downgrade(&slot)))
            .map_err(|_| ())?;
        active.insert(source);
        Ok(Some(Self(slot)))
    }

    pub(super) fn take(&self) -> Option<ReadResult> {
        self.0.try_lock().ok()?.take()
    }

    #[cfg(test)]
    pub(super) fn ready(&self) -> bool {
        self.0.try_lock().is_ok_and(|result| result.is_some())
    }
}

/// Retry the first request denied by the bounded queue at the next tick.
/// Earlier tabs cannot repeatedly take the slots a later tab is waiting for.
pub(crate) fn admit_reads<K: Copy + PartialEq, T>(
    next: &mut Option<K>,
    mut requests: Vec<(K, T)>,
    mut queue: impl FnMut(T) -> bool,
) {
    if let Some(start) = requests.iter().position(|(key, _)| Some(*key) == *next) {
        requests.rotate_left(start);
    }
    *next = None;
    for (key, request) in requests {
        if !queue(request) {
            *next = Some(key);
            break;
        }
    }
}

fn workers() -> &'static mpsc::SyncSender<Job> {
    static QUEUE: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Job>(QUEUED_READS);
        let receive = Arc::new(Mutex::new(receive));
        for _ in 0..WORKERS {
            let receive = receive.clone();
            if let Err(error) = std::thread::Builder::new()
                .name("guild-codex-rollout".into())
                .spawn(move || {
                    loop {
                        // Release the queue lock before touching a rollout.
                        let job = receive.lock().unwrap().recv();
                        let Ok((source, request, slot)) = job else {
                            break;
                        };
                        let reservation = Reservation(source);
                        if slot.strong_count() == 0 {
                            continue;
                        }
                        let read = request.read();
                        drop(reservation);
                        if let Some(slot) = slot.upgrade() {
                            *slot.lock().unwrap() = Some(read);
                        }
                    }
                })
            {
                tracing::warn!(%error, "could not start a Codex rollout reader");
            }
        }
        send
    })
}

#[cfg(test)]
mod tests {
    use super::admit_reads;

    #[test]
    fn saturated_queue_gives_later_tabs_the_next_slots() {
        let mut next = None;
        let mut admitted = Vec::new();
        for available in [2, 0, 1, 2, 1] {
            let mut remaining = available;
            let requests = (0..5).map(|id| (id, id)).collect();
            admit_reads(&mut next, requests, |id| {
                if remaining == 0 {
                    return false;
                }
                remaining -= 1;
                admitted.push(id);
                true
            });
        }
        assert_eq!(admitted, [0, 1, 2, 3, 4, 0]);
        assert_eq!(next, Some(1));
    }
}
