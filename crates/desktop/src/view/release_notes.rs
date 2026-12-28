//! Shared release-note composition for Settings, Update and What's New.
use crate::{
    Root,
    i18n::{Text, Ui},
    theme::{self, Theme},
    update::presentation::{Action, Phase, Status},
    view::popup,
};
use gpui::{Context, Entity, IntoElement, Render, SharedString, Window, div, prelude::*, px, rgb};
use gpui_kit::base::FocusTrapElement as _;
use guild_session::changelog::{Group, Notes};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

#[derive(Default)]
pub(crate) struct Presentation {
    pub(crate) overlay: OnceCell<Entity<gpui_kit::base::TooltipOverlay>>,
    card: RefCell<Option<Entity<NotesCard>>>,
    greeting_category: Cell<Option<Group>>,
    popover_focus: OnceCell<gpui::FocusHandle>,
    greeting_focus: OnceCell<gpui::FocusHandle>,
    pub(crate) trigger_bounds: Rc<Cell<gpui::Bounds<gpui::Pixels>>>,
    trigger_focus: OnceCell<gpui::FocusHandle>,
    greeting_continue: OnceCell<gpui::FocusHandle>,
    greeting_active: Cell<bool>,
    previous_focus: RefCell<Option<gpui::FocusHandle>>,
}
impl Presentation {
    pub(crate) fn holds_focus(&self, window: &Window, cx: &gpui::App) -> bool {
        // The first greeting frame has no recorded ancestor path yet.
        (self.greeting_active.get()
            && self
                .greeting_continue
                .get()
                .is_some_and(|focus| focus.is_focused(window)))
            || self
                .trigger_focus
                .get()
                .is_some_and(|focus| focus.is_focused(window))
            || self
                .popover_focus
                .get()
                .is_some_and(|focus| focus.contains_focused(window, cx))
            || self
                .greeting_focus
                .get()
                .is_some_and(|focus| focus.contains_focused(window, cx))
    }
    pub(crate) fn hide(&self, cx: &mut gpui::App) {
        if let Some(overlay) = self.overlay.get() {
            overlay.update(cx, |overlay, cx| overlay.hide(cx));
        }
    }
}

/// Parse only real Keep a Changelog headings/bullets, retaining continuation text.
/// An unstructured body is displayed verbatim by the caller.
pub(crate) fn parse_body(body: &str) -> Notes {
    let mut entries: Vec<(Group, String)> = Vec::new();
    let mut group = None;
    let mut open = None;
    for line in body.lines() {
        if let Some(name) = line.strip_prefix("### ") {
            group = Group::ALL
                .into_iter()
                .find(|group| group.name() == name.trim());
            open = None;
        } else if let Some(entry) = line.strip_prefix("- ") {
            open = group.map(|group| {
                entries.push((group, entry.into()));
                entries.len() - 1
            });
        } else if let Some(index) = open {
            entries[index].1.push('\n');
            entries[index].1.push_str(line);
        }
    }
    Group::ALL
        .into_iter()
        .filter_map(|group| {
            let lines: Vec<_> = entries
                .iter()
                .filter(|(g, _)| *g == group)
                .map(|(_, line)| line.trim_end_matches('\n').to_owned())
                .collect();
            (!lines.is_empty()).then_some((group, lines))
        })
        .collect()
}
/// Display grouping only; source Keep a Changelog categories remain untouched.
pub(crate) fn display_bucket(group: Group) -> Group {
    match group {
        Group::Added => Group::Added,
        Group::Changed | Group::Deprecated | Group::Removed => Group::Changed,
        Group::Fixed | Group::Security => Group::Fixed,
    }
}
pub(crate) fn display_notes(notes: &Notes) -> Notes {
    [Group::Added, Group::Changed, Group::Fixed]
        .into_iter()
        .filter_map(|bucket| {
            let entries: Vec<_> = notes
                .iter()
                .filter(|(group, _)| display_bucket(*group) == bucket)
                .flat_map(|(_, entries)| entries.iter().cloned())
                .collect();
            (!entries.is_empty()).then_some((bucket, entries))
        })
        .collect()
}
pub(crate) fn selected(notes: &Notes, choice: Option<Group>) -> Option<Group> {
    let notes = display_notes(notes);
    choice
        .map(display_bucket)
        .filter(|group| notes.iter().any(|(g, _)| g == group))
        .or_else(|| notes.first().map(|(group, _)| *group))
}

