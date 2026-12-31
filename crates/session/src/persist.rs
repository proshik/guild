//! Where the desk is written, and why it is written in two places.
//!
//! In memory a desk is one thing: projects and every session in them,
//! which is what the window addresses. On disk it is not, and the reason is
//! ownership rather than tidiness.
//!
//! A session belongs to a project, and a project is a directory. While every
//! project's sessions lived in one global file, that file was the place all
//! work accumulated — and closing a project had to throw its sessions away,
//! because there was nowhere else to put them. That is exactly the bug this
//! answers: a project reopened came back empty.
//!
//! So the global file keeps what is global — which directories are open,
//! which were recent, which one was last looked at — and each project keeps
//! its own sessions beside itself, in `<project>/.guild/`.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use crate::desk::Desk;
use crate::project_state;
use crate::store::{Store, StoreError};
use crate::workspace::Seat;
use crate::{ProjectId, WorkspaceId, project_group::ProjectGroupId};

/// Read a desk from the global file and every project beside it.
///
/// **Migration is a side effect of reading.** A global file in the old
/// format still carries sessions; they are read from it and land in their
/// own projects on the next save, which happens on the first change. There
/// is no separate migration step to forget to run.
pub fn load(global: &Path) -> Desk {
    load_with_projects(global, |_, _| {})
}

/// Yield the matching project snapshots from the same read that restored the desk.
/// The sessions themselves have already been taken into the desk.
pub fn load_with_projects(
    global: &Path,
    mut loaded: impl FnMut(ProjectId, crate::ProjectState),
) -> Desk {
    let mut desk: Desk = Store::new(global.to_path_buf()).load().unwrap_or_default();
    // Seats the global file carries whole: read, wherever their folder is.
    let read_away = std::mem::take(&mut desk.read_away);

    // Whatever an old file still holds. These are somebody's conversations,
    // so they are kept and re-homed rather than dropped.
    let carried = desk.take_sessions();
    if !carried.is_empty() {
        tracing::info!(
            sessions = carried.len(),
            "the global file still carries sessions; they move to their projects on the next save"
        );
    }

    let directories: Vec<_> = desk
        .projects()
        .map(|project| (project.id, project.path.clone()))
        .collect();

    let mut verify_receipt = None;
    for (id, path) in directories {
        // A folder away now answers no state, which is not the seat's
        // records: its seats stay unread until `read_unread` finds it —
        // all but those the global file carries whole (`read_away`).
        // And a file that is there and would not read is not a read either:
        // its records are not in memory, though no save will write over
        // them this run (`StoreError::NotRead`).
        let read_file = project_state::load_for_change(&path);
        let read_it = read_file.is_some();
        let mut state = read_file.unwrap_or_default();
        if state.prepared_seat_move.as_ref().is_some_and(|prepared| {
            desk.seat_move_receipts.get(&prepared.project) == Some(&prepared.id)
        }) && !*verify_receipt.get_or_insert_with(|| sync_workspace_receipt(global).is_ok())
        {
            project_state::hold_move_writes(std::slice::from_ref(&path));
            desk.recovering_workspace_receipt.push(path.clone());
        }
        resolve_seat_move(&desk, &mut state);
        let holders = desk.holders(id);
        let whole: Vec<_> = holders
            .iter()
            .copied()
            .filter(|&workspace| read_away.contains(&(workspace, id)))
            .collect();
        let read = if read_it {
            holders.clone()
        } else {
            whole.clone()
        };
        desk.loaded.extend(read.into_iter().map(|workspace| Seat {
            workspace,
            project: id,
        }));
        let first = holders.first().copied();
        // A record whose project has been forgotten would be invisible and
        // unreachable, so the project it was found beside is the one it
        // belongs to.
        desk.absorb_sessions(std::mem::take(&mut state.sessions).into_iter().filter_map(
            |mut session| {
                session.project = id;
                if session.workspace.is_nil() {
                    session.workspace = first?;
                }
                // A seat the global file carries whole has nothing to add
                // from here: a record here and not there was removed.
                (holders.contains(&session.workspace)
                    && !whole.contains(&session.workspace)
                    && !carried.iter().any(|kept| kept.id == session.id))
                .then_some(session)
            },
        ));
        if read_it {
            loaded(id, state);
        }
    }

    desk.absorb_sessions(carried);
    desk
}

