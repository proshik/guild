use guild_desktop::system::pi_runtime::{Coordinator, Intent, LaunchGate};
use guild_session::SessionId;
use guild_session::history::pi::managed::{ObservedBinding, PrivateStore};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;
use uuid::Uuid;

struct Fixture {
    dir: tempfile::TempDir,
    control: Coordinator,
    store: PrivateStore,
    session: SessionId,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("transcripts");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            control: Coordinator::open(&dir.path().join("control")).unwrap(),
            store: PrivateStore::open(&private).unwrap(),
            dir,
            session: SessionId::new(),
        }
    }

    fn intent(&self, gate: &LaunchGate) -> Intent {
        Intent {
            runtime: gate.runtime(),
            id: Uuid::new_v4(),
            directory: self.store.allocate().unwrap().reserve().unwrap(),
            cwd: self.dir.path().canonicalize().unwrap(),
            restore: None,
        }
    }
}

fn launch(
    gate: &LaunchGate,
    lease: &Path,
    sentinel: &Path,
    action: &str,
) -> (
    Box<dyn portable_pty::MasterPty + Send>,
    Box<dyn portable_pty::Child + Send + Sync>,
) {
    let pty = native_pty_system().openpty(PtySize::default()).unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_guild-desktop"));
    command.args(gate.wrapper_args(lease, Duration::from_secs(12)));
    command.args(["/bin/sh", "-c", action, "fixture"]);
    command.arg(sentinel);
    let child = pty.slave.spawn_command(command).unwrap();
    (pty.master, child)
}

#[test]
fn gui_process_grants_exact_holder_and_only_then_commits_binding() {
    let f = Fixture::new();
    let gate = LaunchGate::new(Uuid::new_v4()).unwrap();
    let intent = f.intent(&gate);
    let path = intent.directory.join("session.jsonl");
    let cwd = intent.cwd.clone();
    let id = intent.id;
    let sentinel = f.dir.path().join("ran");
    let mut claim = f.control.claim(f.session).unwrap();
    claim.reserve(None, intent).unwrap();
    let (_pty, mut child) = launch(
        &gate,
        &claim.lease_path(),
        &sentinel,
        "touch \"$1\"; exec /bin/sleep 15",
    );
    let pid = child.process_id().unwrap();
    let result = (|| {
        let waiter = gate.accept(Duration::from_secs(12))?;
        assert_eq!(waiter.pid(), pid);
        assert!(!sentinel.exists());
        assert!(f.control.claim(f.session).is_err());
        claim.grant(waiter, |peer| peer == pid)?;
        let observed = ObservedBinding {
            runtime: gate.runtime(),
            generation: 1,
            id,
            path: &path,
            cwd: &cwd,
            leaf: "",
        };
        assert!(claim.current().is_none());
        claim.bind_initial(&f.store, pid, &observed)?;
        assert_eq!(claim.current().unwrap().path, path);
        assert!(claim.resumable().is_none());
        assert!(claim.check_stopped(claim.current()).is_err());
        assert!(
            claim
                .reserve(claim.current().cloned().as_ref(), f.intent(&gate))
                .is_err()
        );
        Ok::<_, String>(())
    })();
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap();
    assert!(claim.reconcile_pending().unwrap().is_none());
}

#[test]
fn a_cancelled_socket_has_no_exec_and_its_reservation_can_be_reconciled() {
    let f = Fixture::new();
    let gate = LaunchGate::new(Uuid::new_v4()).unwrap();
    let sentinel = f.dir.path().join("ran");
    let mut claim = f.control.claim(f.session).unwrap();
    claim.reserve(None, f.intent(&gate)).unwrap();
    let (_pty, mut child) = launch(&gate, &claim.lease_path(), &sentinel, "touch \"$1\"");
    let waiter = gate.accept(Duration::from_secs(12)).unwrap();
    assert!(claim.reconcile_pending().is_err());
    drop(waiter);
    assert!(!child.wait().unwrap().success());
    assert!(!sentinel.exists());
    assert_eq!(claim.reconcile_pending().unwrap(), Some(gate.runtime()));
    assert!(claim.current().is_none());
}

