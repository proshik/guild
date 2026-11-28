use guild_session::history::pi;
use serde_json::json;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

const ID: &str = "bfb6eeed-199b-45c6-8f42-dd58727e2570";

fn file_identity(file: &Path) -> (u64, u64) {
    let metadata = std::fs::metadata(file).unwrap();
    (metadata.dev(), metadata.ino())
}

#[test]
fn pi_usage_counts_both_branches_and_each_recording_source() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path();
    let file = cwd.join("usage.jsonl");
    let header = json!({"type":"session","version":3,"id":ID,"cwd":cwd});
    let usage = |n| json!({"input":n,"output":n,"cacheRead":n,"cacheWrite":n,"cost":{"total":n}});
    let entries = [
        json!({"type":"message","id":"a","parentId":null,"message":{"role":"assistant","usage":usage(1)}}),
        json!({"type":"message","id":"b","parentId":"a","message":{"role":"toolResult","usage":usage(2)}}),
        json!({"type":"compaction","id":"c","parentId":"b","usage":usage(4)}),
        json!({"type":"branch_summary","id":"d","parentId":"a","usage":usage(8)}),
        json!({"type":"usage","id":"e","parentId":"d","usage":usage(16)}),
        json!({"type":"message","id":"f","parentId":"e","message":{"role":"user","usage":usage(32)}}),
    ];
    let saved = entries
        .iter()
        .fold(format!("{header}\n"), |mut saved, entry| {
            saved.push_str(&format!("{entry}\n"));
            saved
        });
    std::fs::write(&file, &saved).unwrap();
    let identity = file_identity(&file);
    let total = pi::usage::Snapshot::read(&file, ID, cwd, identity)
        .unwrap()
        .totals()
        .unwrap();
    assert_eq!(
        (
            total.input,
            total.output,
            total.cache_read,
            total.cache_write
        ),
        (31, 31, 31, 31)
    );
    assert_eq!(total.cost_usd, Some(31.0));
    assert!(pi::usage::Snapshot::read(&file, "other", cwd, identity).is_err());
    let other_worktree = cwd.join("other-worktree");
    std::fs::create_dir(&other_worktree).unwrap();
    assert!(pi::usage::Snapshot::read(&file, ID, &other_worktree, identity).is_err());
    let snapshot = pi::usage::Snapshot::read(&file, ID, cwd, identity).unwrap();
    assert_eq!(snapshot.clone().refresh().unwrap().totals(), Some(total));
    std::fs::write(&file, format!("{saved}{{\"type\":")).unwrap();
    assert!(snapshot.refresh().is_err());
    std::fs::write(&file, format!("{saved}{}\n", entries[4])).unwrap();
    assert!(pi::usage::Snapshot::read(&file, ID, cwd, identity).is_err());
    std::fs::write(&file, &saved).unwrap();
    let snapshot = pi::usage::Snapshot::read(&file, ID, cwd, identity).unwrap();
    let replacement = cwd.join("replaced.jsonl");
    std::fs::write(&replacement, &saved).unwrap();
    std::fs::rename(replacement, &file).unwrap();
    assert!(snapshot.refresh().is_err());

    assert!(pi::usage::Snapshot::read(&file, ID, cwd, identity).is_err());

    let invalid =
        json!({"type":"message","id":"g","parentId":"f","message":{"role":7,"usage":usage(64)}});
    std::fs::write(&file, format!("{saved}{invalid}\n")).unwrap();
    assert!(pi::usage::Snapshot::read(&file, ID, cwd, file_identity(&file)).is_err());
}

