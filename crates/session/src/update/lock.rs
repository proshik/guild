//! Persistent-inode advisory locks shared by staging and preference writers.
use std::{
    fs::{File, OpenOptions},
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    time::{Duration, Instant},
};
/// Advisory lock on one owned inode. It is never unlinked.
#[derive(Debug)]
pub struct FileLock(File);
impl FileLock {
    pub(crate) fn file(&self) -> &File {
        &self.0
    }

    /// Lock a canonical directory's named inode with a bounded wait.
    pub fn acquire(directory: &Path, name: &str, timeout: Duration) -> io::Result<Self> {
        let file = Self::open(directory, name)?;
        lock(&file, libc::LOCK_EX, timeout)?;
        Ok(Self(file))
    }

    pub(crate) fn open(directory: &Path, name: &str) -> io::Result<File> {
        if name.contains('/') || name == "." || name == ".." {
            return Err(io::Error::other("invalid lock name"));
        }
        std::fs::create_dir_all(directory)?;
        let path = directory.canonicalize()?.join(name);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = file.metadata()?;
        // SAFETY: geteuid has no preconditions and does not return a pointer.
        let uid = unsafe { libc::geteuid() };
        if !meta.is_file() || meta.uid() != uid || meta.mode() & 0o022 != 0 {
            return Err(io::Error::other("lock is not a private owned regular file"));
        }
        Ok(file)
    }
}

pub(crate) fn lock(file: &File, mode: i32, timeout: Duration) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let deadline = Instant::now() + timeout;
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), mode | libc::LOCK_NB) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EWOULDBLOCK)
            && error.kind() != io::ErrorKind::Interrupted
        {
            return Err(error);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "another owner holds the lock",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
