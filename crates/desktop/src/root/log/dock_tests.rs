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
