//! Switching the workspace-local arrangement without restarting roots.

use gpui::prelude::*;
use gpui::{Context, ScrollDelta, ScrollWheelEvent};
use guild_session::{ProjectId, Seat, WorkspaceId};

use crate::Root;
use crate::actions::{NextWorkspace, PreviousWorkspace};

#[cfg(test)]
mod responsiveness;

impl Root {
    pub(crate) fn workspace_refusal(&self, refusal: guild_session::Refused) -> String {
        match refusal {
            guild_session::Refused::Capacity => self
                .ui()
                .text(crate::i18n::Text::WorkspaceCapacity)
                .to_owned(),
            other => other.to_string(),
        }
    }

    pub(crate) fn delete_workspace_asking(
        &mut self,
        id: WorkspaceId,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.asking {
            return;
        }
        if self.desk.workspaces().len() == 1 {
            self.inform(
                self.ui()
                    .text(crate::i18n::Text::WorkspaceLastCannotDelete)
                    .to_owned(),
            );
            cx.notify();
            return;
        }
        let Some(workspace) = self.desk.workspace(id) else {
            return;
        };
        let name = workspace.name.clone();
        let released: Vec<String> = workspace
            .projects
            .iter()
            .filter_map(|project| {
                (self.desk.holders(*project).len() == 1)
                    .then(|| {
                        self.desk
                            .project(*project)
                            .map(|project| project.name.clone())
                    })
                    .flatten()
            })
            .collect();
        let detail = self.ui().delete_workspace_detail(&released);
        let title = self.ui().delete_workspace_title(&name);
        let buttons = [
            gpui::PromptButton::new(self.ui().text(crate::i18n::Text::WorkspaceDelete)),
            gpui::PromptButton::cancel(self.ui().text(crate::i18n::Text::Cancel)),
        ];
        self.autosave_files(crate::autosave::Trigger::Close, cx);
        if self.flush_scratches(
            window,
            cx,
            |t, _, _| t.seat.workspace == id,
            move |root, w, cx| root.delete_workspace_asking(id, w, cx),
        ) {
            return;
        }
        let dirty = self.dirty_workspace_tabs(id, cx);
        let walk = self.walk_dirty(dirty, true, window, cx);
        let root = cx.weak_entity();
        window
            .spawn(cx, async move |cx| {
                let mut proceed = walk.await;
                if proceed {
                    proceed = match cx.update(|window, cx| {
                        window.prompt(
                            gpui::PromptLevel::Warning,
                            &title,
                            Some(&detail),
                            &buttons,
                            cx,
                        )
                    }) {
                        Ok(answer) => answer.await == Ok(0),
                        Err(_) => false,
                    };
                }
                let _ = cx.update(|_, cx| {
                    root.update(cx, |root, cx| {
                        root.asking = false;
                        if proceed {
                            root.delete_workspace_now(id, cx);
                        }
                    })
                });
            })
            .detach();
    }

    pub(super) fn delete_workspace_now(&mut self, id: WorkspaceId, cx: &mut Context<Self>) {
        self.note_place(cx);
        self.history.suspended += 1;
        self.delete_workspace_now_without_history(id, cx);
        self.history.suspended -= 1;
    }

