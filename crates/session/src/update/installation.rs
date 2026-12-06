//! The server and every bundle replacement meet outside the replaceable app.
use super::{
    bundle,
    lock::{self, FileLock},
};
use crate::server::local::{boot_identity, witness_boot};
use std::{
    fs::{self, File},
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};
use uuid::Uuid;

/// The location of a bundle executable, including a retained or staged copy.
pub fn enclosing_app(executable: &Path) -> Option<&Path> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents")
        .then(|| contents.parent())?
}

struct Slot {
    parent: PathBuf,
    gate: String,
    witnesses: PathBuf,
}
impl Slot {
    fn new(app: &Path) -> io::Result<Self> {
        let name = app
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| {
                name.ends_with(".app")
                    && !(name.starts_with('.') && name.contains(".guild-update-"))
            })
            .ok_or_else(|| io::Error::other("not an installation bundle path"))?;
        let parent = app
            .parent()
            .ok_or_else(|| io::Error::other("no installation parent"))?
            .canonicalize()?;
        let prefix = format!(".{name}.guild-server");
        Ok(Self {
            witnesses: parent.join(&prefix),
            parent,
            gate: format!("{prefix}.lock"),
        })
    }

    fn lock(&self, mode: i32) -> io::Result<File> {
        let file = FileLock::open(&self.parent, &self.gate)?;
        lock::lock(&file, mode, Duration::ZERO)?;
        self.check_inode(&file)?;
        Ok(file)
    }

    fn check_inode(&self, file: &File) -> io::Result<()> {
        let path = fs::symlink_metadata(self.parent.join(&self.gate))?;
        let fd = file.metadata()?;
        if !private(&path, false) || path.dev() != fd.dev() || path.ino() != fd.ino() {
            return Err(io::Error::other(
                "installation gate is not the expected inode",
            ));
        }
        Ok(())
    }
}

fn private(meta: &fs::Metadata, directory: bool) -> bool {
    (if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    }) && meta.uid() == unsafe { libc::geteuid() }
        && meta.mode() & 0o077 == 0
}

/// Exclusive permission, kept through replacement and rollback/recovery.
#[must_use]
pub struct Replacement(File);
/// Why the installation cannot safely be replaced.
#[derive(Debug, Clone, Copy, Eq, PartialEq, thiserror::Error)]
pub enum Blocked {
    /// A live holder has the installation lock.
    #[error("session server holds the installation lock")]
    InUse,
    /// A valid witness identifies an unconfirmed shutdown on this OS boot.
    #[error("restart macOS before replacing this installation")]
    RestartMac,
    /// The lock or server cleanup evidence cannot be verified.
    #[error("session server cleanup could not be verified")]
    Unverified,
}

impl From<io::Error> for Blocked {
    fn from(_: io::Error) -> Self {
        Self::Unverified
    }
}

impl Replacement {
    /// Refuse both live holders and a free lock without a clean-stop witness.
    pub fn acquire(app: &Path) -> Result<Self, Blocked> {
        let slot = Slot::new(app)?;
        let lock = slot
            .lock(libc::LOCK_EX)
            .map_err(|error| match error.kind() {
                io::ErrorKind::TimedOut => Blocked::InUse,
                _ => Blocked::Unverified,
            })?;
        let directory = match fs::symlink_metadata(&slot.witnesses) {
            Ok(meta) if private(&meta, true) => File::open(&slot.witnesses)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self(lock)),
            _ => return Err(Blocked::Unverified),
        };
        let mut needs_restart = false;
        let mut retired = Vec::new();
        let boot = boot_identity();
        for entry in fs::read_dir(&slot.witnesses)? {
            let path = entry?.path();
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| Uuid::parse_str(name).ok())
                .is_none()
                || !private(&fs::symlink_metadata(&path)?, false)
            {
                return Err(Blocked::Unverified);
            }
            let (host, boot) = boot.ok_or(Blocked::Unverified)?;
            let bytes = bundle::read_small(&path, 128).map_err(|_| Blocked::Unverified)?;
            if witness_boot(&bytes, host).ok_or(Blocked::Unverified)? == boot {
                needs_restart = true;
            } else {
                retired.push(path);
            }
        }
        if needs_restart {
            return Err(Blocked::RestartMac);
        }
        for path in retired {
            fs::remove_file(path)?;
        }
        directory.sync_all()?;
        Ok(Self(lock))
    }

    /// Keep the fence alive in a legacy helper even if its parent disappears.
    pub fn into_file(self) -> File {
        self.0
    }
}

/// Acquire before inspecting the sibling; pass the file as the child's stdin.
/// Closing Desktop's copy must not explicitly unlock the shared description.
pub fn launch(app: &Path) -> io::Result<File> {
    Slot::new(app)?.lock(libc::LOCK_SH)
}

/// Bundled server's inherited half of the launch fence.
pub struct Server {
    slot: Slot,
    _lock: File,
}
impl Server {
    /// Qualify the inherited description before publishing any endpoint.
    pub fn inherit(app: &Path) -> io::Result<Self> {
        let slot = Slot::new(app)?;
        let stdin = io::stdin();
        let fd = stdin.as_fd();
        let file = File::from(fd.try_clone_to_owned()?);
        slot.check_inode(&file)?;
        lock::lock(&file, libc::LOCK_SH, Duration::ZERO)?;
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { slot, _lock: file })
    }

    /// Record ownership durably after taking the state lease, before admitting PTYs.
    pub fn mark(self) -> io::Result<ServerWitness> {
        let path = &self.slot.witnesses;
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => File::open(&self.slot.parent)?.sync_all()?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
        if !private(&fs::symlink_metadata(path)?, true) {
            return Err(io::Error::other("unverified server ownership directory"));
        }
        let directory = File::open(path)?;
        let record = path.join(Uuid::new_v4().to_string());
        let text = boot_identity().map_or_else(
            || "active\n".to_owned(),
            |(host, boot)| format!("v1 {host} {boot}\n"),
        );
        bundle::write_new(&record, text.as_bytes(), true).map_err(io::Error::other)?;
        directory.sync_all()?;
        Ok(ServerWitness {
            _server: self,
            directory,
            record,
        })
    }
}

/// Durable evidence remains if a server exits without completing cleanup.
pub struct ServerWitness {
    _server: Server,
    directory: File,
    record: PathBuf,
}
impl ServerWitness {
    /// Call only after cleaning all owned processes and retiring the state lease.
    pub fn retire(self) -> io::Result<()> {
        fs::remove_file(&self.record)?;
        self.directory.sync_all()
    }
}
