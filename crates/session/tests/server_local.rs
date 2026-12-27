use guild_session::server::{
    local::{LeaseError, Mode, StateDirectory},
    socket::SocketPath,
};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, symlink};
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Barrier, mpsc};
use std::time::Duration;
use uuid::Uuid;

#[test]
fn aliased_starts_have_one_writer_and_successor_reads_flushed_state() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("state");
    let alias = temp.path().join("alias");
    let state = StateDirectory::open(&path).unwrap();
    symlink(&path, &alias).unwrap();
    let alias = StateDirectory::open(&alias).unwrap();
    assert_eq!(state.path(), alias.path());

    let race = Arc::new(Barrier::new(2));
    let (winner, loser) = mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            race.wait();
            if let Ok(writer) = state.writer() {
                winner.send(true).unwrap();
                race.wait();
                writer.set_mode(Mode::ExperimentalServer).unwrap();
            } else {
                winner.send(false).unwrap();
                race.wait();
            }
        });
        race.wait();
        let writer = alias.writer();
        let first_won = loser.recv().unwrap();
        race.wait();
        assert_ne!(writer.is_ok(), first_won);
        if let Ok(writer) = writer {
            writer.set_mode(Mode::ExperimentalServer).unwrap();
        } else {
            assert!(matches!(writer, Err(LeaseError::Busy)));
        }
    });

    assert_eq!(
        alias.writer().unwrap().mode().unwrap(),
        Mode::ExperimentalServer
    );
}

#[test]
fn server_lifetime_round_trips_the_choice_without_changing_mode() {
    use guild_session::server::lifetime::{Choice, Unit};
    let temp = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(temp.path()).unwrap();
    let writer = state.writer().unwrap();
    assert_eq!(
        state
            .lifetime()
            .unwrap()
            .choice
            .duration()
            .unwrap()
            .as_secs(),
        60
    );
    for (choice, seconds) in [
        (Choice::Minute, Some(60)),
        (Choice::Hour, Some(3600)),
        (Choice::Day, Some(86400)),
        (Choice::Never, None),
        (Choice::custom("24", Unit::Hours).unwrap(), Some(86400)),
        (Choice::custom("2", Unit::Days).unwrap(), Some(172800)),
    ] {
        let record = writer.set_lifetime(choice).unwrap();
        assert_eq!(record.choice.duration().map(|d| d.as_secs()), seconds);
        assert_eq!(state.lifetime().unwrap(), record);
        assert_eq!(record.choice, choice);
    }
    for invalid in ["", "-1", "0", "1.5", "1e2", "+2", "18446744073709551615"] {
        assert!(Choice::custom(invalid, Unit::Minutes).is_none());
    }
    assert_eq!(writer.mode().unwrap(), Mode::Standalone);
    let path = temp.path().join("server-lifetime.json");
    fs::write(&path, b"invalid").unwrap();
    assert!(state.lifetime().is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(writer.set_lifetime(Choice::Never).is_err());
}

#[test]
fn only_clean_runtime_retirement_allows_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(temp.path()).unwrap();
    let runtime = state.runtime().unwrap();
    assert!(matches!(state.runtime(), Err(LeaseError::Busy)));
    assert!(state.writer().is_ok());
    runtime.retire().unwrap();

    let crashed = state.runtime().unwrap();
    drop(crashed);
    assert!(matches!(state.runtime(), Err(LeaseError::Unverified)));
    let writer = state.writer().unwrap();
    writer.set_mode(Mode::Standalone).unwrap();
    assert_eq!(writer.mode().unwrap(), Mode::Standalone);
}

#[test]
fn an_unclean_marker_only_clears_on_positive_proof_of_a_different_local_os_boot() {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(temp.path()).unwrap();
    drop(state.runtime().unwrap());
    let marker = temp.path().join(".terminal-runtime.lock");
    let previous = fs::read_to_string(&marker).unwrap();
    let fields = previous.split_whitespace().collect::<Vec<_>>();
    assert_eq!(fields[0], "v1");
    fs::write(&marker, format!("v1 {} {}\n", Uuid::new_v4(), fields[2])).unwrap();
    assert!(matches!(state.runtime(), Err(LeaseError::Unverified)));
    fs::write(&marker, format!("v1 {} {}\n", fields[1], Uuid::new_v4())).unwrap();
    state.runtime().unwrap().retire().unwrap();
}

