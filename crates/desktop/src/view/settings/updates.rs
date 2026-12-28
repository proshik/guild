//! Update controls share the same global source owner in both Settings hosts.
use super::choices::Value;
use crate::{
    Root,
    i18n::Text,
    theme,
    update::{
        presentation::{Action, Phase},
        selection,
    },
};
use gpui::{Context, div, prelude::*, rgb};
use guild_session::update::{BuildInfo, PreferenceState, Provenance, Source};
use std::path::PathBuf;
#[derive(Default)]
pub(crate) struct Draft {
    details: bool,
    notes: bool,
    category: Option<guild_session::changelog::Group>,
    notes_scroll: gpui::ScrollHandle,
    focus: std::cell::OnceCell<gpui::FocusHandle>,
    action_focus: std::cell::OnceCell<gpui::FocusHandle>,
    directory: Option<String>,
    invalid: bool,
    picker: Option<gpui::Task<()>>,
}
impl Draft {
    pub(crate) fn discard_directory(&mut self) {
        self.directory = None;
        self.invalid = false;
    }
    pub(crate) fn editing_directory(&self) -> bool {
        self.directory.is_some() || self.invalid
    }
    pub(crate) fn holds_focus(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        self.focus
            .get()
            .is_some_and(|focus| focus.contains_focused(window, cx))
    }
}
impl Root {
    fn commit_update_directory(&mut self, cx: &mut Context<Self>) {
        let Some(value) = self.update_settings.directory.clone() else {
            return;
        };
        if !self.update_source_editable() || self.update_preferences().source != Source::Local {
            return;
        }
        let path = (!value.trim().is_empty()).then(|| PathBuf::from(&value));
        if value.chars().any(char::is_control)
            || path.as_ref().is_some_and(|path| !path.is_absolute())
        {
            self.update_settings.invalid = true;
            cx.notify();
            return;
        }
        let mut preferences = self.update_preferences();
        preferences.local_directory = path;
        self.set_update_preferences(preferences, cx);
        self.update_settings.directory = None;
        self.update_settings.invalid = false;
        cx.notify();
    }
    pub(super) fn update_directory_control(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let preferences = self.update_preferences();
        let enabled = self.update_source_editable();
        let epoch = self.update_source_epoch();
        let model = preferences
            .local_directory
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let value = self.update_settings.directory.clone().unwrap_or(model);
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(theme::space::CARD_GAP)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::space::CARD_GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w(theme::settings::LABEL_MIN)
                            .h(theme::settings::CONTROL)
                            .rounded(theme::radius::ROW)
                            .border_1()
                            .border_color(theme::settings::outline(self.theme))
                            .bg(rgb(self.theme.surface.inset))
                            .debug_selector(|| "update-directory-field".into())
                            .child(
                                crate::text_field::TextField::new(
                                    "update-directory-input",
                                    value,
                                    cx.listener(move |root, value: &String, _, cx| {
                                        if root.update_source_epoch() != epoch
                                            || !root.update_source_editable()
                                        {
                                            return;
                                        }
                                        root.update_settings.directory = Some(value.clone());
                                        root.update_settings.invalid = false;
                                        cx.notify();
                                    }),
                                )
                                .disabled(!enabled)
                                .padded()
                                .vertical_scroll()
                                .placeholder(crate::short_path(&self.updater_default_directory()))
                                .on_blur(
                                    cx.listener(|root, _, _, cx| root.commit_update_directory(cx)),
                                )
                                .on_key(cx.listener(
                                    |root, event: &gpui::KeyDownEvent, window, cx| {
                                        match event.keystroke.key.as_str() {
                                            "enter" => {
                                                root.commit_update_directory(cx);
                                                cx.stop_propagation();
                                            }
                                            "escape" => {
                                                root.update_settings.directory = None;
                                                root.update_settings.invalid = false;
                                                window.focus(&root.focus, cx);
                                                cx.notify();
                                                cx.stop_propagation();
                                            }
                                            "tab" => {
                                                if event.keystroke.modifiers.shift {
                                                    window.focus_prev(cx);
                                                } else {
                                                    window.focus_next(cx);
                                                }
                                            }
                                            _ => {}
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(
                        setting_button(
                            self.theme,
                            "update-directory-browse",
                            self.ui().text(Text::ScopedChoose).into(),
                            false,
                        )
                        .debug_selector(|| "update-directory-browse".into())
                        .disabled(!enabled)
                        .on_click(cx.listener(move |root, _, _, cx| {
                            if root.update_source_epoch() != epoch
                                || !root.update_source_editable()
                                || root
                                    .update_settings
                                    .picker
                                    .as_ref()
                                    .is_some_and(|task| !task.is_ready())
                            {
                                return;
                            }
                            let selected = root.update_source_epoch();
                            let draft = root.update_settings.directory.clone();
                            let chosen = cx.prompt_for_paths(gpui::PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: None,
                            });
                            root.update_settings.picker = Some(cx.spawn(async move |root, cx| {
                                let Ok(Ok(Some(paths))) = chosen.await else {
                                    return;
                                };
                                let Some(path) = paths.into_iter().next() else {
                                    return;
                                };
                                let _ = root.update(cx, |root, cx| {
                                    if root.update_source_epoch() != selected
                                        || root.update_settings.directory != draft
                                        || !root.update_source_editable()
                                    {
                                        return;
                                    }
                                    let Some(value) = path.to_str() else {
                                        root.update_settings.invalid = true;
                                        cx.notify();
                                        return;
                                    };
                                    root.update_settings.directory = Some(value.to_owned());
                                    root.commit_update_directory(cx);
                                });
                            }));
                        })),
                    ),
            )
            .when(self.update_settings.invalid, |row| {
                row.child(self.update_detail(self.ui().text(Text::UpdaterAbsolutePath).into()))
            })
            .child(self.update_detail(self.ui().text(Text::UpdaterDirectoryHint).into()))
            .into_any_element()
    }
    fn stage_row(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = self.ui();
        let epoch = self.update_source_epoch();
        let mut row = self.update_row();
        if let Some(command) = self.stage_command() {
            let expected = command.to_owned();
            row = row
                .child(
                    div()
                        .flex_1()
                        .min_w(theme::settings::LABEL_MIN)
                        .flex()
                        .flex_col()
                        .gap(theme::space::CARD_GAP)
                        .child(ui.text(Text::UpdaterRun))
                        .child(
                            div()
                                .w_full()
                                .overflow_hidden()
                                .font_family(self.code_font.clone())
                                .text_size(theme::size::META)
                                .text_color(rgb(self.theme.text.secondary))
                                .child(command.to_owned()),
                        )
                        .child(self.update_detail(ui.text(Text::UpdaterPair).into())),
                )
                .child(
                    setting_button(
                        self.theme,
                        format!("update-stage-copy-{}", epoch.unwrap_or_default()),
                        ui.text(Text::UpdaterCopy).into(),
                        false,
                    )
                    .debug_selector(|| "update-stage-copy".into())
                    .on_click(cx.listener(move |root, _, _, cx| {
                        if root.update_source_epoch() == epoch
                            && root.stage_command() == Some(expected.as_str())
                        {
                            root.probe_stage_command(true, cx);
                        }
                    })),
                );
        } else {
            row = row.child(
                self.update_detail(
                    ui.text(
                        if self.update_settings.editing_directory()
                            || !self.update_ready_to_check()
                            || self.stage_probe_pending()
                        {
                            Text::UpdaterPair
                        } else {
                            Text::UpdaterUnsafe
                        },
                    )
                    .into(),
                ),
            );
        }
        row.into_any_element()
    }
    pub(in crate::view) fn update_detail(&self, value: String) -> gpui::AnyElement {
        div()
            .min_w_0()
            .text_size(theme::size::META)
            .text_color(rgb(self.theme.text.secondary))
            .child(value)
            .into_any_element()
    }
    fn update_card_row(
        &self,
        title: Text,
        description: String,
        control: gpui::AnyElement,
    ) -> gpui::AnyElement {
        self.update_row()
            .child(
                div()
                    .flex_1()
                    .min_w(theme::settings::LABEL_MIN)
                    .flex()
                    .flex_col()
                    .gap(theme::space::CARD_GAP)
                    .child(self.ui().text(title))
                    .child(self.update_detail(description)),
            )
            .child(control)
            .into_any_element()
    }
    fn update_row(&self) -> gpui::Div {
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::space::CARD_INNER_GAP)
            .p(theme::space::CARD_PADDING)
            .border_b_1()
            .border_color(theme::settings::rule(self.theme))
    }
    fn update_build_detail(&self, info: &BuildInfo) -> String {
        let producer = self.ui().text(match info.provenance {
            Provenance::Local => Text::UpdaterLocalProducer,
            Provenance::GithubActions => Text::UpdaterCiProducer,
        });
        let built = i64::try_from(info.built)
            .ok()
            .and_then(|n| time::OffsetDateTime::from_unix_timestamp(n).ok())
            .map(|t| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02} UTC",
                    t.year(),
                    t.month() as u8,
                    t.day(),
                    t.hour(),
                    t.minute()
                )
            })
            .unwrap_or_else(|| "—".into());
        format!("{producer} · {built}\n{}\n{}", info.commit, info.build_id)
    }
    pub(super) fn update_status_control(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let ui = self.ui();
        let ready = self.update_ready_to_check();
        let busy = self.update_installing();
        let mut rows = Vec::new();
        match self.update_preference_status() {
            Some(selection::Status::Ready) => {}
            Some(selection::Status::Failed) => {
                rows.push(self.update_detail(ui.text(Text::UpdaterSaveFailed).into()));
                rows.push(
                    setting_button(
                        self.theme,
                        "update-preference-retry",
                        ui.text(Text::ScopedRetry).into(),
                        false,
                    )
                    .on_click(cx.listener(|root, _, _, cx| {
                        root.retry_update_preferences(cx);
                    }))
                    .into_any_element(),
                );
            }
            Some(selection::Status::Recovery(PreferenceState::Recovery {
                operation_id,
                old,
                requested,
                ..
            })) => {
                let operation_id = *operation_id;
                rows.push(self.update_detail(format!(
                    "{}\n{} / {} → {} / {}",
                    ui.text(Text::UpdaterPreferenceRecovery),
                    old.source.name(),
                    old.channel.name(),
                    requested.source.name(),
                    requested.channel.name()
                )));
                rows.push(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(theme::space::CARD_GAP)
                        .children(
                            [
                                (true, Text::UpdaterKeepRequested),
                                (false, Text::UpdaterKeepPrevious),
                            ]
                            .into_iter()
                            .map(|(keep, text)| {
                                setting_button(
                                    self.theme,
                                    if keep {
                                        "update-keep-requested"
                                    } else {
                                        "update-keep-previous"
                                    },
                                    ui.text(text).into(),
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |root, _, _, cx| {
                                        root.resolve_update_preferences(operation_id, keep, cx);
                                    },
                                ))
                            }),
                        )
                        .into_any_element(),
                );
            }
            Some(selection::Status::Saving | selection::Status::Resolving) => {
                rows.push(self.update_detail(ui.text(Text::UpdaterSaving).into()))
            }
            _ => rows.push(self.update_detail(ui.text(Text::UpdaterLoading).into())),
        }
        if let Some(receipt) = self.update_recovery() {
            let waiting = self.update_recovery_waiting();
            rows.push(
                self.update_detail(
                    ui.text(if waiting {
                        Text::UpdaterJournalWaiting
                    } else if receipt.phase()
                        == guild_session::update::transaction::Phase::Acknowledged
                    {
                        Text::UpdaterCleanupRecovery
                    } else {
                        Text::UpdaterRecoveryError
                    })
                    .into(),
                ),
            );
            rows.push(self.update_detail(format!(
                "{}: {}\n{}: {}",
                ui.text(Text::UpdaterDestination),
                receipt.destination().display(),
                ui.text(Text::UpdaterPrevious),
                receipt.previous_path().display()
            )));
            if !waiting && let Some(command) = self.update_recovery_command() {
                rows.push(self.update_detail(ui.text(Text::UpdaterRecoveryHelp).into()));
                rows.push(self.update_detail(command.clone()));
                rows.push(
                    setting_button(
                        self.theme,
                        "update-copy-recovery",
                        ui.text(Text::UpdaterCopyRecovery).into(),
                        false,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()))
                    }))
                    .into_any_element(),
                );
            }
        }
        if self.update_recovery_failure().is_some() {
            rows.push(self.update_detail(ui.text(Text::UpdaterRecoveryError).into()));
            rows.push(
                setting_button(
                    self.theme,
                    "update-journal-retry",
                    ui.text(Text::ScopedRetry).into(),
                    false,
                )
                .on_click(cx.listener(|root, _, _, cx| root.retry_update_recovery(cx)))
                .into_any_element(),
            );
        }
        let status = self.update_presentation();
        let target = status.target.clone();
        let active = self.update_checking() || self.update_downloading() || busy;
        let reinstall = self.update_reinstall();
        let replaceable = matches!(target.action, Action::Download | Action::Install);
        let mut status_row = self.update_row();
        if target.phase == Phase::Blocked && !rows.is_empty() {
            status_row = status_row.child(
                div()
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::space::CARD_GAP)
                    .children(rows),
            );
        } else {
            status_row = status_row.child(self.update_status_column(&status));
            let id = match target.action {
                Action::None => None,
                Action::Cancel => Some("update-cancel"),
                Action::Check => Some("update-check"),
                Action::Download | Action::Install => Some("update-install"),
            };
            if let Some(id) = id {
                status_row = status_row.child(
                    setting_button(
                        self.theme,
                        target.control_id(id),
                        self.update_action_label(&status).into(),
                        false,
                    )
                    .track_focus(
                        self.update_settings
                            .action_focus
                            .get_or_init(|| cx.focus_handle()),
                    )
                    .debug_selector(move || id.into())
                    .on_click(cx.listener(move |root, _, window, cx| {
                        root.activate_update(&target, window, cx)
                    })),
                );
            }
        }
        let installed = self
            .running_update_info()
            .map(|info| {
                let build = crate::update::Build::from(info);
                build.version().unwrap_or(build.short()).to_owned()
            })
            .or_else(|| {
                self.running_update_build()
                    .map(|build| build.version().unwrap_or(build.short()).to_owned())
            })
            .unwrap_or_else(|| "—".into());
        let preferences = self.update_preferences();
        let local = preferences.source == Source::Local;
        let mut rows = vec![
            self.update_card_row(
                Text::UpdaterCurrentVersion,
                installed,
                self.update_detail(ui.text(Text::UpdaterInstalled).into()),
            ),
            self.update_card_row(
                Text::UpdaterSource,
                ui.text(if local {
                    Text::UpdaterLocalHint
                } else {
                    Text::UpdaterSourceHint
                })
                .into(),
                self.settings_choice(
                    "setting-update-source",
                    Value::UpdateSource(preferences.source),
                    cx,
                ),
            ),
        ];
        if local {
            rows.push(
                self.update_row()
                    .flex_col()
                    .flex_nowrap()
                    .items_start()
                    .gap(theme::space::CARD_GAP)
                    .child(ui.text(Text::UpdaterDirectory))
                    .child(self.update_directory_control(cx))
                    .into_any_element(),
            );
            rows.push(self.stage_row(cx));
        } else {
            rows.push(self.update_card_row(
                Text::UpdaterChannel,
                ui.text(Text::UpdaterChannelHint).into(),
                self.settings_choice(
                    "setting-update-channel",
                    Value::UpdateChannel(preferences.channel),
                    cx,
                ),
            ));
        }
        rows.push(status_row.into_any_element());
        if let Some(view) = self.selected_update().filter(|view| !view.notes.is_empty()) {
            rows.push(
                div()
                    .w_full()
                    .border_b_1()
                    .border_color(theme::settings::rule(self.theme))
                    .child(
                        disclosure_row(
                            self.theme,
                            "update-notes-toggle",
                            ui.text(Text::UpdaterNotes).into(),
                            self.update_settings.notes,
                        )
                        .debug_selector(|| "update-notes-toggle".into())
                        .on_click(cx.listener(|root, _, _, cx| {
                            root.update_settings.notes = !root.update_settings.notes;
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            );
            if self.update_settings.notes {
                let notes = self.update.staged_notes();
                let selected =
                    crate::view::release_notes::selected(notes, self.update_settings.category);
                let mut body = div()
                    .debug_selector(|| "update-notes-body".into())
                    .w_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::space::CARD_PADDING)
                    .p(theme::space::CARD_PADDING)
                    .border_b_1()
                    .border_color(theme::settings::rule(self.theme));
                if !notes.is_empty() {
                    let root = cx.entity().downgrade();
                    body = body.child(crate::view::release_notes::categories(
                        notes,
                        selected,
                        self.theme,
                        ui,
                        "update-notes",
                        move |group| {
                            let root = root.clone();
                            Box::new(move |_, _, cx| {
                                let _ = root.update(cx, |root, cx| {
                                    root.update_settings.category = Some(group);
                                    root.update_settings
                                        .notes_scroll
                                        .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
                                    cx.notify();
                                });
                            })
                        },
                    ));
                }
                body = body.child(
                    crate::view::release_notes::scroll_content(
                        "settings-notes-scroll",
                        &self.update_settings.notes_scroll,
                        crate::view::release_notes::content(
                            notes,
                            selected,
                            &view.notes,
                            self.theme,
                            "update-notes",
                        ),
                        self.theme,
                        crate::scale::rem_size(self.settings.ui_font_size),
                        gpui::rems(0.),
                    )
                    .h(theme::space::WHATS_NEW_LIST),
                );
                rows.push(body.into_any_element());
            }
        }
        rows.push(
            disclosure_row(
                self.theme,
                "update-details-toggle",
                ui.text(Text::UpdaterDetails).into(),
                self.update_settings.details,
            )
            .debug_selector(|| "update-details-toggle".into())
            .on_click(cx.listener(|root, _, _, cx| {
                root.update_settings.details = !root.update_settings.details;
                cx.notify();
            }))
            .into_any_element(),
        );
        if self.update_settings.details {
            let mut details = div()
                .id("update-technical-details")
                .debug_selector(|| "update-technical-details".into())
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::space::CARD_GAP);
            // Deliberate rollback/rebuild/reinstall remains reachable without a newer offer.
            if ready
                && !active
                && !replaceable
                && self.selected_update().is_some()
                && self.update_failure().is_none()
            {
                let expected = self.update_presentation().target;
                details = details.child(
                    setting_button(
                        self.theme,
                        expected.control_id("update-replace"),
                        ui.text(if !self.update_download_ready() {
                            Text::UpdaterDownload
                        } else if reinstall {
                            Text::UpdaterReinstall
                        } else {
                            Text::UpdaterRestart
                        })
                        .into(),
                        false,
                    )
                    .on_click(cx.listener(move |root, _, window, cx| {
                        if root.update_presentation().target == expected {
                            root.apply_source_update(reinstall, window, cx);
                        }
                    })),
                );
            }
            let mut technical = div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::space::CARD_GAP)
                .p(theme::space::CARD_PADDING);
            if self.update_preferences().source == Source::Remote {
                technical =
                    technical.child(self.update_detail(ui.text(Text::UpdaterPublicHelp).into()));
            }
            if let Some(info) = self.running_update_info() {
                technical = technical.child(self.update_detail(format!(
                    "{}\n{}",
                    ui.text(Text::UpdaterInstalled),
                    self.update_build_detail(info)
                )));
            } else {
                technical =
                    technical.child(self.update_detail(ui.text(Text::UpdaterLegacyInfo).into()));
            }
            if let Some(view) = self.selected_update() {
                technical = technical.child(self.update_detail(view.build.label()));
                if let Some(info) = &view.info {
                    technical = technical.child(self.update_detail(self.update_build_detail(info)));
                }
            }
            if self.update_candidates().len() > 1
                || (self.selected_update().is_none() && !self.update_candidates().is_empty())
            {
                technical =
                    technical.child(self.update_detail(ui.text(Text::UpdaterHistory).into()));
                for (index, view) in self.update_candidates().iter().enumerate() {
                    let identity = view.identity.clone();
                    let expected = self.update_presentation().target;
                    technical = technical.child(
                        setting_button(
                            self.theme,
                            expected.control_id(&format!("update-history-{index}")),
                            view.build.artifact_label(view.info.as_ref()),
                            self.selected_update()
                                .is_some_and(|selected| selected.identity == identity),
                        )
                        .w_full()
                        .min_w_0()
                        .justify_start()
                        .disabled(active || !ready)
                        .on_click(cx.listener(move |root, _, _, cx| {
                            if root.update_presentation().target == expected {
                                root.select_update(&identity, cx);
                            }
                        }))
                        .into_any_element(),
                    );
                }
            }
            rows.push(details.child(technical).into_any_element());
        }
        div()
            .track_focus(
                self.update_settings
                    .focus
                    .get_or_init(|| cx.focus_handle().tab_stop(false)),
            )
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }
}
// Native buttons provide Enter/Space activation and visible focus for disclosures.
fn setting_button(
    palette: theme::Theme,
    id: impl Into<gpui::ElementId>,
    label: String,
    on: bool,
) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.clone())
        .min_h(theme::settings::CONTROL)
        .px(theme::space::CARD_GAP)
        .rounded(theme::radius::ROW)
        .border_1()
        .border_color(theme::settings::outline(palette))
        .bg(if on {
            rgb(palette.surface.raised).into()
        } else {
            gpui::transparent_black()
        })
        .text_color(rgb(if on {
            palette.accent.patina
        } else {
            palette.text.primary
        }))
        .text_size(theme::size::BODY)
        .hover(|style| style.bg(theme::control_hover(palette, palette.surface.inset)))
        .focus(|style| style.border_color(rgb(palette.accent.patina)))
        .child(label)
}

// Keep native activation and focus while sharing the two disclosure rows' geometry.
fn disclosure_row(
    palette: theme::Theme,
    id: impl Into<gpui::ElementId>,
    label: String,
    expanded: bool,
) -> gpui_kit::base::Button {
    gpui_kit::base::Button::new(id)
        .accessibility_label(label.clone())
        .w_full()
        .min_h(theme::settings::CONTROL)
        .px(theme::space::CARD_PADDING)
        .border_1()
        .border_color(gpui::transparent_black())
        .rounded_none()
        .bg(gpui::transparent_black())
        .text_size(theme::size::BODY)
        .text_color(rgb(palette.text.primary))
        .justify_start()
        .hover(|style| style.bg(theme::control_hover(palette, palette.surface.inset)))
        .focus(|style| style.border_color(rgb(palette.accent.patina)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::space::CARD_GAP)
                .child(
                    div()
                        .flex_none()
                        .size(theme::space::ICON)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            crate::icons::chevron(expanded).text_color(rgb(palette.text.secondary)),
                        ),
                )
                .child(label),
        )
}
