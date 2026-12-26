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
    cx.simulate_keystrokes("cmd-alt-shift-n j s o n enter");
    cx.run_until_parked();
    let path = root.read_with(cx, |r, _| {
        let Some(crate::Body::Scratch { id, .. }) = r.active_body() else {
            panic!()
        };
        crate::paths::state_dir()
            .join("scratches")
            .join(id.to_string())
    });
    cx.simulate_keystrokes("x cmd-w");
    cx.run_until_parked();
    assert_eq!(std::fs::read(&path).unwrap(), b"x");
    let catalog: serde_json::Value = serde_json::from_slice(
        &std::fs::read(crate::paths::state_dir().join("scratches/catalog.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(catalog["open"].as_array().unwrap().len(), 2);
    cx.simulate_keystrokes("cmd-alt-shift-n enter");
    cx.run_until_parked();
    let cleared = root.read_with(cx, |r, _| {
        let Some(crate::Body::Scratch { id, .. }) = r.active_body() else {
            panic!()
        };
        path.with_file_name(id.to_string())
    });
    cx.simulate_keystrokes("a cmd-s cmd-z cmd-w");
    cx.run_until_parked();
    assert_eq!(std::fs::read(cleared).unwrap(), b"");
    let note = path.with_file_name(uuid::Uuid::nil().to_string());
    std::fs::write(&note, b"external").unwrap();
    cx.simulate_keystrokes("z cmd-w");
    cx.run_until_parked();
    root.update(cx, |r, cx| {
        let Some(crate::Body::Scratch { tab, .. }) = r.active_body() else {
            panic!("a failed close lost the editor")
        };
        assert!(tab.read(cx).is_dirty());
        assert!(tab.read(cx).scratch_text(cx).contains('z'));
        assert!(tab.read(cx).write_failure().is_some());
    });
    assert_eq!(std::fs::read(&note).unwrap(), b"external");
    guild_session::flush();
}

#[gpui::test]
fn scratch_restore_preserves_unvisited_seats_and_reopens_separate_tabs(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_restore_preserves_unvisited_seats_and_reopens_separate_tabs"
    )) {
        return;
    }
    cx.executor().allow_parking();
    let fixture = tempfile::tempdir().unwrap();
    let mut desk = guild_session::Desk::default();
    desk.normalise();
    let workspace = desk.active_workspace();
    let project = desk.open_in(workspace, fixture.path());
    desk.look_at(Some(project), None);
    let mut db = crate::scratch::Store::open(&crate::paths::state_dir()).unwrap();
    let (first, _) = db.create("sql", b"SELECT 1", false).unwrap();
    let (second, _) = db.create("text", b"", false).unwrap();
    let area = guild_session::AreaId::new();
    db.update(|c| {
        for id in [first, second] {
            c.open.push(crate::scratch::Placement {
                workspace,
                project,
                id,
                area,
                front: id == second,
            });
        }
        c.open.push(crate::scratch::Placement {
            workspace: guild_session::WorkspaceId::new(),
            project,
            id: first,
            area,
            front: true,
        });
        Ok(())
    })
    .unwrap();
    drop(db);
    let mut made = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        crate::actions::install(cx);
        let root = cx.new(|cx| {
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

    root.update(cx, |r, cx| {
        assert_eq!(r.tabs.len(), 2);
        assert!(matches!(r.active_body(),Some(crate::Body::Scratch{id,..}) if *id==second));
        assert_eq!(
            r.scratch_view(first).unwrap().read(cx).scratch_text(cx),
            "SELECT 1"
        );
        let panes = &mut r.tabs[0].panes;
        let pane = panes.focused();
        let other = panes
            .split(pane, guild_session::layout::Axis::Horizontal)
            .unwrap();
        assert!(
            panes
                .fill(
                    other,
                    crate::Body::Settings {
                        section: crate::Section::General
                    }
                )
                .is_ok()
        );
        cx.notify();
    });
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    let dir = crate::paths::state_dir().join("scratches");
    assert!(dir.join(second.to_string()).exists());
    let json = std::fs::read_to_string(dir.join("catalog.json")).unwrap();
    assert!(!json.contains("pane"));
    let c: crate::scratch::Catalog = serde_json::from_str(&json).unwrap();
    assert_eq!(c.open.len(), 2);
    assert!(c.open.iter().all(|p| p.id == first));
    guild_session::flush();
}

#[gpui::test]
fn scratch_organise_and_search_live_text(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_organise_and_search_live_text"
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

    let state = crate::paths::state_dir();
    cx.simulate_keystrokes("cmd-alt-shift-n j s o n enter");
    cx.run_until_parked();
    let id = root.read_with(cx, |r, _| match r.active_body().unwrap() {
        crate::Body::Scratch { id, .. } => *id,
        _ => panic!(),
    });
    assert!(
        !crate::search::walker(&state)
            .build()
            .flatten()
            .any(|e| e.path().starts_with(state.join("scratches")))
    );
    use super::Node::*;
    use crate::i18n::Text::*;
    let run = |node, cmd, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| root.update(cx, |r, cx| r.scratch_command(node, cmd, w, cx)));
        cx.run_until_parked();
    };
    run(Global, ScratchFolder, cx);
    cx.simulate_keystrokes("a p i enter");
    cx.run_until_parked();
    run(Doc(id), ScratchRename, cx);
    cx.simulate_keystrokes("cmd-a d a t a enter");
    cx.run_until_parked();
    run(Doc(id), ScratchPin, cx);
    run(Doc(id), ScratchMove, cx);
    cx.simulate_keystrokes("a p i enter");
    cx.run_until_parked();
    run(Doc(id), ScratchChange, cx);
    cx.simulate_keystrokes("s q l enter");
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let item = r.visible_scratch(id).unwrap();
        assert_eq!(item.name, "data");
        assert!(item.pinned);
        assert!(item.parent.is_some());
        assert_eq!(
            r.scratch_view(id)
                .unwrap()
                .read(cx)
                .language()
                .unwrap()
                .name,
            "sql"
        );
    });
    cx.simulate_keystrokes("h e l l o");
    run(Doc(id), ScratchDuplicate, cx);
    cx.simulate_keystrokes("cmd-a x");
    run(Header, ShowScratchFiles, cx);
    cx.simulate_keystrokes("h e l l o");
    cx.run_until_parked();
    assert_eq!(root.read_with(cx, |r, _| r.picker_lit().len()), 1);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        assert!(matches!(r.active_body(),Some(crate::Body::Scratch{id:key,..}) if *key==id));
        assert_eq!(
            r.scratch_view(id).unwrap().read(cx).scratch_text(cx),
            "hello"
        );
    });
    run(Header, ScratchToggle, cx);
    assert_eq!(root.read_with(cx, |r, _| r.scratch_rows().len()), 1);
    guild_session::flush();
}

