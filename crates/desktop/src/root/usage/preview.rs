use super::*;

#[derive(Clone, Copy)]
pub(crate) enum Scenario {
    Week,
    Both,
    Stale,
    Empty,
}

fn weekly(left: u8) -> Window {
    Window {
        name: usage::WindowName::Week,
        left,
        resets_at: Some(time::OffsetDateTime::now_utc() + time::Duration::minutes(8521)),
    }
}

impl Usage {
    pub(crate) fn preview(&mut self, scenario: Scenario) {
        self.preview_refresh = Some(false);
        if !matches!(scenario, Scenario::Empty) {
            let age = if matches!(scenario, Scenario::Stale) {
                Duration::from_secs(40 * 60)
            } else {
                Duration::ZERO
            };
            self.codex
                .heard(vec![weekly(43)], Instant::now() - age, "preview");
        }
        if matches!(scenario, Scenario::Both) {
            let now = time::OffsetDateTime::now_utc();
            self.claude.take(
                Ok(vec![
                    Window {
                        name: usage::WindowName::Session,
                        left: 68,
                        resets_at: Some(now + time::Duration::minutes(85)),
                    },
                    Window {
                        name: usage::WindowName::Week,
                        left: 82,
                        resets_at: Some(now + time::Duration::hours(80)),
                    },
                ]),
                "preview",
            );
        }
    }

    pub(super) fn ask_preview(&mut self) -> bool {
        let Some(failed) = self.preview_refresh.as_mut() else {
            return false;
        };
        if !self.codex.asking() {
            let recover = *failed;
            *failed = !recover;
            self.codex.ask(move || {
                std::thread::sleep(Duration::from_secs(4));
                Fetched {
                    outcome: if recover {
                        Ok(vec![weekly(43)])
                    } else {
                        Err(Failure::RateLimited(None))
                    },
                    token: None,
                }
            });
        }
        true
    }
}
