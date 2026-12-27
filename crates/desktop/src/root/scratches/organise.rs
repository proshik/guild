use super::*;
use crate::view::menu::{Deed, Entry};
use Node::*;
use Text::*;
use scratch::{Item, NOTE, Repository};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum Node {
    Header,
    Global,
    Repo,
    Doc(ScratchId),
}
impl Node {
    pub fn id(self) -> Option<ScratchId> {
        if let Doc(id) = self { Some(id) } else { None }
    }
}

pub(crate) struct TreeRow {
    pub node: Node,
    pub name: String,
    pub depth: usize,
    pub folder: bool,
    pub pinned: bool,
    pub icon: String,
}
impl Root {
    pub(crate) fn scratch_scope_name(&self, bound: bool) -> String {
        if bound && let Some(p) = self.active_project.and_then(|p| self.desk.project(p)) {
            return p.name.clone();
        }
        self.ui().text(ScratchGlobal).into()
    }
    pub(crate) fn scratch_rows(&self) -> Vec<TreeRow> {
        let mut rows = Vec::new();
        let mut stack = vec![(Header, 0)];
        while let Some((node, depth)) = stack.pop() {
            let (name, folder, pinned, icon) = match node {
                Header => (
                    self.ui().text(Scratches).to_owned(),
                    true,
                    false,
                    String::new(),
                ),
                Global | Repo => (
                    self.scratch_scope_name(node == Repo),
                    true,
                    false,
                    String::new(),
                ),
                Doc(NOTE) => (
                    self.ui().text(QuickNote).to_owned(),
                    false,
                    false,
                    "note.txt".into(),
                ),
                Doc(id) => {
                    let Some(item) = self.visible_scratch(id) else {
                        continue;
                    };
                    (
                        item.name.clone(),
                        item.folder,
                        item.pinned,
                        format!("x.{}", scratch::suffix(&item.language)),
                    )
                }
            };
            rows.push(TreeRow {
                node,
                name,
                depth,
                folder,
                pinned,
                icon,
            });
            if !folder || self.scratches.folded.contains(&node) {
                continue;
            }
            if node == Header {
                if self.scratches.catalog.items.keys().any(|id| {
                    self.visible_scratch(*id)
                        .is_some_and(|i| i.repository.is_some())
                }) {
                    stack.push((Repo, 1));
                }
                stack.extend([(Global, 1), (Doc(NOTE), 1)]);
                continue;
            }
            let mut children = self
                .scratches
                .catalog
                .items
                .iter()
                .filter(|(id, item)| {
                    **id != NOTE
                        && item.parent == node.id()
                        && (node != Global || item.repository.is_none())
                        && (node != Repo || item.repository.is_some())
                        && self.visible_scratch(**id).is_some()
                })
                .collect::<Vec<_>>();
            children.sort_by_key(|(_, item)| (!item.pinned, !item.folder, &item.name));
            stack.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|(id, _)| (Doc(*id), depth + 1)),
            );
        }
        rows
    }
    pub(crate) fn scratch_menu(&self, node: Node, cx: &gpui::App) -> Vec<Entry> {
        let action = |key| Entry::Item(key, Deed::Scratch(key));
        let Some(id) = node.id() else {
            return vec![
                action(NewScratchFile),
                action(NewPlainScratch),
                action(ShowScratchFiles),
                action(ScratchFolder),
            ];
        };
        let mut rows = Vec::new();
        if id == NOTE {
            rows.extend([
                action(QuickNote),
                action(ScratchCompare),
                action(ScratchExport),
            ]);
        } else if let Some(item) = self.visible_scratch(id) {
            if item.folder {
                rows.push(action(ScratchFolder));
            } else {
                rows.extend([
                    action(ScratchChange),
                    action(ScratchCompare),
                    action(ScratchExport),
                ]);
                match item.language.as_str() {
                    "json" => rows.extend([
                        Entry::Separator,
                        action(ScratchFormat),
                        action(ScratchMinify),
                        action(ScratchValidate),
                    ]),
                    "sql" => rows.extend([Entry::Separator, action(ScratchSql)]),
                    _ => {}
                }
            }
            rows.push(Entry::Separator);
            rows.push(action(if item.pinned {
                ScratchUnpin
            } else {
                ScratchPin
            }));
            if !item.folder {
                if item.repository.is_some() {
                    rows.push(action(ScratchGlobalize));
                } else if self
                    .active_project
                    .is_some_and(|p| self.scratches.repositories.contains_key(&p))
                {
                    rows.push(Entry::NamedItem(
                        format!(
                            "{} {}…",
                            self.ui().text(ScratchBind),
                            self.scratch_scope_name(true)
                        ),
                        Deed::Scratch(ScratchBind),
                    ));
                }
            }
            rows.extend([action(ScratchMove), action(ScratchRename)]);
        } else {
            return rows;
        }
        if let Some(item) = self.visible_scratch(id)
            && !item.folder
        {
            rows.push(action(ScratchDuplicate));
            if self
                .scratch_view(id)
                .is_some_and(|v| v.read(cx).write_failure().is_some())
            {
                rows.push(action(ScratchDiscard));
            }
        }
        if id != NOTE {
            rows.extend([Entry::Separator, action(ScratchDelete)]);
        }
        rows
    }
    pub(crate) fn scratch_command(
        &mut self,
        node: Node,
        key: Text,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.scratches.generation;
        let Some(seat) = self.active_seat() else {
            return;
        };
        if self.asking {
            return;
        }
        let id = node.id();
        if id.is_some_and(|i| i != NOTE && self.visible_scratch(i).is_none()) {
            return;
        }
        match key {
            ScratchFormat | ScratchValidate | ScratchMinify | ScratchSql => {
                if let Some(id) = id {
                    self.transform_scratch(id, key, w, cx);
                }
            }
            ScratchToggle => {
                if !self.scratches.folded.remove(&node) {
                    self.scratches.folded.insert(node);
                }
                cx.notify();
            }
            NewScratchFile => self.choose_scratch(w, cx),
            QuickNote | NewPlainScratch => {
                self.create_scratch("text", vec![], key == QuickNote, w, cx)
            }
            Open => {
                if let Some(id) = id {
                    self.open_scratch(id, None, w, cx)
                }
            }
            ScratchExport | ScratchCompare | ShowScratchFiles | ScratchMove | ScratchChange
            | ScratchFolder | ScratchRename => self.scratch_popup(node, key, w, cx),
            ScratchDelete | ScratchBind | ScratchGlobalize | ScratchDiscard => {
                let Some(id) = id else { return };
                let Some(item) = self.visible_scratch(id).cloned() else {
                    return;
                };
                if key != ScratchDiscard
                    && self.flush_scratches(
                        w,
                        cx,
                        |_, _, key| key == id,
                        move |r, w, cx| {
                            if r.active_seat() == Some(seat) && generation == r.scratches.generation
                            {
                                r.scratch_command(node, key, w, cx);
                            }
                        },
                    )
                {
                    return;
                }
                let title = format!("{} — {}", self.ui().text(key), item.name);
                let ui = self.ui();
                let mut detail = ui.text(ScratchConfirm).to_string();
                if key == ScratchBind {
                    detail.push_str(&format!(" · {}", self.scratch_scope_name(true)));
                }
                let buttons = [
                    gpui::PromptButton::new(ui.text(key).trim_end_matches('…')),
                    gpui::PromptButton::cancel(ui.text(Cancel)),
                ];
                self.asking = true;
                let answer =
                    crate::system::close_prompt::prompt(w, &title, Some(&detail), &buttons, cx);
                cx.spawn_in(w, async move |root, cx| {
                    let yes = answer.await == Ok(0);
                    let _ = root.update_in(cx, |r, w, cx| {
                        r.asking = false;
                        if yes
                            && generation == r.scratches.generation
                            && r.active_seat() == Some(seat)
                            && r.visible_scratch(id) == Some(&item)
                        {
                            r.mutate_scratch(node, key, String::new(), None, w, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ScratchPin | ScratchUnpin | ScratchDuplicate => {
                self.mutate_scratch(node, key, String::new(), None, w, cx)
            }
            _ => {}
        }
    }
    pub(super) fn mutate_scratch(
        &mut self,
        node: Node,
        key: Text,
        name: String,
        parent: Option<ScratchId>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.scratches.generation;
        let Some(seat) = self.active_seat() else {
            return;
        };
        let id = node.id().unwrap_or(NOTE);
        let old = node.id().and_then(|id| self.visible_scratch(id)).cloned();
        if node.id().is_some() && old.is_none() {
            return;
        }
        if id == NOTE && node.id().is_some() && !matches!(key, ScratchDuplicate | ScratchDiscard) {
            return;
        }
        let Some(project) = self.desk.project(seat.project) else {
            return;
        };
        let path = project.path.clone();
        let repo = self.scratches.repositories.get(&seat.project).cloned();
        let view = node.id().and_then(|i| self.scratch_view(i));
        let lock = matches!(
            key,
            ScratchDelete | ScratchDiscard | ScratchBind | ScratchGlobalize
        );
        let mut base = None;
        let mut bytes = None;
        if let Some(v) = &view {
            let f = v.read(cx);
            let src = f.scratch.as_ref().unwrap();
            if lock && (src.writing || (key != ScratchDiscard && f.is_dirty())) {
                self.fail(self.ui().text(ScratchStale).into());
                return;
            }
            base = Some(src.base.clone());
            if key == ScratchDuplicate {
                bytes = Some(f.line_ending().apply(&f.scratch_text(cx)).into_bytes());
            }
            v.update(cx, |f, cx| {
                f.scratch.as_mut().unwrap().untouched = false;
                if lock {
                    f.scratch_lock(true, cx);
                }
            });
        }
        let linked = (key == ScratchBind).then(|| {
            self.desk
                .projects()
                .map(|p| (p.id, p.path.clone()))
                .collect::<std::collections::HashMap<_, _>>()
        });
        let expected = old.clone();
        self.scratches.issued += 1;
        let ticket = self.scratches.issued;
        let work = self.scratch_queue(cx).submit(move |db| {
            db.check()?;
            let denied = || io::Error::from(io::ErrorKind::InvalidInput);
            if node.id().is_some() && db.catalog.items.get(&id) != expected.as_ref() {
                return Err(denied());
            }
            let scoped = node == Repo
                || key == ScratchBind
                || expected.as_ref().is_some_and(|i| i.repository.is_some());
            if scoped
                && (repo.is_none()
                    || crate::repository_settings::resolve_repository(&path)
                        .ok()
                        .and_then(|i| Repository::of(&i))
                        != repo)
            {
                return Err(denied());
            }
            let mut created = None;
            match key {
                ScratchFolder => {
                    let repository = if node == Repo {
                        repo
                    } else {
                        expected.and_then(|i| i.repository)
                    };
                    db.update(|c| {
                        c.items.insert(
                            ScratchId::new_v4(),
                            Item {
                                name,
                                repository,
                                language: "text".into(),
                                folder: true,
                                parent: node.id(),
                                pinned: false,
                                generated: false,
                            },
                        );
                        Ok(())
                    })?;
                }
                ScratchDelete => {
                    if !expected.ok_or_else(denied)?.folder && base.is_none() {
                        base = Some(db.read(id)?);
                    }
                    db.delete(id, base.as_ref())?;
                }
                ScratchDiscard => {}
                ScratchDuplicate => {
                    let mut copy = expected.ok_or_else(denied)?;
                    if copy.folder {
                        return Err(denied());
                    }
                    let data = match bytes {
                        Some(b) => b,
                        None => db.read(id)?.bytes.to_vec(),
                    };
                    let new = ScratchId::new_v4();
                    copy.pinned = false;
                    copy.generated = true;
                    db.catalog.number(new, &mut copy);
                    created = Some(db.insert(new, copy, &data)?);
                }
                _ => db.update(|c| {
                    let mut item = expected.ok_or_else(denied)?;
                    match key {
                        ScratchRename => {
                            item.name = name;
                            item.generated = false;
                        }
                        ScratchChange => {
                            item.language = name;
                            c.remember(&item.language);
                            if item.generated {
                                c.number(id, &mut item);
                            }
                        }
                        ScratchPin | ScratchUnpin => item.pinned = key == ScratchPin,
                        ScratchMove => item.parent = parent,
                        ScratchBind | ScratchGlobalize => {
                            item.parent = None;
                            item.repository = if key == ScratchBind { repo } else { None };
                            if let Some(projects) = linked {
                                c.open.retain(|p| {
                                    p.id != id
                                        || p.project == seat.project
                                        || projects.get(&p.project).is_some_and(|path| {
                                            crate::repository_settings::resolve_repository(path)
                                                .ok()
                                                .and_then(|i| Repository::of(&i))
                                                == item.repository
                                        })
                                });
                            }
                        }
                        _ => return Err(denied()),
                    }
                    c.items.insert(id, item);
                    Ok(())
                })?,
            }
            Ok((db.catalog.clone(), created))
        });
        cx.spawn_in(w, async move |root, cx| {
            let answer = work.await;
            let _ = root.update_in(cx, |r, w, cx| {
                if lock && let Some(v) = view {
                    v.update(cx, |f, cx| f.scratch_lock(false, cx));
                }
                cx.notify();
                let Ok((catalog, created)) = answer else {
                    r.fail(r.ui().text(ScratchInvalid).into());
                    return;
                };
                if ticket > r.scratches.received {
                    r.scratches.catalog = catalog;
                    r.scratches.received = ticket;
                }
                if let Some((new, base)) = created {
                    if generation == r.scratches.generation {
                        r.present_scratch(seat, new, Some(base), false, w, cx);
                    }
                    return;
                }
                if let Some(item) = r.scratches.catalog.items.get(&id)
                    && let Some(v) = r.scratch_view(id)
                {
                    v.update(cx, |f, cx| f.scratch_metadata(item, cx));
                }
                if lock {
                    r.revoke_scratches(id, matches!(key, ScratchDelete | ScratchDiscard), cx);
                    if generation != r.scratches.generation || r.active_seat() != Some(seat) {
                        return;
                    }
                    r.close_menu_for_switch();
                    if matches!(r.picker.as_ref().map(|p| &p.holds), Some(Holds::Scratch(_))) {
                        r.close_picker(Focus::Back, w, cx);
                    }
                    if key == ScratchDiscard {
                        r.open_scratch(id, None, w, cx);
                    }
                    r.refocus(w, cx);
                }
            });
        })
        .detach();
    }
    fn revoke_scratches(&mut self, id: ScratchId, all: bool, cx: &mut Context<Self>) {
        let repository = self
            .scratches
            .catalog
            .items
            .get(&id)
            .and_then(|i| i.repository.as_ref());
        let mut close = Vec::new();
        for t in &self.tabs {
            if all
                || (repository.is_some()
                    && repository != self.scratches.repositories.get(&t.seat.project))
            {
                for (pane, b) in t.panes.bodies() {
                    if matches!(b, Body::Scratch{id:k,..} if *k==id)
                        || matches!(b,Body::ScratchDiff{ids,..} if ids.contains(&id))
                    {
                        close.push((t.id, pane));
                    }
                }
            }
        }
        for (tab, pane) in close {
            self.close_pane(tab, pane, cx);
        }
        self.scratches.selected = None;
    }
}

impl Root {
    pub(crate) fn select_scratch_row(
        &mut self,
        node: Node,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(i) = self.scratch_rows().iter().position(|r| r.node == node) else {
            return;
        };
        let index = self.scratch_tree_offset() + i;
        self.scratches.selected = Some(node);
        if let Some(tree) = self.tree_mut() {
            tree.selected = None;
            tree.library_selected = None;
            tree.files = Default::default();
            tree.speed = None;
            w.focus(&tree.focus, cx);
            tree.scroll.scroll_to_item(index, gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }
    pub(crate) fn scratch_tree_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &event.keystroke;
        let switch = key.key == "tab"
            && !key.modifiers.platform
            && !key.modifiers.control
            && !key.modifiers.alt;
        let Some(node) = self.scratches.selected else {
            if switch {
                self.select_scratch_row(Header, w, cx);
            }
            return switch;
        };
        let rows = self.scratch_rows();
        let Some(index) = rows.iter().position(|r| r.node == node) else {
            self.scratches.selected = None;
            return false;
        };
        let row = &rows[index];
        let folded = self.scratches.folded.contains(&node);
        match event.keystroke.key.as_str() {
            "tab" | "up" if switch || (key.key == "up" && index == 0) => {
                self.scratches.selected = None;
                let last = self
                    .tree()
                    .map_or(0, |s| s.tree.rows().len().saturating_sub(1));
                self.select_tree_row(crate::Origin::Project, last);
                cx.notify();
            }
            "up" => self.select_scratch_row(rows[index - 1].node, w, cx),
            "down" => {
                if let Some(next) = rows.get(index + 1) {
                    self.select_scratch_row(next.node, w, cx)
                }
            }
            "left" if !row.folder || folded => {
                if let Some(parent) = rows[..index].iter().rev().find(|r| r.depth < row.depth) {
                    self.select_scratch_row(parent.node, w, cx)
                }
            }
            "right" if row.folder && !folded => {
                if let Some(child) = rows.get(index + 1).filter(|r| r.depth > row.depth) {
                    self.select_scratch_row(child.node, w, cx)
                }
            }
            "f10" | "contextmenu" => self.open_menu(
                crate::view::menu::Target::Scratch(node),
                crate::view::menu::Anchor::Pointer(w.mouse_position()),
                w,
                cx,
            ),
            "enter" | "left" | "right" | "space" => {
                self.scratch_command(node, if row.folder { ScratchToggle } else { Open }, w, cx)
            }
            "escape" => {
                self.scratches.selected = None;
                self.refocus(w, cx);
            }
            _ => return false,
        }
        true
    }
}
