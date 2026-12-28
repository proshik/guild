//! One native stream shares roots and Git directories. Each subscriber has
//! one pending batch; the watch owner never blocks the window on registration.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{LazyLock, Weak};
use std::time::{Duration, Instant};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::event::{CreateKind, RemoveKind};
use notify::{EventKind, RecursiveMode, Watcher as _};

/// How long events are collected before the window hears of them. A
/// `cargo build` writes hundreds of files a second; the window wants to
/// hear "target changed" ten times a second at most, and not at all when
/// `target` is ignored.
pub const LATENCY: Duration = Duration::from_millis(100);

/// What changed on disk since the last batch, coalesced.
#[derive(Debug, Clone)]
pub struct Batch {
    ignore: Gitignore,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    /// Something under `.git` that changes what `git status` says moved:
    /// `HEAD`, the index, a ref. Not named as a file — the window has no
    /// tab for it — but said, so that the marks are asked for again.
    pub(crate) git: bool,
    pub(crate) topology: bool,
    pub(crate) rediscover: bool,
    pub(crate) checkout_changed: bool,
    pub(crate) rescan: bool,
    dependencies: bool,
}

impl Batch {
    /// An empty batch, dropping whatever the rules ignore.
    pub fn new(ignore: &Gitignore) -> Self {
        Self {
            ignore: ignore.clone(),
            directories: Vec::new(),
            files: Vec::new(),
            git: false,
            topology: false,
            rediscover: false,
            checkout_changed: false,
            rescan: false,
            dependencies: false,
        }
    }

    /// Whether a path under `.git` is one of the few that change what
    /// `git status` says: `HEAD` and the index — a commit, a `git add` —
    /// the refs, and the two heads a merge leaves. Everything else under
    /// `.git` — objects, logs, the index's lock — is noise. `None` for a
    /// path not under `.git` at all.
    fn git_change(path: &Path) -> Option<bool> {
        let mut parts = path.components();
        if parts.next()?.as_os_str() != ".git" {
            return None;
        }
        let inside: PathBuf = parts.collect();
        let name = inside.as_os_str().to_string_lossy();
        Some(
            matches!(
                name.as_ref(),
                "" | "HEAD"
                    | "index"
                    | "ORIG_HEAD"
                    | "MERGE_HEAD"
                    | "packed-refs"
                    | "reftable/tables.list"
                    | "config"
                    | "config.worktree"
                    | "gitdir"
                    | "locked"
                    | "commondir"
            ) || inside.starts_with("refs") && inside.extension().is_none_or(|ext| ext != "lock")
                || inside.starts_with("worktrees")
                    && (inside.components().count() <= 2
                        || inside.ends_with("reftable/tables.list")
                        || matches!(
                            inside.file_name().and_then(|n| n.to_str()),
                            Some("locked" | "gitdir" | "HEAD" | "commondir" | "config.worktree")
                        )),
        )
    }

    fn note_git(&mut self, path: &Path) -> bool {
        match Self::git_change(path) {
            Some(matters) => {
                self.rediscover |= path == Path::new(".git") || path == Path::new(".git/commondir");
                if path.starts_with(".git/worktrees")
                    || matches!(path.to_str(), Some(".git/gitdir" | ".git/locked"))
                {
                    self.topology |= matters;
                } else {
                    self.git |= matters;
                }
                true
            }
            None => false,
        }
    }

    /// Whether something under `.git` moved that changes the marks.
    pub fn git(&self) -> bool {
        self.git || self.topology
    }

    /// A file changed, appeared or went. Its directory is what the tree
    /// re-reads; the file itself is what an open tab compares itself to.
    pub fn push(&mut self, path: &Path) {
        if self.note_git(path) || self.under_ignored(path) {
            return;
        }
        if let Some(parent) = path.parent() {
            self.note_directory(parent);
        }
        if !self.files.iter().any(|known| known == path) {
            self.files.push(path.to_path_buf());
        }
    }

    /// A directory appeared or went: an event on its parent, whose
    /// listing is what changed. A directory is nothing a tab shows.
    pub fn push_directory(&mut self, path: &Path) {
        if self.note_git(path) || self.under_ignored(path) {
            return;
        }
        if let Some(parent) = path.parent() {
            self.note_directory(parent);
        }
    }

