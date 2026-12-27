use std::path::{Path, PathBuf};

use gpui::Context;
use guild_session::command::{Answer, GroupOperation as Op, ProjectGroupRow};
use guild_session::project_group::{ProjectGroup, ProjectGroupId, same_checkout};
use guild_session::{ProjectId, WorkspaceId};

use super::{Root, resolved_caller};

#[derive(Debug)]
pub(super) enum MoveAdmission {
    DiscoveryPending(String),
    Refused(String),
}

impl From<String> for MoveAdmission {
    fn from(reason: String) -> Self {
        Self::Refused(reason)
    }
}

impl std::fmt::Display for MoveAdmission {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DiscoveryPending(path) => write!(
                out,
                "Git discovery is pending for {path}; retry when it is ready"
            ),
            Self::Refused(reason) => out.write_str(reason),
        }
    }
}

impl Root {
    pub(super) fn command_workspace_move(
        &mut self,
        command: guild_session::command::Command,
        answer: std::sync::mpsc::Sender<Answer>,
        cx: &mut Context<Root>,
    ) {
        match self.start_cli_workspace_move(&command, answer.clone(), cx) {
            Ok(()) => {}
            Err(MoveAdmission::Refused(because)) => {
                let _ = answer.send(Answer::Refused { because });
            }
            Err(MoveAdmission::DiscoveryPending(_)) => {
                cx.spawn(async move |entity, cx| {
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(40))
                            .await;
                        let Ok(result) = entity.update(cx, |root, cx| {
                            root.start_cli_workspace_move(&command, answer.clone(), cx)
                        }) else {
                            return;
                        };
                        match result {
                            Ok(()) => return,
                            Err(MoveAdmission::DiscoveryPending(_))
                                if std::time::Instant::now() < until =>
                            {
                                continue;
                            }
                            Err(error) => {
                                let _ = answer.send(Answer::Refused {
                                    because: error.to_string(),
                                });
                                return;
                            }
                        }
                    }
                })
                .detach();
            }
        }
    }

    pub(super) fn start_cli_workspace_move(
        &mut self,
        command: &guild_session::command::Command,
        answer: std::sync::mpsc::Sender<Answer>,
        cx: &mut Context<Root>,
    ) -> Result<(), MoveAdmission> {
        use guild_session::command::Command;
        let (from, to, roots, group) = match command {
            Command::GroupManage {
                operation: Op::Move { group, to },
                workspace,
                caller,
            } => {
                let caller = resolved_caller(caller.as_deref(), &self.started_as)?;
                self.check_move_caller(caller.as_deref())?;
                let (from, group) =
                    self.command_group_selected(group, workspace.as_deref(), caller.as_deref())?;
                let to = self.parse_workspace(to)?;
                self.check_move_identities(from, from, &[], cx)?;
                let group = self
                    .desk
                    .workspace(from)
                    .and_then(|w| w.project_group(group.id))
                    .ok_or_else(|| "source group changed during Git discovery".to_owned())?
                    .clone();
                self.check_move_identities(from, to, &group.repositories, cx)?;
                (
                    from,
                    to,
                    self.desk.project_group_move_roots(from, to, group.id)?,
                    Some(group.id),
                )
            }
            Command::RepoMove {
                path,
                workspace,
                to,
                caller,
            } => {
                let caller = resolved_caller(caller.as_deref(), &self.started_as)?;
                self.check_move_caller(caller.as_deref())?;
                let from = self.repo_move_source(path, workspace.as_deref(), caller.as_deref())?;
                let to = self.parse_workspace(to)?;
                self.check_move_identities(from, from, &[], cx)?;
                let keys = self
                    .desk
                    .group_membership_keys(from, std::slice::from_ref(path))?;
                self.check_move_identities(from, to, &keys, cx)?;
                (
                    from,
                    to,
                    self.desk.repository_move_roots(from, to, path)?,
                    None,
                )
            }
            _ => unreachable!("only moves enter the asynchronous workspace command"),
        };
        self.start_workspace_move(from, to, roots, group, Some(answer), cx)
            .map_err(Into::into)
    }

    pub(super) fn command_group_manage(
        &mut self,
        operation: &Op,
        workspace: Option<&str>,
        caller: Option<&str>,
        cx: &mut Context<Root>,
    ) -> Result<Answer, String> {
        let caller = resolved_caller(caller, &self.started_as)?;
        let caller = caller.as_deref();
        let selector = match operation {
            Op::List | Op::Create { .. } => None,
            Op::Show { group }
            | Op::Add { group, .. }
            | Op::Remove { group, .. }
            | Op::Rename { group, .. }
            | Op::Dissolve { group }
            | Op::Move { group, .. } => Some(group.as_str()),
        };
        let Some(selector) = selector else {
            let from = self.command_workspace_among(&[], Path::new(""), workspace, caller)?;
            if let Op::Create { name, paths } = operation {
                let keys = self.command_group_keys(from, paths)?;
                for key in &keys {
                    self.check_workspace_group_edit(from, Some(key), None)?;
                }
                let id = self
                    .desk
                    .create_project_group(from, name, &keys[0])
                    .ok_or_else(|| "a project group needs a nonblank name".to_owned())?;
                for key in &keys[1..] {
                    self.desk.move_to_project_group(from, key, Some(id));
                }
                self.finish_group_edit(cx);
                return Ok(self.group_reply(from, Some(id)));
            }
            return Ok(self.group_reply(from, None));
        };

        let (from, group) = self.command_group_selected(selector, workspace, caller)?;
        let id = group.id;
        match operation {
            Op::Show { .. } => return Ok(self.group_reply(from, Some(id))),
            Op::Add { paths, .. } => {
                let keys = self.command_group_keys(from, paths)?;
                for key in &keys {
                    self.check_workspace_group_edit(from, Some(key), Some(id))?;
                }
                for key in keys {
                    self.desk.move_to_project_group(from, &key, Some(id));
                }
            }
            Op::Remove { paths, .. } => {
                let keys = self.command_group_keys(from, paths)?;
                if let Some(key) = keys.iter().find(|key| !group.repositories.contains(key)) {
                    return Err(format!(
                        "{} is not a member of group {}",
                        guild_session::project_group::main_checkout(key).display(),
                        group.name
                    ));
                }
                for key in &keys {
                    self.check_workspace_group_edit(from, Some(key), Some(id))?;
                }
                for key in keys {
                    self.desk.move_to_project_group(from, &key, None);
                }
            }
            Op::Rename { name, .. } => {
                if name.trim().is_empty() {
                    return Err("a project group needs a nonblank name".into());
                }
                self.desk.rename_project_group(from, id, name);
            }
            Op::Dissolve { .. } => {
                self.check_workspace_group_edit(from, None, Some(id))?;
                self.desk.delete_project_group(from, id);
                // The CLI has no close-confirmation sheet. Use the same
                // state-preserving release used when the last member leaves.
                if let Some(folder) = group.folder {
                    self.close_released_group_folders(vec![(from, folder)], cx);
                }
            }
            Op::Move { .. } => unreachable!("moves use the asynchronous workspace command"),
            Op::List | Op::Create { .. } => {
                unreachable!("operations without a selector returned above")
            }
        }
        self.finish_group_edit(cx);
        if self
            .desk
            .workspace(from)
            .and_then(|holder| holder.project_group(id))
            .is_none()
        {
            return Ok(Answer::ProjectGroupRemoved {
                workspace: from,
                id,
            });
        }
        Ok(self.group_reply(from, Some(id)))
    }

    fn command_group_selected(
        &self,
        selector: &str,
        workspace: Option<&str>,
        caller: Option<&str>,
    ) -> Result<(WorkspaceId, ProjectGroup), String> {
        // IDs take precedence over a name that happens to look like one.
        let selector = selector.trim();
        let explicit = workspace
            .map(|value| self.parse_workspace(value))
            .transpose()?;
        if let Ok(id) = selector.parse::<ProjectGroupId>() {
            let holders: Vec<_> = self
                .desk
                .workspaces()
                .iter()
                .filter(|holder| explicit.is_none_or(|workspace| workspace == holder.id))
                .filter(|holder| holder.project_group(id).is_some())
                .map(|holder| holder.id)
                .collect();
            if !holders.is_empty() {
                let from =
                    self.command_workspace_among(&holders, Path::new(selector), workspace, caller)?;
                let group = self
                    .desk
                    .workspace(from)
                    .and_then(|holder| holder.project_group(id))
                    .ok_or_else(|| format!("this workspace has no group with ID {id}"))?;
                return Ok((from, group.clone()));
            }
        }
        let (from, groups) = self.command_groups_named(selector, workspace, caller)?;
        match groups.as_slice() {
            [group] => Ok((from, group.clone())),
            _ => Err(format!(
                "multiple groups are named {selector} in this workspace; use a group ID"
            )),
        }
    }

    pub(in crate::root) fn group_reply(
        &self,
        workspace: WorkspaceId,
        id: Option<ProjectGroupId>,
    ) -> Answer {
        let groups = self
            .desk
            .workspace(workspace)
            .into_iter()
            .flat_map(|holder| &holder.project_groups)
            .filter(|group| id.is_none_or(|id| group.id == id))
            .map(|group| ProjectGroupRow {
                group: group.clone(),
                roots: self.paths_of(&self.desk.project_group_roots(workspace, group.id)),
            })
            .collect();
        Answer::ProjectGroups { workspace, groups }
    }

    fn finish_group_edit(&mut self, cx: &mut Context<Root>) {
        let released = self.desk.take_released_group_folders();
        self.close_released_group_folders(released, cx);
        self.save();
        cx.notify();
    }

    fn repo_move_source(
        &self,
        path: &Path,
        workspace: Option<&str>,
        caller: Option<&str>,
    ) -> Result<WorkspaceId, String> {
        let holders: Vec<_> = self
            .desk
            .workspaces()
            .iter()
            .filter(|holder| {
                self.desk
                    .projects_of(holder.id)
                    .any(|p| same_checkout(&p.path, path))
            })
            .map(|holder| holder.id)
            .collect();
        self.command_workspace_among(&holders, path, workspace, caller)
    }

    fn paths_of(&self, roots: &[ProjectId]) -> Vec<PathBuf> {
        roots
            .iter()
            .filter_map(|id| self.desk.project(*id))
            .map(|project| project.path.clone())
            .collect()
    }

    fn command_group_keys(
        &self,
        workspace: WorkspaceId,
        paths: &[PathBuf],
    ) -> Result<Vec<PathBuf>, String> {
        let keys = self.desk.group_membership_keys(workspace, paths)?;
        self.check_repository_discovery(
            self.desk
                .projects_of(workspace)
                .filter(|project| paths.iter().any(|path| same_checkout(&project.path, path))),
        )?;
        Ok(keys)
    }

    fn check_move_identities(
        &mut self,
        from: WorkspaceId,
        to: WorkspaceId,
        keys: &[PathBuf],
        cx: &mut Context<Root>,
    ) -> Result<(), MoveAdmission> {
        let candidates: Vec<_> = [from, to]
            .into_iter()
            .enumerate()
            .filter(|(index, id)| *index == 0 || *id != from)
            .map(|(_, id)| id)
            .flat_map(|workspace| {
                self.desk
                    .projects_of(workspace)
                    .map(move |p| (workspace, p.id, p.path.clone(), p.repository.clone()))
            })
            .collect();
        let mut pending = None;
        for (workspace, project, path, repository) in candidates {
            if repository.is_some()
                || (workspace == from && self.desk.is_project_group_root(project))
            {
                continue;
            }
            // Normal group roots keep their tooling disabled. A positive
            // canonical list match still identifies their checkout.
            let listed = self
                .worktrees
                .iter()
                .find(|(_, list)| list.iter().any(|entry| same_checkout(&entry.path, &path)))
                .map(|(key, _)| key.clone());
            let identity = if let Some(key) = listed {
                Some(key)
            } else if let Some((_, answer)) = self
                .move_identities
                .get(&path)
                .filter(|(resolved, _)| resolved.elapsed() < std::time::Duration::from_secs(8))
            {
                answer.clone().map_err(|why| {
                    format!("cannot inspect Git identity at {}: {why}", path.display())
                })?
            } else if crate::git::checkout_may_be_git(&path) {
                let display = path.display().to_string();
                if self.move_identity_pending.insert(path.clone()) {
                    let probe = path.clone();
                    cx.spawn(async move |entity, cx| {
                        let found = cx
                            .background_executor()
                            .spawn(async move { crate::git::worktrees::inspect_for_move(&probe) })
                            .await;
                        let _ = entity.update(cx, |root, cx| {
                            root.move_identity_pending.remove(&path);
                            root.move_identities
                                .insert(path, (std::time::Instant::now(), found));
                            cx.notify();
                        });
                    })
                    .detach();
                }
                pending.get_or_insert(display);
                continue;
            } else {
                None
            };
            if let Some(key) = identity {
                if workspace == to && keys.iter().any(|known| same_checkout(known, &key)) {
                    return Err(format!(
                        "destination workspace already holds repository checkout {}",
                        path.display()
                    )
                    .into());
                }
                if workspace == from && !self.desk.is_project_group_root(project) {
                    self.desk.set_repository(project, Some(key));
                }
            }
        }
        pending.map_or(Ok(()), |path| Err(MoveAdmission::DiscoveryPending(path)))
    }

    fn check_repository_discovery<'a>(
        &self,
        projects: impl Iterator<Item = &'a guild_session::Project>,
    ) -> Result<(), String> {
        // A newly opened checkout may still be awaiting its Git worker.
        // Its fallback key is the directory, which cannot identify siblings.
        if let Some(project) = projects
            .filter(|project| {
                project.repository.is_none() && !self.desk.is_project_group_root(project.id)
            })
            .find(|project| crate::git::checkout_may_be_git(&project.path))
        {
            return Err(format!(
                "Git discovery is pending for {}; retry when it is ready",
                project.path.display()
            ));
        }
        Ok(())
    }

    fn check_move_caller(&self, caller: Option<&str>) -> Result<(), String> {
        if self.is_task(caller) {
            return Err("a managed task cannot move projects between workspaces".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;
    use guild_session::project_state::{self, OpenTab, Shows};
    use guild_session::{Desk, Seat, SessionRecord};
    use std::sync::mpsc;

    #[gpui::test]
    fn cli_group_move_keeps_an_unvisited_source_strip_in_the_active_destination(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let global = dir.path().join("global.json");
        let checkout = dir.path().join("repo");
        let unopened = dir.path().join("unopened");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::create_dir(&unopened).unwrap();
        std::fs::write(checkout.join("note.txt"), "retained").unwrap();

        let mut desk = Desk::default();
        desk.normalise();
        let source = desk.active_workspace();
        let target = desk.add_workspace("Target", None).unwrap();
        let project = desk.open_in(source, &checkout);
        let id = desk
            .create_project_group(source, "Team", &checkout)
            .unwrap();
        let old = Seat {
            workspace: source,
            project,
        };
        let new = Seat {
            workspace: target,
            project,
        };
        let session = desk.add_session(SessionRecord::new(
            "task".into(),
            old,
            checkout.clone(),
            guild_session::Runs::Claude(guild_session::SessionMode::Terminal),
        ));
        desk.mark_task(session);
        desk.mark_turn(session);
        desk.close_session(session);
        desk.select_workspace(target);

        let tab = OpenTab::showing(Shows::File("note.txt".into()));
        let mut state = project_state::ProjectState::default();
        state.set_seat(
            source,
            source,
            project_state::SeatState {
                tabs: vec![tab.clone()],
                active: Some(0),
                ..Default::default()
            },
        );
        project_state::save(&checkout, &state).unwrap();
        guild_session::flush();

        let root = cx.new(|cx| Root::diagnostic(desk, global.clone(), cx));
        let received = root.update(cx, |root, cx| {
            root.restored_workspaces.insert(target);
            let ask = |root: &mut Root, operation, caller, cx: &mut Context<Root>| {
                let (answer, received) = mpsc::channel();
                root.take_command(
                    crate::hooks::server::Asked {
                        command: guild_session::command::Command::GroupManage {
                            operation,
                            workspace: Some(source.to_string()),
                            caller,
                        },
                        answer,
                    },
                    cx,
                );
                received
            };
            let answer = ask(
                root,
                Op::Remove {
                    group: id.to_string(),
                    paths: vec![checkout.clone(), unopened],
                },
                None,
                cx,
            );
            assert!(matches!(answer.try_recv().unwrap(), Answer::Refused { .. }));
            assert_eq!(root.desk.project_group_roots(source, id), [project]);

            let operation = Op::Move {
                group: id.to_string(),
                to: target.to_string(),
            };
            let answer = ask(root, operation.clone(), Some(session.to_string()), cx)
                .try_recv()
                .unwrap();
            assert!(
                matches!(&answer, Answer::Refused { because } if because.contains("managed task")),
                "{answer:?}"
            );
            assert_eq!(root.desk.holders(project), [source]);

            ask(root, operation, None, cx)
        });
        cx.run_until_parked();
        let answer = received.try_recv().unwrap();
        root.update(cx, |root, _| {
            assert!(
                matches!(&answer, Answer::ProjectGroups { workspace, .. } if *workspace == target),
                "{answer:?}"
            );
            assert_eq!(root.active_workspace, target);
            assert!(root.tabs.iter().all(|tab| tab.seat != old));
            assert!(
                root.find_showing(new, |body| matches!(body, crate::Body::File { .. }))
                    .is_some()
            );
            assert_eq!(root.desk.session(session).unwrap().workspace, target);
        });
        guild_session::flush();
        let saved: project_state::ProjectState = serde_json::from_slice(
            &std::fs::read(project_state::dir(&checkout).join("state.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved.seat(target, source).tabs, [tab]);
        assert!(saved.seat(source, source).tabs.is_empty());
        assert_eq!(
            saved
                .sessions
                .iter()
                .find(|record| record.id == session)
                .unwrap()
                .workspace,
            target
        );
        root.update(cx, |root, cx| {
            let (id, _) = root
                .find_showing(new, |body| matches!(body, crate::Body::File { .. }))
                .unwrap();
            root.close_tab(id, cx);
        });
        guild_session::flush();
        assert!(
            project_state::load(&checkout)
                .seat(target, source)
                .tabs
                .is_empty()
        );
    }

    #[gpui::test]
    fn selectors_are_scoped_and_moves_wait_for_nested_git_discovery(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original");
        let linked = dir.path().join("linked");
        let nested = linked.join("nested");
        let other_path = dir.path().join("other");
        for path in [&original, &nested, &other_path] {
            std::fs::create_dir_all(path).unwrap();
        }
        let common = original.join(".git");
        std::fs::create_dir(&common).unwrap();
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", common.display()),
        )
        .unwrap();
        let mut desk = Desk::default();
        desk.normalise();
        let source = desk.active_workspace();
        let target = desk.add_workspace("Target", None).unwrap();
        let project = desk.open_in(source, &original);
        desk.set_repository(project, Some(common.clone()));
        let group = desk.create_project_group(source, "Team", &common).unwrap();
        let target_root = desk.open_in(target, &nested);
        desk.open_in(target, &other_path);
        let selector = group.to_string();
        let named = desk
            .create_project_group(target, &selector, &other_path)
            .unwrap();
        let same_workspace = dir.path().join("third");
        std::fs::create_dir(&same_workspace).unwrap();
        desk.open_in(source, &same_workspace);
        desk.create_project_group(source, &selector, &same_workspace)
            .unwrap();

        let root = cx.new(|cx| Root::diagnostic(desk, dir.path().join("state"), cx));
        root.update(cx, |root, cx| {
            assert_eq!(
                root.command_group_selected(&selector, Some(&target.to_string()), None)
                    .unwrap()
                    .1
                    .id,
                named
            );
            assert_eq!(
                root.command_group_selected(&selector, Some(&source.to_string()), None)
                    .unwrap()
                    .1
                    .id,
                group
            );

            let (send, _) = mpsc::channel();
            let operation = guild_session::command::Command::GroupManage {
                operation: Op::Move {
                    group: selector,
                    to: target.to_string(),
                },
                workspace: None,
                caller: None,
            };
            let repo = guild_session::command::Command::RepoMove {
                path: original.clone(),
                workspace: None,
                to: target.to_string(),
                caller: None,
            };
            for command in [&operation, &repo] {
                let error = root
                    .start_cli_workspace_move(command, send.clone(), cx)
                    .unwrap_err();
                let error = error.to_string();
                assert!(
                    error.contains("Git discovery is pending")
                        && error.contains(&nested.display().to_string()),
                    "{error}"
                );
            }
            root.desk.set_repository(target_root, Some(common));
            let refused = root
                .start_cli_workspace_move(&operation, send, cx)
                .unwrap_err()
                .to_string();
            assert!(
                refused.contains("already holds repository checkout"),
                "{refused}"
            );
            assert_eq!(root.desk.holders(project), [source]);
        });
    }

    #[gpui::test]
    fn first_visit_keeps_the_moved_strip_and_focused_split(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo");
        std::fs::create_dir(&path).unwrap();
        for file in ["note.txt", "split.txt", "late.txt"] {
            std::fs::write(path.join(file), "fixture").unwrap();
        }
        let mut desk = Desk::default();
        desk.normalise();
        let from = desk.active_workspace();
        let to = desk.add_workspace("Destination", None).unwrap();
        let project = desk.open_in(from, &path);
        desk.look_at(Some(project), None);
        let old = Seat {
            workspace: from,
            project,
        };
        let session = desk.add_session(SessionRecord::new(
            "retained".into(),
            old,
            path.clone(),
            guild_session::Runs::Shell,
        ));
        let root = cx.new(|cx| Root::diagnostic(desk, dir.path().join("state"), cx));
        let (standalone, split, file_pane, late, concurrent) = root.update(cx, |root, cx| {
            root.restored_workspaces.insert(from);
            let standalone = root.restore_file_tab(old, &path, "note.txt".into(), cx);
            let file = root.restore_file_tab(old, &path, "split.txt".into(), cx);
            let mut file = root
                .tabs
                .remove(root.tabs.iter().position(|tab| tab.id == file).unwrap());
            let file_body = file.panes.take(file.panes.focused()).unwrap();
            let mut panes = guild_session::Panes::one(crate::Body::Broken {
                session,
                reason: "fixture session".into(),
            });
            let file_pane = panes
                .split(panes.focused(), guild_session::layout::Axis::Horizontal)
                .unwrap();
            assert!(panes.fill(file_pane, file_body).is_ok());
            panes.focus(file_pane);
            let split = root.adopt_panes(old, project, panes, cx);
            root.active_tab = Some(split);
            root.move_repository_to_workspace(from, to, &[project], cx);
            assert!(root.pending_workspace_move.is_some());
            assert_eq!(root.desk.holders(project), [from]);
            let concurrent = root.desk.add_workspace("Concurrent", None).unwrap();
            let late = root.restore_file_tab(old, &path, "late.txt".into(), cx);
            root.save();
            (standalone, split, file_pane, late, concurrent)
        });
        cx.run_until_parked();
        root.update(cx, |root, cx| {
            assert_eq!(root.active_workspace, from);
            assert!(root.select_workspace(to, cx));
            assert_eq!(
                root.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>(),
                [standalone, split, late]
            );
            let split = root.tabs.iter().find(|tab| tab.id == split).unwrap();
            assert_eq!(split.panes.focused(), file_pane);
            assert_eq!(split.sessions().collect::<Vec<_>>(), [session]);
        });
        guild_session::flush();
        let recovered = guild_session::persist::load(&dir.path().join("state/workspace.json"));
        assert!(recovered.workspace(concurrent).is_some());
        assert_eq!(recovered.holders(project), [to]);
        let mut saved = project_state::load(&path);
        guild_session::persist::resolve_seat_move(&recovered, &mut saved);
        assert!(
            saved
                .seat(to, from)
                .tabs
                .iter()
                .any(|tab| tab.shows == Shows::File("late.txt".into()))
        );
    }
}