/// Read the records of every held seat this run has not read yet — GLD-060.
///
/// Two seats are held without having been read: one added since the desk
/// was read — a root opened again in a workspace that had closed it, whose
/// records stayed beside the root — and one whose folder was away when it
/// was read. Their records come into memory, where a restore looks for
/// them, as `load` would have brought them; a record memory already holds
/// is not read a second time, nor one this run removed. A folder still
/// away, or a file that will not read, leaves its seats unread: [`save`]
/// keeps their records on disk.
pub fn read_unread(desk: &mut Desk) {
    read_matching(desk, |_, _| true);
}

/// Adopt only seats opened for this root. Unrelated unavailable volumes
/// must not participate in an explicit open.
pub fn read_project(desk: &mut Desk, id: ProjectId) {
    read_matching(desk, |_, project| project == id);
}

/// Retry late reads only for the workspace whose strips are about to be restored.
pub fn read_workspace(desk: &mut Desk, workspace: WorkspaceId) {
    read_matching(desk, |id, _| id == workspace);
}

fn read_matching(desk: &mut Desk, include: impl Fn(WorkspaceId, ProjectId) -> bool) {
    let mut unread = HashMap::<ProjectId, Vec<WorkspaceId>>::new();
    for holder in desk.workspaces() {
        for &project in &holder.projects {
            if include(holder.id, project)
                && !desk.loaded.contains(&Seat {
                    workspace: holder.id,
                    project,
                })
            {
                unread.entry(project).or_default().push(holder.id);
            }
        }
    }
    let waiting: Vec<_> = desk
        .projects()
        .filter_map(|p| {
            unread
                .remove(&p.id)
                .map(|seats| (p.id, p.path.clone(), seats))
        })
        .collect();
    for (id, path, seats) in waiting {
        let Some(mut state) = project_state::load_for_change(&path) else {
            continue;
        };
        resolve_seat_move(desk, &mut state);
        let first = desk.holders(id).first().copied();
        let read: Vec<_> = state
            .sessions
            .into_iter()
            .filter_map(|mut session| {
                session.project = id;
                if session.workspace.is_nil() {
                    session.workspace = first?;
                }
                (seats.contains(&session.workspace)
                    && desk.session(session.id).is_none()
                    && !desk.removed.contains(&session.id))
                .then_some(session)
            })
            .collect();
        if !read.is_empty() {
            tracing::info!(
                project = %path.display(),
                sessions = read.len(),
                "a seat's records were read after the desk was"
            );
        }
        desk.absorb_earlier(id, read);
        desk.loaded.extend(seats.into_iter().map(|workspace| Seat {
            workspace,
            project: id,
        }));
    }
}

/// Materialize a prepared transfer only after the desk has committed it.
pub fn resolve_seat_move(desk: &Desk, state: &mut project_state::ProjectState) {
    let receipt = state
        .prepared_seat_move
        .as_ref()
        .and_then(|p| desk.seat_move_receipts.get(&p.project))
        .copied();
    resolve_receipt(receipt, state);
}

pub(crate) fn resolve_receipt(
    receipt: Option<uuid::Uuid>,
    state: &mut project_state::ProjectState,
) {
    let Some(prepared) = state
        .prepared_seat_move
        .take_if(|prepared| receipt == Some(prepared.id))
    else {
        return;
    };
    let seat = state.seat(prepared.from, prepared.first);
    state.set_seat(prepared.to, prepared.first, seat);
    state.forget_seat(prepared.from);
    for session in &mut state.sessions {
        if session.workspace.is_nil() || session.workspace == prepared.from {
            session.workspace = prepared.to;
        }
    }
}

/// Placement and receipt of a prepared move. Applying it to the latest
/// desk transfers just these roots and leaves concurrent edits in place.
pub struct WorkspaceMove {
    from: WorkspaceId,
    to: WorkspaceId,
    roots: Vec<ProjectId>,
    group: Option<ProjectGroupId>,
    transfer: uuid::Uuid,
    first: WorkspaceId,
    earlier: HashMap<ProjectId, Vec<crate::SessionRecord>>,
}

