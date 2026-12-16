use std::path::{Path, PathBuf};

use gpui::Context;
use guild_session::command::{Answer, GroupOperation as Op, ProjectGroupRow};
use guild_session::project_group::{ProjectGroup, ProjectGroupId};
use guild_session::{ProjectId, WorkspaceId};

use super::{Root, resolved_caller};

impl Root {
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
                self.desk.delete_project_group(from, id);
                // The CLI has no close-confirmation sheet. Use the same
                // state-preserving release used when the last member leaves.
                if let Some(folder) = group.folder {
                    self.close_released_group_folders(vec![(from, folder)], cx);
                }
            }
            Op::Move { to, .. } => {
                self.check_move_caller(caller)?;
                let to = self.parse_workspace(to)?;
                self.check_move_repositories(from, to)?;
                let roots = self.desk.project_group_move_roots(from, to, id)?;
                self.command_move_roots(from, to, &roots, Some(id), cx)?;
                return Ok(self.group_reply(to, Some(id)));
            }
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
        if let Ok(id) = selector.parse::<ProjectGroupId>() {
            let holders: Vec<_> = self
                .desk
                .workspaces()
                .iter()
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

    fn group_reply(&self, workspace: WorkspaceId, id: Option<ProjectGroupId>) -> Answer {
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

    pub(super) fn command_repo_move(
        &mut self,
        path: &Path,
        workspace: Option<&str>,
        to: &str,
        caller: Option<&str>,
        cx: &mut Context<Root>,
    ) -> Result<Answer, String> {
        let caller = resolved_caller(caller, &self.started_as)?;
        let caller = caller.as_deref();
        self.check_move_caller(caller)?;
        let from = self.command_workspace_for(path, workspace, caller)?;
        let to = self.parse_workspace(to)?;
        self.check_move_repositories(from, to)?;
        let roots = self.desk.repository_move_roots(from, to, path)?;
        let paths = self.paths_of(&roots);
        self.command_move_roots(from, to, &roots, None, cx)?;
        Ok(Answer::RepoMoved {
            from,
            to,
            roots: paths,
        })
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
                .filter(|project| paths.contains(&project.path)),
        )?;
        Ok(keys)
    }

    fn check_move_repositories(&self, from: WorkspaceId, to: WorkspaceId) -> Result<(), String> {
        self.check_repository_discovery(
            self.desk.projects_of(from).chain(self.desk.projects_of(to)),
        )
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
            .find(|project| project.path.join(".git").exists())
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

    fn command_move_roots(
        &mut self,
        from: WorkspaceId,
        to: WorkspaceId,
        roots: &[ProjectId],
        group: Option<ProjectGroupId>,
        cx: &mut Context<Root>,
    ) -> Result<(), String> {
        for path in self.paths_of(roots) {
            if guild_session::project_state::load_for_change(&path).is_none() {
                return Err(format!(
                    "cannot read workspace seat state at {}",
                    path.display()
                ));
            }
        }
        guild_session::persist::read_unread(&mut self.desk);
        if self.move_workspace_roots(from, to, roots, group, cx) {
            Ok(())
        } else {
            Err("the source or destination changed before the move".into())
        }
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
        root.update(cx, |root, cx| {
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
                received.try_recv().unwrap()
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
            assert!(matches!(answer, Answer::Refused { .. }));
            assert_eq!(root.desk.project_group_roots(source, id), [project]);

            let operation = Op::Move {
                group: id.to_string(),
                to: target.to_string(),
            };
            let answer = ask(root, operation.clone(), Some(session.to_string()), cx);
            assert!(
                matches!(&answer, Answer::Refused { because } if because.contains("managed task")),
                "{answer:?}"
            );
            assert_eq!(root.desk.holders(project), [source]);

            let answer = ask(root, operation, None, cx);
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
    }
}
