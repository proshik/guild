//! A private inherited socket, not a new role on the public listener. Only the
//! signed child gets the other end. A generation has one outstanding call.
use crate::{Owner, rpc};
#[cfg(test)]
mod tests;
use guild_session::update::{bundle, installation};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use uuid::Uuid;

const POLL: Duration = Duration::from_millis(200);
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct Menu {
    calls: mpsc::Receiver<Call>,
    draining: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
}

struct Call {
    request: Request,
    expires: Instant,
    answer: mpsc::SyncSender<Value>,
}

#[derive(Deserialize)]
struct Request {
    boot: Uuid,
    seq: u64,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Action {
    Work,
    Stop { revision: u64 },
    Open,
    Check { token: Uuid },
}

pub(super) struct Opening {
    token: Uuid,
    attachment: Option<Uuid>,
    expires: Instant,
    activated: bool,
}

impl Menu {
    pub fn start(state: &Path, boot: Uuid) -> Option<Self> {
        let server = std::env::current_exe().ok()?;
        let app = installation::enclosing_app(&server)?.canonicalize().ok()?;
        if !app.join("Contents/Resources/session-menu").is_file() {
            return None;
        }
        let state = state.to_owned();
        let (send, calls) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let draining = Arc::new(AtomicBool::new(false));
        let closing = draining.clone();
        let stop = cancelled.clone();
        let supervisor = thread::Builder::new()
            .name("guild-menu-owner".into())
            .spawn(move || {
                let mut delay = Duration::from_secs(1);
                while !closing.load(Ordering::Acquire) {
                    match supervise(&app, &state, boot, &send, &closing, &stop) {
                        Ok(true) => break,
                        Err(error) => eprintln!("Session menu unavailable: {error}"),
                        _ => {}
                    }
                    if closing.load(Ordering::Acquire) {
                        break;
                    }
                    thread::park_timeout(delay);
                    delay = (delay * 2).min(Duration::from_secs(30));
                }
            })
            .ok()?;
        Some(Self {
            calls,
            draining,
            cancelled,
            supervisor: Some(supervisor),
        })
    }

    // Keep the current item up during cleanup, but never launch another one.
    pub fn seal(&self) {
        self.draining.store(true, Ordering::Release);
    }

