//! The disk half of a managed Pi launch, called by the window off its UI thread.

use crate::system::pi_runtime::{Coordinator, Intent, LaunchGate};
use guild_session::SessionId;
use guild_session::history::pi::managed::{ObservedBinding, PrivateStore};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

/// Private journal and transcript roots for one desktop's state.
pub struct ManagedPi {
    journal: Coordinator,
    store: PrivateStore,
}

/// A durable launch reservation and its single-use exec gate.
pub struct PiLaunch {
    pub gate: LaunchGate,
    pub directory: PathBuf,
    pub cwd: PathBuf,
    pub lease: PathBuf,
    id: Uuid,
    file: Option<PathBuf>,
}

impl ManagedPi {
    pub fn open(state: &Path) -> Result<Self, String> {
        let journal = Coordinator::open(&state.join("pi-ownership"))?;
        // Use the same private creation and parent fsync as the journal.
        Coordinator::open(&state.join("pi-transcripts"))?;
        let store = PrivateStore::open(&state.join("pi-transcripts"))?;
        Ok(Self { journal, store })
    }

    /// Prepare a fresh launch or stage the current stopped conversation.
    /// Legacy records have no journal binding and cannot take the restore path.
    pub fn prepare(
        &self,
        session: SessionId,
        cwd: &Path,
        restoring: bool,
    ) -> Result<PiLaunch, String> {
        let cwd = cwd.canonicalize().map_err(|error| error.to_string())?;
        let runtime = Uuid::new_v4();
        let gate = LaunchGate::new(runtime)?;
        let mut claim = self.journal.claim(session)?;
        claim.reconcile_pending()?;
        let before = claim.current().cloned();
        let (id, directory, restore) = if restoring {
            let saved = claim
                .resumable()
                .filter(|saved| saved.cwd == cwd)
                .ok_or("There is no saved managed Pi conversation for this worktree.")?;
            let stage = self.store.stage(saved, runtime)?;
            let transition = stage.reserve()?;
            let directory = transition
                .destination()
                .parent()
                .ok_or("Missing Pi generation directory.")?
                .to_owned();
            (saved.id, directory, Some(transition))
        } else {
            if before.is_some() {
                return Err("This Guild session already owns a Pi conversation.".into());
            }
            (Uuid::new_v4(), self.store.allocate()?.reserve()?, None)
        };
        let file = restore.as_ref().map(|stage| stage.destination().to_owned());
        claim.reserve(
            before.as_ref(),
            Intent {
                runtime,
                id,
                directory: directory.clone(),
                cwd: cwd.clone(),
                restore,
            },
        )?;
        Ok(PiLaunch {
            gate,
            directory,
            cwd,
            lease: claim.lease_path(),
            id,
            file,
        })
    }

    /// Grant the child only after the window identifies the exact PTY peer.
    pub fn grant(
        &self,
        session: SessionId,
        launch: &PiLaunch,
        timeout: Duration,
        owns_peer: impl FnOnce(u32) -> bool,
    ) -> Result<(), String> {
        let child = launch.gate.accept(timeout)?;
        self.journal.claim(session)?.grant(child, owns_peer)
    }

    /// Persist an accepted report before returning its exact request receipt.
    pub fn accept(
        &self,
        session: SessionId,
        pid: u32,
        bind: bool,
        observation: &ObservedBinding<'_>,
        receipt: Uuid,
    ) -> Result<Uuid, String> {
        if receipt.is_nil() {
            return Err("Missing Pi binding receipt.".into());
        }
        let mut claim = self.journal.claim(session)?;
        if claim.pending().is_some() && bind {
            claim.bind_initial(&self.store, pid, observation)?;
        } else {
            let current = claim
                .current()
                .cloned()
                .ok_or("Pi has no accepted binding.")?;
            let same = current.id == observation.id && current.path == observation.path;
            if !(same && current.generation == observation.generation && !bind
                || bind && current.generation.checked_add(1) == Some(observation.generation))
            {
                return Err("Unexpected Pi binding transition.".into());
            }
            claim.checkpoint(&current, pid, observation)?;
        }
        Ok(receipt)
    }
}

impl PiLaunch {
    pub fn session_args(&self) -> Vec<OsString> {
        let mut args = vec!["--session-dir".into(), self.directory.as_os_str().into()];
        if let Some(file) = &self.file {
            args.extend([OsString::from("--session"), file.as_os_str().into()]);
        } else {
            args.extend([OsString::from("--session-id"), self.id.to_string().into()]);
        }
        args
    }
}
