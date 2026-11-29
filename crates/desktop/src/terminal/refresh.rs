//! Desktop display eligibility and deferred paint acknowledgement.
pub(super) use super::emulator::demand::Action;
use super::emulator::demand::{Capture, Demand};
use std::sync::Arc;
#[cfg(test)]
use {super::emulator::demand::INTERVAL, std::time::Instant, tokio::sync::Notify};

pub(super) fn painted(demand: Arc<Demand>, capture: Capture, cx: &mut gpui::App) {
    if demand.acknowledge(capture) {
        cx.defer(move |_| demand.signal.notify_one());
    }
}

pub(crate) fn eligible(
    shown: bool,
    native: Option<bool>,
    active: bool,
    display: Option<u32>,
    normal_power: Option<bool>,
    thermal: gpui::ThermalState,
) -> bool {
    shown
        && native == Some(true)
        && active
        && display.is_some_and(|maximum_fps| maximum_fps > 60)
        && normal_power == Some(true)
        && matches!(
            thermal,
            gpui::ThermalState::Nominal | gpui::ThermalState::Fair
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policy_only_allows_known_visible_active_normal_power_and_safe_thermal() {
        use gpui::ThermalState::*;
        assert!(eligible(
            true,
            Some(true),
            true,
            Some(120),
            Some(true),
            Nominal
        ));
        assert!(eligible(
            true,
            Some(true),
            true,
            Some(120),
            Some(true),
            Fair
        ));
        for power in [None, Some(false)] {
            assert!(!eligible(true, Some(true), true, Some(120), power, Nominal));
        }
        for native in [None, Some(false)] {
            assert!(!eligible(
                true,
                native,
                true,
                Some(120),
                Some(true),
                Nominal
            ));
        }
        for thermal in [Serious, Critical] {
            assert!(!eligible(
                true,
                Some(true),
                true,
                Some(120),
                Some(true),
                thermal
            ));
        }
        assert!(!eligible(
            false,
            Some(true),
            true,
            Some(120),
            Some(true),
            Nominal
        ));
        assert!(!eligible(
            true,
            Some(true),
            false,
            Some(120),
            Some(true),
            Nominal
        ));
        assert!(!eligible(true, Some(true), true, None, Some(true), Nominal));
    }
    #[test]
    fn sixty_hz_fallback_delivers_the_same_batched_events_as_current() {
        use super::super::emulator::{TerminalEvent, test_batched_output};
        let drain = |fps, experimental: bool| {
            let adaptive = eligible(
                true,
                Some(true),
                true,
                fps,
                Some(true),
                gpui::ThermalState::Nominal,
            );
            test_batched_output(experimental, adaptive)
        };
        let current = drain(None, false);
        assert!(current.contains(&TerminalEvent::Wakeup));
        assert_eq!(
            current
                .iter()
                .filter(|e| matches!(e, TerminalEvent::Wakeup))
                .count(),
            1
        );
        assert_eq!(drain(None, true), current);
        assert_eq!(drain(Some(60), true), current);
        assert!(!drain(Some(120), true).contains(&TerminalEvent::Wakeup));
    }
    #[test]
    fn sixty_hz_and_unknown_use_current_and_migration_preserves_dirty_generation() {
        use gpui::ThermalState::Nominal;
        for fps in [None, Some(0), Some(30), Some(60)] {
            assert!(!eligible(true, Some(true), true, fps, Some(true), Nominal));
        }
        for fps in [Some(120), Some(144)] {
            assert!(eligible(true, Some(true), true, fps, Some(true), Nominal));
        }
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
        let old = d.capture();
        for (index, fps) in [Some(60), None].into_iter().enumerate() {
            let adaptive = eligible(true, Some(true), true, fps, Some(true), Nominal);
            assert!(d.policy(true, adaptive));
            assert!(!d.active());
            assert_eq!(d.action(now + INTERVAL), Action::Idle);
            assert!(!d.acknowledge(old));
            d.policy(true, true);
            assert_eq!(d.capture().generation, old.generation);
            assert_eq!(
                d.action(now + INTERVAL * (index as u32 + 1)),
                Action::Notify
            );
        }
    }
}

#[cfg(test)]
mod draw_tests {
    use super::*;
    use gpui::{IntoElement, Render, TestAppContext, Window, canvas, prelude::*, px, size};
    use std::{
        cell::RefCell,
        future::Future,
        rc::Rc,
        task::{Context as PollContext, Poll, Waker},
    };
    fn ready(signal: &Notify) -> bool {
        let notified = signal.notified();
        let mut notified = std::pin::pin!(notified);
        matches!(
            notified
                .as_mut()
                .poll(&mut PollContext::from_waker(Waker::noop())),
            Poll::Ready(())
        )
    }
    struct PaintRace {
        demand: Arc<Demand>,
        order: Rc<RefCell<Vec<&'static str>>>,
    }
    impl Render for PaintRace {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let demand = self.demand.clone();
            let order = self.order.clone();
            canvas(
                |_, _, _| (),
                move |_, _, _, cx| {
                    if !order.borrow().is_empty() {
                        return;
                    }
                    order.borrow_mut().push("paint");
                    let captured = demand.capture();
                    // Reader publication while the captured grid is being shaped.
                    demand.advance();
                    demand.publish();
                    painted(demand.clone(), captured, cx);
                    assert!(!ready(&demand.signal), "successor published inside paint");
                    order.borrow_mut().push("paint-ended");
                    cx.defer(move |_| {
                        assert!(ready(&demand.signal));
                        assert_eq!(&*order.borrow(), &["paint", "paint-ended"]);
                        order.borrow_mut().push("deferred");
                    });
                },
            )
            .size_full()
        }
    }
    #[gpui::test]
    fn public_app_defer_rearms_after_actual_canvas_paint(cx: &mut TestAppContext) {
        let demand = Arc::new(Demand::default());
        demand.policy(true, true);
        demand.advance();
        demand.publish();
        assert_eq!(demand.action(Instant::now()), Action::Notify);
        assert!(ready(&demand.signal));
        let order = Rc::new(RefCell::new(Vec::new()));
        let (_, cx) = cx.add_window_view(|_, _| PaintRace {
            demand: demand.clone(),
            order: order.clone(),
        });
        cx.simulate_resize(size(px(100.), px(100.)));
        cx.run_until_parked();
        assert_eq!(&*order.borrow(), &["paint", "paint-ended", "deferred"]);
        // No callback or timer was installed: external paints cannot loop it.
        for _ in 0..5 {
            cx.update(|window, cx| {
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
        }
        assert_eq!(order.borrow().len(), 3);
    }
}
