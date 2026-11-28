use guild_session::history::pi;
use serde_json::json;

const ID: &str = "bfb6eeed-199b-45c6-8f42-dd58727e2570";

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
    assert!(pi::read(&file, ID, &cwd).unwrap_err().contains("branch"));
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
