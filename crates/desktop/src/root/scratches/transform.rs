use super::*;
use Text::*;
use scratch::format::{self, Layout};

impl Root {
    pub(super) fn transform_scratch(
        &mut self,
        id: ScratchId,
        key: Text,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(seat) = self.active_seat() else {
            return;
        };
        let Some(item) = self.visible_scratch(id).cloned() else {
            return;
        };
        if item.language != if key == ScratchSql { "sql" } else { "json" } {
            return;
        }
        let Some(view) = self.scratch_view(id) else {
            self.scratch_job(
                w,
                cx,
                move |db| {
                    if db.catalog.items.get(&id) != Some(&item) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    db.read(id)
                },
                move |r, base, w, cx| {
                    if r.active_seat() != Some(seat) || r.scratch_view(id).is_some() {
                        return;
                    }
                    r.present_scratch(seat, id, Some(base), false, w, cx);
                    if r.scratch_view(id).is_some() {
                        r.transform_scratch(id, key, w, cx);
                    }
                },
            );
            return;
        };
        self.present_scratch(seat, id, None, false, w, cx);
        let file = view.read(cx);
        let generation = self.scratches.generation;
        let revision = file.scratch.as_ref().unwrap().revision;
        let text = file.scratch_text(cx);
        let ui = self.ui();
        let work = cx.background_executor().spawn(async move {
            let result = if text.len() as u64 > crate::file_tab::HIGHLIGHT_LIMIT {
                Err(ui.text(ScratchLimit).to_owned())
            } else if key == ScratchSql {
                format::sql(&text)
                    .map(Some)
                    .map_err(|_| ui.text(ScratchUnsupported).to_owned())
            } else {
                let result = match key {
                    ScratchValidate => format::validate(&text).map(|_| None),
                    ScratchMinify => format::json(&text, Layout::Compact).map(Some),
                    _ => format::json(&text, Layout::Pretty).map(Some),
                };
                result.map_err(|(line, col)| {
                    if line == 0 {
                        ui.text(ScratchLimit).into()
                    } else {
                        format!("{} {line}:{col}", ui.text(ScratchJsonError))
                    }
                })
            };
            (text, result)
        });
        cx.spawn_in(w, async move |root, cx| {
            let (text, result) = work.await;
            let _ = root.update_in(cx, |r, w, cx| {
                if generation != r.scratches.generation {
                    return;
                }
                let f = view.read(cx);
                if r.active_seat() != Some(seat)
                    || r.visible_scratch(id) != Some(&item)
                    || r.scratch_view(id).as_ref() != Some(&view)
                    || f.scratch.as_ref().unwrap().revision != revision
                    || !f.search_text_is(&text, cx)
                    || f.is_read_only()
                {
                    r.warn(r.ui().text(ScratchStale).into());
                    cx.notify();
                    return;
                }
                match result {
                    Err(reason) => r.fail(reason),
                    Ok(None) => r.inform(r.ui().text(ScratchValid).into()),
                    Ok(Some(replacement)) if text != replacement => {
                        let edit = crate::document_search::Match {
                            range: 0..text.len(),
                            replacement,
                        };
                        if let Some(editor) = f.editor().cloned() {
                            view.update(cx, |f, cx| f.apply_edits(editor, &[edit], w, cx));
                        }
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}