    fn note_directory(&mut self, dir: &Path) {
        if !self.directories.iter().any(|known| known == dir) {
            self.directories.push(dir.to_path_buf());
        }
    }

    /// Under an ignored directory — not ignored itself. `target`
    /// appearing is a change to the root's listing, where the tree shows
    /// it dimmed; what happens inside it afterwards is nobody's news.
    /// And an ignored *file* open in a tab still has to reload.
    fn under_ignored(&self, path: &Path) -> bool {
        path.parent().is_some_and(|parent| {
            !parent.as_os_str().is_empty()
                && self
                    .ignore
                    .matched_path_or_any_parents(parent, true)
                    .is_ignore()
        })
    }

    /// The directories touched, in order of first appearance, relative
    /// to the root. The root itself is the empty path.
    pub fn directories(&self) -> &[PathBuf] {
        &self.directories
    }

    /// The files touched, in the same order and the same terms.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Nothing the window needs to hear.
    pub fn is_empty(&self) -> bool {
        !self.rescan
            && self.directories.is_empty()
            && self.files.is_empty()
            && !self.git()
            && !self.dependencies
    }

    /// Whether this batch invalidates dependency discovery, including exact
    /// Go inputs outside the project or below an ignored vendor directory.
    pub fn dependencies(&self) -> bool {
        self.dependencies
            || self.files.iter().any(|file| {
                crate::deps::Stack::ALL
                    .iter()
                    .any(|stack| stack.watched().iter().any(|name| file.ends_with(name)))
            })
    }
}

/// The rules the watcher drops events by: the root's own `.gitignore`,
/// `.git`, and `.guild` — what Guild writes there is never news.
fn rules(root: &Path) -> Gitignore {
    let mut builder = GitignoreBuilder::new(root);
    let file = root.join(".gitignore");
    if file.is_file() {
        builder.add(&file);
    }
    for own in [".git/", ".guild/"] {
        let _ = builder.add_line(None, own);
    }
    builder.build().unwrap_or_else(|_| Gitignore::empty())
}

/// A small snapshot of build metadata, read on background threads only.
/// Content comparisons also catch atomic replacements and equal-size writes;
/// no recursive walk of vendor or dependency caches is needed.
#[derive(Debug)]
pub struct DependencyInputs {
    files: Vec<(PathBuf, Result<Vec<u8>, std::io::ErrorKind>)>,
}

impl DependencyInputs {
    pub fn read(paths: Vec<PathBuf>) -> Self {
        Self {
            files: paths
                .into_iter()
                .map(|path| {
                    let bytes = std::fs::read(&path).map_err(|err| err.kind());
                    (path, bytes)
                })
                .collect(),
        }
    }

    fn changed(&mut self) -> bool {
        let mut changed = false;
        for (path, before) in &mut self.files {
            let now = std::fs::read(path).map_err(|err| err.kind());
            changed |= *before != now;
            *before = now;
        }
        changed
    }
}

pub struct Watcher {
    batches: mpsc::Receiver<Batch>,
    ready: Arc<AtomicBool>,
    pub(crate) initial_read: Arc<AtomicBool>,
    dependency_inputs: mpsc::Sender<DependencyInputs>,
}

struct Registration {
    initial_read: Arc<AtomicBool>,
    path: PathBuf,
    git: bool,
    ready: Weak<AtomicBool>,
    batches: mpsc::SyncSender<Batch>,
    inputs: mpsc::Receiver<DependencyInputs>,
}

static SERVICE: LazyLock<mpsc::Sender<Registration>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    if let Err(err) = std::thread::Builder::new()
        .name("guild-watch".into())
        .spawn(move || run(rx))
    {
        tracing::warn!(%err, "could not start file observation");
    }
    tx
});

impl Watcher {
    pub fn start(root: &Path) -> Self {
        Self::register(root, true, true)
    }
    pub(crate) fn before_git(root: &Path) -> Self {
        Self::register(root, true, false)
    }
    pub fn start_without_git(root: &Path) -> Self {
        Self::register(root, false, true)
    }
    fn register(root: &Path, git: bool, already_read: bool) -> Self {
        let (send, batches) = mpsc::sync_channel(1);
        let (dependency_inputs, inputs) = mpsc::channel();
        let ready = Arc::new(AtomicBool::new(false));
        let initial_read = Arc::new(AtomicBool::new(already_read));
        let _ = SERVICE.send(Registration {
            initial_read: initial_read.clone(),
            path: root.into(),
            git,
            ready: Arc::downgrade(&ready),
            batches: send,
            inputs,
        });
        Self {
            initial_read,
            batches,
            ready,
            dependency_inputs,
        }
    }
    pub fn track_dependencies(&self, inputs: DependencyInputs) {
        let _ = self.dependency_inputs.send(inputs);
    }
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
    pub fn try_recv(&self) -> Option<Batch> {
        self.batches.try_recv().ok()
    }
}

