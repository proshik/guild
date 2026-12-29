//! A terminal job keeps its session leader unreaped until descendant cleanup.
use super::{Child, CleanupReceipt, ExitStatus, ended_unreaped};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

type Completion = Option<Result<ExitStatus, String>>;

pub(super) struct Job {
    pid: u32,
    cancel: mpsc::SyncSender<()>,
    result: Arc<Mutex<Completion>>,
}

/// Only this object can reap the child. Drop also covers thread creation failure.
struct Owner {
    child: Box<dyn Child + Send + Sync>,
    pid: libc::pid_t,
    reaped: bool,
    master_anchor: Option<std::fs::File>,
}
impl Owner {
    fn signal(&self, signal: i32) -> Result<(), String> {
        let groups = session_groups(self.pid).unwrap_or_else(|| vec![self.pid]);
        self.signal_groups(signal, &groups)
    }
    fn signal_groups(&self, signal: i32, groups: &[libc::pid_t]) -> Result<(), String> {
        let mut errors = Vec::new();
        for &group in groups {
            // SAFETY: the leader is our unreaped child. Additional groups are
            // discovered in that session immediately before signalling.
            if unsafe { libc::killpg(group, signal) } == -1 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH)
                    && !(error.raw_os_error() == Some(libc::EPERM)
                        && group == self.pid
                        && self.only_exited_leader())
                {
                    errors.push(format!("signal {signal} to group {group}: {error}"));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
    fn only_exited_leader(&self) -> bool {
        let until = Instant::now() + Duration::from_millis(100);
        while !ended_unreaped(self.pid) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        only_leader_in_group(self.pid)
    }
    fn finish(&mut self, verify: bool) -> Result<ExitStatus, String> {
        let groups = session_groups(self.pid).unwrap_or_else(|| vec![self.pid]);
        let cleanup = self.signal_groups(libc::SIGKILL, &groups);
        self.master_anchor.take();
        let until = Instant::now() + Duration::from_millis(500);
        let verified = !verify
            || loop {
                if session_quiescent(self.pid, &groups) {
                    break true;
                }
                if Instant::now() >= until {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
        // A denied signal must not turn shutdown into an unbounded wait. If
        // the leader ended, still reap it even when descendant cleanup failed.
        if let Err(error) = &cleanup
            && !ended_unreaped(self.pid)
        {
            return Err(error.clone());
        }
        let result = self.child.wait().map_err(|e| e.to_string());
        if result.is_ok() {
            self.reaped = true;
        }
        let status = cleanup.and(result)?;
        if verify && (!verified || !groups.into_iter().all(group_gone)) {
            return Err("Terminal job cleanup could not be verified".into());
        }
        Ok(status)
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        if !self.reaped
            && let Err(error) = self.finish(false)
        {
            tracing::warn!(%error, "terminal job cleanup failed");
        }
    }
}

pub(super) fn finish_failed_start(
    child: Box<dyn Child + Send + Sync>,
    pid: libc::pid_t,
    master_anchor: std::fs::File,
) -> bool {
    Owner {
        child,
        pid,
        reaped: false,
        master_anchor: Some(master_anchor),
    }
    .finish(true)
    .is_ok()
}

pub(super) fn only_leader_in_group(leader: libc::pid_t) -> bool {
    let mut members = [0 as libc::pid_t; 2];
    // Darwin can answer EPERM to killpg(0) for a lone zombie. Two slots
    // distinguish the reserved leader from a group with another member.
    let bytes = unsafe {
        libc::proc_listpids(
            2,
            leader as u32,
            members.as_mut_ptr().cast(),
            size_of_val(&members) as i32,
        )
    };
    bytes == size_of::<libc::pid_t>() as i32 && members[0] == leader
}

pub(super) fn session_quiescent(leader: libc::pid_t, known: &[libc::pid_t]) -> bool {
    let absent = |group| group == leader || group_gone(group);
    ended_unreaped(leader)
        && only_leader_in_group(leader)
        && known.iter().copied().all(absent)
        && session_groups(leader).is_some_and(|groups| groups.into_iter().all(absent))
}

pub(super) fn group_gone(group: libc::pid_t) -> bool {
    (unsafe { libc::killpg(group, 0) }) < 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

// A session's controlling terminal is detached when its leader exits. Querying
// the session IDs also finds background groups after that detach.
pub(super) fn session_groups(leader: libc::pid_t) -> Option<Vec<libc::pid_t>> {
    let mut groups = vec![leader];
    let item = size_of::<libc::pid_t>();
    // SAFETY: proc_listpids first measures and then writes only into our buffer.
    let bytes = unsafe { libc::proc_listpids(1, 0, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return None;
    }
    let mut pids = vec![0 as libc::pid_t; bytes as usize / item + 128];
    let capacity = size_of_val(pids.as_slice());
    let bytes = unsafe {
        libc::proc_listpids(
            1,
            0,
            pids.as_mut_ptr().cast(),
            i32::try_from(capacity).ok()?,
        )
    };
    if bytes <= 0 || bytes as usize >= capacity || !(bytes as usize).is_multiple_of(item) {
        return None;
    }
    for pid in pids
        .into_iter()
        .take(bytes as usize / item)
        .filter(|pid| *pid > 0)
    {
        match unsafe { libc::getsid(pid) } {
            sid if sid == leader => {
                let group = unsafe { libc::getpgid(pid) };
                if group > 0 {
                    // The PID may have changed hands between the two queries.
                    match unsafe { libc::getsid(pid) } {
                        sid if sid == leader => groups.push(group),
                        sid if sid < 0
                            && std::io::Error::last_os_error().raw_os_error()
                                != Some(libc::ESRCH) =>
                        {
                            return None;
                        }
                        _ => (),
                    }
                } else if std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
                    return None;
                }
            }
            sid if sid < 0
                && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) =>
            {
                return None;
            }
            _ => {}
        }
    }
    groups.sort_unstable();
    groups.dedup();
    Some(groups)
}

fn publish(
    completed: &Mutex<Completion>,
    status: Result<ExitStatus, String>,
    graceful: Result<(), String>,
    finish: impl FnOnce(bool),
) {
    let verified = status.is_ok();
    let status = status.and_then(|status| graceful.map(|()| status));
    *completed.lock().unwrap_or_else(|e| e.into_inner()) = Some(status);
    finish(verified);
}

impl Job {
    pub(super) fn start(
        child: Box<dyn Child + Send + Sync>,
        signal: Arc<tokio::sync::Notify>,
        master_anchor: std::fs::File,
        receipt: Option<CleanupReceipt>,
    ) -> std::io::Result<(Self, std::thread::JoinHandle<()>)> {
        let pid = child
            .process_id()
            .ok_or_else(|| std::io::Error::other("terminal child has no PID"))?;
        let mut owner = Owner {
            child,
            pid: pid as libc::pid_t,
            reaped: false,
            master_anchor: Some(master_anchor),
        };
        let (cancel, requests) = mpsc::sync_channel(1);
        let result = Arc::new(Mutex::new(None));
        let completed = result.clone();
        let worker = std::thread::Builder::new()
            .name("terminal-job".into())
            .spawn(move || {
                let cancelled = loop {
                    if ended_unreaped(owner.pid) {
                        break false;
                    }
                    match requests.recv_timeout(Duration::from_millis(20)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break true,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                };
                let mut graceful = Ok(());
                if cancelled {
                    graceful = owner.signal(libc::SIGHUP);
                    let until = Instant::now() + Duration::from_secs(1);
                    while !ended_unreaped(owner.pid) && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                let status = owner.finish(receipt.is_some());
                publish(&completed, status, graceful, |verified| {
                    if let Some(receipt) = receipt {
                        receipt.finished(verified);
                    }
                });
                signal.notify_one();
            })?;
        Ok((
            Self {
                pid,
                cancel,
                result,
            },
            worker,
        ))
    }
    // Keep the real cleanup worker, but let tests order the UI publication
    // independently of its reader event. The worker retains its original slot.
    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn hold_publication(&mut self) -> Arc<Mutex<Completion>> {
        self.result = Arc::new(Mutex::new(None));
        self.result.clone()
    }
    pub(super) fn completion_handle(&self) -> Arc<Mutex<Completion>> {
        self.result.clone()
    }
    pub(super) fn completion(&self) -> Completion {
        self.result.lock().ok().and_then(|r| r.clone())
    }
    pub(super) fn pid(&self) -> Option<u32> {
        self.completion().is_none().then_some(self.pid)
    }
    pub(super) fn cancel(&self) {
        let _ = self.cancel.try_send(());
    }
    pub(super) fn shutdown(&mut self) {
        self.cancel();
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_observers_already_have_the_job_result() {
        for graceful in [Ok(()), Err("HUP failed".to_owned())] {
            let slot = Mutex::new(None);
            let expected = graceful.clone().map(|()| 7);
            publish(
                &slot,
                Ok(ExitStatus::with_exit_code(7)),
                graceful,
                |verified| {
                    assert!(verified);
                    let result = slot
                        .lock()
                        .unwrap()
                        .clone()
                        .expect("missing result at cleanup");
                    assert_eq!(result.map(|status| status.exit_code()), expected);
                },
            );
        }
        let slot = Mutex::new(None);
        publish(&slot, Err("unverified".into()), Ok(()), |verified| {
            assert!(!verified);
            assert!(matches!(*slot.lock().unwrap(), Some(Err(_))));
        });
    }

    #[test]
    fn terminal_job_signal_failure_is_reported_without_reaping_the_child() {
        let pty = portable_pty::native_pty_system()
            .openpty(portable_pty::PtySize::default())
            .unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/sleep");
        command.arg("20");
        let child = pty.slave.spawn_command(command).unwrap();
        let mut owner = Owner {
            pid: child.process_id().unwrap() as libc::pid_t,
            child,
            reaped: false,
            master_anchor: None,
        };
        // A real kernel failure, without another user's process or privileges.
        let failed = owner.signal(i32::MAX);
        assert!(owner.child.try_wait().unwrap().is_none());
        owner.finish(false).unwrap();
        assert!(
            failed.is_err(),
            "a rejected signal was reported as successful"
        );
    }
}
