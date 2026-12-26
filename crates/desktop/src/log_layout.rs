//! Log preferences are in base points. Layout and pointer input share the
//! same clamped dimensions; the transparent grips occupy no layout space.
use guild_session::{Columns, project_state::LogPreferences};

use crate::theme::space;
use crate::view::panels::Column;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLayout {
    Wide,
    Narrow,
}

fn base(length: gpui::Rems) -> f32 {
    length.0 * crate::scale::BASE
}

pub fn layout(width: f32) -> LogLayout {
    if width >= base(space::LOG_WIDE) {
        LogLayout::Wide
    } else {
        LogLayout::Narrow
    }
}

pub const COMMITS_MIN: f32 = 240.0;

pub fn columns(width: f32, wanted: Columns) -> (f32, f32) {
    let g = Geometry::new([width, 0.], 1., wanted.into(), true, false);
    (g.branches, g.details)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Branches,
    History,
    Files,
    Message,
}

impl Pane {
    pub(crate) const ALL: [Self; 4] = [Self::Branches, Self::History, Self::Files, Self::Message];
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    pub wide: bool,
    pub width: f32,
    pub scale: f32,
    pub branches: f32,
    pub details: f32,
    pub message: f32,
    pub stack_height: f32,
    pub min_details: f32,
    pub history: bool,
    pub files: bool,
    pub message_up: bool,
    view: LogPreferences,
    opened: bool,
    branch_limit: f32,
    detail_limit: f32,
    message_limit: f32,
}

impl Geometry {
    pub fn new(
        [width, height]: [f32; 2],
        scale: f32,
        view: LogPreferences,
        opened: bool,
        reveal: bool,
    ) -> Self {
        let width = width / scale;
        let wide = layout(width) == LogLayout::Wide;
        let files = opened && !view.hide_files;
        let message_up = opened && !view.hide_message;
        let right = files || message_up;
        let left = !view.hide_branches;
        let history = reveal || !view.hide_history || (!left && !right);
        let middle = if history { COMMITS_MIN } else { 0. };
        let (bmin, bmax) = Columns::BRANCHES_BOUNDS;
        let (dmin, dmax) = Columns::DETAILS_BOUNDS;
        let detail_limit = (width - middle - if left { bmin } else { 0. }).clamp(dmin, dmax);
        let details = if right {
            view.details.clamp(dmin, detail_limit)
        } else {
            0.
        };
        let branch_limit = (width
            - middle
            - if history {
                details
            } else if right {
                dmin
            } else {
                0.
            })
        .clamp(bmin, bmax);
        let branches = if left {
            view.branches.clamp(bmin, branch_limit)
        } else {
            0.
        };
        let details = if !history && right {
            width - branches
        } else {
            details
        };
        let units = u8::from(left) + u8::from(history) + u8::from(files) + u8::from(message_up);
        let unit =
            (height / scale / f32::from(units)).max(base(space::LOG_TOOLBAR + space::LOG_ROW * 2.));
        let detail_height = if wide { height / scale } else { unit * 2. };
        let (min, max) = Columns::MESSAGE_BOUNDS;
        let files_min = base(space::LOG_TOOLBAR + space::TREE_ROW + space::TREE_INSET * 2.);
        let min_details = if files && message_up {
            files_min + min
        } else {
            files_min
        };
        let message_limit = (detail_height - files_min).clamp(min, max);
        Self {
            wide,
            width,
            scale,
            view,
            opened,
            history,
            files,
            message_up,
            branches: branches * scale,
            details: details * scale,
            stack_height: unit * scale,
            min_details: min_details * scale,
            message: view.message.clamp(min, message_limit) * scale,
            branch_limit,
            detail_limit,
            message_limit,
        }
    }

    pub fn branch_edge(self) -> bool {
        self.wide && self.branches > 0. && (self.history || self.details > 0.)
    }
    pub fn detail_edge(self) -> bool {
        self.wide && self.history && self.details > 0.
    }
    pub fn history_width(self) -> f32 {
        if self.wide {
            self.width - (self.branches + self.details) / self.scale
        } else {
            self.width
        }
    }

    pub fn checked(self, pane: Pane) -> bool {
        match pane {
            Pane::Branches => !self.view.hide_branches,
            Pane::History => self.history,
            Pane::Files => !self.view.hide_files,
            Pane::Message => !self.view.hide_message,
        }
    }
    pub fn available(self, pane: Pane) -> bool {
        self.opened || matches!(pane, Pane::Branches | Pane::History)
    }
    pub fn enabled(self, pane: Pane) -> bool {
        self.available(pane)
            && Pane::ALL
                .into_iter()
                .any(|other| other != pane && self.available(other) && self.checked(other))
    }

    pub fn drag(self, view: &mut LogPreferences, edge: Column, delta: f32) {
        let (value, visible, min, limit) = match edge {
            Column::LogBranches if self.branch_edge() => (
                &mut view.branches,
                self.branches,
                Columns::BRANCHES_BOUNDS.0,
                self.branch_limit,
            ),
            Column::LogDetails if self.detail_edge() => (
                &mut view.details,
                self.details,
                Columns::DETAILS_BOUNDS.0,
                self.detail_limit,
            ),
            Column::LogMessage if self.files && self.message_up => (
                &mut view.message,
                self.message,
                Columns::MESSAGE_BOUNDS.0,
                self.message_limit,
            ),
            _ => return,
        };
        *value = ((visible + delta) / self.scale).clamp(min, limit);
    }
}
