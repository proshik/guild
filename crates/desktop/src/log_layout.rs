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
    let (min, max) = Columns::BRANCHES_BOUNDS;
    let details = detail_width(width - COMMITS_MIN - min, wanted.details);
    let branches = wanted
        .branches
        .clamp(min, max.min(width - COMMITS_MIN - details).max(min));
    (branches, details)
}

fn detail_width(room: f32, wanted: f32) -> f32 {
    let (min, max) = Columns::DETAILS_BOUNDS;
    wanted.clamp(min, max.min(room).max(min))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    pub wide: bool,
    pub scale: f32,
    pub branches: f32,
    pub details: f32,
    pub message: f32,
    branch_limit: f32,
    detail_limit: f32,
    message_limit: f32,
}

impl Geometry {
    pub fn new([width, height]: [f32; 2], scale: f32, view: LogPreferences, opened: bool) -> Self {
        let width = width / scale;
        let height = height / scale;
        let wide = layout(width) == LogLayout::Wide;
        let (mut branches, mut details) = columns(
            width,
            Columns {
                branches: view.branches,
                details: view.details,
                ..Default::default()
            },
        );
        if !opened {
            details = 0.;
            branches = view
                .branches
                .clamp(Columns::BRANCHES_BOUNDS.0, Columns::BRANCHES_BOUNDS.1);
        }
        let (min, max) = Columns::MESSAGE_BOUNDS;
        let body = height - base(space::LOG_TOOLBAR);
        let detail_height = if wide {
            body
        } else {
            (body - base(space::LOG_ROW)).min(base(space::LOG_DETAIL))
        };
        let message_limit =
            (detail_height - base(space::LOG_TOOLBAR + space::TREE_ROW)).clamp(0., max);
        Self {
            wide,
            scale,
            branches: branches * scale,
            details: details * scale,
            message: view.message.clamp(min.min(message_limit), message_limit) * scale,
            branch_limit: (width - COMMITS_MIN - details).min(Columns::BRANCHES_BOUNDS.1),
            detail_limit: (width - COMMITS_MIN - Columns::BRANCHES_BOUNDS.0)
                .min(Columns::DETAILS_BOUNDS.1),
            message_limit,
        }
    }

    pub fn drag(self, view: &mut LogPreferences, edge: Column, delta: f32) {
        let scale = self.scale;
        let (value, visible, min, limit) = match edge {
            Column::LogBranches if self.wide => (
                &mut view.branches,
                self.branches,
                Columns::BRANCHES_BOUNDS.0,
                self.branch_limit,
            ),
            Column::LogDetails if self.wide && self.details > 0. => (
                &mut view.details,
                self.details,
                Columns::DETAILS_BOUNDS.0,
                self.detail_limit,
            ),
            Column::LogMessage if self.message_limit >= Columns::MESSAGE_BOUNDS.0 => (
                &mut view.message,
                self.message,
                Columns::MESSAGE_BOUNDS.0,
                self.message_limit,
            ),
            _ => return,
        };
        *value = ((visible + delta) / scale).clamp(min, limit.max(min));
    }
}
