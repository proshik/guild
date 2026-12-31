use guild_session::{
    server::{
        handshake::{HELLO_BYTES, Limits},
        rpc::{Reply, Request, RequestId, encode_raw_success},
        socket::LocalPeer,
        wire::{read_length, write_frame},
    },
    transport::{Deadline, Interruptible, Stop, WriteGrant},
};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub(crate) const IO_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) struct Call {
    pub peer: Uuid,
    pub request: Incoming,
    pub expires: Instant,
    pub response: mpsc::SyncSender<Decision>,
}

pub(crate) type ScreenWork = Box<
    dyn FnOnce(&dyn Fn() -> bool) -> Result<Box<serde_json::value::RawValue>, crate::Failure>
        + Send,
>;

pub(crate) enum Incoming {
    Rpc(Request),
    LaunchChecked(Box<crate::PendingLaunch>, crate::LaunchProof),
    LaunchReady(crate::AwaitLaunch, Result<(), crate::Failure>),
    LiveChecked(
        Box<crate::Live>,
        Result<crate::StartupBoundary, crate::Failure>,
    ),
    TaskChecked(Box<crate::WrappedTask>, Option<crate::ForegroundReader>),
    Hook(crate::hooks::Hook),
    CodexStart(crate::hooks::CodexWitness),
    CodexEvent(
        crate::hooks::CodexWitness,
        serde_json::Value,
        guild_session::status::Signal,
    ),
    CodexPersisted(crate::hooks::CodexBinding),
}

pub(crate) enum Decision {
    Reply(Reply, bool),
    PrepareLaunch(Box<crate::PendingLaunch>),
    AwaitLaunch(crate::AwaitLaunch),
    PrepareInput(crate::InputPreparation),
    WaitReceipt(mpsc::Receiver<Reply>),
    DeliverPi(Box<dyn FnOnce() + Send>, mpsc::Receiver<Reply>),
    Screen(RequestId, ScreenWork),
    Hook(u16),
    PersistCodex(
        crate::hooks::CodexBinding,
        guild_session::server::local::StateDirectory,
    ),
}

pub(crate) type ConnectionProof = Arc<dyn Fn() -> bool + Send + Sync>;

pub(crate) struct Peer {
    pub id: Uuid,
    pub pid: u32,
    pub greeted: bool,
    pub delta_parts: bool,
    pub paste_parts: bool,
    pub terminal_proxy: bool,
    pub terminal_panel: bool,
    pub agent_runtime: bool,
    pub agent_launch_policy: bool,
    pub commands: bool,
    pub lifecycle: bool,
    pub stop: Arc<Stop>,
    attached: Arc<AtomicBool>,
    grants: Arc<Grants>,
    socket: std::os::unix::net::UnixStream,
    worker: Option<JoinHandle<()>>,
}

struct Grants(Mutex<Option<Vec<Weak<WriteGrant>>>>);

impl Grants {
    fn close(&self) {
        if let Some(grants) = self.0.lock().unwrap().take() {
            for grant in grants.into_iter().filter_map(|grant| grant.upgrade()) {
                grant.revoke();
            }
        }
    }
}

