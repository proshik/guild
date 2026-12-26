use super::*;
use crate::scratch::{Item, Queue, ScratchId, Snapshot};

pub(crate) struct Source {
    pub id: ScratchId,
    pub base: Snapshot,
    pub queue: Queue,
    pub untouched: bool,
    pub writing: bool,
    pub waiters: Vec<tokio::sync::oneshot::Sender<bool>>,
    pub revision: u64,
}
impl FileTab {
    pub(crate) fn scratch_metadata(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.scratch.as_mut().unwrap().untouched = false;
        self.relative = item.name.clone().into();
        self.apply_language(crate::scratch::language(&item.language), cx);
        self.soft_wrap = item.language == "markdown";
        cx.notify();
    }
    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only
    }
    pub(crate) fn scratch_lock(&mut self, locked: bool, cx: &mut Context<Self>) {
        self.read_only = locked;
        cx.notify();
    }
    pub(crate) fn from_scratch(
        source: Source,
        item: &Item,
        look: Look,
        ui: Ui,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut tab = Self::unloaded(Path::new(""), Path::new(&item.name), look, ui, cx);
        let Text::Source { text, line_ending } = Text::of(&source.base.bytes) else {
            unreachable!("store admits UTF-8 text only")
        };
        tab.image = None;
        tab.language = crate::scratch::language(&item.language);
        tab.soft_wrap = tab.language.is_some_and(|l| l.name == "markdown");
        tab.scratch = Some(source);
        tab.without_git = true;
        tab.state = FileState::Text;
        tab.line_ending = line_ending;
        tab.clean = text.clone();
        tab.pending = Some(text);
        tab.realise(window, cx);
        tab
    }
    pub(crate) fn scratch_text(&self, cx: &App) -> String {
        self.editor
            .as_ref()
            .map_or_else(|| self.clean.clone(), |e| e.read(cx).text().to_string())
    }
    pub(crate) fn save_scratch(&mut self, cx: &mut Context<Self>) {
        self.pending_write = None;
        let Some(source) = self.scratch.as_mut() else {
            return;
        };
        source.untouched = false;
        if !self.dirty || source.writing || self.relocating {
            return;
        }
        source.writing = true;
        let id = source.id;
        let base = source.base.clone();
        let revision = source.revision;
        let queue = source.queue.clone();
        let ending = self.line_ending;
        let text = self.scratch_text(cx);
        let result = queue.submit(move |store| {
            store
                .save(id, &base, ending.apply(&text).as_bytes())
                .map(|s| (s, text))
        });
        cx.spawn(async move |view, cx| {
            let result = result.await;
            let _ = view.update(cx, |tab, cx| {
                let source = tab.scratch.as_mut().expect("scratch source");
                source.writing = false;
                let changed = revision != source.revision;
                let result = result.and_then(|((base, sync), text)| {
                    source.base = base;
                    sync.map(|()| text)
                });
                match result {
                    Ok(text) => {
                        tab.clean = text;
                        tab.write_failed = None;
                        tab.dirty = changed && tab.scratch_text(cx) != tab.clean;
                        if tab.dirty {
                            tab.save_scratch(cx);
                        }
                    }
                    Err(e) => {
                        tab.write_failed =
                            Some(format!("{}: {e}", tab.ui.text(Label::ScratchFailure)));
                        tab.dirty = true;
                        tab.pending_write = None;
                    }
                }
                let source = tab.scratch.as_mut().unwrap();
                if !source.writing {
                    for waiter in source.waiters.drain(..) {
                        let _ = waiter.send(!tab.dirty);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
