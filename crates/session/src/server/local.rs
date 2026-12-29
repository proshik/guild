//! Exclusive local ownership and the Desktop-owned startup sidecar.

use super::{
    handshake::{Endpoint, Identity},
    lifetime::{Choice, Saved},
};
const LIFETIME_FILE: &str = "server-lifetime.json";
use crate::update::lock::FileLock;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

const MODE_FILE: &str = "experimental-server";
const WRITER_LOCK: &str = ".desktop-writer.lock";
const STANDALONE: &[u8] = b"standalone\n";
const SERVER: &[u8] = b"experimental-server\n";

/// The mode chosen for the next Desktop launch, not a command to a live owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Embedded terminal owner; no server needed.
    Standalone,
    /// Explicit opt-in to the local server.
    ExperimentalServer,
}

/// Failure to establish exclusive ownership of a state directory.
#[derive(Debug, thiserror::Error)]
pub enum LeaseError {
    /// Another process holds the requested lease.
    #[error("another process holds the lease")]
    Busy,
    /// The prior runtime did not prove it completed cleanup.
    #[error("previous terminal owner has not been verified stopped")]
    Unverified,
    /// State identity or the lease file could not be qualified.
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Canonical local state directory, qualified by filesystem identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StateDirectory {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl StateDirectory {
    /// Serialize a deadline decision with publication, not with the Desktop lease.
    pub fn lifetime_fence(&self) -> io::Result<FileLock> {
        self.revalidate()?;
        let lock = FileLock::acquire(&self.path, ".server-lifetime.lock", Duration::from_secs(1))?;
        self.revalidate()?;
        validate_lock(lock.file())?;
        Ok(lock)
    }

    /// A disconnected writer can still be publishing its final choice.
    pub fn has_desktop_writer(&self) -> io::Result<bool> {
        Ok(self.locked_writer_proof()?.is_some())
    }

    /// Read only a bounded regular file owned by this user.
    pub fn lifetime(&self) -> io::Result<Saved> {
        self.revalidate()?;
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.path.join(LIFETIME_FILE))
        {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Saved::default()),
            Err(e) => return Err(e),
        };
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o022 != 0 || meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unqualified server lifetime file",
            ));
        }
        let mut bytes = Vec::new();
        file.take(1025).read_to_end(&mut bytes)?;
        let saved: Saved = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if bytes.len() > 1024 || saved.revision.is_nil() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid server lifetime",
            ));
        }
        Ok(saved)
    }
    /// Create if absent and resolve aliases before obtaining either lease.
    pub fn open(path: &Path) -> io::Result<Self> {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        Self::existing(path)
    }

    /// Qualify without creating a missing directory on a client lookup.
    pub fn existing(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unqualified state directory",
            ));
        }
        Ok(Self {
            path,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    /// Directory to use for state reads and writes after qualification.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Acquire before loading writable Desktop state; release after flushing it.
    pub fn writer(&self) -> Result<DesktopWriter, LeaseError> {
        let lease = self.lock(WRITER_LOCK)?;
        let generation = Uuid::new_v4();
        let mut file = lease.file();
        file.set_len(0)?;
        file.write_all(writer_proof(std::process::id(), generation).as_bytes())?;
        Ok(DesktopWriter {
            state: self.clone(),
            generation,
            _lease: lease,
        })
    }

    /// Verify that the OS-authenticated peer holds the current Desktop writer generation.
    pub fn qualifies_desktop(&self, peer_pid: u32, generation: Uuid) -> io::Result<bool> {
        Ok(self
            .locked_writer_proof()?
            .is_some_and(|actual| actual == writer_proof(peer_pid, generation).as_bytes()))
    }

    /// Recognize the local writer PID for connection slot reservation only.
    /// A connection must still prove its writer generation before attaching.
    pub fn is_desktop_writer_pid(&self, peer_pid: u32) -> io::Result<bool> {
        Ok(self
            .locked_writer_proof()?
            .is_some_and(|actual| actual.starts_with(format!("{peer_pid} ").as_bytes())))
    }

    fn locked_writer_proof(&self) -> io::Result<Option<Vec<u8>>> {
        self.revalidate()?;
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.path.join(WRITER_LOCK))
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        validate_lock(&file)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
            return Ok(None);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::WouldBlock {
            return Err(error);
        }
        let mut actual = Vec::new();
        file.take(64).read_to_end(&mut actual)?;
        self.revalidate()?;
        Ok(Some(actual))
    }

    /// Acquire before restoring or admitting terminals, regardless of backend.
    pub fn runtime(&self) -> Result<RuntimeLease, LeaseError> {
        let lock = self.lock(".terminal-runtime.lock")?;
        let mut file = lock.file();
        let this_boot = boot_identity();
        let mut previous = Vec::new();
        (&mut file).take(128).read_to_end(&mut previous)?;
        if !previous.is_empty()
            && !this_boot.is_some_and(|(host, boot)| previous_boot(&previous, host, boot))
        {
            return Err(LeaseError::Unverified);
        }
        // A free flock does not prove PTY groups ended; the witness survives process crashes.
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        match this_boot {
            Some((host, boot)) => writeln!(file, "v1 {host} {boot}")?,
            None => file.write_all(b"active\n")?,
        }
        file.sync_all()?;
        File::open(&self.path)?.sync_all()?;
        Ok(RuntimeLease {
            lock,
            state: self.clone(),
        })
    }

    /// An empty witness under the runtime lock is evidence of a clean stop.
    pub fn runtime_is_clear(&self) -> Result<bool, LeaseError> {
        let lock = self.lock(".terminal-runtime.lock")?;
        Ok(lock.file().metadata()?.len() == 0)
    }

    fn lock(&self, name: &str) -> Result<FileLock, LeaseError> {
        self.revalidate()?;
        let lock = FileLock::acquire(&self.path, name, Duration::ZERO).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                LeaseError::Busy
            } else {
                LeaseError::Io(error)
            }
        })?;
        self.revalidate()?;
        validate_lock(lock.file())?;
        Ok(lock)
    }

    /// Check that the canonical directory still names the qualified inode.
    pub fn revalidate(&self) -> io::Result<()> {
        let meta = fs::symlink_metadata(&self.path)?;
        if !meta.is_dir()
            || meta.dev() != self.device
            || meta.ino() != self.inode
            || meta.uid() != uid()
            || meta.mode() & 0o022 != 0
        {
            return Err(io::Error::other("state directory changed"));
        }
        Ok(())
    }
}

