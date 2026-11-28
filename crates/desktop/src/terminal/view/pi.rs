//! Per-launch material and identity for the native Pi terminal.
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use guild_session::status::Reported;
use serde::Deserialize;

use super::super::program_status::{Report, State};

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    command: &mut portable_pty::CommandBuilder,
    session: &str,
    runtime: &str,
    cwd: &Path,
    socket: &Path,
    prompt: Option<&str>,
    managed: Option<&crate::root::pi_managed::PiLaunch>,
) -> io::Result<(tempfile::TempDir, Tracker)> {
    let cwd = cwd.canonicalize()?;
    let dir = tempfile::Builder::new()
        .prefix("guild-pi-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let launch_path = dir.path().canonicalize()?;
    let input = launch_path.join("input");
    let delivery_socket = launch_path.join(delivery::SOCKET);
    std::fs::write(launch_path.join("delivery.mjs"), delivery::EXTENSION)?;
    if let Some(prompt) = prompt {
        std::fs::write(&input, prompt)?;
    }
    std::fs::write(
        launch_path.join("managed-session.mjs"),
        include_str!("../../../assets/hooks/pi-managed-session.mjs"),
    )?;
    let config = serde_json::to_string(&serde_json::json!({
        "cwd": cwd,
        "socket": socket,
        "session": session,
        "runtime": runtime,
        "prompt": prompt.map(|_| input),
        "delivery": delivery_socket,
        "directory": managed.map(|launch| &launch.directory),
        "bindingSocket": managed.map(|launch| launch.binding_path()),
        "instructions": guild_session::command::SESSION_PROMPT,
    }))?;
    let extension = launch_path.join("guild.mjs");
    std::fs::write(
        &extension,
        include_str!("../../../assets/hooks/pi.mjs").replace("__GUILD_PI_LAUNCH__", &config),
    )?;
    command.arg("--extension");
    command.arg(extension);
    Ok((
        dir,
        Tracker {
            cwd,
            delivery_socket,
            ..Tracker::default()
        },
    ))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Identity {
    pub id: String,
    pub file: PathBuf,
}

/// Read-only identity of the current Pi generation. It carries no input authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsageBinding {
    pub runtime: String,
    pub generation: u64,
    pub identity: Identity,
    pub cwd: PathBuf,
    pub file_identity: (u64, u64),
}

#[derive(Debug, Deserialize)]
pub(crate) struct Event {
    event: String,
    generation: u64,
    sequence: u64,
    pub pid: u32,
    cwd: PathBuf,
    turn: u64,
    aborted: Option<bool>,
    #[serde(default)]
    startup: bool,
    #[serde(default)]
    delivery: bool,
    #[serde(flatten)]
    identity: Option<Identity>,
}

impl Event {
    pub(super) fn permitted_by(&self, owner: &crate::root::pi_managed::BindingAuthority) -> bool {
        self.event == "project_trust"
            || self.identity.as_ref().is_some_and(|identity| {
                uuid::Uuid::parse_str(&identity.id).is_ok_and(|id| {
                    owner.permits(self.pid, self.generation, id, &identity.file, &self.cwd)
                })
            })
    }
}

pub(crate) enum Witness {
    Ignored,
    Bound(Identity),
    Unbound,
    Report(Reported),
}

#[derive(Default)]
pub(super) struct Tracker {
    cwd: PathBuf,
    delivery_socket: PathBuf,
    delivery_ready: bool,
    identity: Option<Identity>,
    pid: Option<u32>,
    generation: u64,
    sequence: u64,
    turn: u64,
    trust_pending: bool,
    live_turn: bool,
    startup_turn: bool,
    early_working: bool,
    early_idle: bool,
    native_working: bool,
    native_done: bool,
    settled: bool,
    status: Option<&'static str>,
}

impl Tracker {
    pub(super) fn witness(&mut self, event: Event) -> Witness {
        let Event {
            event: name,
            generation,
            sequence,
            pid,
            cwd,
            turn,
            aborted,
            startup,
            delivery,
            identity,
        } = event;
        if cwd != self.cwd
            || self.pid.is_some_and(|known| known != pid)
            || generation == 0
            || sequence == 0
            || generation < self.generation
            || (generation == self.generation && sequence <= self.sequence)
        {
            return Witness::Ignored;
        }
        if name == "project_trust"
            && identity.is_none()
            && self.identity.is_none()
            && generation > self.generation
            && turn == 0
        {
            // The extension can see the trust check before Pi has a session ID.
            // The terminal's following Blocked report says if Pi actually asked.
            self.discontinuity();
            self.trust_pending = true;
            self.pid = Some(pid);
            self.generation = generation;
            self.sequence = sequence;
            return Witness::Ignored;
        }
        let Some(identity) = identity else {
            return Witness::Ignored;
        };
        if !identity.file.is_absolute()
            || identity.file.extension().is_none_or(|ext| ext != "jsonl")
            || uuid::Uuid::parse_str(&identity.id).is_err()
        {
            return Witness::Ignored;
        }
        if name == "bind" && (generation > self.generation || self.trust_pending) && turn == 0 {
            let idle = self.early_idle;
            self.discontinuity();
            if idle {
                self.status = Some("idle");
            }
            self.identity = Some(identity.clone());
            self.delivery_ready = delivery;
            self.pid = Some(pid);
            self.generation = generation;
            self.sequence = sequence;
            self.turn = 0;
            return Witness::Bound(identity);
        }
        if generation != self.generation || self.identity.as_ref() != Some(&identity) {
            return Witness::Ignored;
        }
        let effect = match name.as_str() {
            "begin" if turn == self.turn + 1 => {
                self.turn = turn;
                let working = self.early_working;
                self.discontinuity();
                self.startup_turn = turn == 1 && startup;
                self.live_turn = true;
                if working {
                    Witness::Report(self.working())
                } else {
                    Witness::Ignored
                }
            }
            "settle" if turn != 0 && turn == self.turn && self.live_turn && !self.settled => {
                match aborted {
                    Some(true) => {
                        self.discontinuity();
                        self.status = Some("cancelled");
                        Witness::Report(Reported::Idle)
                    }
                    Some(false) => {
                        self.settled = true;
                        self.completion().map_or(Witness::Ignored, Witness::Report)
                    }
                    None => return Witness::Ignored,
                }
            }
            "input_failed" if turn == 0 && self.turn == 0 => {
                self.status = Some("failed");
                Witness::Report(Reported::Error)
            }
            "unbind" if turn == self.turn => {
                self.identity = None;
                self.discontinuity();
                Witness::Unbound
            }
            _ => return Witness::Ignored,
        };
        self.sequence = sequence;
        effect
    }

    pub(super) fn delivery_target(
        &self,
        runtime: &str,
        id: &str,
        file: &Path,
    ) -> Option<delivery::Target> {
        let identity = self.identity.as_ref()?;
        if !self.delivery_ready || identity.id != id || identity.file != file {
            return None;
        }
        Some(delivery::Target {
            socket: self.delivery_socket.clone(),
            binding: delivery::Binding {
                runtime: runtime.to_owned(),
                generation: self.generation,
                session_id: identity.id.clone(),
                session_file: identity.file.clone(),
            },
            turn: self.turn,
        })
    }

    pub(super) fn confirm_delivery_start(&mut self, target: &delivery::Target) {
        if self.generation == target.binding.generation
            && self.turn == target.turn
            && self.identity.as_ref().is_some_and(|identity| {
                identity.id == target.binding.session_id
                    && identity.file == target.binding.session_file
            })
        {
            // The request's prepared start can arrive ahead of the native
            // agents list update. A subsequent wait must not see the old Done.
            self.status = Some("working");
        }
    }

    pub(super) fn is_bound_to(&self, id: &str) -> bool {
        self.identity
            .as_ref()
            .is_some_and(|identity| identity.id == id)
    }

    pub(super) fn usage_binding(
        &self,
        runtime: &str,
        owner: &crate::root::pi_managed::BindingAuthority,
    ) -> Option<UsageBinding> {
        let identity = self.identity.as_ref()?;
        let id = uuid::Uuid::parse_str(&identity.id).ok()?;
        let file_identity =
            owner.usage_file_identity(self.pid?, self.generation, id, &identity.file, &self.cwd)?;
        Some(UsageBinding {
            runtime: runtime.to_owned(),
            generation: self.generation,
            identity: identity.clone(),
            cwd: self.cwd.clone(),
            file_identity,
        })
    }

    pub(super) fn take_startup_turn(&mut self) -> bool {
        self.identity.is_some() && std::mem::take(&mut self.startup_turn)
    }

    pub(super) fn report(&mut self, report: Option<&Report>) -> Option<Reported> {
        let Some(report) = report else {
            self.early_idle = false;
            if self.status == Some("waiting") {
                self.status = None;
                return Some(Reported::Idle);
            }
            return None;
        };
        if report.app.as_deref() != Some("pi") || report.id.is_some() {
            return None;
        }
        if self.identity.is_none() {
            self.early_idle = report.state == State::Idle;
        }
        if report.state == State::Blocked && (self.identity.is_some() || self.trust_pending) {
            self.status = Some("waiting");
            return Some(Reported::Blocked(report.kind));
        }
        if self.identity.is_none() {
            if self.status == Some("waiting") && report.state == State::Idle {
                self.status = None;
                return Some(Reported::Idle);
            }
            return None;
        }
        match report.state {
            State::Working if self.live_turn => Some(self.working()),
            State::Working => {
                self.early_working = true;
                None
            }
            State::Done => {
                self.early_working = false;
                if self.live_turn && self.native_working {
                    self.native_done = true;
                    return self.completion();
                }
                None
            }
            State::Idle => {
                self.early_working = false;
                if self.live_turn && self.native_working {
                    // Pi may emit Idle before the abort hook reaches the socket.
                    // Keep the turn open for that witness, with no completion.
                    self.native_working = false;
                    self.native_done = false;
                    self.status = None;
                } else if self.status == Some("waiting")
                    || (self.turn == 0 && self.status.is_none())
                {
                    self.status = Some("idle");
                }
                Some(Reported::Idle)
            }
            State::Error if self.live_turn && self.native_working => {
                self.discontinuity();
                self.status = Some("failed");
                Some(Reported::Error)
            }
            _ => None,
        }
    }

    fn working(&mut self) -> Reported {
        self.native_working = true;
        self.status = Some("working");
        Reported::Working
    }

    fn completion(&mut self) -> Option<Reported> {
        if self.native_done && self.settled {
            self.discontinuity();
            self.status = Some("done");
            return Some(Reported::Done);
        }
        None
    }

    pub(super) fn discontinuity(&mut self) {
        self.trust_pending = false;
        self.live_turn = false;
        self.startup_turn = false;
        self.early_working = false;
        self.early_idle = false;
        self.native_working = false;
        self.native_done = false;
        self.settled = false;
        self.status = None;
    }

    pub(super) fn status(&self) -> &'static str {
        self.status.unwrap_or("unknown")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01a22209-e9dc-757c-867e-45469ba39f40";
    const FILE: &str = "/fixture/saved.jsonl";
    const CWD: &str = "/fixture";

    fn event(name: &str, sequence: u64, turn: u64) -> Event {
        Event {
            event: name.into(),
            generation: 1,
            sequence,
            pid: 10,
            cwd: CWD.into(),
            turn,
            aborted: None,
            startup: false,
            delivery: false,
            identity: Some(Identity {
                id: ID.into(),
                file: FILE.into(),
            }),
        }
    }

    fn native(state: State, app: &str) -> Report {
        Report {
            state,
            id: None,
            kind: None,
            progress: None,
            app: Some(app.into()),
            title: None,
            msg: None,
        }
    }

    fn bound() -> Tracker {
        let mut tracker = Tracker {
            cwd: CWD.into(),
            ..Tracker::default()
        };
        assert!(matches!(
            tracker.witness(event("bind", 1, 0)),
            Witness::Bound(identity) if identity.id == ID && identity.file == Path::new(FILE)
        ));
        tracker
    }

    #[test]
    fn native_idle_received_while_a_durable_bind_is_pending_qualifies_the_bound_editor() {
        let mut tracker = Tracker {
            cwd: CWD.into(),
            ..Tracker::default()
        };
        assert_eq!(tracker.report(Some(&native(State::Idle, "pi"))), None);
        assert_eq!(tracker.status(), "unknown");
        assert!(matches!(
            tracker.witness(event("bind", 1, 0)),
            Witness::Bound(_)
        ));
        assert_eq!(tracker.status(), "idle");

        let mut blocked = Tracker {
            cwd: CWD.into(),
            ..Tracker::default()
        };
        blocked.report(Some(&native(State::Idle, "pi")));
        blocked.report(Some(&native(State::Blocked, "pi")));
        assert!(matches!(
            blocked.witness(event("bind", 1, 0)),
            Witness::Bound(_)
        ));
        assert_eq!(blocked.status(), "unknown");
    }

    #[test]
    fn only_the_bound_initial_turn_can_confirm_startup_once() {
        let mut tracker = bound();
        let mut begin = event("begin", 2, 1);
        begin.startup = true;
        tracker.witness(begin);
        assert_eq!(
            tracker.report(Some(&native(State::Working, "pi"))),
            Some(Reported::Working)
        );
        assert!(tracker.take_startup_turn());
        assert!(!tracker.take_startup_turn());

        let mut later = event("begin", 3, 2);
        later.startup = true;
        tracker.witness(later);
        assert_eq!(
            tracker.report(Some(&native(State::Working, "pi"))),
            Some(Reported::Working)
        );
        assert!(!tracker.take_startup_turn());

        let mut tracker = bound();
        let mut begin = event("begin", 2, 1);
        begin.startup = true;
        tracker.witness(begin);
        tracker.witness(event("unbind", 3, 1));
        assert!(!tracker.take_startup_turn());
        assert!(!tracker.is_bound_to(ID));
    }

    #[test]
    fn trust_wait_needs_the_owned_launch_and_bind_replaces_it() {
        let mut tracker = Tracker {
            cwd: CWD.into(),
            ..Tracker::default()
        };
        let blocked = native(State::Blocked, "pi");
        assert_eq!(tracker.report(Some(&blocked)), None);
        let foreign = serde_json::json!({
            "event":"project_trust", "pid":10, "generation":1, "sequence":1,
            "cwd":"/other", "turn":0
        });
        let trust = serde_json::json!({
            "event":"project_trust", "pid":10, "generation":1, "sequence":1,
            "cwd":CWD, "turn":0
        });
        assert!(matches!(
            tracker.witness(serde_json::from_value(foreign).unwrap()),
            Witness::Ignored
        ));
        assert_eq!(tracker.report(Some(&blocked)), None);
        tracker.witness(serde_json::from_value(trust.clone()).unwrap());
        assert_eq!(tracker.status(), "unknown");
        assert_eq!(
            tracker.report(Some(&blocked)),
            Some(Reported::Blocked(None))
        );
        assert_eq!(tracker.status(), "waiting");
        assert!(matches!(
            tracker.witness(event("bind", 2, 0)),
            Witness::Bound(_)
        ));
        assert_eq!(tracker.status(), "unknown");
        assert!(matches!(
            tracker.witness(serde_json::from_value(trust).unwrap()),
            Witness::Ignored
        ));
        assert_eq!(tracker.report(Some(&native(State::Done, "pi"))), None);

        tracker.witness(event("begin", 3, 1));
        assert_eq!(
            tracker.report(Some(&native(State::Working, "pi"))),
            Some(Reported::Working)
        );
        let mut question = blocked;
        question.kind = Some(guild_session::status::Kind::Question);
        assert_eq!(
            tracker.report(Some(&question)),
            Some(Reported::Blocked(question.kind))
        );
        assert_eq!(tracker.status(), "waiting");
        assert_eq!(
            tracker.report(Some(&native(State::Working, "pi"))),
            Some(Reported::Working)
        );
        assert_eq!(tracker.report(Some(&native(State::Done, "pi"))), None);
        assert_eq!(tracker.status(), "working");
    }

    #[test]
    fn done_requires_owned_settlement_and_native_completion_in_either_order() {
        for hook_first in [true, false] {
            let mut tracker = bound();
            tracker.witness(event("begin", 2, 1));
            assert_eq!(
                tracker.report(Some(&native(State::Working, "pi"))),
                Some(Reported::Working)
            );
            let mut settled = event("settle", 3, 1);
            settled.aborted = Some(false);
            let done = native(State::Done, "pi");
            if hook_first {
                assert!(matches!(tracker.witness(settled), Witness::Ignored));
                assert_eq!(tracker.status(), "working");
                assert_eq!(tracker.report(Some(&done)), Some(Reported::Done));
            } else {
                assert_eq!(tracker.report(Some(&done)), None);
                assert_eq!(tracker.status(), "working");
                assert!(matches!(
                    tracker.witness(settled),
                    Witness::Report(Reported::Done)
                ));
            }
            assert_eq!(tracker.status(), "done");
        }
    }

    #[test]
    fn abort_and_replacement_ignore_foreign_stale_and_mismatched_events() {
        let mut tracker = bound();
        tracker.witness(event("begin", 2, 1));
        assert_eq!(tracker.report(Some(&native(State::Done, "other"))), None);
        assert_eq!(
            tracker.report(Some(&native(State::Working, "pi"))),
            Some(Reported::Working)
        );
        let mut abort = event("settle", 3, 1);
        abort.aborted = Some(true);
        let mut nested = event("settle", 3, 1);
        nested.pid = 11;
        nested.aborted = Some(false);
        assert!(matches!(tracker.witness(nested), Witness::Ignored));
        let mut foreign = event("settle", 3, 1);
        foreign.identity.as_mut().unwrap().file = "/fixture/other.jsonl".into();
        foreign.aborted = Some(false);
        assert!(matches!(tracker.witness(foreign), Witness::Ignored));
        assert_eq!(
            tracker.report(Some(&native(State::Idle, "pi"))),
            Some(Reported::Idle)
        );
        assert_ne!(tracker.status(), "done");
        assert!(matches!(
            tracker.witness(abort),
            Witness::Report(Reported::Idle)
        ));
        assert_eq!(tracker.status(), "cancelled");
        assert_eq!(tracker.report(Some(&native(State::Done, "pi"))), None);
        let mut reloaded = event("bind", 1, 0);
        reloaded.generation = 2;
        assert!(matches!(tracker.witness(reloaded), Witness::Bound(_)));
        assert!(matches!(
            tracker.witness(event("begin", 4, 2)),
            Witness::Ignored
        ));
        assert_eq!(tracker.status(), "unknown");
    }
}

pub(crate) mod compatible;
pub(crate) mod delivery;