pub(crate) fn button(
    theme: Theme,
    id: impl Into<gpui::ElementId>,
    label: String,
) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.clone())
        .min_h(theme::space::HEAD_BUTTON)
        .px(theme::space::CARD_GAP)
        .rounded(theme::radius::ROW)
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(theme::size::UI)
        .bg(rgb(theme.accent.brass_bg))
        .text_color(rgb(theme.accent.brass))
        .hover(|style| style.bg(theme::control_hover(theme, theme.accent.brass_bg)))
        .focus(|style| style.border_color(rgb(theme.accent.patina)))
        .child(label)
}

/// Three balanced display buckets, wrapping only when genuinely constrained.
type CategoryClick = Box<dyn Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App)>;

pub(crate) fn categories(
    notes: &Notes,
    choice: Option<Group>,
    theme: Theme,
    ui: Ui,
    prefix: &'static str,
    pick: impl Fn(Group) -> CategoryClick,
) -> gpui::Div {
    let notes = display_notes(notes);
    div()
        .flex()
        .flex_wrap()
        .w_full()
        .min_w_0()
        .p(theme::space::STATUS_BUTTON_GAP)
        .rounded(theme::radius::ROW)
        .bg(rgb(theme.surface.inset))
        .children(notes.iter().map(|(group, entries)| {
            let group = *group;
            let on = choice == Some(group);
            let label = format!("{} {}", ui.change_group(group), entries.len());
            let callback = pick(group);
            // Native buttons own their focus and Enter/Space activation.
            gpui_kit::base::Button::new(SharedString::from(format!("{prefix}-{}", group.name())))
                .accessibility_label(label)
                .debug_selector(move || format!("{prefix}-{}", group.name()))
                .flex_1()
                .min_h(theme::space::HEAD_BUTTON)
                .px(theme::space::CARD_GAP)
                .rounded(theme::radius::ROW)
                .border_1()
                .border_color(gpui::transparent_black())
                .bg(if on {
                    rgb(theme.surface.raised).into()
                } else {
                    gpui::transparent_black()
                })
                .text_size(theme::size::UI)
                .text_color(rgb(if on {
                    theme.text.primary
                } else {
                    theme.text.secondary
                }))
                .focus(|style| style.border_color(rgb(theme.accent.patina)))
                .hover(|style| style.bg(theme::control_hover(theme, theme.surface.inset)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::space::TREE_INSET)
                        .child(ui.change_group(group))
                        .child(
                            div()
                                .text_size(theme::size::META)
                                .text_color(rgb(theme.text.tertiary))
                                .child(entries.len().to_string()),
                        ),
                )
                .on_click(move |event, window, cx| callback(event, window, cx))
        }))
}
fn group_icon(group: Group) -> &'static str {
    match group {
        Group::Added => "ui/head-plus.svg",
        Group::Changed => "ui/menu-rename.svg",
        Group::Deprecated => "ui/job-info.svg",
        Group::Removed => "ui/menu-remove.svg",
        Group::Fixed => "ui/check.svg",
        Group::Security => "ui/workspace-shield.svg",
    }
}
pub(crate) fn entries(group: Group, lines: &[String], theme: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme::space::CARD_PADDING)
        .children(lines.iter().map(|line| {
            div()
                .flex()
                .items_start()
                .gap(theme::space::CARD_INNER_GAP)
                .w_full()
                .min_w_0()
                .text_size(theme::size::BODY)
                .line_height(gpui::relative(theme::leading::TEXT))
                .text_color(rgb(theme.text.secondary))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(theme::space::HEAD_BUTTON)
                        .rounded(theme::radius::ROW)
                        .bg(rgb(theme.surface.inset))
                        .child(
                            crate::icons::toolbar(group_icon(group))
                                .size(theme::space::ICON)
                                .text_color(rgb(theme.text.tertiary)),
                        ),
                )
                .child(div().flex_1().min_w_0().child(line.clone()))
        }))
}
pub(crate) fn content(
    notes: &Notes,
    choice: Option<Group>,
    raw: &str,
    theme: Theme,
    prefix: &'static str,
) -> gpui::AnyElement {
    let notes = display_notes(notes);
    if let Some((group, lines)) = notes.iter().find(|(group, _)| Some(*group) == choice) {
        let group = *group;
        div()
            .debug_selector(move || format!("{prefix}-content-{}", group.name()))
            .w_full()
            .min_w_0()
            .child(entries(group, lines, theme))
            .into_any_element()
    } else {
        div()
            .debug_selector(move || format!("{prefix}-raw"))
            .w_full()
            .min_w_0()
            .text_size(theme::size::BODY)
            .text_color(rgb(theme.text.secondary))
            .line_height(gpui::relative(theme::leading::TEXT))
            .child(raw.to_owned())
            .into_any_element()
    }
}

