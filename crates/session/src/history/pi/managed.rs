//! Staging for restoration of a Guild-owned Pi session.
//!
//! The window must prove that the old runtime stopped, serialize admission,
//! and hold its lease through binding and the durable current-path swap.
//! This module validates storage and the binding, independent of the window.

use super::{header, matches_cwd, open};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use uuid::Uuid;

/// Limit for the entire managed restoration snapshot, in bytes.
pub const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;

const GENERATION_PREFIX: &str = "run-";
const LEAF_MARKER: &str = "guild.managed-leaf-v1";

/// The verified identity of a private runtime. A persisted checkpoint also
/// carries the exact file identity and content of the observed leaf.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SavedBinding {
    /// Window-issued identity for the whole native process.
    pub runtime: Uuid,
    /// Monotonic extension instance within that process, starting at one.
    pub generation: u64,
    /// UUID stored in the exact Pi session header.
    pub id: Uuid,
    /// Absolute transcript pathname.
    pub path: PathBuf,
    /// Canonical original worktree path.
    pub cwd: PathBuf,
    /// Last committed leaf reported by the owned Pi adapter.
    pub leaf: String,
    #[serde(default)]
    seal: Option<Fingerprint>,
}

impl SavedBinding {
    /// Device and inode of the durably accepted file, when a checkpoint exists.
    pub fn file_identity(&self) -> Option<(u64, u64)> {
        self.seal.as_ref().map(|seal| (seal.device, seal.inode))
    }

    /// Whether the owned observation has a validated on-disk checkpoint.
    pub fn is_sealed(&self) -> bool {
        !self.leaf.is_empty() && self.seal.is_some()
    }
}

impl From<&ObservedBinding<'_>> for SavedBinding {
    fn from(observed: &ObservedBinding<'_>) -> Self {
        Self {
            runtime: observed.runtime,
            generation: observed.generation,
            id: observed.id,
            path: observed.path.to_owned(),
            cwd: observed.cwd.to_owned(),
            leaf: observed.leaf.to_owned(),
            seal: None,
        }
    }
}

/// The new runtime's first attested binding as observed by its owner.
pub struct ObservedBinding<'a> {
    /// Window-issued identity for the whole native process.
    pub runtime: Uuid,
    /// Monotonic extension instance within that process, starting at one.
    pub generation: u64,
    /// UUID stored in the exact Pi session header.
    pub id: Uuid,
    /// Absolute transcript pathname.
    pub path: &'a Path,
    /// Canonical original worktree path.
    pub cwd: &'a Path,
    /// Last committed leaf reported by the owned Pi adapter.
    pub leaf: &'a str,
}

/// The window-configured location of Guild-owned Pi generations.
pub struct PrivateStore(PathBuf);

/// An unreserved directory is removed when dropped. Reserve before giving
/// its path to Pi, and do not remove a reserved directory without proving
/// that it has no current binding and the prospective child stopped.
pub struct UnreservedGeneration(TempDir);

impl UnreservedGeneration {
    /// Persist the private directory and return its path.
    pub fn reserve(self) -> Result<PathBuf, String> {
        let directory = self.0.path();
        sync_directory(directory)?;
        sync_directory(
            directory
                .parent()
                .ok_or("Missing private Pi store parent.")?,
        )?;
        Ok(self.0.keep())
    }
}

/// An on-disk copy that may still be safely abandoned before spawning Pi.
pub struct StagedRestore {
    generation: UnreservedGeneration,
    transition: Transition,
}

impl StagedRestore {
    /// Absolute path of the staged transcript.
    pub fn destination(&self) -> &Path {
        self.transition.destination()
    }

    /// Preserve the candidate directory. The caller must durably record
    /// the returned descriptor before spawning its process.
    pub fn reserve(self) -> Result<Transition, String> {
        self.generation.reserve()?;
        Ok(self.transition)
    }
}

/// Durable descriptor for reattachment and the current-binding swap.
/// Keeping this value does not authorize another launch.
#[derive(Debug, Deserialize, Serialize)]
pub struct Transition {
    source: SavedBinding,
    destination: PathBuf,
    runtime: Uuid,
    staged_file: Fingerprint,
}

