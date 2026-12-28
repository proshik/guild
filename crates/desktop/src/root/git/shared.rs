//! Shared reads have one publication epoch per physical repository.
use super::*;
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

type List = Result<(PathBuf, Vec<git::worktrees::Worktree>), GitError>;
pub(super) type ReadReply = (Counted, Option<List>);

pub(super) type Identity = Result<(PathBuf, PathBuf), GitError>;

struct Subscriber {
    worker: u64,
    common: Option<PathBuf>,
    checkout: Option<PathBuf>,
    identity: Option<mpsc::Receiver<Identity>>,
    requested: Option<Refresh>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Refresh {
    Files,
    Metadata,
    Force,
}

struct Active {
    representative: ProjectId,
    serial: u64,
    reply: mpsc::Receiver<ReadReply>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

#[derive(Default)]
struct Repository {
    members: Vec<ProjectId>,
    failed: HashSet<ProjectId>,
    preferred: Option<ProjectId>,
    first_reply: bool,
    retry_write: bool,
    retry_at: Option<Instant>,
    pending: Option<Refresh>,
    dirty: HashSet<PathBuf>,
    counted: Counted,
    active: Option<Active>,
    shown: HashSet<PathBuf>,
    unopened: HashMap<PathBuf, crate::watch::Watcher>,
    membership_changed: bool,
}

impl Repository {
    fn sync_watches(&mut self, subscribers: &HashMap<ProjectId, Subscriber>) {
        let opened: HashSet<_> = self
            .members
            .iter()
            .filter_map(|id| subscribers[id].checkout.as_ref())
            .collect();
        self.unopened
            .retain(|path, _| self.shown.contains(path) && !opened.contains(path));
        for path in &self.shown {
            if !opened.contains(path) {
                self.unopened
                    .entry(path.clone())
                    .or_insert_with(|| crate::watch::Watcher::start(path));
            }
        }
        self.membership_changed = false;
    }

    fn request(&mut self, kind: Refresh) {
        if kind == Refresh::Force {
            self.retry_write = true;
            self.retry_at = None;
        }
        if kind == Refresh::Force || self.active.is_none() {
            self.failed.clear();
            if let Some(active) = &self.active {
                active.cancelled.store(true, Ordering::Release);
            }
        }
        self.pending = self.pending.max(Some(kind));
    }
}

#[derive(Default)]
pub(crate) struct Coordinator {
    subscribers: HashMap<ProjectId, Subscriber>,
    repositories: HashMap<PathBuf, Repository>,
}

impl Coordinator {
    #[cfg(test)]
    pub fn request(&mut self, workers: &StatusWorkers, full: impl Fn(ProjectId) -> bool) {
        self.sync(workers);
        for (id, subscriber) in &mut self.subscribers {
            let kind = if full(*id) {
                Refresh::Force
            } else {
                Refresh::Metadata
            };
            subscriber.requested = subscriber.requested.max(Some(kind));
        }
    }

    pub fn request_project(&mut self, project: ProjectId) {
        if let Some(s) = self.subscribers.get_mut(&project) {
            s.requested = Some(Refresh::Force);
        }
    }

    pub fn changed(&mut self, project: ProjectId, metadata: bool) {
        if let Some(s) = self.subscribers.get_mut(&project) {
            let kind = if metadata {
                Refresh::Metadata
            } else {
                Refresh::Files
            };
            s.requested = s.requested.max(Some(kind));
        }
    }

    pub fn rediscover(&mut self, project: ProjectId) {
        self.subscribers.remove(&project);
    }

    fn sync(&mut self, workers: &StatusWorkers) {
        self.subscribers
            .retain(|id, s| workers.get(id).is_some_and(|w| w.serial == s.worker));
        for (id, worker) in workers {
            self.subscribers.entry(*id).or_insert_with(|| Subscriber {
                worker: worker.serial,
                common: None,
                checkout: None,
                identity: worker.opening.take(),
                requested: Some(Refresh::Metadata),
            });
        }
        self.repositories.retain(|common, repo| {
            let before = repo.members.len();
            repo.members.retain(|id| {
                self.subscribers.get(id).and_then(|s| s.common.as_ref()) == Some(common)
            });
            repo.membership_changed |= repo.members.len() != before;
            if let Some(active) = &repo.active
                && (!repo.members.contains(&active.representative)
                    || workers[&active.representative].serial != active.serial)
            {
                repo.request(Refresh::Force);
            }
            !repo.members.is_empty()
        });
    }

    pub(crate) fn discovering(&self, project: ProjectId) -> bool {
        self.subscribers.get(&project).is_some_and(|s| {
            s.identity.is_some()
                || s.common
                    .as_ref()
                    .and_then(|key| self.repositories.get(key))
                    .is_some_and(|repo| repo.preferred.is_none() && repo.active.is_some())
        })
    }

    pub(crate) fn opening_skip(
        &self,
        common: &Path,
        project: ProjectId,
    ) -> Option<git::auto_ff::OpeningSkip> {
        let repo = self.repositories.get(common)?;
        (repo.first_reply && repo.preferred == Some(project) && repo.active.is_none())
            .then(|| repo.counted.opening_skip.clone())
            .flatten()
    }

