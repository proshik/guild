//! Read-only Pi v3 history. The on-disk tree cannot witness a live /tree selection.

pub mod managed;
pub mod usage;

use super::{Past, one_line};
use crate::HarnessKind;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 16 * 1024 * 1024;
const INDEX_BYTES: u64 = 64 * 1024;
const MAX_FILES: usize = 2048;

#[derive(Deserialize)]
struct Header {
    #[serde(rename = "type")]
    kind: String,
    version: u64,
    id: String,
    cwd: PathBuf,
}

/// User or assistant text from a saved Pi conversation.
#[derive(Debug)]
pub struct Message {
    /// True for Pi replies, false for user messages.
    pub assistant: bool,
    /// Literal text blocks in their original order.
    pub text: String,
}

fn open(file: &Path) -> Result<File, String> {
    if !file.is_absolute() {
        return Err("Pi needs an absolute session file path.".into());
    }
    let stream = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(|err| format!("Cannot open the Pi session file: {err}"))?;
    if !stream.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Err("The Pi session path is not a regular file.".into());
    }
    Ok(stream)
}

// Pi 1.7.0's assertValidSessionId also permits IDs supplied with --session-id.
fn valid_session_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn header(line: &[u8]) -> Result<Header, String> {
    let header: Header =
        serde_json::from_slice(line).map_err(|_| "Invalid Pi session header.".to_owned())?;
    if header.kind != "session" || !valid_session_id(&header.id) {
        return Err("The Pi header has no valid session ID.".into());
    }
    if header.version != 3 {
        return Err(format!(
            "Unsupported Pi session version {}.",
            header.version
        ));
    }
    Ok(header)
}

fn matches_cwd(header: &Header, cwd: &Path) -> bool {
    header.cwd.is_absolute() && fs::canonicalize(&header.cwd).is_ok_and(|path| path == cwd)
}