impl Transition {
    /// Previous binding to compare against the window's durable record.
    pub fn source(&self) -> &SavedBinding {
        &self.source
    }

    /// Absolute path of the staged transcript.
    pub fn destination(&self) -> &Path {
        &self.destination
    }

    /// Owned runtime expected to bind the new transcript.
    pub fn runtime(&self) -> Uuid {
        self.runtime
    }
}

impl PrivateStore {
    /// Open the existing per-user store in Guild's state directory.
    pub fn open(root: &Path) -> Result<Self, String> {
        let root = fs::canonicalize(root).map_err(|error| error.to_string())?;
        check_directory(&root)?;
        Ok(Self(root))
    }

    /// Allocate a new exclusive directory for a fresh or restored runtime.
    pub fn allocate(&self) -> Result<UnreservedGeneration, String> {
        check_directory(&self.0)?;
        let directory = tempfile::Builder::new()
            .prefix(GENERATION_PREFIX)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.0)
            .map_err(|error| format!("Cannot allocate a private Pi directory: {error}"))?;
        check_directory(directory.path())?;
        Ok(UnreservedGeneration(directory))
    }

    /// Seal a leaf from the owned active runtime before the caller persists it.
    /// Continuing on the same file must preserve its inode and all previously
    /// sealed bytes. An empty fresh session can be active without a checkpoint.
    pub fn seal_checkpoint(
        &self,
        observed: &ObservedBinding<'_>,
        before: Option<&SavedBinding>,
    ) -> Result<SavedBinding, String> {
        let mut binding = SavedBinding::from(observed);
        let same_file = before.filter(|before| before.path == binding.path);
        if binding.leaf.is_empty() {
            if same_file.is_some_and(|before| !before.leaf.is_empty()) {
                return Err("Pi cannot clear a saved leaf on the same file.".into());
            }
            return Ok(binding);
        }

        let (bytes, current) = self.snapshot(&binding.path, true)?;
        validate(&bytes, &binding)?;
        if let Some(before) = same_file
            && (before.id != binding.id
                || match &before.seal {
                    Some(seal) => !seal.is_prefix_of(&current, &bytes),
                    None => !before.leaf.is_empty(),
                })
        {
            return Err("The active Pi file changed outside its saved append history.".into());
        }
        binding.seal = Some(current);
        Ok(binding)
    }

    /// Copy the complete authored tree into a new private generation before
    /// Pi may open its staged file. The caller resolves the source from the
    /// current managed record and guards against a live original child.
    pub fn stage(&self, source: &SavedBinding, runtime: Uuid) -> Result<StagedRestore, String> {
        if source.runtime == runtime || source.generation == 0 {
            return Err("Pi restoration requires a new runtime.".into());
        }
        if !source.is_sealed() {
            return Err("The Pi session has no durable transcript checkpoint.".into());
        }
        let (bytes, source_file) = self.snapshot(&source.path, false)?;
        if source.seal.as_ref() != Some(&source_file) {
            return Err("The Pi session file changed after its durable checkpoint.".into());
        }
        validate(&bytes, source)?;

        let generation = self.allocate()?;
        let destination = generation.0.path().join(
            source
                .path
                .file_name()
                .ok_or("Missing Pi session file name.")?,
        );
        let mut target = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&destination)
            .map_err(|error| format!("Cannot create a staged Pi session: {error}"))?;
        target
            .write_all(&bytes)
            .and_then(|()| target.sync_all())
            .map_err(|error| format!("Cannot persist a staged Pi session: {error}"))?;
        let staged_file = Fingerprint::of(
            &target.metadata().map_err(|error| error.to_string())?,
            &bytes,
        );
        let transition = Transition {
            source: source.clone(),
            destination,
            runtime,
            staged_file,
        };
        Ok(StagedRestore {
            generation,
            transition,
        })
    }

    /// Check the match immediately before the window's binding swap while
    /// it still holds the launch lease and normal input is withheld.
    pub fn verify_binding(
        &self,
        transition: &Transition,
        observed: &ObservedBinding<'_>,
    ) -> Result<SavedBinding, String> {
        let source = &transition.source;
        if source.runtime == transition.runtime
            || source.generation == 0
            || source.path.parent() == transition.destination.parent()
            || observed.runtime != transition.runtime
            || observed.generation != 1
            || observed.id != source.id
            || observed.path != transition.destination
            || observed.cwd != source.cwd
            || observed.leaf != source.leaf
        {
            return Err(
                "Pi did not bind the staged conversation on its first runtime generation.".into(),
            );
        }
        let (_, current_source) = self.snapshot(&source.path, false)?;
        let (_, current_staged) = self.snapshot(&transition.destination, false)?;
        if source.seal.as_ref() != Some(&current_source) || current_staged != transition.staged_file
        {
            return Err("A Pi session file changed after staging.".into());
        }
        let mut binding = SavedBinding::from(observed);
        binding.seal = Some(current_staged);
        Ok(binding)
    }

    fn snapshot(&self, path: &Path, durable: bool) -> Result<(Vec<u8>, Fingerprint), String> {
        check_directory(&self.0)?;
        let parent = path.parent().ok_or("Missing Pi session directory.")?;
        let direct_child = parent.parent() == Some(self.0.as_path())
            && parent.file_name().is_some_and(|name| {
                name.as_encoded_bytes()
                    .starts_with(GENERATION_PREFIX.as_bytes())
            });
        if !direct_child
            || path
                .extension()
                .is_none_or(|extension| extension != "jsonl")
        {
            return Err("The Pi session is outside its private store.".into());
        }
        check_directory(parent)?;

        let file = open(path)?;
        let original = file.metadata().map_err(|error| error.to_string())?;
        if !owned(&original) || original.nlink() != 1 || original.len() > MAX_SNAPSHOT_BYTES {
            return Err("The Pi session is not a bounded, privately owned file.".into());
        }
        let mut bytes = Vec::new();
        (&file)
            .take(MAX_SNAPSHOT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("Cannot read a private Pi session: {error}"))?;

        if durable {
            file.sync_all()
                .map_err(|error| format!("Cannot persist a private Pi checkpoint: {error}"))?;
            sync_directory(parent)?;
        }
        let fingerprint = Fingerprint::of(&original, &bytes);
        let after = file.metadata().map_err(|error| error.to_string())?;
        let at_path = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
        if bytes.len() as u64 != original.len()
            || !fingerprint.matches_metadata(&after)
            || !fingerprint.matches_metadata(&at_path)
        {
            return Err("The Pi session file changed while it was being staged.".into());
        }
        Ok((bytes, fingerprint))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Fingerprint {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    digest: [u8; 32],
}

impl Fingerprint {
    fn of(metadata: &fs::Metadata, bytes: &[u8]) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            digest: Sha256::digest(bytes).into(),
        }
    }

    fn is_prefix_of(&self, current: &Self, bytes: &[u8]) -> bool {
        let previous = usize::try_from(self.len)
            .ok()
            .and_then(|len| bytes.get(..len));
        self.device == current.device
            && self.inode == current.inode
            && previous.is_some_and(|prefix| Sha256::digest(prefix)[..] == self.digest)
    }

    fn matches_metadata(&self, metadata: &fs::Metadata) -> bool {
        metadata.is_file()
            && owned(metadata)
            && metadata.nlink() == 1
            && self.device == metadata.dev()
            && self.inode == metadata.ino()
            && self.len == metadata.len()
            && self.modified == (metadata.mtime(), metadata.mtime_nsec())
            && self.changed == (metadata.ctime(), metadata.ctime_nsec())
    }
}

