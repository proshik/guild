//! The Log shares its measured dividers with the drag handlers. Only the
//! uniform list's requested rows are formatted; ancestry is cached per page.
use crate::log_layout::Geometry;
use crate::theme::space;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Context, SharedString, div, px, rgb, uniform_list};

use crate::git::GitError;
use crate::i18n::Text;
use crate::view::panels::Column;
use crate::view::tooltip::Hint as _;
use crate::{Root, icons, theme};

impl Root {
    pub(crate) fn log_text(
        &self,
        cell: crate::root::log::Cell,
        value: String,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let log = self.log().expect("mounted Log");
        let text: SharedString = value.into();
        let styled = if let Some(range) = log.highlight(cell, &text) {
            gpui::StyledText::new(text.clone()).with_highlights([(
                range,
                gpui::HighlightStyle {
                    background_color: Some(
                        rgb(self.theme.accent.patina)
                            .opacity(theme::alpha::LOG_SELECTION)
                            .into(),
                    ),
                    ..Default::default()
                },
            )])
        } else if cell.0 == "log-file-name"
            && let Some(speed) = &log.speed
        {
            crate::view::speed_search::label(text.to_string(), &speed.query, self.theme)
        } else {
            gpui::StyledText::new(text.clone())
        };
        let layout = styled.layout().clone();
        div()
            .min_w_0()
            .debug_selector(move || format!("{}-{}", cell.0, cell.1))
            .cursor_text()
            .child(styled)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |root, event: &gpui::MouseDownEvent, window, cx| {
                    root.begin_fragment(
                        cell,
                        text.clone(),
                        layout.clone(),
                        event.position,
                        window,
                        cx,
                    );
                }),
            )
    }

    /// The log of the active project as the panel's body, or `None` when
    /// there is nothing to list yet.
    pub(crate) fn render_log(
        &self,
        window: &gpui::Window,
        cx: &mut Context<Root>,
    ) -> Option<gpui::AnyElement> {
        let project = self.active_project?;
        let state = self.log()?;
        // Not a repository at all: no log, and no filter to put on one.
        match &state.error {
            Some(GitError::NoGit) => return Some(self.tree_note(Text::DiffNoGit, None)),
            Some(GitError::NoRepository) => {
                return Some(self.tree_note(Text::DiffNoRepository, None));
            }
            _ => {}
        }
        // **A note where the columns would be, and the toolbar above it
        // either way.** Returning early took the toolbar with the list,
        // so a filter that matched nothing removed the control that
        // would have undone it: a *Date* of the last day in a repository
        // with no commit today emptied the panel and left no way back to
        // the log — the state could be reached and not left.
        let narrowed = state.scope != crate::git::Scope::All
            || !state.filter.text.trim().is_empty()
            || state.filter.author.is_some()
            || state.filter.since.is_some();
        let note: Option<(Text, Option<String>)> = match &state.error {
            Some(GitError::Failed(words)) => Some((Text::TreeCannotRead, Some(words.clone()))),
            _ if !state.commits.is_empty() => None,
            _ if state.in_flight => Some((Text::LogLoading, None)),
            _ if narrowed => Some((Text::LogNoMatches, None)),
            _ => Some((Text::PanelLogEmpty, None)),
        };
        let theme = self.theme;
        let ui = self.ui();
        let mono = self.code_font.clone();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        // Asked once for the whole list rather than once per row: it is a
        // message to AppKit, and every row would get the same answer.
        let offset = crate::system::utc_offset();

        let geometry = self.log_geometry();
        let count = state.commits.len();
        let history_width = geometry.history_width();
        let metadata = history_width >= crate::log_layout::COMMITS_MIN;
        let show_refs = history_width >= space::LOG_DETAIL.0 * crate::scale::BASE;
        let focus = state.focus.clone();
        let scroll = state.scroll.clone();

        let graph = state.graph.clone();

        let list = uniform_list(
            "log-rows",
            count,
            cx.processor(move |root: &mut Root, range: Range<usize>, _window, cx| {
                // The last row drawn is the ask for the next page: the
                // person is at the end, and there may be more.
                if range.end >= count {
                    root.ask_log_page(project);
                }
                let Some(state) = root.logs.get(&project) else {
                    return Vec::new();
                };
                range
                    .filter_map(|index| {
                        let row = state.commits.get(index)?;
                        let sha = row.sha.clone();
                        let opened = state.selection.shas.contains(&sha);
                        let refs = crate::git::log::refs_label(&row.refs, REFS_BUDGET);
                        Some(
                            div()
                                .id(("log-row", index))
                                .w_full()
                                .h(theme::space::LOG_ROW)
                                .flex()
                                .items_center()
                                .gap(theme::space::TREE_GAP)
                                .px(theme::space::TREE_PADDING)
                                .rounded(theme::radius::ROW)
                                .cursor_pointer()
                                .when(opened, |r| {
                                    r.bg(rgb(theme.accent.patina_bg))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                })
                                .when(!opened, |r| {
                                    r.hover(|s| {
                                        s.bg(theme::control_hover(theme, theme.surface.panel))
                                    })
                                })
                                .child(graph_row(
                                    graph.clone(),
                                    index,
                                    row.parents.len() >= 2,
                                    opened,
                                    theme,
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(theme::space::LOG_SUMMARY_MIN)
                                        .truncate()
                                        .text_size(theme::size::UI)
                                        .text_color(rgb(theme.text.primary))
                                        .child(root.log_text(
                                            ("log-summary", index),
                                            row.summary.clone(),
                                            cx,
                                        )),
                                )
                                .when(metadata, |row_view| {
                                    row_view
                                        .children((show_refs && !refs.is_empty()).then(|| {
                                            div()
                                                .flex_none()
                                                .max_w(gpui::relative(
                                                    theme::space::LOG_REFS_FRACTION,
                                                ))
                                                .flex_shrink(1.0)
                                                .min_w_0()
                                                .overflow_hidden()
                                                .child(ref_chip(
                                                    root.log_text(("log-ref", index), refs, cx),
                                                    opened,
                                                    theme,
                                                ))
                                        }))
                                        .child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .font_weight(gpui::FontWeight::NORMAL)
                                                .font_family(mono.clone())
                                                .text_size(theme::size::META)
                                                .text_color(rgb(if opened {
                                                    theme.text.secondary
                                                } else {
                                                    theme.text.faint
                                                }))
                                                .child(root.log_text(
                                                    ("log-date", index),
                                                    ui.commit_date(row.time, now, offset),
                                                    cx,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .w(gpui::relative(space::LOG_AUTHOR_FRACTION))
                                                .max_w(space::LOG_AUTHOR)
                                                .min_w_0()
                                                .truncate()
                                                .flex()
                                                .justify_end()
                                                .text_size(theme::size::META)
                                                .text_color(rgb(theme.text.secondary))
                                                .child(root.log_text(
                                                    ("log-author", index),
                                                    row.author.clone(),
                                                    cx,
                                                )),
                                        )
                                })
                                .on_mouse_down(
                                    gpui::MouseButton::Right,
                                    cx.listener({
                                        let sha = row.sha.clone();
                                        let short = row.short().to_owned();
                                        let summary = row.summary.clone();
                                        move |root: &mut Root, _event, _window, _cx| {
                                            root.note_menu_target(
                                                crate::view::menu::Target::Commit {
                                                    sha: sha.clone(),
                                                    short: short.clone(),
                                                    summary: summary.clone(),
                                                },
                                            );
                                        }
                                    }),
                                )
                                .on_click(cx.listener(
                                    move |root, event: &gpui::ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        root.log_click(&sha, event.modifiers(), window, cx);
                                    },
                                )),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&scroll)
        .size_full();

        let history = div()
            .debug_selector(|| "log-history".into())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .p(space::TREE_INSET)
            .child(match note {
                Some((text, detail)) => self.tree_note(text, detail),
                None => list.into_any_element(),
            });
        let wide = geometry.wide;
        let column = || {
            div()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .when(!wide, |d| {
                    d.flex_none().w_full().h(px(geometry.stack_height))
                })
        };
        let columns = div()
            .id("log-columns")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .flex()
            .overflow_y_scroll()
            .when(!wide, |d| d.flex_col())
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(|root, event: &gpui::MouseDownEvent, window, cx| {
                    root.open_context_menu(event.position, window, cx)
                }),
            )
            .when(geometry.branches > 0., |d| {
                d.child(
                    column()
                        .when(geometry.branch_edge(), |b| {
                            b.flex_none().w(px(geometry.branches))
                        })
                        .when(wide && !geometry.branch_edge(), |b| b.flex_1())
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .px(space::TREE_PADDING)
                                .h(space::LOG_TOOLBAR)
                                .child(self.render_branch_field(cx)),
                        )
                        .child(self.render_branches(cx)),
                )
            })
            .when(geometry.history, |d| {
                d.child(
                    column()
                        .when(wide, |b| b.flex_1())
                        .child(self.render_log_toolbar(geometry.history_width(), cx))
                        .children(state.navigation_error.as_ref().map(|reason| {
                            div()
                                .px(space::PANEL_PADDING)
                                .text_size(theme::size::META)
                                .text_color(rgb(theme.accent.rust))
                                .child(reason.clone())
                        }))
                        .child(history),
                )
            })
            .when(geometry.files || geometry.message_up, |d| {
                d.children(self.render_opened_commit(geometry, window, cx))
            });

        // **The focus goes on the panel, toolbar included.**
        //
        // It used to sit on the columns with the toolbar as their
        // sibling, and a press on a field focused the panel by hand —
        // which GPUI then undid: an element that tracks focus registers
        // its own mouse-down listener that focuses *itself* and calls
        // `prevent_default` so no ancestor takes over. Those listeners
        // run innermost first, and the root of the window tracks focus
        // too — so the root ran last, saw no `prevent_default` from a
        // press outside the columns, and took the focus back before the
        // first letter arrived. Measured, not guessed: the click landed
        // and `log_key` was never reached once.
        //
        // With the handle here the pressed element *is* the focusable
        // one, so GPUI focuses it and stops the root itself.
        Some(
            div()
                .id("log")
                .track_focus(&focus)
                .key_context("log")
                .on_key_down(cx.listener(|root, event: &gpui::KeyDownEvent, window, cx| {
                    if root.log_key(event, window, cx) {
                        cx.stop_propagation();
                    }
                }))
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(columns)
                .child(
                    div()
                        .absolute()
                        .size_0()
                        .track_focus(&state.fragment_focus)
                        .on_action(cx.listener(|root, _: &crate::actions::Copy, _, cx| {
                            root.copy_fragment(cx)
                        }))
                        .on_action(cx.listener(
                            |root, _: &crate::actions::ClosePanel, window, cx| {
                                root.clear_fragment(window, cx);
                                cx.stop_propagation();
                            },
                        ))
                        .on_key_down(cx.listener(|root, e: &gpui::KeyDownEvent, window, cx| {
                            root.clear_fragment(window, cx);
                            if e.keystroke.key == "escape" || root.log_files_key(e, window, cx) {
                                cx.stop_propagation();
                            }
                        })),
                )
                .child(super::resize::capture(
                    cx,
                    Self::fragment_move,
                    Self::fragment_release,
                ))
                .child(super::overlay_viewport::measure(state.viewport.clone(), cx))
                .when(geometry.branch_edge(), |log| {
                    log.child(self.render_column_grip(Column::LogBranches, geometry.branches, cx))
                })
                .when(geometry.detail_edge(), |log| {
                    log.child(self.render_column_grip(Column::LogDetails, geometry.details, cx))
                })
                .into_any_element(),
        )
    }

    /// The first column when there is the width: *Local* and the
    /// branches under it, the current one starred in brass.
    fn render_branches(&self, cx: &mut Context<Root>) -> gpui::AnyElement {
        let theme = self.theme;
        let ui = self.ui();
        let all = self.branches_here();
        let scope = self.log_scope();
        let query = self.branch_query();
        let open = self.local_branches_open();
        // The field narrows this column and asks git nothing: the
        // branches are already here, and re-walking the log to find a
        // name among twelve would be absurd.
        let names: Vec<String> = all.iter().map(|b| b.name.clone()).collect();
        let branches: Vec<crate::git::branches::Branch> =
            crate::branch_list::matching(&names, &query)
                .into_iter()
                .map(|index| all[index].clone())
                .collect();

        div()
            .id("log-branches")
            .debug_selector(|| "log-branches".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(space::TREE_INSET)
            .px(theme::space::TREE_INSET)
            // *All Branches* — the scope the log starts in. It has a
            // row because the column is the other way to set this
            // filter, and without it a person who clicked *HEAD* here
            // could not get back from the column they clicked in.
            .child(
                div()
                    .id("log-branch-all")
                    .h(theme::space::TREE_ROW)
                    .flex()
                    .items_center()
                    .px(theme::space::TREE_PADDING)
                    .rounded(theme::radius::ROW)
                    .cursor_pointer()
                    .text_size(theme::size::UI)
                    .when(scope == crate::git::Scope::All, |row| {
                        row.bg(rgb(theme.surface.raised))
                            .text_color(rgb(theme.text.primary))
                    })
                    .when(scope != crate::git::Scope::All, |row| {
                        row.text_color(rgb(theme.text.secondary))
                    })
                    .hover(|row| row.bg(crate::theme::control_hover(theme, theme.surface.panel)))
                    .child(ui.text(Text::LogAllBranchesRow))
                    .on_click(cx.listener(|root, _event, _window, cx| {
                        cx.stop_propagation();
                        root.show_branch_log(crate::git::Scope::All, cx);
                    })),
            )
            // *HEAD (Current Branch)* — the log of wherever HEAD is,
            // which is one scope of three and has a row of its own to
            // say so.
            .child(
                div()
                    .id("log-branch-head")
                    .h(theme::space::TREE_ROW)
                    .flex()
                    .items_center()
                    .px(theme::space::TREE_PADDING)
                    .rounded(theme::radius::ROW)
                    .cursor_pointer()
                    .text_size(theme::size::UI)
                    .when(scope == crate::git::Scope::Head, |row| {
                        row.bg(rgb(theme.surface.raised))
                            .text_color(rgb(theme.text.primary))
                    })
                    .when(scope != crate::git::Scope::Head, |row| {
                        row.text_color(rgb(theme.text.secondary))
                    })
                    .hover(|row| row.bg(crate::theme::control_hover(theme, theme.surface.panel)))
                    .truncate()
                    .child(self.log_text(("log-head", 0), ui.text(Text::LogHeadRow).to_owned(), cx))
                    .on_click(cx.listener(|root, _event, _window, cx| {
                        cx.stop_propagation();
                        root.show_branch_log(crate::git::Scope::Head, cx);
                    })),
            )
            // *Local*, which opens and closes: a group with a chevron is
            // a tree, and a heading is a label.
            .child(
                div()
                    .id("log-branches-local")
                    .h(theme::space::TREE_ROW)
                    .flex()
                    .items_center()
                    .gap(theme::space::TREE_GAP)
                    .px(theme::space::TREE_PADDING)
                    .rounded(theme::radius::ROW)
                    .cursor_pointer()
                    .text_size(theme::size::UI)
                    .text_color(rgb(theme.text.secondary))
                    .hover(|row| row.bg(crate::theme::control_hover(theme, theme.surface.panel)))
                    .child(
                        div().flex_none().w(theme::space::CHEVRON).child(
                            crate::icons::glyph(
                                if open {
                                    "ui/chevron-down.svg"
                                } else {
                                    "ui/chevron-right.svg"
                                },
                                theme::size::UI,
                            )
                            .text_color(rgb(theme.text.faint)),
                        ),
                    )
                    .child(ui.text(Text::LogLocal))
                    .on_click(cx.listener(|root, _event, _window, cx| {
                        cx.stop_propagation();
                        root.toggle_local_branches(cx);
                    })),
            )
            // A query of its own that matches nothing empties this
            // column and nothing else — the same rule the commits have,
            // and the popup's words for it.
            .children(
                (open && branches.is_empty() && !query.trim().is_empty())
                    .then(|| self.tree_note(Text::BranchesNone, None)),
            )
            .children(open.then_some(branches).into_iter().flat_map(|rows| {
                rows.into_iter().enumerate().map(|(index, branch)| {
                    // Which branch is being *listed*, which is not which one
                    // is checked out: the star says the second, the lit row
                    // the first, and nothing here moves HEAD.
                    let listed = match &scope {
                        crate::git::Scope::Named(name) => *name == branch.name,
                        crate::git::Scope::Head => branch.current,
                        crate::git::Scope::All => false,
                    };
                    let (chosen, aimed) = (branch.name.clone(), branch.name.clone());
                    div()
                        .id(("log-branch", index))
                        .w_full()
                        .h(theme::space::TREE_ROW)
                        .flex()
                        .items_center()
                        .gap(theme::space::TREE_GAP)
                        .pl(theme::space::TREE_PADDING + theme::space::TREE_INDENT)
                        .pr(theme::space::TREE_PADDING)
                        .rounded(theme::radius::ROW)
                        .cursor_pointer()
                        .when(listed, |row| row.bg(rgb(theme.surface.raised)))
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |root: &mut Root, _event, _window, _cx| {
                                root.note_menu_target(crate::view::menu::Target::Branch {
                                    name: aimed.clone(),
                                    listed,
                                });
                            }),
                        )
                        .on_click(cx.listener(move |root, _event, _window, cx| {
                            cx.stop_propagation();
                            root.show_branch_log(crate::git::Scope::Named(chosen.clone()), cx);
                        }))
                        .text_size(theme::size::UI)
                        .child(div().flex_none().w(theme::space::CHEVRON).when(
                            branch.current,
                            |slot| {
                                slot.child(
                                    crate::icons::glyph("ui/star-filled.svg", theme::size::UI)
                                        .text_color(rgb(theme.accent.brass)),
                                )
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_color(rgb(if branch.current {
                                    theme.text.primary
                                } else {
                                    theme.text.secondary
                                }))
                                .child(self.log_text(("log-branch-name", index), branch.name, cx)),
                        )
                })
            }))
            .into_any_element()
    }

    fn render_opened_commit(
        &self,
        layout: Geometry,
        window: &gpui::Window,
        cx: &mut Context<Root>,
    ) -> Option<gpui::AnyElement> {
        let state = self.log()?;
        let sha = state.opened.clone()?;
        let commit = state.commits.get(state.opened_index)?;
        let multiple = state.selection.shas.len() > 1;
        let theme = self.theme;
        let ui = self.ui();
        let palette = icons::Palette::from(theme.kind);

        // Blue while the files have the keys — decision 54.
        let focused = crate::view::tree::keys_in(&state.file_focus, window, cx);

        let count = state
            .files
            .get(&sha)
            .and_then(|f| f.as_ref().ok())
            .map(Vec::len);
        let files = |cx: &Context<Self>| match state.files.get(&sha) {
            None => self.tree_note(Text::LogLoading, None),
            Some(Err(err)) => self.tree_note(Text::TreeCannotRead, Some(err.to_string())),
            // **A tree, not a list.** Thirty files of one commit read as
            // thirty unrelated lines; the same thirty as a tree read as
            // *four directories, and here is which*. The chains of
            // single-child directories are collapsed —
            // `crates/desktop/tests/all` on one row rather than four rows
            // of nothing but a name.
            Some(Ok(files)) => {
                div()
                    .id("log-files-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&state.file_scroll)
                    .flex()
                    .flex_col()
                    // The project itself, with everything the commit touched.
                    // The first row: it answers *how big is this commit*
                    // before the eye has read a single path.
                    .child(
                        div()
                            .id("log-files-root")
                            .map(|row| {
                                crate::view::tree::ground(
                                    row,
                                    theme,
                                    None,
                                    theme::Selected::No,
                                    theme.surface.app,
                                )
                            })
                            .on_click(cx.listener(|root, _, window, cx| {
                                cx.stop_propagation();
                                root.toggle_log_directory(None, window, cx);
                            }))
                            .w_full()
                            .h(theme::space::TREE_ROW)
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(theme::space::TREE_GAP)
                            .px(theme::space::TREE_PADDING + theme::space::TREE_INSET)
                            .child(
                                icons::chevron(!state.file_tree.root_folded)
                                    .text_color(rgb(theme.text.tertiary)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(theme::size::UI)
                                    .text_color(rgb(theme.text.primary))
                                    .child(self.log_text(
                                        ("log-project", 0),
                                        self.active_project_name(),
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(theme::size::META)
                                    .text_color(rgb(theme.text.faint))
                                    .child(self.log_text(
                                        ("log-total", 0),
                                        files.len().to_string(),
                                        cx,
                                    )),
                            ),
                    )
                    .children(
                        state
                            .file_tree
                            .visible()
                            .into_iter()
                            .cloned()
                            .enumerate()
                            .map(|(index, row)| match row {
                                crate::files_tree::Row::Directory {
                                    path,
                                    files,
                                    depth,
                                    key,
                                } => div()
                                    .id(("log-directory", index))
                                    .map(|row| {
                                        crate::view::tree::ground(
                                            row,
                                            theme,
                                            None,
                                            theme::Selected::No,
                                            theme.surface.app,
                                        )
                                    })
                                    .child(
                                        icons::chevron(!state.file_tree.folded.contains(&key))
                                            .text_color(rgb(theme.text.tertiary)),
                                    )
                                    .on_click(cx.listener(move |root, _, window, cx| {
                                        cx.stop_propagation();
                                        root.toggle_log_directory(Some(&key), window, cx);
                                    }))
                                    .w_full()
                                    .h(theme::space::TREE_ROW)
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(theme::space::TREE_GAP)
                                    .pl(theme::space::TREE_PADDING
                                        + theme::space::TREE_INSET
                                        + theme::space::TREE_INDENT * (depth as f32 + 1.0))
                                    .pr(theme::space::TREE_PADDING + theme::space::TREE_INSET)
                                    .child(
                                        div()
                                            .flex_1()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(theme::size::UI)
                                            .text_color(rgb(theme.text.secondary))
                                            .child(self.log_text(
                                                ("log-directory-name", index),
                                                path,
                                                cx,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(theme::size::META)
                                            .text_color(rgb(theme.text.faint))
                                            .child(self.log_text(
                                                ("log-count", index),
                                                files.to_string(),
                                                cx,
                                            )),
                                    )
                                    .into_any_element(),
                                crate::files_tree::Row::File {
                                    name,
                                    path,
                                    from,
                                    mark,
                                    depth,
                                } => {
                                    let stem = icons::for_file(&name, palette);
                                    let sha = sha.clone();
                                    let opens = path.clone();
                                    let selected = state.file_selection.contains(&path);
                                    let beside = from
                                        .map(|from| format!("\u{2190} {}", from.display()))
                                        .unwrap_or_default();
                                    let file_name =
                                        self.log_text(("log-file-name", index), name, cx);
                                    let previous = self.log_text(("log-from", index), beside, cx);
                                    div()
                                        .id(("log-file", index))
                                        .map(|row| {
                                            crate::view::tree::ground(
                                                row,
                                                theme,
                                                Some(mark),
                                                theme::Selected::of(selected, focused),
                                                theme.surface.app,
                                            )
                                        })
                                        .w_full()
                                        .h(theme::space::TREE_ROW)
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap(theme::space::TREE_GAP)
                                        .pl(theme::space::TREE_PADDING
                                            + theme::space::TREE_INSET
                                            + theme::space::TREE_INDENT * (depth as f32 + 1.0))
                                        .pr(theme::space::TREE_PADDING + theme::space::TREE_INSET)
                                        .child(icons::icon(&stem).flex_none())
                                        .child(
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_size(theme::size::UI)
                                                .text_color(rgb(theme.text.primary))
                                                .child(file_name),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(theme::size::META)
                                                .text_color(rgb(theme.text.faint))
                                                .child(previous),
                                        )
                                        .on_click(cx.listener(
                                            move |root, event: &gpui::ClickEvent, window, cx| {
                                                cx.stop_propagation();
                                                root.log_file_click(
                                                    &sha,
                                                    &opens,
                                                    event.modifiers(),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ))
                                        .into_any_element()
                                }
                            }),
                    )
                    .into_any_element()
            }
        };

        let revision = |date: bool, cx: &Context<Self>| {
            let hash = commit.sha.clone();
            div()
                .flex()
                .items_center()
                .gap(space::TREE_GAP)
                .text_size(theme::size::META)
                .when(!multiple, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(self.code_font.clone())
                            .text_size(theme::size::UI)
                            .text_color(rgb(theme.accent.patina))
                            .child(self.log_text(("log-hash", 0), commit.short().to_owned(), cx)),
                    )
                    .child(
                        div()
                            .id("log-copy-hash")
                            .debug_selector(|| "log-copy-hash".into())
                            .flex_none()
                            .size(space::HEAD_BUTTON)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded(theme::radius::STATUS_BUTTON)
                            .hint(ui.text(Text::MenuCopyRevision), theme)
                            .hover(|b| b.bg(rgb(theme.surface.raised)))
                            .child(
                                icons::toolbar("ui/menu-copy.svg")
                                    .text_color(rgb(theme.text.secondary)),
                            )
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                    hash.clone(),
                                ));
                            }),
                    )
                    .when(date, |bar| {
                        bar.child(div().flex_1()).child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(theme.text.secondary))
                                .child(self.log_text(
                                    ("log-timestamp", 0),
                                    ui.revision_date(commit.time, crate::system::utc_offset()),
                                    cx,
                                )),
                        )
                    })
                })
                .when(multiple, |bar| {
                    bar.child(self.log_text(
                        ("log-commits", 0),
                        ui.log_commit_count(state.selection.shas.len()),
                        cx,
                    ))
                })
        };
        let width = if layout.wide {
            layout.details / layout.scale
        } else {
            layout.width
        };
        let both = layout.files && layout.message_up;
        let tools = [
            (true, "ui/tool-expand.svg", Text::ExpandAll),
            (false, "ui/tool-collapse.svg", Text::CollapseAll),
        ]
        .map(|(expand, icon, text)| {
            let label = ui.text(text).to_owned();
            div()
                .id(if expand {
                    "log-expand-all"
                } else {
                    "log-collapse-all"
                })
                .size(theme::space::HEAD_BUTTON)
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius::ROW)
                .cursor_pointer()
                .hover(|s| s.bg(rgb(theme.surface.raised)))
                .hint_delay()
                .tooltip(move |_, app| {
                    app.new(|_| {
                        crate::view::tooltip::Tooltip::for_action(
                            label.clone(),
                            if expand {
                                crate::actions::keymap::Named::ExpandChanges
                            } else {
                                crate::actions::keymap::Named::CollapseChanges
                            },
                            theme,
                        )
                    })
                    .into()
                })
                .child(icons::toolbar(icon).text_color(rgb(theme.text.secondary)))
                .on_click(cx.listener(move |root, _, window, cx| {
                    cx.stop_propagation();
                    root.focus_and_fold_log_files(expand, window, cx);
                }))
        });
        Some(
            div()
                .id("log-detail")
                .relative()
                .overflow_hidden()
                .flex()
                .flex_col()
                .min_h_0()
                .min_w_0()
                .when(layout.wide, |d| d.min_h(px(layout.min_details)))
                .when(layout.detail_edge(), |d| {
                    d.flex_none().w(px(layout.details))
                })
                .when(layout.wide && !layout.detail_edge(), |d| d.flex_1())
                .when(!layout.wide, |d| {
                    d.flex_none()
                        .w_full()
                        .h(px(layout.stack_height * if both { 2. } else { 1. }))
                })
                .when(layout.files, |detail| {
                    detail
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(space::TREE_GAP)
                                .h(space::LOG_TOOLBAR)
                                .px(space::CARD_GAP)
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(theme::size::UI)
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme.text.primary))
                                        .child(ui.text(Text::EverywhereFiles)),
                                )
                                .children(count.map(|n| {
                                    div()
                                        .text_size(theme::size::META)
                                        .text_color(rgb(theme.text.secondary))
                                        .child(self.log_text(
                                            ("log-files-count", 0),
                                            n.to_string(),
                                            cx,
                                        ))
                                }))
                                .when(
                                    !layout.message_up
                                        && width >= space::LOG_FIELD.0 * crate::scale::BASE,
                                    |bar| bar.child(revision(false, cx)),
                                )
                                .child(div().flex_1())
                                .children(tools),
                        )
                        .child(
                            div()
                                .debug_selector(|| "log-files".into())
                                .id("log-detail-files")
                                .on_action(cx.listener(
                                    |root, _: &crate::actions::ExpandChanges, window, cx| {
                                        root.focus_and_fold_log_files(true, window, cx);
                                        cx.stop_propagation();
                                    },
                                ))
                                .on_action(cx.listener(
                                    |root, _: &crate::actions::CollapseChanges, window, cx| {
                                        root.focus_and_fold_log_files(false, window, cx);
                                        cx.stop_propagation();
                                    },
                                ))
                                .track_focus(&state.file_focus)
                                .on_action(cx.listener(
                                    |root, _: &crate::actions::SelectAll, _window, cx| {
                                        if let Some(state) =
                                            root.active_project.and_then(|p| root.logs.get_mut(&p))
                                        {
                                            state.file_selection.key(
                                                "a",
                                                &state.file_paths(),
                                                true,
                                                false,
                                            );
                                        }
                                        cx.stop_propagation();
                                        cx.notify();
                                    },
                                ))
                                .on_action(cx.listener(
                                    |root, _: &crate::actions::Copy, _window, cx| {
                                        if let Some(state) = root.log() {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                state.file_selection.copied_paths(),
                                            ));
                                        }
                                        cx.stop_propagation();
                                    },
                                ))
                                .on_key_down(cx.listener(|root, event, window, cx| {
                                    if root.log_files_key(event, window, cx) {
                                        cx.stop_propagation();
                                    }
                                }))
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .py(space::TREE_INSET)
                                .flex()
                                .flex_col()
                                .children(
                                    self.file_speed_field(
                                        crate::root::speed_search::FileHost::Log,
                                        cx,
                                    )
                                    .map(|field| div().px(theme::space::TREE_INSET).child(field)),
                                )
                                .child(files(cx)),
                        )
                })
                .when(layout.message_up, |detail| {
                    detail.child(
                        div()
                            .id("log-detail-message")
                            .debug_selector(|| "log-message".into())
                            .when(both, |d| d.flex_none().h(px(layout.message)))
                            .when(!both, |d| d.flex_1().min_h_0())
                            .bg(rgb(theme.surface.sunken))
                            .overflow_y_scroll()
                            .px(space::CARD_PADDING)
                            .pb(space::CARD_GAP)
                            .text_color(rgb(theme.text.primary))
                            .text_size(theme::size::BODY)
                            .child(
                                div()
                                    .h(space::LOG_TOOLBAR)
                                    .flex()
                                    .items_center()
                                    .child(revision(true, cx).flex_1().min_w_0()),
                            )
                            .when(!multiple, |d| {
                                d.child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(
                                    self.log_text(("log-subject", 0), commit.summary.clone(), cx),
                                ))
                                .when(!commit.body.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .mt(space::TREE_INSET)
                                            .line_height(theme::size::BODY * theme::leading::TEXT)
                                            .child(self.log_text(
                                                ("log-body", 0),
                                                commit.body.clone(),
                                                cx,
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .mt(space::TREE_INSET)
                                        .text_size(theme::size::META)
                                        .text_color(rgb(theme.text.secondary))
                                        .child(self.log_text(
                                            ("log-byline", 0),
                                            format!("{} <{}>", commit.author, commit.email),
                                            cx,
                                        )),
                                )
                                .children(
                                    state.contains.get(&sha).filter(|b| !b.is_empty()).map(
                                        |branches| {
                                            div()
                                                .mt(space::TREE_INSET)
                                                .text_size(theme::size::META)
                                                .text_color(rgb(theme.text.tertiary))
                                                .child(self.log_text(
                                                    ("log-contains", 0),
                                                    ui.in_branches(branches),
                                                    cx,
                                                ))
                                        },
                                    ),
                                )
                            }),
                    )
                })
                .when(both, |d| {
                    d.child(self.render_column_grip(Column::LogMessage, layout.message, cx))
                })
                .into_any_element(),
        )
    }
}

