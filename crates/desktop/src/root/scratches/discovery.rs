use super::*;
use Text::*;
use std::{
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub(super) enum Choice {
    Language(&'static str),
    Input,
    Folder(Option<ScratchId>),
    Document(ScratchId, Option<Hit>),
}
#[derive(Clone)]
pub(super) struct Hit {
    range: Range<usize>,
    version: Version,
}
#[derive(Clone)]
enum Version {
    Live(gpui::EntityId, u64),
    Disk(Snapshot),
}
impl Row {
    fn named(title: String, detail: String, icon: String, choice: Choice) -> Self {
        Self {
            title,
            detail,
            icon,
            choice,
        }
    }
}
impl Root {
    pub(super) fn scratch_popup(
        &mut self,
        node: Node,
        title: Text,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let (placeholder, hint) = match title {
            NewScratchFile => (ScratchLanguage, ScratchCreateHint),
            ScratchChange => (ScratchLanguage, ScratchApplyHint),
            ShowScratchFiles | ScratchCompare => (ScratchQuery, ScratchOpenHint),
            ScratchExport => (ScratchDestination, ScratchApplyHint),
            _ => (ScratchName, ScratchApplyHint),
        };
        let popup = Popup {
            seat,
            destination: None,
            node,
            title,
            placeholder,
            hint,
            rows: Vec::new(),
            loading: false,
            partial: false,
            cancel: Default::default(),
        };
        self.open_picker(
            Holds::Scratch(Box::new(popup)),
            Some(seat.project),
            Scroll::children(),
            w,
            cx,
        );
        if matches!(title, ScratchRename | ScratchExport)
            && let Some(item) = node.id().and_then(|id| self.visible_scratch(id)).cloned()
        {
            self.picker.as_mut().unwrap().picker.prefill(item.name);
        }
        if title == ScratchExport {
            let path = self.project_root().unwrap();
            let p = self.current_scratch_popup().unwrap();
            p.loading = true;
            let token = p.cancel.clone();
            let capture = cx
                .background_executor()
                .spawn(async move { crate::file_operations::ExportRoot::capture(&path) });
            cx.spawn_in(w, async move |r, cx| {
                let result = capture.await;
                let _ = r.update_in(cx, |r, w, cx| {
                    let Some(p) = r
                        .current_scratch_popup()
                        .filter(|p| Arc::ptr_eq(&token, &p.cancel))
                    else {
                        return;
                    };
                    let Ok(destination) = result else {
                        r.close_picker(Focus::Back, w, cx);
                        r.fail(r.ui().text(ScratchExportFailed).into());
                        return;
                    };
                    p.destination = Some(destination);
                    r.scratch_edited(w, cx);
                    r.settle_picker();
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.scratch_edited(w, cx);
        }
        self.settle_picker();
    }
    pub(crate) fn scratch_edited(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.picker.as_ref() else {
            return;
        };
        let Holds::Scratch(popup) = &open.holds else {
            return;
        };
        if self.active_seat() != Some(popup.seat)
            || (popup.title == ScratchExport && popup.destination.is_none())
        {
            return;
        }
        let (node, title, query) = (popup.node, popup.title, open.picker.query().to_owned());
        let ui = self.ui();
        let mut rows = Vec::new();
        match title {
            NewScratchFile | ScratchChange => {
                rows = language_rows(&query, &self.scratches.catalog.languages, ui)
            }
            ScratchMove => {
                let Some(current) = node.id().and_then(|id| self.visible_scratch(id)) else {
                    return;
                };
                let mut folders =
                    vec![(None, self.scratch_scope_name(current.repository.is_some()))];
                for (id, item) in &self.scratches.catalog.items {
                    if item.folder
                        && item.repository == current.repository
                        && Some(*id) != node.id()
                    {
                        let mut path = item.name.clone();
                        let mut p = item.parent;
                        while let Some(key) = p {
                            let parent = &self.scratches.catalog.items[&key];
                            path = format!("{}/{path}", parent.name);
                            p = parent.parent;
                        }
                        folders.push((Some(*id), path));
                    }
                }
                for (i, _) in fuzzy::rank(&query, &folders, |f| &f.1, fuzzy::Shape::Name) {
                    rows.push(Row::named(
                        folders[i].1.clone(),
                        String::new(),
                        String::new(),
                        Choice::Folder(folders[i].0),
                    ));
                }
            }
            ShowScratchFiles | ScratchCompare => {
                let ids = if query.is_empty() && title == ShowScratchFiles {
                    self.scratches.catalog.recent.clone()
                } else {
                    self.scratches.catalog.items.keys().copied().collect()
                };
                for id in ids {
                    let Some(item) = self.visible_scratch(id) else {
                        continue;
                    };
                    if item.folder || node.id() == Some(id) {
                        continue;
                    }
                    let title = if id == scratch::NOTE {
                        ui.text(QuickNote).to_owned()
                    } else {
                        item.name.clone()
                    };
                    rows.push(Row::named(
                        title,
                        self.scratch_scope_name(item.repository.is_some()),
                        format!("x.{}", scratch::suffix(&item.language)),
                        Choice::Document(id, None),
                    ));
                }
                if !query.is_empty() {
                    self.search_scratches(rows, query, cx);
                    return;
                }
            }
            _ => {
                if !query.trim().is_empty() {
                    rows.push(Row::named(
                        query,
                        String::new(),
                        String::new(),
                        Choice::Input,
                    ));
                }
            }
        }
        if let Some(p) = self.current_scratch_popup() {
            p.cancel.store(true, Ordering::Relaxed);
            p.rows = rows;
            p.loading = false;
            p.partial = false;
        }
    }
    fn current_scratch_popup(&mut self) -> Option<&mut Popup> {
        let seat = self.active_seat()?;
        match &mut self.picker.as_mut()?.holds {
            Holds::Scratch(p) if p.seat == seat => Some(p),
            _ => None,
        }
    }
    fn search_scratches(&mut self, docs: Vec<Row>, query: String, cx: &mut Context<Self>) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let popup = self.current_scratch_popup().unwrap();
        popup.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        popup.cancel = cancel.clone();
        popup.rows.clear();
        popup.loading = true;
        popup.partial = false;
        let mut live = std::collections::HashMap::new();
        let mut budget = 32 * 1024 * 1024usize;
        for row in &docs {
            if let Choice::Document(id, _) = row.choice
                && let Some(v) = self.scratch_view(id)
            {
                let f = v.read(cx);
                let revision = f.scratch.as_ref().unwrap().revision;
                let value = if f.editor().is_some_and(|e| e.read(cx).text().len() > budget) {
                    None
                } else {
                    let s = f.scratch_text(cx);
                    budget = budget.saturating_sub(s.len());
                    Some((s, Version::Live(v.entity_id(), revision)))
                };
                live.insert(id, value);
            }
        }
        let token = cancel.clone();
        let repo = self.scratches.repositories.get(&seat.project).cloned();
        let result = self.scratch_queue(cx).submit(move |db| {
            db.check()?;
            let visible = |id: &ScratchId| {
                db.catalog
                    .items
                    .get(id)
                    .is_some_and(|i| i.repository.is_none() || i.repository == repo)
            };
            let mut rows = Vec::new();
            let mut partial = false;
            for (i, _) in fuzzy::rank(&query, &docs, |r| &r.title, fuzzy::Shape::Name) {
                if let Choice::Document(id, _) = docs[i].choice
                    && visible(&id)
                {
                    rows.push(docs[i].clone());
                }
            }
            let query = crate::search::Query {
                text: query,
                ..Default::default()
            };
            for row in docs {
                if token.load(Ordering::Relaxed) {
                    break;
                }
                if rows.len() >= 200 {
                    partial = true;
                    break;
                }
                let Choice::Document(id, _) = row.choice else {
                    continue;
                };
                if !visible(&id) {
                    continue;
                }
                let data = match live.remove(&id) {
                    Some(value) => value,
                    None => {
                        if budget == 0 {
                            partial = true;
                            continue;
                        }
                        db.read(id).ok().and_then(|s| {
                            if s.bytes.len() > budget {
                                budget = 0;
                                return None;
                            }
                            budget -= s.bytes.len();
                            let crate::highlight::Text::Source { text, .. } =
                                crate::highlight::Text::of(&s.bytes)
                            else {
                                return None;
                            };
                            Some((text, Version::Disk(s)))
                        })
                    }
                };
                let Some((text, version)) = data else {
                    partial = true;
                    continue;
                };
                let Ok(Some(found)) =
                    crate::document_search::matches_cancellable(&text, &query, "", false, || {
                        token.load(Ordering::Relaxed)
                    })
                else {
                    partial = true;
                    continue;
                };
                let (mut offset, mut line) = (0, 1);
                for m in found {
                    if rows.len() >= 200 {
                        partial = true;
                        break;
                    }
                    let prefix = &text[offset..m.range.start];
                    line += prefix.bytes().filter(|b| *b == b'\n').count();
                    offset = m.range.start;
                    let start = prefix.rsplit_once('\n').map_or(prefix, |(_, s)| s);
                    let before = &start[start.char_indices().rev().nth(23).map_or(0, |(a, _)| a)..];
                    let snippet = text[m.range.start..]
                        .chars()
                        .take_while(|c| *c != '\n')
                        .take(90)
                        .collect::<String>();
                    let mut row = row.clone();
                    row.detail = format!("{}  ·  {line}: {before}{snippet}", row.detail);
                    row.choice = Choice::Document(
                        id,
                        Some(Hit {
                            range: m.range.clone(),
                            version: version.clone(),
                        }),
                    );
                    rows.push(row);
                }
            }
            partial |= rows.len() > 200;
            rows.truncate(200);
            Ok((rows, partial))
        });
        cx.spawn(async move |root, cx| {
            let result = result.await;
            let _ = root.update(cx, |r, cx| {
                if r.active_seat() != Some(seat) || cancel.load(Ordering::Relaxed) {
                    return;
                }
                if let Some(p) = r.current_scratch_popup()
                    && Arc::ptr_eq(&cancel, &p.cancel)
                {
                    (p.rows, p.partial) = result.unwrap_or((vec![], true));
                    p.loading = false;
                    r.settle_picker();
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(crate) fn scratch_take(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.current_scratch_popup() else {
            return;
        };
        let (node, key) = (p.node, p.title);
        let Some(row) = p.rows.get(index).cloned() else {
            return;
        };
        let destination = p.destination.take();
        self.close_picker(Focus::Back, w, cx);
        match row.choice {
            Choice::Language(lang) if key == NewScratchFile => {
                self.create_scratch(lang, vec![], false, w, cx)
            }
            Choice::Language(lang) => self.mutate_scratch(node, key, lang.into(), None, w, cx),
            Choice::Folder(parent) => self.mutate_scratch(node, key, String::new(), parent, w, cx),
            Choice::Input if key == ScratchExport => {
                if let (Some(id), Some(root)) = (node.id(), destination) {
                    self.export_scratch(id, root, row.title.into(), w, cx)
                }
            }
            Choice::Document(id, _) if key == ScratchCompare => {
                if let Some(left) = node.id() {
                    self.compare_scratches(left, id, w, cx)
                }
            }
            Choice::Input => self.mutate_scratch(node, key, row.title, None, w, cx),
            Choice::Document(id, hit) => self.open_scratch(id, hit, w, cx),
        }
    }
    pub(super) fn open_scratch(
        &mut self,
        id: ScratchId,
        hit: Option<Hit>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        if id == scratch::NOTE && self.visible_scratch(id).is_none() {
            self.create_scratch("text", Vec::new(), true, w, cx);
            return;
        }
        let Some(item) = self.visible_scratch(id).cloned() else {
            return;
        };
        let live = self.scratch_view(id).is_some();
        self.scratch_job(
            w,
            cx,
            move |db| {
                if db.catalog.items.get(&id) != Some(&item) {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                let base = if live { None } else { Some(db.read(id)?) };
                db.update(|c| {
                    c.touch(id);
                    Ok(())
                })?;
                Ok(base)
            },
            move |r, base, w, cx| {
                if r.active_seat() != Some(seat) || r.visible_scratch(id).is_none() {
                    return;
                }
                if let Some(hit) = &hit {
                    let compatible = match &hit.version {
                        Version::Live(entity, revision) => r.scratch_view(id).is_some_and(|v| {
                            v.entity_id() == *entity
                                && v.read(cx).scratch.as_ref().unwrap().revision == *revision
                        }),
                        Version::Disk(s) => {
                            base.as_ref() == Some(s) && r.scratch_view(id).is_none()
                        }
                    };
                    if !compatible {
                        r.fail(r.ui().text(ScratchStale).into());
                        return;
                    }
                }
                r.present_scratch(seat, id, base, false, w, cx);
                if let Some(hit) = hit
                    && let Some(view) = r.scratch_view(id)
                    && let Some(e) = view.read(cx).editor().cloned()
                {
                    e.update(cx, |e, cx| e.set_selected_range(hit.range, cx));
                }
            },
        );
    }
}
impl Drop for Popup {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