impl WorkspaceMove {
    /// Apply to a desk whose moving roots have remained reserved.
    pub fn apply(&self, desk: &mut Desk) -> Result<(), String> {
        if !desk.move_projects_with_group(self.from, self.to, &self.roots, self.group) {
            return Err("the source or destination changed before the move".into());
        }
        for (&project, earlier) in &self.earlier {
            let records = earlier
                .iter()
                .filter(|s| desk.session(s.id).is_none() && !desk.removed.contains(&s.id))
                .cloned()
                .collect();
            desk.absorb_earlier(project, records);
            desk.loaded.insert(Seat {
                project,
                workspace: self.to,
            });
        }
        desk.seat_move_receipts
            .extend(self.roots.iter().map(|id| (*id, self.transfer)));
        Ok(())
    }

    /// Apply a committed move to a buffered project snapshot.
    pub fn reconcile_project(
        &self,
        desk: &Desk,
        project: ProjectId,
        state: &mut project_state::ProjectState,
    ) {
        state.prepared_seat_move = Some(project_state::PreparedSeatMove {
            id: self.transfer,
            project,
            from: self.from,
            to: self.to,
            first: self.first,
        });
        resolve_seat_move(desk, state);
    }

    /// Publish the move against the latest placement snapshot.
    pub fn publish(&self, mut desk: Desk, global: &Path) -> Result<(), StoreError> {
        self.apply(&mut desk).map_err(|error| StoreError::Write {
            path: global.to_owned(),
            source: std::io::Error::other(error),
        })?;
        let store = Store::<Desk>::new(global.to_path_buf());
        let prior = store.load()?;
        store.save(&move_snapshot(desk, &prior, &self.roots))
    }
}

/// Keep only records that normally need global recovery. Moved checkouts
/// have a durable prepared snapshot. Existing fallback seats keep their
/// protection until an ordinary successful checkout save replaces it.
fn move_snapshot(mut desk: Desk, prior: &Desk, prepared: &[ProjectId]) -> Desk {
    let unavailable: std::collections::HashSet<_> = desk
        .projects()
        .filter(|project| !project.path.is_dir())
        .map(|project| project.id)
        .collect();
    let open: std::collections::HashSet<_> = desk.projects().map(|p| p.id).collect();
    let needs_global = |workspace, project| {
        !prepared.contains(&project)
            && (!open.contains(&project)
                || unavailable.contains(&project)
                || prior.read_away.contains(&(workspace, project)))
    };
    let sessions = desk.take_sessions();
    desk.absorb_sessions(
        sessions
            .into_iter()
            .filter(|s| needs_global(s.workspace, s.project)),
    );
    desk.read_away = desk
        .loaded
        .iter()
        .map(|s| (s.workspace, s.project))
        .chain(prior.read_away.iter().copied())
        .filter(|&(workspace, project)| needs_global(workspace, project))
        .collect();
    desk.read_away.sort_unstable();
    desk.read_away.dedup();
    desk
}

/// Prepare checkout snapshots off the window thread while writes to those
/// checkouts are reserved. No destination placement is published here.
pub fn prepare_workspace_move(
    desk: &mut Desk,
    global: &Path,
    from: WorkspaceId,
    to: WorkspaceId,
    roots: &[ProjectId],
    group: Option<ProjectGroupId>,
) -> Result<WorkspaceMove, String> {
    if let Some(id) = group
        && desk.project_group_move_roots(from, to, id)? != roots
    {
        return Err("the opened roots of the group changed before the move".into());
    }
    read_unread(desk);
    let first = desk
        .workspaces()
        .first()
        .map(|holder| holder.id)
        .unwrap_or(from);
    let store = Store::<Desk>::new(global.to_path_buf());
    let prior = store.load().map_err(|err| err.to_string())?;
    let transfer = uuid::Uuid::new_v4();
    let mut validated = desk.clone();
    let mut operation = WorkspaceMove {
        earlier: HashMap::new(),
        from,
        to,
        roots: roots.to_vec(),
        group,
        transfer,
        first,
    };
    operation.apply(&mut validated)?;
    let mut paths = std::collections::HashSet::new();
    let mut prepared = Vec::with_capacity(roots.len());
    for &id in roots {
        let project = desk
            .project(id)
            .ok_or("an opened root disappeared before the move")?;
        let path = &project.path;
        let physical = path
            .canonicalize()
            .map_err(|err| format!("cannot resolve {}: {err}", path.display()))?;
        if !paths.insert(physical.clone()) {
            return Err(format!(
                "multiple moving roots refer to the same checkout at {}",
                path.display()
            ));
        }
        let mut state = project_state::load_move_source(path)
            .ok_or_else(|| format!("cannot read workspace seat state at {}", path.display()))?;
        resolve_seat_move(desk, &mut state);
        let load = |workspace| {
            desk.loaded.contains(&Seat {
                workspace,
                project: id,
            })
        };
        let mine: Vec<_> = desk.sessions_of(id).cloned().collect();
        state.sessions.retain(|session| {
            let workspace = if session.workspace.is_nil() {
                desk.holders(id).first().copied().unwrap_or(from)
            } else {
                session.workspace
            };
            !load(workspace)
                && !desk.removed.contains(&session.id)
                && !mine.iter().any(|current| current.id == session.id)
        });
        // Preparation can read a returning source into a clone of the live
        // desk. Carry those records too, not just a closed destination's.
        state.sessions.extend(mine);
        operation.earlier.insert(
            id,
            state
                .sessions
                .iter()
                .filter(|s| s.workspace.is_nil() || s.workspace == from || s.workspace == to)
                .cloned()
                .map(|mut s| {
                    s.project = id;
                    s.workspace = to;
                    s
                })
                .collect(),
        );
        state.prepared_seat_move = Some(project_state::PreparedSeatMove {
            id: transfer,
            project: id,
            from,
            to,
            first,
        });
        prepared.push((physical, state));
    }
    if prior.workspaces().is_empty() {
        store
            .save(&move_snapshot(desk.clone(), &prior, &[]))
            .map_err(|err| err.to_string())?;
    }
    for (path, state) in prepared {
        project_state::save_durable(&path, &state).map_err(|err| err.to_string())?;
    }
    Ok(operation)
}

