use super::{choices::Value, sections::setting_button};
use crate::{Root, i18n::Text, root::server, text_field, theme};
use gpui::{Context, div, prelude::*};
use guild_session::server::{
    lifetime::{Choice, Saved, Unit},
    local::Mode,
};

#[derive(Default)]
pub(crate) struct Lifetime {
    pub draft: Option<(String, Unit)>,
    pub(crate) focus: Option<gpui::FocusHandle>,
    saving: Option<Choice>,
    saved: Option<Saved>,
}

impl Root {
    fn lifetime_choice(&self, cx: &gpui::App) -> Choice {
        self.lifetime
            .saving
            .or_else(|| server::pending_lifetime(cx).map(|s| s.choice))
            .or_else(|| server::effective_lifetime(cx).map(|(_, s)| s.choice))
            .or_else(|| self.lifetime.saved.map(|s| s.choice))
            .unwrap_or_else(|| server::initial_lifetime(cx))
    }
    fn lifetime_editable(&self, cx: &gpui::App) -> bool {
        self.lifetime.saving.is_none()
            && server::pending_lifetime(cx).is_none()
            && server::effective_lifetime(cx).is_some()
            && !server::changing_backend(cx)
    }
    pub(super) fn lifetime_hint(&self, cx: &gpui::App) -> Text {
        if self.lifetime.saving.is_some() {
            return Text::LifetimeSaving;
        }
        if server::modes(cx).0 != Some(Mode::ExperimentalServer) {
            return Text::LifetimeNext;
        }
        if server::pending_lifetime(cx).is_some() {
            return Text::LifetimePending;
        }
        if server::effective_lifetime(cx).is_none() {
            return Text::LifetimeOffline;
        }
        if let Some((ref value, unit)) = self.lifetime.draft {
            return if Choice::custom(value, unit).is_some() {
                Text::LifetimeEdit
            } else {
                Text::LifetimeInvalid
            };
        }
        match self.lifetime_choice(cx) {
            Choice::Never => Text::LifetimeIndefinite,
            Choice::Custom(..) => Text::LifetimeEdit,
            _ => Text::LifetimeHint,
        }
    }
    pub(super) fn choose_lifetime(&mut self, choice: Option<Choice>, cx: &mut Context<Self>) {
        if !self.lifetime_editable(cx) {
            return;
        }
        let Some(choice) = choice else {
            if self.lifetime.draft.is_none() {
                self.lifetime.draft = Some(match self.lifetime_choice(cx) {
                    Choice::Custom(n, unit) => (n.to_string(), unit),
                    Choice::Hour => ("1".into(), Unit::Hours),
                    Choice::Day => ("1".into(), Unit::Days),
                    _ => ("1".into(), Unit::Minutes),
                });
            }
            cx.notify();
            return;
        };
        if self.lifetime_choice(cx) == choice {
            self.lifetime.draft = None;
            cx.notify();
            return;
        }
        let reply = match server::save_lifetime(cx, choice) {
            Ok(r) => r,
            Err(e) => {
                self.fail(e);
                cx.notify();
                return;
            }
        };
        if !matches!(choice, Choice::Custom(..)) {
            self.lifetime.draft = None;
        }
        self.lifetime.saving = Some(choice);
        cx.notify();
        cx.spawn(async move |root, cx| {
            let result = reply.await;
            let _ = root.update(cx, |root, cx| {
                root.lifetime.saving = None;
                match result {
                    Ok(saved) => {
                        root.lifetime.saved = Some(saved);
                        root.lifetime.draft = None;
                    }
                    Err(e) => root.fail(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn choose_lifetime_unit(&mut self, unit: Unit, cx: &mut Context<Self>) {
        if !self.lifetime_editable(cx) {
            return;
        }
        if let Some(draft) = self.lifetime.draft.as_mut() {
            draft.1 = unit;
        } else if let Choice::Custom(n, _) = self.lifetime_choice(cx) {
            self.lifetime.draft = Some((n.to_string(), unit));
        }
        cx.notify();
    }
    fn apply_lifetime_draft(&mut self, cx: &mut Context<Self>) {
        if let Some((value, unit)) = &self.lifetime.draft
            && let Some(choice) = Choice::custom(value, *unit)
        {
            self.choose_lifetime(Some(choice), cx);
        }
    }
    pub(super) fn lifetime_control(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let choice = self.lifetime_choice(cx);
        let editing = self.lifetime.draft.clone().or_else(|| match choice {
            Choice::Custom(n, unit) => Some((n.to_string(), unit)),
            _ => None,
        });
        let enabled = self.lifetime_editable(cx);
        let selected = Value::Lifetime(editing.is_none().then_some(choice));
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::space::CARD_INNER_GAP)
            .child(self.lifetime_picker("setting-lifetime", selected, enabled, cx));
        if let Some((value, unit)) = editing {
            let valid = Choice::custom(&value, unit).is_some();
            let field = text_field::TextField::new(
                "lifetime-count",
                value,
                cx.listener(move |r, value: &String, _, cx| {
                    if r.lifetime_editable(cx) {
                        r.lifetime.draft = Some((value.clone(), unit));
                        cx.notify();
                    }
                }),
            )
            .when_some(self.lifetime.focus.as_ref(), |field, focus| {
                field.focus(focus)
            })
            .disabled(!enabled)
            .on_key(cx.listener(|r, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => r.apply_lifetime_draft(cx),
                    "escape" => {
                        r.lifetime.draft = None;
                        r.refocus(window, cx);
                        cx.notify();
                    }
                    "tab" if event.keystroke.modifiers.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }));
            let field = if enabled && self.lifetime.draft.is_some() {
                field.autofocus()
            } else {
                field
            };
            row = row
                .child(
                    text_field::frame(self.theme)
                        .w(theme::settings::CONTROL * 2.)
                        .h(theme::settings::CONTROL)
                        .child(field),
                )
                .child(self.lifetime_picker(
                    "lifetime-unit",
                    Value::LifetimeUnit(unit),
                    enabled,
                    cx,
                ))
                .child(
                    setting_button(
                        self.theme,
                        "apply-lifetime",
                        self.ui().text(Text::PushTargetApply).into(),
                        true,
                    )
                    .debug_selector(|| "apply-lifetime".into())
                    .when(!valid || !enabled, |b| b.opacity(0.5))
                    .when(valid && enabled, |b| {
                        b.on_click(cx.listener(|r, _, _, cx| r.apply_lifetime_draft(cx)))
                    }),
                );
        }
        row.into_any_element()
    }
    fn lifetime_picker(
        &self,
        id: &'static str,
        value: Value,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if enabled {
            return self.settings_choice(id, value, cx);
        }
        setting_button(self.theme, id, value.label(self.ui()).into(), false)
            .gap(theme::space::CARD_GAP)
            .child(crate::icons::chevron(true))
            .opacity(0.5)
            .into_any_element()
    }
}
