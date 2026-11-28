use guild_session::history::pi::managed::{ObservedBinding, PrivateStore, SavedBinding};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use uuid::Uuid;

struct Fixture {
    _sandbox: tempfile::TempDir,
    store: PrivateStore,
    source: SavedBinding,
    text: String,
    runtime: Uuid,
}

impl Fixture {
    fn new() -> Self {
        let sandbox = tempfile::tempdir().unwrap();
        let directory = sandbox.path().join("pi").into_boxed_path();
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let store = PrivateStore::open(&directory).unwrap();
        let source_dir = store.allocate().unwrap().reserve().unwrap();
        let cwd = sandbox.path().canonicalize().unwrap();
        let id = Uuid::new_v4();
        let head = serde_json::json!({"type":"session","version":3,"cwd":cwd,"id":id});
        let text = format!(
            "{head}\n{}",
            concat!(
                "{\"type\":\"message\",\"id\":\"first\",\"parentId\":null,\"message\":{\"role\":\"user\",\"content\":\"first turn\"}}\n",
                "{\"type\":\"message\",\"id\":\"other\",\"parentId\":\"first\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"second branch\"}]}}\n",
                "{ \"type\":\"custom\", \"id\":\"selected\",\"parentId\":\"first\",\"customType\":\"guild.managed-leaf-v1\",\"data\":{\"parent\":\"first\"} }\n"
            )
        );
        let path = source_dir.join("session.jsonl");
        fs::write(&path, &text).unwrap();
        let source = store
            .seal_checkpoint(
                &ObservedBinding {
                    runtime: Uuid::new_v4(),
                    generation: 3,
                    id,
                    path: &path,
                    cwd: &cwd,
                    leaf: "selected",
                },
                None,
            )
            .unwrap();
        Self {
            _sandbox: sandbox,
            store,
            source,
            text,
            runtime: Uuid::new_v4(),
        }
    }
}