pub(crate) fn scroll_content(
    id: &'static str,
    scroll: &gpui::ScrollHandle,
    child: gpui::AnyElement,
    theme: Theme,
    rem: gpui::Pixels,
    inset: gpui::Rems,
) -> gpui::Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .min_h_0()
        .min_w_0()
        .child(
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .p(inset)
                .child(child),
        )
        .child(
            gpui_component::scroll::Scrollbar::vertical(scroll)
                .id(SharedString::from(format!("{id}-bar")))
                .mode(gpui_component::scroll::ScrollbarMode::Always)
                .styles(|s| {
                    s.track(|s| {
                        s.width(theme::space::SCROLLBAR.to_pixels(rem))
                            .bg(gpui::transparent_black())
                            .border_color(gpui::transparent_black())
                    })
                    .thumb(|s| s.bg(rgb(theme.text.faint)))
                }),
        )
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Offer {
    Legacy(crate::update::Build),
    Source(Box<Status>),
}
impl Offer {
    fn same_card(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Source(a), Self::Source(b)) => {
                a.target.epoch == b.target.epoch
                    && (a.target.identity == b.target.identity
                        || (a.target.phase == Phase::Checking && other.failed()))
            }
            _ => self == other,
        }
    }
    pub(crate) fn matches_action(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Source(a), Self::Source(b)) => a.target == b.target,
            _ => self == other,
        }
    }
    pub(crate) fn control_id(&self, name: &str) -> String {
        match self {
            Self::Legacy(build) => format!("{name}-{}", build.commit),
            Self::Source(status) => status.target.control_id(name),
        }
    }
    pub(crate) fn failed(&self) -> bool {
        matches!(self, Self::Source(status) if matches!(status.target.phase, Phase::Failed(_) | Phase::Unverified))
    }
    pub(crate) fn title(&self, ui: Ui) -> String {
        let update = ui.text(Text::UpdateButton);
        let Self::Source(status) = self else {
            return update.into();
        };
        if let Some(meter) = status.transfer {
            return format!("{update} {}%", meter.percent);
        }
        ui.text(match status.target.phase {
            Phase::Checking => Text::NetworkChecking,
            Phase::Verifying | Phase::Restoring => Text::UpdaterTitleVerifying,
            Phase::Failed(_) | Phase::Unverified => Text::UpdaterTitleFailed,
            Phase::Ready | Phase::Unsaved | Phase::Installing => Text::UpdaterRestart,
            _ => Text::UpdateButton,
        })
        .into()
    }
}
impl Root {
    pub(crate) fn notes_offer(&self) -> Option<Offer> {
        if self.update_source_epoch().is_none() {
            return self.update.staged().cloned().map(Offer::Legacy);
        }
        let status = self.update_presentation();
        if !status.show_title
            || (status.target.identity.is_some() && self.selected_update().is_none())
        {
            return None;
        }
        Some(Offer::Source(Box::new(status)))
    }
    pub(crate) fn apply_notes_offer(
        &mut self,
        offer: &Offer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .notes_offer()
            .is_some_and(|live| live.matches_action(offer))
        {
            return false;
        }
        match offer {
            Offer::Source(status) => {
                if !matches!(status.target.action, Action::Download | Action::Check) {
                    self.update.presentation.hide(cx);
                }
                self.activate_update(&status.target, window, cx);
            }
            Offer::Legacy(_) => {
                self.update.presentation.hide(cx);
                self.apply_update(window, cx);
            }
        }
        true
    }
    pub(crate) fn settle_notes_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let presentation = &self.update.presentation;
        let showing = self.update.greeting().is_some();
        if showing && !presentation.greeting_active.replace(true) {
            *presentation.previous_focus.borrow_mut() = window.focused(cx);
            presentation
                .greeting_continue
                .get_or_init(|| cx.focus_handle())
                .focus(window, cx);
            presentation.hide(cx);
        } else if !showing && presentation.greeting_active.replace(false) {
            if presentation.holds_focus(window, cx) {
                if let Some(previous) = presentation.previous_focus.borrow_mut().take() {
                    previous.focus(window, cx);
                }
            } else {
                presentation.previous_focus.borrow_mut().take();
            }
        }
    }
    pub(crate) fn notes_trigger_focus(&self, cx: &mut Context<Self>) -> gpui::FocusHandle {
        self.update
            .presentation
            .trigger_focus
            .get_or_init(|| cx.focus_handle())
            .clone()
    }
    pub(crate) fn notes_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Entity<gpui_kit::base::TooltipOverlay> {
        if let Some(card) = self.update.presentation.card.borrow().as_ref() {
            match self.notes_offer() {
                Some(live) if live.same_card(&card.read(cx).offer) => {
                    if live != card.read(cx).offer {
                        card.update(cx, |card, cx| {
                            card.offer = live;
                            cx.notify();
                        });
                    }
                }
                _ => self.update.presentation.hide(cx),
            }
        }
        self.update
            .presentation
            .overlay
            .get_or_init(|| cx.new(|_| gpui_kit::base::TooltipOverlay::new()))
            .clone()
    }
    pub(crate) fn notes_trigger(
        &self,
        focus_action: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.update.greeting().is_some() {
            return;
        }
        let Some(offer) = self.notes_offer() else {
            return;
        };
        let bounds = self.update.presentation.trigger_bounds.get();
        let overlay = self.notes_overlay(cx);
        let mut card = self.update.presentation.card.borrow_mut();
        if card
            .as_ref()
            .is_none_or(|card| !card.read(cx).offer.same_card(&offer))
        {
            let root = cx.entity().downgrade();
            let previous_focus = window.focused(cx);
            *card = Some(cx.new(|cx| NotesCard {
                action_focus: cx.focus_handle(),
                focus_action,
                root,
                offer,
                category: None,
                scroll: gpui::ScrollHandle::new(),
                previous_focus,
                pointer_outside: Default::default(),
            }));
        } else {
            let previous_focus = window.focused(cx);
            let from_card = self
                .update
                .presentation
                .popover_focus
                .get()
                .is_some_and(|focus| focus.contains_focused(window, cx));
            card.as_ref().unwrap().update(cx, |card, cx| {
                card.focus_action |= focus_action;
                card.pointer_outside.set(false);
                if !from_card {
                    card.previous_focus = previous_focus;
                }
                // Refresh current theme/language and opening context, preserving
                // the selected bucket and scroll during internal hover transfer.
                cx.notify();
            });
        }
        let card = card.as_ref().unwrap().clone();
        overlay.update(cx, |overlay, cx| {
            overlay.request_show(request(bounds, card), window, cx)
        });
    }
}
fn request(
    bounds: gpui::Bounds<gpui::Pixels>,
    card: Entity<NotesCard>,
) -> gpui_kit::base::TooltipRequest {
    gpui_kit::base::TooltipRequest::new(bounds, move |_, _| card.clone().into())
        .placement(gpui_kit::base::Placement::Bottom)
}