fn message(entry: &Value) -> Option<Message> {
    if entry.get("type")?.as_str()? != "message" {
        return None;
    }
    let message = entry.get("message")?;
    let assistant = match message.get("role")?.as_str()? {
        "assistant" => true,
        "user" => false,
        _ => return None,
    };
    let content = message.get("content")?;
    let text = if let Some(text) = content.as_str() {
        text.to_owned()
    } else {
        content
            .as_array()?
            .iter()
            .filter_map(|block| {
                (block.get("type")?.as_str()? == "text").then_some(())?;
                block.get("text")?.as_str()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    (!text.trim().is_empty()).then_some(Message { assistant, text })
}

/// Read the sole saved branch. When Pi has persisted several branches, the
/// last append cannot prove which branch the person selected.
pub fn read(file: &Path, id: &str, cwd: &Path) -> Result<Vec<Message>, String> {
    let cwd = fs::canonicalize(cwd)
        .map_err(|err| format!("Cannot resolve the Pi session's original worktree: {err}"))?;
    let stream = open(file)?;
    let original = stream
        .metadata()
        .map_err(|err| format!("Cannot identify the Pi session file: {err}"))?;
    let mut bytes = Vec::new();
    stream
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| format!("Cannot read the Pi session: {err}"))?;
    let same_file = fs::symlink_metadata(file).is_ok_and(|current| {
        current.is_file()
            && current.dev() == original.dev()
            && current.ino() == original.ino()
            && current.len() >= bytes.len() as u64
    });
    if !same_file {
        return Err("The Pi session file changed while it was being read.".into());
    }
    if bytes.len() as u64 > MAX_BYTES {
        return Err("The Pi session exceeds the 16 MiB read limit.".into());
    }
    let mut lines = bytes.split_inclusive(|byte| *byte == b'\n');
    let first = lines
        .next()
        .filter(|line| line.ends_with(b"\n"))
        .ok_or("The Pi session has no complete header.")?;
    let header = header(first)?;
    if header.id != id {
        return Err("The Pi session file has a different session ID.".into());
    }
    if !matches_cwd(&header, &cwd) {
        return Err("The Pi session belongs to a different original worktree.".into());
    }

    let mut previous = None;
    let mut seen = HashSet::new();
    let mut messages = Vec::new();
    for (index, line) in lines.enumerate() {
        if !line.ends_with(b"\n") {
            break;
        }
        let invalid = || format!("Invalid Pi session entry on line {}.", index + 2);
        let entry: Value = serde_json::from_slice(line).map_err(|_| invalid())?;
        let entry_id = entry
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or_else(invalid)?;
        let parent = match entry.get("parentId") {
            Some(Value::Null) => None,
            Some(Value::String(parent)) => Some(parent.as_str()),
            _ => return Err(invalid()),
        };
        if !seen.insert(entry_id.to_owned()) {
            return Err(format!(
                "Duplicate Pi entry identity on line {}.",
                index + 2
            ));
        }
        if parent != previous.as_deref() {
            return Err("Cannot prove the selected Pi branch from the saved tree.".into());
        }
        previous = Some(entry_id.to_owned());
        messages.extend(message(&entry));
    }
    Ok(messages)
}

pub(super) fn agent_dir() -> PathBuf {
    std::env::var_os("PI_CODING_AGENT_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_default()
                .join(".pi/agent")
        })
}

fn configured_dir(settings: &Path) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    open(settings)
        .ok()?
        .take(INDEX_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    value
        .get("sessionDir")?
        .as_str()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// Index default and configured stores and files already bound by Guild.
pub fn recent(
    agent: &Path,
    cwd: &Path,
    bound_files: &[(PathBuf, String)],
    limit: usize,
) -> Vec<Past> {
    let Ok(canonical) = fs::canonicalize(cwd) else {
        return Vec::new();
    };
    let bucket = |path: &Path| {
        let name = path.to_string_lossy();
        let encoded = name.trim_start_matches('/').replace(['/', '\\', ':'], "-");
        agent.join("sessions").join(format!("--{encoded}--"))
    };
    let directories = [
        Some(bucket(cwd)),
        Some(bucket(&canonical)),
        std::env::var_os("PI_CODING_AGENT_SESSION_DIR").map(PathBuf::from),
        configured_dir(&canonical.join(".pi/settings.json")),
        configured_dir(&agent.join("settings.json")),
    ];
    // An independently discovered file is eligible by its own header. A
    // bound-only file must still match one of Guild's saved IDs for that path.
    let mut files: HashMap<PathBuf, Option<HashSet<&str>>> = HashMap::new();
    for (file, id) in bound_files.iter().take(MAX_FILES) {
        files
            .entry(file.clone())
            .or_default()
            .get_or_insert_with(HashSet::new)
            .insert(id.as_str());
    }
    for dir in directories
        .into_iter()
        .flatten()
        .filter(|dir| dir.is_absolute())
    {
        if let Ok(entries) = fs::read_dir(dir) {
            files.extend(
                entries
                    .take(MAX_FILES)
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.extension().is_some_and(|ext| ext == "jsonl"))
                    .map(|path| (path, None)),
            );
        }
    }
    let mut rows: Vec<_> = files
        .into_iter()
        .filter_map(|(file, ids)| index(file, &canonical, ids.as_ref()))
        .collect();
    rows.sort_by(|a, b| b.touched.cmp(&a.touched).then_with(|| a.id.cmp(&b.id)));
    rows.truncate(limit);
    rows
}

/// Read one history row from a journal-qualified file in a canonical cwd.
pub fn managed_history_row(file: PathBuf, cwd: &Path, id: &str) -> Option<Past> {
    index(file, cwd, Some(&HashSet::from([id])))
}

fn index(file: PathBuf, cwd: &Path, bound_ids: Option<&HashSet<&str>>) -> Option<Past> {
    let stream = open(&file).ok()?;
    let touched = stream.metadata().ok()?.modified().ok()?;
    let mut lines = BufReader::new(stream.take(INDEX_BYTES)).split(b'\n');
    let header = header(&lines.next()?.ok()?).ok()?;
    if !matches_cwd(&header, cwd) || bound_ids.is_some_and(|ids| !ids.contains(header.id.as_str()))
    {
        return None;
    }
    let mut title = None;
    let mut first = None;
    for line in lines.map_while(Result::ok) {
        let Ok(entry) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if entry.get("type").and_then(Value::as_str) == Some("session_info") {
            title = entry.get("name").and_then(Value::as_str).map(one_line);
        } else if first.is_none()
            && let Some(message) = message(&entry)
            && !message.assistant
        {
            first = Some(one_line(&message.text));
        }
    }
    Some(Past {
        harness: HarnessKind::Pi,
        id: header.id,
        title: title.or(first).unwrap_or_else(|| "Pi".into()),
        touched,
        pi_file: Some(file),
    })
}
