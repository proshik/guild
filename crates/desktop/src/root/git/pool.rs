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
    queue: VecDeque<Weak<Lane>>,
    priority: usize,
}

#[derive(Default)]
struct Pool {
    ready: Mutex<Ready>,
    wake: Condvar,
}

static POOL: LazyLock<Option<Pool>> = LazyLock::new(|| {
    let mut started = false;
    for _ in 0..THREADS {
        match std::thread::Builder::new()
            .name("guild-git-status".into())
            .spawn(run)
        {
            Ok(_) => started = true,
            Err(err) => tracing::warn!(%err, "could not start Git executor"),
        }
    }
    started.then(Pool::default)
});

impl Mailbox {
    pub fn new(root: PathBuf, answers: mpsc::Sender<Answer>) -> Self {
        Self::Live(Arc::new(Lane {
            root,
            visible: AtomicBool::new(false),
            state: Mutex::new(State {
                scheduled: false,
                pending: Vec::new(),
                answers: POOL.is_some().then_some(answers),
                execution: Execution::default(),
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
        if let Some(previous) = state.pending.last_mut() {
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
            schedule(lane);
        }
        Ok(())
    }
}

fn schedule(lane: &Arc<Lane>) {
    let pool = POOL.as_ref().unwrap();
    pool.ready
        .lock()
        .unwrap()
        .queue
        .push_back(Arc::downgrade(lane));
    pool.wake.notify_one();
}

fn run() {
    let pool = POOL.as_ref().unwrap();
    loop {
        let lane = {
            let ready = pool.ready.lock().unwrap();
            let mut ready = pool.wake.wait_while(ready, |r| r.queue.is_empty()).unwrap();
            let position = if ready.priority < PRIORITY_BURST {
                ready.queue.iter().position(|l| {
                    l.upgrade()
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
            ready.queue.remove(position.unwrap_or(0)).unwrap().upgrade()
        };
        let Some(lane) = lane else { continue };
        let (batch, mut execution, answers) = {
            let mut state = lane.state.lock().unwrap();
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
            schedule(&lane);
        } else {
            state.execution = execution;
            state.scheduled = false;
        }
    }
}
