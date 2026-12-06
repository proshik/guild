use guild_session::server::wire::{read_frame, write_frame};
use guild_session::transport::{Interruptible, Workers, WriteGrant};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

#[test]
fn incomplete_rpc_frame_hits_one_deadline_while_peer_stays_open() {
    let workers = Workers::new(|| {}).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"Content-Length: 2\r\n\r\n{").unwrap();
    let io = Interruptible::new(stream, workers.stop.clone())
        .unwrap()
        .with_deadline(Arc::new(Mutex::new(Some(
            Instant::now() + Duration::from_millis(60),
        ))));
    let mut input = BufReader::new(io);

    assert_eq!(
        read_frame(&mut input).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    drop(peer);
}

#[test]
fn write_deadline_applies_after_sending_part_of_a_frame() {
    let workers = Workers::new(|| {}).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut output = Interruptible::new(stream, workers.stop.clone())
        .unwrap()
        .with_deadline(Arc::new(Mutex::new(Some(
            Instant::now() + Duration::from_millis(250),
        ))));

    assert_eq!(
        write_frame(&mut output, &vec![b'x'; 4 * 1024 * 1024])
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    let header = b"Content-Length: 4194304\r\n\r\n";
    let mut prefix = [0; 27];
    peer.read_exact(&mut prefix).unwrap();
    assert_eq!(&prefix, header);
}

#[test]
fn shutdown_wakes_rpc_reader_without_peer_eof() {
    let workers = Workers::new(|| {}).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.write_all(b"Content-Length: 2\r\n\r\n{").unwrap();
    let mut input = BufReader::new(Interruptible::new(stream, workers.stop.clone()).unwrap());
    let (partial, started) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        let reader = scope.spawn(move || {
            let length = guild_session::server::wire::read_length(&mut input).unwrap();
            assert_eq!(length, Some(2));
            let mut first = [0];
            input.read_exact(&mut first).unwrap();
            assert_eq!(first, *b"{");
            partial.send(()).unwrap();
            input.read_exact(&mut first).unwrap_err().kind()
        });
        started.recv().unwrap();
        workers.stop.store(true, Ordering::Release);
        assert_eq!(reader.join().unwrap(), io::ErrorKind::BrokenPipe);
        drop(peer);
    });
}

#[test]
fn revocation_cancels_an_in_flight_write_at_the_actual_descriptor() {
    let workers = Workers::new(|| {}).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let first = WriteGrant::new().unwrap();
    let next = WriteGrant::new().unwrap();
    let io = Interruptible::new(stream, workers.stop.clone())
        .unwrap()
        .with_deadline(Arc::new(Mutex::new(Some(
            Instant::now() + Duration::from_secs(4),
        ))));
    let total = 4 * 1024 * 1024;
    std::thread::scope(|scope| {
        let sender = scope.spawn(|| {
            let mut io = io;
            assert!(!io.write_granted(&vec![b'a'; total], &first).unwrap());
            assert!(!io.write_granted(b"stale", &first).unwrap());
            assert!(io.write_granted(b"next", &next).unwrap());
        });
        let mut start = [0];
        peer.read_exact(&mut start).unwrap();
        assert_eq!(start, *b"a");
        first.revoke();
        let mut rest = Vec::new();
        peer.read_to_end(&mut rest).unwrap();
        sender.join().unwrap();
        let prefix = rest.strip_suffix(b"next").unwrap();
        assert!(prefix.len() + 1 < total);
        assert!(prefix.iter().all(|&byte| byte == b'a'));
    });
}