impl Endpoint {
    /// A new instance identity for this system and canonical state directory.
    pub fn local(state: &StateDirectory, build: &str) -> io::Result<Self> {
        state.revalidate()?;
        let mut host = Sha256::new();
        host.update(b"Guild local server host v1\0");
        host.update(machine_id()?.as_bytes());
        let mut directory = Sha256::new();
        directory.update(b"Guild local server state v1\0");
        directory.update(state.device.to_le_bytes());
        directory.update(state.inode.to_le_bytes());
        directory.update(state.path.as_os_str().as_encoded_bytes());
        Ok(Self {
            identity: Identity {
                machine: format!("{:x}", host.finalize()),
                state: format!("{:x}", directory.finalize()),
            },
            machine_label: machine_label(),
            build: build.into(),
            boot: Uuid::new_v4(),
        })
    }
}

#[cfg(target_os = "macos")]
fn machine_id() -> io::Result<Uuid> {
    let mut id = [0; 16];
    let timeout = libc::timespec {
        tv_sec: 1,
        tv_nsec: 0,
    };
    if unsafe { libc::gethostuuid(id.as_mut_ptr(), &timeout) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Uuid::from_bytes(id))
}

#[cfg(target_os = "linux")]
fn machine_id() -> io::Result<Uuid> {
    uuid_file("/etc/machine-id")
}

#[cfg(target_os = "linux")]
fn os_boot() -> io::Result<Uuid> {
    uuid_file("/proc/sys/kernel/random/boot_id")
}

#[cfg(target_os = "linux")]
fn uuid_file(path: &str) -> io::Result<Uuid> {
    let mut text = String::new();
    File::open(path)?.take(65).read_to_string(&mut text)?;
    identity_uuid(text.trim())
}