#[gpui::test]
fn scratch_clipboard_selection_export_and_local_comparison(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_clipboard_selection_export_and_local_comparison"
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

    let input = "[1,\r\n2,\n3]";
    cx.update(|w, cx| {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(input.to_owned()));
        w.dispatch_action(Box::new(crate::actions::ScratchFromClipboard), cx);
    });
    cx.run_until_parked();
    let first = root.read_with(cx, |r, cx| {
        let Some(crate::Body::Scratch { id, tab }) = r.active_body() else {
            panic!()
        };
        assert_eq!(tab.read(cx).language().unwrap().name, "json");
        *id
    });
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            let v = r.scratch_view(first).unwrap();
            let e = v.read(cx).editor().unwrap().clone();
            e.update(cx, |e, cx| e.set_selected_range(1..5, cx));
            w.dispatch_action(Box::new(crate::actions::ScratchFromSelection), cx);
        })
    });
    cx.run_until_parked();
    let second = root.read_with(cx, |r, cx| {
        let Some(crate::Body::Scratch { id, tab }) = r.active_body() else {
            panic!()
        };
        assert_ne!(*id, first);
        assert_eq!(tab.read(cx).scratch_text(cx), "1,\n2");
        *id
    });
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.scratch_command(
                super::Node::Doc(first),
                crate::i18n::Text::ScratchMinify,
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    let first_text = |cx: &mut gpui::VisualTestContext| {
        root.read_with(cx, |r, cx| {
            r.scratch_view(first).unwrap().read(cx).scratch_text(cx)
        })
    };
    assert_eq!(first_text(cx), "[1,2,3]");
    cx.simulate_keystrokes("cmd-z");
    cx.run_until_parked();
    assert_eq!(first_text(cx), "[1,\n2,\n3]");
    cx.update(|w, cx| root.update(cx, |r, cx| r.open_scratch(second, None, w, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-a x");
    cx.update(|w, cx| root.update(cx, |r, cx| r.compare_scratches(first, second, w, cx)));
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let Some(crate::Body::ScratchDiff { tab, .. }) = r.active_body() else {
            panic!("expected snapshot pair")
        };
        assert!(tab.read(cx).base().is_none());
        assert_eq!(
            tab.read(cx).revision_labels(0),
            ["scratch.json", "scratch_1.json"]
        );
    });
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.export_scratch(first, "copy.json".into(), w, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(
        std::fs::read(fixture.path().join("copy.json")).unwrap(),
        b"[1,\r\n2,\r\n3]"
    );
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.scratch_command(
                super::Node::Doc(first),
                crate::i18n::Text::ScratchFormat,
                w,
                cx,
            );
            let e = r
                .scratch_view(first)
                .unwrap()
                .read(cx)
                .editor()
                .unwrap()
                .clone();
            e.update(cx, |e, cx| e.replace_all("[42]".to_string(), w, cx));
        })
    });
    cx.run_until_parked();
    assert_eq!(first_text(cx), "[42]");
    guild_session::flush();
}