fn owned(metadata: &fs::Metadata) -> bool {
    // SAFETY: geteuid takes no arguments and has no memory preconditions.
    metadata.uid() == unsafe { libc::geteuid() }
}

fn check_directory(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || !owned(&metadata) || metadata.mode() & 0o777 != 0o700 {
        return Err("The Pi session directory must be private to its owner.".into());
    }
    Ok(())
}

fn sync_directory(path: &Path) -> Result<(), String> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| format!("Cannot persist the private Pi directory: {error}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    id: &'a str,
    #[serde(borrow)]
    parent_id: Parent<'a>,
    custom_type: Option<&'a str>,
}

// A required field whose value may be JSON null for a root entry.
#[derive(Clone, Copy, Deserialize)]
#[serde(untagged)]
enum Parent<'a> {
    Entry(&'a str),
    Root,
}

impl<'a> Parent<'a> {
    fn id(self) -> Option<&'a str> {
        match self {
            Self::Entry(id) => Some(id),
            Self::Root => None,
        }
    }
}

fn validate(bytes: &[u8], source: &SavedBinding) -> Result<(), String> {
    let whole = bytes
        .strip_suffix(b"\n")
        .ok_or("Incomplete Pi session file.")?;
    let mut lines = whole.split(|byte| *byte == b'\n');
    let header = header(lines.next().ok_or("Missing Pi session header.")?)?;
    if header.id != source.id.to_string() {
        return Err("The private Pi session has a different UUID.".into());
    }
    if !matches_cwd(&header, &source.cwd) {
        return Err("The private Pi session belongs to a different original worktree.".into());
    }

    let mut seen = HashSet::new();
    let mut leaf = None;
    for (index, line) in lines.enumerate() {
        let invalid = || format!("Invalid private Pi session entry on line {}.", index + 2);
        let entry: Entry<'_> = serde_json::from_slice(line).map_err(|_| invalid())?;
        if entry.kind == "session"
            || entry.kind.is_empty()
            || entry.id.is_empty()
            || entry
                .parent_id
                .id()
                .is_some_and(|parent| !seen.contains(parent))
            || !seen.insert(entry.id)
        {
            return Err(invalid());
        }
        validate_payload(entry.kind, line).ok_or_else(invalid)?;
        if entry.custom_type == Some(LEAF_MARKER) {
            validate_marker(line, entry.parent_id).ok_or_else(invalid)?;
        }
        leaf = Some(entry.id);
    }
    if leaf != Some(source.leaf.as_str()) {
        return Err("Cannot prove the saved Pi branch matches the retired runtime.".into());
    }
    Ok(())
}

