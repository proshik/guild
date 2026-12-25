/// Snapshot both argv and kernel holders of the exact saved rollout. An app-server
/// or a fresh unrelated TUI need not advertise its conversation in argv. Conversely,
/// /resume may change the conversation without changing argv. Neither absence in
/// argv nor an old transcript lifecycle event establishes that a task is free.
pub fn inspect(conversation: &str, rollout: &std::path::Path) -> Result<(), String> {
    inspect_observed(conversation, rollout, || {})
}

pub fn inspect_observed(
    conversation: &str,
    rollout: &std::path::Path,
    observed_holder: impl Fn(),
) -> Result<(), String> {
    inspect_with_owner(conversation, rollout, None, observed_holder)
}

pub fn inspect_with_owner(
    conversation: &str,
    rollout: &std::path::Path,
    live_leader: Option<u32>,
    observed_holder: impl Fn(),
) -> Result<(), String> {
    inspect_before(
        conversation,
        rollout,
        live_leader,
        observed_holder,
        std::time::Instant::now() + std::time::Duration::from_secs(2),
    )
}

pub fn inspect_until(
    conversation: &str,
    rollout: &std::path::Path,
    until: std::time::Instant,
) -> Result<(), String> {
    inspect_before(conversation, rollout, None, || {}, until)
}

