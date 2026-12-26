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
                .child(ui.text(Text::ScratchNothing))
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
                        .child(
                            crate::icons::icon(&crate::icons::for_file(
                                &row.icon,
                                crate::icons::Palette::from(theme.kind),
                            ))
                            .flex_none(),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(size::UI)
                                .text_color(rgb(theme.text.primary))
                                .child(row.title.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(size::META)
                                .text_color(rgb(theme.text.secondary))
                                .child(row.detail.clone()),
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
                        .text_size(size::CARD_TITLE)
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
                    .text_size(size::META)
                    .text_color(rgb(theme.text.secondary))
                    .child(ui.text(popup.hint))
                    .into_any_element(),
            ),
        }
    }
}
