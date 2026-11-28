//! Private native Pi launch ownership and durable binding coordination.

mod control;
mod launch;

pub use control::{Claim, Coordinator, Intent};
pub(crate) use launch::peer_pid;
pub use launch::{LaunchGate, WaitingChild, entry};

use std::fs::{self, File, OpenOptions, Permissions};
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::Path;

fn private_directory(path: &Path, create: bool) -> Result<(), String> {
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => sync_directory(path.parent().ok_or("missing private directory parent")?)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    let info = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if info.is_dir() && owned(&info) && info.mode() & 0o777 == 0o700 {
        Ok(())
    } else {
        Err("Pi runtime directory is not private.".into())
    }
}

fn owned(info: &fs::Metadata) -> bool {
    // SAFETY: there are no pointer arguments or preconditions.
    info.uid() == unsafe { libc::geteuid() }
}

fn sync_directory(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| error.to_string())
}

fn file(path: &Path, create: bool) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| error.to_string())?;
    verify_named(&file, path)?;
    Ok(file)
}

fn verify_named(file: &File, path: &Path) -> Result<(), String> {
    let opened = file.metadata().map_err(|error| error.to_string())?;
    let named = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if opened.is_file()
        && named.is_file()
        && (opened.dev(), opened.ino()) == (named.dev(), named.ino())
        && owned(&opened)
        && opened.nlink() == 1
        && opened.mode() & 0o777 == 0o600
    {
        Ok(())
    } else {
        Err("Pi runtime file was replaced or is not private.".into())
    }
}

fn lock(file: &File) -> Result<bool, String> {
    // SAFETY: the file owns the live descriptor through the call.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        Ok(false)
    } else {
        Err(error.to_string())
    }
}

fn private_temp() -> Result<tempfile::TempDir, String> {
    // Keep the Unix socket well below the macOS pathname limit.
    tempfile::Builder::new()
        .prefix("gld-pi-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map_err(|error| error.to_string())
}
