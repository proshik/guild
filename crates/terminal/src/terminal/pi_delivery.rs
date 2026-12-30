//! Bounded synchronous client for the launch-private Pi delivery socket.
//! Run on a worker. The caller reserves its receipt before calling submit.
use std::{
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use socket2::{Domain, SockAddr, Socket, Type};

const MAX_FRAME: usize = 8 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

pub use super::pi_status::{DeliveryBinding as Binding, DeliveryTarget as Target};
pub use guild_session::resume_handoff::PiDelivery as Outcome;
use guild_session::transport::{Interruptible, Stop, WriteGrant};

pub fn description(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Unavailable => "Pi live input is unavailable. Type directly in the Pi tab.",
        Outcome::Refused => {
            "Pi refused live input. Check the draft, modal or active turn in its tab."
        }
        Outcome::Handled => "A Pi extension handled the input without starting a turn.",
        Outcome::FailedBeforeAdmission => "Pi failed before admitting the input.",
        Outcome::Started => "Pi started the requested turn.",
        Outcome::Uncertain { .. } => {
            "Pi live delivery is uncertain. Check the Pi tab before sending again."
        }
    }
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request<'a> {
    Inspect {
        binding: &'a Binding,
    },
    Submit {
        binding: &'a Binding,
        leaf: Option<&'a str>,
        id: &'a str,
        text: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        expires: Option<u64>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Reply {
    Snapshot {
        binding: Binding,
        leaf: Option<String>,
    },
    Refused,
    Delivery {
        id: String,
        disposition: Disposition,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Disposition {
    Admitted,
    Started,
    Refused,
    Handled,
    FailedBeforeAdmission,
    FailedAfterAdmission,
}

pub fn submit(socket: &Path, expected: &Binding, id: &str, text: &str) -> Outcome {
    submit_bounded(
        socket,
        expected,
        id,
        text,
        None,
        Instant::now() + 2 * DEADLINE,
        None,
    )
}

pub fn submit_restored(
    target: &Target,
    leaf: Option<&str>,
    id: &str,
    text: &str,
    deadline: Instant,
) -> Outcome {
    submit_bounded(
        &target.socket,
        &target.binding,
        id,
        text,
        Some(leaf),
        deadline,
        None,
    )
}

pub struct Guard<'a> {
    pub grant: &'a WriteGrant,
    pub pid: u32,
    pub current: &'a dyn Fn() -> bool,
}

pub fn submit_qualified(
    target: &Target,
    id: &str,
    text: &str,
    restored_leaf: Option<Option<&str>>,
    deadline: Instant,
    guard: Guard<'_>,
) -> Outcome {
    submit_bounded(
        &target.socket,
        &target.binding,
        id,
        text,
        restored_leaf,
        deadline,
        Some(guard),
    )
}

fn submit_bounded(
    socket: &Path,
    expected: &Binding,
    id: &str,
    text: &str,
    restored_leaf: Option<Option<&str>>,
    deadline: Instant,
    guard: Option<Guard<'_>>,
) -> Outcome {
    if id.is_empty()
        || id.len() > 128
        || text.len() > guild_session::resume_handoff::MAX_PROMPT_BYTES
        || text.contains('\0')
        || text.trim().is_empty()
    {
        return Outcome::Refused;
    }
    let connect = || {
        let link = connect_until(socket, deadline)?;
        if let Some(guard) = &guard
            && (!guard.grant.is_active()
                || guild_session::server::socket::qualify_peer(link.get_ref())? != guard.pid)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(link)
    };
    let cancelled = || {
        guard
            .as_ref()
            .is_some_and(|guard| !guard.grant.is_active() || !(guard.current)())
    };
    if cancelled() {
        return Outcome::Refused;
    }
    let inspect = Request::Inspect { binding: expected };
    let reply = connect().and_then(|mut link| {
        send(&mut link, &inspect)?;
        read_until(
            &mut link,
            deadline.min(Instant::now() + DEADLINE),
            &cancelled,
        )
    });
    if cancelled() {
        return Outcome::Refused;
    }
    let leaf = match reply {
        Ok(Reply::Snapshot { binding, leaf }) if binding == *expected => leaf,
        Ok(Reply::Refused | Reply::Snapshot { .. }) => return Outcome::Refused,
        _ => return Outcome::Unavailable,
    };
    if restored_leaf.is_some_and(|expected| leaf.as_deref() != expected) {
        return Outcome::Refused;
    }
    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
        return Outcome::Unavailable;
    };
    let expires = SystemTime::now()
        .checked_add(remaining)
        .and_then(|end| end.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64);
    let request = Request::Submit {
        binding: expected,
        leaf: leaf.as_deref(),
        id,
        text,
        expires,
    };
    let Ok(mut link) = connect() else {
        return Outcome::Unavailable;
    };
    if Instant::now() >= deadline {
        return Outcome::Unavailable;
    }
    if let Some(guard) = guard {
        let sent = send_guarded(&mut link, &request, deadline, guard);
        if let Err(outcome) = sent {
            return outcome;
        }
    } else if send(&mut link, &request).is_err() {
        return Outcome::Uncertain { admitted: false };
    }
    let until = deadline.min(Instant::now() + DEADLINE);
    let mut admitted = false;
    while let Ok(Reply::Delivery {
        id: reply_id,
        disposition,
    }) = read(&mut link, until)
    {
        if reply_id != id {
            break;
        }
        match (admitted, disposition) {
            (false, Disposition::Admitted) => admitted = true,
            (false, Disposition::Refused) => return Outcome::Refused,
            (false, Disposition::Handled) => return Outcome::Handled,
            (false, Disposition::FailedBeforeAdmission) => return Outcome::FailedBeforeAdmission,
            (true, Disposition::Started) => return Outcome::Started,
            _ => break,
        }
    }
    Outcome::Uncertain { admitted }
}

fn connect_until(path: &Path, deadline: Instant) -> io::Result<BufReader<UnixStream>> {
    let timeout = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .map(|duration| duration.min(DEADLINE))
            .ok_or(io::ErrorKind::TimedOut)
    };
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    socket.connect_timeout(&SockAddr::unix(path)?, timeout()?)?;
    let stream = UnixStream::from(OwnedFd::from(socket));
    stream.set_write_timeout(Some(timeout()?))?;
    Ok(BufReader::new(stream))
}

fn send_guarded(
    link: &mut BufReader<UnixStream>,
    request: &Request<'_>,
    until: Instant,
    guard: Guard<'_>,
) -> Result<(), Outcome> {
    let unavailable = |_| Outcome::Unavailable;
    let mut frame = serde_json::to_vec(request).map_err(|_| Outcome::Refused)?;
    frame.push(b'\n');
    let stop = Stop::new().map_err(unavailable)?;
    let deadline = std::sync::Arc::new(std::sync::Mutex::new(Some(until)));
    let stream = link.get_ref();
    let mut writer = Interruptible::new(stream.try_clone().map_err(unavailable)?, stop)
        .map_err(unavailable)?
        .with_deadline(deadline);
    let mut started = false;
    let wrote = writer.write_granted_checked(
        &frame,
        guard.grant,
        |_| (guard.current)(),
        || started = true,
    );
    match wrote {
        Ok(true) => stream
            .shutdown(Shutdown::Write)
            .map_err(|_| Outcome::Uncertain { admitted: false }),
        _ if started => Err(Outcome::Uncertain { admitted: false }),
        _ => Err(Outcome::Refused),
    }
}

fn send(link: &mut BufReader<UnixStream>, request: &Request<'_>) -> io::Result<()> {
    let frame = serde_json::to_vec(request)?;
    let mut stream = link.get_ref();
    stream.write_all(&frame)?;
    stream.write_all(b"\n")?;
    stream.shutdown(Shutdown::Write)?;
    stream.set_nonblocking(true)
}

fn read(link: &mut BufReader<UnixStream>, until: Instant) -> io::Result<Reply> {
    read_until(link, until, &|| false)
}

fn read_until(
    link: &mut BufReader<UnixStream>,
    until: Instant,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<Reply> {
    let mut frame = Vec::new();
    loop {
        if cancelled() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if Instant::now() >= until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let bytes = match link.fill_buf() {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let slice = until.min(Instant::now() + Duration::from_millis(20));
                if let Err(error) = wait_readable(link.get_ref(), slice)
                    && error.kind() != io::ErrorKind::TimedOut
                {
                    return Err(error);
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        if bytes.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let end = bytes.iter().position(|byte| *byte == b'\n');
        let count = end.map_or(bytes.len(), |at| at + 1);
        if frame.len() + count > MAX_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        frame.extend_from_slice(&bytes[..count]);
        link.consume(count);
        if end.is_some() {
            return Ok(serde_json::from_slice(&frame)?);
        }
    }
}

// macOS can reject SO_RCVTIMEO after a peer replies and closes. Poll the
// nonblocking socket with the request's deadline so buffered replies survive.
fn wait_readable(stream: &UnixStream, until: Instant) -> io::Result<()> {
    let remaining = until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let millis = (remaining.as_millis() + 1).min(i32::MAX as u128) as i32;
    let mut descriptor = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // The stream owns this FD and the pollfd lives for the entire call.
    match unsafe { libc::poll(&mut descriptor, 1, millis) } {
        0 => Err(io::ErrorKind::TimedOut.into()),
        n if n > 0 => Ok(()),
        _ => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, os::unix::net::UnixListener};

    fn serve(
        disposition: Option<&'static str>,
    ) -> (tempfile::TempDir, std::thread::JoinHandle<()>) {
        let dir = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(dir.path().join("r.sock")).unwrap();
        let worker = std::thread::spawn(move || {
            for op in ["inspect", "submit"] {
                let (stream, _) = listener.accept().unwrap();
                let mut input = String::new();
                (&stream).read_to_string(&mut input).unwrap();
                let request: serde_json::Value = serde_json::from_str(&input).unwrap();
                assert_eq!(request["op"], op);
                let mut writer = &stream;
                if op == "inspect" {
                    writeln!(
                        writer,
                        "{{\"op\":\"snapshot\",\"binding\":{},\"leaf\":\"entry\"}}",
                        request["binding"]
                    )
                    .unwrap();
                } else {
                    assert_eq!(request["leaf"], "entry");
                    assert_eq!(request["text"], "/prompt\n@file café");
                    if let Some(disposition) = disposition {
                        writeln!(
                            writer,
                            "{{\"op\":\"delivery\",\"id\":\"request\",\"disposition\":\"{disposition}\"}}"
                        )
                        .unwrap();
                    }
                }
            }
        });
        (dir, worker)
    }

    fn binding() -> Binding {
        Binding {
            runtime: "runtime".into(),
            generation: 7,
            session_id: "pi-conversation".into(),
            session_file: "/fixture/transcript.jsonl".into(),
        }
    }

    #[test]
    fn stopped_delivery_never_connects_after_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("r.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let target = Target {
            socket,
            binding: binding(),
            turn: 0,
        };
        assert_eq!(
            submit_restored(&target, Some("entry"), "request", "literal", Instant::now()),
            Outcome::Unavailable
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn a_closed_peer_after_receiving_text_is_uncertain_even_before_admission() {
        for (reply, expected) in [
            (None, Outcome::Uncertain { admitted: false }),
            (Some("admitted"), Outcome::Uncertain { admitted: true }),
            (Some("refused"), Outcome::Refused),
        ] {
            let (dir, worker) = serve(reply);
            let actual = submit(
                &dir.path().join("r.sock"),
                &binding(),
                "request",
                "/prompt\n@file café",
            );
            assert_eq!(actual, expected, "{reply:?}");
            worker.join().unwrap();
        }
    }
}
