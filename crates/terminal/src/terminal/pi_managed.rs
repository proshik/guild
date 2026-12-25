use super::pi_runtime::{Claim, Coordinator, Intent, LaunchGate};
use guild_session::{
    SessionId,
    history::pi::managed::{ObservedBinding, PrivateStore, SavedBinding},
};
use std::{
    ffi::OsString,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use uuid::Uuid;

mod binding;
use binding::BindingEndpoint;

pub struct ManagedPi {
    journal: Coordinator,
    ownership: PathBuf,
    store: PrivateStore,
}

/// Window-owned witness published only after the runtime's binding is saved.
pub struct BindingAuthority {
    accepted: Mutex<Option<AcceptedIdentity>>,
    _cancel: UnixStream,
}

struct AcceptedIdentity {
    pid: u32,
    generation: u64,
    id: Uuid,
    path: PathBuf,
    cwd: PathBuf,
    file_identity: Option<(u64, u64)>,
}

impl AcceptedIdentity {
    fn matches(&self, pid: u32, generation: u64, id: Uuid, path: &Path, cwd: &Path) -> bool {
        self.pid == pid
            && self.generation == generation
            && self.id == id
            && self.path == path
            && self.cwd == cwd
    }
}

impl BindingAuthority {
    pub fn new() -> std::io::Result<(Arc<Self>, UnixStream)> {
        let (cancel, stop) = UnixStream::pair()?;
        Ok((
            Arc::new(Self {
                accepted: Mutex::new(None),
                _cancel: cancel,
            }),
            stop,
        ))
    }

    pub fn native_id(&self) -> Option<Uuid> {
        self.accepted
            .lock()
            .ok()?
            .as_ref()
            .map(|accepted| accepted.id)
    }

    pub fn observes(&self, pid: u32, id: &str, file: &Path) -> bool {
        let Ok(id) = Uuid::parse_str(id) else {
            return false;
        };
        self.accepted.lock().is_ok_and(|accepted| {
            accepted.as_ref().is_some_and(|accepted| {
                accepted.pid == pid && accepted.id == id && accepted.path == file
            })
        })
    }

    pub fn permits(&self, pid: u32, generation: u64, id: Uuid, path: &Path, cwd: &Path) -> bool {
        self.accepted.lock().is_ok_and(|accepted| {
            accepted
                .as_ref()
                .is_some_and(|accepted| accepted.matches(pid, generation, id, path, cwd))
        })
    }

    pub fn usage_file_identity(
        &self,
        pid: u32,
        generation: u64,
        id: Uuid,
        path: &Path,
        cwd: &Path,
    ) -> Option<(u64, u64)> {
        let accepted = self.accepted.lock().ok()?;
        let accepted = accepted.as_ref()?;
        if !accepted.matches(pid, generation, id, path, cwd) {
            return None;
        }
        accepted.file_identity
    }
}

#[derive(Clone, Copy)]
pub enum PiSource {
    Fresh,
    Restore(Option<Uuid>),
}

/// A durable launch reservation and its single-use exec gate.
pub struct PiLaunch {
    pub gate: LaunchGate,
    pub directory: PathBuf,
    pub cwd: PathBuf,
    pub lease: PathBuf,
    pub id: Uuid,
    pub leaf: Option<String>,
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

    pub fn observe_stopped_binding(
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
    pub fn prepare(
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

    /// Persist the report and return the file identity of its accepted checkpoint.
    fn accept(
        &self,
        session: SessionId,
        pid: u32,
        bind: bool,
        observation: &ObservedBinding<'_>,
        receipt: Uuid,
    ) -> Result<Option<(u64, u64)>, String> {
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
        Ok(claim.current().and_then(SavedBinding::file_identity))
    }
}

impl PiLaunch {
    #[allow(clippy::too_many_arguments)]
    pub fn run(
        self,
        managed: ManagedPi,
        session: SessionId,
        pid: u32,
        owner: Weak<BindingAuthority>,
        stop: UnixStream,
        timeout: Duration,
        report: impl FnOnce(&Result<(), String>),
    ) -> Result<(), String> {
        let Self {
            gate,
            binding,
            mut claim,
            ..
        } = self;
        let granted = gate
            .accept(timeout)
            .and_then(|child| claim.grant(child, |peer| peer == pid && owner.strong_count() != 0));
        drop(claim);
        report(&granted);
        granted?;
        binding.serve(managed, session, gate.runtime(), pid, owner, stop);
        Ok(())
    }

    pub fn binding_path(&self) -> &Path {
        self.binding.path()
    }

    pub fn conversation(&self) -> guild_session::Conversation {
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

#[allow(clippy::too_many_arguments)]
pub fn prepare_extension(
    command: &mut portable_pty::CommandBuilder,
    session: &str,
    runtime: &str,
    cwd: &Path,
    socket: &Path,
    prompt: Option<&str>,
    managed: Option<&PiLaunch>,
) -> std::io::Result<(tempfile::TempDir, PathBuf, PathBuf)> {
    use std::os::unix::fs::PermissionsExt as _;
    let cwd = cwd.canonicalize()?;
    let dir = tempfile::Builder::new()
        .prefix("guild-pi-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let launch_path = dir.path().canonicalize()?;
    let input = launch_path.join("input");
    let delivery_socket = launch_path.join("r.sock");
    std::fs::write(
        launch_path.join("delivery.mjs"),
        include_str!("../../assets/pi/pi-delivery.mjs"),
    )?;
    if let Some(prompt) = prompt {
        std::fs::write(&input, prompt)?;
    }
    std::fs::write(
        launch_path.join("managed-session.mjs"),
        include_str!("../../assets/pi/pi-managed-session.mjs"),
    )?;
    let config = serde_json::to_string(&serde_json::json!({
        "cwd": cwd,
        "socket": socket,
        "session": session,
        "runtime": runtime,
        "prompt": prompt.map(|_| input),
        "delivery": delivery_socket,
        "directory": managed.map(|launch| &launch.directory),
        "bindingSocket": managed.map(|launch| launch.binding_path()),
        "instructions": guild_session::command::SESSION_PROMPT,
    }))?;
    let extension = launch_path.join("guild.mjs");
    std::fs::write(
        &extension,
        include_str!("../../assets/pi/pi.mjs").replace("__GUILD_PI_LAUNCH__", &config),
    )?;
    command.arg("--extension");
    command.arg(extension);
    Ok((dir, cwd, delivery_socket))
}
