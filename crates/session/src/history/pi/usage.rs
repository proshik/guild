//! Read-only totals from a single Pi session tree.

use super::{header, managed::MAX_SNAPSHOT_BYTES, matches_cwd, open};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::io::Read;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

/// Stats recorded across all saved branches of one Pi conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Totals {
    /// Non-cached input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Tokens read from a prompt cache.
    pub cache_read: u64,
    /// Tokens written to a prompt cache.
    pub cache_write: u64,
    /// Pi's recorded estimate when all counted usage has a recorded cost.
    pub cost_usd: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordedUsage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost: Option<Cost>,
}

#[derive(Deserialize)]
struct Cost {
    total: Option<f64>,
}

impl Totals {
    fn add(&mut self, usage: RecordedUsage) -> Option<()> {
        self.input = self.input.checked_add(usage.input)?;
        self.output = self.output.checked_add(usage.output)?;
        self.cache_read = self.cache_read.checked_add(usage.cache_read)?;
        self.cache_write = self.cache_write.checked_add(usage.cache_write)?;
        self.cost_usd = self
            .cost_usd
            .zip(usage.cost.and_then(|cost| cost.total))
            .filter(|(_, cost)| *cost >= 0.0)
            .map(|(total, cost)| total + cost)
            .filter(|total| total.is_finite());
        Some(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Signature {
    device: u64,
    inode: u64,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Signature {
    fn of(metadata: &Metadata) -> Option<Self> {
        metadata.is_file().then_some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
}

/// Usage verified for a particular file and conversation on a worker.
#[derive(Clone, Debug)]
pub struct Snapshot {
    file: PathBuf,
    id: String,
    cwd: PathBuf,
    signature: Signature,
    totals: Option<Totals>,
}

impl Snapshot {
    /// Read the full bounded tree from the exact conversation.
    pub fn read(
        file: &Path,
        id: &str,
        cwd: &Path,
        file_identity: (u64, u64),
    ) -> Result<Self, String> {
        let (totals, signature) = read_file(file, id, cwd, file_identity)?;
        Ok(Self {
            file: file.to_owned(),
            id: id.to_owned(),
            cwd: cwd.to_owned(),
            signature,
            totals,
        })
    }

    /// Reuse the recorded totals while this same file has not changed.
    pub fn refresh(self) -> Result<Self, String> {
        let current = fs::symlink_metadata(&self.file)
            .ok()
            .and_then(|metadata| Signature::of(&metadata));
        if current == Some(self.signature) {
            return Ok(self);
        }
        Self::read(
            &self.file,
            &self.id,
            &self.cwd,
            (self.signature.device, self.signature.inode),
        )
    }

    /// Totals from the verified file, when any usage has been recorded.
    pub fn totals(&self) -> Option<Totals> {
        self.totals
    }
}

fn read_file(
    file: &Path,
    id: &str,
    cwd: &Path,
    file_identity: (u64, u64),
) -> Result<(Option<Totals>, Signature), String> {
    let cwd = fs::canonicalize(cwd).map_err(|error| error.to_string())?;
    let stream = open(file)?;
    let original = Signature::of(&stream.metadata().map_err(|error| error.to_string())?)
        .ok_or("The Pi session path is not a regular file.")?;
    if (original.device, original.inode) != file_identity {
        return Err("The accepted Pi session file was replaced.".into());
    }
    if original.len > MAX_SNAPSHOT_BYTES {
        return Err("The Pi session exceeds the usage read limit.".into());
    }
    let mut bytes = Vec::new();
    (&stream)
        .take(MAX_SNAPSHOT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let totals = sum(&bytes, id, &cwd);
    let unchanged = |metadata| Signature::of(&metadata) == Some(original);
    if bytes.len() as u64 != original.len
        || !stream.metadata().is_ok_and(unchanged)
        || !fs::symlink_metadata(file).is_ok_and(unchanged)
    {
        return Err("The Pi session changed while reading usage.".into());
    }
    Ok((totals?, original))
}

fn sum(bytes: &[u8], id: &str, cwd: &Path) -> Result<Option<Totals>, String> {
    let bytes = bytes
        .strip_suffix(b"\n")
        .ok_or("Incomplete Pi session file.")?;
    let mut lines = bytes.split(|byte| *byte == b'\n');
    let header = header(lines.next().ok_or("Missing Pi session header.")?)?;
    if header.id != id || !matches_cwd(&header, cwd) {
        return Err("The Pi session does not match its identity and worktree.".into());
    }

    let mut totals = None;
    let mut seen = HashSet::new();
    for (index, line) in lines.enumerate() {
        let invalid = || format!("Invalid Pi usage entry on line {}.", index + 2);
        let entry: Value = serde_json::from_slice(line).map_err(|_| invalid())?;
        let entry_id = entry["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(invalid)?;
        match entry.get("parentId") {
            Some(Value::Null) => {}
            Some(Value::String(parent)) if seen.contains(parent) => {}
            _ => return Err(invalid()),
        }
        if !seen.insert(entry_id.to_owned()) {
            return Err(invalid());
        }

        // Pi's native session statistics add these entries across the tree.
        let usage = match entry["type"].as_str().ok_or_else(invalid)? {
            "usage" => Some(entry.get("usage").ok_or_else(invalid)?),
            "compaction" | "branch_summary" => entry.get("usage"),
            "message" => match entry["message"]["role"]
                .as_str()
                .filter(|role| !role.is_empty())
                .ok_or_else(invalid)?
            {
                "assistant" => Some(entry["message"].get("usage").ok_or_else(invalid)?),
                "toolResult" => entry["message"].get("usage"),
                _ => None,
            },
            _ => None,
        };
        if let Some(usage) = usage {
            let usage = RecordedUsage::deserialize(usage).map_err(|_| invalid())?;
            totals
                .get_or_insert(Totals {
                    input: 0,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    cost_usd: Some(0.0),
                })
                .add(usage)
                .ok_or_else(invalid)?;
        }
    }
    Ok(totals)
}