fn validate_marker(line: &[u8], parent: Parent<'_>) -> Option<()> {
    #[derive(Deserialize)]
    struct Details<'a> {
        #[serde(borrow)]
        parent: Parent<'a>,
    }

    #[derive(Deserialize)]
    struct Marker<'a> {
        #[serde(rename = "type")]
        kind: &'a str,
        #[serde(borrow)]
        data: Details<'a>,
    }

    let marker: Marker<'_> = serde_json::from_slice(line).ok()?;
    (marker.kind == "custom" && marker.data.parent.id() == parent.id()).then_some(())
}

fn validate_payload(kind: &str, line: &[u8]) -> Option<()> {
    match kind {
        "message" | "context_edit" | "custom_message" => {}
        _ => return Some(()),
    }
    let row: serde_json::Value = serde_json::from_slice(line).ok()?;
    let named = |value: &serde_json::Value, name| {
        value
            .get(name)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    let content = |value: &serde_json::Value, allow_string| {
        if value.is_null() || (allow_string && value.is_string()) {
            return true;
        }
        value
            .as_array()
            .is_some_and(|parts| parts.iter().all(|part| named(part, "type")))
    };

    match kind {
        "message" => {
            let message = row.get("message")?;
            let role = message
                .get("role")?
                .as_str()
                .filter(|role| !role.is_empty())?;
            let body = &message["content"];
            let supported = match role {
                "system" | "user" | "custom" => content(body, true),
                "assistant" | "toolResult" => content(body, false),
                // Pi extensions can register messages with other payloads.
                _ => true,
            };
            supported.then_some(())
        }
        "context_edit" => {
            let replacement = row.get("replacement")?;
            (named(&row, "targetId")
                && (replacement.is_null()
                    || replacement
                        .get("content")
                        .is_some_and(|value| content(value, true))))
            .then_some(())
        }
        "custom_message" => {
            (named(&row, "customType") && content(&row["content"], true)).then_some(())
        }
        _ => Some(()),
    }
}
