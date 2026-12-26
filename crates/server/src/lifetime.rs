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
    read: Option<JoinHandle<Reading>>,
    next_read: Option<Instant>,
}

struct Reading {
    saved: Option<Saved>,
    follow_writer: bool,
    expiry: Option<std::io::Result<guild_session::update::lock::FileLock>>,
}

impl Clock {
    pub fn new(state: &StateDirectory, default: Duration, published: Instant) -> Self {
        Self {
            saved: Self::read(state).unwrap_or_default(),
            default,
            idle: Some(published),
            read: None,
            next_read: None,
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
        self.next_read = Some(now);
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
    /// Only a read begun at or past the deadline can authorize expiry.
    pub fn poll(&mut self, state: &StateDirectory, now: Instant) -> bool {
        if self.read.as_ref().is_some_and(JoinHandle::is_finished) {
            let result = self.read.take().unwrap().join();
            // A new detach schedules its own read and supersedes the previous one.
            if self.idle.is_some() && self.next_read.is_none() {
                match result {
                    Ok(read) if read.expiry.is_some() || !self.expired(now) => {
                        if let Some(Err(error)) = &read.expiry {
                            if error.kind() == std::io::ErrorKind::TimedOut {
                                return false;
                            }
                            eprintln!("Cannot fence server lifetime: {error}");
                        }
                        if let Some(saved) = read.saved.filter(|s| !s.revision.is_nil()) {
                            self.set(saved, now);
                        }
                        if read.follow_writer {
                            self.next_read = Some(now + Duration::from_secs(1));
                        }
                        if read.expiry.is_some() {
                            return self.expired(now);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => self.next_read = Some(now),
                }
            }
        }
        let due = self.expired(now);
        if self.idle.is_some()
            && self.read.is_none()
            && (due || self.next_read.is_some_and(|at| now >= at))
        {
            let state = state.clone();
            self.read = std::thread::Builder::new()
                .name("guild-lifetime".into())
                .spawn(move || {
                    let expiry = due.then(|| state.lifetime_fence());
                    // Check the lease first: after its release the writer cannot rename again.
                    let follow_writer = state.has_desktop_writer().unwrap_or(true);
                    Reading {
                        saved: Self::read(&state),
                        follow_writer,
                        expiry,
                    }
                })
                .ok();
            if self.read.is_some() {
                self.next_read = None;
            }
        }
        false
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

    fn await_read(clock: &Clock) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !clock.read.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline, "lifetime read did not finish");
            std::thread::yield_now();
        }
    }

    fn settle(clock: &mut Clock, state: &StateDirectory, now: Instant) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let expired = clock.poll(state, now);
            if clock.read.is_none() {
                return expired;
            }
            assert!(Instant::now() < deadline, "lifetime read did not settle");
            std::thread::yield_now();
        }
    }

    #[test]
    fn detached_policy_follows_a_late_rename_without_another_client() {
        let temp = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(temp.path()).unwrap();
        let writer = state.writer().unwrap();
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let mut clock = Clock::new(&state, super::super::GRACE_PERIOD, start);
        clock.attach();
        clock.detach(start);
        settle(&mut clock, &state, start);
        assert_eq!(clock.saved, Saved::default());
        let never = writer.set_lifetime(Choice::Never).unwrap();
        settle(&mut clock, &state, at(2));
        assert_eq!(clock.saved, never, "rename followed the detach read");
        assert_eq!(clock.remaining(at(70)), None);
        let hour = writer.set_lifetime(Choice::Hour).unwrap();
        settle(&mut clock, &state, at(70));
        assert_eq!(clock.saved, hour);
        assert_eq!(clock.remaining(at(70)), Some(Duration::from_secs(3600)));
        let minute = writer.set_lifetime(Choice::Minute).unwrap();
        drop(writer);
        settle(&mut clock, &state, at(90));
        assert_eq!(clock.saved, minute);
        assert_eq!(clock.remaining(at(90)), Some(Duration::from_secs(40)));
    }

    #[test]
    fn expiry_must_not_use_a_read_started_before_the_deadline() {
        let temp = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(temp.path()).unwrap();
        let writer = state.writer().unwrap();
        let start = Instant::now();
        let mut clock = Clock::new(&state, super::super::GRACE_PERIOD, start);
        clock.attach();
        clock.detach(start);
        clock.poll(&state, start);
        await_read(&clock);
        let never = writer.set_lifetime(Choice::Never).unwrap();
        drop(writer);
        let deadline = start + super::super::GRACE_PERIOD;
        assert!(!settle(&mut clock, &state, deadline));
        assert!(
            !clock.expired(deadline),
            "expired using the old detach read"
        );
        assert_eq!(clock.saved, never);
    }

    #[test]
    fn a_new_attachment_supersedes_pending_reads_even_when_the_next_record_is_damaged() {
        let temp = tempfile::tempdir().unwrap();
        let state = StateDirectory::open(temp.path()).unwrap();
        let writer = state.writer().unwrap();
        writer.set_lifetime(Choice::Never).unwrap();
        let start = Instant::now();
        let mut clock = Clock::new(&state, super::super::GRACE_PERIOD, start);
        assert!(!clock.poll(&state, start));
        assert!(
            clock.read.is_none(),
            "do not probe the first writer's lease at publication"
        );
        clock.attach();
        clock.detach(start);
        clock.poll(&state, start);
        await_read(&clock);
        clock.attach();
        let minute = writer.set_lifetime(Choice::Minute).unwrap();
        clock.set(minute, start);
        clock.detach(start);
        std::fs::write(temp.path().join("server-lifetime.json"), "{").unwrap();
        assert!(!settle(&mut clock, &state, start));
        assert_eq!(clock.saved, minute);
        std::fs::remove_file(temp.path().join("server-lifetime.json")).unwrap();
        assert!(settle(&mut clock, &state, start + Duration::from_secs(60)));
        assert_eq!(clock.saved, minute);
    }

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
