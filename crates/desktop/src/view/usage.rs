//! The title bar's usage chip and the card it opens — M12.10, decision 46.
//!
//! In Guild's shapes (section 6.9): the chip is the Problems button's rule —
//! a figure, and a disc only when the figure matters — and the card is the
//! language servers' list (6.21), a head, one line per window over a rounded
//! bar, and a status/Refresh footer.

use crate::view::tooltip::Hint as _;
use gpui::prelude::*;
use gpui::{Context, MouseButton, anchored, deferred, div, px, rgb};

use crate::agents::Agent;
use crate::i18n::Text;
use crate::root::usage::{Failure, Provider, Source};
use crate::theme::{self, Theme};
use crate::usage::{self, Level};
use crate::{Root, view::popup};

/// A disc's colour for a level; `None` for plenty, which draws nothing.
fn disc(level: Level, theme: Theme) -> Option<u32> {
    match level {
        Level::Plenty => None,
        Level::Low => Some(theme.accent.brass),
        Level::Scarce => Some(theme.accent.rust),
    }
}

/// The share and bar use green, brass and rust at the existing thresholds.
fn bar(level: Level, theme: Theme) -> u32 {
    disc(level, theme).unwrap_or(theme.accent.green)
}

fn usage_bar(left: u8, theme: Theme, current: bool) -> gpui::Div {
    div()
        .mt(px(3.0))
        .w_full()
        .h(theme::space::USAGE_BAR_HEIGHT)
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(theme.surface.raised))
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(gpui::relative(f32::from(left) / 100.0))
                .bg(rgb(if current {
                    bar(usage::level(left), theme)
                } else {
                    theme.text.faint
                })),
        )
}

/// Every provider uses the same window anatomy, including the expanded list.
fn usage_window(
    window: &usage::Window,
    ui: crate::i18n::Ui,
    theme: Theme,
    now: time::OffsetDateTime,
    current: bool,
) -> gpui::Div {
    let left = window.left;
    let name = if window.name == usage::WindowName::Session {
        ui.text(Text::UsageFiveHours).to_owned()
    } else {
        ui.usage_window(&window.name)
    };
    let detail = if current {
        resets_left(window.resets_at, now).map(|span| ui.usage_resets_in(span))
    } else {
        Some(ui.text(Text::UsageLastKnown).to_owned())
    };
    div()
        .debug_selector(move || {
            if current {
                format!("usage-current-{left}")
            } else {
                format!("usage-last-known-{left}")
            }
        })
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme::space::MENU_ICON_GAP)
        .px(theme::space::MENU_INSET)
        .pt(theme::space::MENU_ICON_GAP)
        .pb(theme::space::CARD_GAP)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(theme::space::MENU_ICON_GAP)
                .text_size(theme::size::META)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(rgb(theme.text.secondary))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(name),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(if current {
                            bar(usage::level(left), theme)
                        } else {
                            theme.text.secondary
                        }))
                        .child(ui.usage_left(window.left)),
                )
                .children(detail.map(|detail| {
                    div()
                        .flex_none()
                        .text_color(rgb(theme.text.faint))
                        .child(detail)
                })),
        )
        .child(usage_bar(left, theme, current))
}

fn usage_frame(theme: Theme, viewport_height: gpui::Pixels) -> gpui::Div {
    popup::card_look(theme)
        .flex()
        .flex_col()
        .w(theme::space::USAGE_CARD)
        .max_h((viewport_height - px(2.0 * theme::space::USAGE_WINDOW_MARGIN_PX)).max(px(0.0)))
        .py(theme::space::MENU_PADDING)
        .text_size(theme::size::BODY)
        .text_color(rgb(theme.text.primary))
}

fn usage_chip_frame(theme: Theme, open: bool, missing: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id("titlebar-usage")
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .debug_selector(|| "titlebar-usage".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::space::USAGE_CHIP_GAP)
        .h(theme::space::STATUS_BUTTON)
        .px(theme::space::CHIP_PADDING)
        .rounded_full()
        .border_1()
        .border_color(theme::settings::outline(theme))
        .bg(rgb(theme.surface.card))
        .cursor_pointer()
        .text_size(theme::size::META)
        .text_color(rgb(if missing {
            theme.text.faint
        } else {
            theme.text.tertiary
        }))
        .when(open, |chip| chip.bg(rgb(theme.surface.raised)))
        .hover(|chip| {
            chip.bg(crate::theme::control_hover(theme, theme.surface.card))
                .text_color(rgb(theme.text.primary))
        })
}

