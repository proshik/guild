use crate::Root;
use gpui::{AppContext, TestAppContext, px};

#[gpui::test]
fn scratch_shortcuts_create_once_and_restore_editor_focus(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_shortcuts_create_once_and_restore_editor_focus"
    )) {
        return;
    }
    cx.executor().allow_parking();
    let fixture = tempfile::tempdir().unwrap();
    let mut made = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        crate::actions::install(cx);
        let root = cx.new(|cx| {
            let mut desk = guild_session::Desk::default();
            let project = desk.open_in(desk.active_workspace(), fixture.path());
            desk.look_at(Some(project), None);
            let mut root = Root::diagnostic(desk, crate::paths::state_dir(), cx);
            root.active_project = Some(project);
            root.isolated_render = true;
            root
        });
        made = Some(root.clone());
        gpui_component::Root::new(root, window, cx)
    });
    let root = made.unwrap();
    cx.simulate_resize(gpui::size(px(1180.), px(760.)));
    cx.update(|window, cx| {
        window.activate_window();
        window.simulate_next_frame(cx);
    });
    cx.run_until_parked();
    let project = root.update(cx, |r, cx| {
        cx.notify();
        r.active_project.take()
    });
    cx.simulate_keystrokes("cmd-alt-shift-n ctrl-cmd-n");
    assert!(root.read_with(cx, |r, _| r.picker.is_none() && r.tabs.is_empty()));
    root.update(cx, |r, cx| {
        r.active_project = project;
        cx.notify()
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-alt-shift-n");
    assert_eq!(
        root.read_with(cx, |r, _| r.picker_lit().len()),
        crate::highlight::Language::ALL.len() + 1
    );
    cx.simulate_keystrokes("escape");
    assert!(root.read_with(cx, |r, _| r.tabs.is_empty()));
    cx.simulate_keystrokes("cmd-alt-shift-n j s o n enter");
    cx.run_until_parked();
    let id = root.update(cx, |r, cx| {
        let Some(crate::Body::Scratch { id, tab }) = r.active_body() else {
            panic!("expected scratch editor")
        };
        assert_eq!(tab.read(cx).language().unwrap().name, "json");
        assert!(r.dirty_file_tabs(None, cx).is_empty());
        *id
    });
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    assert!(
        !crate::paths::state_dir()
            .join("scratches")
            .join(id.to_string())
            .exists()
    );
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("h i cmd-s ctrl-cmd-n");
    cx.run_until_parked();
    assert_eq!(root.read_with(cx, |r, _| r.tabs.len()), 1);
    let bytes = std::fs::read(
        crate::paths::state_dir()
            .join("scratches")
            .join(uuid::Uuid::nil().to_string()),
    )
    .unwrap();
    assert_eq!(bytes, b"hi");
    cx.simulate_keystrokes("cmd-f");
    cx.run_until_parked();
    cx.update(|window, cx| assert!(crate::text_field::focused(window, cx)));
    cx.simulate_keystrokes("escape");
    let second = fixture.path().join("second");
    std::fs::create_dir(&second).unwrap();
    root.update(cx, |r, cx| {
        r.open_project_in_workspace(r.active_workspace, &second, cx);
    });
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let views = r
            .tabs
            .iter()
            .flat_map(crate::Tab::bodies)
            .filter_map(|b| match b {
                crate::Body::Scratch { tab, .. } => Some(tab),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(views.len(), 2);
        assert_eq!(views[0], views[1]);
        assert_eq!(views[1].read(cx).scratch_text(cx), "hi");
    });
    guild_session::flush();
}
