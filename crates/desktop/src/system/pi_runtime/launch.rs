use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

use super::{file, lock, private_directory, private_temp, verify_named};

const MODE: &str = "--guild-pi-runtime-v1";
const GRANTED: u8 = 1;
const MAX_WAIT: Duration = Duration::from_secs(15);

/// A private one-shot listener for the wrapper this window is about to spawn.
pub struct LaunchGate {
    _directory: tempfile::TempDir,
    socket: PathBuf,
    listener: UnixListener,
    runtime: Uuid,
    token: Uuid,
    accepted: std::cell::Cell<bool>,
}

/// The gate peer waiting for the coordinator's durable grant. Dropping the
/// peer before granting makes the wrapper exit without executing Pi.
pub struct WaitingChild {
    stream: UnixStream,
    pub(super) runtime: Uuid,
    pub(super) pid: u32,
}

impl LaunchGate {
    /// Prepare a private, unadvertised Unix endpoint for the given launch.
    pub fn new(runtime: Uuid) -> Result<Self, String> {
        let directory = private_temp()?;
        let socket = directory.path().join("g");
        let listener = UnixListener::bind(&socket).map_err(|error| error.to_string())?;
        listener
            .set_nonblocking(true)
            .map_err(|error| error.to_string())?;
        Ok(Self {
            _directory: directory,
            socket,
            listener,
            runtime,
            token: Uuid::new_v4(),
            accepted: std::cell::Cell::new(false),
        })
    }

    /// Runtime identity shared by the reservation, the helper and Pi binding.
    pub fn runtime(&self) -> Uuid {
        self.runtime
    }

    /// Private helper argv, before the absolute command and its arguments.
    pub fn wrapper_args(&self, lease: &Path, timeout: Duration) -> Vec<OsString> {
        vec![
            MODE.into(),
            self.socket.clone().into_os_string(),
            lease.into(),
            self.runtime.to_string().into(),
            self.token.to_string().into(),
            std::process::id().to_string().into(),
            timeout.min(MAX_WAIT).as_millis().to_string().into(),
            "--".into(),
        ]
    }

    /// Wait on a worker thread for the single authenticated wrapper connection.
    pub fn accept(&self, timeout: Duration) -> Result<WaitingChild, String> {
        if self.accepted.replace(true) {
            return Err("The Pi launch gate has already been consumed.".into());
        }
        let deadline = Instant::now() + timeout.min(MAX_WAIT);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("Pi launch grant timed out.".into());
            }
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let pid = peer_pid(&stream)?;
                    stream
                        .set_nonblocking(false)
                        .map_err(|error| error.to_string())?;
                    stream
                        .set_read_timeout(Some(left))
                        .map_err(|error| error.to_string())?;
                    stream
                        .set_write_timeout(Some(left))
                        .map_err(|error| error.to_string())?;
                    let mut hello = [0; 32];
                    stream
                        .read_exact(&mut hello)
                        .map_err(|error| error.to_string())?;
                    if hello[..16] != *self.runtime.as_bytes()
                        || hello[16..] != *self.token.as_bytes()
                    {
                        return Err("Pi launch token does not match the waiting runtime.".into());
                    }
                    return Ok(WaitingChild {
                        stream,
                        runtime: self.runtime,
                        pid,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(left.min(Duration::from_millis(5)));
                }
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

impl WaitingChild {
    /// Kernel-reported PID for the window to check against its PTY owner.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub(super) fn grant(mut self) -> Result<(), String> {
        self.stream
            .write_all(&[GRANTED])
            .map_err(|error| error.to_string())
    }
}

/// Early desktop entry for private managed Pi launches. An accepted helper
/// execs Pi and does not initialize a Guild window.
pub fn entry(args: &[OsString]) -> Option<Result<(), String>> {
    (args.first().map(OsString::as_os_str) == Some(OsStr::new(MODE))).then(|| run(&args[1..]))
}

fn run(args: &[OsString]) -> Result<(), String> {
    let [
        socket,
        path,
        runtime,
        token,
        controller,
        timeout,
        divider,
        command,
        argv @ ..,
    ] = args
    else {
        return Err("Invalid Pi launch arguments.".into());
    };
    let command = Path::new(command);
    if divider != "--" || !command.is_absolute() {
        return Err("Pi launch requires an absolute executable.".into());
    }
    let runtime: Uuid = parse(runtime)?;
    let token: Uuid = parse(token)?;
    let controller: u32 = parse(controller)?;
    let timeout = Duration::from_millis(parse(timeout)?);
    if timeout.is_zero() || timeout > MAX_WAIT {
        return Err("Invalid Pi launch deadline.".into());
    }
    let path = Path::new(path);
    private_directory(
        path.parent().ok_or("Pi lease directory is missing.")?,
        false,
    )?;
    let lease = file(path, false)?;
    if !lock(&lease)? {
        return Err("Another runtime holds the Pi lease.".into());
    }
    verify_named(&lease, path)?;

    let mut socket = UnixStream::connect(socket).map_err(|error| error.to_string())?;
    if peer_pid(&socket)? != controller {
        return Err("Pi launch did not connect to its Guild controller.".into());
    }
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    let mut hello = [0; 32];
    hello[..16].copy_from_slice(runtime.as_bytes());
    hello[16..].copy_from_slice(token.as_bytes());
    socket
        .write_all(&hello)
        .map_err(|error| error.to_string())?;
    let mut response = [0];
    socket
        .read_exact(&mut response)
        .map_err(|error| format!("Pi launch grant was interrupted: {error}"))?;
    if response != [GRANTED] {
        return Err("Pi launch grant was refused.".into());
    }
    drop(socket);
    verify_named(&lease, path)?;

    let fd = lease.as_raw_fd();
    // SAFETY: this is the private process before Guild initializes, with one
    // owned descriptor kept alive until exec. Only it survives the exec.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, 0) } != 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    Err(std::process::Command::new(command)
        .args(argv)
        .exec()
        .to_string())
}

fn parse<T: std::str::FromStr>(value: &OsStr) -> Result<T, String> {
    value
        .to_str()
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| "Invalid Pi launch arguments.".into())
}

pub(crate) fn peer_pid(stream: &UnixStream) -> Result<u32, String> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of_val(&pid) as libc::socklen_t;
    // SAFETY: pid and len are initialized writable storage for LOCAL_PEERPID.
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&mut pid as *mut libc::pid_t).cast(),
            &mut len,
        )
    };
    if result == 0 && len as usize == std::mem::size_of_val(&pid) && pid > 0 {
        Ok(pid as u32)
    } else {
        Err("Pi launch peer identity is unavailable.".into())
    }
}
