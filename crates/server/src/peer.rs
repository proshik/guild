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
    io::{self, BufRead, BufReader, Read},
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
    pub request: Request,
    pub expires: Instant,
    pub response: mpsc::SyncSender<Decision>,
}

pub(crate) type ScreenWork = Box<
    dyn FnOnce(&dyn Fn() -> bool) -> Result<Box<serde_json::value::RawValue>, crate::Failure>
        + Send,
>;

pub(crate) enum Decision {
    Reply(Reply, bool),
    Screen(RequestId, ScreenWork),
}

pub(crate) struct Peer {
    pub id: Uuid,
    pub pid: u32,
    pub greeted: bool,
    pub delta_parts: bool,
    pub paste_parts: bool,
    pub terminal_proxy: bool,
    pub agent_runtime: bool,
    pub stop: Arc<Stop>,
    attached: Arc<AtomicBool>,
    grants: Arc<Grants>,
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
    pub fn start(peer: LocalPeer, queue: mpsc::SyncSender<Call>) -> io::Result<Self> {
        let id = Uuid::new_v4();
        let stop = Stop::new()?;
        let read_deadline = deadline();
        let write_deadline = deadline();
        let mut input = BufReader::new(
            Interruptible::new(peer.stream.try_clone()?, stop.clone())?
                .with_deadline(read_deadline.clone()),
        );
        let mut output =
            Interruptible::new(peer.stream, stop.clone())?.with_deadline(write_deadline.clone());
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
                        let Some(length) = read_length(&mut input)? else {
                            break;
                        };
                        // One frame per peer can be live; the owner reserves a peer slot before starting us.
                        let limit = if greeted {
                            Limits::V1.request_bytes
                        } else {
                            HELLO_BYTES
                        };
                        if length > limit {
                            break;
                        }
                        let mut body = vec![0; length];
                        input.read_exact(&mut body)?;
                        let (body, close) = match serde_json::from_slice::<Request>(&body) {
                            Ok(request) if sane_request(&request) => {
                                let (response, result) = mpsc::sync_channel(1);
                                if queue
                                    .try_send(Call {
                                        peer: id,
                                        request,
                                        expires,
                                        response,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                                let Ok(decision) = result.recv_timeout(
                                    expires.saturating_duration_since(Instant::now()),
                                ) else {
                                    break;
                                };
                                match decision {
                                    Decision::Reply(reply, close) => {
                                        (serde_json::to_vec(&reply)?, close)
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
            agent_runtime: false,
            stop,
            attached,
            grants,
            worker: Some(worker),
        })
    }

    pub fn mark_attached(&self) {
        self.attached.store(true, Ordering::Release);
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

    pub fn cancel(&self) {
        self.grants.close();
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.cancel();
        let _ = self.worker.take().unwrap().join();
    }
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
