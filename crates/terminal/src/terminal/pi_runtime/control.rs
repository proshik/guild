use super::{file, lock, private_directory, sync_directory, verify_named};
use guild_session::SessionId;
use guild_session::history::pi::managed::{
    ObservedBinding, PrivateStore, SavedBinding, Transition,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const RECORD_LIMIT: u64 = 64 * 1024;
const RECORD_VERSION: u8 = 1;

/// The exact private runtime that is about to launch. Restores carry the
/// immutable transition staged by the session crate.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// New root-issued runtime ID.
    pub runtime: Uuid,
    /// Expected Pi conversation ID on the first bind.
    pub id: Uuid,
    /// Reserved private generation passed as Pi's session directory.
    pub directory: PathBuf,
    /// Canonical worktree as used by the launch and native trust.
    pub cwd: PathBuf,
    /// Exact private snapshot transition for a restored conversation.
    pub restore: Option<Transition>,
}

/// Open the managed ownership journal beneath the application's state root.
pub struct Coordinator {
    root: PathBuf,
}

/// The short, kernel-backed claim serializing one Guild session's mutations.
/// Do not hold it on the desktop event loop.
pub struct Claim {
    directory: PathBuf,
    _coordinator: File,
    record: Record,
    uncertain: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    #[serde(deserialize_with = "required_optional")]
    committed: Option<Committed>,
    #[serde(deserialize_with = "required_optional")]
    pending: Option<Pending>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            version: RECORD_VERSION,
            committed: None,
            pending: None,
        }
    }
}

