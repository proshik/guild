//! The disk half of a managed Pi launch, called by the window off its UI thread.

use crate::system::pi_runtime::{Claim, Coordinator, Intent, LaunchGate};
use gpui::AppContext as _;
use guild_session::history::pi::managed::{ObservedBinding, PrivateStore, SavedBinding};
use guild_session::{SessionId, command::Answer};
use std::ffi::OsString;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::Sender;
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

/// Window-owned witness published only after the runtime's binding is saved.
pub(crate) struct BindingAuthority {
    accepted: Mutex<Option<AcceptedIdentity>>,
    _cancel: UnixStream,
}

struct AcceptedIdentity {
    pid: u32,
    generation: u64,
    id: Uuid,
    path: PathBuf,
    cwd: PathBuf,
}

impl BindingAuthority {
    pub(crate) fn new() -> std::io::Result<(Arc<Self>, UnixStream)> {
        let (cancel, stop) = UnixStream::pair()?;
        Ok((
            Arc::new(Self {
                accepted: Mutex::new(None),
                _cancel: cancel,
            }),
            stop,
        ))
    }

    pub(crate) fn native_id(&self) -> Option<Uuid> {
        self.accepted
            .lock()
            .ok()?
            .as_ref()
            .map(|accepted| accepted.id)
    }

    pub(crate) fn observes(&self, pid: u32, id: &str, file: &Path) -> bool {
        let Ok(id) = Uuid::parse_str(id) else {
            return false;
        };
        self.accepted.lock().is_ok_and(|accepted| {
            accepted.as_ref().is_some_and(|accepted| {
                accepted.pid == pid && accepted.id == id && accepted.path == file
            })
        })
    }

