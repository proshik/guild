//! Marked, provider-free production Root cadence driver; no alternate read cache.
use crate::{Root, root::isolation::Policy};
use gpui::{App, AppContext, Entity};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
};

pub fn root(fixture: &Path, count: usize, cx: &mut App) -> Entity<Root> {
    assert!(fixture.is_absolute() && fixture.join(".owned-runtime-worktrees").is_file());
    assert!((1..=100).contains(&count));
    let mut desk = guild_session::Desk::default();
    desk.normalise();
    for i in 0..count {
        let path = fixture.join(format!("root-{i}"));
        assert!(path.is_dir());
        desk.open_in(desk.active_workspace(), &path);
    }
    cx.new(|cx| {
        let mut root = Root::from_state_with_policy(
            guild_session::Settings {
                autosave: false,
                ..Default::default()
            },
            desk,
            Policy::Diagnostic {
                state_dir: crate::paths::state_dir(),
            },
            cx,
        );
        if std::env::var_os("GUILD_WORKTREES_WATCH").is_some() {
            // The diagnostic loop would consume and discard Git events before this driver.
            root.isolated_render = true;
            for project in root.desk.projects() {
                root.watchers
                    .insert(project.id, crate::watch::Watcher::before_git(&project.path));
            }
        }
        root
    })
}
pub fn poll(root: &Entity<Root>, cx: &mut App) {
    root.update(cx, |r, cx| {
        r.poll_git(cx);
        if !r.isolated_render {
            return;
        }
        let batches: Vec<_> = r
            .watchers
            .iter()
            .filter_map(|(id, w)| Some((*id, w.try_recv()?)))
            .collect();
        for (id, batch) in batches {
            r.git_batch(id, &batch, cx);
        }
    });
}
pub fn fence(root: &Entity<Root>, cx: &mut App) -> Vec<mpsc::Receiver<()>> {
    root.update(cx, |r, _| {
        r.status_workers
            .values()
            .map(|w| w.diagnostic_fence())
            .collect()
    })
}
pub fn begin(root: &Entity<Root>, cx: &mut App) {
    root.update(cx, |r, cx| {
        if r.isolated_render {
            let ids: Vec<_> = r.desk.projects().map(|p| p.id).collect();
            let mut samples = Vec::new();
            for &id in ids.iter().cycle().take(ids.len() * 4) {
                let start = std::time::Instant::now();
                r.select_project(id, cx);
                assert_eq!(r.active_project, Some(id));
                samples.push(start.elapsed().as_micros());
            }
            samples.sort_unstable();
            let n = samples.len();
            println!(
                "{}",
                serde_json::json!({"project_handlers_us": {
                    "count": n, "median": samples[n/2], "p95": samples[n*95/100],
                    "p99": samples[n*99/100], "max": samples[n-1]
                }})
            );
        }
        r.prioritize_git();
    });
}
pub fn close(root: &Entity<Root>, cx: &mut App) {
    root.update(cx, |r, cx| {
        let ids: Vec<_> = r.desk.projects().map(|p| p.id).collect();
        r.watchers.clear();
        for id in ids {
            r.desk.remove_project(id);
        }
        r.poll_git(cx);
    });
}
pub fn snapshot(root: &Entity<Root>, cx: &App) -> serde_json::Value {
    let r = root.read(cx);
    let ready = r.watchers.values().all(crate::watch::Watcher::is_ready)
        && r.status_workers
            .keys()
            .all(|id| r.git_status.get(id).is_some_and(Result::is_ok));
    serde_json::json!({
        "roots": r.status_workers.len(), "groups": r.worktrees.len(),
        "watchers": r.watchers.len(), "status_ok": ready,
        "paths": r.desk.projects().map(|p| p.path.clone()).collect::<Vec<PathBuf>>()
    })
}

pub fn cadence(root: &Entity<Root>, cx: &mut App) {
    root.update(cx, |r, _| r.prioritize_git());
    poll(root, cx);
}