fn usage_body() -> gpui::Stateful<gpui::Div> {
    div()
        .id("usage-content")
        .flex()
        .flex_col()
        .min_h(px(0.0))
        .overflow_y_scroll()
}

fn usage_status(theme: Theme, text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .flex_none()
        .px(theme::space::MENU_INSET)
        .pt(px(6.0))
        .pb(theme::space::CARD_GAP)
        .text_size(theme::size::META)
        .text_color(rgb(theme.text.faint))
        .child(text.into())
}

fn pi_usage_row(theme: Theme, label: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(theme::space::USAGE_METRIC_ROW)
        .px(theme::space::MENU_INSET)
        .child(
            div()
                .flex_1()
                .text_color(rgb(theme.text.secondary))
                .child(label),
        )
        .child(value)
}

fn usage_footer(
    theme: Theme,
    ui: crate::i18n::Ui,
    detail: impl Into<gpui::SharedString>,
    cx: &mut Context<Root>,
) -> gpui::Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::space::MENU_ICON_GAP)
        .h(theme::space::MENU_ROW)
        .px(theme::space::MENU_INSET)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::size::META)
                .text_color(rgb(theme.text.faint))
                .child(detail.into()),
        )
        .child(
            div()
                .id("usage-refresh")
                .debug_selector(|| "usage-refresh".into())
                .flex_none()
                .cursor_pointer()
                .text_color(rgb(theme.text.secondary))
                .hover(|label| label.text_color(rgb(theme.text.primary)))
                .child(ui.text(Text::UsageRefresh))
                .on_click(cx.listener(|root, _event, _window, cx| {
                    cx.stop_propagation();
                    root.ask_usage();
                    cx.notify();
                })),
        )
}

fn usage_mark(agent: Agent, theme: Theme, size: gpui::Rems) -> impl IntoElement {
    crate::view::kind::harness_mark(agent.mark(), theme, size, crate::view::kind::Shade::Full)
}

#[derive(Clone, Copy)]
struct Shown<'a> {
    asking: bool,
    /// The last failure, while it is the last word.
    failure: Option<&'a Failure>,
    fetched_ago: Option<std::time::Duration>,
    source: Source,
    outdated: bool,
}

/// The Refresh row's detail: asking; why the last try failed and how old
/// the figures kept are; that the figures are outdated; or where they
/// came from and how old they are.
fn refresh_detail(ui: crate::i18n::Ui, shown: &Shown) -> String {
    match shown.failure {
        _ if shown.asking => ui.text(Text::UsageAsking).to_owned(),
        Some(Failure::RateLimited(_)) => ui.usage_rate_limited(shown.fetched_ago),
        Some(_) => ui.usage_failed(shown.fetched_ago),
        None => match shown.fetched_ago {
            None => String::new(),
            Some(ago) if shown.outdated => ui.usage_outdated(ago),
            Some(ago) => match shown.source {
                Source::Network => ui.usage_updated(ago),
                Source::Session => ui.usage_from_session(ago),
            },
        },
    }
}

/// How long until a window resets, `None` when it gives no time or the
/// time has passed — a past reset is not drawn as one a minute away.
fn resets_left(
    at: Option<time::OffsetDateTime>,
    now: time::OffsetDateTime,
) -> Option<std::time::Duration> {
    let left = at? - now;
    left.is_positive()
        .then(|| std::time::Duration::from_secs(left.whole_seconds().max(0) as u64))
}

/// Keep the trigger above its own fullscreen dismiss layer, in its normal
/// layout slot. The card remains below it and all outside clicks stay blocked.
pub(crate) fn usage_chip_layer(chip: gpui::Stateful<gpui::Div>, open: bool) -> gpui::AnyElement {
    if open {
        deferred(chip.occlude()).priority(2).into_any_element()
    } else {
        chip.into_any_element()
    }
}

impl Root {
    pub(crate) fn render_usage_chip(&self, cx: &mut Context<Root>) -> gpui::AnyElement {
        usage_chip_layer(self.usage_chip_content(cx), self.showing_usage)
    }