pub(crate) struct NotesCard {
    root: gpui::WeakEntity<Root>,
    action_focus: gpui::FocusHandle,
    focus_action: bool,
    offer: Offer,
    category: Option<Group>,
    scroll: gpui::ScrollHandle,
    previous_focus: Option<gpui::FocusHandle>,
    pointer_outside: Rc<Cell<bool>>,
}
impl Render for NotesCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(root) = self.root.upgrade() else {
            return div().into_any_element();
        };
        let owner = root.read(cx);
        if !owner
            .notes_offer()
            .is_some_and(|live| live.matches_action(&self.offer))
        {
            return div().into_any_element();
        }
        let theme = owner.theme;
        let ui = owner.ui();
        let focus = owner
            .update
            .presentation
            .popover_focus
            .get_or_init(|| cx.focus_handle().tab_stop(false))
            .clone();
        let overlay = owner.update.presentation.overlay.get().unwrap().clone();
        let show_overlay = overlay.clone();
        let card = cx.entity();
        let bounds = owner.update.presentation.trigger_bounds.get();
        let previous_focus = self.previous_focus.clone();
        let leave_focus = previous_focus.clone();
        let card_focus = focus.clone();
        let pointer_outside = self.pointer_outside.clone();
        let notes = owner.update.staged_notes();
        let raw = owner
            .selected_update()
            .map(|v| v.notes.as_str())
            .unwrap_or_default();
        let selected = selected(notes, self.category);
        let pick = cx.entity().downgrade();
        let offer = self.offer.clone();
        let click_root = self.root.clone();
        let (column, label) = match &self.offer {
            Offer::Source(status) => (
                owner.update_status_column(status),
                owner.update_action_label(status),
            ),
            Offer::Legacy(build) => (
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui.text(Text::UpdateButton))
                    .child(
                        owner.update_detail(build.version().unwrap_or(build.short()).to_owned()),
                    ),
                ui.text(Text::UpdaterRestart),
            ),
        };
        let has_notes = !notes.is_empty() || !raw.is_empty();
        let margin = theme::space::CARD_PADDING.to_pixels(window.rem_size());
        let width = theme::space::NOTES_CARD
            .to_pixels(window.rem_size())
            .min((window.viewport_size().width - margin * 2.).max(px(0.)));
        let available = bounds
            .top()
            .max(window.viewport_size().height - bounds.bottom());
        let height = theme::space::WHATS_NEW_LIST
            .to_pixels(window.rem_size())
            .min((available - margin * 2.).max(px(0.)));
        let categories = categories(notes, selected, theme, ui, "popover", move |group| {
            let pick = pick.clone();
            Box::new(move |_, _, cx| {
                let _ = pick.update(cx, |card, cx| {
                    card.category = Some(group);
                    card.scroll.set_offset(gpui::point(px(0.), px(0.)));
                    cx.notify();
                });
            })
        });
        let has_categories = !notes.is_empty();
        let body = content(notes, selected, raw, theme, "popover");
        if std::mem::take(&mut self.focus_action)
            && !label.is_empty()
            && window.focused(cx) == self.previous_focus
        {
            self.action_focus.focus(window, cx);
        }
        popup::card_look(theme)
            .id("update-notes-popover")
            .debug_selector(|| "update-notes-popover".into())
            .track_focus(&focus)
            // Guild masks the outer toolkit Root's Tab binding for terminals.
            // These native controls give that binding a deeper local context.
            .key_context("Root")
            .occlude()
            .w(width)
            .max_h(height)
            .when(has_notes, |card| card.h(height))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |card_bounds, _, window, _| {
                        let overlay = show_overlay.clone();
                        let card = card.clone();
                        let previous_focus = leave_focus.clone();
                        let focus = card_focus.clone();
                        let exit_overlay = overlay.clone();
                        let exit_focus = focus.clone();
                        let exit_previous = previous_focus.clone();
                        let outside = pointer_outside.clone();
                        let exit_outside = outside.clone();
                        window.on_mouse_event(
                            move |event: &gpui::MouseMoveEvent, phase, window, cx| {
                                if phase != gpui::DispatchPhase::Capture {
                                    return;
                                }
                                let inside = card_bounds.contains(&event.position);
                                let over_trigger = bounds.contains(&event.position);
                                let overlay = overlay.clone();
                                let card = card.clone();
                                let previous_focus = previous_focus.clone();
                                let focus = focus.clone();
                                let outside = outside.clone();
                                // Run after the trigger's leave event. Descendant buttons can
                                // occlude the parent's hover hitbox without leaving its bounds.
                                window.defer(cx, move |window, cx| {
                                    overlay.update(cx, |overlay, cx| {
                                        if inside {
                                            outside.set(false);
                                            overlay.request_show(request(bounds, card), window, cx);
                                        } else if over_trigger {
                                            if outside.replace(false) {
                                                overlay.request_show(
                                                    request(bounds, card),
                                                    window,
                                                    cx,
                                                );
                                            }
                                        } else if !outside.replace(true) {
                                            // Kit restarts its grace timer on every hide request.
                                            // Own the departure transition, not each outside move.
                                            if focus.contains_focused(window, cx)
                                                && let Some(previous) = &previous_focus
                                            {
                                                previous.focus(window, cx);
                                            }
                                            overlay.request_hide(window, cx);
                                        }
                                    })
                                });
                            },
                        );
                        window.on_mouse_event(
                            move |_: &gpui::MouseExitEvent, phase, window, cx| {
                                if phase == gpui::DispatchPhase::Capture
                                    && !exit_outside.replace(true)
                                {
                                    if exit_focus.contains_focused(window, cx)
                                        && let Some(previous) = &exit_previous
                                    {
                                        previous.focus(window, cx);
                                    }
                                    exit_overlay
                                        .update(cx, |overlay, cx| overlay.request_hide(window, cx));
                                }
                            },
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    overlay.update(cx, |overlay, cx| overlay.hide(cx));
                    if let Some(previous) = &previous_focus {
                        previous.focus(window, cx);
                    }
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_start()
                    .flex_wrap()
                    .gap(theme::space::CARD_GAP)
                    .p(theme::space::CARD_PADDING)
                    .text_size(theme::size::BODY)
                    .child(column)
                    .when(!label.is_empty(), |header| {
                        header.child(
                            button(theme, offer.control_id("update-notes-action"), label.into())
                                .track_focus(&self.action_focus)
                                .debug_selector(|| "update-notes-action".into())
                                .on_click(move |_, window, cx| {
                                    let _ = click_root.update(cx, |root, cx| {
                                        root.apply_notes_offer(&offer, window, cx)
                                    });
                                }),
                        )
                    }),
            )
            .when(has_categories, |card| {
                card.child(
                    div()
                        .flex_none()
                        .px(theme::space::CARD_PADDING)
                        .pb(theme::space::CARD_GAP)
                        .child(categories),
                )
            })
            .when(has_notes, |card| {
                card.child(
                    scroll_content(
                        "popover-notes-scroll",
                        &self.scroll,
                        body,
                        theme,
                        window.rem_size(),
                        theme::space::CARD_PADDING,
                    )
                    .flex_1(),
                )
            })
            .into_any_element()
    }
}

