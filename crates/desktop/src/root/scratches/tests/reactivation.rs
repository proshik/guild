use super::*;
use crate::{
    Body,
    i18n::Text::*,
    root::scratches::Node,
    scratch::{self, NOTE, Placement, Repository, Store},
};
use std::{fs, path::Path};

fn repository(path: &Path) -> Repository {
    crate::git::run(path, &["init", "-q"]).unwrap();
    Repository::of(&crate::repository_settings::resolve_repository(path).unwrap()).unwrap()
}

#[gpui::test]
fn scratch_reactivation_hides_an_old_checkout_without_losing_edits(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_reactivation_hides_an_old_checkout_without_losing_edits"
    )) {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let path = dir.path();
    let old = repository(path);
    let (root, cx) = window(cx, path);
    let original = root.read_with(cx, |r, _| r.active_project.unwrap());
    let run = |node, key, cx: &mut gpui::VisualTestContext| {
        cx.update(|w, cx| root.update(cx, |r, cx| r.scratch_command(node, key, w, cx)));
        cx.run_until_parked();
    };
    run(Node::Header, QuickNote, cx);
    run(Node::Header, NewPlainScratch, cx);
    cx.simulate_keystrokes("s e c r e t cmd-s");
    cx.run_until_parked();
    let id = root.read_with(cx, |r, _| match r.active_body().unwrap() {
        Body::Scratch { id, .. } => *id,
        _ => panic!(),
    });
    run(Node::Doc(id), ScratchBind, cx);
    cx.simulate_prompt_answer("Bind to");
    cx.run_until_parked();
    let content = crate::paths::state_dir()
        .join("scratches")
        .join(id.to_string());
    fs::write(&content, b"external").unwrap();
    cx.simulate_keystrokes("cmd-end z cmd-s");
    cx.run_until_parked();
    cx.update(|w, cx| root.update(cx, |r, cx| r.compare_scratches(NOTE, id, w, cx)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("diff-toolbar").is_some());
    run(Node::Header, ShowScratchFiles, cx);
    cx.simulate_keystrokes("s e c r e t");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| !r.picker_lit().is_empty()));
    let away = root.update(cx, |r, cx| {
        r.open_project_in_workspace(r.active_workspace, other.path(), cx);
        r.active_project.unwrap()
    });
    cx.run_until_parked();
    fs::rename(path.join(".git"), path.join("original")).unwrap();
    assert_ne!(repository(path), old);
    root.update(cx, |r, cx| r.select_project(original, cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("diff-toolbar").is_none(),
        "old comparison visible in replacement"
    );
    root.read_with(cx, |r, cx| {
        assert!(r.picker.is_none() && r.visible_scratch(id).is_none());
        assert!(r.seat_tabs().all(
            |t| t.bodies().all(|b| !matches!(b, Body::ScratchDiff { .. })
                && !matches!(b,Body::Scratch{id:key,..} if *key==id))
        ));
        assert!(r.visible_scratch(NOTE).is_some());
        assert!(r.dirty_scratches(cx, |_| true));
    });
    run(Node::Header, ShowScratchFiles, cx);
    cx.simulate_keystrokes("s e c r e t");
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.picker_lit().is_empty()));
    cx.simulate_keystrokes("escape ctrl-cmd-n");
    cx.run_until_parked();
    assert!(root.read_with(
        cx,
        |r, _| matches!(r.active_body(),Some(Body::Scratch{id,..}) if *id==NOTE)
    ));
    fs::rename(path.join(".git"), path.join("replacement")).unwrap();
    fs::rename(path.join("original"), path.join(".git")).unwrap();
    root.update(cx, |r, cx| {
        r.select_project(away, cx);
        r.select_project(original, cx);
        assert!(r.visible_scratch(id).is_none());
    });
    cx.run_until_parked();
    run(Node::Doc(id), Open, cx);
    root.read_with(cx, |r, cx| {
        let Some(Body::Scratch { tab, .. }) = r.active_body() else {
            panic!()
        };
        assert_eq!(tab.read(cx).scratch_text(cx), "secretz");
        assert!(tab.read(cx).is_dirty());
    });
    fs::rename(path.join(".git"), path.join("original")).unwrap();
    fs::rename(path.join("replacement"), path.join(".git")).unwrap();
    root.update(cx, |r, cx| r.select_project(original, cx));
    cx.run_until_parked();
    assert!(
        root.read_with(cx, |r, _| r.visible_scratch(id).is_none()),
        "same-project reactivation reused stale metadata"
    );
    assert_eq!(fs::read(content).unwrap(), b"external");
    guild_session::flush();
}

