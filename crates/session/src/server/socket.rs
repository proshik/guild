//! Private, UID-qualified Unix rendezvous for one canonical state directory.

use super::local::{RuntimeLease, StateDirectory, uid};
use sha2::{Digest, Sha256};
use socket2::{Domain, SockAddr, Socket, Type};
use std::{
    fs::{self, DirBuilder, Metadata, Permissions},
    io,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Stable short address within an owner-only rendezvous directory.
pub struct SocketPath {
    state: StateDirectory,
    path: PathBuf,
    address: SockAddr,
}

impl SocketPath {
    /// Use a common temporary root that is independent of per-process TMPDIR.
    pub fn new(state: &StateDirectory, temporary_root: &Path) -> io::Result<Self> {
        let root = temporary_root.canonicalize()?;
        let meta = fs::metadata(&root)?;
        let bits = meta.mode();
        if !meta.is_dir()
            || ![0, uid()].contains(&meta.uid())
            || (bits & 0o022 != 0 && bits & libc::S_ISVTX as u32 == 0)
        {
            return Err(unqualified("unqualified rendezvous root"));
        }
        let key = Sha256::digest(state.path().as_os_str().as_bytes());
        let path = root
            .join(format!("guild-{}", uid()))
            .join(format!("{key:x}"));
        let address = SockAddr::unix(&path)?;
        Ok(Self {
            state: state.clone(),
            path,
            address,
        })
    }

    /// Fully qualified address, before it is necessarily published.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Publish without removing any earlier socket or following a symlink.
    pub fn listen<'a>(&self, lease: &'a RuntimeLease) -> io::Result<LocalListener<'a>> {
        if lease.state != self.state {
            return Err(unqualified(
                "runtime lease belongs to a different state directory",
            ));
        }
        Self::publish(self.path.clone(), &self.address, lease)
    }

    fn publish<'a>(
        path: PathBuf,
        address: &SockAddr,
        lease: &'a RuntimeLease,
    ) -> io::Result<LocalListener<'a>> {
        lease.state.revalidate()?;
        let parent = path.parent().unwrap();
        match DirBuilder::new().mode(0o700).create(parent) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        let parent_id = private_parent(parent)?;
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.bind(address)?;
        let id = socket_id(&path, false)?;
        let mut local = LocalListener {
            listener: None,
            path,
            id,
            parent_id,
            published_at: Instant::now(),
            _lease: lease,
        };
        fs::set_permissions(&local.path, Permissions::from_mode(0o600))?;
        socket.listen(16)?;
        local.listener = Some(UnixListener::from(OwnedFd::from(socket)));
        Ok(local)
    }

    /// Connect within a deadline; verify the owner of both the address and the stream.
    pub fn connect(&self, timeout: Duration) -> io::Result<UnixStream> {
        self.state.revalidate()?;
        let parent = self.path.parent().unwrap();
        let parent_id = private_parent(parent)?;
        let id = socket_id(&self.path, true)?;
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.connect_timeout(&self.address, timeout)?;
        let stream = UnixStream::from(OwnedFd::from(socket));
        qualify_peer(&stream)?;
        if private_parent(parent)? != parent_id || socket_id(&self.path, true)? != id {
            return Err(unqualified("session server socket changed during connect"));
        }
        Ok(stream)
    }
}

type FileId = (u64, u64);

fn file_id(meta: &Metadata) -> FileId {
    (meta.dev(), meta.ino())
}

fn private_parent(path: &Path) -> io::Result<FileId> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != uid() || meta.mode() & 0o777 != 0o700 {
        return Err(unqualified("unqualified session server socket directory"));
    }
    Ok(file_id(&meta))
}

fn socket_id(path: &Path, private: bool) -> io::Result<FileId> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket()
        || meta.uid() != uid()
        || (private && meta.mode() & 0o777 != 0o600)
    {
        return Err(unqualified("unqualified session server socket"));
    }
    Ok(file_id(&meta))
}

/// A stream authenticated by the local kernel, not its JSON messages.
pub struct LocalPeer {
    /// The authenticated connection.
    pub stream: UnixStream,
    /// The peer's OS-assigned process identifier, never a persisted stop target.
    pub pid: u32,
}

/// Published socket tied to an active runtime lease.
pub struct LocalListener<'a> {
    listener: Option<UnixListener>,
    path: PathBuf,
    id: FileId,
    parent_id: FileId,
    published_at: Instant,
    _lease: &'a RuntimeLease,
}

impl<'a> LocalListener<'a> {
    /// Publish the legacy hook protocol separately under the same runtime lease.
    pub fn hooks(&self) -> io::Result<Self> {
        let path = self.path.with_extension("hook");
        let address = SockAddr::unix(&path)?;
        SocketPath::publish(path, &address, self._lease)
    }

    /// The address this listener published.
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Monotonic start for grace, even before the first accept.
    pub fn published_at(&self) -> Instant {
        self.published_at
    }

    /// Switch the accept loop between blocking and nonblocking IO.
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.listener.as_ref().unwrap().set_nonblocking(nonblocking)
    }

    /// Accept only a peer authenticated as the same effective UID by the kernel.
    pub fn accept(&self) -> io::Result<LocalPeer> {
        let (stream, _) = self.listener.as_ref().unwrap().accept()?;
        let pid = qualify_peer(&stream)?;
        Ok(LocalPeer { stream, pid })
    }

    /// Stop accepting and remove only the exact socket this listener published.
    pub fn close(mut self) -> io::Result<()> {
        let result = self.remove();
        self.path.clear();
        result
    }

    fn remove(&mut self) -> io::Result<()> {
        drop(self.listener.take());
        if private_parent(self.path.parent().unwrap())? != self.parent_id
            || socket_id(&self.path, false)? != self.id
        {
            return Err(unqualified("session server socket changed before close"));
        }
        fs::remove_file(&self.path)
    }
}

impl Drop for LocalListener<'_> {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = self.remove();
        }
    }
}

fn unqualified(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

/// Report the kernel PID only for a local peer with the current UID.
pub fn qualify_peer(stream: &UnixStream) -> io::Result<u32> {
    let (peer_uid, peer_pid) = peer_credentials(stream)?;
    if peer_uid != uid() || peer_pid <= 0 {
        return Err(unqualified("unqualified local session server peer"));
    }
    Ok(peer_pid as u32)
}

#[cfg(target_os = "macos")]
fn peer_credentials(stream: &UnixStream) -> io::Result<(libc::uid_t, libc::pid_t)> {
    let fd = stream.as_raw_fd();
    let mut uid = 0;
    let mut gid = 0;
    if unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut pid: libc::pid_t = 0;
    let size = std::mem::size_of_val(&pid) as libc::socklen_t;
    let mut len = size;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if len != size {
        return Err(unqualified("incomplete session server peer credentials"));
    }
    Ok((uid, pid))
}

#[cfg(target_os = "linux")]
fn peer_credentials(stream: &UnixStream) -> io::Result<(libc::uid_t, libc::pid_t)> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let mut len = size;
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut len,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if len != size {
        return Err(unqualified("incomplete session server peer credentials"));
    }
    let credentials = unsafe { credentials.assume_init() };
    Ok((credentials.uid, credentials.pid))
}