fn required_optional<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    reader: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(reader)
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Committed {
    binding: SavedBinding,
    directory: PathBuf,
    owner: Process,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    intent: Intent,
    #[serde(deserialize_with = "required_optional")]
    owner: Option<Process>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Process {
    pid: u32,
    boot: Uuid,
    birth: u64,
}

impl Coordinator {
    /// Create or verify this application's private authority directory.
    pub fn open(root: &Path) -> Result<Self, String> {
        let name = root
            .file_name()
            .ok_or("Missing Pi ownership directory name.")?;
        let parent = root
            .parent()
            .ok_or("Missing Pi ownership directory parent.")?;
        let root = parent
            .canonicalize()
            .map_err(|error| error.to_string())?
            .join(name);
        private_directory(&root, true)?;
        Ok(Self { root })
    }

    /// Lock and read the last durable state for one exact Guild session.
    pub fn claim(&self, session: SessionId) -> Result<Claim, String> {
        private_directory(&self.root, false)?;
        let directory = self.root.join(session.to_string());
        private_directory(&directory, true)?;
        let coordinator_path = directory.join("coordinator.lock");
        let record_path = directory.join("owner.json");
        let new_record = match fs::symlink_metadata(&record_path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            Err(error) => return Err(error.to_string()),
            Ok(_) => false,
        };
        let lifetime_path = directory.join("lifetime.lock");
        if new_record && (path_known(&coordinator_path)? || path_known(&lifetime_path)?) {
            return Err("The Pi ownership journal is missing from an existing session.".into());
        }
        let coordinator = file(&coordinator_path, new_record)?;
        if !lock(&coordinator)? {
            return Err("Another coordinator owns this Pi session.".into());
        }
        verify_named(&coordinator, &coordinator_path)?;
        // A competing first claimant may have initialized and released
        // the lock after our first stat. Recheck while holding the claim.
        let initialize = new_record && !path_known(&record_path)?;
        file(&lifetime_path, initialize)?;
        if initialize {
            write_record(&directory, &Record::default())?;
        }
        // Also makes a rename durable if the previous writer lost its final
        // fsync acknowledgement after a successful atomic rename.
        sync_directory(&directory)?;
        let record = read_record(&record_path)?;
        Ok(Claim {
            directory,
            _coordinator: coordinator,
            record,
            uncertain: false,
        })
    }
}

impl Claim {
    /// The lifetime lock path supplied to the private PTY child.
    pub fn lease_path(&self) -> PathBuf {
        self.directory.join("lifetime.lock")
    }

    /// The last durably committed active identity. Its leaf may be empty
    /// until a newly opened Pi persists its first message.
    pub fn current(&self) -> Option<&SavedBinding> {
        self.record.committed.as_ref().map(|value| &value.binding)
    }

    /// The previously observed persisted identity to qualify for restoration.
    pub fn resumable(&self) -> Option<&SavedBinding> {
        self.current().filter(|binding| binding.is_sealed())
    }

    /// Whether there is a pending reservation needing a bind or reconciliation.
    pub fn pending(&self) -> Option<&Intent> {
        self.record.pending.as_ref().map(|value| &value.intent)
    }

    /// Check before allocating a candidate. Reservation repeats the same
    /// owner check and holds the free lifetime lease through its write.
    pub fn check_stopped(&self, expected: Option<&SavedBinding>) -> Result<(), String> {
        self.stopped(expected).map(drop)
    }

    /// Persist a fresh or restored intent before starting the wrapper.
    pub fn reserve(
        &mut self,
        expected: Option<&SavedBinding>,
        intent: Intent,
    ) -> Result<(), String> {
        let _free = self.stopped(expected)?;
        if expected.is_some_and(|before| before.runtime == intent.runtime || !before.is_sealed()) {
            return Err("Pi requires a new runtime and a sealed saved binding.".into());
        }
        validate_intent(expected, &intent)?;
        self.record.pending = Some(Pending {
            intent,
            owner: None,
        });
        self.persist()
    }

    fn stopped(&self, expected: Option<&SavedBinding>) -> Result<File, String> {
        self.check()?;
        if self.pending().is_some() || self.current() != expected {
            return Err("The current Pi binding changed or a launch is already reserved.".into());
        }
        let free = self.free_lifetime()?;
        if let Some(before) = &self.record.committed
            && !before.owner.gone()?
        {
            return Err("The previous Pi runtime is still live.".into());
        }
        Ok(free)
    }

    /// Persist the exact child process ownership before granting one exec.
    /// The caller verifies the peer is its newly started PTY's child.
    pub fn grant(
        &mut self,
        child: super::WaitingChild,
        owns_peer: impl FnOnce(u32) -> bool,
    ) -> Result<(), String> {
        self.check()?;
        self.require_lifetime()?;
        let pending = self
            .record
            .pending
            .as_mut()
            .ok_or("No reserved Pi launch.")?;
        if pending.intent.runtime != child.runtime
            || pending.owner.is_some()
            || !owns_peer(child.pid)
        {
            return Err("The waiting child is outside the reserved Pi launch.".into());
        }
        let owner = Process::capture(child.pid)?;
        pending.owner = Some(owner);
        self.persist()?;
        // A lost or failed reply leaves a durable pending process identity.
        child.grant()
    }

    /// Commit the native first bind. Call on the desktop's journal worker
    /// and withhold normal input until the successful result reaches the window.
    pub fn bind_initial(
        &mut self,
        store: &PrivateStore,
        pid: u32,
        observed: &ObservedBinding<'_>,
    ) -> Result<(), String> {
        self.check()?;
        let pending = self
            .record
            .pending
            .as_ref()
            .ok_or("No reserved Pi launch.")?;
        let owner = pending
            .owner
            .as_ref()
            .ok_or("The Pi child was never granted an exec.")?;
        let intent = &pending.intent;
        if owner.pid != pid
            || !owner.matches_live()?
            || observed.runtime != intent.runtime
            || observed.generation != 1
            || observed.id != intent.id
            || observed.cwd != intent.cwd
        {
            return Err("Pi did not bind to its reserved launch and first instance.".into());
        }
        self.require_lifetime()?;
        let binding = if let Some(restore) = &intent.restore {
            if self.current() != Some(restore.source()) {
                return Err("The stopped Pi binding changed after reservation.".into());
            }
            store.verify_binding(restore, observed)?
        } else {
            if self.current().is_some() || !observed.leaf.is_empty() {
                return Err("Fresh Pi supplied an unexpected saved conversation.".into());
            }
            validate_path(&intent.directory, observed.path, false)?;
            SavedBinding::from(observed)
        };
        let pending = self.record.pending.take().ok_or("No reserved Pi launch.")?;
        let owner = pending
            .owner
            .ok_or("The Pi child was never granted an exec.")?;
        self.record.committed = Some(Committed {
            binding,
            directory: pending.intent.directory,
            owner,
        });
        self.persist()
    }

    /// Save a leaf observation or a subsequent native binding belonging to
    /// the same process. User-approved switch policy belongs to the caller.
    pub fn checkpoint(
        &mut self,
        expected: &SavedBinding,
        pid: u32,
        observed: &ObservedBinding<'_>,
    ) -> Result<(), String> {
        self.check()?;
        if self.pending().is_some() || self.current() != Some(expected) {
            return Err("The saved Pi binding changed before checkpoint.".into());
        }
        let current = self
            .record
            .committed
            .as_ref()
            .ok_or("No committed Pi binding.")?;
        if current.owner.pid != pid
            || !current.owner.matches_live()?
            || observed.runtime != expected.runtime
            || observed.cwd != expected.cwd
        {
            return Err("The checkpoint is outside the current Pi runtime.".into());
        }
        let same = observed.id == expected.id && observed.path == expected.path;
        if !(observed.generation == expected.generation && same
            || expected.generation.checked_add(1) == Some(observed.generation))
        {
            return Err("The Pi checkpoint is stale or skipped a runtime generation.".into());
        }
        validate_path(&current.directory, observed.path, !observed.leaf.is_empty())?;
        self.require_lifetime()?;
        let store = PrivateStore::open(
            current
                .directory
                .parent()
                .ok_or("Missing private Pi session store.")?,
        )?;
        let binding = store.seal_checkpoint(observed, Some(expected))?;
        let current = self
            .record
            .committed
            .as_mut()
            .ok_or("No committed Pi binding.")?;
        current.binding = binding;
        self.persist()
    }

    /// Retire a failed pending launch after proving no native writer remains.
    /// Leaves both generations' files available for manual inspection.
    pub fn reconcile_pending(&mut self) -> Result<Option<Uuid>, String> {
        self.check()?;
        let Some(pending) = self.record.pending.as_ref() else {
            return Ok(None);
        };
        let _free = self.free_lifetime()?;
        if let Some(owner) = &pending.owner
            && !owner.gone()?
        {
            return Err("The pending Pi runtime may still own its generation.".into());
        }
        let runtime = pending.intent.runtime;
        self.record.pending = None;
        self.persist()?;
        Ok(Some(runtime))
    }

    fn check(&self) -> Result<(), String> {
        if self.uncertain {
            return Err(
                "The Pi ownership journal needs to be reopened after a failed write.".into(),
            );
        }
        private_directory(&self.directory, false)?;
        verify_named(&self._coordinator, &self.directory.join("coordinator.lock"))
    }

    fn free_lifetime(&self) -> Result<File, String> {
        let path = self.lease_path();
        let lease = file(&path, false)?;
        if !lock(&lease)? {
            return Err("A Pi runtime still holds this session's lifetime lease.".into());
        }
        verify_named(&lease, &path)?;
        Ok(lease)
    }

    fn require_lifetime(&self) -> Result<(), String> {
        let path = self.lease_path();
        let lease = file(&path, false)?;
        if lock(&lease)? {
            return Err("The Pi runtime no longer holds its lifetime lease.".into());
        }
        verify_named(&lease, &path)
    }

    fn persist(&mut self) -> Result<(), String> {
        self.uncertain = true;
        self.check_named()?;
        write_record(&self.directory, &self.record)?;
        self.uncertain = false;
        Ok(())
    }

    fn check_named(&self) -> Result<(), String> {
        verify_named(&self._coordinator, &self.directory.join("coordinator.lock"))
    }
}

fn validate_intent(expected: Option<&SavedBinding>, intent: &Intent) -> Result<(), String> {
    if intent.runtime.is_nil()
        || intent.id.is_nil()
        || !intent.directory.is_absolute()
        || intent.directory.canonicalize().as_deref().ok() != Some(intent.directory.as_path())
        || intent.cwd.canonicalize().as_deref().ok() != Some(intent.cwd.as_path())
        || !intent.cwd.is_dir()
    {
        return Err("Invalid canonical worktree or private Pi runtime location.".into());
    }
    private_directory(&intent.directory, false)?;
    match (&intent.restore, expected) {
        (Some(restore), Some(before))
            if restore.source() == before
                && restore.runtime() == intent.runtime
                && restore.destination().parent() == Some(intent.directory.as_path())
                && before.id == intent.id
                && before.cwd == intent.cwd =>
        {
            Ok(())
        }
        (None, None)
            if fs::read_dir(&intent.directory)
                .map_err(|error| error.to_string())?
                .next()
                .is_none() =>
        {
            Ok(())
        }
        _ => Err("The Pi launch intent does not match the current ownership record.".into()),
    }
}

fn validate_path(directory: &Path, path: &Path, persisted: bool) -> Result<(), String> {
    private_directory(directory, false)?;
    if path.parent() != Some(directory) || path.extension().is_none_or(|ext| ext != "jsonl") {
        return Err("The bound Pi transcript is outside the reserved private directory.".into());
    }
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && super::owned(&info) && info.nlink() == 1 => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !persisted => Ok(()),
        _ => Err("The bound Pi transcript was replaced.".into()),
    }
}

