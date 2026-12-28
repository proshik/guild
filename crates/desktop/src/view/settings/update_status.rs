//! The status column and primary action shared by Updates and the title bar card.
use crate::{
    Root,
    i18n::Text,
    theme,
    update::{
        preparation,
        presentation::{Action, Phase, Status},
        remote,
        runtime::{Failure, Stage},
    },
};
use gpui::{div, prelude::*, relative, rgb};
use guild_session::update::{Channel, Source, transaction};

impl Root {
    pub(crate) fn update_action_label(&self, status: &Status) -> &'static str {
        let phase = status.target.phase;
        self.ui().text(match status.target.action {
            Action::Cancel => Text::Cancel,
            Action::Download => Text::UpdaterDownload,
            Action::Install if self.update_reinstall() => Text::UpdaterReinstall,
            Action::Install => Text::UpdaterRestart,
            Action::Check
                if phase == Phase::Failed(Stage::Check)
                    && self.update_preferences().source == Source::Remote =>
            {
                Text::UpdaterRetryCheck
            }
            Action::Check
                if matches!(
                    phase,
                    Phase::Failed(_) | Phase::Empty | Phase::Unverified | Phase::MissingChoice
                ) =>
            {
                Text::UpdaterCheckAgain
            }
            Action::Check => Text::UpdaterCheck,
            Action::None => return "",
        })
    }

    pub(crate) fn update_status_column(&self, status: &Status) -> gpui::Div {
        let theme = self.theme;
        let phase = status.target.phase;
        let (title, detail) = self.update_status_words(status);
        let ink = match phase {
            Phase::Failed(Stage::Check)
                if matches!(
                    self.update_failure(),
                    Some(Failure::Preparation(preparation::Failure::Missing))
                ) =>
            {
                theme.text.primary
            }
            Phase::Failed(_) | Phase::Unverified => theme.accent.rust,
            Phase::Unsaved | Phase::MissingChoice => theme.accent.brass,
            _ => theme.text.primary,
        };
        let mut column = div()
            .flex_1()
            .min_w(theme::settings::LABEL_MIN)
            .flex()
            .flex_col()
            .gap(theme::space::CARD_GAP)
            .when(phase == Phase::Installed, |row| {
                row.debug_selector(|| "update-installed-status".into())
            })
            .when(phase == Phase::NoNewer, |row| {
                row.debug_selector(|| "update-no-newer-status".into())
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::space::CARD_GAP)
                    .child(div().flex_1().min_w_0().text_color(rgb(ink)).child(title))
                    .when_some(status.transfer, |row, meter| {
                        row.child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.accent.patina))
                                .child(format!("{}%", meter.percent)),
                        )
                    }),
            )
            .when_some(status.transfer, |row, meter| {
                row.child(
                    div()
                        .debug_selector(|| "update-track".into())
                        .w_full()
                        .h(theme::space::PROGRESS_HEIGHT)
                        .bg(theme::settings::rule(theme))
                        .child(
                            div()
                                .debug_selector(|| "update-fill".into())
                                .h_full()
                                .w(relative((meter.bytes as f64 / meter.total as f64) as f32))
                                .bg(rgb(theme.accent.patina)),
                        ),
                )
            })
            .when(!detail.is_empty(), |row| {
                row.child(self.update_detail(detail))
            });
        if self.update_warning().is_some()
            && matches!(
                phase,
                Phase::Available | Phase::Replacement | Phase::NoNewer | Phase::Installed
            )
        {
            column =
                column.child(self.update_detail(self.ui().text(Text::UpdaterRestoreFailed).into()));
        }
        if self.unverified_update_releases() > 0 && phase != Phase::Unverified {
            column =
                column.child(self.update_detail(self.ui().text(Text::UpdaterUnverified).into()));
        }
        column
    }

    fn update_status_words(&self, status: &Status) -> (String, String) {
        use Text::*;
        let ui = self.ui();
        let preferences = self.update_preferences();
        let local = preferences.source == Source::Local;
        let view = self.selected_update();
        let version = view
            .map(|v| v.build.version().unwrap_or(v.build.short()))
            .unwrap_or_default();
        let channel = match preferences.channel {
            Channel::Nightly => "Nightly",
            Channel::Stable => "Stable",
        };
        let text = |key| ui.text(key).to_owned();
        let pair = |title, detail| (text(title), text(detail));
        let named = |key| ui.text(key).replace("{}", version);
        match status.target.phase {
            Phase::Blocked => (text(UpdaterJournalWaiting), String::new()),
            Phase::Checking if local => (text(UpdaterLocalChecking), String::new()),
            Phase::Checking => (
                ui.text(UpdaterChecking).replace("{}", channel),
                text(UpdaterWait),
            ),
            Phase::Restoring => (text(UpdaterRestoring), String::new()),
            Phase::Available => {
                let size = view
                    .and_then(|v| v.archive_bytes)
                    .map(|bytes| format!("{}. ", ui.update_size(bytes)))
                    .unwrap_or_default();
                (
                    named(UpdaterAvailable),
                    size + ui.text(UpdaterAvailableHelp),
                )
            }
            Phase::Preparing => (named(UpdaterPreparing), text(UpdaterSignature)),
            Phase::Waiting => (named(UpdaterPreparing), text(UpdaterWaiting)),
            Phase::Downloading => {
                let meter = status
                    .transfer
                    .expect("download phase requires a signed size");
                (
                    named(UpdaterDownloading),
                    ui.update_received(meter.bytes, meter.total),
                )
            }
            Phase::Verifying => (named(UpdaterVerifying), text(UpdaterVerifyHelp)),
            Phase::Ready => (
                named(UpdaterReady),
                text(if local {
                    UpdaterReadyLocal
                } else {
                    UpdaterReadyHelp
                }),
            ),
            Phase::Unsaved => pair(UpdaterCacheWarning, UpdaterUnsavedHelp),
            Phase::Installing => (text(UpdaterInstalling), String::new()),
            Phase::Cancelled(stage) => pair(
                match stage {
                    Stage::Install => UpdaterInstallCancelled,
                    Stage::Check | Stage::Inspect => UpdaterCheckCancelled,
                    _ => UpdaterDownloadCancelled,
                },
                UpdaterCancelledHelp,
            ),
            Phase::Failed(stage) => {
                let error = self
                    .update_failure()
                    .expect("failed phase requires a result");
                if local
                    && stage == Stage::Check
                    && let Failure::Preparation(reason) = error
                {
                    use preparation::Failure::*;
                    return match reason {
                        Missing => pair(
                            UpdaterLocalMissing,
                            if self.stage_command().is_some() {
                                UpdaterMissingHelp
                            } else {
                                UpdaterUnreadableHelp
                            },
                        ),
                        Incomplete => pair(UpdaterLocalIncomplete, UpdaterIncompleteHelp),
                        Unreadable => pair(UpdaterLocalUnreadable, UpdaterUnreadableHelp),
                        Incompatible => pair(UpdaterLocalIncompatible, UpdaterIncompatibleHelp),
                        Changed => pair(UpdaterChanged, UpdaterInvalidHelp),
                        _ => pair(UpdaterLocalInvalid, UpdaterInvalidHelp),
                    };
                }
                let heading = match stage {
                    Stage::Install => UpdaterInstallFailed,
                    Stage::Check | Stage::Inspect => UpdaterCheckFailed,
                    Stage::Verify => UpdaterVerifyFailed,
                    _ if matches!(error, Failure::Remote(remote::Error::Verification)) => {
                        UpdaterVerifyFailed
                    }
                    _ => UpdaterInterrupted,
                };
                (text(heading), update_error(error, ui))
            }
            Phase::Installed => pair(UpdaterCurrent, UpdaterUpToDate),
            Phase::NoNewer => (
                text(UpdaterNoNewer),
                format!("{}: {version}", ui.text(UpdaterCandidate)),
            ),
            Phase::Empty => (
                ui.text(UpdaterEmpty).replace("{}", channel),
                text(if preferences.channel == Channel::Stable {
                    UpdaterStableHelp
                } else {
                    UpdaterLater
                }),
            ),
            Phase::Unverified => pair(UpdaterVerifyFailed, UpdaterUnverified),
            Phase::MissingChoice => pair(
                UpdaterMissingChoice,
                if self.update_candidates().is_empty() {
                    UpdaterLater
                } else {
                    UpdaterHistoryHelp
                },
            ),
            Phase::Replacement => (
                format!("{}: {version}", ui.text(UpdaterCandidate)),
                text(UpdaterReplacementHelp),
            ),
        }
    }
}