#[cfg(target_os = "macos")]
fn os_boot() -> io::Result<Uuid> {
    let mut text = [0u8; 37];
    let mut length = text.len();
    if unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            text.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if length != 37 || text[36] != 0 {
        return Err(io::Error::other("unqualified local OS boot identity"));
    }
    identity_uuid(std::str::from_utf8(&text[..36]).map_err(io::Error::other)?)
}

fn identity_uuid(text: &str) -> io::Result<Uuid> {
    Uuid::parse_str(text)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| io::Error::other("unqualified local identity"))
}

pub(crate) fn boot_identity() -> Option<(Uuid, Uuid)> {
    machine_id().ok().zip(os_boot().ok())
}

pub(crate) fn previous_boot(witness: &[u8], host: Uuid, boot: Uuid) -> bool {
    witness_boot(witness, host).is_some_and(|old| old != boot)
}

pub(crate) fn witness_boot(witness: &[u8], host: Uuid) -> Option<Uuid> {
    if witness.len() != 77 || host.is_nil() {
        return None;
    }
    let mut fields = std::str::from_utf8(witness).ok()?.split_whitespace();
    if fields.next()? != "v1" || identity_uuid(fields.next()?).ok()? != host {
        return None;
    }
    let boot = identity_uuid(fields.next()?).ok()?;
    fields.next().is_none().then_some(boot)
}

fn machine_label() -> String {
    let mut name = [0; 256];
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return "Local machine".into();
    }
    let end = name
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(name.len());
    String::from_utf8_lossy(&name[..end])
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

fn validate_lock(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid() || meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unqualified lease file",
        ));
    }
    Ok(())
}

fn writer_proof(pid: u32, generation: Uuid) -> String {
    format!("{pid} {generation}\n")
}

/// Desktop's exclusive authority over writable state, independent of runtime ownership.
pub struct DesktopWriter {
    state: StateDirectory,
    generation: Uuid,
    _lease: FileLock,
}

impl DesktopWriter {
    /// This lease's identity, used only in conjunction with the socket peer PID.
    pub fn generation(&self) -> Uuid {
        self.generation
    }

    /// Read the mode sidecar. Only an absent sidecar selects the default.
    pub fn mode(&self) -> io::Result<Mode> {
        self.state.revalidate()?;
        let mut file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.state.path.join(MODE_FILE))
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Mode::Standalone),
            Err(error) => return Err(error),
        };
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != uid() || meta.mode() & 0o022 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unqualified mode file",
            ));
        }
        let mut saved = Vec::new();
        (&mut file)
            .take((SERVER.len() + 1) as u64)
            .read_to_end(&mut saved)?;
        match saved.as_slice() {
            STANDALONE => Ok(Mode::Standalone),
            SERVER => Ok(Mode::ExperimentalServer),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unrecognized terminal mode",
            )),
        }
    }

    /// Atomically persist the next mode. Does not consult or stop a live server.
    pub fn set_mode(&self, mode: Mode) -> io::Result<()> {
        self.persist(
            MODE_FILE,
            match mode {
                Mode::Standalone => STANDALONE,
                Mode::ExperimentalServer => SERVER,
            },
        )
    }

    /// Save before asking this boot to apply the new policy.
    pub fn set_lifetime(&self, choice: Choice) -> io::Result<Saved> {
        let saved = Saved {
            revision: Uuid::new_v4(),
            choice,
        };
        let _publication = self.state.lifetime_fence()?;
        self.persist(LIFETIME_FILE, &serde_json::to_vec(&saved)?)?;
        Ok(saved)
    }

    fn persist(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.state.revalidate()?;
        let mut file = tempfile::NamedTempFile::new_in(&self.state.path)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        self.state.revalidate()?;
        file.persist(self.state.path.join(name))?;
        File::open(&self.state.path)?.sync_all()
    }
}

/// Held by one runtime through cleanup of the processes it owns.
pub struct RuntimeLease {
    lock: FileLock,
    pub(super) state: StateDirectory,
}

impl RuntimeLease {
    /// Prove a clean end and release. Call only after closing admission and cleanup.
    /// Dropping without retiring leaves the next runtime fenced.
    pub fn retire(self) -> io::Result<()> {
        self.lock.file().set_len(0)?;
        self.lock.file().sync_all()
    }
}

pub(super) fn uid() -> libc::uid_t {
    unsafe { libc::geteuid() }
}
