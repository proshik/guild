use guild_session::server::{
    lifetime::{Choice, Saved},
    local::StateDirectory,
};
use std::{
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(super) struct Clock {
    pub saved: Saved,
    default: Duration,
    idle: Option<Instant>,
    read: Option<JoinHandle<Option<Saved>>>,
    reread: bool,
}

impl Clock {
    pub fn new(state: &StateDirectory, default: Duration, published: Instant) -> Self {
        Self {
            saved: Self::read(state).unwrap_or_default(),
            default,
            idle: Some(published),
            read: None,
            reread: false,
        }
    }
    fn read(state: &StateDirectory) -> Option<Saved> {
        state
            .lifetime()
            .map_err(|e| eprintln!("Cannot read server lifetime: {e}"))
            .ok()
    }
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let since = self.idle?;
        let term = if self.saved.revision.is_nil() {
            self.default
        } else {
            self.saved.choice.duration()?
        };
        Some(term.saturating_sub(now.saturating_duration_since(since)))
    }
    pub fn expired(&self, now: Instant) -> bool {
        self.remaining(now) == Some(Duration::ZERO)
    }
    pub fn attach(&mut self) {
        self.idle = None;
    }
    pub fn detach(&mut self, now: Instant) {
        self.idle = Some(now);
        // The writer may have exited between the atomic rename and the RPC.
        self.reread = true;
    }
    pub fn set(&mut self, saved: Saved, now: Instant) {
        if self.idle.is_some()
            && self.saved.choice == Choice::Never
            && saved.choice != Choice::Never
        {
            self.idle = Some(now);
        }
        self.saved = saved;
    }
    pub fn poll(&mut self, state: &StateDirectory, now: Instant) {
        if self.read.as_ref().is_some_and(JoinHandle::is_finished) {
            let saved = self.read.take().unwrap().join().ok().flatten();
            if !self.reread
                && self.idle.is_some()
                && let Some(saved) = saved
            {
                self.set(saved, now);
            }
        }
        if self.read.is_none() && self.reread {
            self.reread = false;
            let state = state.clone();
            self.read = std::thread::Builder::new()
                .name("guild-lifetime".into())
                .spawn(move || Self::read(&state))
                .ok();
        }
    }
}
impl Drop for Clock {
    fn drop(&mut self) {
        if let Some(read) = self.read.take() {
            let _ = read.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finite_edits_preserve_idle_start_and_leaving_never_starts_fresh() {
        let temp = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(temp.path()).unwrap();
        let start = Instant::now();
        let mut clock = Clock::new(&state, super::super::GRACE_PERIOD, start);
        let at = |s| start + Duration::from_secs(s);
        let saved = |choice| Saved {
            choice,
            revision: uuid::Uuid::new_v4(),
        };
        assert!(!clock.expired(at(59)));
        assert!(clock.expired(at(60)));
        clock.set(saved(Choice::Hour), at(59));
        assert!(clock.expired(at(3600)));
        clock.set(saved(Choice::Never), at(70));
        assert_eq!(clock.remaining(at(86400)), None);
        clock.set(saved(Choice::Minute), at(86400));
        assert_eq!(clock.remaining(at(86401)), Some(Duration::from_secs(59)));
        clock.attach();
        assert!(!clock.expired(at(86500)));
        clock.detach(at(86501));
        assert!(clock.expired(at(86561)));
    }
}