#[test]
fn pi_usage_keeps_known_tokens_when_cost_is_missing_and_distinguishes_zero() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path();
    let file = cwd.join("usage.jsonl");
    let header = json!({"type":"session","version":3,"id":ID,"cwd":cwd});
    std::fs::write(&file, format!("{header}\n")).unwrap();
    let first = pi::usage::Snapshot::read(&file, ID, cwd, file_identity(&file)).unwrap();
    assert!(first.totals().is_none());
    let zero = json!({"type":"usage","id":"a","parentId":null,
        "usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"cost":{"total":0}}});
    std::fs::write(&file, format!("{header}\n{zero}\n")).unwrap();
    let snapshot = first.refresh().unwrap();
    let total = snapshot.totals().unwrap();
    assert_eq!((total.input, total.cost_usd), (0, Some(0.0)));
    let unknown = json!({"type":"usage","id":"b","parentId":"a",
        "usage":{"input":13,"output":7,"cacheRead":1,"cacheWrite":2,"cost":{}}});
    std::fs::write(&file, format!("{header}\n{zero}\n{unknown}\n")).unwrap();
    let total = snapshot.refresh().unwrap().totals().unwrap();
    assert_eq!(
        (
            total.input,
            total.output,
            total.cache_read,
            total.cache_write
        ),
        (13, 7, 1, 2)
    );
    assert_eq!(total.cost_usd, None);
}

#[test]
fn pi_reads_exact_saved_text_and_refuses_ambiguous_or_replaced_history() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path().join("work space ё");
    std::fs::create_dir(&cwd).unwrap();
    let file = scratch.path().join("conversation.jsonl");
    let header = json!({"type":"session","version":3,"id":ID,"cwd":cwd});
    let user = json!({"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"<literal>"}});
    let reply = json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":[{"type":"text","text":"exact"}]}});
    let saved = format!("{header}\n{user}\n{reply}\n");
    std::fs::write(&file, format!("{saved}{{\"type\":")).unwrap();
    assert_eq!(pi::read(&file, ID, &cwd).unwrap()[1].text, "exact");
    assert!(pi::read(&file, "bfb6", &cwd).is_err());
    assert!(pi::read(&file, ID, scratch.path()).is_err());

    let fork = json!({"type":"message","id":"c","parentId":"a","message":{"role":"user","content":"fork"}});
    std::fs::write(&file, format!("{saved}{fork}\n")).unwrap();
    assert!(
        pi::read(&file, ID, &cwd)
            .unwrap_err()
            .contains("Cannot prove the selected Pi branch")
    );
    std::fs::remove_file(&file).unwrap();
    assert!(pi::read(&file, ID, &cwd).is_err());
}

#[test]
fn pi_index_checks_the_header_even_when_cwd_buckets_collide() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path().join("repo space-я");
    let collision = scratch.path().join("repo space/я");
    for path in [&cwd, &collision] {
        std::fs::create_dir_all(path).unwrap();
    }
    let agent = scratch.path().join("agent");
    let name = std::fs::canonicalize(&cwd).unwrap().display().to_string();
    let bucket = agent
        .join("sessions")
        .join(format!("--{}--", name[1..].replace('/', "-")));
    std::fs::create_dir_all(&bucket).unwrap();
    let other_id = "6527c458-dd3c-4f82-b06d-7f29a6732541";
    let custom = scratch.path().join("custom store ю");
    std::fs::create_dir(&custom).unwrap();
    std::fs::write(
        agent.join("settings.json"),
        json!({"sessionDir":custom}).to_string(),
    )
    .unwrap();

    let write = |file: &std::path::Path, id, folder: &std::path::Path| {
        let header = json!({"type":"session","version":3,"id":id,"cwd":folder});
        std::fs::write(file, format!("{header}\n")).unwrap();
    };
    write(&bucket.join("first.jsonl"), ID, &cwd);
    write(&bucket.join("wrong.jsonl"), ID, &collision);
    let second = custom.join("second.jsonl");
    write(&second, other_id, &cwd);

    let rows = pi::recent(&agent, &cwd, &[], 50);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|row| row.id == ID));
    assert!(
        rows.iter()
            .any(|row| row.id == other_id && row.pi_file.as_ref() == Some(&second))
    );
    assert_eq!(pi::recent(&agent, &collision, &[], 50).len(), 1);
}

#[test]
fn pi_reads_and_indexes_an_exact_custom_id() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path();
    let file = cwd.join("custom.jsonl");
    let id = "Trace.v1_local-2";
    let header = json!({"type":"session","version":3,"id":id,"cwd":cwd});
    std::fs::write(&file, format!("{header}\n")).unwrap();
    std::fs::write(
        cwd.join("settings.json"),
        json!({"sessionDir":cwd}).to_string(),
    )
    .unwrap();
    assert!(pi::read(&file, id, cwd).unwrap().is_empty());
    assert!(
        pi::read(&file, "Trace.v1", cwd)
            .unwrap_err()
            .contains("different")
    );
    let rows = pi::recent(cwd, cwd, &[], 50);
    assert!(
        rows.iter()
            .any(|row| row.id == id && row.pi_file.as_ref() == Some(&file))
    );

    for invalid in ["", "-leading", "trailing.", "dir/name", "non-ascii-я"] {
        let header = json!({"type":"session","version":3,"id":invalid,"cwd":cwd});
        std::fs::write(&file, format!("{header}\n")).unwrap();
        assert!(pi::read(&file, invalid, cwd).is_err(), "{invalid}");
        assert!(pi::recent(cwd, cwd, &[], 50).is_empty(), "{invalid}");
    }
}

#[test]
fn pi_rejects_a_fifo_and_final_symlink_without_reading_them() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path();
    let file = cwd.join("regular.jsonl");
    let fifo = cwd.join("fifo.jsonl");
    let symlink = cwd.join("symlink.jsonl");
    let header = json!({"type":"session","version":3,"id":ID,"cwd":cwd});
    std::fs::write(&file, format!("{header}\n")).unwrap();
    std::os::unix::fs::symlink(&file, &symlink).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(pi::read(&file, ID, cwd).is_ok());
    assert!(
        pi::read(&symlink, ID, cwd)
            .unwrap_err()
            .contains("Cannot open")
    );

    let (send, receive) = std::sync::mpsc::channel();
    let cwd = cwd.to_path_buf();
    std::thread::spawn(move || send.send(pi::read(&fifo, ID, &cwd)).ok());
    let error = receive
        .recv_timeout(std::time::Duration::from_secs(3))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("not a regular file"), "{error}");
}

#[test]
fn pi_bound_only_rows_reject_replacement_but_discovered_rows_remain_eligible() {
    let scratch = tempfile::tempdir().unwrap();
    let cwd = scratch.path();
    let agent = cwd.join("agent");
    let private = cwd.join("wrapper store");
    std::fs::create_dir(&agent).unwrap();
    std::fs::create_dir(&private).unwrap();
    let file = private.join("bound.jsonl");
    let substituted = "6527c458-dd3c-4f82-b06d-7f29a6732541";
    let write = |id| {
        let header = json!({"type":"session","version":3,"id":id,"cwd":cwd});
        std::fs::write(&file, format!("{header}\n")).unwrap();
    };
    let bound = [(file.clone(), ID.to_owned())];
    write(ID);
    assert_eq!(pi::recent(&agent, cwd, &bound, 50)[0].id, ID);
    write(substituted);
    assert!(pi::recent(&agent, cwd, &bound, 50).is_empty());

    std::fs::write(
        agent.join("settings.json"),
        json!({"sessionDir":private}).to_string(),
    )
    .unwrap();
    let rows = pi::recent(&agent, cwd, &bound, 50);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, substituted);
}