    fn delete_workspace_now_without_history(&mut self, id: WorkspaceId, cx: &mut Context<Self>) {
        if self
            .pending_workspace_move
            .as_ref()
            .is_some_and(|move_| move_.from == id || move_.to == id)
        {
            self.warn("this workspace is part of a move in progress".into());
            cx.notify();
            return;
        }
        // Covered again below by whichever of `select_workspace` and
        // `close_project_now` this deletion goes through, but a workspace
        // with no projects left in it goes through neither — M12.7 final
        // fix.
        self.close_menu_for_switch();
        let projects: Vec<_> = self
            .desk
            .projects_of(id)
            .map(|project| (project.id, project.path.clone()))
            .collect();
        if super::server::modes(cx).0
            == Some(guild_session::server::local::Mode::ExperimentalServer)
        {
            self.restore_server_panels(cx);
            let released: Vec<_> = projects
                .iter()
                .map(|(project, _)| *project)
                .filter(|project| self.desk.holders(*project) == [id])
                .collect();
            if (!super::server::panels::restored(cx)
                && released
                    .iter()
                    .any(|project| self.saved_panel_targets(*project, cx)))
                || projects.iter().any(|(project, _)| {
                    self.has_unattached_server_records(
                        Seat {
                            workspace: id,
                            project: *project,
                        },
                        cx,
                    )
                })
            {
                self.warn(
                    "The session server is not ready to close this workspace's terminals.".into(),
                );
                cx.notify();
                return;
            }
            let views: Vec<_> = released
                .iter()
                .flat_map(|project| self.dock_runtime_views_of(*project))
                .chain(projects.iter().flat_map(|(project, _)| {
                    self.seat_terminal_views(Seat {
                        workspace: id,
                        project: *project,
                    })
                }))
                .collect();
            let captured = views.clone();
            let projects_for_close: Vec<_> = projects.iter().map(|(project, _)| *project).collect();
            if self.wait_for_server_close(&views, move |root, cx| {
                if root.desk.workspace(id).is_none() {
                    return;
                }
                let changed = !root.desk.projects_of(id).map(|project| project.id)
                    .eq(projects_for_close.iter().copied())
                    || projects_for_close.iter().any(|&project| root.seat_terminal_views(Seat { workspace: id, project }).any(|view| !captured.contains(&view)))
                    || root.desk.projects_of(id).filter(|project| root.desk.holders(project.id) == [id])
                        .any(|project| !released.contains(&project.id) || root.dock_runtime_views_of(project.id).iter().any(|view| !captured.contains(view)));
                if changed {
                    root.warn("The workspace projects or terminals changed. Delete the workspace again to confirm.".into());
                    cx.notify();
                    return;
                }
                root.delete_workspace_now(id, cx);
            }, cx) {
                return;
            }
        }
        if self.active_workspace != id {
            self.select_workspace(id, cx);
        }
        for (project, _) in &projects {
            if self.desk.holders(*project).contains(&id) {
                self.close_project_now(*project, cx);
            }
        }
        if let Ok(released) = self.desk.delete_workspace(id) {
            for project in released {
                self.auto_ff_released(project);
            }
        }
        // Closing stores the seat one last time. Forget it only afterwards,
        // or a deleted workspace can spring back when this root is adopted.
        for (_, path) in &projects {
            let mut state = guild_session::project_state::load(path);
            guild_session::persist::resolve_seat_move(&self.desk, &mut state);
            state.forget_seat(id);
            state.sessions.retain(|session| session.workspace != id);
            if let Err(err) = guild_session::project_state::save(path, &state) {
                tracing::warn!(project = %path.display(), %err, "the deleted workspace seat was not forgotten");
            }
        }
        self.restored_workspaces.remove(&id);
        self.saved_strips
            .get_mut()
            .retain(|seat, _| seat.workspace != id);
        self.prepared_seats.retain(|seat, _| seat.workspace != id);
        self.restored_moved_seats
            .retain(|seat| seat.workspace != id);
        self.active_workspace = self.desk.active_workspace();
        self.active_project = self.desk.active_project();
        self.come_back();
        self.save();
        self.rebuild_menu(cx);
        cx.notify();
    }

    pub(crate) fn active_seat(&self) -> Option<Seat> {
        self.active_project.map(|project| Seat {
            workspace: self.active_workspace,
            project,
        })
    }

