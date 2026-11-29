//! Prepare a resolution in a private index, then publish it under Git's lock.

use std::path::{Path, PathBuf};

use super::{
    DraftWrite, GitError, Said, Write, checkout_of, git_command, run_before, write_command,
};

#[derive(Clone, PartialEq, Eq)]
pub struct ResolutionBytes(std::sync::Arc<ResolutionData>);

#[derive(Clone, PartialEq, Eq)]
struct ResolutionData {
    bytes: std::sync::Arc<[u8]>,
    marker_widths: Vec<usize>,
}

impl ResolutionBytes {
    pub(crate) fn with_marker_widths(mut self, widths: Vec<usize>) -> Self {
        std::sync::Arc::make_mut(&mut self.0).marker_widths = widths;
        self
    }

    pub(crate) fn block_widths(&self, attribute: usize) -> Vec<usize> {
        let Ok(text) = std::str::from_utf8(&self.0.bytes) else {
            return Vec::new();
        };
        crate::diff_tab::conflict::conflicts(text, attribute)
            .into_iter()
            .map(|block| block.width)
            .collect()
    }

    pub(crate) fn matches_editor(&self, editor: &str) -> bool {
        matches!(crate::highlight::Text::of(&self.0.bytes),
            crate::highlight::Text::Source { text, .. } if text == editor)
    }
}

impl From<Vec<u8>> for ResolutionBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(std::sync::Arc::new(ResolutionData {
            bytes: bytes.into(),
            marker_widths: Vec::new(),
        }))
    }
}

impl std::fmt::Debug for ResolutionBytes {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ResolutionBytes")
            .field("len", &self.0.bytes.len())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictIdentity {
    pub(crate) branch: String,
    head: Vec<u8>,
    merge_head: Vec<u8>,
    entries: Vec<u8>,
    pub(crate) marker_width: usize,
    executable: u32,
}

pub(crate) fn open_conflict(
    root: &Path,
    path: &Path,
) -> Result<(ConflictIdentity, ResolutionBytes), GitError> {
    let identity = conflict_identity_before(root, path, resolution_deadline())?;
    let file = root.join(path);
    let witness = DiskWitness::at(&file)?;
    let bytes = crate::file_tab::read_bytes(&file).map_err(|_| stale_resolution())?;
    if matches!(
        crate::highlight::Text::of(&bytes),
        crate::highlight::Text::Binary
    ) || !witness.still_names(&file)
    {
        return Err(GitError::Failed(
            "The working file is not available as text.".into(),
        ));
    }
    Ok((identity, bytes.into()))
}

fn conflict_identity_before(
    root: &Path,
    path: &Path,
    until: std::time::Instant,
) -> Result<ConflictIdentity, GitError> {
    let read = |args: &[&str]| run_before(root, args, None, Some(until));
    let refuse = || GitError::Failed("This path is not an unmerged text file in a merge.".into());
    let path_str = path.to_str().ok_or_else(refuse)?;
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(refuse());
    }
    let branch = read(&["rev-parse", "--symbolic-full-name", "HEAD"])?;
    let branch = String::from_utf8_lossy(&branch)
        .trim()
        .trim_start_matches("refs/heads/")
        .to_owned();
    let head = read(&["rev-parse", "--verify", "HEAD"])?;
    let merge_head = merge_identity(&git_path_before(root, "MERGE_HEAD", until)?)?;
    check_conflict_path(root, path)?;
    let executable = DiskWitness::at(&root.join(path))?.mode & 0o111;
    let entries = read(&[
        "--literal-pathspecs",
        "ls-files",
        "--full-name",
        "-u",
        "-z",
        "--",
        path_str,
    ])?;
    let mut stages = Vec::new();
    for entry in entries
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let meta = entry
            .split(|&byte| byte == b'\t')
            .next()
            .ok_or_else(refuse)?;
        let meta = std::str::from_utf8(meta).map_err(|_| refuse())?;
        let mut fields = meta.split_ascii_whitespace();
        if !matches!(fields.next(), Some("100644" | "100755")) {
            return Err(refuse());
        }
        let oid = fields.next().ok_or_else(refuse)?;
        stages.push(fields.next().ok_or_else(refuse)?);
        let size = read(&["cat-file", "-s", oid])?;
        let size = String::from_utf8_lossy(&size)
            .trim()
            .parse::<u64>()
            .map_err(|_| refuse())?;
        if size > crate::file_tab::OPEN_LIMIT {
            return Err(refuse());
        }
        let bytes = read(&["cat-file", "blob", oid])?;
        if bytes.contains(&0) || std::str::from_utf8(&bytes).is_err() {
            return Err(refuse());
        }
    }
    if stages != ["1", "2", "3"] && stages != ["2", "3"] {
        return Err(refuse());
    }
    let attributes = read(&[
        "check-attr",
        "-z",
        "merge",
        "conflict-marker-size",
        "--",
        path_str,
    ])?;
    let attributes = attributes.split(|&byte| byte == 0).collect::<Vec<_>>();
    if attributes.get(2).copied() == Some(b"unset") {
        return Err(refuse());
    }
    let marker_width = attributes
        .get(5)
        .and_then(|raw| std::str::from_utf8(raw).ok())
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|&size| size > 0)
        .unwrap_or(7);
    Ok(ConflictIdentity {
        branch,
        head,
        merge_head,
        entries,
        marker_width,
        executable,
    })
}

const RESOLUTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[cfg(test)]
thread_local! {
    static RESOLUTION_TIMEOUT_FOR_TEST: std::cell::Cell<Option<std::time::Duration>> =
        const { std::cell::Cell::new(None) };
}

fn resolution_deadline() -> std::time::Instant {
    #[cfg(test)]
    if let Some(timeout) = RESOLUTION_TIMEOUT_FOR_TEST.with(std::cell::Cell::get) {
        return std::time::Instant::now() + timeout;
    }
    std::time::Instant::now() + RESOLUTION_TIMEOUT
}

fn git_path_before(
    root: &Path,
    name: &str,
    until: std::time::Instant,
) -> Result<PathBuf, GitError> {
    use std::os::unix::ffi::OsStrExt as _;
    let raw = run_before(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", name],
        None,
        Some(until),
    )?;
    let path = Path::new(std::ffi::OsStr::from_bytes(
        raw.strip_suffix(b"\n").unwrap_or(&raw),
    ));
    if !path.is_absolute() {
        return Err(GitError::Failed(
            "Git did not return an absolute metadata path.".into(),
        ));
    }
    Ok(path.to_owned())
}

fn stale_resolution() -> GitError {
    GitError::Failed(
        "The merge, index, or saved file changed. Reopen the conflict and review the result."
            .into(),
    )
}

fn file_error(error: std::io::Error) -> GitError {
    GitError::Failed(error.to_string())
}

#[derive(PartialEq, Eq)]
struct DiskWitness {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl DiskWitness {
    fn from_metadata(meta: std::fs::Metadata) -> Result<Self, GitError> {
        use std::os::unix::fs::MetadataExt as _;
        if !meta.is_file() && !meta.is_dir() {
            return Err(stale_resolution());
        }
        Ok(Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            mode: meta.mode(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
        })
    }

    fn at(path: &Path) -> Result<Self, GitError> {
        let meta = std::fs::symlink_metadata(path).map_err(file_error)?;
        if !meta.is_file() {
            return Err(stale_resolution());
        }
        Self::from_metadata(meta)
    }

    fn still_names(&self, path: &Path) -> bool {
        Self::at(path).is_ok_and(|current| current == *self)
    }
}

pub(crate) fn check_conflict_path(root: &Path, path: &Path) -> Result<(), GitError> {
    conflict_parents(root, path)?;
    DiskWitness::at(&root.join(path))?;
    Ok(())
}

fn conflict_parents(root: &Path, path: &Path) -> Result<Vec<(PathBuf, DiskWitness)>, GitError> {
    let root = root.canonicalize().map_err(file_error)?;
    let mut directory = root;
    let mut witnesses = Vec::new();
    let parent = path.parent().ok_or_else(stale_resolution)?;
    for component in std::iter::once(None).chain(parent.components().map(Some)) {
        if let Some(component) = component {
            let std::path::Component::Normal(part) = component else {
                return Err(stale_resolution());
            };
            directory.push(part);
        }
        let meta = std::fs::symlink_metadata(&directory).map_err(file_error)?;
        if !meta.is_dir() {
            return Err(stale_resolution());
        }
        witnesses.push((directory.clone(), DiskWitness::from_metadata(meta)?));
    }
    Ok(witnesses)
}

fn parents_still_match(witnesses: &[(PathBuf, DiskWitness)]) -> bool {
    witnesses.iter().all(|(path, witness)| {
        std::fs::symlink_metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_dir)
            .and_then(|meta| DiskWitness::from_metadata(meta).ok())
            .is_some_and(|current| current == *witness)
    })
}