fn update_error(error: &Failure, ui: crate::i18n::Ui) -> String {
    if let Some(notice) = error.installation_notice() {
        return ui.text(notice).into();
    }
    let text = match error {
        Failure::Remote(remote::Error::MissingGh | remote::Error::Access) => {
            Text::UpdaterAccessError
        }
        Failure::Remote(remote::Error::Timeout) => Text::UpdaterTimeout,
        Failure::Unavailable | Failure::Internal => Text::UpdaterUnavailable,
        Failure::Preparation(preparation::Failure::Unreadable) => Text::UpdaterUnreadableHelp,
        Failure::Preparation(preparation::Failure::Changed)
        | Failure::Transaction(transaction::Failure::Changed) => Text::UpdaterChanged,
        Failure::Remote(remote::Error::Network) => Text::UpdaterNetworkError,
        Failure::Remote(remote::Error::RateLimited(_)) => Text::UpdaterRateError,
        Failure::Transaction(transaction::Failure::Storage)
        | Failure::Remote(remote::Error::Storage | remote::Error::Space)
        | Failure::Preparation(preparation::Failure::Storage | preparation::Failure::Space) => {
            Text::UpdaterStorageError
        }
        Failure::Transaction(
            transaction::Failure::MissingAck
            | transaction::Failure::InvalidAck
            | transaction::Failure::Conflict
            | transaction::Failure::Interrupted,
        ) => Text::UpdaterRecoveryError,
        _ => Text::UpdaterVerificationError,
    };
    let mut value = ui.text(text).to_owned();
    if let Failure::Remote(remote::Error::RateLimited(reset)) = error
        && let Some(time) = i64::try_from(*reset)
            .ok()
            .and_then(|n| time::OffsetDateTime::from_unix_timestamp(n).ok())
    {
        value.push_str(&format!(
            "\n{:04}-{:02}-{:02} {:02}:{:02} UTC",
            time.year(),
            time.month() as u8,
            time.day(),
            time.hour(),
            time.minute()
        ));
    }
    value
}
