//! Bounded synchronous client for the launch-private Pi delivery socket.
//! Run on a worker. The caller reserves its receipt before calling submit.
use std::{
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use socket2::{Domain, SockAddr, Socket, Type};

const MAX_FRAME: usize = 8 * 1024;
const DEADLINE: Duration = Duration::from_secs(4);

pub(crate) const EXTENSION: &str = include_str!("../../../../assets/hooks/pi-delivery.mjs");
pub(crate) const SOCKET: &str = "r.sock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Binding {
    pub runtime: String,
    pub generation: u64,
    pub session_id: String,
    pub session_file: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The peer was unavailable or sent malformed data before any prompt bytes
    /// were handed to the transport.
    Unavailable,
    Refused,
    Handled,
    FailedBeforeAdmission,
    Started,
    /// The reserved request might have run. No automatic replay is possible.
    Uncertain {
        admitted: bool,
    },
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

pub(crate) fn submit(socket: &Path, expected: &Binding, id: &str, text: &str) -> Outcome {
    if id.is_empty()
        || id.len() > 128
        || text.len() > guild_session::resume_handoff::MAX_PROMPT_BYTES
        || text.contains('\0')
        || text.trim().is_empty()
    {
        return Outcome::Refused;
    }
    let inspect = Request::Inspect { binding: expected };
    let reply = connect(socket).and_then(|mut link| {
        send(&mut link, &inspect)?;
        read(&mut link, Instant::now() + DEADLINE)
    });
    let leaf = match reply {
        Ok(Reply::Snapshot { binding, leaf }) if binding == *expected => leaf,
        Ok(Reply::Refused | Reply::Snapshot { .. }) => return Outcome::Refused,
        _ => return Outcome::Unavailable,
    };
    let request = Request::Submit {
        binding: expected,
        leaf: leaf.as_deref(),
        id,
        text,
    };
    let Ok(mut link) = connect(socket) else {
        return Outcome::Unavailable;
    };
    if send(&mut link, &request).is_err() {
        return Outcome::Uncertain { admitted: false };
    }
    let until = Instant::now() + DEADLINE;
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

fn connect(path: &Path) -> io::Result<BufReader<UnixStream>> {
    let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
    socket.connect_timeout(&SockAddr::unix(path)?, DEADLINE)?;
    let stream = UnixStream::from(OwnedFd::from(socket));
    stream.set_write_timeout(Some(DEADLINE))?;
    Ok(BufReader::new(stream))
}

fn send(link: &mut BufReader<UnixStream>, request: &Request<'_>) -> io::Result<()> {
    let frame = serde_json::to_vec(request)?;
    let mut stream = link.get_ref();
    stream.write_all(&frame)?;
    stream.write_all(b"\n")?;
    stream.shutdown(Shutdown::Write)
}

fn read(link: &mut BufReader<UnixStream>, until: Instant) -> io::Result<Reply> {
    let mut frame = Vec::new();
    loop {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        link.get_ref().set_read_timeout(Some(remaining))?;
        let bytes = link.fill_buf()?;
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