impl Peer {
    pub fn start(
        peer: LocalPeer,
        queue: mpsc::SyncSender<Call>,
        hook_only: bool,
        local_ide: bool,
    ) -> io::Result<Self> {
        let id = Uuid::new_v4();
        let stop = Stop::new()?;
        let read_deadline = deadline();
        let write_deadline = deadline();
        let mut input = BufReader::new(
            Interruptible::new(peer.stream.try_clone()?, stop.clone())?
                .with_deadline(read_deadline.clone()),
        );
        let mut output = Interruptible::new(peer.stream.try_clone()?, stop.clone())?
            .with_deadline(write_deadline.clone());
        let accepted_at = Instant::now();
        let grants = Arc::new(Grants(Mutex::new(Some(Vec::new()))));
        let worker_grants = Arc::clone(&grants);
        let worker_stop = stop.clone();
        let attached = Arc::new(AtomicBool::new(false));
        let worker_attached = attached.clone();
        let worker = thread::Builder::new()
            .name("guild-server-peer".into())
            .spawn(move || {
                let mut greeted = false;
                let mut commands = false;
                let _ = (|| -> io::Result<()> {
                    loop {
                        let handshake_by = (!worker_attached.load(Ordering::Acquire))
                            .then_some(accepted_at + IO_TIMEOUT);
                        *read_deadline.lock().unwrap() = handshake_by;
                        if input.fill_buf()?.is_empty() {
                            break;
                        }
                        let expires = (Instant::now() + IO_TIMEOUT)
                            .min(handshake_by.unwrap_or(Instant::now() + IO_TIMEOUT));
                        *read_deadline.lock().unwrap() = Some(expires);
                        if hook_only {
                            let status = hook_status(&mut input, &queue, id, expires);
                            *write_deadline.lock().unwrap() = Some(expires);
                            write!(output, "HTTP/1.1 {status} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", if status == 204 { "No Content" } else { "Refused" })?;
                            break;
                        }
                        let Some(length) = read_length(&mut input)? else {
                            break;
                        };
                        // One frame per peer can be live; the owner reserves a peer slot before starting us.
                        let limit = if greeted {
                            Limits::V1.request_bytes
                        } else {
                            HELLO_BYTES
                        };
                        if length > limit && !(greeted && (local_ide || commands)) {
                            break;
                        }
                        let mut body = vec![0; length];
                        input.read_exact(&mut body)?;
                        let (body, close) = match serde_json::from_slice::<Request>(&body) {
                            Ok(request) if sane_request(&request) => {
                                if length > limit && !local_ide && !matches!(
                                    request.method.as_str(), "command.execute" | "command.receipt" | "desktop.settle"
                                ) {
                                    break;
                                }
                                if !greeted {
                                    commands = request.params["capabilities"].as_array()
                                        .is_some_and(|caps| caps.iter().any(|cap| cap == "command.v1"));
                                }
                                let Some(decision) = dispatch(&queue, id, Incoming::Rpc(request), expires) else {
                                    break;
                                };
                                match decision {
                                    Decision::Hook(_) | Decision::PersistCodex(..) | Decision::AwaitLaunch(_) => break,
                                    Decision::Reply(reply, close) => {
                                        (serde_json::to_vec(&reply)?, close)
                                    }
                                    Decision::PrepareLaunch(launch) => {
                                        let disconnected = || worker_stop.load(Ordering::Acquire) || !Self::socket_open(output.get_ref());
                                        let inspected = launch.inspect(expires - Duration::from_millis(100), disconnected);
                                        if worker_stop.load(Ordering::Acquire) || Instant::now() >= expires {
                                            break;
                                        }
                                        let Some(decision) = dispatch(&queue, id, Incoming::LaunchChecked(launch, inspected), expires) else {
                                            break;
                                        };
                                        let decision = if let Decision::AwaitLaunch(launch) = decision {
                                            let ready = launch.ready(expires - Duration::from_millis(100), disconnected);
                                            let Some(decision) = dispatch(&queue, id, Incoming::LaunchReady(launch, ready), expires) else {
                                                break;
                                            };
                                            decision
                                        } else {
                                            decision
                                        };
                                        let Decision::Reply(reply, close) = decision else { break };
                                        (serde_json::to_vec(&reply)?, close)
                                    }
                                    Decision::PrepareInput(work) => {
                                        let checked = work.inspect(expires - Duration::from_millis(100));
                                        if worker_stop.load(Ordering::Acquire) || Instant::now() >= expires {
                                            break;
                                        }
                                        match dispatch(&queue, id, checked, expires) {
                                            Some(Decision::Reply(reply, close)) => (serde_json::to_vec(&reply)?, close),
                                            Some(Decision::WaitReceipt(wait)) => {
                                                let Ok(reply) = wait.recv_timeout(expires.saturating_duration_since(Instant::now())) else { break };
                                                (serde_json::to_vec(&reply)?, false)
                                            }
                                            _ => break,
                                        }
                                    }
                                    Decision::DeliverPi(deliver, wait) => {
                                        deliver();
                                        let Ok(reply) = wait.recv_timeout(expires.saturating_duration_since(Instant::now())) else { break };
                                        (serde_json::to_vec(&reply)?, false)
                                    }
                                    Decision::WaitReceipt(wait) => {
                                        let Ok(reply) = wait.recv_timeout(expires.saturating_duration_since(Instant::now())) else { break };
                                        (serde_json::to_vec(&reply)?, false)
                                    }
                                    Decision::Screen(id, work) => {
                                        let cancelled = || {
                                            worker_stop.load(Ordering::Acquire)
                                                || Instant::now() >= expires
                                        };
                                        let result = work(&cancelled);
                                        if cancelled() {
                                            break;
                                        }
                                        let bytes = match result {
                                            Ok(payload) => encode_raw_success(id, &payload)?,
                                            Err((code, message)) => serde_json::to_vec(
                                                &Reply::error(Some(id), code, message),
                                            )?,
                                        };
                                        (bytes, false)
                                    }
                                }
                            }
                            invalid => {
                                let reply = match invalid {
                                    Err(error) if error.is_syntax() || error.is_eof() => {
                                        Reply::error(None, -32700, "invalid JSON")
                                    }
                                    _ => Reply::error(None, -32600, "invalid request"),
                                };
                                (serde_json::to_vec(&reply)?, true)
                            }
                        };
                        *write_deadline.lock().unwrap() = Some(Instant::now() + IO_TIMEOUT);
                        write_frame(&mut output, &body)?;
                        if close {
                            break;
                        }
                        greeted = true;
                    }
                    Ok(())
                })();
                worker_grants.close();
            })?;
        Ok(Self {
            id,
            pid: peer.pid,
            greeted: false,
            delta_parts: false,
            paste_parts: false,
            terminal_proxy: false,
            terminal_panel: false,
            agent_runtime: false,
            agent_launch_policy: false,
            commands: false,
            lifecycle: false,
            stop,
            attached,
            grants,
            socket: peer.stream,
            worker: Some(worker),
        })
    }

