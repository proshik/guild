use super::*;
use crate::scratch::{Placement, Repository};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Layout {
    visited: HashSet<Seat>,
    activation: u64,
    // Only placements actually mounted here can subsequently be closed here.
    managed: HashSet<(Seat, ScratchId)>,
    saved: Vec<Placement>,
}

impl Root {
    pub(crate) fn dirty_scratches(&self, cx: &gpui::App, include: impl Fn(&Tab) -> bool) -> bool {
        self.tabs
            .iter()
            .filter(|t| include(t))
            .flat_map(Tab::bodies)
            .any(|b| matches!(b, Body::Scratch{tab,..} if tab.read(cx).is_dirty()))
    }
    pub(crate) fn flush_scratches(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        include: impl Fn(&Tab, guild_session::PaneId, ScratchId) -> bool,
        resume: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let mut pending = Vec::new();
        let mut seen = HashSet::new();
        for holder in &self.tabs {
            for (pane, body) in holder.panes.bodies() {
                if let Body::Scratch { id, tab } = body
                    && include(holder, pane, *id)
                    && seen.insert(*id)
                    && tab.read(cx).is_dirty()
                {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    tab.update(cx, |file, cx| {
                        file.scratch.as_mut().unwrap().waiters.push(tx);
                        file.save_scratch(cx);
                    });
                    pending.push(rx);
                }
            }
        }
        if pending.is_empty() {
            return false;
        }
        self.asking = true;
        cx.spawn_in(window, async move |root, cx| {
            let mut saved = true;
            for result in pending {
                saved &= result.await == Ok(true);
            }
            let _ = root.update_in(cx, |root, window, cx| {
                root.asking = false;
                if saved {
                    resume(root, window, cx);
                } else {
                    root.fail(root.ui().text(Text::ScratchFailure).to_owned());
                }
                cx.notify();
            });
        })
        .detach();
        true
    }
    pub(crate) fn sync_scratches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_seat() != self.scratches.seat {
            self.activate_scratch_seat();
        }
        self.save_placements(cx);
        let generation = self.scratches.generation;
        if generation == self.scratches.layout.activation {
            return;
        }
        self.scratches.layout.activation = generation;
        let Some(seat) = self.active_seat() else {
            return;
        };
        let Some(project) = self.desk.project(seat.project) else {
            return;
        };
        let path = project.path.clone();
        let state = self.integrations.state_dir();
        let initial = self.active_tab;
        let queue = self.scratch_queue(cx);
        self.scratches.issued += 1;
        let ticket = self.scratches.issued;
        let managed = self.scratches.layout.managed.clone();
        let returning = self.scratches.returning.take();
        cx.spawn_in(window, async move |root, cx| {
            let (repository, exists) = cx
                .background_executor()
                .spawn(async move {
                    let repo = crate::repository_settings::resolve_repository(&path)
                        .ok()
                        .and_then(|i| Repository::of(&i));
                    let exists = match state.join("scratches").symlink_metadata() {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                        other => other.map(|_| true),
                    };
                    (repo, exists)
                })
                .await;
            let repo = repository.clone();
            let result =
                match exists {
                    Ok(true) => {
                        queue
                            .submit(move |db| {
                                db.check()?;
                                let mut docs = Vec::new();
                                for p in db.catalog.open.iter().filter(|p| {
                                    p.seat() == seat && !managed.contains(&(seat, p.id))
                                }) {
                                    if db.catalog.items.get(&p.id).is_some_and(|i| {
                                        i.repository.is_none() || i.repository == repo
                                    }) {
                                        docs.push((p.clone(), db.read(p.id)));
                                    }
                                }
                                Ok((db.catalog.clone(), docs))
                            })
                            .await
                    }
                    Ok(false) => Ok((Catalog::default(), Vec::new())),
                    Err(e) => Err(e),
                };
            let _ = root.update_in(cx, |root, w, cx| {
                if root.active_seat() != Some(seat) || generation != root.scratches.generation {
                    return;
                }
                root.scratches.repositories.remove(&seat.project);
                if let Some(r) = repository {
                    root.scratches.repositories.insert(seat.project, r);
                }
                let Ok((catalog, docs)) = result else {
                    root.fail(root.ui().text(Text::ScratchUnavailable).to_owned());
                    cx.notify();
                    return;
                };
                if ticket > root.scratches.received {
                    root.scratches.received = ticket;
                    root.scratches.catalog = catalog;
                }
                let first_visit = root.scratches.layout.visited.insert(seat);
                let focused = root.focused_area();
                let unchanged = root.active_tab == initial && root.picker.is_none();
                if unchanged
                    && let Some(id) = returning
                    && root.visible_tabs().any(|tab| tab.id == id)
                {
                    root.active_tab = Some(id);
                    root.focusing_front = true;
                    if let Some(area) = focused {
                        root.stage.bring_forward(seat, area, id);
                    }
                }
                for (p, read) in docs {
                    if root.scratches.layout.managed.contains(&(seat, p.id)) {
                        continue;
                    }
                    let Some(item) = root.visible_scratch(p.id).cloned() else {
                        continue;
                    };
                    if root
                        .find_showing(seat, |b| matches!(b,Body::Scratch{id,..} if *id==p.id))
                        .is_some()
                    {
                        continue;
                    }
                    let Ok(base) = read else {
                        root.fail(root.ui().text(Text::ScratchUnavailable).to_owned());
                        continue;
                    };
                    let Some(tab) = root.scratch_editor(p.id, Some(base), false, &item, w, cx)
                    else {
                        continue;
                    };
                    let made = root.adopt(seat, seat.project, Body::Scratch { id: p.id, tab }, cx);
                    let found = root.stage.areas(seat).is_some_and(|a| a.contains(p.area));
                    if found {
                        root.tabs.last_mut().unwrap().area = p.area;
                    }
                    let area = root.tabs.last().unwrap().area;
                    if first_visit && p.front && unchanged && (found || initial.is_none()) {
                        root.stage.bring_forward(seat, area, made);
                        if focused.is_none_or(|a| a == area) {
                            root.active_tab = Some(made);
                            root.focusing_front = true;
                        }
                    }
                }
                if let Some(area) = focused {
                    root.stage.focus(seat, area);
                }
                if root.active_tab.is_none() {
                    let first = root.seat_tabs().next().map(|t| t.id);
                    root.active_tab = first;
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn scratch_accessible(&self, body: &Body) -> bool {
        self.body_in_scope(body, self.active_seat())
    }
    fn body_in_scope(&self, body: &Body, seat: Option<Seat>) -> bool {
        let visible = |id: &ScratchId| {
            self.scratches.catalog.items.get(id).is_some_and(|item| {
                item.repository.is_none()
                    || (seat == self.active_seat() && self.visible_scratch(*id).is_some())
            })
        };
        match body {
            Body::Scratch { id, .. } => visible(id),
            Body::ScratchDiff { ids, .. } => ids.iter().all(visible),
            _ => true,
        }
    }
    pub(crate) fn accessible_face<'a>(&self, tab: &'a Tab) -> Option<&'a Body> {
        let allowed = |b: &&Body| self.body_in_scope(b, Some(tab.seat));
        tab.face()
            .filter(allowed)
            .or_else(|| tab.bodies().find(allowed))
    }
    pub(crate) fn visible_scratch(&self, id: ScratchId) -> Option<&scratch::Item> {
        let seat = self.active_seat()?;
        let item = self.scratches.catalog.items.get(&id)?;
        (item.repository.is_none()
            || item.repository.as_ref() == self.scratches.repositories.get(&seat.project))
        .then_some(item)
    }
    fn save_placements(&mut self, cx: &mut Context<Self>) {
        let layout = &mut self.scratches.layout;
        if layout.saved.is_empty() && self.scratches.catalog.items.is_empty() {
            return;
        }
        let mut next = Vec::new();
        for tab in &self.tabs {
            for (pane, body) in tab.panes.bodies() {
                if let Body::Scratch { id, .. } = body {
                    layout.managed.insert((tab.seat, *id));
                    let front = tab.panes.focused() == pane
                        && (self.active_tab == Some(tab.id)
                            || self.stage.remembered(tab.area, &[tab.id]).is_some());
                    next.push(Placement {
                        workspace: tab.seat.workspace,
                        project: tab.seat.project,
                        area: tab.area,
                        id: *id,
                        front,
                    });
                }
            }
        }
        if next == layout.saved {
            return;
        }
        layout.saved = next.clone();
        let managed = layout.managed.clone();
        let write = self.scratch_queue(cx).submit(move |db| {
            db.update(|c| {
                c.open.retain(|p| !managed.contains(&(p.seat(), p.id)));
                c.open
                    .extend(next.into_iter().filter(|p| c.items.contains_key(&p.id)));
                Ok(())
            })
        });
        cx.spawn(async move |root, cx| {
            if write.await.is_err() {
                let _ = root.update(cx, |root, cx| {
                    root.fail(root.ui().text(Text::ScratchUnavailable).to_owned());
                    cx.notify();
                });
            }
        })
        .detach();
    }
    pub(crate) fn move_scratches(&mut self, old: Seat, new: Seat, cx: &mut Context<Self>) {
        let layout = &mut self.scratches.layout;
        layout.managed = layout
            .managed
            .drain()
            .map(|(seat, id)| (if seat == old { new } else { seat }, id))
            .collect();
        if layout.visited.remove(&old) {
            layout.visited.insert(new);
        }
        let write = self.scratch_queue(cx).submit(move |db| {
            db.update(|c| {
                for p in &mut c.open {
                    if p.seat() == old {
                        p.workspace = new.workspace;
                    }
                }
                Ok(())
            })
        });
        cx.spawn(async move |root, cx| {
            if write.await.is_err() {
                let _ = root.update(cx, |r, cx| {
                    r.fail(r.ui().text(Text::ScratchUnavailable).to_owned());
                    cx.notify();
                });
            }
        })
        .detach();
    }
    pub(crate) fn finish_scratches(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = ()> + use<> {
        self.save_placements(cx);
        let shutdown = self.scratches.queue.take().map(|q| q.shutdown());
        async move {
            if let Some(stop) = shutdown {
                let _ = stop.await;
            }
        }
    }
}