    pub(in crate::view) fn usage_chip_readings(&self) -> Vec<gpui::AnyElement> {
        let now = time::OffsetDateTime::now_utc();
        let theme = self.theme;
        let ui = self.ui();
        let mut parts = Vec::new();
        for (agent, provider) in self.usage.subscriptions() {
            if provider.windows().is_empty() {
                continue;
            }
            if !parts.is_empty() {
                parts.push(
                    div()
                        .flex_none()
                        .w(px(1.))
                        .h(theme::size::META)
                        .bg(theme::card_outline(theme))
                        .into_any_element(),
                );
            }
            let limiting = provider.limiting_window(now);
            let share = limiting.map(|window| {
                if window.name == usage::WindowName::Session {
                    format!("{}% {}", window.left, ui.usage_window_short(&window.name))
                } else {
                    format!("{}%", window.left)
                }
            });
            let label = crate::view::kind::default_tab_label(ui, agent.mark());
            let selector = format!("usage-chip-{label}-{}", share.as_deref().unwrap_or("stale"));
            let part = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::space::USAGE_CHIP_GAP)
                .debug_selector(move || selector.clone())
                .child(usage_mark(agent, theme, theme::space::USAGE_CHIP_MARK))
                .when_some(
                    limiting.and_then(|window| disc(usage::level(window.left), theme)),
                    |part, color| {
                        part.child(
                            div()
                                .size(theme::space::DISC)
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(color)),
                        )
                    },
                )
                .child(share.unwrap_or_else(|| ui.text(Text::UsageStale).to_owned()));
            parts.push(part.into_any_element());
        }
        if parts.is_empty() {
            parts.push(
                div()
                    .child(ui.text(Text::UsageUnavailable))
                    .into_any_element(),
            );
        }
        parts
    }

    pub(crate) fn usage_chip_content(&self, cx: &mut Context<Root>) -> gpui::Stateful<gpui::Div> {
        let now = time::OffsetDateTime::now_utc();
        let missing = !self
            .usage
            .subscriptions()
            .iter()
            .any(|(_, provider)| provider.limiting_window(now).is_some());
        let at = self.usage_at.clone();
        let open = self.showing_usage;
        let hint = self.ui().text(Text::ActionBarUsage);
        usage_chip_frame(self.theme, open, missing)
            .children(self.usage_chip_readings())
            .relative()
            .child(
                gpui::canvas(move |bounds, _window, _cx| at.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .when(!open, |chip| {
                let theme = self.theme;
                chip.hint_delay().tooltip(move |_, app| {
                    app.new(|_| {
                        super::tooltip::Tooltip::for_action(
                            hint,
                            crate::actions::keymap::Named::ToggleUsage,
                            theme,
                        )
                    })
                    .into()
                })
            })
            .on_click(cx.listener(|root, _event, _window, cx| {
                cx.stop_propagation();
                root.toggle_usage(cx);
            }))
    }

    /// The card, when it is up: a layer that closes it, and the card
    /// hanging under the chip's right edge.
    pub(crate) fn render_usage(&self, cx: &mut Context<Root>) -> Option<gpui::AnyElement> {
        if !self.showing_usage {
            return None;
        }
        let viewport = self.viewport();
        let at = self.usage_at.get();

        let backdrop = deferred(
            anchored().position(gpui::Point::default()).child(
                div()
                    .w(viewport.width)
                    .h(viewport.height)
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _event, _window, cx| {
                            cx.stop_propagation();
                            root.showing_usage = false;
                            cx.notify();
                        }),
                    ),
            ),
        );

        let frame = self.usage_card(viewport.height, cx);
        let list = deferred(
            anchored()
                .anchor(gpui::Anchor::TopRight)
                .position(gpui::point(at.right(), at.bottom() + px(4.0)))
                .snap_to_window_with_margin(px(theme::space::USAGE_WINDOW_MARGIN_PX))
                .child(frame.occlude()),
        )
        .priority(1);
        Some(div().child(backdrop).child(list).into_any_element())
    }

    fn usage_card(&self, height: gpui::Pixels, cx: &mut Context<Root>) -> gpui::Div {
        let theme = self.theme;
        let ui = self.ui();
        let now = time::OffsetDateTime::now_utc();
        let providers = self.usage.subscriptions();
        let count = providers
            .iter()
            .filter(|(_, p)| !p.windows().is_empty())
            .count();
        let detail = |provider: &Provider| {
            refresh_detail(
                ui,
                &Shown {
                    asking: provider.asking(),
                    failure: provider.failure(),
                    fetched_ago: provider.fetched_ago(),
                    source: provider.source(),
                    outdated: provider.limiting_window(now).is_none(),
                },
            )
        };
        let pending = providers.iter().any(|(_, p)| p.asking());
        let statuses = providers.map(|(_, p)| (!p.windows().is_empty()).then(|| detail(p)));
        let shared = match statuses.each_ref() {
            [Some(first), Some(second)] if first == second => Some(first.as_str()),
            [Some(status), None] | [None, Some(status)] if !pending => Some(status.as_str()),
            _ => None,
        };
        let footer = if let Some(shared) = shared {
            shared
        } else if pending && count < 2 {
            ui.text(Text::UsageAsking)
        } else if count == 0 {
            if providers
                .iter()
                .any(|(_, p)| matches!(p.failure(), Some(Failure::RateLimited(_))))
            {
                ui.text(Text::UsageRateLimited)
            } else if providers
                .iter()
                .any(|(_, p)| p.failure().is_some_and(|f| !f.stops()))
            {
                ui.text(Text::UsageCouldNotRead)
            } else {
                ui.text(Text::UsageNoRecent)
            }
        } else {
            ""
        };
        let mut card = usage_body();
        if count == 0 {
            card = card.child(
                div()
                    .h(theme::space::MENU_ROW)
                    .flex()
                    .items_center()
                    .px(theme::space::MENU_INSET)
                    .child(ui.text(Text::UsageNothingToRead)),
            );
        }
        for (i, ((agent, provider), status)) in providers
            .into_iter()
            .zip(statuses.iter())
            .filter_map(|(provider, status)| status.as_deref().map(|status| (provider, status)))
            .enumerate()
        {
            if i > 0 {
                card = card.child(popup::separator(theme));
            }
            let provider_name = crate::view::kind::default_tab_label(ui, agent.mark());
            let mut head = div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .h(theme::space::MENU_ROW)
                .px(theme::space::MENU_INSET)
                .debug_selector(move || format!("usage-provider-{provider_name}"))
                .child(usage_mark(agent, theme, theme::space::USAGE_PROVIDER_MARK));
            if shared.is_none() && (count > 1 || (pending && !provider.asking())) {
                head = head.child(
                    div()
                        .debug_selector(|| "usage-provider-status".into())
                        .text_size(theme::size::META)
                        .text_color(rgb(theme.text.secondary))
                        .child(status.to_owned()),
                );
            }
            card = card.child(head);
            for window in provider.windows() {
                card = card.child(usage_window(
                    window,
                    ui,
                    theme,
                    now,
                    provider.current(window, now),
                ));
            }
        }
        if self.pi_usage_focused() {
            card = card
                .child(popup::separator(theme))
                .child(self.pi_usage_section(ui, theme, cx));
        }
        usage_frame(theme, height)
            .child(card)
            .child(popup::separator(theme))
            .child(usage_footer(theme, ui, footer.to_owned(), cx))
    }

    fn pi_usage_section(
        &self,
        ui: crate::i18n::Ui,
        theme: Theme,
        cx: &mut Context<Root>,
    ) -> gpui::Div {
        let mut section = div().flex_none().child(
            div()
                .flex()
                .items_center()
                .gap(theme::space::MENU_ICON_GAP)
                .h(theme::space::MENU_ROW)
                .px(theme::space::MENU_INSET)
                .child(usage_mark(Agent::Pi, theme, theme::size::BODY))
                .child(div().flex_1().child(ui.text(Text::PiUsageCurrentSession)))
                .child(
                    div()
                        .id("pi-usage-refresh")
                        .cursor_pointer()
                        .text_color(rgb(theme.text.secondary))
                        .child(ui.text(Text::UsageRefresh))
                        .on_click(cx.listener(|root, _, _, cx| root.refresh_pi_usage(cx))),
                ),
        );
        if let Some(total) = self.pi_usage_totals(cx) {
            for (label, value) in [
                (Text::PiUsageInput, total.input),
                (Text::PiUsageOutput, total.output),
                (Text::PiUsageCacheRead, total.cache_read),
                (Text::PiUsageCacheWrite, total.cache_write),
            ] {
                section =
                    section.child(pi_usage_row(theme, ui.text(label), ui.usage_tokens(value)));
            }
            if let Some(cost) = total.cost_usd {
                section = section.child(pi_usage_row(
                    theme,
                    ui.text(Text::PiUsageCost),
                    format!("${cost:.4}"),
                ));
            }
            section.child(usage_status(theme, ui.text(Text::PiUsageLocalSource)))
        } else {
            section.child(usage_status(theme, ui.text(Text::PiUsageEmpty)))
        }
    }
}