#[derive(PartialEq, Eq, Clone)]
struct GitDirs {
    private: PathBuf,
    common: PathBuf,
}

impl GitDirs {
    fn find(root: &Path) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let private = crate::git::git_dir(root)?.canonicalize().ok()?;
        let common = match std::fs::read(private.join("commondir")) {
            Ok(bytes) => private
                .join(std::ffi::OsStr::from_bytes(
                    bytes.strip_suffix(b"\n").unwrap_or(&bytes),
                ))
                .canonicalize()
                .ok()?,
            Err(_) => private.clone(),
        };
        Some(Self { private, common })
    }

    fn relative(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(rest) = path.strip_prefix(&self.private) {
            return Some(Path::new(".git").join(rest));
        }
        let rest = path.strip_prefix(&self.common).ok()?;
        if rest.starts_with("refs")
            || rest == Path::new("reftable/tables.list")
            || rest.starts_with("worktrees")
            || matches!(rest.to_str(), Some("config" | "HEAD" | "packed-refs"))
        {
            return Some(Path::new(".git").join(rest));
        }
        None
    }
}

struct Subscription {
    registration: Registration,
    root: PathBuf,
    dirs: Option<GitDirs>,
    batch: Batch,
    dependencies: Option<DependencyInputs>,
    check: Instant,
    private_stamp: u64,
    identity: Option<(u64, u64)>,
    retry_at: Option<Instant>,
    tree_gap: bool,
    lost: bool,
}

fn stamp(path: &Path, hash: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    use std::os::unix::fs::MetadataExt;
    path.hash(hash);
    if let Ok(meta) = path.symlink_metadata() {
        (
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        )
            .hash(hash);
    }
}

fn local_stamp(dirs: &Option<GitDirs>) -> u64 {
    use std::hash::Hasher;
    let mut hash = std::hash::DefaultHasher::new();
    if let Some(dirs) = dirs {
        for file in [
            "HEAD",
            "index",
            "config.worktree",
            "MERGE_HEAD",
            "reftable/tables.list",
        ] {
            stamp(&dirs.private.join(file), &mut hash);
        }
    }
    hash.finish()
}

// Native events are primary. Reconciliation yields even inside one repository;
// sorting all the entries of a wide directory would defeat the slice limit.
struct SharedScan {
    refs: ignore::Walk,
    linked: Option<std::fs::ReadDir>,
    hash: u64,
}

impl SharedScan {
    fn new(common: &Path) -> Self {
        use std::hash::Hasher;
        let mut hash = std::hash::DefaultHasher::new();
        for name in ["HEAD", "config", "packed-refs", "reftable/tables.list"] {
            stamp(&common.join(name), &mut hash);
        }
        Self {
            refs: ignore::WalkBuilder::new(common.join("refs"))
                .standard_filters(false)
                .build(),
            linked: std::fs::read_dir(common.join("worktrees")).ok(),
            hash: hash.finish(),
        }
    }

    fn step(&mut self) -> Option<u64> {
        use std::hash::Hasher;
        for _ in 0..128 {
            let mut part = std::hash::DefaultHasher::new();
            if let Some(entry) = self.refs.next() {
                let Ok(entry) = entry else { continue };
                if !entry.file_type().is_some_and(|t| t.is_file())
                    || entry.path().extension().is_some_and(|ext| ext == "lock")
                {
                    continue;
                }
                stamp(entry.path(), &mut part);
            } else if let Some(entry) = self.linked.as_mut().and_then(Iterator::next) {
                let Ok(entry) = entry else { continue };
                for name in [
                    "HEAD",
                    "gitdir",
                    "locked",
                    "config.worktree",
                    "reftable/tables.list",
                ] {
                    stamp(&entry.path().join(name), &mut part);
                }
            } else {
                return Some(self.hash);
            }
            self.hash = self.hash.wrapping_add(part.finish());
        }
        None
    }
}

