use super::*;
use gpui::{AppContext, TestAppContext};
use guild_session::{Desk, Runs, SessionRecord};
use std::time::Instant;

#[gpui::test]
fn navigation_does_not_rewrite_an_unrelated_checkout(cx: &mut TestAppContext) {
    switch(cx, 4, 8);
}

#[gpui::test]
#[ignore = "release timing, not a display measurement"]
fn retained_navigation_distribution(cx: &mut TestAppContext) {
    switch(cx, 200, 400);
}

fn switch(cx: &mut TestAppContext, count: usize, iterations: usize) {
    cx.executor().allow_parking();
    let base = tempfile::tempdir().unwrap();
    let global = base.path().join("workspace.json");
    let mut desk = Desk::default();
    desk.normalise();
    let first = desk.active_workspace();
    let mut pages = serde_json::to_value(&desk).unwrap();
    for i in 1..count {
        pages["workspaces"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"id":WorkspaceId::new(), "name":format!("page {i}")}));
    }
    let mut desk: Desk = serde_json::from_value(pages).unwrap();
    let workspaces: Vec<_> = desk.workspaces().iter().map(|w| w.id).collect();
    let mut sessions = Vec::new();
    for (i, workspace) in workspaces.iter().copied().enumerate() {
        let path = base.path().join(format!("project {i}"));
        std::fs::create_dir(&path).unwrap();
        let project = desk.open_in(workspace, &path);
        desk.open_in(first, &path);
        let seat = Seat { workspace, project };
        for _ in 0..4 {
            sessions.push((
                seat,
                desk.add_session(SessionRecord::new(
                    "shell".into(),
                    seat,
                    path.clone(),
                    Runs::Shell,
                )),
            ));
        }
    }
    let root = cx.update(|cx| {
        cx.new(|cx| {
            let mut root = Root::diagnostic(desk, base.path().into(), cx);
            root.restored_workspaces.extend(workspaces);
            for &(seat, session) in &sessions {
                root.adopt(
                    seat,
                    seat.project,
                    crate::Body::Broken {
                        session,
                        reason: "fixture".into(),
                    },
                    cx,
                );
            }
            root.save();
            root
        })
    });
    guild_session::flush();
    let other = base
        .path()
        .join(format!("project {}/.guild/state.json", count - 1));
    let mut external = std::fs::read(&other).unwrap();
    external.push(b'\n');
    std::fs::write(&other, &external).unwrap();
    let mut samples = Vec::new();
    let mut last = None;
    for i in 0..iterations {
        let session = sessions[4 * (i % (count - 1)) + i % 4].1;
        let start = Instant::now();
        cx.update(|cx| {
            root.update(cx, |r, cx| {
                assert!(r.go_to_session_in_workspace(session, cx));
                assert_eq!(r.active_session(), Some(session));
            })
        });
        samples.push(start.elapsed().as_micros());
        last = Some(session);
    }
    samples.sort_unstable();
    println!(
        "switch us n={iterations} p50={} p95={} p99={} max={}",
        samples[iterations / 2],
        samples[iterations * 95 / 100],
        samples[iterations * 99 / 100],
        samples[iterations - 1]
    );
    guild_session::flush();
    let saved = guild_session::persist::load(&global);
    assert_eq!(saved.active_session(), last);
    assert_eq!(saved.sessions().count(), sessions.len());
    assert!(
        std::fs::read(&other).unwrap() == external,
        "navigation rewrote an unrelated project's state"
    );
    cx.update(|cx| {
        root.update(cx, |r, cx| {
            r.select_workspace(first, cx);
            r.desk.mark_turn(last.unwrap());
            r.save();
        })
    });
    guild_session::flush();
    assert!(
        guild_session::persist::load(&global)
            .session(last.unwrap())
            .unwrap()
            .had_turn
    );
    assert!(
        std::fs::read(&other).unwrap() == external,
        "a local record change rewrote another checkout"
    );
}