/// Confirm the durability of a receipt without rewriting the visible file.
pub fn sync_workspace_receipt(global: &Path) -> std::io::Result<()> {
    std::fs::File::open(global.parent().unwrap_or(Path::new(".")))?.sync_all()
}

/// Wait off-thread for the reconciled checkout strips and workspace placement.
pub fn settle_workspace_move(
    global: &Path,
    paths: &[std::path::PathBuf],
) -> Result<(), StoreError> {
    for path in paths {
        project_state::flush_move(path)?;
    }
    crate::store::flush_path(global)
}

/// Write the global file and each project's own.
///
/// A project whose directory has gone keeps its sessions **in the global
/// file**. Losing somebody's conversations because a disk was not mounted
/// is not a migration, and the directory may well be back tomorrow.
///
/// **A seat's records on disk are replaced only once this run has read
/// them** — GLD-060. Unread seats are read first ([`read_unread`]), which
/// is why the desk is taken mutably; one still unread keeps what its file
/// holds, and memory's records of it are added by id. Without that, a seat
/// memory never read was written as empty: the conversations a workspace
/// kept in a root it had closed, or in a folder away at startup, left the
/// file at the first save.
pub fn save(desk: &mut Desk, global: &Path) -> Result<(), StoreError> {
    let global_state = save_checkouts(desk);
    Store::new(global.to_path_buf()).save_owned(global_state)
}

/// Desktop checkpoints submit owned record patches; only the writer opens
/// checkout files. A placement keeps sharing unchanged recovery records.
#[derive(Default)]
pub struct Checkpoint {
    previous: HashMap<ProjectId, Arc<Records>>,
    recovery: Option<Arc<Recovery>>,
}

const QUEUED: u8 = 0;
const SAVED: u8 = 1;
const FAILED: u8 = 2;

pub(crate) struct Records {
    path: PathBuf,
    project: ProjectId,
    holders: Vec<WorkspaceId>,
    read: Vec<WorkspaceId>,
    records: Vec<crate::SessionRecord>,
    removed: Arc<HashSet<crate::SessionId>>,
    receipt: Option<uuid::Uuid>,
    outcome: AtomicU8,
}

impl Records {
    pub(crate) fn finish(&self, saved: bool) {
        self.outcome
            .store(if saved { SAVED } else { FAILED }, Ordering::Release);
    }

    pub(crate) fn same_owners(&self, other: &Self) -> bool {
        self.holders == other.holders && self.read == other.read && self.receipt == other.receipt
    }

    pub(crate) fn apply(&self, state: &mut crate::ProjectState) {
        resolve_receipt(self.receipt, state);
        let replaced: HashSet<_> = self.records.iter().map(|s| s.id).collect();
        state.sessions.retain(|s| {
            let workspace = if s.workspace.is_nil() {
                self.holders.first().copied().unwrap_or(s.workspace)
            } else {
                s.workspace
            };
            !self.read.contains(&workspace)
                && !self.removed.contains(&s.id)
                && !replaced.contains(&s.id)
        });
        state.sessions.extend(self.records.iter().cloned());
    }
}

