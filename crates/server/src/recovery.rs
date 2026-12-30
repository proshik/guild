use crate::Failure;
use guild_session::{
    HarnessKind,
    codex_transcript::SessionStartBoundary,
    server::{
        client::{AgentReconnect, Command, ManagedOptions},
        rpc,
    },
};
use guild_terminal::terminal::{continuation, opencode_service, ownership};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

pub(crate) const UNPROVEN: Failure = (
    rpc::ADMISSION_REFUSED,
    "managed launch quiescence is unverified",
);
const HISTORY: Failure = (
    rpc::ADMISSION_REFUSED,
    "exact stopped conversation could not be qualified",
);

const OPENCODE_HOLDER: Failure = (
    rpc::ADMISSION_REFUSED,
    "OpenCode has another process holder",
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stopped {
    pub cwd: PathBuf,
    pub leader: Option<u32>,
    pub prefix: String,
    pub resume_required: bool,
}

impl Stopped {
    pub fn inspect_fresh_retry(
        &self,
        command: &Command,
        agent: &guild_session::server::client::ManagedAgent,
        until: Instant,
    ) -> Result<bool, Failure> {
        self.inspect_generation(command)?;
        if agent.harness != HarnessKind::Claude {
            return Ok(false);
        }
        let conversation = agent.conversation.as_deref().ok_or(HISTORY)?;
        if let Some(file) = claude_history(conversation, until)? {
            inspect_claude(conversation, &file, &self.cwd, until).map_err(|_| HISTORY)?;
            return Ok(true);
        }
        if self.resume_required {
            return Err(HISTORY);
        }
        inspect_unused_claude(conversation, until)?;
        Ok(false)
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
        if target.harness == HarnessKind::Pi {
            return Ok(None);
        }
        inspect_history(target, &self.cwd, startup, until).map_err(|_| HISTORY)
    }

    pub fn inspect_opencode(
        &self,
        target: &AgentReconnect,
        command: &Command,
        options: Option<&ManagedOptions>,
        until: Instant,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<opencode_service::Witness>, Failure> {
        self.inspect_generation(command)?;
        inspect_opencode(target, &self.cwd, command, options, until, cancelled)
    }
}

fn claude_history(id: &str, until: Instant) -> Result<Option<PathBuf>, Failure> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    uuid::Uuid::parse_str(id).map_err(|_| HISTORY)?;
    let projects = guild_session::transcript::projects_dir();
    let mut exact = None;
    match std::fs::read_dir(projects) {
        Ok(entries) => {
            for entry in entries {
                if Instant::now() >= until {
                    return Err(HISTORY);
                }
                let file = entry
                    .map_err(|_| HISTORY)?
                    .path()
                    .join(format!("{id}.jsonl"));
                match file.symlink_metadata() {
                    Ok(metadata) if metadata.is_file() && exact.is_none() => exact = Some(file),
                    Err(error) if matches!(error.kind(), NotFound | NotADirectory) => {}
                    _ => return Err(HISTORY),
                }
            }
        }
        Err(error) if error.kind() == NotFound => {}
        Err(_) => return Err(HISTORY),
    }
    Ok(exact)
}

fn inspect_claude(id: &str, file: &Path, cwd: &Path, until: Instant) -> Result<(), ()> {
    let input = std::fs::File::open(file).map_err(|_| ())?;
    let len = input.metadata().map_err(|_| ())?.len();
    let (saved, _) =
        guild_session::history::claude::read(&mut std::io::BufReader::new(&input), len).ok_or(())?;
    if saved != cwd {
        return Err(());
    }
    continuation::inspect_pinned_until(id, file, &input, None, until).map_err(|_| ())
}

fn inspect_unused_claude(id: &str, until: Instant) -> Result<(), Failure> {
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
    if claude_history(id, until)?.is_some() {
        return Err(HISTORY);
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
            let file = claude_history(conversation, until)
                .map_err(|_| ())?
                .ok_or(())?;
            inspect_claude(conversation, &file, cwd, until).map(|()| None)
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
    shell: &str,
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
    let builder = guild_terminal::terminal::launch_prefix::wrap_managed_probe(
        builder, prefix, cwd, shell, &network,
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

fn inspect_export(
    export: std::process::Command,
    options: Option<&ManagedOptions>,
    until: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<std::process::Output, String> {
    let wrapped = options.is_some_and(|opt| !opt.prefix.trim().is_empty());
    continuation::inspect_command_cancellable(export, until, None, wrapped, cancelled)
}

fn inspect_opencode(
    target: &AgentReconnect,
    cwd: &Path,
    command: &Command,
    options: Option<&ManagedOptions>,
    until: Instant,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<opencode_service::Witness>, Failure> {
    let id = &target.conversation;
    let processes = || {
        use opencode_service::Refusal;
        let mut ps = std::process::Command::new("/bin/ps");
        ps.args(["-axww", "-o", "pid=,ppid=,args="]);
        let out = continuation::inspect_command_cancellable(ps, until, None, false, cancelled)
            .map_err(Refusal::Processes)?;
        if !out.status.success() || !out.stderr.is_empty() {
            return Err(Refusal::Processes(
                "OpenCode process snapshot failed".into(),
            ));
        }
        let ps = String::from_utf8(out.stdout)
            .map_err(|_| Refusal::Processes("OpenCode process snapshot is invalid".into()))?;
        if !continuation::checked_holders(&ps, id)
            .map_err(Refusal::Processes)?
            .is_empty()
        {
            return Err(Refusal::Holder(
                "OpenCode conversation has a process holder".into(),
            ));
        }
        Ok(ps)
    };
    inspect_opencode_with_processes(id, cwd, command, options, until, cancelled, processes)
}

fn inspect_opencode_with_processes(
    id: &str,
    cwd: &Path,
    command: &Command,
    options: Option<&ManagedOptions>,
    until: Instant,
    cancelled: &dyn Fn() -> bool,
    processes: impl FnMut() -> Result<String, opencode_service::Refusal>,
) -> Result<Option<opencode_service::Witness>, Failure> {
    let history = || {
        let export = opencode_export(
            cwd,
            command,
            id,
            options,
            &crate::terminals::managed_shell(),
        )
        .map_err(|(_, reason)| reason)?;
        let output = inspect_export(export, options, until, cancelled)?;
        if !output.status.success() {
            return Err("OpenCode export refused".into());
        }
        guild_session::history::opencode::qualify_export(&output.stdout, cwd, id)
    };
    let allow_service = options.is_none_or(|opt| opt.prefix.is_empty() && opt.arguments.is_empty());
    opencode_service::inspect(
        id,
        allow_service,
        Some(until),
        cancelled,
        processes,
        history,
    )
    .map_err(|error| match error {
        opencode_service::Refusal::Holder(_) => OPENCODE_HOLDER,
        opencode_service::Refusal::Processes(_) => UNPROVEN,
        opencode_service::Refusal::History(_) => HISTORY,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt as _, time::Duration};

    #[test]
    fn parked_opencode_requalifies_real_export_and_holders_before_grant() {
        use guild_terminal::terminal::launch_prefix::Gate;
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let program = cwd.join("opencode");
        std::fs::write(
            &program,
            r#"#!/bin/sh
[ "$1" = --warm ] && exit 0
[ "$1" = session ] && [ "$2" = export ] && [ "$4" = --standalone ] || exit 17
exec /bin/cat saved-conversation.json
"#,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            std::process::Command::new(&program)
                .arg("--warm")
                .status()
                .unwrap()
                .success()
        );
        let command = Command {
            name: "OpenCode".into(),
            session: None,
            program,
            path: Some(format!("{}:/usr/bin:/bin", cwd.display())),
            args: Vec::new(),
            cwd: cwd.clone(),
            geometry: [80, 24],
            display: Default::default(),
            proxy: None,
        };
        let file = cwd.join("saved-conversation.json");
        let history =
            serde_json::json!({"info":{"id":"ses_fixture-id","directory":cwd},"messages":[]});
        for case in ["idle", "missing-history", "late-holder"] {
            let gate = Gate::new().unwrap();
            let status = gate.status();
            let until = Instant::now() + Duration::from_secs(2);
            std::fs::write(&file, history.to_string()).unwrap();
            let proof = |processes| {
                inspect_opencode_with_processes(
                    "ses_fixture-id",
                    &cwd,
                    &command,
                    None,
                    until,
                    &|| false,
                    processes,
                )
            };
            assert!(proof(|| Ok("1 0 /sbin/launchd".into())).unwrap().is_none());
            if case == "missing-history" {
                std::fs::remove_file(&file).unwrap();
            }
            std::fs::write(&status, b"ready").unwrap();
            let scans = std::cell::Cell::new(0);
            let receipt = crate::wait_for_parked_launch(&status, until, &|| false, || {
                inspect_opencode_with_processes(
                    "ses_fixture-id",
                    &cwd,
                    &command,
                    None,
                    until,
                    &|| false,
                    || {
                        let scan = scans.get();
                        scans.set(scan + 1);
                        if scan > 0 && case == "late-holder" {
                            Ok("2 1 opencode run foreign-task".into())
                        } else {
                            Ok("1 0 /sbin/launchd".into())
                        }
                    },
                )
                .map(|_| ())
            });
            if receipt.is_ok() {
                gate.grant().unwrap();
            }
            assert_eq!(
                receipt,
                match case {
                    "idle" => Ok(()),
                    "missing-history" => Err(HISTORY),
                    "late-holder" => Err(OPENCODE_HOLDER),
                    _ => unreachable!(),
                },
                "{case}"
            );
            assert_eq!(status.with_file_name("grant").exists(), case == "idle");
            assert!(scans.get() > 0);
        }
    }

    #[test]
    fn opencode_export_uses_the_wrapper_inline_config_and_exact_identity() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let program = cwd.join("opencode");
        std::fs::write(&program, r#"#!/bin/sh
[ "$1" = --warm ] && exit 0
[ "$#" = 4 ] && [ "$1" = session ] && [ "$2" = export ] && [ "$4" = --standalone ] || exit 17
[ "$GLD_EXPORT" = 'literal $HOME' ] && [ "$OPENCODE_CONFIG_CONTENT" = '{"share":"disabled"}' ] || exit 18
[ -t 0 ] && ( : </dev/tty ) || exit 20
[ -z "${GUILD_SESSION+x}" ] && [ -z "${HTTPS_PROXY+x}" ] || exit 19
printf '{"info":{"id":"%s","directory":"%s"},"messages":[]}\n' "$3" "$PWD"
"#).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            std::process::Command::new(&program)
                .arg("--warm")
                .status()
                .unwrap()
                .success()
        );
        let command = Command {
            name: "OpenCode".into(),
            session: None,
            program,
            path: Some(format!("{}:/usr/bin:/bin", cwd.display())),
            args: Vec::new(),
            cwd: cwd.clone(),
            geometry: [80, 24],
            display: Default::default(),
            proxy: None,
        };
        std::fs::write(
            cwd.join(".zshrc"),
            r#"
if [[ -t 0 && -t 1 && -t 2 ]]; then
    print 'fixture shell banner'
    tty_export() { [[ -t 0 ]] || return 22; GLD_EXPORT='literal $HOME' "$@"; }
fi
"#,
        )
        .unwrap();
        let mut options = ManagedOptions {
            prefix: "tty_export".into(),
            opencode_inline: Some(r#"{"share":"disabled"}"#.into()),
            direct: true,
            ..Default::default()
        };
        let run = |options: &ManagedOptions| {
            let mut export =
                opencode_export(&cwd, &command, "ses_fixture", Some(options), "/bin/zsh").unwrap();
            export.env("ZDOTDIR", &cwd);
            inspect_export(
                export,
                Some(options),
                Instant::now() + Duration::from_secs(2),
                &|| false,
            )
            .unwrap()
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
