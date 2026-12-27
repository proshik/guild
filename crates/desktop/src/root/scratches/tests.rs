mod boundaries;
mod ownership;
mod reactivation;

use crate::Root;
use gpui::{AppContext, TestAppContext, px};

fn window<'a>(
    cx: &'a mut TestAppContext,
    folder: &std::path::Path,
) -> (gpui::Entity<Root>, &'a mut gpui::VisualTestContext) {
    cx.executor().allow_parking();
    let mut made = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        crate::actions::install(cx);
        let root = cx.new(|cx| {
            let mut desk = guild_session::Desk::default();
            let project = desk.open_in(desk.active_workspace(), folder);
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
    (root, cx)
}

#[gpui::test]
fn scratch_shortcuts_create_once_and_restore_editor_focus(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_shortcuts_create_once_and_restore_editor_focus"
    )) {
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());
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
    cx.update(|w, cx| {
        for key in ["z", "z", "z", "enter"] {
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        }
    });
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert_eq!(r.picker_query(), "zzz");
        assert!(r.tabs.is_empty());
    });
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
fn scratch_section_takes_tab_without_taking_project_file_arrows(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_section_takes_tab_without_taking_project_file_arrows"
    )) {
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    std::fs::write(fixture.path().join("spec.rs"), "").unwrap();
    let (root, cx) = window(cx, fixture.path());
    root.update(cx, |r, cx| {
        r.reveal_tool(guild_session::Tool::Explorer, cx);
        r.ensure_active_tree(cx);
    });
    cx.run_until_parked();
    cx.update(|w, cx| w.focus(&root.read(cx).tree().unwrap().focus.clone(), cx));
    cx.run_until_parked();
    cx.update(|w, cx| assert!(root.read(cx).tree_has_focus(w)));
    cx.simulate_keystrokes("end");
    assert!(root.read_with(cx, |r, _| r.tree().unwrap().selected.is_some()));
    cx.simulate_keystrokes("down");
    let last = |cx: &mut gpui::VisualTestContext| {
        root.read_with(cx, |r, _| r.tree().unwrap().selected.clone())
    };
    assert_eq!(last(cx), Some("spec.rs".into()));
    cx.simulate_keystrokes("tab down");
    assert_eq!(last(cx), None);
    assert_eq!(
        root.read_with(cx, |r, _| r.scratches.selected),
        Some(super::Node::Doc(crate::scratch::NOTE))
    );
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(last(cx), Some("spec.rs".into()));
    cx.simulate_keystrokes("tab down enter");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| matches!(
        r.active_body(),
        Some(crate::Body::Scratch {
            id: crate::scratch::NOTE,
            ..
        })
    )));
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
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());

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
    cx.simulate_keystrokes("h e l l o enter h e l l o");
    run(Doc(id), ScratchDuplicate, cx);
    cx.simulate_keystrokes("cmd-a x");
    run(Header, ShowScratchFiles, cx);
    cx.simulate_keystrokes("h e l l o");
    cx.run_until_parked();
    assert_eq!(root.read_with(cx, |r, _| r.picker_lit().len()), 2);
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        assert!(matches!(r.active_body(),Some(crate::Body::Scratch{id:key,..}) if *key==id));
        assert_eq!(
            r.scratch_view(id).unwrap().read(cx).scratch_text(cx),
            "hello\nhello"
        );
        assert_eq!(
            r.scratch_view(id)
                .unwrap()
                .read(cx)
                .editor()
                .unwrap()
                .read(cx)
                .selected_range(),
            6..11
        );
    });
    run(Header, ScratchToggle, cx);
    assert_eq!(root.read_with(cx, |r, _| r.scratch_rows().len()), 1);
    guild_session::flush();
}

