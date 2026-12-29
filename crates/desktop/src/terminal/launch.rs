//! The desktop prepares launch policy; the runtime owns the PTY and child.
use super::emulator::{GridSize, TerminalError};
use guild_session::network::Environment;
use guild_terminal::terminal::emulator::{CleanupReceipt, Emulator as CoreEmulator, Launch};
use portable_pty::CommandBuilder;
use std::{
    ffi::OsStr,
    ops::{Deref, DerefMut},
    path::Path,
};

pub(super) struct DesktopLaunch {
    cleanup: Option<CleanupReceipt>,
    #[cfg(feature = "native-preview")]
    pub(super) frame_generation: std::sync::Arc<crate::native_preview::frame_meter::Generation>,
}

impl DesktopLaunch {
    pub(super) fn new() -> Self {
        Self {
            cleanup: None,
            #[cfg(feature = "native-preview")]
            frame_generation: Default::default(),
        }
    }

    pub(super) fn embedded(cx: &mut gpui::App) -> Result<Self, TerminalError> {
        crate::root::server::require_embedded(cx)?;
        let mut launch = Self::new();
        launch.cleanup = crate::root::server::track_launch(cx);
        Ok(launch)
    }

    fn options(&self) -> Launch {
        Launch {
            hostname: crate::system::local_hostname().unwrap_or_default(),
            version: env!("CARGO_PKG_VERSION").into(),
            cleanup: self.cleanup.clone(),
            #[cfg(feature = "native-preview")]
            probe: Some({
                let generation = self.frame_generation.clone();
                guild_terminal::terminal::emulator::ReaderProbe {
                    grid_waited: crate::native_preview::resource_probe::grid_waited,
                    advanced: Box::new(move || generation.advance()),
                    parsed_bytes: crate::native_preview::resource_probe::parsed_bytes,
                }
            }),
        }
    }

    pub(super) fn program(
        &self,
        command: CommandBuilder,
        cwd: &Path,
        size: GridSize,
    ) -> Result<Emulator, TerminalError> {
        CoreEmulator::spawn_with(command, cwd, size, self.options(), false).map(Emulator)
    }

    pub(super) fn job(
        &self,
        command: CommandBuilder,
        cwd: &Path,
        size: GridSize,
    ) -> Result<Emulator, TerminalError> {
        CoreEmulator::spawn_with(command, cwd, size, self.options(), true).map(Emulator)
    }

    pub(super) fn harness(
        &self,
        command: CommandBuilder,
        cwd: &Path,
        size: GridSize,
        prefix: &str,
        network: &Environment,
    ) -> Result<Emulator, TerminalError> {
        CoreEmulator::spawn_harness_with(command, cwd, size, self.options(), |command| {
            let shell =
                super::shell::program(command.get_env("SHELL").and_then(OsStr::to_str)).to_owned();
            guild_terminal::terminal::launch_prefix::wrap_policy(
                command, prefix, cwd, &shell, network,
            )
            .map_err(TerminalError::Pty)
        })
        .map(Emulator)
    }
}

pub struct Emulator(CoreEmulator);

impl Emulator {
    /// Run a command in a pseudo-terminal.
    pub fn spawn(
        command: CommandBuilder,
        cwd: &Path,
        size: GridSize,
    ) -> Result<Self, TerminalError> {
        DesktopLaunch::new().program(command, cwd, size)
    }

    /// Run a retained terminal job with independently supervised completion.
    pub fn spawn_job(
        command: CommandBuilder,
        cwd: &Path,
        size: GridSize,
    ) -> Result<Self, TerminalError> {
        DesktopLaunch::new().job(command, cwd, size)
    }
}

impl Deref for Emulator {
    type Target = CoreEmulator;

    fn deref(&self) -> &CoreEmulator {
        &self.0
    }
}

impl DerefMut for Emulator {
    fn deref_mut(&mut self) -> &mut CoreEmulator {
        &mut self.0
    }
}

#[cfg(test)]
mod discovery_lifetime_tests {
    use super::*;
    use crate::discovery::Material;

    #[test]
    fn launch_material_survives_until_the_closing_reaper_finishes() {
        let root = tempfile::tempdir().unwrap();
        let material = Material::prepare(root.path()).unwrap();
        let path = material.path().to_owned();
        let ready = root.path().join("ready");
        let mut command = CommandBuilder::new("/bin/sh");
        command.args([
            "-c",
            &format!("trap '' HUP; touch '{}'; sleep 30", ready.display()),
        ]);
        let mut emulator = Emulator::spawn(command, root.path(), GridSize::new(80, 24)).unwrap();
        emulator.hold_launch_material(material.into_directory());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ready.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(ready.exists());
        let over = emulator.let_go().unwrap();
        drop(emulator);
        assert!(
            path.exists(),
            "the closing child still owns its instruction files"
        );
        over.recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert!(
            !path.exists(),
            "only the finished reaper releases launch files"
        );
    }
}
