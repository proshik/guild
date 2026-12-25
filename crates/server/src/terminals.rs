use crate::Failure;
use guild_session::server::{
    client::{Command, Display, ManagedAgent, TerminalId},
    rpc,
};
use guild_terminal::terminal::{
    emulator::{CleanupReceipt, Emulator, GridSize, Launch, TerminalEvent},
    reply,
};
use portable_pty::CommandBuilder;
use std::{
    io,
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_TERMINALS: usize = 32;
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) fn valid_display(display: &Display) -> bool {
    (display.colours.is_empty() || display.colours.len() == 259)
        && display
            .cell_pixels
            .is_none_or(|size| size.into_iter().all(|n| (1..=120).contains(&n)))
}

pub(crate) fn validate(command: &Command) -> Result<(), Failure> {
    if command.name.is_empty()
        || command.name.len() > 128
        || command.name.chars().any(char::is_control)
        || !absolute_path(&command.cwd)
        || !absolute_path(&command.program)
        || command.args.len() > 64
        || command
            .args
            .iter()
            .any(|arg| arg.len() > 8192 || arg.contains('\0'))
        || !valid_geometry(command.geometry)
        || !valid_display(&command.display)
    {
        return Err((-32602, "invalid terminal command"));
    }
    Ok(())
}

pub(crate) fn valid_geometry([cols, rows]: [u16; 2]) -> bool {
    (2..=512).contains(&cols) && (1..=256).contains(&rows)
}

fn absolute_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|path| path.len() <= 4096 && !path.contains('\0'))
}

pub(crate) struct Terminal {
    pub id: TerminalId,
    pub emulator: Emulator,
    pub name: String,
    pub agent: Option<ManagedAgent>,
    pub exited: bool,
    pub view: Option<crate::viewing::View>,
    pub display: Display,
    waiting: Vec<reply::Reply>,
    closing: Option<Closing>,
}

struct Closing {
    receipt: Option<Receiver<bool>>,
    deadline: Instant,
    unverified: bool,
}

impl Terminal {
    pub(crate) fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    pub(crate) fn cleanup_unverified(&self) -> bool {
        self.closing.as_ref().is_some_and(|close| close.unverified)
    }

    fn answer(&mut self, query: &reply::Reply) -> bool {
        let Some(answer) =
            self.emulator
                .answer_query(query, self.display.cell_pixels, &self.display.colours)
        else {
            return false;
        };
        self.emulator.send(answer.as_bytes());
        true
    }

