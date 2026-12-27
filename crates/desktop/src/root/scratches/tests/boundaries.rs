use super::*;
use crate::{
    Body, git,
    scratch::{self, Store},
};
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

fn enclosed() -> std::path::PathBuf {
    let state = crate::paths::state_dir();
    Store::open(&state)
        .unwrap()
        .create("text", b"private", false)
        .unwrap();
    git::run(&state, &["init", "-q"]).unwrap();
    fs::create_dir_all(state.join("other/scratches")).unwrap();
    fs::write(state.join("other/scratches/public"), b"public").unwrap();
    state
}

#[test]
fn scratch_git_discovery_and_folder_stage_exclude_only_the_store() {
    let parent = tempfile::tempdir().unwrap();
    let nested = parent.path().join("state");
    if !crate::root::isolation::isolated_test_with(
        concat!(
            module_path!(),
            "::scratch_git_discovery_and_folder_stage_exclude_only_the_store"
        ),
        &[
            ("GUILD_STATE_DIR", nested.as_os_str()),
            ("GUILD_ISOLATED_ROOT_STATE", nested.as_os_str()),
            ("GUILD_TEST_REPO", parent.path().as_os_str()),
        ],
    ) {
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("GUILD_TEST_REPO").unwrap());
    let state = crate::paths::state_dir();
    assert_eq!(root.join("state"), state);
    Store::open(&state)
        .unwrap()
        .create("text", b"private", false)
        .unwrap();
    git::run(&root, &["init", "-q"]).unwrap();
    fs::create_dir_all(state.join("other/scratches")).unwrap();
    fs::write(state.join("other/scratches/public"), b"public").unwrap();
    let external = git::status(&root).unwrap();
    let map = git::status::StatusMap::from_entries(git::status::parse(&external).unwrap());
    let list = crate::changes::list(&map);
    assert!(
        list.iter()
            .any(|l| l.row.path == Path::new("state") && l.row.is_dir)
    );
    let directories = crate::changes::discover_directory_tree(&root, Path::new("state"));
    assert!(!directories.contains_key(Path::new("state/scratches")));
    let paths = crate::changes::eligible_targets(&list, &directories, &["state".into()]).unwrap();
    assert_eq!(paths, [Path::new("state/other/scratches/public")]);
    for path in [
        ".",
        "state",
        "state/scratches",
        "state/scratches/catalog.json",
    ] {
        assert!(git::write(&root, &git::Write::Stage(vec![path.into()])).is_err());
    }
    assert!(git::run(&root, &["ls-files"]).unwrap().is_empty());
    assert_eq!(external, git::status(&root).unwrap());
    git::write(&root, &git::Write::Stage(paths)).unwrap();
    assert_eq!(
        git::run(&root, &["ls-files"]).unwrap(),
        b"state/other/scratches/public\n"
    );
    git::run(&root, &["add", "--", "state/scratches/catalog.json"]).unwrap();
    assert!(!git::staged_outside(&root).unwrap().is_empty());
}

#[gpui::test]
fn scratch_git_map_and_stale_change_click_cannot_open_private_files(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_git_map_and_stale_change_click_cannot_open_private_files"
    )) {
        return;
    }
    let state = enclosed();
    let worker = crate::root::git::StatusWorker::start(state.clone());
    let until = Instant::now() + Duration::from_secs(10);
    let map = loop {
        if let Some(result) = worker.take().map {
            break result.unwrap();
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    };
    let (root, cx) = window(cx, &state);
    let private = Path::new("scratches/catalog.json");
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            let p = r.active_project.unwrap();
            r.git_status.insert(p, Ok(map));
            r.refresh_changes(p, cx);
            r.changes_click(
                crate::changes::Section::Unversioned,
                private,
                false,
                Default::default(),
                w,
                cx,
            );
            r.open_file(private, w, cx);
        })
    });
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        let list = &r.changes().unwrap().list;
        assert!(
            list.iter().all(|l| !l.row.path.starts_with("scratches")),
            "private row in Changes"
        );
        assert!(list.iter().any(|l| l.row.path.starts_with("other")));
        assert!(r.tabs.is_empty(), "private path opened as file or diff");
    });
    guild_session::flush();
}

fn take_diff_selection(root: &gpui::Entity<Root>, cx: &mut gpui::VisualTestContext) {
    let until = Instant::now() + Duration::from_secs(5);
    let view = root.read_with(cx, |r, _| match r.active_body().unwrap() {
        Body::Diff { tab, .. } | Body::ScratchDiff { tab, .. } => tab.clone(),
        _ => panic!(),
    });
    loop {
        cx.run_until_parked();
        if view.update(cx, |v, cx| {
            v.poll(cx);
            v.select_all_text(cx);
            v.selected_source().is_some()
        }) {
            break;
        }
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    cx.run_until_parked();
    let at = cx.debug_bounds("diff-body").unwrap().center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Default::default());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, Default::default());
    cx.run_until_parked();
    root.read_with(cx, |r, _| {
        assert!(
            r.menu_over(|t| matches!(t, crate::view::menu::Target::DiffSelection(..))),
            "no selection menu after right click"
        );
        assert!(r.menu_target.is_none());
    });
    let item = cx.debug_bounds("menu-item-1").unwrap().center();
    cx.simulate_mouse_down(item, gpui::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(item, gpui::MouseButton::Left, Default::default());
    cx.run_until_parked();
    root.read_with(cx, |r, cx| {
        let Some(Body::Scratch { tab, .. }) = r.active_body() else {
            panic!("did not capture selection")
        };
        assert_eq!(tab.read(cx).scratch_text(cx), "right");
        assert!(r.menu_target.is_none() && r.context_menu.is_none());
    });
}

#[gpui::test]
fn scratch_menu_from_ordinary_diff_pointer(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_menu_from_ordinary_diff_pointer"
    )) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, dir.path());
    root.update(cx, |r, cx| {
        let seat = r.active_seat().unwrap();
        let tab = cx.new(|cx| {
            crate::diff_tab::DiffTab::open_proposal(
                dir.path(),
                "diff.txt".into(),
                Some(b"left".to_vec()),
                b"right".to_vec(),
                r.settings.diff_view,
                r.file_look(),
                r.ui(),
                cx,
            )
        });
        let made = r.adopt(
            seat,
            seat.project,
            Body::Diff {
                path: Some("diff.txt".into()),
                base: guild_session::Base::Proposal,
                tab,
            },
            cx,
        );
        r.show_tab(made, cx);
    });
    cx.run_until_parked();
    take_diff_selection(&root, cx);
    guild_session::flush();
}

#[gpui::test]
fn scratch_menu_from_local_diff_pointer(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_menu_from_local_diff_pointer"
    )) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (root, cx) = window(cx, dir.path());
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("l e f t cmd-alt-shift-n");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("r i g h t");
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            let Some(Body::Scratch { id, .. }) = r.active_body() else {
                panic!()
            };
            r.compare_scratches(scratch::NOTE, *id, w, cx);
        })
    });
    cx.run_until_parked();
    take_diff_selection(&root, cx);
    guild_session::flush();
}