    pub fn poll(&self, owner: &mut Owner<'_>, peers: &[crate::Peer]) {
        if let Ok(call) = self.calls.try_recv()
            && Instant::now() < call.expires
        {
            let result = owner.menu_action(call.request);
            if owner.stopping.is_some() {
                self.seal();
                for peer in peers {
                    peer.revoke_input();
                }
            }
            let _ = call.answer.try_send(result);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        self.seal();
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.supervisor.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn supervise(
    app: &Path,
    state: &Path,
    boot: Uuid,
    send: &mpsc::SyncSender<Call>,
    closing: &AtomicBool,
    stop: &AtomicBool,
) -> io::Result<bool> {
    let server = bundle::verified_server(app, closing).map_err(io::Error::other)?;
    let menu = server.with_file_name("guild-menu");
    if menu.canonicalize()? != menu
        || !menu.symlink_metadata()?.is_file()
        || closing.load(Ordering::Acquire)
    {
        return Err(io::Error::other("unverified accessory"));
    }
    let (mut stream, child_end) = UnixStream::pair()?;
    stream.set_read_timeout(Some(POLL))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    let mut child = Command::new(menu)
        .arg(boot.to_string())
        .arg(state)
        .arg(std::process::id().to_string())
        .stdin(Stdio::from(OwnedFd::from(child_end)))
        .stdout(Stdio::null())
        .spawn()?;
    let result = exchange(&mut stream, send, stop);
    drop(stream);
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            result?;
            return Ok(status.code() == Some(77));
        }
        if Instant::now() >= until {
            let _ = child.kill();
            child.wait()?;
            return result.map(|_| false);
        }
        thread::park_timeout(Duration::from_millis(20));
    }
}

fn exchange(
    stream: &mut UnixStream,
    send: &mpsc::SyncSender<Call>,
    stop: &AtomicBool,
) -> io::Result<()> {
    let mut line = Vec::new();
    let mut seq = 0;
    let mut bytes = [0; 1024];
    while !stop.load(Ordering::Acquire) {
        let n = match stream.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        line.extend_from_slice(&bytes[..n]);
        if line.len() > 1024 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !line.ends_with(b"\n") {
            continue;
        }
        let request: Request = serde_json::from_slice(&line)?;
        line.clear();
        if request.seq <= seq {
            return Err(io::ErrorKind::InvalidData.into());
        }
        seq = request.seq;
        let (answer, response) = mpsc::sync_channel(1);
        let timeout = Duration::from_secs(2);
        send.try_send(Call {
            request,
            expires: Instant::now() + timeout,
            answer,
        })
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
        let result = response
            .recv_timeout(timeout)
            .map_err(|_| io::ErrorKind::TimedOut)?;
        let mut reply = serde_json::to_vec(&result)?;
        reply.push(b'\n');
        stream.write_all(&reply)?;
    }
    Ok(())
}

impl Owner<'_> {
    fn menu_action(&mut self, request: Request) -> Value {
        if request.boot != self.endpoint.boot || self.stopping.is_some() {
            return json!({"status":"gone"});
        }
        let now = Instant::now();
        match request.action {
            Action::Work => self.menu_work("work"),
            Action::Stop { revision } => {
                if self.menu_revision.take() != Some(revision) {
                    return self.menu_work("changed");
                }
                match self.begin_stop(Uuid::nil(), request.boot, revision) {
                    Ok(_) => json!({"status":"stopping"}),
                    Err((rpc::INVENTORY_CHANGED, _)) => self.menu_work("changed"),
                    Err(_) => json!({"status":"unavailable"}),
                }
            }
            Action::Open => {
                if self
                    .opening
                    .as_ref()
                    .is_some_and(|o| now < o.expires && !o.activated)
                {
                    return json!({"status":"busy"});
                }
                let token = Uuid::new_v4();
                let attachment = self.interactive.map(|a| a.id);
                self.opening = Some(Opening {
                    token,
                    attachment,
                    expires: now + OPEN_TIMEOUT,
                    activated: false,
                });
                json!({"status":if attachment.is_some(){"activate"}else{"launch"},"token":token})
            }
            Action::Check { token } => {
                let Some(open) = self
                    .opening
                    .as_ref()
                    .filter(|o| o.token == token && now < o.expires)
                else {
                    return json!({"status":"gone"});
                };
                json!({"status":if open.activated {"opened"} else {"pending"}})
            }
        }
    }

    fn menu_work(&mut self, status: &str) -> Value {
        self.menu_revision = None;
        match self.work() {
            Ok(cut) => {
                self.menu_revision = Some(cut.inventory_revision);
                json!({"status":status,"revision":cut.inventory_revision,"rows":cut.affected_work})
            }
            Err(_) => json!({"status":"unavailable"}),
        }
    }

    pub fn admit_open(
        &mut self,
        ticket: Option<Uuid>,
        attachment: Uuid,
    ) -> Result<(), crate::Failure> {
        if let Some(ticket) = ticket {
            let open = self
                .opening
                .as_mut()
                .filter(|o| {
                    o.token == ticket && o.attachment.is_none() && Instant::now() < o.expires
                })
                .ok_or((rpc::NOT_QUALIFIED, "Open Guild ticket unavailable"))?;
            open.attachment = Some(attachment);
        } else {
            self.opening = None;
        }
        Ok(())
    }

    pub fn activation(&mut self, attachment: Uuid, ack: Option<Uuid>) -> Value {
        let Some(open) = self
            .opening
            .as_mut()
            .filter(|o| o.attachment == Some(attachment) && Instant::now() < o.expires)
        else {
            return Value::Null;
        };
        if ack == Some(open.token) {
            open.activated = true;
        }
        if open.activated {
            Value::Null
        } else {
            json!({"token":open.token,"remaining_ms":open.expires.saturating_duration_since(Instant::now()).as_millis()})
        }
    }
}
