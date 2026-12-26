use guild_session::SessionId;
use serde::Deserialize;
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MAX_HEADER: u64 = 8 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Hook {
    pub guild_session: SessionId,
    pub guild_runtime: Uuid,
    pub session_id: Option<String>,
    pub codex_session: Option<String>,
    pub oc_session: Option<String>,
    pub hook_event_name: Option<String>,
    pub opencode_event: Option<String>,
    pub agent_id: Option<String>,
    pub pi_event: Option<PiEvent>,
    transcript_path: Option<PathBuf>,
}

#[derive(Deserialize)]
pub(crate) struct PiEvent {
    pub event: String,
    pub generation: u64,
    pub pid: u32,
    pub cwd: PathBuf,
    pub id: Option<Uuid>,
    pub file: Option<PathBuf>,
}

#[derive(Clone, Copy)]
pub(crate) struct CodexBinding {
    pub session: SessionId,
    pub runtime: Uuid,
    pub conversation: Uuid,
}

pub(crate) struct CodexWitness {
    pub binding: CodexBinding,
    pub cwd: PathBuf,
    pub rollout: Rollout,
}

pub(crate) struct Rollout {
    pub path: PathBuf,
    pub key: (u64, u64),
    pub file: File,
}

impl PartialEq for Rollout {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.path == other.path
    }
}

impl Hook {
    pub(crate) fn codex_witness(&self) -> Option<CodexWitness> {
        if self.session_id.as_ref()?.parse::<SessionId>().ok()? != self.guild_session
            || self.agent_id.is_some()
            || self.oc_session.is_some()
            || self.opencode_event.is_some()
            || self.pi_event.is_some()
        {
            return None;
        }
        let conversation = Uuid::parse_str(self.codex_session.as_deref()?).ok()?;
        let home = guild_session::harness::CodexHarness::home();
        if !home.is_absolute() {
            return None;
        }
        let root = home.join("sessions").canonicalize().ok()?;
        let path = self
            .transcript_path
            .as_deref()
            .filter(|path| path.is_absolute())?;
        let path = path.canonicalize().ok()?;
        if !path.starts_with(root)
            || !path
                .file_name()?
                .to_str()?
                .ends_with(&format!("-{conversation}.jsonl"))
        {
            return None;
        }
        let file = open_regular(&path).ok()?;
        let metadata = file.metadata().ok()?;
        let mut input = BufReader::new((&file).take(64 * 1024));
        let mut line = String::new();
        input.read_line(&mut line).ok()?;
        if !line.ends_with('\n') {
            return None;
        }
        let value: serde_json::Value = serde_json::from_str(&line).ok()?;
        let meta = value.get("payload")?;
        if value["type"] != "session_meta"
            || Uuid::parse_str(meta["id"].as_str()?).ok()? != conversation
            || meta
                .get("source")
                .and_then(|source| source.get("subagent"))
                .is_some()
        {
            return None;
        }
        let cwd = Path::new(meta["cwd"].as_str()?);
        if !cwd.is_absolute() {
            return None;
        }
        Some(CodexWitness {
            binding: CodexBinding {
                session: self.guild_session,
                runtime: self.guild_runtime,
                conversation,
            },
            cwd: cwd.canonicalize().ok()?,
            rollout: Rollout {
                path,
                key: (metadata.dev(), metadata.ino()),
                file,
            },
        })
    }
}

impl CodexBinding {
    pub(crate) fn persist(self, root: &Path) -> io::Result<()> {
        let parent = root.join("conversation-identities");
        private_directory(&parent)?;
        let directory = parent.join(self.session.to_string());
        private_directory(&directory)?;
        let path = directory.join(format!("{}.json", self.conversation));
        let record = serde_json::to_vec(&serde_json::json!({
            "guild_session": self.session,
            "codex_session": self.conversation,
        }))?;
        let mut draft = tempfile::NamedTempFile::new_in(&directory)?;
        draft.write_all(&record)?;
        draft.as_file().sync_all()?;
        match draft.persist_noclobber(&path) {
            Ok(_) => (),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                let mut previous = Vec::new();
                let file = open_regular(&path)?;
                (&file).take(1025).read_to_end(&mut previous)?;
                if serde_json::from_slice::<serde_json::Value>(&previous)?
                    != serde_json::from_slice::<serde_json::Value>(&record)?
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                file.sync_all()?;
            }
            Err(error) => return Err(error.error),
        }
        File::open(directory)?.sync_all()
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

pub(crate) fn read(input: &mut impl BufRead) -> Result<(Hook, serde_json::Value), u16> {
    let mut headers = input.take(MAX_HEADER);
    let mut line = String::new();
    read_header(&mut headers, &mut line).map_err(|_| 400u16)?;
    if line != "POST /hook HTTP/1.1\r\n" && line != "POST /hook HTTP/1.0\r\n" {
        return Err(404);
    }
    let mut length = None;
    loop {
        line.clear();
        read_header(&mut headers, &mut line).map_err(|_| 400u16)?;
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(400);
            }
            length = Some(value.trim().parse::<usize>().map_err(|_| 400u16)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(400);
        }
    }
    let length = length.ok_or(411u16)?;
    if length > MAX_BODY {
        return Err(413);
    }
    let mut bytes = Vec::new();
    input
        .take(length as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| 400u16)?;
    if bytes.len() != length {
        return Err(400);
    }
    let hook: Hook = serde_json::from_slice(&bytes).map_err(|_| 403u16)?;
    let payload = if hook.codex_session.is_some()
        && hook.hook_event_name.as_deref() != Some("SessionStart")
    {
        serde_json::from_slice(&bytes).map_err(|_| 403u16)?
    } else {
        serde_json::Value::Null
    };
    Ok((hook, payload))
}

fn read_header(input: &mut io::Take<&mut impl BufRead>, line: &mut String) -> io::Result<()> {
    input.read_line(line)?;
    if input.limit() == 0 || !line.ends_with("\r\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