#[gpui::test]
fn scratch_selection_comes_from_the_focused_terminal_not_the_editor(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_selection_comes_from_the_focused_terminal_not_the_editor"
    )) {
        return;
    }
    use gpui::Focusable;
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("o l d cmd-a");
    let terminal = root.update(cx, |r, cx| {
        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.env_clear();
        command.args(["-c", "printf 'terminal output'; exec /bin/cat"]);
        let mut look = crate::terminal::view::Look::of(&Default::default(), Default::default());
        look.copy_on_select = false;
        let terminal = crate::terminal::view::open_job(command, fixture.path(), look, cx).unwrap();
        r.add_panel_terminal(r.active_project.unwrap(), terminal.clone(), cx);
        r.reveal_tool(guild_session::Tool::Terminal, cx);
        terminal
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if terminal.read_with(cx, |t, _| t.text_for_test().contains("terminal output")) {
            break;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::yield_now();
    }
    cx.update(|w, cx| w.focus(&terminal.read(cx).focus_handle(cx), cx));
    cx.simulate_keystrokes("cmd-alt-shift-n j s o n escape");
    cx.run_until_parked();
    cx.update(|w, cx| assert!(terminal.read(cx).focus_handle(cx).is_focused(w)));
    terminal.update(cx, |v, cx| v.select_all(cx));
    let selected = terminal.read_with(cx, |v, _| v.selected_source().unwrap());
    assert_eq!(selected.trim(), "terminal output");
    cx.update(|w, cx| w.dispatch_action(Box::new(crate::actions::ScratchFromSelection), cx));
    cx.run_until_parked();
    terminal.update(cx, |v, cx| v.stop(cx));
    root.read_with(cx, |r, cx| {
        let Some(crate::Body::Scratch { tab, .. }) = r.active_body() else {
            panic!()
        };
        assert_eq!(
            tab.read(cx).scratch_text(cx),
            selected.replace("\r\n", "\n")
        );
    });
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
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());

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
    assert!(cx.debug_bounds("diff-toolbar").is_some());
    assert!(cx.debug_bounds("diff-edit").is_none());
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
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        let captured = root
            .read_with(cx, |r, _| match r.active_body().unwrap() {
                crate::Body::ScratchDiff { tab, .. } => tab.clone(),
                _ => panic!(),
            })
            .update(cx, |tab, cx| {
                tab.poll(cx);
                tab.select_all_text(cx);
                tab.selected_source().map(|(text, _)| text.to_owned())
            });
        if let Some(text) = captured {
            assert_eq!(text, "x");
            break;
        }
        assert!(std::time::Instant::now() < until);
        std::thread::yield_now();
    }
    cx.update(|w, cx| w.dispatch_action(Box::new(crate::actions::ScratchFromSelection), cx));
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let Some(crate::Body::Scratch { tab, id }) = r.active_body() else {
            panic!()
        };
        assert!(![first, second].contains(id));
        assert_eq!(tab.read(cx).scratch_text(cx), "x");
    });
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.scratch_popup(
                super::Node::Doc(first),
                crate::i18n::Text::ScratchExport,
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-a c o p y . j s o n enter");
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

#[gpui::test]
fn scratch_binding_evicts_hidden_holders_and_delete_requires_confirmation(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_binding_evicts_hidden_holders_and_delete_requires_confirmation"
    )) {
        return;
    }
    use super::Node::*;
    use crate::i18n::Text::*;
    let fixture = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(fixture.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        out.stdout
    };
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    let worktrees = tempfile::tempdir().unwrap();
    let linked = worktrees.path().join("linked");
    git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        linked.to_str().unwrap(),
    ]);
    let other = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());
    let original = root.read_with(cx, |r, _| r.active_project.unwrap());
    let run = |node, key, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| root.update(cx, |r, cx| r.scratch_command(node, key, w, cx)));
        cx.run_until_parked();
    };
    root.update(cx, |r, _| r.save());
    guild_session::flush();
    let status = git(&["status", "--porcelain"]);
    run(Header, NewPlainScratch, cx);
    cx.simulate_keystrokes("d r a f t cmd-s");
    cx.run_until_parked();
    let id = root.read_with(cx, |r, _| match r.active_body().unwrap() {
        crate::Body::Scratch { id, .. } => *id,
        _ => panic!(),
    });
    let second = root.update(cx, |r, cx| {
        r.open_project_in_workspace(r.active_workspace, other.path(), cx);
        r.active_project.unwrap()
    });
    cx.run_until_parked();
    run(Doc(id), Open, cx);
    cx.simulate_keystrokes("cmd-a s h a r e d cmd-s");
    cx.run_until_parked();
    root.update(cx, |r, cx| r.select_project(original, cx));
    cx.run_until_parked();
    let linked_project = root.update(cx, |r, cx| {
        let workspace = r.active_workspace;
        let project = r.desk.open_in(workspace, &linked);
        let placement = crate::scratch::Placement {
            workspace,
            project,
            id,
            area: guild_session::AreaId::new(),
            front: true,
        };
        let write = r.scratch_queue(cx).submit(move |db| {
            db.update(|c| {
                c.open.push(placement);
                Ok(())
            })
        });
        cx.spawn(async move |_, _| write.await.unwrap()).detach();
        project
    });
    cx.run_until_parked();
    run(Doc(id), ScratchBind, cx);
    cx.simulate_prompt_answer("Bind to");
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        assert_eq!(
            r.scratch_view(id).unwrap().read(cx).scratch_text(cx),
            "shared"
        );
        assert!(r.scratch_rows().iter().any(|row| row.node == Repo));
        assert!(!r.tabs.iter().any(|t| {
            t.seat.project == second
                && t.bodies()
                    .any(|b| matches!(b,crate::Body::Scratch{id:other,..} if *other==id))
        }));
    });
    root.update(cx, |r, cx| r.select_project(linked_project, cx));
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let Some(crate::Body::Scratch { tab, id: restored }) = r.active_body() else {
            panic!("binding lost the unvisited worktree's placement")
        };
        assert_eq!(*restored, id);
        assert_eq!(tab.read(cx).scratch_text(cx), "shared");
    });
    root.update(cx, |r, cx| r.select_project(second, cx));
    cx.run_until_parked();
    run(Header, ShowScratchFiles, cx);
    cx.simulate_keystrokes("s h a r e d");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.picker_lit().is_empty()));
    cx.simulate_keystrokes("escape");
    root.update(cx, |r, cx| r.select_project(original, cx));
    cx.run_until_parked();
    run(Doc(id), ScratchGlobalize, cx);
    cx.simulate_prompt_answer("Move to Global");
    cx.run_until_parked();
    assert!(!root.read_with(cx, |r, _| {
        r.scratch_rows().iter().any(|row| row.node == Repo)
    }));
    run(Doc(id), ScratchDelete, cx);
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.visible_scratch(id).is_some()));
    run(Doc(id), ScratchDelete, cx);
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.scratch_view(id).is_none()
        && r.visible_scratch(id).is_none()));
    guild_session::flush();
    let state = std::fs::read_to_string(fixture.path().join(".guild/state.json")).unwrap();
    assert!(!state.contains(&id.to_string()));
    assert!(!state.contains("scratch.txt"));
    assert_eq!(status, git(&["status", "--porcelain"]));
}

