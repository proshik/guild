use super::*;
use std::path::PathBuf;

impl Body {
    pub(crate) fn scratch_selection(
        &self,
        cx: &gpui::App,
    ) -> Option<(String, Option<&'static str>)> {
        let (text, language) = match self {
            Body::File {
                tab,
                presentation: None,
                ..
            }
            | Body::Scratch { tab, .. } => {
                let file = tab.read(cx);
                let selected = file.editor()?.read(cx).selected_text().to_string();
                (file.line_ending().apply(&selected), file.language())
            }
            Body::Terminal { view, .. } => (view.read(cx).selected_source()?, None),
            Body::ScratchDiff { tab, .. } | Body::Diff { tab, .. } => {
                let (text, path) = tab.read(cx).selected_source()?;
                (text.to_owned(), Language::of(path))
            }
            _ => return None,
        };
        (!text.is_empty()).then_some((text, language.map(|l| l.name)))
    }
}
fn recognise(text: &str) -> &'static str {
    if let Some(lang) = Language::of_shebang(text.lines().next().unwrap_or_default()) {
        return lang.name;
    }
    if text.trim_start().starts_with(['[', '{'])
        && serde_json::from_str::<&serde_json::value::RawValue>(text).is_ok()
    {
        return "json";
    }
    if text.len() as u64 <= crate::file_tab::HIGHLIGHT_LIMIT
        && text
            .split_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("select"))
    {
        let mut parser = tree_sitter::Parser::new();
        if parser
            .set_language(&(crate::grammars::of("sql").unwrap().language)())
            .is_ok()
            && let Some(tree) = parser.parse(text, None)
            && !tree.root_node().has_error()
            && tree.root_node().named_child_count() == 1
        {
            return "sql";
        }
    }
    "text"
}
impl Root {
    pub(crate) fn import_scratch(
        &mut self,
        text: Option<String>,
        language: Option<&'static str>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let Some(text) = text.filter(|s| {
            !s.is_empty() && !s.contains('\0') && s.len() as u64 <= crate::file_tab::OPEN_LIMIT
        }) else {
            self.fail(self.ui().text(Text::ScratchImportError).into());
            cx.notify();
            return;
        };
        let work = cx.background_executor().spawn(async move {
            let lang = language.unwrap_or_else(|| recognise(&text));
            let bytes = if text.contains("\r\n") {
                text.replace("\r\n", "\n")
                    .replace('\n', "\r\n")
                    .into_bytes()
            } else {
                text.into_bytes()
            };
            (lang, bytes)
        });
        cx.spawn_in(w, async move |r, cx| {
            let (lang, bytes) = work.await;
            let _ = r.update_in(cx, |r, w, cx| {
                if r.active_seat() == Some(seat) {
                    r.create_scratch(lang, bytes, false, w, cx);
                }
            });
        })
        .detach();
    }
    fn scratch_bytes(&self, id: ScratchId, cx: &gpui::App) -> Option<Vec<u8>> {
        let view = self.scratch_view(id)?;
        let f = view.read(cx);
        Some(f.line_ending().apply(&f.scratch_text(cx)).into_bytes())
    }
    pub(super) fn compare_scratches(
        &mut self,
        left: ScratchId,
        right: ScratchId,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let (Some(a), Some(b)) = (self.visible_scratch(left), self.visible_scratch(right)) else {
            return;
        };
        if left == right || a.folder || b.folder {
            return;
        }
        let ids = [left, right];
        let items = [a.clone(), b.clone()];
        let labels = ids.map(|id| {
            if id == scratch::NOTE {
                self.ui().text(Text::QuickNote).to_owned()
            } else {
                self.scratches.catalog.items[&id].name.clone()
            }
        });
        let [a, b] = ids.map(|id| self.scratch_bytes(id, cx));
        self.scratch_job(
            w,
            cx,
            move |db| {
                db.check()?;
                let read = |index: usize, bytes: Option<Vec<u8>>| {
                    let id = ids[index];
                    if db.catalog.items.get(&id) != Some(&items[index]) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    bytes.map_or_else(|| db.read(id).map(|s| s.bytes.to_vec()), Ok)
                };
                Ok([read(0, a)?, read(1, b)?])
            },
            move |r, texts, w, cx| {
                if r.active_seat() != Some(seat)
                    || ids.iter().any(|id| r.visible_scratch(*id).is_none())
                {
                    return;
                }
                let tab = cx.new(|cx| {
                    crate::diff_tab::DiffTab::open_pair(
                        labels,
                        texts,
                        r.settings.diff_view,
                        r.file_look(),
                        r.ui(),
                        cx,
                    )
                });
                let made = r.adopt(seat, seat.project, Body::ScratchDiff { ids, tab }, cx);
                r.show_tab(made, cx);
                r.refocus(w, cx);
            },
        );
    }
    pub(super) fn export_scratch(
        &mut self,
        id: ScratchId,
        path: PathBuf,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let Some(item) = self.visible_scratch(id).cloned() else {
            return;
        };
        let Some(root) = self.project_root() else {
            return;
        };
        let current = self.scratch_bytes(id, cx);
        let target = path.clone();
        let work = self.scratch_queue(cx).submit(move |db| {
            db.check()?;
            if db.catalog.items.get(&id) != Some(&item) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let bytes = current.map_or_else(|| db.read(id).map(|s| s.bytes.to_vec()), Ok)?;
            crate::file_operations::export_scratch(&root, &target, &bytes)
        });
        cx.spawn_in(w, async move |r, cx| {
            let result = work.await;
            let _ = r.update_in(cx, |r, w, cx| {
                if result.is_err() {
                    r.fail(r.ui().text(Text::ScratchExportFailed).into());
                    if r.active_seat() == Some(seat) {
                        r.scratch_popup(Node::Doc(id), Text::ScratchExport, w, cx);
                    }
                } else if r.active_seat() == Some(seat) {
                    if let Some(tree) = r.tree_mut()
                        && let Some(dir) = path.parent()
                    {
                        tree.tree.refresh(dir);
                    }
                    r.inform(r.ui().text(Text::ScratchExported).into());
                }
                cx.notify();
            });
        })
        .detach();
    }
}
