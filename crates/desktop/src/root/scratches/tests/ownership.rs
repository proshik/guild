use super::*;
use crate::{
    i18n::Text::*,
    root::scratches::Node,
    scratch::{self, NOTE},
};
use gpui::{Entity, VisualTestContext};
use std::fs;

fn export_form(root: &Entity<Root>, cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.scratch_command(Node::Doc(NOTE), ScratchExport, w, cx)
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-a c o p y");
    cx.run_until_parked();
    assert_eq!(
        root.read_with(cx, |r, _| r.picker_query().to_owned()),
        "copy"
    );
}

fn note(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("a b c cmd-s");
    cx.run_until_parked();
}

#[gpui::test]
fn scratch_export_cannot_follow_a_project_switch(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_export_cannot_follow_a_project_switch"
    )) {
        return;
    }
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, a.path());
    note(cx);
    export_form(&root, cx);
    root.update(cx, |r, cx| {
        r.open_project_in_workspace(r.active_workspace, b.path(), cx)
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!b.path().join("copy").exists(), "export followed focus");
    assert!(!a.path().join("copy").exists());
    assert!(root.read_with(cx, |r, _| r.picker.is_none()));
    guild_session::flush();
}

#[gpui::test]
fn scratch_search_results_leave_with_their_seat(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_search_results_leave_with_their_seat"
    )) {
        return;
    }
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, a.path());
    note(cx);
    for workspace in [false, true] {
        cx.update(|w, cx| {
            root.update(cx, |r, cx| {
                r.scratch_command(Node::Header, ShowScratchFiles, w, cx)
            })
        });
        cx.simulate_keystrokes("a b c");
        cx.run_until_parked();
        root.update(cx, |r, cx| {
            assert!(!r.picker_lit().is_empty());
            let workspace = if workspace {
                r.desk.add_workspace("second", None).unwrap()
            } else {
                r.active_workspace
            };
            let project = r.desk.open_in(workspace, b.path());
            assert!(r.select_seat(guild_session::Seat { workspace, project }, cx));
            assert!(r.picker.is_none(), "the old snippet is still mounted");
        });
        cx.run_until_parked();
        assert!(root.read_with(cx, |r, _| r.picker.is_none()));
    }
    guild_session::flush();
}

#[gpui::test]
fn scratch_export_rechecks_the_form_root_across_parent_replacement(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_export_rechecks_the_form_root_across_parent_replacement"
    )) {
        return;
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let parent = dir.path().join("chosen");
    let moved = dir.path().join("moved");
    let foreign = dir.path().join("foreign");
    for p in [&parent, &foreign] {
        fs::create_dir_all(p.join("repo")).unwrap();
        crate::git::run(&p.join("repo"), &["init", "-q"]).unwrap();
    }
    let (root, cx) = window(cx, &parent.join("repo"));
    note(cx);
    export_form(&root, cx);
    fs::rename(&parent, &moved).unwrap();
    std::os::unix::fs::symlink(&foreign, &parent).unwrap();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    for p in [&foreign, &moved] {
        assert!(
            !p.join("repo/copy").exists(),
            "published through replaced ancestor"
        );
    }
    fs::remove_file(&parent).unwrap();
    fs::rename(&moved, &parent).unwrap();
    if root.read_with(cx, |r, _| r.picker.is_some()) {
        cx.simulate_keystrokes("escape");
    }
    export_form(&root, cx);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(fs::read(parent.join("repo/copy")).unwrap(), b"abc");
    guild_session::flush();
}

#[gpui::test]
fn scratch_undo_after_failed_directory_sync_must_reach_disk_before_close(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_undo_after_failed_directory_sync_must_reach_disk_before_close"
    )) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, dir.path());
    let file = crate::paths::state_dir()
        .join("scratches")
        .join(NOTE.to_string());
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    for external in [false, true] {
        scratch::FAIL_NOTE_SYNC.store(true, std::sync::atomic::Ordering::SeqCst);
        cx.simulate_keystrokes("b cmd-s");
        cx.run_until_parked();
        assert_eq!(fs::read(&file).unwrap(), b"b");
        let view = root.read_with(cx, |r, _| r.scratch_view(NOTE).unwrap());
        assert!(view.read_with(cx, |v, _| v.write_failure().is_some()));
        cx.simulate_keystrokes("cmd-z");
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert_eq!(v.scratch_text(cx), "");
            assert!(v.is_dirty(), "Undo accepted an obsolete clean baseline");
        });
        if external {
            fs::write(&file, b"external").unwrap();
        }
        cx.simulate_keystrokes("cmd-w");
        cx.run_until_parked();
        if external {
            assert_eq!(fs::read(&file).unwrap(), b"external");
            assert!(root.read_with(cx, |r, cx| r.dirty_scratches(cx, |_| true)));
        } else {
            assert!(root.read_with(cx, |r, _| r.tabs.is_empty()));
            assert_eq!(fs::read(&file).unwrap(), b"");
            cx.simulate_keystrokes("ctrl-cmd-n");
            cx.run_until_parked();
            root.read_with(cx, |r, cx| {
                assert_eq!(r.scratch_view(NOTE).unwrap().read(cx).scratch_text(cx), "")
            });
        }
    }
    guild_session::flush();
}