    pub fn mark_attached(&self) {
        self.attached.store(true, Ordering::Release);
    }

    // A worker waiting for the owner or the IDE cannot observe EOF itself. Only
    // ended() permits joining it; qualification must not drain its next frame.
    pub fn connected(&self) -> bool {
        !self.ended() && !self.stop.load(Ordering::Acquire) && Self::socket_open(&self.socket)
    }

    pub fn input_connection(&self) -> io::Result<ConnectionProof> {
        let socket = self.socket.try_clone()?;
        let stop = self.stop.clone();
        Ok(Arc::new(move || {
            !stop.load(Ordering::Acquire) && Self::socket_open(&socket)
        }))
    }

    fn socket_open(socket: &std::os::unix::net::UnixStream) -> bool {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        match unsafe { libc::poll(&mut fd, 1, 0) } {
            0 => true,
            1 if fd.revents == libc::POLLIN => {
                let mut byte = 0u8;
                unsafe {
                    libc::recv(
                        fd.fd,
                        (&raw mut byte).cast(),
                        1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    ) > 0
                }
            }
            _ => false,
        }
    }

    pub fn ended(&self) -> bool {
        self.worker.as_ref().unwrap().is_finished()
    }

    pub fn register_grant(&self, grant: &Arc<WriteGrant>) -> bool {
        let mut grants = self.grants.0.lock().unwrap();
        let Some(grants) = grants.as_mut() else {
            return false;
        };
        grants.retain(|grant| grant.upgrade().is_some_and(|grant| grant.is_active()));
        grants.push(Arc::downgrade(grant));
        true
    }

    pub fn revoke_input(&self) {
        self.grants.close();
    }

    pub fn cancel(&self) {
        self.revoke_input();
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.cancel();
        let _ = self.worker.take().unwrap().join();
    }
}

fn hook_status(
    input: &mut impl BufRead,
    queue: &mpsc::SyncSender<Call>,
    peer: Uuid,
    expires: Instant,
) -> u16 {
    let (hook, mut payload) = match crate::hooks::read(input) {
        Ok(hook) => hook,
        Err(status) => return status,
    };
    let request = if hook.codex_session.is_some() {
        let Some(witness) = hook.codex_witness() else {
            return 403;
        };
        if hook.hook_event_name.as_deref() == Some("SessionStart") {
            Incoming::CodexStart(witness)
        } else {
            let Some((_, signal)) =
                guild_session::harness::CodexHarness.status_from_payload(&payload)
            else {
                return 403;
            };
            if let Some(fields) = payload.as_object_mut() {
                fields.retain(|name, _| {
                    matches!(
                        name.as_str(),
                        "codex_session"
                            | "turn_id"
                            | "hook_event_name"
                            | "tool_name"
                            | "tool_input"
                            | "tool_use_id"
                            | "request_id"
                            | "requestID"
                            | "id"
                            | "is_interrupt"
                    )
                });
            }
            Incoming::CodexEvent(witness, payload, signal)
        }
    } else {
        Incoming::Hook(hook)
    };
    match dispatch(queue, peer, request, expires) {
        Some(Decision::Hook(status)) => status,
        Some(Decision::PersistCodex(binding, root)) => {
            if Instant::now() >= expires
                || root
                    .revalidate()
                    .and_then(|_| binding.persist(root.path()))
                    .is_err()
            {
                return 503;
            }
            match dispatch(queue, peer, Incoming::CodexPersisted(binding), expires) {
                Some(Decision::Hook(status)) => status,
                _ => 503,
            }
        }
        _ => 503,
    }
}

fn dispatch(
    queue: &mpsc::SyncSender<Call>,
    peer: Uuid,
    request: Incoming,
    expires: Instant,
) -> Option<Decision> {
    let (response, result) = mpsc::sync_channel(1);
    queue
        .try_send(Call {
            peer,
            request,
            expires,
            response,
        })
        .ok()?;
    result
        .recv_timeout(expires.saturating_duration_since(Instant::now()))
        .ok()
}

fn deadline() -> Deadline {
    Arc::new(Mutex::new(None))
}

fn sane_request(request: &Request) -> bool {
    request.method.len() <= 128
        && match &request.id {
            RequestId::Number(_) => true,
            RequestId::String(value) => value.len() <= 128,
        }
}