#[derive(Default)]
struct Recovery {
    roots: Vec<Arc<Records>>,
    homeless: Vec<crate::SessionRecord>,
}

pub(crate) struct Placement {
    desk: Desk,
    recovery: Arc<Recovery>,
}
impl Placement {
    // Only the writer checks each emitted placement: the volume may have
    // disappeared since the structural checkpoint. Pending reads stay in memory.
    pub(crate) fn check_availability(&self) {
        for root in &self.recovery.roots {
            if root.outcome.load(Ordering::Acquire) == SAVED && !root.path.is_dir() {
                root.finish(false);
            }
        }
    }
    pub(crate) fn materialize(&self) -> Desk {
        let mut result = self.desk.clone();
        result.read_away.clear();
        for root in &self.recovery.roots {
            // An in-flight or refused checkout must not retire the global copy.
            if root.outcome.load(Ordering::Acquire) != SAVED {
                result
                    .read_away
                    .extend(root.read.iter().map(|&w| (w, root.project)));
                result.absorb_sessions(root.records.iter().cloned());
            }
        }
        result.absorb_sessions(self.recovery.homeless.iter().cloned());
        result
    }
}

impl Checkpoint {
    /// Queue only the records that changed. During receipt publication the
    /// placement is owned exclusively by the move, not this checkpoint.
    pub fn queue_checkouts(&mut self, desk: &Desk) {
        let mut by_root = HashMap::<ProjectId, Vec<&crate::SessionRecord>>::new();
        for record in desk.sessions() {
            by_root.entry(record.project).or_default().push(record);
        }
        let mut owners = HashMap::<ProjectId, Vec<WorkspaceId>>::new();
        for holder in desk.workspaces() {
            for &project in &holder.projects {
                owners.entry(project).or_default().push(holder.id);
            }
        }
        let removed = Arc::new(desk.removed.clone());
        let mut recovery = Recovery::default();
        self.previous.retain(|id, _| owners.contains_key(id));
        for project in desk.projects() {
            let id = project.id;
            let holders = owners.remove(&id).unwrap_or_default();
            let read: Vec<_> = holders
                .iter()
                .copied()
                .filter(|&workspace| {
                    desk.loaded.contains(&Seat {
                        workspace,
                        project: id,
                    })
                })
                .collect();
            let sessions = by_root.remove(&id).unwrap_or_default();
            let receipt = desk.seat_move_receipts.get(&id).copied();
            if let Some(previous) = self.previous.get(&id)
                && previous.outcome.load(Ordering::Acquire) != FAILED
                && previous.holders == holders
                && previous.read == read
                && previous.receipt == receipt
                && previous.records.iter().eq(sessions.iter().copied())
                && (read.len() == holders.len() || previous.removed == removed)
            {
                recovery.roots.push(previous.clone());
                continue;
            }
            let records = sessions
                .into_iter()
                .filter(|s| holders.contains(&s.workspace))
                .cloned()
                .collect();
            let change = Arc::new(Records {
                path: project.path.clone(),
                project: id,
                holders,
                read,
                records,
                removed: removed.clone(),
                receipt,
                outcome: AtomicU8::new(QUEUED),
            });
            if let Err(err) = project_state::save_records(&change.path, change.clone()) {
                change.finish(false);
                tracing::debug!(%err,"project records retained globally");
            }
            self.previous.insert(id, change.clone());
            recovery.roots.push(change);
        }
        recovery.homeless.extend(
            desk.sessions()
                .filter(|s| by_root.contains_key(&s.project))
                .cloned(),
        );
        self.recovery = Some(Arc::new(recovery));
    }

    /// Save changed checkout records and global recovery ownership.
    pub fn save(&mut self, desk: &mut Desk, global: &Path) -> Result<(), StoreError> {
        self.queue_checkouts(desk);
        self.publish(desk, global)
    }

    /// Confirm the placement or its recovery copy before an external effect.
    pub fn save_confirmation(
        &mut self,
        desk: &mut Desk,
        global: &Path,
    ) -> Result<std::sync::mpsc::Receiver<Result<(), StoreError>>, StoreError> {
        self.queue_checkouts(desk);
        let (send, receive) = std::sync::mpsc::channel();
        self.publish_with(desk, global, Some(send))?;
        Ok(receive)
    }