fn inspect_before(
    conversation: &str,
    rollout: &std::path::Path,
    live_leader: Option<u32>,
    observed_holder: impl Fn(),
    until: std::time::Instant,
) -> Result<(), String> {
    use std::{
        os::unix::fs::MetadataExt,
        process::Command,
        time::{Duration, Instant},
    };
    let metadata = rollout
        .metadata()
        .map_err(|_| "Saved rollout is unavailable")?;
    let identity = (metadata.dev(), metadata.ino());
    let until = until.min(Instant::now() + Duration::from_secs(2));
    loop {
        if Instant::now() >= until {
            return Err("Process inspection timed out".into());
        }
        let ownership = super::ownership::Snapshot::capture();
        let mut files = Command::new("/usr/sbin/lsof");
        files.args(["-nP", "+w", "-Fpf", "--"]).arg(rollout);
        let output = inspect_command(files, until)?;
        let file_holders =
            checked_file_holders(output.status.code(), &output.stdout, &output.stderr)?;
        let mut ps = Command::new("/bin/ps");
        ps.args(["-axww", "-o", "pid=,ppid=,args="]);
        let output = inspect_command(ps, until)?;
        if !output.status.success() || !output.stderr.is_empty() {
            return Err("Process inspection failed".into());
        }
        let ps = std::str::from_utf8(&output.stdout)
            .map_err(|_| "Process inspection output is invalid")?;
        let mut holders = checked_holders(ps, conversation)?;
        let mut changed_snapshot = false;
        for pid in file_holders {
            let parent = ps.lines().find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next()?.parse::<u32>().ok()? == pid)
                    .then(|| words.next()?.parse::<u32>().ok())
                    .flatten()
            });
            let Some(parent) = parent else {
                changed_snapshot = true;
                break;
            };
            holders.push((pid, parent, String::new()));
        }
        let current = rollout
            .metadata()
            .map_err(|_| "Saved rollout changed during inspection")?;
        if identity != (current.dev(), current.ino()) {
            return Err("Saved rollout changed during inspection".into());
        }
        if changed_snapshot {
            // An exiting wrapper child may disappear between lsof and ps.
            // Reinspect both witnesses; uncertainty never admits a continuation.
            if Instant::now() >= until {
                return Err(
                    "Rollout holder changed during process inspection; retry explicitly".into(),
                );
            }
            continue;
        }
        if let Some(leader) = live_leader {
            // The caller retains this unreaped PTY leader and verifies it live
            // before and after inspection. Only its actual kernel session is
            // owned; matching argv or ancestry strings alone grant no exclusion.
            holders.retain(|(pid, _, _)| unsafe { libc::getsid(*pid as i32) } != leader as i32);
        }
        if holders.is_empty() {
            return Ok(());
        }
        observed_holder();
        if holders.iter().any(|(pid, _, _)| {
            matches!(
                ownership.holder(*pid),
                super::ownership::Holder::Foreign | super::ownership::Holder::Uncertain
            )
        }) || Instant::now() >= until
        {
            return Err(
                "Task conversation still has a process holder; inspect its tab before retrying"
                    .into(),
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A missing tool, warnings, a signal, truncated output and an unexpected status
/// are inspection uncertainty, never evidence that the rollout has no holder.
pub fn checked_file_holders(
    code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Vec<u32>, String> {
    if !stderr.is_empty() {
        return Err("Rollout holder inspection failed".into());
    }
    if code == Some(1) && stdout.is_empty() {
        return Ok(Vec::new());
    }
    if code != Some(0) || stdout.is_empty() {
        return Err("Rollout holder inspection is uncertain".into());
    }
    let text =
        std::str::from_utf8(stdout).map_err(|_| "Rollout holder inspection output is invalid")?;
    let mut pids = Vec::new();
    let mut has_file = true;
    for line in text.lines() {
        if let Some(pid) = line.strip_prefix('p') {
            if !has_file {
                return Err("Rollout holder inspection output is incomplete".into());
            }
            pids.push(
                pid.parse::<u32>()
                    .ok()
                    .filter(|pid| *pid > 0)
                    .ok_or("Rollout holder inspection PID is invalid")?,
            );
            has_file = false;
        } else if let Some(fd) = line.strip_prefix('f') {
            if pids.is_empty() || fd.is_empty() || !fd.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Rollout holder inspection descriptor is invalid".into());
            }
            has_file = true;
        } else {
            return Err("Rollout holder inspection output is invalid".into());
        }
    }
    if pids.is_empty() || !has_file {
        return Err("Rollout holder inspection output is incomplete".into());
    }
    Ok(pids)
}

pub fn inspect_command(
    command: std::process::Command,
    until: std::time::Instant,
) -> Result<std::process::Output, String> {
    inspect_command_input(command, until, None)
}
pub fn inspect_command_input(
    mut command: std::process::Command,
    until: std::time::Instant,
    input: Option<Vec<u8>>,
) -> Result<std::process::Output, String> {
    use std::{
        io::{Read, Write},
        process::Stdio,
        time::{Duration, Instant},
    };
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = guild_session::process::ProcessGroup::spawn(&mut command)
        .map_err(|_| "Process inspection could not start")?;
    let writer = if let Some(input) = input {
        let mut pipe = child.take_stdin().ok_or("Inspection input unavailable")?;
        Some(std::thread::spawn(move || pipe.write_all(&input)))
    } else {
        None
    };
    let stdout = child
        .take_stdout()
        .ok_or("Process inspection has no output")?;
    let stderr = child
        .take_stderr()
        .ok_or("Process inspection has no errors pipe")?;
    let read = |pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            pipe.take(8 * 1024 * 1024 + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        })
    };
    let out = read(Box::new(stdout));
    let err = read(Box::new(stderr));
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|_| "Process inspection failed")? {
            break status;
        }
        if Instant::now() >= until {
            return Err("Process inspection timed out".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let collect =
        |reader: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| -> Result<Vec<u8>, String> {
            let bytes = reader
                .join()
                .map_err(|_| "Process inspection reader failed")?
                .map_err(|_| "Process inspection output failed")?;
            if bytes.len() > 8 * 1024 * 1024 {
                return Err("Process inspection output is too large".into());
            }
            Ok(bytes)
        };
    if let Some(writer) = writer {
        writer
            .join()
            .map_err(|_| "Inspection writer failed")?
            .map_err(|_| "Inspection input failed")?;
    }
    Ok(std::process::Output {
        status,
        stdout: collect(out)?,
        stderr: collect(err)?,
    })
}

pub fn checked_holders(ps: &str, conversation: &str) -> Result<Vec<(u32, u32, String)>, String> {
    if ps.trim().is_empty() {
        return Err("Process inspection returned no processes".into());
    }
    for line in ps.lines() {
        let mut words = line.trim_start().splitn(2, char::is_whitespace);
        words
            .next()
            .and_then(|v| v.parse::<u32>().ok())
            .ok_or("Ambiguous process inspection")?;
        let rest = words
            .next()
            .ok_or("Ambiguous process inspection")?
            .trim_start();
        let (parent, args) = rest
            .split_once(char::is_whitespace)
            .ok_or("Ambiguous process inspection")?;
        parent
            .parse::<u32>()
            .map_err(|_| "Ambiguous process inspection")?;
        if args.trim().is_empty() {
            return Err("Ambiguous process inspection".into());
        }
    }
    Ok(guild_session::harness::holders_with_parents(
        ps,
        conversation,
    ))
}