/// Cached ancestry, painted in row coordinates so virtualization keeps edges joined.
fn graph_row(
    graph: Rc<crate::log_graph::Graph>,
    index: usize,
    merge: bool,
    opened: bool,
    theme: theme::Theme,
) -> gpui::AnyElement {
    let width = theme::space::LOG_GRAPH_LANE * graph.lanes.max(1) as f32;
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some(row) = graph.rows.get(index) else {
                return;
            };
            let lane = bounds.size.width / graph.lanes.max(1) as f32;
            let color = |i: usize| {
                rgb([
                    theme.accent.patina,
                    theme.accent.violet,
                    theme.accent.brass,
                    theme.accent.green,
                    theme.accent.rust,
                ][i % 5])
            };
            let point = |x: usize, y: f32| {
                gpui::point(
                    bounds.left() + lane * (x as f32 + 0.5),
                    bounds.top() + bounds.size.height * y,
                )
            };
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                for edge in &row.edges {
                    let mut path = gpui::PathBuilder::stroke(
                        theme::space::LOG_GRAPH_STROKE.to_pixels(window.rem_size()),
                    );
                    let from = point(edge.from, edge.start);
                    let to = point(edge.to, edge.end);
                    path.move_to(from);
                    path.cubic_bezier_to(
                        to,
                        gpui::point(from.x, (from.y + to.y) / 2.0),
                        gpui::point(to.x, (from.y + to.y) / 2.0),
                    );
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color(edge.color));
                    }
                }
                let size = theme::space::LOG_DOT
                    .to_pixels(window.rem_size())
                    .min(lane / 2.0);
                let center = point(row.lane, 0.5);
                let bounds = gpui::Bounds {
                    origin: center - gpui::point(size / 2.0, size / 2.0),
                    size: gpui::size(size, size),
                };
                window.paint_quad(gpui::quad(
                    bounds,
                    size / 2.0,
                    if merge {
                        rgb(if opened {
                            theme.surface.raised
                        } else {
                            theme.surface.panel
                        })
                    } else {
                        color(row.color)
                    },
                    theme::space::LOG_GRAPH_STROKE.to_pixels(window.rem_size()),
                    color(row.color),
                    gpui::BorderStyle::default(),
                ));
            });
        },
    )
    .flex_none()
    .w(width)
    .max_w(gpui::relative(theme::space::LOG_GRAPH_FRACTION))
    .h_full()
    .into_any_element()
}

/// The branches and tags pointing at this commit, in one chip.
///
/// **One chip and a ceiling**, not one per name and no ceiling: two long
/// branch names covered the message entirely, and the message is what a
/// row is for. What does not fit is shortened by
/// [`crate::git::log::refs_label`], which drops a path's prefix before
/// its tail.
fn ref_chip(name: gpui::Div, opened: bool, theme: crate::theme::Theme) -> gpui::AnyElement {
    div()
        .flex_none()
        .max_w(theme::space::LOG_REFS)
        .truncate()
        .px(space::FOOTER_LABEL_GAP)
        .rounded(theme::radius::ROW)
        .bg(rgb(if opened {
            theme.surface.app
        } else {
            theme.accent.patina_bg
        }))
        .text_size(theme::size::META)
        .text_color(rgb(theme.accent.patina))
        .child(name)
        .into_any_element()
}

/// How many characters of refs a row will show.
///
/// Read against `LOG_REFS`: at `meta` a character is a little over six
/// pixels, so thirty of them is the hundred and eighty the chip is
/// allowed. The two are checked against each other by the eye, which is
/// why the number is here beside the width rather than in the parser.
const REFS_BUDGET: usize = 30;