fn path_known(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.to_string()),
    }
}

fn read_record(path: &Path) -> Result<Record, String> {
    let file = file(path, false)?;
    let mut bytes = Vec::new();
    (&file)
        .take(RECORD_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    verify_named(&file, path)?;
    if bytes.len() as u64 > RECORD_LIMIT {
        return Err("The Pi ownership journal exceeds its size limit.".into());
    }
    let record: Record = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid Pi ownership journal: {error}"))?;
    if record.version != RECORD_VERSION {
        return Err("Unsupported Pi ownership journal version.".into());
    }
    Ok(record)
}

fn write_record(directory: &Path, record: &Record) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > RECORD_LIMIT {
        return Err("The Pi ownership journal exceeds its size limit.".into());
    }
    let mut temporary =
        tempfile::NamedTempFile::new_in(directory).map_err(|error| error.to_string())?;
    temporary
        .write_all(&bytes)
        .and_then(|()| temporary.as_file().sync_all())
        .map_err(|error| error.to_string())?;
    temporary
        .persist(directory.join("owner.json"))
        .map_err(|error| error.to_string())?;
    sync_directory(directory)
}

impl Process {
    fn capture(pid: u32) -> Result<Self, String> {
        let boot = boot()?;
        let birth = super::super::ownership::monotonic_birth(pid as i32)
            .ok_or("The Pi process generation could not be identified.")?;
        Ok(Self { pid, boot, birth })
    }

