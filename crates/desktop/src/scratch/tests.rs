use super::*;
use std::{
    fs,
    os::unix::fs::{MetadataExt, symlink},
};

#[test]
fn scratch_store_numbers_names_and_refuses_stale_writers_even_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    assert!(Store::open(dir.path()).is_err());
    let mut original = None;
    for expected in ["scratch.json", "scratch_1.json", "scratch_2.json"] {
        let (id, snapshot) = db.create("json", b"1", false).unwrap();
        assert_eq!(db.catalog.items[&id].name, expected);
        original.get_or_insert((id, snapshot));
    }
    let (id, old) = original.unwrap();
    let (saved, sync) = db.save(id, &old, b"2\r\n").unwrap();
    sync.unwrap();
    assert!(db.save(id, &old, b"3").is_err());
    assert!(db.delete(id, Some(&old)).is_err());
    drop(db);
    let mut db = Store::open(dir.path()).unwrap();
    assert_eq!(db.read(id).unwrap().bytes.as_ref(), b"2\r\n");
    let home = dir.path().join("scratches");
    assert_eq!(home.metadata().unwrap().mode() & 0o077, 0);
    for file in fs::read_dir(home).unwrap() {
        assert_eq!(file.unwrap().metadata().unwrap().mode() & 0o077, 0);
    }
    db.delete(id, Some(&saved)).unwrap();
    assert!(db.read(id).is_err());
    let (note, empty) = db.create("text", b"", true).unwrap();
    assert!(db.delete(note, Some(&empty)).is_err());
    assert_eq!(db.create("text", b"", true).unwrap().0, note);
}

#[test]
fn scratch_global_names_cannot_prevent_quick_note_creation() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let (id, _) = db.create("text", b"separate", false).unwrap();
    db.update(|catalog| {
        catalog.items.get_mut(&id).unwrap().name = "Quick Note".into();
        Ok(())
    })
    .unwrap();
    let (note, _) = db.create("text", b"permanent", true).unwrap();
    assert_eq!(note, NOTE);
    assert_eq!(db.read(id).unwrap().bytes.as_ref(), b"separate");
    db.create("sql", b"select 1", false).unwrap();
    assert_eq!(
        db.create("text", b"", true).unwrap().1.bytes.as_ref(),
        b"permanent"
    );
    assert_eq!(db.catalog.recent.first(), Some(&NOTE));
}

#[test]
fn scratch_rechecks_enclosing_repository_and_never_follows_a_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Store::open(dir.path()).unwrap();
    let (id, base) = db.create("text", b"keep", false).unwrap();
    let path = dir.path().join("scratches").join(id.to_string());
    let original = dir.path().join("original");
    fs::rename(&path, &original).unwrap();
    symlink(&original, &path).unwrap();
    assert!(db.read(id).is_err());
    assert!(db.save(id, &base, b"lost").is_err());
    fs::rename(&original, &path).unwrap();
    git(dir.path(), &["init", "-q"]);
    assert!(db.read(id).is_err());
    assert!(db.save(id, &base, b"lost").is_err());
    assert!(db.delete(id, Some(&base)).is_err());
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

fn git(root: &std::path::Path, args: &[&str]) {
    assert!(
        std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn scratch_repository_scope_joins_worktrees_but_not_another_clone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    git(root, &["init", "-q", "main"]);
    git(
        &root.join("main"),
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "fixture",
        ],
    );
    git(
        &root.join("main"),
        &["worktree", "add", "-q", "--detach", "../linked"],
    );
    git(root, &["clone", "-q", "main", "copy"]);
    let key = |name: &str| {
        Repository::of(&crate::repository_settings::resolve_repository(&root.join(name)).unwrap())
            .unwrap()
    };
    assert_eq!(key("main"), key("linked"));
    assert_ne!(key("copy"), key("main"));
}

#[test]
fn scratch_export_cannot_replace_escape_or_publish_through_a_link() {
    use crate::file_operations::{ExportRoot, export_scratch};
    let dest = tempfile::tempdir().unwrap();
    let root = dest.path();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("alias")).unwrap();
    assert!(ExportRoot::capture(&root.join("alias")).is_err());
    let pinned = ExportRoot::capture(root).unwrap();
    for path in [
        "../leak",
        "alias/leak",
        ".git/config",
        "/absolute",
        ".guild/state.json",
    ] {
        assert!(export_scratch(&pinned, path.as_ref(), b"test").is_err());
    }
    export_scratch(&pinned, "копия.txt".as_ref(), b"saved").unwrap();
    assert!(export_scratch(&pinned, "копия.txt".as_ref(), b"changed").is_err());
    assert_eq!(std::fs::read(root.join("копия.txt")).unwrap(), b"saved");
    assert!(!outside.path().join("leak").exists());
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn scratch_json_reflows_only_insignificant_whitespace() {
    use super::format::{Layout::*, json};
    let input = r#"{"x":9007199254740993,"x":-0.00e+20000,"q":["a  b\"\\ ",true,null,{},[]]}"#;
    let pretty = json(input, Pretty).unwrap();
    assert!(pretty.contains("\n  \"x\": 9007199254740993,"));
    assert_eq!(json(&pretty, Compact).unwrap(), input);
    for bad in ["{\n// comment\n}", "[1,]", "[+3]", "1 2", r#""\q""#, " "] {
        assert!(json(bad, Compact).is_err(), "{bad}");
    }
    assert_eq!(json("{\n ?}", Pretty).unwrap_err().0, 2);
}
#[test]
fn scratch_sql_reflows_only_complete_select_clauses() {
    use super::format::sql;
    assert_eq!(
        sql("select a, b from t where a = 'from x'").unwrap(),
        "select a, b\nfrom t\nwhere a = 'from x'"
    );
    let q = "SELECT /*+ hint */ \"from\", 'a b' FROM t -- where\nWHERE id = $1 order by id";
    assert_eq!(
        sql(q).unwrap(),
        "SELECT /*+ hint */ \"from\", 'a b'\nFROM t -- where\nWHERE id = $1\norder by id"
    );
    for bad in [
        "delete from t",
        "select (",
        "select $$from t$$ from a",
        "select x from t; drop table x",
        "select 'incomplete",
    ] {
        assert!(sql(bad).is_err(), "{bad}");
    }
}