#[test]
fn byte_exact_stage_and_first_binding_in_the_new_generation() {
    let f = Fixture::new();
    let candidate = f
        .store
        .stage(&f.source, f.runtime)
        .unwrap()
        .reserve()
        .unwrap();
    assert_eq!(candidate.source(), &f.source);
    let destination = candidate.destination();
    assert_ne!(destination.parent(), f.source.path.parent());
    assert_eq!(fs::read_to_string(&f.source.path).unwrap(), f.text);
    assert_eq!(fs::read_to_string(destination).unwrap(), f.text);
    assert_eq!(
        fs::metadata(destination.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(destination).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let serialized = serde_json::to_string(&candidate).unwrap();
    let candidate =
        serde_json::from_str::<guild_session::history::pi::managed::Transition>(&serialized)
            .unwrap();
    let mut observed = ObservedBinding {
        runtime: f.runtime,
        generation: 1,
        id: f.source.id,
        path: destination,
        cwd: &f.source.cwd,
        leaf: &f.source.leaf,
    };
    f.store.verify_binding(&candidate, &observed).unwrap();

    observed.generation = 2;
    assert!(f.store.verify_binding(&candidate, &observed).is_err());
    observed.generation = 1;
    observed.runtime = Uuid::new_v4();
    assert!(f.store.verify_binding(&candidate, &observed).is_err());
    observed.runtime = f.runtime;
    observed.id = Uuid::new_v4();
    assert!(f.store.verify_binding(&candidate, &observed).is_err());
    observed.id = f.source.id;
    observed.cwd = Path::new("/");
    assert!(f.store.verify_binding(&candidate, &observed).is_err());
}

#[test]
fn only_unreserved_stages_are_removed_on_drop() {
    let f = Fixture::new();
    let staged = f.store.stage(&f.source, f.runtime).unwrap();
    let ephemeral = staged.destination().to_owned();
    assert!(ephemeral.exists());
    drop(staged);
    assert!(!ephemeral.exists());

    let staged = f.store.stage(&f.source, f.runtime).unwrap();
    let persisted = staged.destination().to_owned();
    drop(staged.reserve().unwrap());
    assert!(persisted.exists());
}

#[test]
fn no_restore_from_unproven_or_corrupt_state() {
    let mut f = Fixture::new();
    f.source.leaf = "other".into();
    assert!(f.store.stage(&f.source, f.runtime).is_err());
    f.source.leaf = "selected".into();

    for changed in [
        f.text.replace("\"version\":3", "\"version\":2"),
        f.text
            .replace("\"parent\":\"first\"", "\"parent\":\"other\""),
        f.text
            .replace("\"parentId\":\"first\"", "\"parentId\":\"unknown\""),
        f.text.replace("\"id\":\"other\"", "\"id\":\"first\""),
        format!("{}{{\"id\":\"unfinished\"", f.text),
        f.text
            .replace(&f.source.id.to_string(), &Uuid::new_v4().to_string()),
    ] {
        fs::write(&f.source.path, changed).unwrap();
        assert!(f.store.stage(&f.source, f.runtime).is_err());
    }

    let outside = f.source.cwd.join("external.jsonl");
    fs::write(&outside, &f.text).unwrap();
    fs::remove_file(&f.source.path).unwrap();
    symlink(&outside, &f.source.path).unwrap();
    assert!(f.store.stage(&f.source, f.runtime).is_err());
    f.source.path = outside;
    assert!(f.store.stage(&f.source, f.runtime).is_err());
}

#[test]
fn files_changed_after_staging_cannot_publish_a_binding() {
    for (source, replacement) in [(true, false), (false, false), (false, true)] {
        let f = Fixture::new();
        let candidate = f
            .store
            .stage(&f.source, f.runtime)
            .unwrap()
            .reserve()
            .unwrap();
        let destination = candidate.destination();
        let changed = if source { &f.source.path } else { destination };
        if replacement {
            let new_inode = changed.with_extension("incoming");
            fs::write(&new_inode, &f.text).unwrap();
            fs::rename(new_inode, changed).unwrap();
        } else {
            let mut extra = f.text.clone();
            extra.push_str("{\"type\":\"custom\",\"id\":\"append\",\"parentId\":\"selected\"}\n");
            fs::write(changed, extra).unwrap();
        }
        let observed = ObservedBinding {
            runtime: f.runtime,
            generation: 1,
            id: f.source.id,
            path: destination,
            cwd: &f.source.cwd,
            leaf: &f.source.leaf,
        };
        assert!(f.store.verify_binding(&candidate, &observed).is_err());
    }
}

#[test]
fn restore_snapshot_size_is_bounded() {
    use guild_session::history::pi::managed::MAX_SNAPSHOT_BYTES;

    let f = Fixture::new();
    fs::OpenOptions::new()
        .write(true)
        .open(&f.source.path)
        .unwrap()
        .set_len(MAX_SNAPSHOT_BYTES + 1)
        .unwrap();
    assert!(f.store.stage(&f.source, f.runtime).is_err());
}

#[test]
fn a_matching_header_and_leaf_cannot_replace_the_checkpoint() {
    let f = Fixture::new();
    assert!(f.store.stage(&f.source, f.runtime).is_ok());
    let changed = f.text.replace("first turn", "other turn");
    assert_ne!(f.text, changed);
    fs::write(&f.source.path, changed).unwrap();
    assert!(f.store.stage(&f.source, f.runtime).is_err());
}

#[test]
fn replacing_the_inode_also_invalidates_identical_bytes() {
    let f = Fixture::new();
    let replacement = f.source.path.with_extension("incoming");
    fs::write(&replacement, &f.text).unwrap();
    fs::rename(replacement, &f.source.path).unwrap();
    assert!(f.store.stage(&f.source, f.runtime).is_err());
}

#[test]
fn a_subsequent_owned_checkpoint_admits_only_a_legitimate_append() {
    use std::io::Write;

    let f = Fixture::new();
    let observed = ObservedBinding {
        runtime: f.source.runtime,
        generation: f.source.generation,
        id: f.source.id,
        path: &f.source.path,
        cwd: &f.source.cwd,
        leaf: "append",
    };
    let line = "{\"type\":\"custom\",\"id\":\"append\",\"parentId\":\"selected\"}\n";
    fs::OpenOptions::new()
        .append(true)
        .open(&f.source.path)
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();

    assert!(f.store.stage(&f.source, f.runtime).is_err());
    let new = f.store.seal_checkpoint(&observed, Some(&f.source)).unwrap();
    let saved = f.store.stage(&new, f.runtime).unwrap();
    assert_eq!(
        fs::read_to_string(saved.destination()).unwrap(),
        format!("{}{line}", f.text)
    );

    let changed_prefix = f
        .text
        .replace("\"type\":\"message\"", "\"type\":\"altered\"");
    fs::write(&f.source.path, format!("{changed_prefix}{line}")).unwrap();
    assert!(f.store.seal_checkpoint(&observed, Some(&f.source)).is_err());
}

#[test]
fn checkpoint_checks_pi_message_payloads_but_keeps_tool_and_extension_messages() {
    use std::io::Write;

    for (payload, valid) in [
        ("", false),
        (r#","message":null"#, false),
        (r#","message":{"content":[]}"#, false),
        (r#","message":{"role":"assistant","content":{}}"#, false),
        (
            r#","message":{"role":"assistant","content":[{"type":"toolCall","name":"read","arguments":{"file":"doc.txt"}}]}"#,
            true,
        ),
        (
            r#","message":{"role":"toolResult","content":[{"type":"image","data":"AA==","mimeType":"image/png"}]}"#,
            true,
        ),
        (
            r#","message":{"role":"custom","content":"extension message"}"#,
            true,
        ),
        (
            r#","message":{"role":"extensionArbitrary","data":{"opaque":true}}"#,
            true,
        ),
    ] {
        let f = Fixture::new();
        let mut writer = fs::OpenOptions::new()
            .append(true)
            .open(&f.source.path)
            .unwrap();
        writeln!(
            writer,
            r#"{{"type":"message","id":"next","parentId":"selected"{payload}}}"#
        )
        .unwrap();
        let observed = ObservedBinding {
            runtime: f.source.runtime,
            generation: f.source.generation,
            id: f.source.id,
            path: &f.source.path,
            cwd: &f.source.cwd,
            leaf: "next",
        };
        let result = f.store.seal_checkpoint(&observed, Some(&f.source));
        assert_eq!(result.is_ok(), valid, "{payload}");
    }
}
