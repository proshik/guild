//! The disk half of a managed Pi launch, called by the window off its UI thread.

use crate::system::pi_runtime::{Coordinator, Intent, LaunchGate};
use guild_session::SessionId;
use guild_session::history::pi::managed::{ObservedBinding, PrivateStore, SavedBinding};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

mod binding;
use binding::BindingEndpoint;

/// Private journal and transcript roots for one desktop's state.
pub struct ManagedPi {
    journal: Coordinator,
    ownership: PathBuf,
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
    binding: BindingEndpoint,
}

impl ManagedPi {
    pub fn open(state: &Path) -> Result<Self, String> {
        let ownership = state.join("pi-ownership");
        let journal = Coordinator::open(&ownership)?;
        // Use the same private creation and parent fsync as the journal.
        Coordinator::open(&state.join("pi-transcripts"))?;
        let store = PrivateStore::open(&state.join("pi-transcripts"))?;
        Ok(Self {
            journal,
            ownership,
            store,
        })
    }

    /// Resolve a record's sealed journal binding. The launch transaction
    /// checks the source and lease again before allocating a generation.
    pub fn saved_binding(&self, session: SessionId) -> Option<SavedBinding> {
        if !self
            .ownership
            .join(session.to_string())
            .join("owner.json")
            .is_file()
        {
            return None;
        }
        self.journal.claim(session).ok()?.resumable().cloned()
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
        let binding = BindingEndpoint::new().map_err(|error| error.to_string())?;
        let mut claim = self.journal.claim(session)?;
        claim.reconcile_pending()?;
        let before = claim.current().cloned();
        claim.check_stopped(before.as_ref())?;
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
            binding,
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
    /// Managed storage and startup are owned by the reserved launch.
    pub fn check_arguments(args: &[String]) -> Result<(), String> {
        const RESERVED: &[&str] = &[
            "--",
            "--session",
            "--session-dir",
            "--session-id",
            "--continue",
            "-c",
            "--resume",
            "-r",
            "--fork",
            "--no-session",
            "--export",
            "--print",
            "-p",
            "--mode",
        ];
        if args.iter().any(|arg| {
            let flag = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
            RESERVED.contains(&flag)
        }) {
            return Err("Pi launch arguments override the managed interactive session.".into());
        }
        Ok(())
    }

    pub fn binding_path(&self) -> &Path {
        self.binding.path()
    }

    /// On the launch worker, confirm the waiting child and serve its durable
    /// reports while the window keeps the terminal's ownership token.
    pub fn run(
        self,
        managed: ManagedPi,
        session: SessionId,
        pid: u32,
        owner: std::sync::Weak<()>,
        timeout: Duration,
    ) -> Result<(), String> {
        managed.grant(session, &self, timeout, |peer| {
            peer == pid && owner.strong_count() != 0
        })?;
        self.binding
            .serve(managed, session, self.gate.runtime(), pid, owner);
        Ok(())
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_storage_flags_cannot_be_overridden() {
        for flag in [
            "--session=/tmp/another.jsonl",
            "--no-session",
            "-r",
            "--",
            "--mode=rpc",
        ] {
            assert!(PiLaunch::check_arguments(&[flag.into()]).is_err());
        }
        assert!(
            PiLaunch::check_arguments(&["--offline".into(), "--model".into(), "fixture".into()])
                .is_ok()
        );
    }

    #[test]
    fn restore_refuses_legacy_records_and_can_retry_an_ungranted_reservation() {
        let state = tempfile::tempdir().unwrap();
        let managed = ManagedPi::open(state.path()).unwrap();
        let session = SessionId::new();

        assert!(managed.prepare(session, state.path(), true).is_err());

        let cancelled = managed.prepare(session, state.path(), false).unwrap();
        let retired_directory = cancelled.directory.clone();
        let retired_runtime = cancelled.gate.runtime();
        drop(cancelled);

        let retry = managed.prepare(session, state.path(), false).unwrap();
        assert_ne!(retry.gate.runtime(), retired_runtime);
        assert_ne!(retry.directory, retired_directory);
        assert!(retired_directory.is_dir());
        assert!(managed.prepare(session, state.path(), true).is_err());
        assert_eq!(retry.session_args()[2], "--session-id");
    }
}