    pub(crate) fn permits(
        &self,
        pid: u32,
        generation: u64,
        id: Uuid,
        path: &Path,
        cwd: &Path,
    ) -> bool {
        self.accepted.lock().is_ok_and(|accepted| {
            accepted.as_ref().is_some_and(|accepted| {
                accepted.pid == pid
                    && accepted.generation == generation
                    && accepted.id == id
                    && accepted.path == path
                    && accepted.cwd == cwd
            })
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum PiSource {
    Fresh,
    Restore(Option<Uuid>),
}

pub(crate) struct PreparedPi {
    pub managed: ManagedPi,
    pub session: SessionId,
    pub launch: PiLaunch,
    pub require_guarded: bool,
    pub(super) reply: Option<Sender<Answer>>,
}

impl PreparedPi {
    pub(super) fn prepare(
        session: SessionId,
        cwd: &Path,
        source: PiSource,
    ) -> Result<Self, String> {
        if matches!(source, PiSource::Restore(_))
            && !crate::terminal::retiring::wait_gone(&session.to_string(), Duration::from_secs(3))
        {
            return Err("The Pi session is still closing its previous process.".into());
        }
        let managed = ManagedPi::open(&crate::paths::state_dir())?;
        let launch = managed.prepare(session, cwd, source)?;
        Ok(Self {
            managed,
            session,
            launch,
            require_guarded: false,
            reply: None,
        })
    }
    /// Grant exec to the exact PTY peer, then keep its binding door alive.
    pub(crate) fn run(
        self,
        pid: u32,
        owner: std::sync::Weak<BindingAuthority>,
        stop: UnixStream,
        timeout: Duration,
    ) -> Result<(), String> {
        let PiLaunch {
            gate,
            binding,
            mut claim,
            cwd,
            ..
        } = self.launch;
        let granted = gate
            .accept(timeout)
            .and_then(|child| claim.grant(child, |peer| peer == pid && owner.strong_count() != 0));
        // Native binding takes a new claim against the durable process owner.
        drop(claim);
        if let Some(reply) = self.reply {
            let answer = match &granted {
                Ok(()) => Answer::Resumed {
                    session: self.session.to_string(),
                    worktree: cwd,
                },
                Err(because) => Answer::Refused {
                    because: because.clone(),
                },
            };
            let _ = reply.send(answer);
        }
        granted?;
        binding.serve(self.managed, self.session, gate.runtime(), pid, owner, stop);
        Ok(())
    }
}

/// A durable launch reservation and its single-use exec gate.
pub struct PiLaunch {
    pub gate: LaunchGate,
    pub directory: PathBuf,
    pub cwd: PathBuf,
    pub lease: PathBuf,
    pub(super) id: Uuid,
    pub(super) leaf: Option<String>,
    file: Option<PathBuf>,
    binding: BindingEndpoint,
    claim: Claim,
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

    pub(super) fn observe_stopped_binding(
        &self,
        session: SessionId,
        require_owner_gone: bool,
    ) -> Result<SavedBinding, String> {
        if !self
            .ownership
            .join(session.to_string())
            .join("owner.json")
            .is_file()
        {
            return Err("Pi has no sealed managed binding.".into());
        }
        let claim = self.journal.claim(session)?;
        let saved = claim
            .resumable()
            .ok_or("Pi has no sealed managed binding.")?;
        if require_owner_gone {
            claim.check_stopped(Some(saved))?;
        }
        Ok(saved.clone())
    }

    /// Prepare a fresh launch or stage the current stopped conversation.
    /// Legacy records have no journal binding and cannot take the restore path.
    pub(super) fn prepare(
        &self,
        session: SessionId,
        cwd: &Path,
        source: PiSource,
    ) -> Result<PiLaunch, String> {
        let cwd = cwd.canonicalize().map_err(|error| error.to_string())?;
        let runtime = Uuid::new_v4();
        let gate = LaunchGate::new(runtime)?;
        let binding = BindingEndpoint::new().map_err(|error| error.to_string())?;
        let mut claim = self.journal.claim(session)?;
        claim.reconcile_pending()?;
        let before = claim.current().cloned();
        claim.check_stopped(before.as_ref())?;
        let (id, directory, restore, leaf) = if let PiSource::Restore(expected_id) = source {
            let saved = claim
                .resumable()
                .filter(|saved| saved.cwd == cwd)
                .ok_or("There is no saved managed Pi conversation for this worktree.")?;
            if expected_id.is_some_and(|id| saved.id != id) {
                return Err("The selected Pi conversation is no longer current.".into());
            }
            let stage = self.store.stage(saved, runtime)?;
            let transition = stage.reserve()?;
            let directory = transition
                .destination()
                .parent()
                .ok_or("Missing Pi generation directory.")?
                .to_owned();
            (
                saved.id,
                directory,
                Some(transition),
                Some(saved.leaf.clone()),
            )
        } else {
            if before.is_some() {
                return Err("This Guild session already owns a Pi conversation.".into());
            }
            (
                Uuid::new_v4(),
                self.store.allocate()?.reserve()?,
                None,
                None,
            )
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
            leaf,
            file,
            binding,
            claim,
        })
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

    pub(super) fn conversation(&self) -> guild_session::Conversation {
        if self.file.is_some() {
            guild_session::Conversation::Resume(self.id.to_string())
        } else {
            guild_session::Conversation::New(self.id.to_string())
        }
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

impl crate::Root {
    pub(super) fn check_managed_pi_launch(&self, session: SessionId) -> Result<(), String> {
        let settings = self.session_launch_settings(session);
        let kind = guild_session::HarnessKind::Pi;
        if !settings.launch_prefixes.get(kind).trim().is_empty() {
            return Err("Managed Pi requires a direct launch to retain its runtime lease.".into());
        }
        let args = shell_words::split(settings.launch_arguments.get(kind))
            .map_err(|error| format!("Invalid launch arguments: {error}"))?;
        PiLaunch::check_arguments(&args)
    }

    pub(super) fn pending_pi_body(
        &mut self,
        session: SessionId,
        cwd: PathBuf,
        first: Option<String>,
        source: PiSource,
        prepared: Option<PreparedPi>,
        cx: &mut gpui::Context<Self>,
    ) -> crate::Body {
        if prepared.is_none() {
            if let Err(reason) = self.check_managed_pi_launch(session) {
                return crate::Body::Broken { session, reason };
            }
            if !self.pi_launching.insert(session) {
                return crate::Body::Broken {
                    session,
                    reason: "This Pi session already has a pending launch.".into(),
                };
            }
        }
        let ticket = Uuid::new_v4();
        let work = cx.background_spawn(async move {
            prepared.map_or_else(|| PreparedPi::prepare(session, &cwd, source), Ok)
        });
        cx.spawn(async move |root, cx| {
            let prepared = work.await;
            let _ = root.update(cx, |root, cx| {
                root.finish_pi_body(session, ticket, first, prepared, cx)
            });
        })
        .detach();
        crate::Body::PendingPi {
            session,
            ticket,
            focus: cx.focus_handle(),
        }
    }

    fn finish_pi_body(
        &mut self,
        session: SessionId,
        ticket: Uuid,
        first: Option<String>,
        prepared: Result<PreparedPi, String>,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::Body;
        self.pi_launching.remove(&session);
        let reply = prepared
            .as_ref()
            .ok()
            .and_then(|prepared| prepared.reply.clone());
        let refused = || Answer::Refused {
            because: "The Pi tab was closed before the launch completed.".into(),
        };
        let Some((index, pane)) = self.tabs.iter().enumerate().find_map(|(index, tab)| {
            tab.panes.find(|body| matches!(body, Body::PendingPi { ticket: pending, .. } if *pending == ticket))
                .map(|pane| (index, pane))
        }) else {
            if let Some(reply) = reply { let _ = reply.send(refused()); }
            return;
        };
        let Some(record) = self.desk.session(session) else {
            if let Some(reply) = reply {
                let _ = reply.send(refused());
            }
            return;
        };
        let new_body = match prepared {
            Ok(prepared) => {
                let cwd = prepared.launch.cwd.clone();
                // The reservation chooses the only allowed native argv.
                let conversation = prepared.launch.conversation();
                Body::open_prepared(
                    session,
                    record.runs,
                    &cwd,
                    Some(conversation),
                    &self.session_launch_settings(session),
                    self.theme,
                    self.ide_port(),
                    self.hook_launch(),
                    first,
                    record.launch_selection.as_ref(),
                    &self.start_size,
                    Some(prepared),
                    cx,
                )
            }
            Err(reason) => Body::Broken { session, reason },
        };
        if let Body::Broken { reason, .. } = &new_body {
            self.warn(reason.clone());
            if let Some(reply) = reply {
                let _ = reply.send(Answer::Refused {
                    because: reason.clone(),
                });
            }
        }
        let tab = &mut self.tabs[index];
        if let Some(Body::PendingPi { focus, .. }) = tab.panes.take(pane) {
            self.closed_focus.push(focus);
        }
        let _ = tab.panes.fill(pane, new_body);
        cx.notify();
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

        assert!(
            managed
                .prepare(session, state.path(), PiSource::Restore(None))
                .is_err()
        );

        let cancelled = managed
            .prepare(session, state.path(), PiSource::Fresh)
            .unwrap();
        assert!(
            managed
                .prepare(session, state.path(), PiSource::Fresh)
                .is_err(),
            "a second coordinator cannot steal an in-flight launch before its child starts"
        );
        let retired_directory = cancelled.directory.clone();
        let retired_runtime = cancelled.gate.runtime();
        drop(cancelled);

        let retry = managed
            .prepare(session, state.path(), PiSource::Fresh)
            .unwrap();
        assert_ne!(retry.gate.runtime(), retired_runtime);
        assert_ne!(retry.directory, retired_directory);
        assert!(retired_directory.is_dir());
        assert!(
            managed
                .prepare(session, state.path(), PiSource::Restore(None))
                .is_err()
        );
        assert_eq!(retry.session_args()[2], "--session-id");
    }
}