/// What the card says about a provider's last try — the installed Guild
/// said *couldn't read* for every 429 from 2026-10-01, which sent the
/// person looking for a parsing bug that was not there.
#[cfg(test)]
mod tests {
    mod regression;

    use super::*;
    use crate::i18n::{Language, Ui};

    #[test]
    fn usage_card_bounds_scroll_content_and_keeps_footer_space() {
        let mut frame = usage_frame(Theme::dark(), px(550.0));
        assert_eq!(frame.style().max_size.height, Some(px(534.0).into()));
        let mut body = usage_body();
        assert_eq!(body.style().overflow.y, Some(gpui::Overflow::Scroll));
        assert_eq!(body.style().min_size.height, Some(px(0.0).into()));
    }

    #[test]
    fn usage_bar_is_thick_and_fully_rounded() {
        let mut track = usage_bar(86, Theme::dark(), true);
        let mut rounded = div().rounded_full();
        assert_eq!(track.style().size.height, Some(theme::from_px(5.0).into()));
        assert_eq!(track.style().corner_radii, rounded.style().corner_radii);
    }

    #[test]
    fn usage_card_colours_follow_remaining_share_boundaries() {
        for theme in Theme::all() {
            for (left, expected) in [
                (100, theme.accent.green),
                (86, theme.accent.green),
                (50, theme.accent.green),
                (49, theme.accent.brass),
                (35, theme.accent.brass),
                (20, theme.accent.brass),
                (19, theme.accent.rust),
                (10, theme.accent.rust),
                (0, theme.accent.rust),
            ] {
                assert_eq!(
                    bar(usage::level(left), theme),
                    expected,
                    "{}% in {:?}",
                    left,
                    theme.kind
                );
            }
            assert_eq!(
                disc(Level::Plenty, theme),
                None,
                "the chip keeps its quiet plenty state"
            );
        }
    }

