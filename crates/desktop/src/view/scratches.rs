use crate::{
    Root,
    i18n::Text,
    root::scratches::Popup,
    theme::{self, size, space},
    view::picker::{Card, Place},
};
use gpui::{Context, div, prelude::*, rgb};

impl Root {
    pub(crate) fn scratch_card(&self, popup: &Popup, cx: &mut Context<Self>) -> Card {
        let theme = self.theme;
        let ui = self.ui();
        let lit = self.picker_lit_row();
        let rows = if popup.rows.is_empty() {
            div()
                .flex_1()
                .p(space::CARD_PADDING)
                .text_color(rgb(theme.text.muted))
                .child(ui.text(if popup.loading {
                    Text::ScratchLoading
                } else if popup.partial {
                    Text::ScratchPartial
                } else {
                    Text::ScratchNothing
                }))
                .into_any_element()
        } else {
            let rows = popup
                .rows
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    self.picker_item(i, div().id(("scratch-choice", i)), cx)
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(space::CARD_INNER_GAP)
                        .mx(theme::radius::ROW)
                        .px(crate::view::popup::row_inset())
                        .h(space::PICKER_ROW)
                        .rounded(theme::radius::ROW)
                        .cursor_pointer()
                        .when(lit == Some(i), |d| d.bg(rgb(theme.surface.raised)))
                        .when(!row.icon.is_empty(), |d| {
                            d.child(
                                crate::icons::icon(&crate::icons::for_file(
                                    &row.icon,
                                    crate::icons::Palette::from(theme.kind),
                                ))
                                .flex_none(),
                            )
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(size::UI)
                                .text_color(rgb(theme.text.primary))
                                .child(crate::view::speed_search::label(
                                    row.title.clone(),
                                    self.picker_query(),
                                    theme,
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(size::META)
                                .text_color(rgb(theme.text.secondary))
                                .child(crate::view::speed_search::label(
                                    row.detail.clone(),
                                    self.picker_query(),
                                    theme,
                                )),
                        )
                        .into_any_element()
                })
                .collect();
            self.picker_children("scratch-list", rows, None, cx)
        };
        Card {
            id: "scratch-card",
            place: Place::Floating {
                remembered: |s| &mut s.recent_files,
                top: theme::space::RECENT_FILES_TOP.0
                    * f32::from(crate::scale::rem_size(self.settings.ui_font_size)),
                size: Some((space::RECENT_FILES, space::RECENT_FILES_LIST)),
            },
            backdrop: true,
            head: div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(space::CARD_PADDING)
                        .py(space::CARD_GAP)
                        .bg(rgb(theme.surface.sunken))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(size::UI)
                        .text_color(rgb(theme.text.primary))
                        .child(ui.text(popup.title).trim_end_matches('…')),
                )
                .child(
                    div()
                        .flex()
                        .mx(space::CARD_GAP)
                        .mt(space::MENU_PADDING)
                        .px(space::CARD_GAP)
                        .h(space::MENU_ROW)
                        .items_center()
                        .rounded(theme::radius::ROW)
                        .bg(rgb(theme.surface.app))
                        .child(self.picker_field(
                            ui.text(popup.placeholder).into(),
                            theme.surface.app,
                            cx,
                        )),
                )
                .into_any_element(),
            rows,
            preview: None,
            foot: Some(
                div()
                    .px(space::CARD_PADDING)
                    .py(space::CARD_GAP)
                    .bg(rgb(theme.surface.sunken))
                    .text_size(size::META)
                    .text_color(rgb(theme.text.secondary))
                    .child(ui.text(if popup.partial {
                        Text::ScratchPartial
                    } else {
                        popup.hint
                    }))
                    .into_any_element(),
            ),
        }
    }
}

use crate::{
    icons,
    root::scratches::{Node, TreeRow},
    view::menu::Target,
};
impl Root {
    pub(crate) fn scratch_tree_row(
        &self,
        row: &TreeRow,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        let node = row.node;
        let folder = row.folder;
        let open = !self.scratches.folded.contains(&node);
        let selected = if focused || self.menu_over(|t| matches!(t, Target::Scratch(_))) {
            self.scratches.selected == Some(node)
        } else {
            matches!(self.active_body(),Some(crate::Body::Scratch{id,..}) if Some(*id)==node.id())
        };
        let palette = icons::Palette::from(theme.kind);
        let base = div()
            .id(format!("scratch-{node:?}"))
            .w_full()
            .h(space::TREE_ROW)
            .flex()
            .items_center()
            .gap(space::TREE_GAP)
            .pl(space::TREE_PADDING + space::TREE_INSET + space::TREE_INDENT * row.depth as f32)
            .pr(space::TREE_PADDING + space::TREE_INSET);
        let active = focused || self.menu_over(|t| t == &Target::Scratch(node));
        super::tree::ground(
            base,
            theme,
            None,
            theme::Selected::of(selected, active),
            theme.surface.app,
        )
        .child(div().flex_none().size(space::CHEVRON).when(folder, |d| {
            d.child(icons::chevron(open).text_color(rgb(theme.text.faint)))
        }))
        .when(node == Node::Repo, |d| {
            d.child(
                icons::toolbar("ui/workspace-git-branch.svg").text_color(rgb(theme.text.secondary)),
            )
        })
        .when(node != Node::Repo, |d| {
            d.child(
                icons::icon(&if folder {
                    icons::for_dir(std::path::Path::new(&row.name), open, palette)
                } else {
                    icons::for_file(&row.icon, palette)
                })
                .flex_none(),
            )
        })
        .child(
            div()
                .flex_1()
                .truncate()
                .text_size(size::UI)
                .text_color(rgb(theme.text.primary))
                .child(row.name.clone()),
        )
        .when(row.pinned, |d| {
            d.child(icons::toolbar("ui/head-pin.svg").text_color(rgb(theme.text.secondary)))
        })
        .when(node == Node::Header, |d| {
            d.child(
                div()
                    .id("scratch-new")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(space::TREE_ROW)
                    .cursor_pointer()
                    .child(icons::toolbar("ui/head-plus.svg").text_color(rgb(theme.text.primary)))
                    .on_click(cx.listener(|root, _, w, cx| {
                        cx.stop_propagation();
                        root.choose_scratch(w, cx);
                    })),
            )
        })
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |r, _, w, cx| {
                r.select_scratch_row(node, w, cx);
                r.note_menu_target(Target::Scratch(node));
            }),
        )
        .on_click(cx.listener(move |r, _, w, cx| {
            cx.stop_propagation();
            r.select_scratch_row(node, w, cx);
            r.scratch_command(
                node,
                if folder {
                    Text::ScratchToggle
                } else {
                    Text::Open
                },
                w,
                cx,
            );
        }))
    }
}
