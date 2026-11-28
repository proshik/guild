//! The private request/reply door for one window-owned Pi child.

use super::ManagedPi;
use guild_session::{SessionId, history::pi::managed::ObservedBinding};
use serde::Deserialize;
use std::io::{self, BufRead, BufReader, Read as _, Write};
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
        owner: Weak<()>,
    ) {
        while owner.strong_count() != 0 {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    if let Err(error) = handle(&mut stream, &managed, session, runtime, pid, &owner)
                    {
                        tracing::warn!(%error, %session, "Pi binding request refused");
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(error) => {
                    tracing::warn!(%error, %session, "Pi binding socket stopped");
                    break;
                }
            }
        }
    }
}

fn handle(
    stream: &mut UnixStream,
    managed: &ManagedPi,
    session: SessionId,
    runtime: Uuid,
    pid: u32,
    owner: &Weak<()>,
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
    let receipt = managed.accept(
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
    if owner.strong_count() == 0 {
        return Err("The Pi terminal retired before acknowledgment.".into());
    }
    writeln!(stream, "{receipt}").map_err(|error| error.to_string())
}