    /// The figures as the network gave them, `ago`, with nothing wrong.
    fn shown(ago: Option<std::time::Duration>) -> Shown<'static> {
        Shown {
            asking: false,
            failure: None,
            fetched_ago: ago,
            source: Source::Network,
            outdated: false,
        }
    }

    #[test]
    fn the_refresh_row_says_a_rate_limit_beside_the_figures_it_kept() {
        let ui = Ui(Language::English);
        let ago = Some(std::time::Duration::from_secs(12 * 60));
        let limited = Failure::RateLimited(None);
        assert_eq!(
            refresh_detail(
                ui,
                &Shown {
                    failure: Some(&limited),
                    ..shown(ago)
                }
            ),
            "rate limited · from 12m ago"
        );
        assert_eq!(
            refresh_detail(
                ui,
                &Shown {
                    failure: Some(&Failure::Unreadable),
                    ..shown(ago)
                }
            ),
            "failed · from 12m ago"
        );
        assert_eq!(
            refresh_detail(
                ui,
                &Shown {
                    asking: true,
                    failure: Some(&limited),
                    ..shown(ago)
                }
            ),
            "asking…"
        );
        assert_eq!(refresh_detail(ui, &shown(ago)), "updated 12m ago");
        assert_eq!(
            refresh_detail(
                Ui(Language::Russian),
                &Shown {
                    failure: Some(&limited),
                    ..shown(None)
                }
            ),
            "запросы ограничены"
        );
    }

    /// The figures say where they came from and how old they are — a
    /// session's are not the network's, and old ones are called old.
    #[test]
    fn the_refresh_row_says_where_the_figures_came_from_and_when() {
        let ui = Ui(Language::English);
        let two = Some(std::time::Duration::from_secs(2 * 60));
        let session = Shown {
            source: Source::Session,
            ..shown(two)
        };
        assert_eq!(refresh_detail(ui, &session), "from a session · 2m ago");
        assert_eq!(
            refresh_detail(
                ui,
                &Shown {
                    fetched_ago: Some(std::time::Duration::from_secs(5)),
                    ..session
                }
            ),
            "from a session · just now"
        );
        let forty = Some(std::time::Duration::from_secs(40 * 60));
        for source in [Source::Session, Source::Network] {
            assert_eq!(
                refresh_detail(
                    ui,
                    &Shown {
                        source,
                        outdated: true,
                        ..shown(forty)
                    }
                ),
                "outdated · from 40m ago"
            );
        }
        assert_eq!(
            refresh_detail(Ui(Language::Russian), &session),
            "из сессии · 2м назад"
        );
        assert_eq!(
            refresh_detail(
                Ui(Language::Russian),
                &Shown {
                    outdated: true,
                    ..shown(forty)
                }
            ),
            "устарело · данные 40м назад"
        );
    }

    /// A reset already past is not *resets in 1m*: the share it would
    /// stand beside is not what it says any more.
    #[test]
    fn a_reset_already_past_is_not_drawn() {
        let now = time::macros::datetime!(2026-10-03 12:00:00 UTC);
        assert_eq!(
            resets_left(Some(now - time::Duration::minutes(1)), now),
            None
        );
        assert_eq!(resets_left(Some(now), now), None);
        assert_eq!(
            resets_left(Some(now + time::Duration::minutes(90)), now),
            Some(std::time::Duration::from_secs(90 * 60))
        );
        assert_eq!(resets_left(None, now), None);
    }
}
