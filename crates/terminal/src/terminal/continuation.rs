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
        None,
        observed_holder,
        std::time::Instant::now() + std::time::Duration::from_secs(2),
    )
}

pub fn inspect_until(
    conversation: &str,
    rollout: &std::path::Path,
    until: std::time::Instant,
) -> Result<(), String> {
    inspect_before(conversation, rollout, None, None, || {}, until)
}

/// The retained rollout descriptor is not a foreign writer; any other descriptor still is.
pub fn inspect_pinned_until(
    conversation: &str,
    rollout: &std::path::Path,
    pinned: &std::fs::File,
    live_leader: Option<u32>,
    until: std::time::Instant,
) -> Result<(), String> {
    inspect_before(
        conversation,
        rollout,
        live_leader,
        Some(pinned),
        || {},
        until,
    )
}

#[derive(PartialEq, Eq)]
struct ReaderProcess {
    birth: (u64, u64),
    image: [u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize],
}

impl ReaderProcess {
    fn capture(pid: i32) -> Option<Self> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&info) as i32;
        let read = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if read != size || info.pbi_status == libc::SZOMB || info.pbi_pgid != pid as u32 {
            return None;
        }
        let mut image = [0; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let read =
            unsafe { libc::proc_pidpath(pid, image.as_mut_ptr().cast(), image.len() as u32) };
        (read > 0).then_some(Self {
            birth: (info.pbi_start_tvsec, info.pbi_start_tvusec),
            image,
        })
    }
}

/// Keep the qualified foreground process, not only its reusable PID or group.
pub struct ForegroundReader {
    owner: (u32, i32),
    process: Box<ReaderProcess>,
}

impl ForegroundReader {
    pub fn inspect(
        owner: (u32, i32),
        kind: guild_session::HarnessKind,
        until: std::time::Instant,
    ) -> Option<Self> {
        let process = ReaderProcess::capture(owner.1)?;
        inspect_foreground_until(owner.0, owner.1, kind, until).ok()?;
        let reader = Self {
            owner,
            process: Box::new(process),
        };
        reader.current().then_some(reader)
    }

    pub fn owner(&self) -> (u32, i32) {
        self.owner
    }

    pub(super) fn current(&self) -> bool {
        ReaderProcess::capture(self.owner.1).as_ref() == Some(self.process.as_ref())
    }
}

/// Positively identify the program in the retained PTY's foreground group.
pub fn inspect_foreground_until(
    leader: u32,
    foreground: i32,
    kind: guild_session::HarnessKind,
    until: std::time::Instant,
) -> Result<(), String> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    if foreground <= 0
        || unsafe {
            libc::waitid(
                libc::P_PID,
                leader as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } != 0
        || unsafe { info.si_pid() } != 0
        || unsafe { libc::getsid(foreground) } != leader as i32
    {
        return Err("ownership_unqualified: live foreground is not in the retained session".into());
    }
    let args = foreground_command(foreground, until)
        .ok_or("ownership_unqualified: foreground arguments unavailable")?;
    if !kind.impl_().detect_in_front(&args) {
        return Err(format!(
            "ownership_unqualified: foreground program is not {}; no input sent",
            kind.program()
        ));
    }
    Ok(())
}

fn foreground_command(pid: i32, until: std::time::Instant) -> Option<String> {
    if std::time::Instant::now() >= until {
        return None;
    }
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut buf = vec![0u8; 1024 * 1024];
    let mut len = buf.len();
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    let bytes = buf.get(..len)?;
    let argc = i32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
    let args = bytes.get(4..)?;
    let rest = args.get(args.iter().position(|&b| b == 0)? + 1..)?;
    let argv = rest.iter().position(|&b| b != 0)?;
    let mut words = rest.get(argv..)?.split(|&b| b == 0);
    let mut command = String::new();
    for index in 0..argc.clamp(0, 2) {
        let word = std::str::from_utf8(words.next()?).ok()?;
        if index != 0 {
            command.push(' ');
        }
        // The harness predicates take a process listing; keep embedded whitespace inside its argv word.
        command.extend(
            word.chars()
                .map(|c| if c.is_whitespace() { '\u{fffd}' } else { c }),
        );
    }
    Some(command)
}