fn directory_id(root: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let metadata = root.metadata().ok()?;
    metadata.is_dir().then(|| (metadata.dev(), metadata.ino()))
}

impl Subscription {
    fn new(registration: Registration) -> Self {
        let root = registration
            .path
            .canonicalize()
            .unwrap_or_else(|_| registration.path.clone());
        let dirs = registration.git.then(|| GitDirs::find(&root)).flatten();
        let private_stamp = local_stamp(&dirs);
        let mut batch = Batch::new(&rules(&root));
        let identity = directory_id(&root);
        // The checkout might already be gone by the time registration runs.
        if registration.git && identity.is_none() {
            batch.checkout_changed = true;
            batch.rediscover = true;
            batch.git = true;
        }
        Self {
            registration,
            identity,
            retry_at: None,
            root,
            dirs,
            private_stamp,
            batch,
            dependencies: None,
            check: Instant::now(),
            tree_gap: false,
            lost: false,
        }
    }

    fn repair(&mut self) {
        if std::mem::take(&mut self.tree_gap) {
            self.batch.rescan = true;
        }
        if std::mem::take(&mut self.lost) {
            self.batch.rescan = true;
            self.batch.git |= self.registration.git;
            self.batch.note_directory(Path::new(""));
        }
    }

    fn event(&mut self, path: &Path, kind: EventKind) {
        if let Some(relative) = self.dirs.as_ref().and_then(|dirs| dirs.relative(path)) {
            self.batch.note_git(&relative);
            return;
        }
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return;
        };
        if relative.starts_with(".guild") {
            return;
        }
        if relative.as_os_str().is_empty() {
            self.lost = true;
            return;
        }
        self.batch.checkout_changed |= relative == Path::new(".git");
        if self.batch.note_git(relative) || self.batch.under_ignored(relative) {
            return;
        }
        // Leave room for the file, its parent and the repair's root marker.
        if self.batch.files.len() + self.batch.directories.len() + 3 > 2048 {
            self.lost = true;
            return;
        }
        if matches!(
            kind,
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder)
        ) || path.is_dir()
        {
            self.batch.push_directory(relative);
        } else {
            self.batch.push(relative);
        }
    }

    fn publish(&mut self) {
        while let Ok(mut inputs) = self.registration.inputs.try_recv() {
            self.batch.dependencies |= inputs.changed();
            self.dependencies = Some(inputs);
        }
        if Instant::now() >= self.check {
            self.batch.dependencies |= self
                .dependencies
                .as_mut()
                .is_some_and(DependencyInputs::changed);
            self.check = Instant::now() + Duration::from_secs(1);
        }
        if self.batch.is_empty() {
            return;
        }
        let fresh = Batch::new(&self.batch.ignore);
        let send = std::mem::replace(&mut self.batch, fresh);
        if let Err(mpsc::TrySendError::Full(batch)) = self.registration.batches.try_send(send) {
            self.batch = batch;
        }
    }
}

type Events = mpsc::SyncSender<notify::Result<notify::Event>>;
fn arm(
    roots: &mut [Subscription],
    events: Events,
    lost: Arc<AtomicBool>,
) -> notify::Result<notify::RecommendedWatcher> {
    let mut watcher = notify::recommended_watcher(move |event| {
        if events.try_send(event).is_err() {
            lost.store(true, Ordering::Release);
        }
    })?;
    let mut paths = watcher.paths_mut();
    let mut watched = HashMap::new();
    let mut registered = Vec::new();
    for root in roots.iter() {
        let mut ok = root.identity.is_some();
        for path in std::iter::once(&root.root).chain(root.dirs.iter().map(|d| &d.common)) {
            ok &= *watched.entry(path).or_insert_with(|| {
                if path.to_str().is_none() || !path.is_dir() {
                    return false;
                }
                match paths.add(path, RecursiveMode::Recursive) {
                    Ok(_) => true,
                    Err(err) => {
                        tracing::warn!(%err,"directory is not watched");
                        false
                    }
                }
            });
        }
        registered.push(ok);
    }
    paths.commit()?;
    for (s, ok) in roots.iter_mut().zip(registered) {
        if let Some(ready) = s.registration.ready.upgrade() {
            if ok && !ready.swap(true, Ordering::AcqRel) {
                // Edits between the initial snapshot and native registration
                // have no event. Admit this repair through the rotating budget.
                if s.registration.initial_read.load(Ordering::SeqCst) {
                    s.lost = true;
                } else {
                    s.tree_gap = true;
                }
            } else if !ok {
                ready.store(false, Ordering::Release);
            }
        }
        s.retry_at =
            (!ok && s.identity.is_some()).then(|| Instant::now() + Duration::from_secs(10));
    }
    Ok(watcher)
}

