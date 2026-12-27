//! Watching what the sessions are doing, and recording it.

use gpui::Context;

use crate::Body;
use crate::PROBE;
use crate::Root;
use crate::closed::ClosedTab;
use crate::paths;
use guild_session::Conversation;
use guild_session::Resumption;
use guild_session::SessionId;
use guild_session::continuation;
use guild_session::resumption;
use guild_session::transcript;
use std::time::Instant;

impl Root {
    /// Reopens preserve this session's captured policy without changing global settings.
    pub(crate) fn session_launch_settings(&self, id: SessionId) -> guild_session::Settings {
        let mut settings = self.settings.clone();
        if let Some(policy) = self.desk.session(id).and_then(|r| r.launch_permission) {
            settings.permission_mode = policy;
        }
        settings
    }

    /// Only one transcript batch can own offsets at a time. A replacement
    /// runtime may legitimately inherit both the tab and the conversation.
    pub(crate) fn sync_from_views(&mut self, cx: &mut Context<Root>) {
        self.probe_in(paths::claude_projects_dir(), cx);
    }

    fn probe_in(&mut self, projects: std::path::PathBuf, cx: &mut Context<Self>) {
        if self.transcript_probe.is_some() {
            return;
        }
        let mut requests = Vec::new();
        let now = Instant::now();
        for _ in 0..self.tabs.len() {
            self.probe_cursor %= self.tabs.len();
            let tab = &mut self.tabs[self.probe_cursor];
            self.probe_cursor += 1;
            if now.duration_since(tab.last_probe) < PROBE {
                continue;
            }
            tab.last_probe = now;
            for body in tab.bodies() {
                let Body::Terminal { session, view, .. } = body else {
                    continue;
                };
                let Some(record) = self.desk.session(*session).filter(|s| s.runs.is_claude())
                else {
                    continue;
                };
                requests.push((
                    view.entity_id(),
                    *session,
                    record.transcript_offset,
                    !record.had_turn,
                    record.topic.is_none(),
                    record.server_admission,
                    record.server_runtime.clone(),
                    self.transcript_paths.get(session).cloned(),
                ));
            }
            // Keep a split tab together; resume the round at the next tab.
            if requests.len() >= 16 {
                break;
            }
        }
        if requests.is_empty() {
            return;
        }
        self.transcript_probe = Some(cx.spawn(async move |root, cx| {
            let replies = cx
                .background_executor()
                .spawn(async move {
                    requests
                        .into_iter()
                        .filter_map(
                            |(
                                view,
                                session,
                                offset,
                                need_turn,
                                need_topic,
                                admission,
                                runtime,
                                cached,
                            )| {
                                let path = cached.filter(|path| path.is_file()).or_else(|| {
                                    transcript::path(&projects, &session.to_string())
                                })?;
                                let turn = need_turn && transcript::conversation_at(&path);
                                let topic = need_topic.then(|| transcript::name(&path)).flatten();
                                let usage = transcript::usage_since(&path, offset)
                                    .filter(|(_, next)| *next != offset);
                                Some((
                                    view, session, offset, admission, runtime, turn, topic, usage,
                                    path,
                                ))
                            },
                        )
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = root.update(cx, |root, cx| {
                root.transcript_probe = None;
                if replies.is_empty() {
                    return;
                }
                let live: std::collections::HashSet<_> = root
                    .tabs
                    .iter()
                    .flat_map(crate::Tab::bodies)
                    .filter_map(|body| match body {
                        Body::Terminal { view, session, .. } => Some((view.entity_id(), *session)),
                        _ => None,
                    })
                    .collect();
                let mut changed = false;
                for (view, session, offset, admission, runtime, turn, topic, usage, path) in replies
                {
                    let Some(record) = root.desk.session(session) else {
                        continue;
                    };
                    if !live.contains(&(view, session))
                        || !record.open
                        || record.server_runtime != runtime
                        || record.server_admission != admission
                        || record.transcript_offset != offset
                    {
                        continue;
                    }
                    root.transcript_paths.insert(session, path);
                    let turn = turn && !record.had_turn;
                    if record.topic.is_none()
                        && let Some(topic) = topic
                    {
                        root.desk.name_session(session, topic);
                        changed = true;
                    }
                    if turn {
                        root.desk.mark_turn(session);
                        changed = true;
                    }
                    if let Some((usage, next)) = usage {
                        root.desk.record_usage(session, usage, next);
                        changed = true;
                    }
                }
                if changed {
                    root.write();
                    cx.notify();
                }
            });
        }));
    }

    /// Put away the session a closing tab or pane was watching, and
    /// remember it with `area` — where it was closed from — so that
    /// `cmd-shift-t` brings it back there (M12.8).
    pub(crate) fn retire_session(&mut self, id: SessionId, area: Option<guild_session::AreaId>) {
        self.transcript_paths.remove(&id);
        self.started_as.retain(|_, now| *now != id);
        if self
            .desk
            .session(id)
            .is_some_and(|r| r.runs.harness() == Some(guild_session::HarnessKind::Claude))
            && transcript::has_conversation(&paths::claude_projects_dir(), &id.to_string())
        {
            self.desk.mark_turn(id);
        }

        // What it takes to bring this tab back, before the record is
        // gone: a shell is forgotten below, and after that there is
        // nothing left to say what was closed.
        let Some(record) = self.desk.session(id) else {
            return;
        };
        let seat = guild_session::Seat {
            workspace: record.workspace,
            project: record.project,
        };
        let pi = record.runs.harness() == Some(guild_session::HarnessKind::Pi);
        let (workspace, closing) = (record.workspace, ClosedTab::closing(record));
        if pi {
            self.refresh_pi_history();
        }
        let forgotten = closing.session().is_none();
        // A tab of a workspace not restored is on disk alone (GLD-058).
        self.forget_behind(seat, id);
        self.closed.push_from(workspace, area, closing);

        // A closed shell is forgotten at once rather than living until
        // the next restart: there is nowhere to return to, and a "no
        // conversation" row in the list would promise otherwise.
        if forgotten {
            self.desk.remove_session(id);
        } else {
            self.desk.close_session(id);
        }
    }

    /// How to bring a record back into a tab — the one question a
    /// restart's restore and every reopen ask (`resumption` answers it):
    /// `Some(conversation)` to run, `Some(None)` for a shell, which comes
    /// back new, and `None` when nothing can revive it and the record is
    /// forgotten.
    ///
    /// For Claude the disk decides, not the `had_turn` flag: that flag is
    /// set while the application is watching, and the window may have
    /// been closed earlier.
    ///
    /// The forgetting cost a dead tab. `claude` creates the transcript
    /// file as soon as a session starts, before the first message; it
    /// considers such an id taken (`Error: Session ID … is already in
    /// use`), yet there is nothing to continue there (`No conversation
    /// found`). Nothing can revive it, so the record is forgotten.
    pub(crate) fn continue_or_forget(&mut self, id: SessionId) -> Option<Option<Conversation>> {
        if let Some(conversation) = self.desk.session(id).and_then(|record| {
            crate::hooks::identity::recover(&crate::hooks::identity::directory(), record)
        }) {
            // A hook cannot transfer another record's conversation or provenance.
            let held = self.desk.sessions().any(|record| {
                record.id != id
                    && record.runs.harness() == Some(guild_session::HarnessKind::Codex)
                    && record.harness_session.as_deref() == Some(conversation.as_str())
            });
            if !held {
                self.desk.record_harness_session(id, conversation);
                // The caller saves after restoring the complete tab layout.
            }
        }
        let record = self.desk.session(id)?;
        if matches!(record.runs, guild_session::Runs::Pi(_)) {
            return None;
        }
        let key = id.to_string();
        let claude = || {
            let projects = paths::claude_projects_dir();
            continuation(
                transcript::has_conversation(&projects, &key),
                transcript::is_id_taken(&projects, &key),
            )
        };

        match resumption(record.runs, &key, record.harness_session.as_deref(), claude) {
            Resumption::Continue(conversation) => Some(Some(conversation)),
            Resumption::Fresh | Resumption::Unidentified => Some(None),
            Resumption::Forget => {
                tracing::info!(session = %key, "session cannot be restored, forgetting it");
                self.desk.remove_session(id);
                None
            }
        }
    }

    /// Keep the unidentified record, but let this pane choose from history.
    pub(crate) fn choose_conversation(
        &mut self,
        tab: crate::TabId,
        pane: guild_session::PaneId,
        window: &mut gpui::Window,
        cx: &mut Context<Root>,
    ) {
        let Some(open) = self.tabs.iter().find(|open| open.id == tab) else {
            return;
        };
        let Some(Body::Broken { session, .. }) = open.panes.body_of(pane) else {
            return;
        };
        let session = *session;
        let area = open.area;
        if !self.desk.session(session).is_some_and(|r| {
            matches!(r.runs, guild_session::Runs::Codex(_))
                && r.harness_session.as_deref().is_none_or(str::is_empty)
        }) {
            return;
        }
        self.focus_area(area, cx);
        self.focus_pane(tab, pane, cx);
        self.tabs
            .iter_mut()
            .find(|open| open.id == tab)
            .unwrap()
            .panes
            .take(pane);
        self.retire_session(session, Some(area));
        self.poll_start(cx);
        self.focusing_front = true;
        self.refocus(window, cx);
        self.save();
        cx.notify();
    }

    /// How many sessions are running right now — every pane's.
    pub fn running_sessions(&self) -> usize {
        self.tabs
            .iter()
            .flat_map(crate::Tab::bodies)
            .filter(|body| matches!(body, Body::Terminal { .. }))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::view::{Look, open_job};
    use gpui::{AppContext, TestAppContext};
    #[gpui::test]
    fn late_transcript_reply_cannot_charge_a_new_offset(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let repo = projects.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut desk = guild_session::Desk::default();
        let project = desk.open_in(desk.active_workspace(), &repo);
        let seat = guild_session::Seat {
            project,
            workspace: desk.active_workspace(),
        };
        let mut record = guild_session::SessionRecord::new(
            "fixture".into(),
            seat,
            repo.clone(),
            guild_session::Runs::Claude(guild_session::SessionMode::Terminal),
        );
        record.transcript_offset = 4096;
        let session = desk.add_session(record);
        let root = cx.new(|cx| Root::diagnostic(desk, dir.path().into(), cx));
        let contents = concat!(
            r#"{"type":"assistant","message":{"usage":{"input_tokens":21}}}"#,
            "\n"
        );
        std::fs::write(repo.join(format!("{session}.jsonl")), contents).unwrap();
        root.update(cx, |r, cx| {
            let mut cmd = portable_pty::CommandBuilder::new("/bin/sleep");
            cmd.arg("30");
            let view = open_job(
                cmd,
                &repo,
                Look::of(&Default::default(), Default::default()),
                cx,
            )
            .unwrap();
            let facts = view.read(cx).facts().clone();
            r.adopt(
                seat,
                project,
                Body::Terminal {
                    session,
                    view,
                    facts,
                },
                cx,
            );
            r.tabs[0].last_probe = Instant::now() - PROBE;
            r.probe_in(projects.clone(), cx);
            r.desk.record_usage(session, Default::default(), 4097);
        });
        cx.run_until_parked();
        assert!(!root.read_with(cx, |r, _| r.desk.session(session).unwrap().had_turn));
        for _ in 0..2 {
            root.update(cx, |r, cx| {
                r.tabs[0].last_probe = Instant::now() - PROBE;
                r.probe_in(projects.clone(), cx);
            });
            cx.run_until_parked();
            root.read_with(cx, |r, _| {
                let record = r.desk.session(session).unwrap();
                assert!(record.had_turn);
                assert_eq!(record.transcript_offset, contents.len() as u64);
                assert_eq!(record.usage.input_tokens, 21);
            });
        }
        guild_session::flush();
    }
}