#[gpui::test]
fn scratch_modal_blocks_destructive_shortcuts_and_quit_refuses_unsafe_storage(
    cx: &mut TestAppContext,
) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_modal_blocks_destructive_shortcuts_and_quit_refuses_unsafe_storage"
    )) {
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("x cmd-s");
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-alt-shift-n cmd-w");
    cx.run_until_parked();
    assert_eq!(root.read_with(cx, |r, _| r.tabs.len()), 1);
    if root.read_with(cx, |r, _| r.picker.is_some()) {
        cx.simulate_keystrokes("escape");
    }
    let state = crate::paths::state_dir();
    let note = state
        .join("scratches")
        .join(crate::scratch::NOTE.to_string());
    assert!(
        std::process::Command::new("git")
            .current_dir(&state)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    cx.simulate_keystrokes("y");
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            assert!(!r.may_quit_then(w, cx, |_| panic!("lost dirty text on quit")))
        })
    });
    cx.run_until_parked();
    root.update(cx, |r, cx| {
        let note = r.scratch_view(crate::scratch::NOTE).unwrap();
        assert_eq!(note.read(cx).scratch_text(cx), "xy");
        assert!(note.read(cx).write_failure().is_some());
        r.open_project_in_workspace(r.active_workspace, &state, cx);
    });
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert_eq!(
            r.project_root().unwrap().canonicalize().unwrap(),
            state.canonicalize().unwrap()
        )
    });
    assert_eq!(std::fs::read(note).unwrap(), b"x");
    guild_session::flush();
}

#[gpui::test]
fn scratch_close_only_flushes_the_pane_being_closed(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_close_only_flushes_the_pane_being_closed"
    )) {
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, fixture.path());
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    std::fs::write(
        crate::paths::state_dir()
            .join("scratches")
            .join(crate::scratch::NOTE.to_string()),
        b"external",
    )
    .unwrap();
    cx.simulate_keystrokes("x cmd-s");
    cx.run_until_parked();
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            let tab = &mut r.tabs[0];
            let pane = tab
                .panes
                .split(tab.panes.focused(), guild_session::layout::Axis::Horizontal)
                .unwrap();
            assert!(
                tab.panes
                    .fill(
                        pane,
                        crate::Body::Settings {
                            section: crate::Section::General
                        }
                    )
                    .is_ok()
            );
            let id = tab.id;
            r.close_pane_asking(id, pane, w, cx);
        })
    });
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        assert_eq!(r.tabs[0].panes.ids().len(), 1);
        assert_eq!(
            r.scratch_view(crate::scratch::NOTE)
                .unwrap()
                .read(cx)
                .scratch_text(cx),
            "x"
        );
    });
    guild_session::flush();
}