#[test]
fn desktop_proof_is_bound_to_the_current_writer_and_the_kernel_peer_pid() {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(temp.path()).unwrap();
    let pid = std::process::id();
    let writer = state.writer().unwrap();
    let first = writer.generation();
    assert!(state.qualifies_desktop(pid, first).unwrap());
    assert!(
        !state
            .qualifies_desktop(pid.saturating_add(1), first)
            .unwrap()
    );
    assert!(!state.qualifies_desktop(pid, Uuid::new_v4()).unwrap());
    drop(writer);
    assert!(!state.qualifies_desktop(pid, first).unwrap());
    let writer = state.writer().unwrap();
    assert_ne!(writer.generation(), first);
    assert!(!state.qualifies_desktop(pid, first).unwrap());
}

#[test]
fn mode_does_not_rewrite_state_and_missing_is_not_equivalent_to_corrupt() {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDirectory::open(temp.path()).unwrap();
    let existing = temp.path().join("settings.json");
    fs::write(&existing, b"legacy settings").unwrap();
    let writer = state.writer().unwrap();
    assert_eq!(writer.mode().unwrap(), Mode::Standalone);
    writer.set_mode(Mode::ExperimentalServer).unwrap();
    assert_eq!(writer.mode().unwrap(), Mode::ExperimentalServer);
    assert_eq!(fs::read(&existing).unwrap(), b"legacy settings");

    fs::write(temp.path().join("experimental-server"), b"future-mode\n").unwrap();
    assert!(writer.mode().is_err());
}

#[test]
fn private_short_socket_connects_and_is_cleaned_only_by_its_owner() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let long_path = temp.path().join("state-".repeat(30));
    let state = StateDirectory::open(&long_path).unwrap();
    let endpoint = SocketPath::new(&state, temp.path()).unwrap();
    let misplaced = StateDirectory::open(&temp.path().join("other")).unwrap();
    let foreign = misplaced.runtime().unwrap();
    assert!(endpoint.listen(&foreign).is_err());
    foreign.retire().unwrap();

    let lease = state.runtime().unwrap();
    let listener = endpoint.listen(&lease).unwrap();
    assert_eq!(fs::metadata(endpoint.path()).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(endpoint.path().parent().unwrap())
            .unwrap()
            .mode()
            & 0o777,
        0o700
    );
    assert!(endpoint.listen(&lease).is_err());
    let mut client = endpoint.connect(Duration::from_secs(1)).unwrap();
    client.write_all(b"hello").unwrap();
    let mut peer = listener.accept().unwrap();
    assert_eq!(peer.pid, std::process::id());
    let mut value = [0; 5];
    peer.stream.read_exact(&mut value).unwrap();
    assert_eq!(&value, b"hello");
    drop(peer);
    drop(client);
    listener.close().unwrap();
    assert!(!endpoint.path().exists());
    lease.retire().unwrap();
}

#[test]
fn socket_never_replaces_a_symlink_or_an_unverified_listener() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let state = StateDirectory::open(&temp.path().join("state")).unwrap();
    let endpoint = SocketPath::new(&state, temp.path()).unwrap();
    let lease = state.runtime().unwrap();
    endpoint.listen(&lease).unwrap().close().unwrap();

    let elsewhere = temp.path().join("other.sock");
    let peer = UnixListener::bind(&elsewhere).unwrap();
    symlink(&elsewhere, endpoint.path()).unwrap();
    assert!(endpoint.listen(&lease).is_err());
    assert!(endpoint.connect(Duration::from_secs(1)).is_err());
    assert_eq!(fs::read_link(endpoint.path()).unwrap(), elsewhere);
    fs::remove_file(endpoint.path()).unwrap();
    let putative_owner = UnixListener::bind(endpoint.path()).unwrap();
    let inode = fs::symlink_metadata(endpoint.path()).unwrap().ino();
    assert!(endpoint.listen(&lease).is_err());
    assert_eq!(fs::symlink_metadata(endpoint.path()).unwrap().ino(), inode);
    drop((peer, putative_owner));
    lease.retire().unwrap();
}