fn run(registrations: mpsc::Receiver<Registration>) {
    let (tx, rx) = mpsc::sync_channel::<notify::Result<notify::Event>>(4096);
    let lost = Arc::new(AtomicBool::new(false));
    let mut roots = Vec::<Subscription>::new();
    let mut platform = None;
    let mut repositories = VecDeque::new();
    let mut stamps = HashMap::<PathBuf, Option<u64>>::new();
    let mut scanning = VecDeque::<(PathBuf, SharedScan)>::new();
    let mut routes: HashMap<PathBuf, Vec<usize>> = HashMap::new();
    let mut cursor = 0;
    let mut rearm = false;
    let mut next_round = Instant::now();
    loop {
        if roots.is_empty() {
            drop(platform.take());
            let Ok(registration) = registrations.recv() else {
                return;
            };
            roots.push(Subscription::new(registration));
            rearm = true;
        }
        let until = Instant::now() + LATENCY;
        while let Some(left) = until.checked_duration_since(Instant::now()) {
            let Ok(result) = rx.recv_timeout(left) else {
                break;
            };
            match result {
                Ok(event) if !event.need_rescan() => {
                    if matches!(event.kind, EventKind::Access(_)) {
                        continue;
                    }
                    for path in &event.paths {
                        for prefix in path.ancestors() {
                            if let Some(indices) = routes.get(prefix) {
                                for &index in indices {
                                    roots[index].event(path, event.kind);
                                }
                            }
                        }
                    }
                }
                _ => lost.store(true, Ordering::Release),
            }
        }
        let before = roots.len();
        roots.retain(|r| r.registration.ready.strong_count() > 0);
        rearm |= before != roots.len();
        for registration in registrations.try_iter() {
            if registration.ready.strong_count() == 0 {
                continue;
            }
            roots.push(Subscription::new(registration));
            rearm = true;
        }
        if lost.swap(false, Ordering::AcqRel) {
            for s in &mut roots {
                s.lost = true;
            }
        }
        for _ in 0..roots.len().min(4) {
            cursor %= roots.len();
            let s = &mut roots[cursor];
            cursor += 1;
            s.repair();
            let root = s
                .registration
                .path
                .canonicalize()
                .unwrap_or_else(|_| s.registration.path.clone());
            let dirs = s.registration.git.then(|| GitDirs::find(&root)).flatten();
            let identity = directory_id(&root);
            if s.retry_at.is_some_and(|at| Instant::now() >= at) {
                rearm = true;
            }
            if dirs != s.dirs || root != s.root || identity != s.identity {
                s.batch.checkout_changed |= root != s.root || identity != s.identity;
                s.identity = identity;
                s.batch.ignore = rules(&root);
                s.lost = true;
                if let Some(ready) = s.registration.ready.upgrade() {
                    ready.store(false, Ordering::Release);
                }
                s.root = root;
                s.dirs = dirs;
                s.batch.rediscover = s.registration.git;
                s.batch.git = s.registration.git;
                rearm = true;
            }
            let stamp = local_stamp(&s.dirs);
            if stamp != s.private_stamp {
                s.batch.git = true;
                s.private_stamp = stamp;
            }
        }
        if rearm {
            routes.clear();
            let mut commons = HashSet::new();
            for (index, s) in roots.iter().enumerate() {
                routes.entry(s.root.clone()).or_default().push(index);
                if let Some(dirs) = &s.dirs {
                    commons.insert(dirs.common.clone());
                    if !dirs.common.starts_with(&s.root) {
                        routes.entry(dirs.common.clone()).or_default().push(index);
                    }
                }
            }
            stamps.retain(|key, _| commons.contains(key));
            repositories.retain(|key| commons.contains(key));
            scanning.retain(|(key, _)| commons.contains(key));
            for common in commons {
                stamps.entry(common).or_insert_with_key(|key| {
                    repositories.push_back(key.clone());
                    None
                });
            }
            if !roots.is_empty() {
                match arm(&mut roots, tx.clone(), lost.clone()) {
                    Ok(next) => {
                        platform = Some(next);
                        rearm = false;
                    }
                    Err(err) => tracing::warn!(%err,"watch registration failed"),
                }
            }
        }
        if Instant::now() >= next_round
            && scanning.len() < 4
            && let Some(common) = repositories.pop_front()
        {
            next_round = Instant::now() + Duration::from_secs(3) / stamps.len() as u32;
            let scan = SharedScan::new(&common);
            scanning.push_back((common, scan));
        }
        if let Some((common, mut scan)) = scanning.pop_front() {
            if let Some(stamp) = scan.step() {
                if stamps
                    .insert(common.clone(), Some(stamp))
                    .flatten()
                    .is_some_and(|before| before != stamp)
                {
                    for s in &mut roots {
                        if s.dirs.as_ref().is_some_and(|d| d.common == common) {
                            s.batch.git = true;
                        }
                    }
                }
                repositories.push_back(common);
            } else {
                scanning.push_back((common, scan));
            }
        }
        for s in &mut roots {
            s.publish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_full_channel_keeps_the_overflow_repair_within_the_path_budget() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (batches, rx) = mpsc::sync_channel(1);
        let mut sub = Subscription::new(Registration {
            path: root.clone(),
            git: true,
            initial_read: Arc::new(AtomicBool::new(true)),
            ready: Weak::new(),
            batches,
            inputs: mpsc::channel().1,
        });
        sub.event(&root.join("first"), EventKind::Any);
        sub.publish();
        for i in 0..2046 {
            sub.event(&root.join(format!("file-{i}")), EventKind::Any);
        }
        sub.event(&root.join("another/last"), EventKind::Any);
        sub.publish();
        assert!(sub.batch.files.len() + sub.batch.directories.len() <= 2048);
        assert!(sub.lost);
        sub.repair();
        sub.publish();
        assert!(
            rx.try_recv()
                .unwrap()
                .files()
                .contains(&PathBuf::from("first"))
        );
        sub.publish();
        let repair = rx.try_recv().unwrap();
        assert!(repair.rescan && repair.git());
        assert!(repair.files().len() + repair.directories().len() <= 2048);
        assert!(repair.directories().contains(&PathBuf::new()));
        sub.repair();
        sub.publish();
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn registration_before_the_first_git_read_only_repairs_the_file_tree() {
        let dir = tempfile::tempdir().unwrap();
        let watch = Watcher::before_git(dir.path());
        let batch = watch.batches.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(batch.rescan);
        assert!(
            !batch.git() && batch.directories().is_empty(),
            "duplicated the pending initial Git read"
        );
    }

    #[test]
    fn reftable_publication_reaches_linked_roots_and_the_fallback_scan() {
        let base = tempfile::tempdir().unwrap();
        let common = base.path().join(".git");
        let private = common.join("worktrees/other");
        let dirs = GitDirs {
            private,
            common: common.clone(),
        };
        let manifest = common.join("reftable/tables.list");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(&manifest, "first.ref\n").unwrap();
        let before = SharedScan::new(&common).step().unwrap();
        std::fs::write(&manifest, "first.ref\nsecond.ref\n").unwrap();
        assert_ne!(before, SharedScan::new(&common).step().unwrap());
        let mut batch = Batch::new(&rules(base.path()));
        batch.push(&dirs.relative(&manifest).expect("shared ref storage"));
        assert!(batch.git());
    }

    #[test]
    fn a_large_ref_tree_yields_before_it_can_hold_up_another_registration() {
        let base = tempfile::tempdir().unwrap();
        let common = base.path().join(".git");
        std::fs::create_dir_all(common.join("refs/heads")).unwrap();
        for n in 0..1024 {
            std::fs::write(common.join(format!("refs/heads/r-{n}")), b"one").unwrap();
        }
        let stamp = || {
            let mut scan = SharedScan::new(&common);
            assert!(
                scan.step().is_none(),
                "a single tick exhausted all 1024 refs"
            );
            (0..20)
                .find_map(|_| scan.step())
                .expect("audit made no progress")
        };
        let before = stamp();
        assert_eq!(before, stamp());
        std::fs::write(common.join("refs/heads/r-1023"), b"changed").unwrap();
        assert_ne!(before, stamp());
    }
}