fn merge_identity(path: &Path) -> Result<Vec<u8>, GitError> {
    use std::io::Read as _;
    let (file, meta) = crate::file_tab::open_regular(path).map_err(|_| stale_resolution())?;
    let witness = DiskWitness::from_metadata(meta)?;
    let mut bytes = Vec::new();
    (&file)
        .take(129)
        .read_to_end(&mut bytes)
        .map_err(file_error)?;
    let oid = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
    if !matches!(oid.len(), 40 | 64)
        || !oid.iter().all(u8::is_ascii_hexdigit)
        || !witness.still_names(path)
    {
        return Err(stale_resolution());
    }
    Ok(bytes)
}

fn verified_file(
    path: &Path,
    identity: &ConflictIdentity,
    saved: &ResolutionBytes,
    allow_markers: bool,
) -> Result<DiskWitness, GitError> {
    use std::io::Read as _;
    let bytes = &saved.0.bytes;
    if bytes.len() as u64 > crate::file_tab::OPEN_LIMIT {
        return Err(stale_resolution());
    }
    let (file, meta) = crate::file_tab::open_regular(path).map_err(|_| stale_resolution())?;
    let witness = DiskWitness::from_metadata(meta)?;
    if witness.mode & 0o111 != identity.executable || witness.size != bytes.len() as u64 {
        return Err(stale_resolution());
    }
    let mut actual = Vec::new();
    (&file)
        .take(bytes.len() as u64 + 1)
        .read_to_end(&mut actual)
        .map_err(file_error)?;
    if actual.as_slice() != bytes.as_ref() || !witness.still_names(path) {
        return Err(stale_resolution());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| stale_resolution())?;
    if text.contains('\0') {
        return Err(stale_resolution());
    }
    if !allow_markers
        && crate::diff_tab::conflict::has_markers_at(
            text,
            identity.marker_width,
            &saved.0.marker_widths,
        )
    {
        return Err(GitError::Failed(
            "Conflict markers remain in the saved file.".into(),
        ));
    }
    Ok(witness)
}

/// Serialize shutdown with the short publication step. Git, filters, and
/// copying the index all finish before this gate is acquired.
static RESOLUTION_PUBLICATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
static RESOLUTION_STOPPING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static RESOLUTION_PREPARING: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub(super) fn resolution_stopping() -> bool {
    RESOLUTION_STOPPING.load(std::sync::atomic::Ordering::Acquire)
}