fn inspect_before(
    conversation: &str,
    rollout: &std::path::Path,
    live_leader: Option<u32>,
    pinned: Option<&std::fs::File>,
    observed_holder: impl Fn(),
    until: std::time::Instant,
) -> Result<(), String> {
    use std::{
        os::{fd::AsRawFd, unix::fs::MetadataExt},
        process::Command,
        time::{Duration, Instant},
    };
    let metadata = rollout
        .metadata()
        .map_err(|_| "Saved rollout is unavailable")?;
    let identity = (metadata.dev(), metadata.ino());
    let own_descriptor = pinned
        .map(|file| {
            let meta = file
                .metadata()
                .map_err(|_| "Pinned rollout is unavailable")?;
            if !meta.is_file() || (meta.dev(), meta.ino()) != identity {
                return Err("Pinned rollout changed before inspection");
            }
            Ok((std::process::id(), file.as_raw_fd() as u32))
        })
        .transpose()?;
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
            checked_descriptors(output.status.code(), &output.stdout, &output.stderr)?;
        let file_holders = file_holders.into_iter().filter_map(|(pid, descriptors)| {
            descriptors
                .into_iter()
                .any(|fd| Some((pid, fd)) != own_descriptor)
                .then_some(pid)
        });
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
    Ok(checked_descriptors(code, stdout, stderr)?
        .into_iter()
        .map(|(pid, _)| pid)
        .collect())
}

fn checked_descriptors(
    code: Option<i32>,
    stdout: &[u8],
    stderr: &[u8],
) -> Result<Vec<(u32, Vec<u32>)>, String> {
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
    let mut holders: Vec<(u32, Vec<u32>)> = Vec::new();
    for line in text.lines() {
        if let Some(pid) = line.strip_prefix('p') {
            if holders.last().is_some_and(|(_, fds)| fds.is_empty()) {
                return Err("Rollout holder inspection output is incomplete".into());
            }
            let pid = pid
                .parse::<u32>()
                .ok()
                .filter(|pid| *pid > 0)
                .ok_or("Rollout holder inspection PID is invalid")?;
            holders.push((pid, Vec::new()));
        } else if let Some(fd) = line.strip_prefix('f') {
            let (_, fds) = holders
                .last_mut()
                .ok_or("Rollout holder inspection output is incomplete")?;
            if fd.is_empty() || !fd.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Rollout holder inspection descriptor is invalid".into());
            }
            fds.push(
                fd.parse()
                    .map_err(|_| "Rollout holder inspection descriptor is invalid")?,
            );
        } else {
            return Err("Rollout holder inspection output is invalid".into());
        }
    }
    if holders.last().is_none_or(|(_, fds)| fds.is_empty()) {
        return Err("Rollout holder inspection output is incomplete".into());
    }
    Ok(holders)
}

pub fn inspect_command(
    command: std::process::Command,
    until: std::time::Instant,
) -> Result<std::process::Output, String> {
    inspect_command_input(command, until, None)
}
pub fn inspect_command_input(
    command: std::process::Command,
    until: std::time::Instant,
    input: Option<Vec<u8>>,
) -> Result<std::process::Output, String> {
    inspect_command_cancellable(command, until, input, false, &|| false)
}

pub fn inspect_command_cancellable(
    mut command: std::process::Command,
    until: std::time::Instant,
    input: Option<Vec<u8>>,
    tty: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<std::process::Output, String> {
    use guild_session::{process::ProcessGroup, transport::nonblocking};
    use std::{
        io::{Read, Write},
        os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
        process::Stdio,
        time::{Duration, Instant},
    };
    let stop_reason = || {
        if cancelled() {
            Some("Process inspection cancelled")
        } else if Instant::now() >= until {
            Some("Process inspection timed out")
        } else {
            None
        }
    };
    if let Some(reason) = stop_reason() {
        return Err(reason.into());
    }
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut terminal = None;
    let mut master = None;
    let child = if tty {
        assert!(input.is_none());
        let pair = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize::default())
            .map_err(|_| "Inspection terminal unavailable")?;
        let slave = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(
                pair.master
                    .tty_name()
                    .ok_or("Inspection terminal unavailable")?,
            )
            .map_err(|_| "Inspection terminal unavailable")?;
        nonblocking(
            pair.master
                .as_raw_fd()
                .ok_or("Inspection terminal unavailable")?,
        )
        .map_err(|_| "Inspection terminal unavailable")?;
        terminal = Some(
            pair.master
                .try_clone_reader()
                .map_err(|_| "Inspection terminal unavailable")?,
        );
        master = Some(pair.master);
        ProcessGroup::spawn_with_controlling_tty(&mut command, slave)
    } else {
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        ProcessGroup::spawn(&mut command)
    };
    drop(command);
    let mut child = child.map_err(|_| "Process inspection could not start")?;
    let mut stdout = child.take_stdout();
    let mut stderr = child.take_stderr();
    let mut stdin = child.take_stdin();
    for fd in [
        stdout.as_ref().map(AsRawFd::as_raw_fd),
        stderr.as_ref().map(AsRawFd::as_raw_fd),
        stdin.as_ref().map(AsRawFd::as_raw_fd),
    ]
    .into_iter()
    .flatten()
    {
        nonblocking(fd).map_err(|_| "Inspection channel unavailable")?;
    }
    let mut input = input.as_deref().unwrap_or_default();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let reason = loop {
        if let Some(reason) = stop_reason() {
            break reason;
        }
        let mut progress = read_inspection_pipe(&mut stdout, &mut out)?;
        progress |= read_inspection_pipe(&mut stderr, &mut err)?;
        if let Some(terminal) = terminal.as_mut() {
            let mut bytes = [0; 8192];
            progress |= terminal.read(&mut bytes).is_ok_and(|n| n != 0);
        }
        if let Some(pipe) = stdin.as_mut()
            && !input.is_empty()
        {
            match pipe.write(input) {
                Ok(n) if n != 0 => {
                    input = &input[n..];
                    progress = true;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                _ => return Err("Inspection input failed".into()),
            }
        }
        if input.is_empty() {
            stdin = None;
        }
        if let Some(status) = child.try_wait().map_err(|_| "Process inspection failed")?
            && stdout.is_none()
            && stderr.is_none()
            && stdin.is_none()
        {
            if let Some(reason) = stop_reason() {
                break reason;
            }
            return Ok(std::process::Output {
                status,
                stdout: out,
                stderr: err,
            });
        }
        if !progress {
            std::thread::sleep(
                until
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(5)),
            );
        }
    };
    drop(terminal);
    drop(master);
    Err(reason.into())
}