#[gpui::test]
fn scratch_deferred_tabs_survive_a_global_open_and_retry_without_focus(cx: &mut TestAppContext) {
    if !crate::root::isolation::isolated_test(concat!(
        module_path!(),
        "::scratch_deferred_tabs_survive_a_global_open_and_retry_without_focus"
    )) {
        return;
    }
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let repo = repository(b.path());
    let state = crate::paths::state_dir();
    let (root, cx) = window(cx, a.path());
    let (home, seat) = root.update(cx, |r, _| {
        let workspace = r.active_workspace;
        let project = r.desk.open_in(workspace, b.path());
        (
            r.active_project.unwrap(),
            guild_session::Seat { workspace, project },
        )
    });
    let mut store = Store::open(&state).unwrap();
    let (bound, _) = store.create("text", b"bound", false).unwrap();
    let (missing, _) = store.create("text", b"later", false).unwrap();
    store
        .update(|c| {
            c.items.get_mut(&bound).unwrap().repository = Some(repo);
            for id in [bound, missing] {
                c.open.push(Placement {
                    workspace: seat.workspace,
                    project: seat.project,
                    area: guild_session::AreaId::new(),
                    id,
                    front: id == bound,
                });
            }
            Ok(())
        })
        .unwrap();
    drop(store);
    let file = state.join("scratches").join(missing.to_string());
    let parked = state.join("unavailable");
    fs::rename(&file, &parked).unwrap();
    let git = b.path().join(".git");
    let saved = b.path().join("metadata");
    fs::rename(&git, &saved).unwrap();
    fs::write(&git, b"gitdir: nowhere").unwrap();
    root.update(cx, |r, cx| r.select_project(seat.project, cx));
    cx.run_until_parked();
    assert!(root.read_with(cx, |r, _| r.seat_tabs().next().is_none()));
    cx.simulate_keystrokes("ctrl-cmd-n");
    cx.run_until_parked();
    let placements = || {
        let c: scratch::Catalog =
            serde_json::from_slice(&fs::read(state.join("scratches/catalog.json")).unwrap())
                .unwrap();
        c.open
            .into_iter()
            .filter(|p| p.seat() == seat)
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    let open = placements();
    assert!(open.contains(&NOTE));
    assert!(
        open.contains(&bound) && open.contains(&missing),
        "deferred placements overwritten: {open:?}"
    );
    fs::rename(&git, b.path().join("bad-link")).unwrap();
    fs::rename(&saved, &git).unwrap();
    fs::rename(&parked, &file).unwrap();
    let revisit = |cx: &mut gpui::VisualTestContext| {
        root.update(cx, |r, cx| r.select_project(home, cx));
        cx.run_until_parked();
        root.update(cx, |r, cx| r.select_project(seat.project, cx));
        cx.run_until_parked();
    };
    revisit(cx);
    root.read_with(cx, |r, cx| {
        assert_eq!(r.seat_tabs().count(), 3);
        assert_eq!(
            r.scratch_view(bound).unwrap().read(cx).scratch_text(cx),
            "bound"
        );
        assert_eq!(
            r.scratch_view(missing).unwrap().read(cx).scratch_text(cx),
            "later"
        );
        assert!(matches!(r.active_body(),Some(Body::Scratch{id,..}) if *id==NOTE));
    });
    cx.update(|w, cx| root.update(cx, |r, cx| r.open_scratch(bound, None, w, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-w");
    cx.run_until_parked();
    cx.update(|w, cx| {
        root.update(cx, |r, cx| {
            r.scratch_command(Node::Doc(missing), ScratchDelete, w, cx)
        })
    });
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    revisit(cx);
    assert_eq!(placements(), [NOTE]);
    assert!(root.read_with(cx, |r, _| r.seat_tabs().count() == 1
        && r.scratch_view(bound).is_none()
        && r.visible_scratch(missing).is_none()));
    guild_session::flush();
}