#[test]
fn restored_binding_cannot_replace_the_previous_one_without_exact_evidence() {
    let f = Fixture::new();
    let sentinel = f.dir.path().join("ran");
    let start = LaunchGate::new(Uuid::new_v4()).unwrap();
    let mut claim = f.control.claim(f.session).unwrap();
    let fresh = f.intent(&start);
    let path = fresh.directory.join("session.jsonl");
    let id = fresh.id;
    let cwd = fresh.cwd.clone();
    claim.reserve(None, fresh).unwrap();
    let (_pty, mut child) = launch(&start, &claim.lease_path(), &sentinel, "exec /bin/sleep 15");
    let pid = child.process_id().unwrap();
    let result = (|| {
        claim.grant(start.accept(Duration::from_secs(12))?, |value| value == pid)?;
        let mut observed = ObservedBinding {
            runtime: start.runtime(),
            generation: 1,
            id,
            path: &path,
            cwd: &cwd,
            leaf: "",
        };
        claim.bind_initial(&f.store, pid, &observed)?;
        let head = serde_json::json!({"type":"session","version":3,"id":id,"cwd":cwd});
        fs::write(
            &path,
            format!("{head}\n{{\"type\":\"message\",\"id\":\"first\",\"parentId\":null,\"message\":{{\"role\":\"user\",\"content\":\"first turn\"}}}}\n"),
        )
        .unwrap();
        observed.leaf = "first";
        let prev = claim.current().unwrap().clone();
        claim.checkpoint(&prev, pid, &observed)?;
        Ok::<_, String>(())
    })();
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap();
    drop(claim);

    let mut claim = f.control.claim(f.session).unwrap();
    let previous = claim.resumable().unwrap().clone();
    claim.check_stopped(Some(&previous)).unwrap();
    let restore = LaunchGate::new(Uuid::new_v4()).unwrap();
    let transition = f
        .store
        .stage(&previous, restore.runtime())
        .unwrap()
        .reserve()
        .unwrap();
    let next = transition.destination().to_owned();
    claim
        .reserve(
            Some(&previous),
            Intent {
                runtime: restore.runtime(),
                id,
                directory: next.parent().unwrap().to_owned(),
                cwd: cwd.clone(),
                restore: Some(transition),
            },
        )
        .unwrap();
    let (_pty, mut child) = launch(
        &restore,
        &claim.lease_path(),
        &sentinel,
        "exec /bin/sleep 15",
    );
    let pid = child.process_id().unwrap();
    let result = (|| {
        claim.grant(restore.accept(Duration::from_secs(12))?, |value| {
            value == pid
        })?;
        // Compare fails before any current binding is replaced.
        let mut observed = ObservedBinding {
            runtime: restore.runtime(),
            generation: 2,
            id,
            path: &next,
            cwd: &cwd,
            leaf: "first",
        };
        assert!(claim.bind_initial(&f.store, pid, &observed).is_err());
        assert_eq!(claim.current(), Some(&previous));
        observed.generation = 1;
        claim.bind_initial(&f.store, pid, &observed)?;
        assert_eq!(claim.current().unwrap().path, next);
        Ok::<_, String>(())
    })();
    let _ = child.kill();
    child.wait().unwrap();
    result.unwrap();
    drop(claim);
    let final_claim = f.control.claim(f.session).unwrap();
    assert_eq!(final_claim.resumable().unwrap().path, next);
    assert!(final_claim.pending().is_none());
    assert_eq!(fs::read(path).unwrap(), fs::read(next).unwrap());
}

#[test]
fn invalid_journal_and_missing_lifetime_lock_cannot_admit_another_owner() {
    let f = Fixture::new();
    let start = LaunchGate::new(Uuid::new_v4()).unwrap();
    let mut claim = f.control.claim(f.session).unwrap();
    claim.reserve(None, f.intent(&start)).unwrap();
    let lease = claim.lease_path();
    let journal = lease.with_file_name("owner.json");
    drop(claim);
    fs::write(&journal, r#"{"version":1,"committed":null}"#).unwrap();
    assert!(f.control.claim(f.session).is_err());

    fs::write(&journal, r#"{"version":1,"committed":null,"pending":null}"#).unwrap();
    assert!(f.control.claim(f.session).is_ok());
    fs::remove_file(lease).unwrap();
    assert!(f.control.claim(f.session).is_err());
}

#[test]
fn missing_previously_created_journal_cannot_begin_a_fresh_owner() {
    let f = Fixture::new();
    let claim = f.control.claim(f.session).unwrap();
    let journal = claim.lease_path().with_file_name("owner.json");
    assert!(journal.is_file());
    drop(claim);
    fs::remove_file(journal).unwrap();
    assert!(f.control.claim(f.session).is_err());
}