fn read_inspection_pipe(
    pipe: &mut Option<impl std::io::Read>,
    output: &mut Vec<u8>,
) -> Result<bool, String> {
    let Some(reader) = pipe else { return Ok(false) };
    let mut bytes = [0; 8192];
    match reader.read(&mut bytes) {
        Ok(0) => {
            *pipe = None;
            Ok(true)
        }
        Ok(count) => {
            if output.len() + count > 8 * 1024 * 1024 {
                return Err("Process inspection output is too large".into());
            }
            output.extend_from_slice(&bytes[..count]);
            Ok(true)
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            ) =>
        {
            Ok(false)
        }
        Err(_) => Err("Process inspection output failed".into()),
    }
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

#[cfg(test)]
mod tests {
    #[test]
    fn inherited_inspection_output_cannot_extend_the_deadline() {
        use std::time::{Duration, Instant};
        for cancel in [false, true] {
            let fixture = tempfile::tempdir().unwrap();
            let exited = fixture.path().join("exiting");
            let mut command = std::process::Command::new("/usr/bin/python3");
            command.args(["-I", "-c", "import os,sys,time\nready,ack=os.pipe()\nif os.fork()==0:\n os.setsid()\n os.write(ack,b'1')\n time.sleep(1)\n os._exit(0)\nos.read(ready,1)\nopen(sys.argv[1],'w').close()\nos._exit(0)"]);
            command.arg(&exited);
            let started = Instant::now();
            let observed = std::cell::Cell::new(None);
            let output = if cancel {
                super::inspect_command_cancellable(
                    command,
                    started + Duration::from_secs(2),
                    None,
                    false,
                    &|| {
                        if let Some(at) = observed.get() {
                            return Instant::now() - at > Duration::from_millis(50);
                        }
                        if exited.exists() {
                            observed.set(Some(Instant::now()));
                        }
                        false
                    },
                )
            } else {
                super::inspect_command(command, started + Duration::from_millis(400))
            };
            assert!(output.is_err(), "incomplete process output was accepted");
            let at = if cancel {
                observed.get().expect("fixture never reached cancellation")
            } else {
                started
            };
            assert!(
                at.elapsed() < Duration::from_millis(800),
                "output wait outlived inspection"
            );
        }
    }

    #[test]
    fn live_probe_excludes_only_the_exact_pinned_rollout_descriptor() {
        let rollout = tempfile::NamedTempFile::new().unwrap();
        let inspect = || {
            super::inspect_pinned_until(
                "pinned-rollout-holder-fixture",
                rollout.path(),
                rollout.as_file(),
                None,
                std::time::Instant::now() + std::time::Duration::from_secs(2),
            )
        };
        inspect().unwrap();
        let unrelated = std::fs::File::open(rollout.path()).unwrap();
        assert_eq!(
            inspect().unwrap_err(),
            "Task conversation still has a process holder; inspect its tab before retrying"
        );
        drop(unrelated);
        inspect().unwrap();
        let renamed = tempfile::NamedTempFile::new_in(rollout.path().parent().unwrap()).unwrap();
        renamed.persist(rollout.path()).unwrap();
        assert_eq!(
            inspect().unwrap_err(),
            "Pinned rollout changed before inspection"
        );
    }
}