impl Root {
    pub(crate) fn render_whats_new(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let greeting = self.update.greeting()?;
        let theme = self.theme;
        let ui = self.ui();
        let margin = theme::space::CARD_PADDING.to_pixels(window.rem_size());
        let viewport = window.viewport_size();
        let width = theme::space::WHATS_NEW
            .to_pixels(window.rem_size())
            .min((viewport.width - margin * 2.).max(px(0.)));
        let height = (viewport.height - margin * 2.).max(px(0.));
        let merged = guild_session::changelog::merged(
            &greeting
                .releases
                .iter()
                .map(|section| guild_session::changelog::Release {
                    version: section.version.clone(),
                    date: section.date.clone(),
                    entries: section
                        .notes
                        .iter()
                        .flat_map(|(group, entries)| {
                            entries.iter().map(|entry| (*group, entry.clone()))
                        })
                        .collect(),
                })
                .collect::<Vec<_>>()
                .iter()
                .collect::<Vec<_>>(),
        );
        let selected = selected(&merged, self.update.presentation.greeting_category.get());
        let root = cx.entity().downgrade();
        let sub = match &greeting.since {
            Some(since) => ui.whats_new_since(since, greeting.releases.len()),
            None => greeting.version.clone(),
        };
        let blocks = greeting.releases.iter().filter_map(|section| {
            let notes = display_notes(&section.notes);
            let (group, lines) = notes.iter().find(|(group, _)| Some(*group) == selected)?;
            let version = section.version.clone();
            Some(
                div()
                    .debug_selector(move || format!("whats-new-release-{version}"))
                    .flex()
                    .flex_col()
                    .gap(theme::space::CARD_INNER_GAP)
                    .pb(theme::space::CARD_PADDING)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(theme::space::CARD_GAP)
                            .text_size(theme::size::META)
                            .text_color(rgb(theme.text.tertiary))
                            .child(section.version.clone())
                            .children(section.date.clone()),
                    )
                    .child(entries(*group, lines, theme)),
            )
        });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .w(viewport.width)
                .h(viewport.height)
                .p(theme::space::CARD_PADDING)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("whats-new-backdrop")
                        .debug_selector(|| "whats-new-backdrop".into())
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .bg(crate::view::goto_line::dim(theme.surface.backdrop))
                        .on_click(cx.listener(away)),
                )
                .child(
                    popup::card_look(theme)
                        .id("whats-new")
                        .debug_selector(|| "whats-new".into())
                        .track_focus(
                            self.update
                                .presentation
                                .greeting_focus
                                .get_or_init(|| cx.focus_handle().tab_stop(false)),
                        )
                        .key_context("Root")
                        .focus_trap(
                            "whats-new-focus",
                            self.update.presentation.greeting_focus.get().unwrap(),
                        )
                        .role(gpui::Role::Dialog)
                        .occlude()
                        .rounded(theme::radius::CARD)
                        .w(width)
                        .max_h(height)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .gap(theme::space::CARD_GAP)
                                .p(theme::space::CARD_PADDING)
                                .child(
                                    div()
                                        .text_size(theme::size::META)
                                        .text_color(rgb(theme.text.tertiary))
                                        .child(sub),
                                )
                                .child(
                                    div()
                                        .text_size(theme::size::TITLE)
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme.text.primary))
                                        .child(ui.text(Text::WhatsNewTitle)),
                                )
                                .child(categories(
                                    &merged,
                                    selected,
                                    theme,
                                    ui,
                                    "whats-new",
                                    move |group| {
                                        let root = root.clone();
                                        Box::new(move |_, _, cx| {
                                            let _ = root.update(cx, |root, cx| {
                                                root.update
                                                    .presentation
                                                    .greeting_category
                                                    .set(Some(group));
                                                root.update
                                                    .greeting_scroll()
                                                    .set_offset(gpui::point(px(0.), px(0.)));
                                                cx.notify();
                                            });
                                        })
                                    },
                                )),
                        )
                        .child(
                            scroll_content(
                                "whats-new-list",
                                self.update.greeting_scroll(),
                                div().flex().flex_col().children(blocks).into_any_element(),
                                theme,
                                window.rem_size(),
                                theme::space::CARD_PADDING,
                            )
                            .h(theme::space::WHATS_NEW_LIST)
                            .flex_shrink(1.),
                        )
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .justify_end()
                                .p(theme::space::CARD_PADDING)
                                .child(
                                    button(
                                        theme,
                                        "whats-new-continue",
                                        ui.text(Text::WhatsNewContinue).into(),
                                    )
                                    .track_focus(
                                        self.update
                                            .presentation
                                            .greeting_continue
                                            .get_or_init(|| cx.focus_handle()),
                                    )
                                    .debug_selector(|| "whats-new-continue".into())
                                    .on_click(cx.listener(away)),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
    pub(crate) fn dismiss_whats_new(&mut self, cx: &mut Context<Self>) {
        if self.update.dismiss_greeting() {
            cx.notify();
        }
    }
}
fn away(root: &mut Root, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Root>) {
    cx.stop_propagation();
    root.dismiss_whats_new(cx);
}
