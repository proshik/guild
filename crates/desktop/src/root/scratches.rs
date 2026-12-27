use super::picker::{Focus, Holds, Scroll};
use crate::{
    Body, Root, Tab, actions,
    file_tab::{FileTab, scratch::Source},
    fuzzy,
    highlight::Language,
    i18n::{Text, Ui},
    scratch::{self, Catalog, Queue, ScratchId, Snapshot, Store},
};
use gpui::{Context, Entity, Window, prelude::*};
use guild_session::Seat;
use std::io;

mod capture;
mod discovery;
mod lifecycle;
mod organise;
mod transform;
use discovery::Choice;
pub(crate) use organise::{Node, TreeRow};
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(crate) struct State {
    pub catalog: Catalog,
    pub repositories: std::collections::HashMap<guild_session::ProjectId, scratch::Repository>,
    queue: Option<Queue>,
    layout: lifecycle::Layout,
    pub selected: Option<Node>,
    pub folded: std::collections::HashSet<Node>,
    seat: Option<Seat>,
    generation: u64,
    returning: Option<crate::TabId>,
    issued: u64,
    received: u64,
}
pub(crate) struct Popup {
    seat: Seat,
    destination: Option<crate::file_operations::ExportRoot>,
    pub title: Text,
    pub placeholder: Text,
    pub hint: Text,
    pub rows: Vec<Row>,
    node: Node,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub partial: bool,
    pub loading: bool,
}
#[derive(Clone)]
pub(crate) struct Row {
    pub title: String,
    pub detail: String,
    pub icon: String,
    choice: Choice,
}
fn language_title(name: &str, ui: Ui) -> String {
    match name {
        "text" => ui.text(Text::ScratchPlain).into(),
        "cpp" => "C++".into(),
        "csharp" => "C#".into(),
        "javascript" => "JavaScript".into(),
        "typescript" => "TypeScript".into(),
        "sql" | "json" | "jsonc" | "html" | "css" | "scss" | "xml" | "hcl" | "yaml" | "ini"
        | "tsx" | "toml" | "php" => name.to_uppercase(),
        _ => format!("{}{}", name[..1].to_uppercase(), &name[1..]),
    }
}
fn language_rows(query: &str, recent: &[String], ui: Ui) -> Vec<Row> {
    let mut names = std::iter::once("text")
        .chain(Language::ALL.iter().map(|l| l.name))
        .collect::<Vec<_>>();
    names.sort_by_key(|name| recent.iter().position(|s| s == name).unwrap_or(usize::MAX));
    let keys: Vec<_> = names
        .iter()
        .map(|name| {
            format!(
                "{} {} .{}",
                language_title(name, ui),
                name,
                scratch::language(name).map_or_else(|| "txt".into(), |l| l.suffixes.join(" ."))
            )
        })
        .collect();
    fuzzy::rank(query, &keys, |k| k, fuzzy::Shape::Name)
        .into_iter()
        .map(|(index, _)| {
            let language = names[index];
            let ext = scratch::suffix(language);
            let mut detail = format!(".{ext}");
            if recent.iter().any(|l| l == language) {
                detail.push_str("   ·   ");
                detail.push_str(ui.text(Text::ScratchRecent));
            }
            Row {
                title: language_title(language, ui),
                detail,
                icon: format!("scratch.{ext}"),
                choice: Choice::Language(language),
            }
        })
        .collect()
}

