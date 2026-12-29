use crate::Failure;
use guild_session::{
    HarnessKind,
    codex_transcript::SessionStartBoundary,
    server::{
        client::{AgentReconnect, Command},
        rpc,
    },
};
use guild_terminal::terminal::{continuation, ownership};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) const UNPROVEN: Failure = (
    rpc::ADMISSION_REFUSED,
    "managed launch quiescence is unverified",
);
const HISTORY: Failure = (
    rpc::ADMISSION_REFUSED,
    "exact stopped conversation could not be qualified",
);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Stopped {
    pub cwd: PathBuf,
    pub leader: Option<u32>,
    pub prefix: String,
}

impl Stopped {
    pub fn inspect_fresh_retry(
        &self,
        command: &Command,
        agent: &guild_session::server::client::ManagedAgent,
        until: Instant,
    ) -> Result<(), Failure> {
        self.inspect_generation(command)?;
        if agent.harness == HarnessKind::Claude {
            let conversation = agent.conversation.as_deref().ok_or(HISTORY)?;
            inspect_unused_claude(conversation, until)?;
        }
        Ok(())
    }

    fn inspect_generation(&self, command: &Command) -> Result<(), Failure> {
        if command.cwd.canonicalize().ok().as_ref() != Some(&self.cwd) {
            return Err(HISTORY);
        }
        if let Some(leader) = self.leader {
            ownership::quiescent_session(leader).map_err(|_| UNPROVEN)?;
        }
        Ok(())
    }

    pub fn inspect(
        &self,
        target: &AgentReconnect,
        command: &Command,
        startup: bool,
        until: Instant,
    ) -> Result<Option<SessionStartBoundary>, Failure> {
        self.inspect_generation(command)?;
        if target.harness == HarnessKind::OpenCode {
            return inspect_opencode(target, &self.cwd, command, until).map(|()| None);
        }
        inspect_history(target, &self.cwd, startup, until).map_err(|_| HISTORY)
    }
}

fn inspect_unused_claude(id: &str, until: Instant) -> Result<(), Failure> {
    use std::io::ErrorKind::NotFound;
    uuid::Uuid::parse_str(id).map_err(|_| HISTORY)?;
    let projects = guild_session::transcript::projects_dir();
    match std::fs::read_dir(projects) {
        Ok(entries) => {
            for entry in entries {
                if Instant::now() >= until {
                    return Err(HISTORY);
                }
                let entry = entry.map_err(|_| HISTORY)?;
                let kind = entry.file_type().map_err(|_| HISTORY)?;
                if kind.is_dir() || kind.is_symlink() {
                    match entry.path().join(format!("{id}.jsonl")).symlink_metadata() {
                        Err(error) if error.kind() == NotFound => {}
                        _ => return Err(HISTORY),
                    }
                }
            }
        }
        Err(error) if error.kind() == NotFound => {}
        Err(_) => return Err(HISTORY),
    }
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args(["-axww", "-o", "pid=,ppid=,args="]);
    let out = continuation::inspect_command(ps, until).map_err(|_| UNPROVEN)?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(UNPROVEN);
    }
    let output = std::str::from_utf8(&out.stdout).map_err(|_| UNPROVEN)?;
    if !continuation::checked_holders(output, id)
        .map_err(|_| UNPROVEN)?
        .is_empty()
    {
        return Err(UNPROVEN);
    }
    Ok(())
}

