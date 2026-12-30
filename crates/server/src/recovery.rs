use crate::Failure;
use guild_session::{
    HarnessKind,
    codex_transcript::SessionStartBoundary,
    server::{
        client::{AgentReconnect, Command, ManagedOptions},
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
        options: Option<&ManagedOptions>,
        startup: bool,
        until: Instant,
    ) -> Result<Option<SessionStartBoundary>, Failure> {
        self.inspect_generation(command)?;
        if target.harness == HarnessKind::Pi {
            return Ok(None);
        }
        if target.harness == HarnessKind::OpenCode {
            return inspect_opencode(target, &self.cwd, command, options, until).map(|()| None);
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

fn opencode_export(
    cwd: &Path,
    command: &Command,
    id: &str,
    options: Option<&ManagedOptions>,
) -> Result<std::process::Command, Failure> {
    let path = command.path.as_deref().ok_or(HISTORY)?;
    let path = crate::terminals::launch_path(Some(path))?;
    let network = crate::terminals::launch_network(command, options)?;
    let mut builder = portable_pty::CommandBuilder::new(&command.program);
    builder.args(["session", "export", id, "--standalone"]);
    builder.env("PATH", &path);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GUILD_") {
            builder.env_remove(key);
        }
    }
    for (key, value) in &network {
        match value {
            Some(value) => builder.env(key, value),
            None => builder.env_remove(key),
        }
    }
    if let Some(inline) = options.and_then(|options| options.opencode_inline.as_deref()) {
        if inline.contains('\0')
            || inline.len() > 64 * 1024
            || !serde_json::from_str::<serde_json::Value>(inline)
                .is_ok_and(|value| value.is_object())
        {
            return Err(HISTORY);
        }
        builder.env("OPENCODE_CONFIG_CONTENT", inline);
    }
    let prefix = options.map_or("", |options| options.prefix.as_str());
    let builder = guild_terminal::terminal::launch_prefix::wrap_managed(
        builder,
        prefix,
        cwd,
        &crate::terminals::managed_shell(),
        &network,
    )
    .map_err(|_| HISTORY)?;
    let argv = builder.get_argv();
    let mut probe = std::process::Command::new(&argv[0]);
    probe
        .args(&argv[1..])
        .current_dir(cwd)
        .env_clear()
        .envs(builder.iter_full_env_as_str());
    Ok(probe)
}

fn inspect_opencode(
    target: &AgentReconnect,
    cwd: &Path,
    command: &Command,
    options: Option<&ManagedOptions>,
    until: Instant,
) -> Result<(), Failure> {
    let id = &target.conversation;
    if !id.starts_with("ses_")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(HISTORY);
    }
    let exact = || {
        if Instant::now() >= until {
            return Err(HISTORY);
        }
        let export = opencode_export(cwd, command, id, options)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn opencode_export_uses_the_wrapper_inline_config_and_exact_identity() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let program = cwd.join("opencode");
        std::fs::write(&program, r#"#!/bin/sh
[ "$#" = 4 ] && [ "$1" = session ] && [ "$2" = export ] && [ "$4" = --standalone ] || exit 17
[ "$GLD_EXPORT" = 'literal $HOME' ] && [ "$OPENCODE_CONFIG_CONTENT" = '{"share":"disabled"}' ] || exit 18
[ -z "${GUILD_SESSION+x}" ] && [ -z "${HTTPS_PROXY+x}" ] || exit 19
printf '{"info":{"id":"%s","directory":"%s"},"messages":[]}\n' "$3" "$PWD"
"#).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let command = Command {
            name: "OpenCode".into(),
            session: None,
            program,
            path: Some("/usr/bin:/bin".into()),
            args: Vec::new(),
            cwd: cwd.clone(),
            geometry: [80, 24],
            display: Default::default(),
            proxy: None,
        };
        let mut options = ManagedOptions {
            prefix: "/usr/bin/env GLD_EXPORT='literal $HOME'".into(),
            opencode_inline: Some(r#"{"share":"disabled"}"#.into()),
            direct: true,
            ..Default::default()
        };
        let run = |options: &ManagedOptions| {
            let export = opencode_export(&cwd, &command, "ses_fixture", Some(options)).unwrap();
            continuation::inspect_command(export, Instant::now() + Duration::from_secs(2)).unwrap()
        };
        let output = run(&options);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            guild_session::history::opencode::qualify_export(&output.stdout, &cwd, "ses_fixture")
                .is_ok()
        );
        assert!(
            guild_session::history::opencode::qualify_export(&output.stdout, &cwd, "ses_different")
                .is_err()
        );
        options.prefix.clear();
        assert_eq!(run(&options).status.code(), Some(18));
    }
}