    pub fn poll(&mut self, workers: &StatusWorkers) -> Vec<(Vec<ProjectId>, List)> {
        self.sync(workers);
        let mut answers = Vec::new();
        for (id, s) in &mut self.subscribers {
            if s.common.is_none() && s.identity.is_none() && s.requested.is_some() {
                let (tx, rx) = mpsc::channel();
                let _ = workers[id].asks.send(Ask::Common(tx));
                s.identity = Some(rx);
            }
            if let Some(rx) = &s.identity {
                match rx.try_recv() {
                    Ok(Ok((common, checkout))) => {
                        let repo = self.repositories.entry(common.clone()).or_default();
                        repo.members.push(*id);
                        repo.membership_changed = true;
                        s.checkout = Some(checkout);
                        s.common = Some(common);
                        s.identity = None;
                    }
                    Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                        s.identity = None;
                        s.requested = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some(common) = &s.common
                && let Some(kind) = s.requested.take()
            {
                let repo = self.repositories.get_mut(common).unwrap();
                if kind == Refresh::Files {
                    repo.dirty.insert(workers[id].path.clone());
                }
                repo.request(kind);
            }
        }
        for (common, repo) in &mut self.repositories {
            repo.first_reply = false;
            if repo.membership_changed {
                repo.sync_watches(&self.subscribers);
            }
            let mut changed = None;
            for (path, watch) in &repo.unopened {
                if let Some(batch) = watch.try_recv() {
                    // A common-dir rearm is already covered by opened roots.
                    // Only the checkout itself can disappear without a Git event.
                    if batch.checkout_changed {
                        changed = Some(Refresh::Metadata);
                    } else {
                        repo.dirty.insert(path.clone());
                        changed.get_or_insert(Refresh::Files);
                    }
                }
            }
            if let Some(kind) = changed {
                repo.request(kind);
            }
            if let Some(at) = repo.retry_at {
                if Instant::now() < at {
                    continue;
                }
                repo.retry_at = None;
                repo.failed.clear();
            }
            if let Some(active) = &repo.active {
                let reply = match active.reply.try_recv() {
                    Ok(reply) => reply,
                    Err(mpsc::TryRecvError::Disconnected) => (
                        Counted::default(),
                        Some(Err(GitError::Failed("Git list worker stopped".into()))),
                    ),
                    Err(mpsc::TryRecvError::Empty) => continue,
                };
                if !active.cancelled.load(Ordering::Acquire) {
                    let (counted, result) = reply;
                    repo.counted = counted;
                    if result.as_ref().is_some_and(Result::is_err) {
                        repo.counted.enriched.clear();
                        repo.failed.insert(active.representative);
                        repo.pending = Some(Refresh::Metadata);
                    } else {
                        repo.retry_write = false;
                        repo.first_reply = repo.preferred.is_none();
                        repo.preferred = Some(active.representative);
                        if let Some(result) = result {
                            if let Ok((_, list)) = &result {
                                repo.shown = list
                                    .iter()
                                    // A temporarily missing directory can return without
                                    // touching the common directory or the gitdir file.
                                    .filter(|w| {
                                        w.shown()
                                            || (w.prunable && repo.unopened.contains_key(&w.path))
                                    })
                                    .map(|w| w.path.clone())
                                    .collect();
                                repo.sync_watches(&self.subscribers);
                            }
                            answers.push((repo.members.clone(), result));
                        }
                    }
                }
                repo.active = None;
            }
            let Some(kind) = repo.pending.take() else {
                continue;
            };
            let eligible = |id: &ProjectId| !repo.failed.contains(id) && repo.members.contains(id);
            let Some(id) = repo.preferred.filter(eligible).or_else(|| {
                repo.members
                    .iter()
                    .copied()
                    .find(|id| !repo.failed.contains(id))
            }) else {
                // A write holds Forge and CLI settlement until a fresh list.
                // Retry once after exhausting siblings, never poll forever.
                if std::mem::take(&mut repo.retry_write) {
                    repo.retry_at = Some(Instant::now() + Duration::from_millis(250));
                    repo.pending = Some(Refresh::Metadata);
                }
                continue;
            };
            let (tx, rx) = mpsc::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let mut counted = std::mem::take(&mut repo.counted);
            counted.common = Some(common.clone());
            let dirty = std::mem::take(&mut repo.dirty);
            let _ = workers[&id].asks.send(Ask::SharedWorktrees {
                counted,
                dirty,
                files_only: kind == Refresh::Files,
                cancelled: cancelled.clone(),
                reply: tx,
            });
            repo.active = Some(Active {
                representative: id,
                serial: workers[&id].serial,
                reply: rx,
                cancelled,
            });
        }
        answers
    }
    #[cfg(test)]
    pub fn retained(&self) -> (usize, usize) {
        (self.subscribers.len(), self.repositories.len())
    }
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        self.subscribers
            .values()
            .all(|s| s.identity.is_none() && s.requested.is_none())
            && self
                .repositories
                .values()
                .all(|r| r.active.is_none() && r.pending.is_none())
    }
}
