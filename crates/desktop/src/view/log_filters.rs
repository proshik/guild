//! The Log's toolbar: a field and three dropdowns.
//!
//! In this order — *Text or hash*, then *Branch*, *User*
//! and *Date*. What each of them does is an argument of `git log`
//! (decision 3 of M8.3.4), so a filter narrows the whole history rather
//! than the two hundred commits that happen to be loaded.

use gpui::prelude::*;
use gpui::{Context, div, px, rgb};

use crate::Root;
use crate::i18n::Text;
use crate::theme;
use crate::view::menu::log_filter::{FilterMenu, Since};
use crate::view::menu::{Anchor, Target};

use crate::log_layout::Pane;
use crate::theme::space;
use crate::view::tooltip::Hint as _;

impl Pane {
    pub(crate) fn label(self) -> Text {
        match self {
            Self::Branches => Text::BranchesTab,
            Self::History => Text::LogHistory,
            Self::Files => Text::EverywhereFiles,
            Self::Message => Text::LogMessage,
        }
    }
    fn button(self) -> &'static str {
        match self {
            Self::Branches => "log-toggle-branches",
            Self::History => "log-toggle-history",
            Self::Files => "log-toggle-files",
            Self::Message => "log-toggle-message",
        }
    }
}

impl Root {
    pub(crate) fn render_log_controls(
        &self,
        window: &gpui::Window,
        slot: Option<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = self.log()?;
        if matches!(
            state.error,
            Some(crate::git::GitError::NoGit | crate::git::GitError::NoRepository)
        ) {
            return None;
        }
        let layout = self.log_geometry();
        let theme = self.theme;
        let ui = self.ui();
        let controls = div()
            .flex()
            .items_center()
            .gap(if slot.is_some() {
                space::STATUS_BUTTON_GAP
            } else {
                space::TREE_INSET
            })
            .text_size(theme::size::META)
            .text_color(rgb(theme.text.secondary));
        let controls = controls.when(state.fragment_text(ui).is_some(), |bar| {
            let label = ui.text(Text::LogCopySelection);
            let compact = layout.width < space::LOG_COPY_WIDE.0 * crate::scale::BASE;
            bar.child(
                div()
                    .id("log-copy-selection")
                    .debug_selector(|| "log-copy-selection".into())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(space::TREE_GAP)
                    .h(space::HEAD_TAB)
                    .px(space::CHIP_PADDING)
                    .when_some(slot, |b, w| b.w(w).px_0().justify_center())
                    .rounded(theme::radius::STATUS_BUTTON)
                    .bg(rgb(theme.accent.patina_bg))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::control_hover_lit(theme)))
                    .hint(label, theme)
                    .child(
                        crate::icons::toolbar("ui/menu-copy.svg")
                            .when_some(slot, |icon, w| {
                                icon.size(w.min(px(self.rem_px(space::HEAD_ICON))))
                            })
                            .text_color(rgb(theme.text.secondary)),
                    )
                    .when(!compact, |button| {
                        button.child(label).children(
                            window
                                .highest_precedence_binding_for_action_in(
                                    &crate::actions::Copy,
                                    &state.fragment_focus,
                                )
                                .map(|binding| {
                                    crate::actions::printed(
                                        &binding
                                            .keystrokes()
                                            .iter()
                                            .map(ToString::to_string)
                                            .collect::<Vec<_>>()
                                            .join(" "),
                                    )
                                }),
                        )
                    })
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.prevent_default()
                    })
                    .on_click(cx.listener(|root, _, _, cx| root.copy_fragment(cx))),
            )
            .when(!compact, |d| {
                d.child(
                    div()
                        .mx(space::CARD_GAP)
                        .w(px(1.))
                        .h(space::HEAD_ICON)
                        .bg(rgb(theme.surface.divider)),
                )
            })
        });
        Some(
            if !layout.wide {
                controls.child(self.log_dropdown(true, layout.width, slot, cx))
            } else {
                controls.children(Pane::ALL.into_iter().map(|pane| {
                    let checked = layout.checked(pane);
                    div()
                        .id(pane.button())
                        .debug_selector(move || pane.button().into())
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(space::TREE_GAP)
                        .px(space::CARD_GAP)
                        .h(space::HEAD_TAB)
                        .rounded(theme::radius::STATUS_BUTTON)
                        .when(checked, |b| b.bg(rgb(theme.surface.raised)))
                        .when(!checked, |b| {
                            b.border_1().border_color(rgb(theme.surface.divider))
                        })
                        .when(!layout.available(pane), |b| b.opacity(0.5))
                        .child(div().w(theme::size::UI).when(checked, |slot| {
                            slot.child(
                                crate::icons::glyph("ui/check.svg", theme::size::UI)
                                    .text_color(rgb(theme.accent.patina)),
                            )
                        }))
                        .child(ui.text(pane.label()))
                        .when(layout.enabled(pane), |b| {
                            b.cursor_pointer()
                                .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .hover(|s| s.bg(theme::control_hover(theme, theme.surface.raised)))
                                .on_click(cx.listener(move |root, _, window, cx| {
                                    cx.stop_propagation();
                                    root.toggle_log_pane(pane, window, cx)
                                }))
                        })
                }))
            }
            .into_any_element(),
        )
    }

    fn log_dropdown(
        &self,
        panels: bool,
        width: f32,
        slot: Option<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme;
        let (id, label) = if panels {
            ("log-panels", Text::LogPanels)
        } else {
            ("log-filters", Text::LogFilters)
        };
        let name = self.ui().text(label);
        let compact = width
            < if panels {
                space::LOG_DETAIL
            } else {
                space::LOG_FIELD
            }
            .0 * crate::scale::BASE;
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let at = bounds.clone();
        div()
            .id(id)
            .debug_selector(move || id.into())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::TREE_GAP)
            .h(space::HEAD_TAB)
            .px(space::CHIP_PADDING)
            .rounded(theme::radius::STATUS_BUTTON)
            .cursor_pointer()
            .bg(rgb(theme.surface.raised))
            .text_size(theme::size::META)
            .text_color(rgb(theme.text.secondary))
            .when_some(slot, |b, w| b.w(w).px_0().justify_center())
            .when(compact, |button| button.hint(name, theme))
            .when(!compact, |button| button.child(name))
            .child(crate::icons::inline_chevron(
                true,
                theme::size::META,
                theme.text.secondary,
            ))
            .child(
                gpui::canvas(move |b, _, _| at.set(Some(b)), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                window.prevent_default()
            })
            .on_click(
                cx.listener(move |root, event: &gpui::ClickEvent, window, cx| {
                    cx.stop_propagation();
                    let target = if panels {
                        Target::LogPanels {
                            return_to_files: root
                                .log()
                                .is_some_and(|log| log.file_focus.is_focused(window)),
                        }
                    } else {
                        Target::LogFilters
                    };
                    root.open_menu(
                        target,
                        bounds
                            .get()
                            .map_or(Anchor::Pointer(event.position()), Anchor::Below),
                        window,
                        cx,
                    );
                }),
            )
            .into_any_element()
    }

    pub(crate) fn render_log_toolbar(
        &self,
        width: f32,
        cx: &mut Context<Root>,
    ) -> gpui::AnyElement {
        let compact = width < space::LOG_FILTERS_WIDE.0 * crate::scale::BASE;
        div()
            .flex_none()
            .flex()
            .items_center()
            .h(space::LOG_TOOLBAR)
            .gap(space::TREE_GAP)
            .px(space::TREE_PADDING)
            .child(self.render_log_field(cx))
            .when(compact, |bar| {
                bar.child(self.log_dropdown(false, width, None, cx))
            })
            .when(!compact, |bar| {
                bar.child(self.render_filter_button(FilterMenu::Branch, cx))
                    .child(self.render_filter_button(FilterMenu::User, cx))
                    .child(self.render_filter_button(FilterMenu::Date, cx))
            })
            .into_any_element()
    }

    /// *Branch or tag*: it narrows the column under it and asks git
    /// nothing — the branches are already loaded, and re-walking the log
    /// to find a name among twelve would be absurd.
    pub(crate) fn render_branch_field(&self, cx: &mut Context<Root>) -> gpui::AnyElement {
        let theme = self.theme;
        let ui = self.ui();
        let query = self.branch_query();
        let empty = query.is_empty();

        div()
            .id("log-branch-field")
            .flex_1()
            .min_w_0()
            .debug_selector(|| "log-branch-field".into())
            .h(theme::space::HEAD_TAB)
            .flex()
            .items_center()
            .px(theme::space::CARD_GAP)
            .rounded(theme::radius::ROW)
            .bg(rgb(theme.surface.inset))
            .cursor_pointer()
            .text_size(theme::size::META)
            .text_color(rgb(if empty {
                theme.text.faint
            } else {
                theme.text.primary
            }))
            .child(
                crate::text_field::TextField::new(
                    "log-branch-input",
                    query,
                    cx.listener(|root, value: &String, _, cx| {
                        if let Some(project) = root.active_project
                            && let Some(state) = root.logs.get_mut(&project)
                        {
                            state.branch_query = value.clone();
                        }
                        cx.notify();
                    }),
                )
                .placeholder(ui.text(Text::LogBranchSearch))
                .keep_hint()
                .list()
                .when(
                    self.log_typing() == crate::root::log::Typing::Branch,
                    |input| input.focus(&self.log().expect("log state").focus),
                )
                .on_focus(cx.listener(|root, _, _, cx| {
                    root.type_into_log(crate::root::log::Typing::Branch, cx)
                }))
                .on_key(cx.listener(|root, event, window, cx| {
                    root.log_key(event, window, cx);
                })),
            )
            .into_any_element()
    }

    /// The field. It types into the filter and asks git again.
    fn render_log_field(&self, cx: &mut Context<Root>) -> gpui::AnyElement {
        let theme = self.theme;
        let ui = self.ui();
        let text = self.log_filter().text;
        let empty = text.is_empty();

        div()
            .flex_1()
            .min_w(theme::space::LOG_SUMMARY_MIN)
            .max_w(theme::space::LOG_FIELD)
            .h(theme::space::HEAD_TAB)
            .flex()
            .items_center()
            .px(theme::space::CARD_GAP)
            .id("log-filter-field")
            .debug_selector(|| "log-filter-field".into())
            .rounded(theme::radius::ROW)
            .bg(rgb(theme.surface.inset))
            .cursor_pointer()
            .text_size(theme::size::META)
            .text_color(rgb(if empty {
                theme.text.faint
            } else {
                theme.text.primary
            }))
            .child(
                crate::text_field::TextField::new(
                    "log-log-input",
                    text,
                    cx.listener(|root, value: &String, _, cx| {
                        root.set_log_text(value.clone(), cx);
                    }),
                )
                .placeholder(ui.text(Text::LogSearch))
                .keep_hint()
                .list()
                .when(
                    self.log_typing() == crate::root::log::Typing::Filter,
                    |input| input.focus(&self.log().expect("log state").focus),
                )
                .on_focus(cx.listener(|root, _, _, cx| {
                    root.type_into_log(crate::root::log::Typing::Filter, cx)
                }))
                .on_key(cx.listener(|root, event, window, cx| {
                    root.log_key(event, window, cx);
                })),
            )
            .into_any_element()
    }

    /// Whether `which` dropdown's menu is the one up — M12.7 task 6.
    pub(crate) fn log_filter_open(&self, which: FilterMenu) -> bool {
        matches!(
            self.context_menu.as_ref().map(|open| &open.target),
            Some(Target::LogFilter(list)) if list.kind() == which
        )
    }

    pub(crate) fn log_filter_label(&self, which: FilterMenu) -> (Text, String, bool) {
        let filter = self.log_filter();
        let ui = self.ui();
        // **The name and the value, always both.** *Branch* alone is a
        // control that hides its own state; *Branch: HEAD* says what the
        // list is showing without being opened.
        match which {
            FilterMenu::Branch => match self.log_scope() {
                // Every branch is the unnarrowed log, so it wears no
                // cross; `HEAD` is a choice like any branch and does.
                crate::git::Scope::All => (
                    Text::LogBranchFilter,
                    ui.text(Text::LogAnyBranch).to_owned(),
                    false,
                ),
                crate::git::Scope::Head => (
                    Text::LogBranchFilter,
                    ui.text(Text::LogHead).to_owned(),
                    true,
                ),
                crate::git::Scope::Named(branch) => (Text::LogBranchFilter, branch, true),
            },
            FilterMenu::User => match &filter.author {
                Some(author) => (Text::LogUserFilter, author.clone(), true),
                None => (
                    Text::LogUserFilter,
                    ui.text(Text::LogAnyone).to_owned(),
                    false,
                ),
            },
            FilterMenu::Date => match filter.since.as_deref() {
                Some(since) => (
                    Text::LogDateFilter,
                    ui.text(Since::from_arg(since).map_or(Text::LogDateFilter, Since::text))
                        .to_owned(),
                    true,
                ),
                None => (
                    Text::LogDateFilter,
                    ui.text(Text::LogAnyDate).to_owned(),
                    false,
                ),
            },
        }
    }

    /// One dropdown: its name and what it is set to.
    ///
    /// **Its list is a menu of the engine** — M12.7 task 6: the button
    /// gathers what the list shows and asks `open_menu` to hang it under
    /// itself, section 6.17. Its bounds are recorded only while its menu
    /// is not up, the tab strip's trigger rule — the menu hangs from the
    /// place it was opened under — and it stays lit while the menu is up.
    fn render_filter_button(&self, which: FilterMenu, cx: &mut Context<Root>) -> gpui::AnyElement {
        let theme = self.theme;
        let ui = self.ui();

        let open = self.log_filter_open(which);
        let at = self.log_filter_at.clone();
        let slot = which as usize;

        let (name, value, narrowed) = self.log_filter_label(which);
        div()
            .relative()
            .min_w_0()
            .flex_shrink(1.)
            .max_w(gpui::relative(space::LOG_REFS_FRACTION))
            .child(
                div()
                    .id(match which {
                        FilterMenu::Branch => "log-filter-branch",
                        FilterMenu::User => "log-filter-user",
                        FilterMenu::Date => "log-filter-date",
                    })
                    .relative()
                    .h(theme::space::HEAD_TAB)
                    .flex()
                    .items_center()
                    .gap(space::FOOTER_SOURCE_PADDING)
                    .pl(theme::space::CARD_GAP)
                    .pr(if narrowed {
                        space::TREE_INDENT
                    } else {
                        space::CARD_GAP
                    })
                    .rounded(theme::radius::ROW)
                    .cursor_pointer()
                    .text_size(theme::size::META)
                    .when(open, |button| button.bg(rgb(theme.surface.raised)))
                    .hover(|button| {
                        button.bg(crate::theme::control_hover(theme, theme.surface.panel))
                    })
                    .child(
                        div()
                            .text_color(rgb(theme.text.secondary))
                            .flex_none()
                            .whitespace_nowrap()
                            .child(format!("{}:", ui.text(name))),
                    )
                    .child(
                        div()
                            .text_color(rgb(if narrowed {
                                theme.accent.brass
                            } else {
                                theme.text.primary
                            }))
                            .truncate()
                            .child(self.log_text(("log-filter-value", slot), value, cx)),
                    )
                    // A cross where the chevron is, once the filter is
                    // set: taking a narrowing off is a gesture of its own,
                    // and opening a list to find *All* is a gesture and a
                    // half.
                    .when(!narrowed, |button| {
                        button.child(crate::icons::inline_chevron(
                            true,
                            theme::size::META,
                            theme.text.faint,
                        ))
                    })
                    // Where it ended up, for the menu that hangs under it.
                    .child(
                        gpui::canvas(
                            move |bounds, window, _cx| {
                                let mut places = at.get();
                                if !open && places[slot] != Some(bounds) {
                                    places[slot] = Some(bounds);
                                    at.set(places);
                                    window.refresh();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .on_click(
                        cx.listener(move |root, event: &gpui::ClickEvent, window, cx| {
                            cx.stop_propagation();
                            // A second press on a lit button lands on the
                            // menu's backdrop, which closes it; this is a
                            // press with no menu of its own up.
                            let anchor = match root.log_filter_at.get()[slot] {
                                Some(bounds) => Anchor::Below(bounds),
                                None => Anchor::Pointer(event.position()),
                            };
                            let list = root.filter_list(which);
                            root.open_menu(Target::LogFilter(list), anchor, window, cx);
                        }),
                    ),
            )
            .children(narrowed.then(|| {
                div()
                    .id("log-filter-clear")
                    .absolute()
                    .right(px(2.0))
                    .top(px(4.0))
                    .px(px(3.0))
                    .rounded(theme::radius::ROW)
                    .cursor_pointer()
                    .group("log-filter-clear")
                    .child(
                        crate::icons::glyph("icons/close.svg", theme::size::META)
                            .text_color(rgb(theme.text.faint))
                            .group_hover("log-filter-clear", |cross| {
                                cross.text_color(rgb(theme.accent.rust))
                            }),
                    )
                    .on_click(cx.listener(move |root, _event, _window, cx| {
                        cx.stop_propagation();
                        root.clear_log_filter(which, cx);
                    }))
            }))
            .into_any_element()
    }
}
