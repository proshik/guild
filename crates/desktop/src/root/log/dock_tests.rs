//! Only a mounted Root exercises cached dock layout, hitboxes and focus routing.
use super::*;
use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use guild_session::{Desk, Dock, Tool};

const SHA: &str = "7ca19f2a45678901234567890123456789012345";

fn mount(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Root>, &mut VisualTestContext) {
    assert_eq!(std::env::var("GUILD_LOG_TREE_TEST").as_deref(), Ok("1"));
    let dir = tempfile::tempdir().unwrap();
    let mut desk = Desk::default();
    desk.normalise();
    let project = desk.open_in(desk.active_workspace(), dir.path());
    desk.look_at(Some(project), None);
    let mut root = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        crate::actions::install(cx);
        let entity = cx.new(|cx| {
            let mut r = Root::from_state(Default::default(), desk, cx);
            r.isolated_render = true;
            r.settings.column_folded = true;
            r.move_tool(Tool::Git, Dock::Bottom, cx);
            r.with_panels(|p| p.bottom.size = 440.);
            r.ensure_log(cx);
            r.branches_landed(
                project,
                Ok(vec![crate::git::branches::Branch {
                    name: "fix/вкладка".into(),
                    current: true,
                    author: String::new(),
                    age: String::new(),
                    subject: String::new(),
                }]),
                cx,
            );
            let commits = [SHA, "beef56789"].map(|sha| Commit {
                sha: sha.into(),
                parents: vec![],
                author: "Maya Ellis".into(),
                email: "maya@example.com".into(),
                time: 1,
                refs: vec!["job-targets".into()],
                summary: "Retain single-pane job targets".into(),
                body: "Keep the pane tree\nПривет мир\nRestore its IDs".into(),
            });
            r.log_landed(project, 0, Ok(commits.to_vec()), cx);
            r.open_log_commit(project, SHA);
            r.log_files_landed(
                project,
                SHA.into(),
                Ok(vec![FileChange {
                    path: "desktop/src/panes.rs".into(),
                    from: None,
                    mark: crate::theme::Mark::Modified,
                }]),
                cx,
            );
            r
        });
        root = Some(entity.clone());
        gpui_component::Root::new(entity, window, cx)
    });
    cx.simulate_resize(size(px(1454.), px(880.)));
    cx.run_until_parked();
    (dir, root.unwrap(), cx)
}