    fn publish(&self, desk: &mut Desk, global: &Path) -> Result<(), StoreError> {
        self.publish_with(desk, global, None)
    }

    fn publish_with(
        &self,
        desk: &mut Desk,
        global: &Path,
        completion: Option<std::sync::mpsc::Sender<Result<(), StoreError>>>,
    ) -> Result<(), StoreError> {
        crate::store::placement(
            global.to_owned(),
            Placement {
                desk: desk.placement(),
                recovery: self.recovery.as_ref().unwrap().clone(),
            },
            completion,
        )
    }

    /// Save placement alone. False requests the first checkpoint or a newly opened seat.
    pub fn navigation(&self, desk: &mut Desk, global: &Path) -> Result<bool, StoreError> {
        if self.recovery.is_none()
            || desk.active_project().is_some_and(|id| {
                self.previous
                    .get(&id)
                    .is_none_or(|p| !p.holders.contains(&desk.active_workspace()))
            })
        {
            return Ok(false);
        }
        self.publish(desk, global)?;
        Ok(true)
    }

    /// Discard comparisons after a transfer or an asynchronous write failure.
    pub fn invalidate(&mut self) {
        *self = Self::default();
    }
}

/// Save checkout-owned records without publishing a workspace snapshot.
pub fn save_checkouts(desk: &mut Desk) -> Desk {
    read_unread(desk);
    let mut global_state = desk.placement();
    let mut by_root = HashMap::<ProjectId, Vec<&crate::SessionRecord>>::new();
    for record in desk.sessions() {
        by_root.entry(record.project).or_default().push(record);
    }
    let mut owners = HashMap::<ProjectId, Vec<WorkspaceId>>::new();
    for holder in desk.workspaces() {
        for &project in &holder.projects {
            owners.entry(project).or_default().push(holder.id);
        }
    }
    let mut homeless = Vec::new();
    global_state.read_away.clear();
    for project in desk.projects() {
        let holders = owners.remove(&project.id).unwrap_or_default();
        let read: HashSet<_> = holders
            .iter()
            .copied()
            .filter(|&workspace| {
                desk.loaded.contains(&Seat {
                    workspace,
                    project: project.id,
                })
            })
            .collect();
        let sessions = by_root.remove(&project.id).unwrap_or_default();
        // Whenever a root's records go to the global file instead of its
        // own — its folder away, or its file refusing the write — what
        // this run read of it goes there whole, and is said to be: the
        // next run takes those seats from there, not from the older file.
        let whole = holders
            .iter()
            .filter(|w| read.contains(w))
            .map(|&workspace| (workspace, project.id));
        let Some(mut state) = project_state::load_for_change(&project.path) else {
            global_state.read_away.extend(whole);
            homeless.extend(sessions.into_iter().cloned());
            continue;
        };
        let mine: Vec<_> = sessions
            .iter()
            .copied()
            .filter(|s| holders.contains(&s.workspace))
            .cloned()
            .collect();
        let replaced: HashSet<_> = mine.iter().map(|r| r.id).collect();
        resolve_seat_move(desk, &mut state);
        // Only replace records owned by seats this run has read. Records of
        // a workspace which stopped holding this root stay on disk: adding
        // the seat again makes those conversations reachable again. So do
        // those of a seat held but never read — except a record this run
        // removed, whose copy here is older than the removal.
        state.sessions.retain(|session| {
            !read.contains(&session.workspace)
                && !desk.removed.contains(&session.id)
                && !replaced.contains(&session.id)
        });
        state.sessions.extend(mine);
        if let Err(err) = project_state::save(&project.path, &state) {
            // A file this run could not read was said once when it was
            // read; its sessions still go to the global file below.
            if matches!(err, StoreError::NotRead { .. }) {
                tracing::debug!(project = %project.path.display(), %err, "a project's state was not saved");
            } else {
                tracing::warn!(project = %project.path.display(), %err, "a project's state was not saved");
            }
            global_state.read_away.extend(whole);
            homeless.extend(sessions.into_iter().cloned());
        }
    }
    homeless.extend(
        desk.sessions()
            .filter(|s| by_root.contains_key(&s.project))
            .cloned(),
    );
    global_state.absorb_sessions(homeless);
    // Queued, like each project's file: this runs on every change in the
    // window, and a synced write is not something to wait for there.
    global_state
}
