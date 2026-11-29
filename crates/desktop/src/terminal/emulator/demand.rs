//! Output demand and acknowledgement. Grid -> demand is the lock order.
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Notify;
pub(crate) const INTERVAL: Duration = Duration::from_nanos(8_333_334);
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Capture {
    pub epoch: u64,
    pub generation: u64,
}
#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Idle,
    Wait(Duration),
    Notify,
}
#[derive(Default)]
pub(crate) struct Demand {
    state: Mutex<State>,
    pub signal: Arc<Notify>,
}
#[derive(Default)]
struct State {
    latest: u64,
    ack: u64,
    epoch: u64,
    shown: bool,
    adaptive: bool,
    queued: bool,
    awaiting: bool,
    closed: bool,
    last: Option<Instant>,
}
impl Demand {
    #[cfg(feature = "native-preview")]
    pub(crate) fn probe_state(&self) -> serde_json::Value {
        let s = self.state.lock().unwrap();
        serde_json::json!({"latest":s.latest,"ack":s.ack,"epoch":s.epoch,"shown":s.shown,"adaptive":s.adaptive,"queued":s.queued,"awaiting_paint":s.awaiting,"closed":s.closed})
    }

    pub fn active(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.shown && s.adaptive && !s.closed
    }
    pub fn advance(&self) {
        self.state.lock().unwrap().latest += 1;
    }
    pub fn capture(&self) -> Capture {
        let s = self.state.lock().unwrap();
        Capture {
            epoch: s.epoch,
            generation: s.latest,
        }
    }
    pub fn publish(&self) {
        let wake = {
            let mut s = self.state.lock().unwrap();
            claim(&mut s)
        };
        if wake {
            self.signal.notify_one();
        }
    }
    pub fn policy(&self, shown: bool, adaptive: bool) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.closed || (s.shown == shown && s.adaptive == adaptive) {
            return false;
        }
        s.epoch += 1;
        s.shown = shown;
        s.adaptive = adaptive;
        s.queued = false;
        s.awaiting = false;
        let current = shown && !adaptive && s.latest > s.ack;
        claim(&mut s);
        drop(s);
        // Also cancel a stale deadline. This is an event, never an idle clock.
        self.signal.notify_one();
        current
    }
    pub fn action(&self, now: Instant) -> Action {
        let mut s = self.state.lock().unwrap();
        if s.closed || !s.shown || !s.adaptive || !s.queued || s.awaiting {
            return Action::Idle;
        }
        if let Some(last) = s.last {
            let due = last + INTERVAL;
            if now < due {
                return Action::Wait(due - now);
            }
        }
        s.queued = false;
        s.awaiting = true;
        s.last = Some(now);
        Action::Notify
    }
    pub fn acknowledge(&self, capture: Capture) -> bool {
        let mut s = self.state.lock().unwrap();
        if s.closed || capture.epoch != s.epoch {
            return false;
        }
        let cancel_pending = s.queued;
        s.ack = s.ack.max(capture.generation);
        s.queued = false;
        s.awaiting = false;
        claim(&mut s) || cancel_pending
    }
    pub fn close(&self) {
        let mut s = self.state.lock().unwrap();
        s.closed = true;
        s.epoch += 1;
        s.queued = false;
        s.awaiting = false;
        drop(s);
        self.signal.notify_one();
    }
}
fn claim(s: &mut State) -> bool {
    if !s.closed && s.shown && s.adaptive && s.latest > s.ack && !s.queued && !s.awaiting {
        s.queued = true;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flood_has_one_outstanding_invalidation_until_captured_paint() {
        let d = Demand::default();
        d.policy(true, true);
        let now = Instant::now();
        for _ in 0..10000 {
            d.advance();
            d.publish();
        }
        assert_eq!(d.action(now), Action::Notify);
        assert_eq!(d.action(now + Duration::from_secs(1)), Action::Idle);
        let captured = d.capture();
        d.advance();
        d.publish();
        assert_eq!(d.action(now + Duration::from_secs(1)), Action::Idle);
        assert!(d.acknowledge(captured));
        assert_eq!(d.action(now + INTERVAL), Action::Notify);
        assert!(!d.acknowledge(d.capture()));
        assert_eq!(d.action(now + Duration::from_secs(5)), Action::Idle);
    }
    #[test]
    fn hidden_and_current_fence_old_paints_and_reveal_latest_without_output() {
        let d = Demand::default();
        let now = Instant::now();
        d.policy(true, true);
        d.advance();
        d.publish();
        assert_eq!(d.action(now), Action::Notify);
        let old = d.capture();
        d.policy(false, false);
        d.advance();
        d.publish();
        assert_eq!(d.action(now + INTERVAL), Action::Idle);
        d.policy(true, true);
        assert!(!d.acknowledge(old));
        assert_eq!(d.action(now + INTERVAL), Action::Notify);
        assert!(d.policy(true, false));
        assert!(!d.active());
        assert_eq!(d.action(now + Duration::from_secs(1)), Action::Idle);
        d.close();
        d.policy(true, true);
        d.advance();
        d.publish();
        assert_eq!(d.action(now + Duration::from_secs(2)), Action::Idle);
    }
    #[test]
    fn an_external_paint_cancels_a_pending_cap_deadline() {
        let d = Demand::default();
        let now = Instant::now();
        d.policy(true, true);
        d.advance();
        d.publish();
        assert_eq!(d.action(now), Action::Notify);
        d.acknowledge(d.capture());
        d.advance();
        d.publish();
        assert!(matches!(d.action(now), Action::Wait(_)));
        assert!(
            d.acknowledge(d.capture()),
            "wake the waiting consumer to cancel its deadline"
        );
        assert_eq!(d.action(now), Action::Idle);
        assert!(
            !d.acknowledge(d.capture()),
            "clean paints never form a wake chain"
        );
    }
    #[test]
    fn cap_is_pending_only_early_and_late_wakes_never_catch_up() {
        let d = Demand::default();
        let now = Instant::now();
        d.policy(true, true);
        d.advance();
        d.publish();
        assert_eq!(d.action(now), Action::Notify);
        assert!(!d.acknowledge(d.capture()));
        d.advance();
        d.publish();
        assert_eq!(
            d.action(now + Duration::from_millis(1)),
            Action::Wait(INTERVAL - Duration::from_millis(1))
        );
        assert_eq!(d.action(now + Duration::from_secs(2)), Action::Notify);
        assert_eq!(d.action(now + Duration::from_secs(2)), Action::Idle);
        assert!(!d.acknowledge(d.capture()));
        assert_eq!(d.action(now + Duration::from_secs(3)), Action::Idle);
    }
    #[test]
    fn publication_after_capture_and_clear_cannot_lose_a_wake() {
        let d = Arc::new(Demand::default());
        d.policy(true, true);
        let now = Instant::now();
        for round in 1..=1000 {
            let captured = d.capture();
            let reader = d.clone();
            let t = std::thread::spawn(move || {
                reader.advance();
                reader.publish();
            });
            d.acknowledge(captured);
            t.join().unwrap();
            assert_eq!(d.action(now + Duration::from_secs(round)), Action::Notify);
            d.acknowledge(d.capture());
        }
    }
}

#[cfg(test)]
mod transition_tests {
    use super::*;
    #[test]
    fn fallback_fences_queued_deadline_and_awaitpaint_without_losing_dirt() {
        for phase in 0..3 {
            for shown in [false, true] {
                let d = Demand::default();
                let now = Instant::now();
                d.policy(true, true);
                d.advance();
                d.publish();
                if phase > 0 {
                    assert_eq!(d.action(now), Action::Notify);
                }
                if phase == 2 {
                    d.acknowledge(d.capture());
                    d.advance();
                    d.publish();
                    assert!(matches!(d.action(now), Action::Wait(_)));
                }
                let old = d.capture();
                assert_eq!(d.policy(shown, false), shown);
                assert_eq!(d.action(now + INTERVAL), Action::Idle);
                assert!(!d.acknowledge(old));
                assert!(
                    !d.policy(shown, false),
                    "one Current handoff per transition"
                );
                d.policy(true, true);
                assert_eq!(d.action(now + INTERVAL), Action::Notify);
                d.close();
                assert!(!d.acknowledge(d.capture()));
                assert_eq!(d.action(now + INTERVAL), Action::Idle);
            }
        }
    }
    #[test]
    fn display_cadence_and_jitter_do_not_turn_output_cap_into_a_catchup_clock() {
        for periods in [
            vec![16_666_667],
            vec![8_333_334],
            vec![6_944_444],
            vec![16_683_350],
            vec![7_000_000, 11_000_000, 22_000_000, 8_000_000],
        ] {
            let d = Demand::default();
            d.policy(true, true);
            let mut now = Instant::now();
            let mut notified = None;
            for i in 0..100 {
                d.advance();
                d.publish();
                match d.action(now) {
                    Action::Notify => {
                        if let Some(last) = notified {
                            assert!(now.duration_since(last) >= INTERVAL);
                        }
                        notified = Some(now);
                        d.acknowledge(d.capture());
                    }
                    Action::Wait(delay) => assert!(delay <= INTERVAL),
                    Action::Idle => panic!("dirty active output was lost"),
                }
                now += Duration::from_nanos(periods[i % periods.len()]);
            }
            // External immediate paint clears any last pending output.
            d.acknowledge(d.capture());
            assert_eq!(d.action(now + Duration::from_secs(10)), Action::Idle);
        }
    }
}
