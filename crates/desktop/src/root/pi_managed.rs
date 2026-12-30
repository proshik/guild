//! The disk half of a managed Pi launch, called by the window off its UI thread.

use gpui::AppContext as _;
use guild_session::{SessionId, command::Answer};
pub use guild_terminal::terminal::pi_managed::{BindingAuthority, ManagedPi, PiLaunch, PiSource};
use std::{
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::mpsc::Sender,
    time::Duration,
};
use uuid::Uuid;

pub(crate) use guild_terminal::terminal::pi_options::LaunchOptions;

pub(crate) struct PreparedPi {
    pub managed: ManagedPi,
    pub session: SessionId,
    pub launch: PiLaunch,
    pub require_guarded: bool,
    pub(super) reply: Option<Sender<Answer>>,
}

impl PreparedPi {
    pub(super) fn prepare(
        session: SessionId,
        cwd: &Path,
        source: PiSource,
    ) -> Result<Self, String> {
        if matches!(source, PiSource::Restore(_))
            && !crate::terminal::retiring::wait_gone(&session.to_string(), Duration::from_secs(3))
        {
            return Err("The Pi session is still closing its previous process.".into());
        }
        let managed = ManagedPi::open(&crate::paths::state_dir())?;
        let launch = managed.prepare(session, cwd, source)?;
        Ok(Self {
            managed,
            session,
            launch,
            require_guarded: false,
            reply: None,
        })
    }
    /// Grant exec to the exact PTY peer, then keep its binding door alive.
    pub(crate) fn run(
        self,
        pid: u32,
        owner: std::sync::Weak<BindingAuthority>,
        stop: UnixStream,
        timeout: Duration,
    ) -> Result<(), String> {
        let reply = self.reply;
        let session = self.session;
        let cwd = self.launch.cwd.clone();
        self.launch.run(
            self.managed,
            session,
            pid,
            owner,
            stop,
            timeout,
            |granted| {
                if let Some(reply) = reply {
                    let answer = match granted {
                        Ok(()) => Answer::Resumed {
                            session: session.to_string(),
                            worktree: cwd,
                        },
                        Err(because) => Answer::Refused {
                            because: because.clone(),
                        },
                    };
                    let _ = reply.send(answer);
                }
            },
        )?;
        Ok(())
    }
}

impl crate::Root {
    pub(super) fn check_managed_pi_launch(&self, session: SessionId) -> Result<(), String> {
        LaunchOptions::configured(&self.session_launch_settings(session)).map(drop)
    }

    pub(super) fn pending_pi_body(
        &mut self,
        session: SessionId,
        cwd: PathBuf,
        first: Option<String>,
        source: PiSource,
        prepared: Option<PreparedPi>,
        cx: &mut gpui::Context<Self>,
    ) -> crate::Body {
        if let Err(error) = super::server::require_embedded(cx) {
            return crate::Body::Broken {
                session,
                reason: error.to_string(),
            };
        }
        if prepared.is_none() {
            if let Err(reason) = self.check_managed_pi_launch(session) {
                return crate::Body::Broken { session, reason };
            }
            if !self.pi_launching.insert(session) {
                return crate::Body::Broken {
                    session,
                    reason: "This Pi session already has a pending launch.".into(),
                };
            }
        }
        let ticket = Uuid::new_v4();
        let work = cx.background_spawn(async move {
            prepared.map_or_else(|| PreparedPi::prepare(session, &cwd, source), Ok)
        });
        cx.spawn(async move |root, cx| {
            let prepared = work.await;
            let _ = root.update(cx, |root, cx| {
                root.finish_pi_body(session, ticket, first, prepared, cx)
            });
        })
        .detach();
        crate::Body::PendingPi {
            session,
            ticket,
            focus: cx.focus_handle(),
        }
    }

    fn finish_pi_body(
        &mut self,
        session: SessionId,
        ticket: Uuid,
        first: Option<String>,
        prepared: Result<PreparedPi, String>,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::Body;
        self.pi_launching.remove(&session);
        let reply = prepared
            .as_ref()
            .ok()
            .and_then(|prepared| prepared.reply.clone());
        let refused = || Answer::Refused {
            because: "The Pi tab was closed before the launch completed.".into(),
        };
        let Some((index, pane)) = self.tabs.iter().enumerate().find_map(|(index, tab)| {
            tab.panes.find(|body| matches!(body, Body::PendingPi { ticket: pending, .. } if *pending == ticket))
                .map(|pane| (index, pane))
        }) else {
            if let Some(reply) = reply { let _ = reply.send(refused()); }
            return;
        };
        let Some(record) = self.desk.session(session) else {
            if let Some(reply) = reply {
                let _ = reply.send(refused());
            }
            return;
        };
        let new_body = match prepared {
            Ok(prepared) => {
                let cwd = prepared.launch.cwd.clone();
                // The reservation chooses the only allowed native argv.
                let conversation = prepared.launch.conversation();
                Body::open_prepared(
                    session,
                    record.runs,
                    &cwd,
                    Some(conversation),
                    &self.session_launch_settings(session),
                    self.theme,
                    self.ide_port(),
                    self.hook_launch(),
                    first,
                    record.launch_selection.as_ref(),
                    &self.start_size,
                    Some(prepared),
                    cx,
                )
            }
            Err(reason) => Body::Broken { session, reason },
        };
        if let Body::Broken { reason, .. } = &new_body {
            self.warn(reason.clone());
            if let Some(reply) = reply {
                let _ = reply.send(Answer::Refused {
                    because: reason.clone(),
                });
            }
        }
        let tab = &mut self.tabs[index];
        if let Some(Body::PendingPi { focus, .. }) = tab.panes.take(pane) {
            self.closed_focus.push(focus);
        }
        let _ = tab.panes.fill(pane, new_body);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_refuses_legacy_records_and_can_retry_an_ungranted_reservation() {
        let state = tempfile::tempdir().unwrap();
        let managed = ManagedPi::open(state.path()).unwrap();
        let session = SessionId::new();

        assert!(
            managed
                .prepare(session, state.path(), PiSource::Restore(None))
                .is_err()
        );

        let cancelled = managed
            .prepare(session, state.path(), PiSource::Fresh)
            .unwrap();
        assert!(
            managed
                .prepare(session, state.path(), PiSource::Fresh)
                .is_err(),
            "a second coordinator cannot steal an in-flight launch before its child starts"
        );
        let retired_directory = cancelled.directory.clone();
        let retired_runtime = cancelled.gate.runtime();
        drop(cancelled);

        let retry = managed
            .prepare(session, state.path(), PiSource::Fresh)
            .unwrap();
        assert_ne!(retry.gate.runtime(), retired_runtime);
        assert_ne!(retry.directory, retired_directory);
        assert!(retired_directory.is_dir());
        assert!(
            managed
                .prepare(session, state.path(), PiSource::Restore(None))
                .is_err()
        );
        assert_eq!(retry.session_args()[2], "--session-id");
    }
}