impl Root {
    pub(crate) fn bind_scratches(&self, root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        if self.active_seat().is_none() || self.asking {
            return root;
        }
        root.on_action(cx.listener(|r, _: &actions::ScratchFromClipboard, w, cx| {
            let text = cx.read_from_clipboard().and_then(|c| c.text());
            r.import_scratch(text, None, w, cx);
        }))
        .on_action(cx.listener(|r, _: &actions::ScratchFromSelection, w, cx| {
            use gpui::Focusable;
            let (text, lang) = if let Some(terminal) = r
                .terminals()
                .into_iter()
                .find(|view| view.read(cx).focus_handle(cx).is_focused(w))
            {
                (terminal.read(cx).selected_source(), None)
            } else {
                r.active_body()
                    .filter(|body| body.focus_handle(cx).is_some_and(|f| f.is_focused(w)))
                    .and_then(|b| b.scratch_selection(cx))
                    .map_or((None, None), |(text, lang)| (Some(text), lang))
            };
            r.import_scratch(text, lang, w, cx);
        }))
        .on_action(cx.listener(|r, _: &actions::ShowScratchFiles, w, cx| {
            r.scratch_popup(Node::Header, Text::ShowScratchFiles, w, cx)
        }))
        .on_action(
            cx.listener(|root, _: &actions::NewScratchFile, w, cx| root.choose_scratch(w, cx)),
        )
        .on_action(cx.listener(|root, _: &actions::NewPlainScratch, w, cx| {
            root.create_scratch("text", Vec::new(), false, w, cx)
        }))
        .on_action(cx.listener(|root, _: &actions::QuickNote, w, cx| {
            root.create_scratch("text", Vec::new(), true, w, cx)
        }))
    }
    pub(crate) fn choose_scratch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scratch_popup(Node::Header, Text::NewScratchFile, window, cx);
    }
    pub(crate) fn remove_blank(&mut self, view: &Entity<FileTab>, cx: &mut Context<Self>) {
        let file = view.read(cx);
        let Some(source) = file.scratch.as_ref() else {
            return;
        };
        let id = source.id;
        if !source.untouched
            || source.writing
            || file.is_dirty()
            || file.write_failure().is_some()
            || !source.base.bytes.is_empty()
            || !file.scratch_text(cx).is_empty()
            || self.scratch_view(id).is_some()
        {
            return;
        }
        let Some(item) = self.scratches.catalog.items.get(&id).cloned() else {
            return;
        };
        self.scratches.issued += 1;
        let ticket = self.scratches.issued;
        let expected = source.base.clone();
        let future = source.queue.submit(move |store| {
            if store.catalog.items.get(&id) != Some(&item) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            store.delete(id, Some(&expected))?;
            Ok(store.catalog.clone())
        });
        cx.spawn(async move |root, cx| {
            let result = future.await;
            let _ = root.update(cx, |root, cx| {
                if let Err(e) = result {
                    root.fail(format!("{}: {e}", root.ui().text(Text::ScratchUnavailable)));
                } else if let Ok(catalog) = result
                    && ticket > root.scratches.received
                {
                    root.scratches.received = ticket;
                    root.scratches.catalog = catalog;
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn activate_scratch_seat(&mut self) {
        let seat = self.active_seat();
        self.scratches.seat = seat;
        self.scratches.generation += 1;
        self.scratches.returning = None;
        if let Some(seat) = seat {
            self.scratches.repositories.remove(&seat.project);
            self.scratches.returning = self
                .tabs
                .iter()
                .find(|tab| {
                    tab.seat == seat
                        && Some(tab.area) == self.focused_area()
                        && self.stage.remembered(tab.area, &[tab.id]).is_some()
                        && tab.body().is_some_and(|b| !self.scratch_accessible(b))
                })
                .map(|t| t.id);
        }
        self.scratches.selected = None;
        if matches!(
            self.picker.as_ref().map(|p| &p.holds),
            Some(Holds::Scratch(_))
        ) {
            self.picker = None;
            self.focusing_front = true;
        }
    }
    fn scratch_queue(&mut self, cx: &gpui::App) -> Queue {
        self.scratches
            .queue
            .get_or_insert_with(|| Queue::new(self.integrations.state_dir(), cx))
            .clone()
    }
    fn scratch_job<T: Send + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        work: impl FnOnce(&mut Store) -> io::Result<T> + Send + 'static,
        done: impl FnOnce(&mut Root, T, &mut Window, &mut Context<Root>) + 'static,
    ) {
        self.scratches.issued += 1;
        let ticket = self.scratches.issued;
        let generation = self.scratches.generation;
        let future = self.scratch_queue(cx).submit(move |store| {
            let value = work(store)?;
            Ok((store.catalog.clone(), value))
        });
        cx.spawn_in(window, async move |root, cx| {
            let result = future.await;
            let _ = root.update_in(cx, |root, window, cx| {
                match result {
                    Ok((catalog, value)) => {
                        if ticket > root.scratches.received {
                            root.scratches.received = ticket;
                            root.scratches.catalog = catalog;
                        }
                        if generation == root.scratches.generation {
                            done(root, value, window, cx);
                        }
                    }
                    Err(e) => {
                        root.fail(format!("{}: {e}", root.ui().text(Text::ScratchUnavailable)))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn create_scratch(
        &mut self,
        language: &'static str,
        bytes: Vec<u8>,
        note: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        if note && self.scratch_view(scratch::NOTE).is_some() {
            self.present_scratch(seat, scratch::NOTE, None, false, window, cx);
            return;
        }
        let untouched = !note && bytes.is_empty();
        self.scratch_job(
            window,
            cx,
            move |db| db.create(language, &bytes, note),
            move |root, (id, base), window, cx| {
                root.present_scratch(seat, id, Some(base), untouched, window, cx)
            },
        );
    }
    pub(crate) fn scratch_view(&self, id: ScratchId) -> Option<Entity<FileTab>> {
        self.tabs
            .iter()
            .flat_map(Tab::bodies)
            .find_map(|b| match b {
                Body::Scratch { id: key, tab } if *key == id => Some(tab.clone()),
                _ => None,
            })
    }
    fn present_scratch(
        &mut self,
        seat: Seat,
        id: ScratchId,
        base: Option<Snapshot>,
        untouched: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_seat() != Some(seat) {
            return;
        }
        let Some(item) = self.visible_scratch(id).cloned() else {
            return;
        };
        if let Some((tab, pane)) =
            self.find_showing(seat, |b| matches!(b,Body::Scratch{id:key,..} if *key==id))
        {
            self.focus_pane(tab, pane, cx);
            self.show_tab(tab, cx);
        } else {
            let Some(tab) = self.scratch_editor(id, base, untouched, &item, window, cx) else {
                return;
            };
            let made = self.adopt(seat, seat.project, Body::Scratch { id, tab }, cx);
            self.show_tab(made, cx);
        }
        if let Some(tree) = self.tree_mut() {
            tree.selected = None;
            tree.files = Default::default();
            tree.library_selected = None;
        }
        self.scratches.selected = Some(Node::Doc(id));
        self.refocus(window, cx);
    }
    fn scratch_editor(
        &mut self,
        id: ScratchId,
        base: Option<Snapshot>,
        untouched: bool,
        item: &scratch::Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<FileTab>> {
        Some(if let Some(tab) = self.scratch_view(id) {
            tab
        } else {
            let base = base?;
            let source = Source {
                id,
                base,
                queue: self.scratch_queue(cx),
                untouched,
                writing: false,
                waiters: Vec::new(),
                revision: 0,
            };
            let view = cx.new(|cx| {
                FileTab::from_scratch(source, item, self.file_look(), self.ui(), window, cx)
            });
            cx.observe(&view, |_, _, cx| cx.notify()).detach();
            view
        })
    }
}
