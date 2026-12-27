//! One serial mailbox per root. Only runnable mailboxes own a place in the pool.
use super::{Answer, Ask, Execution};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, Weak, mpsc};

const THREADS: usize = 4;
const PRIORITY_BURST: usize = 3;

pub(super) enum Mailbox {
    Live(Arc<Lane>),
    #[cfg(test)]
    Fixture(mpsc::Sender<Ask>),
}

pub(super) struct Lane {
    root: PathBuf,
    visible: AtomicBool,
    state: Mutex<State>,
}

struct State {
    scheduled: bool,
    pending: Vec<Ask>,
    answers: Option<mpsc::Sender<Answer>>,
    execution: Execution,
}

#[derive(Default)]
struct Ready {
    queue: VecDeque<(Weak<Lane>, bool)>,
    priority: usize,
}

#[derive(Default)]
struct Pool {
    ready: Mutex<Ready>,
    wake: Condvar,
}

static POOL: LazyLock<Option<Pool>> = LazyLock::new(|| {
    let mut started = false;
    for index in 0..THREADS {
        let reads_only = started && index == THREADS - 1;
        match std::thread::Builder::new()
            .name("guild-git-status".into())
            .spawn(move || run(reads_only))
        {
            Ok(_) => started = true,
            Err(err) => tracing::warn!(%err, "could not start Git executor"),
        }
    }
    started.then(Pool::default)
});

impl Mailbox {
    pub fn new(
        root: PathBuf,
        answers: mpsc::Sender<Answer>,
        initial_read: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self::Live(Arc::new(Lane {
            root,
            visible: AtomicBool::new(false),
            state: Mutex::new(State {
                scheduled: false,
                pending: Vec::new(),
                answers: POOL.is_some().then_some(answers),
                execution: Execution {
                    initial_read,
                    ..Default::default()
                },
            }),
        }))
    }

    pub fn visible(&self, visible: bool) {
        match self {
            Self::Live(lane) => lane.visible.store(visible, Ordering::Relaxed),
            #[cfg(test)]
            Self::Fixture(_) => {}
        }
    }

    pub fn send(&self, ask: Ask) -> Result<(), ()> {
        let lane = match self {
            Self::Live(lane) => lane,
            #[cfg(test)]
            Self::Fixture(tx) => return tx.send(ask).map_err(|_| ()),
        };
        let mut state = lane.state.lock().unwrap();
        if state.answers.is_none() {
            return Err(());
        }
        // Only collapse the trailing observations. A write, fence or explicit
        // request in between must still see the state on its side of the barrier.
        for previous in state
            .pending
            .iter_mut()
            .rev()
            .take_while(|p| matches!(p, Ask::Walk | Ask::FilesChanged | Ask::UpdateSources))
        {
            match (&*previous, &ask) {
                (Ask::Walk, Ask::Walk | Ask::FilesChanged)
                | (Ask::FilesChanged, Ask::FilesChanged)
                | (Ask::UpdateSources, Ask::UpdateSources) => return Ok(()),
                (Ask::FilesChanged, Ask::Walk) => {
                    *previous = ask;
                    return Ok(());
                }
                _ => {}
            }
        }
        state.pending.push(ask);
        if !state.scheduled {
            state.scheduled = true;
            schedule(lane, &state.pending);
        }
        Ok(())
    }
}

fn schedule(lane: &Arc<Lane>, pending: &[Ask]) {
    let pool = POOL.as_ref().unwrap();
    pool.ready
        .lock()
        .unwrap()
        .queue
        .push_back((Arc::downgrade(lane), pending.iter().all(Ask::observation)));
    pool.wake.notify_all();
}

fn run(reads_only: bool) {
    let pool = POOL.as_ref().unwrap();
    loop {
        let lane = {
            let mut ready = pool.ready.lock().unwrap();
            let eligible = |(_, reads): &(Weak<Lane>, bool)| !reads_only || *reads;
            let first = loop {
                if let Some(first) = ready.queue.iter().position(eligible) {
                    break first;
                }
                ready = pool.wake.wait(ready).unwrap();
            };
            let position = if ready.priority < PRIORITY_BURST {
                ready.queue.iter().position(|token| {
                    eligible(token)
                        && token
                            .0
                            .upgrade()
                            .is_some_and(|l| l.visible.load(Ordering::Relaxed))
                })
            } else {
                None
            };
            ready.priority = if position.is_some() {
                ready.priority + 1
            } else {
                0
            };
            ready
                .queue
                .remove(position.unwrap_or(first))
                .unwrap()
                .0
                .upgrade()
        };
        let Some(lane) = lane else { continue };
        let (batch, mut execution, answers) = {
            let mut state = lane.state.lock().unwrap();
            // A write can join a runnable lane after its token was queued.
            if reads_only && !state.pending.iter().all(Ask::observation) {
                schedule(&lane, &state.pending);
                continue;
            }
            (
                std::mem::take(&mut state.pending),
                std::mem::take(&mut state.execution),
                state.answers.clone().unwrap(),
            )
        };
        // No mailbox or pool lock spans a child, an answer, or a checkout turn.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            execution.batch(&lane.root, batch, &answers)
        }));
        let mut state = lane.state.lock().unwrap();
        if !matches!(outcome, Ok(true)) {
            state.answers = None;
            state.pending.clear();
        } else if !state.pending.is_empty() {
            state.execution = execution;
            schedule(&lane, &state.pending);
        } else {
            state.execution = execution;
            state.scheduled = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_backlogged_lane_holds_one_observation_of_each_kind() {
        let (send, _rx) = mpsc::channel();
        let mail = Mailbox::new(PathBuf::new(), send, None);
        let Mailbox::Live(lane) = &mail else {
            unreachable!()
        };
        // Stand in for the worker owning its turn, before it comes back for more.
        lane.state.lock().unwrap().scheduled = true;
        for _ in 0..1000 {
            mail.send(Ask::FilesChanged).unwrap();
            mail.send(Ask::UpdateSources).unwrap();
            mail.send(Ask::Walk).unwrap();
        }
        let state = lane.state.lock().unwrap();
        assert_eq!(state.pending.len(), 2);
        assert!(state.pending.iter().any(|a| matches!(a, Ask::Walk)));
        assert!(
            state
                .pending
                .iter()
                .any(|a| matches!(a, Ask::UpdateSources))
        );
    }
}