    /// Select a workspace while leaving root-owned workers alive.
    pub(crate) fn select_workspace(
        &mut self,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> bool {
        self.note_place(cx);
        self.history.suspended += 1;
        let result = self.select_workspace_without_history(workspace, cx);
        self.history.suspended -= 1;
        result
    }

    fn select_workspace_without_history(
        &mut self,
        workspace: WorkspaceId,
        cx: &mut Context<Self>,
    ) -> bool {
        if workspace == self.active_workspace || !self.desk.select_workspace(workspace) {
            return false;
        }
        // The seat being left writes the tab in front and its area as they
        // are now, not as the last save heard them — M12.8: `store_tabs`
        // reads both from the stage.
        self.note_front();
        self.store_front();
        self.sidebar_speed = None;
        self.sidebar_speed_revealed = None;
        self.active_workspace = workspace;
        self.active_project = self.desk.active_project();
        self.branch_read = None;
        self.put_fields_away();
        self.restore_tabs(cx);
        self.come_back();
        self.forge_reconcile();
        self.save_front();
        cx.notify();
        true
    }

    /// Bring a seat forward, switching workspace first when necessary.
    pub(crate) fn select_seat(&mut self, seat: Seat, cx: &mut Context<Self>) -> bool {
        self.note_place(cx);
        self.history.suspended += 1;
        let result = self.select_seat_without_history(seat, cx);
        self.history.suspended -= 1;
        result
    }

    fn select_seat_without_history(&mut self, seat: Seat, cx: &mut Context<Self>) -> bool {
        if !self.desk.holders(seat.project).contains(&seat.workspace) {
            return false;
        }
        if seat.workspace != self.active_workspace {
            self.select_workspace(seat.workspace, cx);
        }
        // `select_workspace` already put a menu away when the workspace
        // changed above; this also covers the seat's own project changing
        // within the same workspace, which it would not have. M12.7 final
        // fix.
        self.close_menu_for_switch();
        if self.active_project != Some(seat.project) {
            self.branch_read = None;
        }
        self.active_project = Some(seat.project);
        self.desk.look_at(Some(seat.project), self.active_session());
        self.come_back();
        self.unfold_group_of(seat.project);
        self.save_front();
        cx.notify();
        true
    }

    /// Resolve the workspace of a session and bring its exact tab forward.
    pub(crate) fn go_to_session_in_workspace(
        &mut self,
        session: guild_session::SessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        self.note_place(cx);
        self.history.suspended += 1;
        let result = self.go_to_session_in_workspace_without_history(session, cx);
        self.history.suspended -= 1;
        result
    }

    fn go_to_session_in_workspace_without_history(
        &mut self,
        session: guild_session::SessionId,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(record) = self.desk.session(session) else {
            return false;
        };
        let seat = Seat {
            workspace: record.workspace,
            project: record.project,
        };
        // A removed/closed target cannot select an unrelated tab. A workspace
        // not restored yet still needs its existing lazy restoration path.
        if !record.open
            || (self.restored_workspaces.contains(&seat.workspace)
                && self
                    .find_showing(seat, |body| body.session() == Some(session))
                    .is_none())
        {
            return false;
        }
        if !self.select_seat(seat, cx) && self.active_seat() != Some(seat) {
            return false;
        }
        if let Some((tab, pane)) = self.find_showing(seat, |body| body.session() == Some(session)) {
            self.focus_pane(tab, pane, cx);
            // A row pressed: the keys go with the outline, even to the
            // other pane of the tab already in front (12.2).
            self.focusing_front = true;
            self.active_tab = Some(tab);
            self.save_front();
            cx.notify();
            return true;
        }
        false
    }

    pub(crate) fn seat_for_project(&self, project: ProjectId) -> Seat {
        Seat {
            workspace: self.active_workspace,
            project,
        }
    }

    /// Move through the switcher's order. Keyboard traversal wraps; a
    /// trackpad carousel deliberately does not and passes an exact target.
    pub(crate) fn step_workspace(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let workspaces = self.desk.workspaces();
        if workspaces.len() < 2 {
            self.inform(
                self.ui()
                    .text(crate::i18n::Text::WorkspaceOnlyOne)
                    .to_owned(),
            );
            cx.notify();
            return false;
        }
        let current = workspaces
            .iter()
            .position(|workspace| workspace.id == self.active_workspace)
            .unwrap_or(0);
        let next = crate::workspaces::stepped(workspaces.len(), current, forward);
        self.select_workspace(workspaces[next].id, cx)
    }

    pub(crate) fn workspace_activity(
        &self,
    ) -> std::collections::HashMap<WorkspaceId, guild_session::status::Activity> {
        let held: std::collections::HashSet<_> = self
            .desk
            .workspaces()
            .iter()
            .flat_map(|w| {
                w.projects.iter().map(|&project| Seat {
                    workspace: w.id,
                    project,
                })
            })
            .collect();
        let mut sessions = std::collections::HashMap::<_, Vec<_>>::new();
        for record in self.desk.sessions() {
            if held.contains(&Seat {
                workspace: record.workspace,
                project: record.project,
            }) {
                sessions
                    .entry(record.workspace)
                    .or_default()
                    .push(record.id);
            }
        }
        sessions
            .into_iter()
            .map(|(workspace, ids)| (workspace, self.board.summary(ids)))
            .collect()
    }

    /// Feed one precise wheel event from the sidebar into the measured
    /// detector. Answers whether the sidebar claimed it.
    pub(crate) fn workspace_swipe_heard(
        &mut self,
        event: &ScrollWheelEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.worktree_removal.is_some() {
            return true;
        }
        let elapsed = self.workspace_swipe_epoch.elapsed();
        let (precise, dx, dy) = match event.delta {
            ScrollDelta::Pixels(delta) => (true, f32::from(delta.x), f32::from(delta.y)),
            ScrollDelta::Lines(delta) => (false, delta.x, delta.y),
        };
        let workspaces = self.desk.workspaces();
        let position = workspaces
            .iter()
            .position(|workspace| workspace.id == self.active_workspace)
            .unwrap_or(0);
        let ends = (position > 0, position + 1 < workspaces.len());
        let (take, motion) = self.workspace_swipe.heard(
            elapsed,
            event.touch_phase,
            precise,
            dx,
            dy,
            crate::system::natural_scrolling(),
            self.settings.column_width,
            ends,
        );
        self.apply_workspace_motion(motion, cx);
        take == crate::swipe::Take::Swallow
    }

    pub(crate) fn apply_workspace_motion(
        &mut self,
        motion: crate::swipe::Motion,
        cx: &mut Context<Self>,
    ) {
        match motion {
            crate::swipe::Motion::None => {}
            crate::swipe::Motion::Follow(offset) => {
                self.workspace_swipe_landing = self.workspace_swipe_landing.wrapping_add(1);
                self.workspace_swipe_offset = offset;
                self.notify_column_frame(cx);
            }
            crate::swipe::Motion::Land { to, from } => {
                self.land_workspace_swipe(to, from, cx);
            }
        }
    }

    /// Redraw the pages without rebuilding the docks: swipe and hover are
    /// the column region's to draw, so the region is what gets notified. The
    /// root still renders — GPUI dirties every view above a notifying one —
    /// but the docks, which observe the root, replay their caches instead of
    /// rebuilding on every frame of a swipe. A folded column is drawn inline
    /// by the root, not through the region — the region entry outlives the
    /// fold — so the root's own notify is what repaints it.
    pub(crate) fn notify_column_frame(&mut self, cx: &mut Context<Self>) {
        let region = if self.settings.column_folded {
            None
        } else {
            self.regions.get(&crate::view::region::Part::Column)
        };
        match region {
            Some(region) => region.update(cx, |_, cx| cx.notify()),
            None => cx.notify(),
        }
    }

    fn land_workspace_swipe(
        &mut self,
        to: Option<crate::swipe::Step>,
        from: f32,
        cx: &mut Context<Self>,
    ) {
        let workspaces = self.desk.workspaces();
        let position = workspaces
            .iter()
            .position(|workspace| workspace.id == self.active_workspace)
            .unwrap_or(0);
        let target = match to {
            Some(crate::swipe::Step::Previous) if position > 0 => Some(workspaces[position - 1].id),
            Some(crate::swipe::Step::Next) if position + 1 < workspaces.len() => {
                Some(workspaces[position + 1].id)
            }
            _ => None,
        };
        let end = match to {
            Some(crate::swipe::Step::Previous) if target.is_some() => self.settings.column_width,
            Some(crate::swipe::Step::Next) if target.is_some() => -self.settings.column_width,
            _ => 0.0,
        };
        self.workspace_swipe_landing = self.workspace_swipe_landing.wrapping_add(1);
        let landing = self.workspace_swipe_landing;
        cx.spawn(async move |root, cx| {
            const FRAMES: u32 = 12;
            for frame in 1..=FRAMES {
                cx.background_executor()
                    .timer(crate::swipe::LANDING / FRAMES)
                    .await;
                let alive = root.update(cx, |root, cx| {
                    if root.workspace_swipe_landing != landing {
                        return false;
                    }
                    let t = frame as f32 / FRAMES as f32;
                    let eased = 1.0 - (1.0 - t).powi(3);
                    root.workspace_swipe_offset = from + (end - from) * eased;
                    if frame == FRAMES {
                        if let Some(target) = target {
                            root.select_workspace(target, cx);
                        }
                        root.workspace_swipe_offset = 0.0;
                    }
                    root.notify_column_frame(cx);
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The workspace actions, separate from project traversal so their
    /// shortcuts remain independent.
    pub(crate) fn bind_workspaces(&self, root: gpui::Div, cx: &mut Context<Root>) -> gpui::Div {
        root.on_action(cx.listener(|root, _: &NextWorkspace, _window, cx| {
            root.step_workspace(true, cx);
        }))
        .on_action(cx.listener(|root, _: &PreviousWorkspace, _window, cx| {
            root.step_workspace(false, cx);
        }))
    }
}