fn inspect_history(
    target: &AgentReconnect,
    cwd: &Path,
    startup: bool,
    until: Instant,
) -> Result<Option<SessionStartBoundary>, ()> {
    let conversation = &target.conversation;
    match target.harness {
        HarnessKind::Claude => {
            uuid::Uuid::parse_str(conversation).map_err(|_| ())?;
            let projects = guild_session::transcript::projects_dir();
            let mut exact = None;
            for directory in std::fs::read_dir(&projects).map_err(|_| ())? {
                let candidate = directory
                    .map_err(|_| ())?
                    .path()
                    .join(format!("{conversation}.jsonl"));
                match candidate.metadata() {
                    Ok(metadata) if metadata.is_file() && exact.is_none() => {
                        exact = Some(candidate)
                    }
                    Ok(_) => return Err(()),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) => {}
                    Err(_) => return Err(()),
                }
            }
            let file = exact.ok_or(())?;
            if !guild_session::transcript::has_conversation(&projects, conversation) {
                return Err(());
            }
            let input = std::fs::File::open(&file).map_err(|_| ())?;
            let len = input.metadata().map_err(|_| ())?.len();
            let (saved, _) =
                guild_session::history::claude::read(&mut std::io::BufReader::new(input), len)
                    .ok_or(())?;
            if saved != cwd {
                return Err(());
            }
            continuation::inspect_until(conversation, &file, until)
                .map(|()| None)
                .map_err(|_| ())
        }
        HarnessKind::Codex => {
            uuid::Uuid::parse_str(conversation).map_err(|_| ())?;
            let file = guild_session::codex_transcript::path(
                &guild_session::harness::CodexHarness::home(),
                conversation,
            )
            .ok_or(())?;
            use std::io::{BufRead, Read};
            let input = std::fs::File::open(&file).map_err(|_| ())?;
            let mut line = String::new();
            let size = std::io::BufReader::new(&input)
                .take(64 * 1024)
                .read_line(&mut line)
                .map_err(|_| ())?;
            let meta: serde_json::Value = serde_json::from_str(&line).map_err(|_| ())?;
            if size >= 64 * 1024
                || meta["type"] != "session_meta"
                || meta["payload"]["id"] != conversation.as_str()
                || meta["payload"]["cwd"].as_str() != cwd.to_str()
            {
                return Err(());
            }
            continuation::inspect_pinned_until(conversation, &file, &input, None, until)
                .map_err(|_| ())?;
            if startup {
                return SessionStartBoundary::capture_pinned(&input)
                    .map(Some)
                    .ok_or(());
            }
            Ok(None)
        }
        HarnessKind::OpenCode | HarnessKind::Pi => Err(()),
    }
}

fn inspect_opencode(
    target: &AgentReconnect,
    cwd: &Path,
    command: &Command,
    until: Instant,
) -> Result<(), Failure> {
    let path = command.path.as_deref().ok_or(HISTORY)?;
    let id = &target.conversation;
    if !id.starts_with("ses_") || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(HISTORY);
    }
    let exact = || {
        if Instant::now() >= until {
            return Err(HISTORY);
        }
        let mut export = std::process::Command::new(&command.program);
        export
            .args(["session", "export", id, "--standalone"])
            .env("PATH", path)
            .current_dir(cwd);
        let output = continuation::inspect_command(export, until).map_err(|_| HISTORY)?;
        if !output.status.success() {
            return Err(HISTORY);
        }
        guild_session::history::opencode::qualify_export(&output.stdout, cwd, id)
            .map_err(|_| HISTORY)
    };
    exact()?;
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args(["-axww", "-o", "pid=,ppid=,args="]);
    let out = continuation::inspect_command(ps, until.min(Instant::now() + Duration::from_secs(2)))
        .map_err(|_| UNPROVEN)?;
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(UNPROVEN);
    }
    let ps = std::str::from_utf8(&out.stdout).map_err(|_| UNPROVEN)?;
    if !continuation::checked_holders(ps, &target.conversation)
        .map_err(|_| UNPROVEN)?
        .is_empty()
        || ps.lines().any(|line| {
            let mut fields = line.trim_start().splitn(2, char::is_whitespace);
            fields.next();
            fields
                .next()
                .and_then(|rest| rest.trim_start().split_once(char::is_whitespace))
                .is_some_and(|(_, args)| target.harness.impl_().detect_in_front(args.trim_start()))
        })
    {
        return Err((
            rpc::ADMISSION_REFUSED,
            "OpenCode has another process holder",
        ));
    }
    exact()
}
