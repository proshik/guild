//! A single selection per project, not an editor or a focus handle per row.
use super::{LogState, Root};
use gpui::{Context, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point, TextLayout, Window};
use std::ops::Range;

pub(crate) type Cell = (&'static str, usize);

pub(crate) struct Fragment {
    cell: Cell,
    text: gpui::SharedString,
    anchor: usize,
    range: Range<usize>,
    _blur: gpui::Subscription,
}

// A reply may retire the text, but GPUI still has a pending row click until release.
pub(super) struct Drag {
    origin: Point<Pixels>,
    layout: TextLayout,
    limit: usize,
    moved: bool,
}

impl Drag {
    fn index(&self, point: Point<Pixels>) -> usize {
        let mut at = point - self.layout.bounds().origin;
        if at.y < gpui::px(0.) {
            return 0;
        }
        let height = self.layout.line_height();
        let mut start = 0;
        for line in self.layout.line_layouts() {
            let block = line.size(height).height;
            if at.y < block {
                let index = line
                    .closest_index_for_position(at, height)
                    .unwrap_or_else(|i| i);
                return (start + index).min(self.limit);
            }
            // Hard breaks consume a byte. Soft wraps are already in the line layout.
            start += line.len() + 1;
            at.y -= block;
        }
        self.limit
    }
}

impl LogState {
    pub(crate) fn cancel_fragment(&mut self) {
        self.fragment = None;
        self.fragment_drag = None;
    }

    pub(crate) fn retire_fragment(&mut self, cells: &[&str]) {
        if self
            .fragment
            .as_ref()
            .is_some_and(|f| cells.contains(&f.cell.0))
        {
            self.fragment = None;
        }
    }

    pub(crate) fn highlight(&self, cell: Cell, text: &str) -> Option<Range<usize>> {
        let f = self.fragment.as_ref()?;
        (f.cell == cell && !f.range.is_empty() && f.text.as_ref() == text).then(|| f.range.clone())
    }

    pub(crate) fn fragment_text(&self, ui: crate::i18n::Ui) -> Option<&str> {
        let f = self.fragment.as_ref()?;
        // A relative caption can change without a new page from Git.
        if let ("log-date", index) = f.cell {
            let at = self.commits.get(index)?.time;
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            if ui.commit_date(at, now, crate::system::utc_offset()) != f.text.as_ref() {
                return None;
            }
        }
        f.text.get(f.range.clone()).filter(|s| !s.is_empty())
    }
}

impl Root {
    pub(crate) fn begin_fragment(
        &mut self,
        cell: Cell,
        text: gpui::SharedString,
        layout: TextLayout,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.active_project else {
            return;
        };
        let Some(log) = self.logs.get_mut(&project) else {
            return;
        };
        let shown = layout.text();
        let limit = if shown == text.as_ref() {
            text.len()
        } else {
            // Only the source prefix is selectable, not GPUI's truncation ellipsis.
            shown
                .chars()
                .zip(text.chars())
                .take_while(|(a, b)| a == b)
                .map(|(ch, _)| ch.len_utf8())
                .sum()
        };
        let drag = Drag {
            origin,
            layout,
            limit,
            moved: false,
        };
        let anchor = drag.index(origin);
        let blur = cx.on_blur(&log.fragment_focus, window, move |root, _, cx| {
            if let Some(log) = root.logs.get_mut(&project)
                && log.fragment.take().is_some()
            {
                cx.notify();
            }
        });
        log.fragment = Some(Fragment {
            cell,
            text,
            anchor,
            range: anchor..anchor,
            _blur: blur,
        });
        log.fragment_drag = Some(drag);
        window.prevent_default();
        window.focus(&log.fragment_focus, cx);
        cx.notify();
    }

    pub(crate) fn clear_fragment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(log) = self.active_project.and_then(|id| self.logs.get_mut(&id))
            && let Some(f) = log.fragment.take()
        {
            if log.fragment_focus.is_focused(window) {
                let file = matches!(
                    f.cell.0,
                    "log-file-name" | "log-directory-name" | "log-from" | "log-project"
                );
                window.focus(if file { &log.file_focus } else { &log.focus }, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn fragment_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.extend_fragment(
            event.position,
            event.pressed_button != Some(MouseButton::Left),
            window,
            cx,
        )
    }

    pub(crate) fn fragment_release(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        event.button == MouseButton::Left && self.extend_fragment(event.position, true, window, cx)
    }
    fn extend_fragment(
        &mut self,
        point: Point<Pixels>,
        release: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(log) = self.active_project.and_then(|id| self.logs.get_mut(&id)) else {
            return false;
        };
        let Some(drag) = log.fragment_drag.as_mut() else {
            return false;
        };
        drag.moved |= (point - drag.origin).magnitude() > 2.;
        let moved = drag.moved;
        if moved && let Some(f) = &mut log.fragment {
            let end = drag.index(point);
            let range = f.anchor.min(end)..f.anchor.max(end);
            if f.range != range {
                f.range = range;
                cx.notify();
            }
        }
        if release {
            log.fragment_drag = None;
            if log.fragment.as_ref().is_some_and(|f| f.range.is_empty()) {
                self.clear_fragment(window, cx);
            }
        }
        moved
    }

    pub(crate) fn copy_fragment(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.log().and_then(|log| log.fragment_text(self.ui())) {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_owned()));
            cx.stop_propagation();
        }
    }
}
