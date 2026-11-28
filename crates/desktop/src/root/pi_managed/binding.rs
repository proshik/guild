//! The private request/reply door for one window-owned Pi child.

use super::{AcceptedIdentity, BindingAuthority, ManagedPi};
use guild_session::{SessionId, history::pi::managed::ObservedBinding};
use serde::Deserialize;
use std::io::{self, BufRead, BufReader, Read as _, Write};
use std::os::fd::AsRawFd as _;
use std::os::unix::{
    fs::PermissionsExt as _,
    net::{UnixListener, UnixStream},
};
use std::path::{Path, PathBuf};
use std::sync::Weak;
use std::time::Duration;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(2);
const MAX_REPORT: u64 = 16 * 1024;

pub(super) struct BindingEndpoint {
    _directory: tempfile::TempDir,
    socket: PathBuf,
    listener: UnixListener,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    event: Event,
    generation: u64,
    id: Uuid,
    file: PathBuf,
    cwd: PathBuf,
    leaf: String,
    receipt: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Event {
    Bind,
    Checkpoint,
}

impl BindingEndpoint {
    pub(super) fn new() -> io::Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("gld-pi-bind-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        let socket = directory.path().join("b");
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            _directory: directory,
            socket,
            listener,
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.socket
    }

    pub(super) fn serve(
        self,
        managed: ManagedPi,
        session: SessionId,
        runtime: Uuid,
        pid: u32,
        owner: Weak<BindingAuthority>,
        stop: UnixStream,
    ) {
        while owner.strong_count() != 0 {
            match next_connection(&self.listener, &stop) {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::warn!(%error, %session, "Pi binding socket stopped");
                    break;
                }
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    if let Err(error) = handle(&mut stream, &managed, session, runtime, pid, &owner)
                    {
                        tracing::warn!(%error, %session, "Pi binding request refused");
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => {
                    tracing::warn!(%error, %session, "Pi binding socket stopped");
                    break;
                }
            }
        }
    }
}

fn next_connection(listener: &UnixListener, stop: &UnixStream) -> io::Result<bool> {
    let mut fds = [
        libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: stop.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        // SAFETY: both descriptors outlive the call and poll writes only these two entries.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } >= 0 {
            return Ok(fds[1].revents == 0 && fds[0].revents & libc::POLLIN != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn handle(
    stream: &mut UnixStream,
    managed: &ManagedPi,
    session: SessionId,
    runtime: Uuid,
    pid: u32,
    owner: &Weak<BindingAuthority>,
) -> Result<(), String> {
    if crate::system::pi_runtime::peer_pid(stream)? != pid {
        return Err("The request came from outside the owned Pi process.".into());
    }
    stream
        .set_nonblocking(false)
        .map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(WAIT))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(WAIT))
        .map_err(|error| error.to_string())?;
    let mut report = Vec::new();
    BufReader::new(&mut *stream)
        .take(MAX_REPORT + 1)
        .read_until(b'\n', &mut report)
        .map_err(|error| error.to_string())?;
    if report.len() as u64 > MAX_REPORT
        || report.last() != Some(&b'\n')
        || owner.strong_count() == 0
    {
        return Err("Incomplete Pi binding request or retired terminal.".into());
    }
    let request: Request = serde_json::from_slice(&report).map_err(|error| error.to_string())?;
    let file_identity = managed.accept(
        session,
        pid,
        matches!(request.event, Event::Bind),
        &ObservedBinding {
            runtime,
            generation: request.generation,
            id: request.id,
            path: &request.file,
            cwd: &request.cwd,
            leaf: &request.leaf,
        },
        request.receipt,
    )?;
    let owner = owner
        .upgrade()
        .ok_or("The Pi terminal retired before acknowledgment.")?;
    let mut accepted = owner
        .accepted
        .lock()
        .map_err(|_| "The Pi binding witness is unavailable.")?;
    if matches!(request.event, Event::Bind) {
        *accepted = Some(AcceptedIdentity {
            pid,
            generation: request.generation,
            id: request.id,
            path: request.file,
            cwd: request.cwd,
            file_identity,
        });
    } else if let Some(accepted) = accepted.as_mut() {
        // The journal accepted a checkpoint only for this process's current
        // generation and file. Its first checkpoint gives Usage a file identity.
        accepted.file_identity = file_identity;
    }
    drop(accepted);
    writeln!(stream, "{}", request.receipt).map_err(|error| error.to_string())
}