    fn matches_live(&self) -> Result<bool, String> {
        Ok(boot()? == self.boot
            && super::super::ownership::monotonic_birth(self.pid as i32) == Some(self.birth))
    }

    fn gone(&self) -> Result<bool, String> {
        if self.pid == 0 || self.pid > i32::MAX as u32 || self.birth == 0 {
            return Err("The previous Pi process identity is invalid.".into());
        }
        if boot()? != self.boot {
            return Ok(true);
        }
        if let Some(birth) = super::super::ownership::monotonic_birth(self.pid as i32) {
            return Ok(birth != self.birth);
        }
        // SAFETY: signal zero only observes the process table. No signal is sent.
        if unsafe { libc::kill(self.pid as i32, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return Ok(true);
        }
        Err("The previous Pi process could not be accounted for.".into())
    }
}

#[cfg(target_os = "linux")]
fn boot() -> Result<Uuid, String> {
    let value =
        fs::read_to_string("/proc/sys/kernel/random/boot_id").map_err(|error| error.to_string())?;
    Uuid::parse_str(value.trim()).map_err(|error| error.to_string())
}

#[cfg(target_os = "macos")]
fn boot() -> Result<Uuid, String> {
    let mut bytes = [0u8; 64];
    let mut length = bytes.len();
    // SAFETY: sysctlbyname reads a static name and writes at most length bytes.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            bytes.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 || length > bytes.len() {
        return Err("The system boot identity is unavailable.".into());
    }
    let value = std::ffi::CStr::from_bytes_until_nul(&bytes[..length])
        .ok()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| Uuid::parse_str(value).ok());
    value.ok_or_else(|| "Invalid system boot identity.".into())
}