    pub(crate) fn resize(&mut self, geometry: [u16; 2], display: Option<Display>) {
        let size = GridSize::new(geometry[0].into(), geometry[1].into());
        if self.emulator.size() != size {
            self.view = None;
            self.emulator.resize(size);
        }
        if let Some(display) = display {
            self.display = display;
            for query in std::mem::take(&mut self.waiting) {
                if !self.answer(&query) {
                    self.waiting.push(query);
                }
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Terminals {
    pub entries: Vec<Terminal>,
    pub revision: u64,
    failed_starts: Vec<CleanupReceipt>,
    unverified_start: bool,
}

impl Terminals {
    pub(crate) fn open(
        &mut self,
        command: Command,
        agent: Option<ManagedAgent>,
        hostname: &str,
    ) -> Result<TerminalId, Failure> {
        if self.entries.len() + self.failed_starts.len() >= MAX_TERMINALS {
            return Err((rpc::ADMISSION_REFUSED, "terminal capacity exceeded"));
        }
        let session = command.session.unwrap_or_default();
        if let Some(agent) = &agent {
            if self.unverified_start || !self.failed_starts.is_empty() || agent.resume {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "managed launch quiescence is unverified",
                ));
            }
            if agent.conversation.as_ref().is_some_and(|conversation| {
                self.entries.iter().any(|entry| {
                    entry.agent.as_ref().is_some_and(|existing| {
                        existing.harness == agent.harness
                            && existing.conversation.as_ref() == Some(conversation)
                    })
                })
            }) {
                return Err((
                    rpc::ADMISSION_REFUSED,
                    "conversation already has a terminal runtime",
                ));
            }
        }
        if self.entries.iter().any(|entry| entry.id.session == session) {
            return Err((
                rpc::ADMISSION_REFUSED,
                "session already has a terminal runtime",
            ));
        }
        let id = TerminalId {
            session,
            generation: Uuid::new_v4(),
        };
        let mut builder = CommandBuilder::new(command.program);
        builder.args(command.args);
        if agent.is_some() {
            builder.env(guild_session::SESSION_VAR, session.to_string());
            builder.env("GUILD_RUNTIME", id.generation.to_string());
        }
        if let Some(proxy) = command.proxy {
            for (key, value) in proxy
                .environment()
                .map_err(|_| (rpc::ADMISSION_REFUSED, "invalid terminal proxy policy"))?
            {
                if let Some(value) = value {
                    builder.env(key, value);
                } else {
                    builder.env_remove(key);
                }
            }
        }
        let material =
            guild_terminal::terminal::shell_integration::prepare(&mut builder).map_err(|_| {
                (
                    rpc::ADMISSION_REFUSED,
                    "terminal shell integration could not start",
                )
            })?;
        let cleanup = CleanupReceipt::default();
        self.failed_starts.push(cleanup.clone());
        let mut emulator = Emulator::spawn_server(
            builder,
            &command.cwd,
            GridSize::new(command.geometry[0].into(), command.geometry[1].into()),
            Launch {
                hostname: hostname.to_owned(),
                cleanup: Some(cleanup),
                ..Default::default()
            },
        )
        .map_err(|_| (rpc::ADMISSION_REFUSED, "terminal could not start"))?;
        // A successful open now owes its cleanup through the inventory entry.
        self.failed_starts.pop();
        emulator.hold_shell_material(material);
        self.entries.push(Terminal {
            id,
            emulator,
            name: command.name,
            agent,
            exited: false,
            view: None,
            display: command.display,
            waiting: Vec::new(),
            closing: None,
        });
        self.revision += 1;
        Ok(id)
    }

    pub(crate) fn get(&mut self, id: TerminalId) -> Result<&mut Terminal, Failure> {
        self.entries
            .iter_mut()
            .find(|entry| entry.id == id && !entry.is_closing())
            .ok_or((rpc::TERMINAL_NOT_FOUND, "terminal runtime is not available"))
    }

    pub(crate) fn close(&mut self, id: TerminalId) -> Result<(), Failure> {
        let entry = self.get(id)?;
        entry.view = None;
        entry.closing = Some(Closing {
            deadline: Instant::now() + CLEANUP_TIMEOUT,
            receipt: entry.emulator.let_go_verified(),
            unverified: false,
        });
        self.revision += 1;
        Ok(())
    }

    pub(crate) fn clear_views(&mut self) {
        for entry in &mut self.entries {
            entry.view = None;
        }
    }

    fn settle_failed_starts(&mut self) {
        self.failed_starts
            .retain(|receipt| match receipt.settled() {
                None => true,
                Some(verified) => {
                    self.unverified_start |= !verified;
                    false
                }
            });
    }

    pub(crate) fn tick(&mut self) {
        self.settle_failed_starts();
        let mut i = 0;
        while i < self.entries.len() {
            let terminal = &mut self.entries[i];
            if let Some(closing) = &mut terminal.closing {
                let result = closing.receipt.as_ref().map(Receiver::try_recv);
                match result {
                    Some(Ok(true)) => {
                        self.entries.remove(i);
                        self.revision += 1;
                        continue;
                    }
                    Some(Err(TryRecvError::Empty)) if Instant::now() < closing.deadline => {}
                    _ => {
                        if result != Some(Err(TryRecvError::Empty)) {
                            closing.receipt = None;
                        }
                        if !closing.unverified {
                            closing.unverified = true;
                            self.revision += 1;
                        }
                    }
                }
                i += 1;
                continue;
            }
            terminal.emulator.flush_stale_sync();
            for _ in 0..256 {
                match terminal.emulator.next_event() {
                    Some(TerminalEvent::Reply(query)) => {
                        if !terminal.answer(&query) && terminal.waiting.len() < reply::SIZES_WAITING
                        {
                            terminal.waiting.push(query);
                        }
                    }
                    Some(TerminalEvent::Exited) => {
                        terminal.exited = true;
                        self.revision += 1;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
            i += 1;
        }
    }

    pub(crate) fn stop(&mut self) -> io::Result<()> {
        let deadline = Instant::now() + CLEANUP_TIMEOUT;
        let receipts = self
            .entries
            .iter_mut()
            .map(|terminal| {
                terminal.view = None;
                match terminal.closing.take() {
                    Some(closing) => (closing.receipt, closing.deadline),
                    None => (terminal.emulator.let_go_verified(), deadline),
                }
            })
            .collect::<Vec<_>>();
        self.entries.clear();
        let mut confirmed = true;
        for (receipt, deadline) in receipts {
            confirmed &= receipt.is_some_and(|receipt| {
                receipt.recv_timeout(deadline.saturating_duration_since(Instant::now())) == Ok(true)
            });
        }
        while !self.failed_starts.is_empty() {
            self.settle_failed_starts();
            if self.failed_starts.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !confirmed || self.unverified_start || !self.failed_starts.is_empty() {
            return Err(unverified_cleanup());
        }
        Ok(())
    }
}

fn unverified_cleanup() -> io::Error {
    io::Error::other("terminal process cleanup is unverified")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unverified_close_does_not_invalidate_a_neighboring_terminal() {
        let cwd = tempfile::tempdir().unwrap();
        let command = || Command {
            program: "/bin/sh".into(),
            cwd: cwd.path().into(),
            name: "Shell".into(),
            session: None,
            args: vec!["-c".into(), "read -r _".into()],
            geometry: [40, 5],
            display: Default::default(),
            proxy: None,
        };
        let mut terminals = Terminals::default();
        let closed = terminals.open(command(), None, "fixture").unwrap();
        let neighbor = terminals.open(command(), None, "fixture").unwrap();
        let pid = terminals.get(neighbor).unwrap().emulator.process_id();
        terminals.close(closed).unwrap();
        let (failed, receipt) = std::sync::mpsc::channel();
        failed.send(false).unwrap();
        terminals.entries[0].closing.as_mut().unwrap().receipt = Some(receipt);
        let closing_revision = terminals.revision;
        terminals.tick();
        assert!(terminals.entries[0].is_closing());
        assert!(terminals.entries[0].cleanup_unverified());
        assert_eq!(terminals.revision, closing_revision + 1);
        assert!(pid.is_some());
        assert_eq!(terminals.get(neighbor).unwrap().emulator.process_id(), pid);
        assert!(
            terminals.stop().is_err(),
            "shutdown must not claim verified cleanup"
        );
    }
}