fn click(cx: &mut VisualTestContext, name: &'static str) {
    let point = cx
        .debug_bounds(name)
        .unwrap_or_else(|| panic!("{name} not drawn"))
        .center();
    cx.simulate_click(point, Default::default());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn scaled_log_edges_reset_without_overwriting_another_project(cx: &mut TestAppContext) {
    let (dir, root, cx) = mount(cx);
    let other = tempfile::tempdir().unwrap();
    let project = root.update(cx, |r, cx| {
        r.settings.ui_font_size = 16.;
        r.move_tool(Tool::Git, Dock::Left, cx);
        r.with_panels(|p| p.left.size = 880.);
        cx.notify();
        r.active_project.unwrap()
    });
    cx.run_until_parked();
    let grip = cx.debug_bounds("grip-log-branches").unwrap();
    let start = grip.center();
    let step = gpui::point(px(8.), px(0.));
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(start - step, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    let end = cx.debug_bounds("grip-log-branches").unwrap().center();
    assert_eq!(end.x, start.x - px(8.));
    let changed = root.update(cx, |r, cx| {
        let view = r.log_preferences();
        let id = r.desk.open_in(r.desk.active_workspace(), other.path());
        r.active_project = Some(id);
        r.ensure_log(cx);
        assert_eq!(r.log_preferences().branches, 200.);
        r.active_project = Some(project);
        view
    });
    guild_session::store::flush();
    assert_eq!(
        guild_session::project_state::load(dir.path()).log,
        Some(changed)
    );
    assert!(
        guild_session::project_state::load(other.path())
            .log
            .is_none()
    );
    cx.simulate_event(gpui::MouseDownEvent {
        position: end,
        button: gpui::MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_mouse_up(end, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    assert_eq!(
        cx.debug_bounds("grip-log-branches").unwrap().center(),
        start
    );
    cx.update(|_, cx| assert_eq!(root.read(cx).log_preferences().branches, 200.));
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn every_nonempty_combination_can_be_reached_and_left(cx: &mut TestAppContext) {
    let (_dir, _root, cx) = mount(cx);
    let areas = ["log-branches", "log-history", "log-files", "log-message"];
    let buttons = [
        "log-toggle-branches",
        "log-toggle-history",
        "log-toggle-files",
        "log-toggle-message",
    ];
    for mask in 1..16 {
        for (i, button) in buttons.iter().enumerate() {
            if mask & (1 << i) == 0 {
                click(cx, button);
            }
        }
        for (i, name) in areas.iter().enumerate() {
            assert_eq!(
                cx.debug_bounds(name).is_some(),
                mask & (1 << i) != 0,
                "{mask:b} {name}"
            );
        }
        assert_eq!(
            cx.debug_bounds("grip-log-message").is_some(),
            mask & 12 == 12
        );
        assert_eq!(
            cx.debug_bounds("grip-log-details").is_some(),
            mask & 2 != 0 && mask & 12 != 0
        );
        for (i, button) in buttons.iter().enumerate() {
            if mask & (1 << i) == 0 {
                click(cx, button);
            }
        }
    }
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn log_layout_and_restore(cx: &mut TestAppContext) {
    let (dir, root, cx) = mount(cx);
    click(cx, "log-toggle-files");
    assert!(
        cx.debug_bounds("grip-log-message").is_none(),
        "Files releases the whole details area to the message"
    );
    click(cx, "log-toggle-files");
    let history = cx.debug_bounds("log-history").unwrap();
    let branches = cx.debug_bounds("log-branches").unwrap();
    let field = cx
        .debug_bounds("log-branch-field")
        .expect("visible branch search");
    assert_eq!(field.size.width, branches.size.width - px(20.));
    let tree = cx.debug_bounds("log-files").unwrap();
    assert_eq!(tree.top(), history.top());
    assert_eq!(tree.left(), history.right());
    click(cx, "log-copy-hash");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().unwrap().text()),
        Some(SHA.into())
    );
    click(cx, "log-toggle-files");
    assert!(cx.debug_bounds("log-files").is_none());
    assert!(cx.debug_bounds("log-message").unwrap().size.height > tree.size.height);
    click(cx, "log-toggle-branches");
    click(cx, "log-toggle-history");
    click(cx, "log-toggle-message");
    assert!(
        cx.debug_bounds("log-message").is_some(),
        "last available pane stays"
    );
    assert!(cx.debug_bounds("log-history").is_none());
    guild_session::store::flush();
    let saved = guild_session::project_state::load(dir.path()).log.unwrap();
    assert!(saved.hide_branches && saved.hide_files && saved.hide_history && !saved.hide_message);
    cx.update(|_, cx| {
        let mut desk = Desk::default();
        desk.normalise();
        let id = desk.open_in(desk.active_workspace(), dir.path());
        desk.look_at(Some(id), None);
        let reopened = cx.new(|cx| Root::from_state(Default::default(), desk, cx));
        assert_eq!(reopened.read(cx).log_preferences(), saved);
    });
    root.update(cx, |r, cx| {
        r.log_landed(r.active_project.unwrap(), 0, Ok(Vec::new()), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-message").is_none());
    assert!(cx.debug_bounds("log-history").unwrap().size.width > history.size.width);
    root.update(cx, |r, cx| {
        r.move_tool(Tool::Git, Dock::Right, cx);
        r.with_panels(|p| p.right.size = 494.);
        cx.notify();
    });
    cx.run_until_parked();
    click(cx, "log-panels");
    click(cx, "menu-item-0");
    assert!(cx.debug_bounds("log-branches").is_some());
    assert!(cx.debug_bounds("log-history").is_some());
    root.update(cx, |r, cx| {
        r.with_panels(|p| p.right.size = 210.);
        cx.notify()
    });
    cx.run_until_parked();
    click(cx, "log-filters");
    click(cx, "menu-item-2");
    cx.update(|_, cx| {
        assert!(
            root.read(cx)
                .log_filter_open(crate::view::menu::log_filter::FilterMenu::Date)
        )
    });
}
fn drag(
    cx: &mut VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) {
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
}

fn clipboard(cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| {
        cx.read_from_clipboard()
            .and_then(|clip| clip.text())
            .unwrap_or_default()
    })
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn unicode_passage_and_field_have_separate_clipboard_targets(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    click(cx, "log-toggle-files");
    let body = cx.debug_bounds("log-message").unwrap();
    let start = body.origin + gpui::point(px(13.), px(63.));
    let end = body.origin + gpui::point(px(260.), px(82.));
    drag(cx, end, start);
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(cx), "Keep the pane tree\nПривет мир");
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("other".into())));
    click(cx, "log-copy-selection");
    assert_eq!(clipboard(cx), "Keep the pane tree\nПривет мир");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    assert!(cx.debug_bounds("log-history").is_some());
    drag(cx, start, end);
    click(cx, "log-filter-field");
    cx.simulate_keystrokes("a b c cmd-a cmd-c");
    cx.run_until_parked();
    assert_eq!(clipboard(cx), "abc");
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    cx.update(|_, cx| assert_eq!(root.read(cx).log_filter().text, "abc"));
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn fragments_do_not_activate_rows_and_file_copy_falls_back_to_paths(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    let tabs = cx.update(|_, cx| root.read(cx).tabs.len());
    for (cell, value) in [
        ("log-branch-name-0", "fix/вкладка"),
        ("log-summary-1", "Retain single-pane job targets"),
        ("log-ref-1", "job-targets"),
        ("log-author-1", "Maya Ellis"),
        ("log-directory-name-0", "desktop/src"),
        ("log-file-name-1", "panes.rs"),
        ("log-hash-0", "7ca19f2"),
        ("log-subject-0", "Retain single-pane job targets"),
    ] {
        let bounds = cx
            .debug_bounds(cell)
            .unwrap_or_else(|| panic!("missing {cell}"));
        drag(
            cx,
            gpui::point(bounds.left() + px(0.1), bounds.center().y),
            gpui::point(bounds.right() + px(4.), bounds.center().y),
        );
        cx.simulate_keystrokes("cmd-c");
        assert_eq!(clipboard(cx), value, "{cell}");
        cx.update(|_, cx| {
            let root = root.read(cx);
            assert_eq!(root.log().unwrap().opened.as_deref(), Some(SHA));
            assert_eq!(root.log_scope(), crate::git::Scope::All);
            assert_eq!(root.tabs.len(), tabs);
        });
    }
    let file = cx.debug_bounds("log-file-name-1").unwrap().center();
    cx.simulate_click(
        file,
        gpui::Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(cx), "desktop/src/panes.rs");
    cx.update(|_, cx| assert_eq!(root.read(cx).tabs.len(), tabs));
    click(cx, "log-file-name-1");
    cx.update(|_, cx| assert_eq!(root.read(cx).tabs.len(), tabs + 1));
}

fn refresh_files(root: &mut Root, cx: &mut Context<Root>, names: &[&str]) {
    let files = names
        .iter()
        .map(|name| FileChange {
            path: format!("desktop/src/{name}").into(),
            from: None,
            mark: crate::theme::Mark::Modified,
        })
        .collect();
    root.log_files_landed(root.active_project.unwrap(), SHA.into(), Ok(files), cx);
}

fn drag_during_reply(cx: &mut VisualTestContext, root: &Entity<Root>, cell: &'static str) {
    let bounds = cx.debug_bounds(cell).unwrap();
    let from = gpui::point(bounds.left() + px(0.1), bounds.center().y);
    let to = from + gpui::point(px(24.), px(0.));
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-copy-selection").is_some());
    root.update(cx, |r, cx| refresh_files(r, cx, &["other.rs"]));
    cx.run_until_parked();
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn file_reply_keeps_a_drag_on_another_commit(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    drag_during_reply(cx, &root, "log-summary-1");
    cx.update(|_, cx| assert_eq!(root.read(cx).log().unwrap().opened.as_deref(), Some(SHA)));
    cx.simulate_keystrokes("cmd-c");
    let part = clipboard(cx);
    assert!(!part.is_empty() && "Retain".starts_with(&part));
    click(cx, "log-summary-1");
    cx.update(|_, cx| {
        assert_eq!(
            root.read(cx).log().unwrap().opened.as_deref(),
            Some("beef56789")
        )
    });
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn replacing_a_dragged_file_does_not_open_a_diff(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    let tabs = cx.update(|_, cx| root.read(cx).tabs.len());
    drag_during_reply(cx, &root, "log-file-name-1");
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    cx.update(|_, cx| assert_eq!(root.read(cx).tabs.len(), tabs));
    click(cx, "log-file-name-1");
    cx.update(|_, cx| assert_eq!(root.read(cx).tabs.len(), tabs + 1));
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn panels_returns_keys_to_files_without_navigating_hidden_history(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    for button in [
        "log-toggle-branches",
        "log-toggle-history",
        "log-toggle-message",
    ] {
        click(cx, button);
    }
    root.update(cx, |r, cx| {
        r.move_tool(Tool::Git, Dock::Right, cx);
        r.with_panels(|p| p.right.size = 494.);
        refresh_files(r, cx, &["panes.rs", "tabs.rs"]);
    });
    cx.run_until_parked();
    let file = cx.debug_bounds("log-file-name-1").unwrap().center();
    cx.simulate_click(
        file,
        gpui::Modifiers {
            platform: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();
    for branches in [false, true] {
        if branches {
            click(cx, "log-panels");
            click(cx, "menu-item-0");
            cx.simulate_keystrokes("up");
        }
        assert_eq!(cx.debug_bounds("log-branches").is_some(), branches);
        assert!(cx.debug_bounds("log-history").is_none());
        click(cx, "log-panels");
        assert!(cx.debug_bounds("menu-item-0").is_some());
        cx.simulate_keystrokes("escape cmd-c");
        assert_eq!(clipboard(cx), "desktop/src/panes.rs");
        cx.simulate_keystrokes("down cmd-c");
        cx.update(|_, cx| assert_eq!(root.read(cx).log().unwrap().opened.as_deref(), Some(SHA)));
        assert_eq!(clipboard(cx), "desktop/src/tabs.rs");
    }
    click(cx, "log-branch-field");
    cx.simulate_keystrokes("down enter");
    cx.update(|_, cx| assert_eq!(root.read(cx).log().unwrap().opened.as_deref(), Some(SHA)));
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn a_new_relative_minute_retires_the_previous_caption(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let set_age = |cx: &mut VisualTestContext, seconds| {
        root.update(cx, |r, cx| {
            r.logs.get_mut(&r.active_project.unwrap()).unwrap().commits[0].time = now - seconds;
            cx.notify();
        });
        cx.run_until_parked();
    };
    set_age(cx, 90_i64);
    let date = cx.debug_bounds("log-date-0").unwrap();
    drag(
        cx,
        gpui::point(date.left() + px(0.1), date.center().y),
        date.bottom_right(),
    );
    click(cx, "log-copy-selection");
    assert_eq!(
        clipboard(cx),
        cx.update(|_, cx| root.read(cx).ui().commit_date(now - 90, now, 0))
    );
    cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("other".into())));
    set_age(cx, 150);
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(cx), "other");
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn minimum_side_dock_keeps_both_tabs_copy_and_panels_reachable(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    root.update(cx, |r, cx| {
        r.move_tool(Tool::Git, Dock::Right, cx);
        r.with_panels(|p| p.right.size = 160.);
        r.settings.language = guild_session::Language::Russian;
        r.logs.get_mut(&r.active_project.unwrap()).unwrap().scope =
            crate::git::Scope::Named("feature/a-long-branch-name-for-the-console".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-summary-0").unwrap().size.width >= px(80.));
    for font in [
        crate::scale::BASE_UI_FONT_SIZE,
        guild_session::MAX_UI_FONT_SIZE,
    ] {
        root.update(cx, |r, cx| {
            r.settings.ui_font_size = font;
            cx.notify();
        });
        cx.run_until_parked();
        let title = cx.debug_bounds("log-summary-0").unwrap();
        drag(
            cx,
            title.origin + gpui::point(px(1.), px(4.)),
            title.bottom_right(),
        );
        cx.simulate_keystrokes("cmd-c");
        let text = clipboard(cx);
        assert!(
            !text.is_empty() && "Retain single-pane job targets".starts_with(&text),
            "{text}"
        );
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("other".into())));
        click(cx, "log-copy-selection");
        assert_eq!(clipboard(cx), text);
        click(cx, "git-tab-console");
        cx.update(|_, cx| assert_eq!(root.read(cx).git_face(), guild_session::GitFace::Console));
        click(cx, "git-tab-log");
        cx.update(|_, cx| assert_eq!(root.read(cx).git_face(), guild_session::GitFace::Log));
        let branches = cx.debug_bounds("log-branches").is_some();
        click(cx, "log-panels");
        click(cx, "menu-item-0");
        assert_ne!(cx.debug_bounds("log-branches").is_some(), branches);
    }
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn short_dock_keeps_the_message_and_a_file_row_reachable(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    root.update(cx, |r, cx| {
        r.with_panels(|p| p.bottom.size = 90.);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-message").unwrap().size.height >= px(60.));
    assert!(cx.debug_bounds("log-files").unwrap().size.height >= px(22.));
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn wrapped_unicode_copies_source_breaks_and_expires_across_projects(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    let other = tempfile::tempdir().unwrap();
    let message = "Первые слова и достаточно длинная строка, чтобы текст перенёсся автоматически.\n\nSecond paragraph.";
    let (project, id) = root.update(cx, |r, cx| {
        let project = r.active_project.unwrap();
        let state = r.logs.get_mut(&project).unwrap();
        state.commits[0].body = message.into();
        let id = r.desk.open_in(r.desk.active_workspace(), other.path());
        cx.notify();
        (project, id)
    });
    click(cx, "log-toggle-files");
    let body = cx.debug_bounds("log-body-0").unwrap();
    assert!(body.size.height > px(60.));
    drag(
        cx,
        body.origin + gpui::point(px(0.1), px(4.)),
        body.bottom_right(),
    );
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(clipboard(cx), message);
    let start = body.origin + gpui::point(px(0.1), px(4.));
    drag(cx, start, start + gpui::point(px(45.), px(0.)));
    click(cx, "log-copy-selection");
    let part = clipboard(cx);
    assert!(
        message.starts_with(&part) && (2..10).contains(&part.chars().count()),
        "{part:?}"
    );
    for owner in [id, project] {
        root.update(cx, |r, cx| {
            r.active_project = Some(owner);
            r.ensure_log(cx);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("log-copy-selection").is_none());
    }
}

#[gpui::test]
#[ignore = "runs in isolated_log_tree_state"]
fn changing_rows_and_refreshing_data_retire_fragments(cx: &mut TestAppContext) {
    let (_dir, root, cx) = mount(cx);
    let second = cx.debug_bounds("log-summary-1").unwrap().center();
    cx.simulate_click(
        second,
        gpui::Modifiers {
            shift: true,
            ..Default::default()
        },
    );
    cx.run_until_parked();
    cx.update(|_, cx| assert_eq!(root.read(cx).log().unwrap().selection.shas.len(), 2));
    assert!(cx.debug_bounds("log-copy-hash").is_none());
    let first = cx.debug_bounds("log-summary-0").unwrap();
    let start = gpui::point(first.left(), first.center().y);
    drag(cx, start, start + gpui::point(px(30.), px(0.)));
    assert!(cx.debug_bounds("log-copy-selection").is_some());
    cx.simulate_keystrokes("up");
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    cx.update(|_, cx| assert_eq!(root.read(cx).log().unwrap().opened.as_deref(), Some(SHA)));
    drag(cx, start, start + gpui::point(px(30.), px(0.)));
    assert!(cx.debug_bounds("log-copy-selection").is_some());
    root.update(cx, |r, cx| {
        r.log_landed(r.active_project.unwrap(), 0, Ok(vec![]), cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("log-copy-selection").is_none());
    cx.simulate_keystrokes("a");
    cx.run_until_parked();
    cx.update(|_, cx| {
        assert_eq!(
            root.read(cx).log_filter().text,
            "a",
            "the first key after a refresh still reaches the field"
        )
    });
}