struct PreparingResolution;
impl PreparingResolution {
    fn start() -> Result<Self, GitError> {
        let _gate = RESOLUTION_PUBLICATION
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if resolution_stopping() {
            return Err(GitError::Failed("Guild is quitting.".into()));
        }
        RESOLUTION_PREPARING.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Ok(Self)
    }
}
impl Drop for PreparingResolution {
    fn drop(&mut self) {
        RESOLUTION_PREPARING.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

pub(crate) fn stop_resolution_publication() {
    let _gate = RESOLUTION_PUBLICATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    RESOLUTION_STOPPING.store(true, std::sync::atomic::Ordering::Release);
}

pub(crate) fn finish_resolution_shutdown() {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(140);
    while RESOLUTION_PREPARING.load(std::sync::atomic::Ordering::Acquire) != 0
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

struct ResolutionLock {
    path: PathBuf,
    file: std::fs::File,
}

impl ResolutionLock {
    fn acquire(index: &Path) -> Result<Self, GitError> {
        let mut path = index.as_os_str().to_owned();
        path.push(".lock");
        let path = PathBuf::from(path);
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(file_error)?;
        Ok(Self { path, file })
    }

    fn owns_path(&self) -> bool {
        use std::os::unix::fs::MetadataExt as _;
        self.file
            .metadata()
            .ok()
            .zip(std::fs::symlink_metadata(&self.path).ok())
            .is_some_and(|(file, path)| {
                path.is_file() && file.dev() == path.dev() && file.ino() == path.ino()
            })
    }
}

impl Drop for ResolutionLock {
    fn drop(&mut self) {
        if self.owns_path() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn index_entry_path(entry: &[u8]) -> Option<&[u8]> {
    entry.splitn(2, |&byte| byte == b'\t').nth(1)
}

fn index_records(entries: &[u8]) -> impl Iterator<Item = &[u8]> {
    entries
        .split(|&byte| byte == 0)
        .filter(|entry| !entry.is_empty())
}

fn verify_draft(original: &[u8], draft: &[u8], target: &[u8]) -> Result<(), GitError> {
    let other = |entry: &&[u8]| index_entry_path(entry) != Some(target);
    let mut target_entries = index_records(draft).filter(|entry| !other(entry));
    let target_entry = target_entries.next().unwrap_or_default();
    let mut header = target_entry
        .split(|&byte| byte == b'\t')
        .next()
        .unwrap_or_default()
        .split(|&byte| byte == b' ');
    if !matches!(header.next(), Some(b"100644" | b"100755"))
        || header.next().is_none()
        || header.next() != Some(b"0")
        || target_entries.next().is_some()
        || !index_records(original)
            .filter(other)
            .eq(index_records(draft).filter(other))
    {
        return Err(GitError::Failed(
            "Git did not stage only the reviewed path.".into(),
        ));
    }
    Ok(())
}

pub(super) fn write_resolution(
    root: &Path,
    write: &Write,
    path: &Path,
    identity: &ConflictIdentity,
    saved: &ResolutionBytes,
    allow_markers: bool,
) -> Result<Said, GitError> {
    let _preparing = PreparingResolution::start()?;
    let until = resolution_deadline();
    let index = git_path_before(root, "index", until)?;
    let merge_head = git_path_before(root, "MERGE_HEAD", until)?;
    let parent = index.parent().ok_or_else(stale_resolution)?;
    let original = DiskWitness::at(&index)?;
    if conflict_identity_before(root, path, until)? != *identity {
        return Err(stale_resolution());
    }
    let source = root.join(path);
    let parents = conflict_parents(root, path)?;
    let saved_file = verified_file(&source, identity, saved, allow_markers)?;

    // A private directory is on the same volume, and its index is never
    // mistaken for the externally visible lock file.
    let staging = tempfile::tempdir_in(parent).map_err(file_error)?;
    let draft = staging.path().join("index");
    let backup = staging.path().join("original");
    std::fs::copy(&index, &backup).map_err(file_error)?;
    std::fs::copy(&backup, &draft).map_err(file_error)?;
    if !original.still_names(&index) {
        return Err(stale_resolution());
    }

    let checkout = checkout_of(root).ok_or(GitError::NoRepository)?;
    let mut alternate = git_command();
    alternate.env("GIT_INDEX_FILE", &draft);
    let index_entries = || {
        run_before(
            &checkout,
            &["ls-files", "--stage", "--full-name", "-z"],
            Some(&alternate),
            Some(until),
        )
    };
    let original_entries = index_entries()?;
    let said = write_command(
        root,
        write,
        Some(DraftWrite {
            index: &draft,
            resolution_deadline: Some(until),
        }),
    )?;
    let target = index_records(&identity.entries)
        .next()
        .and_then(index_entry_path)
        .ok_or_else(stale_resolution)?;
    verify_draft(&original_entries, &index_entries()?, target)?;
    // Git applied exactly its usual check-in conversion, with the draft
    // index available for attribute fallback. The file witness spans that
    // read, including replacement or a write followed by a byte-for-byte revert.
    if verified_file(&source, identity, saved, allow_markers)? != saved_file
        || !parents_still_match(&parents)
    {
        return Err(stale_resolution());
    }
    for path in [&draft, &backup] {
        std::fs::File::open(path)
            .and_then(|file| file.sync_all())
            .map_err(file_error)?;
    }

    let _publishing = RESOLUTION_PUBLICATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if resolution_stopping() {
        return Err(GitError::Failed("Guild is quitting.".into()));
    }
    let lock = ResolutionLock::acquire(&index)?;
    let head_deadline =
        until.min(std::time::Instant::now() + std::time::Duration::from_millis(200));
    let current_head = || -> Result<bool, GitError> {
        let head = run_before(
            root,
            &["rev-parse", "--verify", "HEAD"],
            None,
            Some(head_deadline),
        )?;
        let branch = run_before(
            root,
            &["rev-parse", "--symbolic-full-name", "HEAD"],
            None,
            Some(head_deadline),
        )?;
        Ok(head == identity.head
            && String::from_utf8_lossy(&branch)
                .trim()
                .trim_start_matches("refs/heads/")
                == identity.branch)
    };
    if !current_head()?
        || !parents_still_match(&parents)
        || !original.still_names(&index)
        || !saved_file.still_names(&source)
        || merge_identity(&merge_head)? != identity.merge_head
        || !lock.owns_path()
    {
        return Err(stale_resolution());
    }
    // Publish only our draft. The live lock is never a rename source.
    let draft_witness = DiskWitness::at(&draft)?;
    std::fs::rename(&draft, &index).map_err(file_error)?;
    // Git's merge --quit and an editor can update their own files despite
    // index.lock. Bracket publication with checks, and restore the previous
    // index if those independent writes crossed it while our lock was held.
    if !current_head().unwrap_or(false)
        || !saved_file.still_names(&source)
        || !parents_still_match(&parents)
        || !merge_identity(&merge_head).is_ok_and(|head| head == identity.merge_head)
        || !lock.owns_path()
    {
        if lock.owns_path()
            && DiskWitness::at(&index).is_ok_and(|published| {
                published.device == draft_witness.device && published.inode == draft_witness.inode
            })
        {
            std::fs::rename(&backup, &index).map_err(file_error)?;
            return Err(stale_resolution());
        }
        return Err(GitError::Failed(
            "The Git index lock was lost during resolution. Refresh Changes and inspect the index."
                .into(),
        ));
    }
    Ok(said)
}

/// Ordinary staging checks the same index snapshot that its Git process
/// consumes. A concurrent Git writer invalidates the draft at publication.
pub(super) fn write_stage(root: &Path, write: &Write, paths: &[PathBuf]) -> Result<Said, GitError> {
    let _preparing = PreparingResolution::start()?;
    let until = resolution_deadline();
    let index = git_path_before(root, "index", until)?;
    let original = match std::fs::symlink_metadata(&index) {
        Ok(meta) if meta.is_file() => Some(DiskWitness::from_metadata(meta)?),
        Ok(_) => return Err(stale_resolution()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(file_error(err)),
    };
    let current = || match &original {
        Some(witness) => witness.still_names(&index),
        None => std::fs::symlink_metadata(&index)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
    };
    let parent = index.parent().ok_or_else(stale_resolution)?;
    let staging = tempfile::tempdir_in(parent).map_err(file_error)?;
    let draft = staging.path().join("index");
    if original.is_some() {
        std::fs::copy(&index, &draft).map_err(file_error)?;
        if !current() {
            return Err(stale_resolution());
        }
    }
    let mut alternate = git_command();
    alternate.env("GIT_INDEX_FILE", &draft);
    let checkout = checkout_of(root).ok_or(GitError::NoRepository)?;
    let entries = run_before(
        root,
        &["ls-files", "-u", "-z"],
        Some(&alternate),
        Some(until),
    )?;
    refuse_unmerged_stage(root, paths, &entries)?;
    let all_unmerged = || {
        run_before(
            &checkout,
            &["ls-files", "-u", "-z"],
            Some(&alternate),
            Some(resolution_deadline()),
        )
    };
    let unmerged = all_unmerged()?;
    let said = write_command(
        root,
        write,
        Some(DraftWrite {
            index: &draft,
            resolution_deadline: None,
        }),
    )?;
    if all_unmerged()? != unmerged {
        return Err(GitError::Failed(
            "Git changed unmerged paths during ordinary staging.".into(),
        ));
    }
    std::fs::File::open(&draft)
        .and_then(|file| file.sync_all())
        .map_err(file_error)?;
    let _publishing = RESOLUTION_PUBLICATION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if resolution_stopping() {
        return Err(GitError::Failed("Guild is quitting.".into()));
    }
    let lock = ResolutionLock::acquire(&index)?;
    if !current() || !lock.owns_path() {
        return Err(GitError::Failed(
            "The Git index changed. Retry staging after reviewing Changes.".into(),
        ));
    }
    std::fs::rename(&draft, &index).map_err(file_error)?;
    Ok(said)
}

fn refuse_unmerged_stage(root: &Path, paths: &[PathBuf], entries: &[u8]) -> Result<(), GitError> {
    use std::os::unix::ffi::OsStrExt as _;
    for path in paths {
        let path = if path.is_absolute() {
            path.strip_prefix(root)
                .map_err(|_| GitError::Failed("The path is outside the project.".into()))?
        } else {
            path
        };
        let mut relative = PathBuf::new();
        for component in path.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    if !relative.pop() {
                        return Err(GitError::Failed("The path is outside the project.".into()));
                    }
                }
                _ => relative.push(component),
            }
        }
        if index_records(entries)
            .filter_map(index_entry_path)
            .any(|entry| Path::new(std::ffi::OsStr::from_bytes(entry)).starts_with(&relative))
        {
            return Err(GitError::Failed(
                "Use Mark resolved for unmerged files.".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::write;

    fn conflict_identity(root: &Path, path: &Path) -> Result<ConflictIdentity, GitError> {
        open_conflict(root, path).map(|(identity, _)| identity)
    }

    #[test]
    fn resolving_a_merge_stages_only_the_reviewed_saved_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .current_dir(root)
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@example.invalid",
                ])
                .args(args)
                .output()
                .unwrap()
        };
        let ok = |args: &[&str]| {
            let out = git(args);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        let path = Path::new("config [1].txt");
        let file = root.join(path);
        ok(&["init", "-q", "-b", "main"]);
        std::fs::write(&file, "base\n").unwrap();
        std::fs::write(root.join("other.txt"), "base\n").unwrap();
        ok(&["add", "."]);
        ok(&["commit", "-qm", "base"]);
        ok(&["switch", "-qc", "topic"]);
        std::fs::write(&file, "incoming\n").unwrap();
        ok(&["commit", "-qam", "incoming"]);
        ok(&["switch", "-q", "main"]);
        std::fs::write(&file, "current\n").unwrap();
        ok(&["commit", "-qam", "current"]);
        assert_eq!(git(&["merge", "--no-edit", "topic"]).status.code(), Some(1));
        let merge_head = root.join(".git/MERGE_HEAD");
        let actual_merge = std::fs::read(&merge_head).unwrap();
        ok(&["tag", "MERGE_HEAD"]);
        ok(&["merge", "--quit"]);
        assert!(conflict_identity(root, path).is_err());
        std::fs::write(&merge_head, actual_merge).unwrap();
        ok(&["tag", "-d", "MERGE_HEAD"]);
        assert!(write(root, &Write::Stage(vec![PathBuf::from(".")])).is_err());
        assert!(!git(&["ls-files", "-u"]).stdout.is_empty());
        let identity = conflict_identity(root, path).unwrap();
        std::fs::write(root.join("other.txt"), "unstaged\n").unwrap();
        std::fs::write(&file, "reviewed\n").unwrap();
        let action = Write::ResolveConflict {
            path: path.to_owned(),
            identity,
            saved: b"reviewed\n".to_vec().into(),
            allow_markers: false,
        };
        let merge_head = root.join(".git/MERGE_HEAD");
        let merging = std::fs::read(&merge_head).unwrap();
        std::fs::write(&merge_head, git(&["rev-parse", "HEAD"]).stdout).unwrap();
        assert!(write(root, &action).is_err());
        assert!(!git(&["ls-files", "-u"]).stdout.is_empty());
        std::fs::write(&merge_head, merging).unwrap();
        std::fs::write(&file, "changed elsewhere\n").unwrap();
        assert!(write(root, &action).is_err());
        assert!(!git(&["ls-files", "-u"]).stdout.is_empty());

        use std::os::unix::fs::PermissionsExt as _;
        std::fs::write(&file, "reviewed\n").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode ^ 0o100)).unwrap();
        assert!(write(root, &action).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();

        // Git filters the reviewed input but the working path is replaced
        // before Git returns, with the same bytes on a different inode.
        std::fs::write(root.join(".git/info/attributes"), "*.txt filter=witness\n").unwrap();
        ok(&[
            "config",
            "filter.witness.clean",
            "cat; cp 'config [1].txt' .git/replacement && mv .git/replacement 'config [1].txt'",
        ]);
        assert!(write(root, &action).is_err());
        assert!(!git(&["ls-files", "-u"]).stdout.is_empty());

        // A stalled filter is bounded, without holding the real index lock.
        ok(&[
            "config",
            "filter.witness.clean",
            "test ! -e .git/index.lock || touch .git/held-live-lock; touch .git/filter-started; sleep 60; cat",
        ]);
        RESOLUTION_TIMEOUT_FOR_TEST
            .with(|timeout| timeout.set(Some(std::time::Duration::from_secs(3))));
        let timed_out = write(root, &action);
        RESOLUTION_TIMEOUT_FOR_TEST.with(|timeout| timeout.set(None));
        assert!(timed_out.unwrap_err().to_string().contains("timed out"));
        assert!(root.join(".git/filter-started").exists());
        assert!(!root.join(".git/held-live-lock").exists());
        assert!(!root.join(".git/index.lock").exists());
        assert!(!git(&["ls-files", "-u"]).stdout.is_empty());
        std::fs::remove_file(root.join(".git/info/attributes")).unwrap();

        // A draft add honors indexed attributes and never invalidates
        // the shared base of the live index. Its hook cannot stage siblings.
        std::fs::write(root.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
        ok(&["add", "--", ".gitattributes"]);
        std::fs::remove_file(root.join(".gitattributes")).unwrap();
        ok(&["config", "splitIndex.maxPercentChange", "0"]);
        ok(&["config", "splitIndex.sharedIndexExpire", "now"]);
        ok(&["update-index", "--split-index"]);
        let hook = root.join(".git/hooks/post-index-change");
        std::fs::write(&hook, "#!/bin/sh\ntouch .git/hook-ran\n").unwrap();
        std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        ok(&["config", "core.hooksPath", ".git/hooks"]);
        let action = Write::ResolveConflict {
            path: path.to_owned(),
            identity: conflict_identity(root, path).unwrap(),
            saved: b"reviewed\r\n".to_vec().into(),
            allow_markers: false,
        };
        std::fs::write(&file, "reviewed\r\n").unwrap();
        write(root, &action).unwrap();
        assert!(!root.join(".git/hook-ran").exists());
        assert!(!git(&["rev-parse", "--shared-index-path"]).stdout.is_empty());
        assert!(git(&["ls-files", "-u"]).stdout.is_empty());
        assert_eq!(git(&["show", ":config [1].txt"]).stdout, b"reviewed\n");
        assert_eq!(git(&["show", ":other.txt"]).stdout, b"base\n");
        assert!(write(root, &action).is_err());
    }

    #[test]
    fn ordinary_staging_preserves_a_conflict_published_during_its_filter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(root)
                .args(["-c", "core.hooksPath=/dev/null"])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("existing.txt"), "original\n").unwrap();
        git(&["add", "existing.txt"]);
        let oid = git(&["rev-parse", ":existing.txt"]);
        let oid = oid.trim();
        std::fs::write(root.join(".git/incoming-stages"), format!(
            "0 {}\texisting.txt\n100644 {oid} 1\texisting.txt\n100644 {oid} 2\texisting.txt\n100644 {oid} 3\texisting.txt\n",
            "0".repeat(oid.len())
        )).unwrap();
        std::fs::write(root.join(".git/info/attributes"), "new.txt filter=race\n").unwrap();
        git(&["config", "filter.race.required", "true"]);
        git(&[
            "config",
            "filter.race.clean",
            "cat && GIT_INDEX_FILE=.git/index git update-index --index-info < .git/incoming-stages",
        ]);
        std::fs::write(root.join("new.txt"), "new\n").unwrap();

        assert!(write(root, &Write::Stage(vec!["new.txt".into()])).is_err());
        assert_eq!(
            git(&["ls-files", "-u", "--", "existing.txt"])
                .lines()
                .count(),
            3
        );
        assert!(git(&["ls-files", "--", "new.txt"]).is_empty());
    }

    #[test]
    fn mixed_line_endings_keep_the_original_saved_bytes() {
        let raw: ResolutionBytes = b"first\r\nsecond\n".to_vec().into();
        assert!(raw.matches_editor("first\nsecond\n"));
        assert_eq!(&*raw.0.bytes, b"first\r\nsecond\n");
    }

    #[test]
    fn a_replaced_index_lock_is_neither_owned_nor_removed() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index");
        let lock = ResolutionLock::acquire(&index).unwrap();
        std::fs::remove_file(&lock.path).unwrap();
        let path = lock.path.clone();
        std::fs::write(&path, "another writer").unwrap();
        assert!(!lock.owns_path());
        drop(lock);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "another writer");
    }
}
