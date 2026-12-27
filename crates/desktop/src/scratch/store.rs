use super::{Catalog, Item, NOTE, ScratchId};
use crate::file_operations::{c, checked, open_at, rename};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
};

const INDEX: &str = "catalog.json";
const LIMIT: u64 = crate::file_tab::OPEN_LIMIT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    identity: (u64, u64),
    pub bytes: Arc<[u8]>,
}

pub(crate) struct Store {
    path: PathBuf,
    directory: File,
    index: Snapshot,
    pub catalog: Catalog,
}

impl Drop for Store {
    fn drop(&mut self) {
        // SAFETY: the descriptor is held by this store until after unlock.
        unsafe { libc::flock(self.directory.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn unsafe_path() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}
fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}
fn conflict() -> io::Error {
    io::Error::from(io::ErrorKind::AlreadyExists)
}
fn identity(m: &fs::Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn private(m: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no arguments or preconditions.
    m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0
}
fn outside_git(path: &Path) -> io::Result<()> {
    for dir in path.ancestors() {
        for name in [".git", "HEAD"] {
            match fs::symlink_metadata(dir.join(name)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                Ok(_) if name == ".git" || dir.join("objects").try_exists()? => {
                    return Err(unsafe_path());
                }
                _ => {}
            }
        }
    }
    Ok(())
}
fn read_at(dir: &File, name: &str) -> io::Result<Snapshot> {
    let file = open_at(dir, name.as_ref(), libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 || !private(&m) {
        return Err(unsafe_path());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    Ok(Snapshot {
        identity: identity(&m),
        bytes: bytes.into(),
    })
}
fn unlink(dir: &File, name: &str) -> io::Result<()> {
    let name = c(name.as_ref())?;
    // SAFETY: this is an owned directory and a generated, single-component name.
    checked(unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) })
}
fn publish(
    dir: &File,
    name: &str,
    bytes: &[u8],
    expected: Option<&Snapshot>,
) -> io::Result<Snapshot> {
    if bytes.len() as u64 > LIMIT {
        return Err(invalid());
    }
    let tmp = format!(".{}.tmp", ScratchId::new_v4());
    let file = open_at(
        dir,
        tmp.as_ref(),
        libc::O_CREAT | libc::O_EXCL | libc::O_WRONLY,
        0o600,
    )?;
    let write = || -> io::Result<(u64, u64)> {
        (&file).write_all(bytes)?;
        file.sync_all()?;
        let inode = identity(&file.metadata()?);
        if let Some(expected) = expected {
            if read_at(dir, name)? != *expected {
                return Err(conflict());
            }
            let from = c(tmp.as_ref())?;
            let to = c(name.as_ref())?;
            // SAFETY: both leaves are generated names relative to the locked directory.
            checked(unsafe {
                libc::renameat(dir.as_raw_fd(), from.as_ptr(), dir.as_raw_fd(), to.as_ptr())
            })
        } else {
            rename(dir, tmp.as_ref(), dir, name.as_ref())
        }?;
        Ok(inode)
    };
    let identity = write().inspect_err(|_| {
        let _ = unlink(dir, &tmp);
    })?;
    Ok(Snapshot {
        identity,
        bytes: bytes.into(),
    })
}

impl Store {
    pub fn open(state: &Path) -> io::Result<Self> {
        if !state.is_absolute() {
            return Err(unsafe_path());
        }
        if !state.try_exists()? {
            let existing = state
                .ancestors()
                .find(|p| p.exists())
                .ok_or_else(unsafe_path)?;
            outside_git(&existing.canonicalize()?)?;
            fs::create_dir_all(state)?;
        }
        let parent = state.canonicalize()?;
        outside_git(&parent)?;
        let path = parent.join("scratches");
        let top = File::open(&parent)?;
        let directory = match open_at(
            &top,
            "scratches".as_ref(),
            libc::O_DIRECTORY | libc::O_RDONLY,
            0,
        ) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let temp = tempfile::Builder::new()
                    .prefix(".scratches-")
                    .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
                    .tempdir_in(&parent)?;
                let dir = File::open(temp.path())?;
                publish(&dir, INDEX, &serde_json::to_vec(&Catalog::default())?, None)?;
                dir.sync_all()?;
                rename(
                    &top,
                    temp.path().file_name().unwrap(),
                    &top,
                    "scratches".as_ref(),
                )?;
                let _ = temp.keep();
                top.sync_all()?;
                dir
            }
            Err(e) => return Err(e),
        };
        if !private(&directory.metadata()?) {
            return Err(unsafe_path());
        }
        outside_git(&path)?;
        // SAFETY: the open directory pins this lock across catalog replacements.
        checked(unsafe { libc::flock(directory.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) })?;
        let index = read_at(&directory, INDEX)?;
        let catalog: Catalog = serde_json::from_slice(&index.bytes)?;
        if !catalog.valid() {
            return Err(invalid());
        }
        Ok(Self {
            path,
            directory,
            index,
            catalog,
        })
    }
    pub fn check(&self) -> io::Result<()> {
        let m = fs::symlink_metadata(&self.path)?;
        if !m.is_dir()
            || !private(&m)
            || self.path.canonicalize()? != self.path
            || identity(&m) != identity(&self.directory.metadata()?)
        {
            return Err(unsafe_path());
        }
        outside_git(&self.path)?;
        if read_at(&self.directory, INDEX)? != self.index {
            return Err(conflict());
        }
        Ok(())
    }
    pub fn update(
        &mut self,
        change: impl FnOnce(&mut Catalog) -> io::Result<()>,
    ) -> io::Result<()> {
        self.check()?;
        let mut next = self.catalog.clone();
        change(&mut next)?;
        if next == self.catalog {
            return Ok(());
        }
        if !next.valid() {
            return Err(invalid());
        }
        self.index = publish(
            &self.directory,
            INDEX,
            &serde_json::to_vec(&next)?,
            Some(&self.index),
        )?;
        self.catalog = next;
        self.directory.sync_all()
    }
    pub fn read(&self, id: ScratchId) -> io::Result<Snapshot> {
        self.check()?;
        if !self.catalog.items.get(&id).is_some_and(|item| !item.folder) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let snapshot = read_at(&self.directory, &id.to_string())?;
        if snapshot.bytes.contains(&0) || std::str::from_utf8(&snapshot.bytes).is_err() {
            return Err(invalid());
        }
        Ok(snapshot)
    }
    pub fn create(
        &mut self,
        language: &str,
        bytes: &[u8],
        note: bool,
    ) -> io::Result<(ScratchId, Snapshot)> {
        if note && self.catalog.items.contains_key(&NOTE) {
            let snapshot = self.read(NOTE)?;
            self.update(|catalog| {
                catalog.touch(NOTE);
                Ok(())
            })?;
            return Ok((NOTE, snapshot));
        }
        let id = if note { NOTE } else { ScratchId::new_v4() };
        let mut item = Item {
            name: "Quick Note".into(),
            language: language.into(),
            repository: None,
            parent: None,
            folder: false,
            pinned: false,
            generated: !note,
        };
        if !note {
            self.catalog.number(id, &mut item);
        }
        self.insert(id, item, bytes)
    }
    pub fn insert(
        &mut self,
        id: ScratchId,
        item: Item,
        bytes: &[u8],
    ) -> io::Result<(ScratchId, Snapshot)> {
        self.check()?;
        if bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
            return Err(invalid());
        }
        let name = id.to_string();
        let snapshot = publish(&self.directory, &name, bytes, None)?;
        self.directory.sync_all()?;
        self.update(|catalog| {
            catalog.touch(id);
            if id != NOTE {
                catalog.remember(&item.language);
            }
            catalog.items.insert(id, item);
            Ok(())
        })?;
        Ok((id, snapshot))
    }
    pub fn save(
        &mut self,
        id: ScratchId,
        expected: &Snapshot,
        bytes: &[u8],
    ) -> io::Result<(Snapshot, io::Result<()>)> {
        self.check()?;
        if !self.catalog.items.contains_key(&id)
            || bytes.contains(&0)
            || std::str::from_utf8(bytes).is_err()
        {
            return Err(invalid());
        }
        // After rename the new inode, not the last durable one, guards the next write.
        let published = publish(&self.directory, &id.to_string(), bytes, Some(expected))?;
        #[cfg(test)]
        if id == NOTE && super::FAIL_NOTE_SYNC.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Ok((published, Err(io::Error::from_raw_os_error(libc::EIO))));
        }
        Ok((published, self.directory.sync_all()))
    }
    pub fn delete(&mut self, id: ScratchId, expected: Option<&Snapshot>) -> io::Result<()> {
        if id == NOTE
            || self
                .catalog
                .items
                .get(&id)
                .is_none_or(|item| item.folder != expected.is_none())
        {
            return Err(invalid());
        }
        if let Some(expected) = expected
            && self.read(id)? != *expected
        {
            return Err(conflict());
        }
        self.update(|catalog| {
            catalog.items.remove(&id);
            catalog.open.retain(|p| p.id != id);
            catalog.recent.retain(|old| *old != id);
            Ok(())
        })?;
        if let Some(expected) = expected {
            self.check()?;
            let name = id.to_string();
            if read_at(&self.directory, &name)? != *expected {
                return Err(conflict());
            }
            unlink(&self.directory, &name)?;
            self.directory.sync_all()?;
        }
        Ok(())
    }
}
