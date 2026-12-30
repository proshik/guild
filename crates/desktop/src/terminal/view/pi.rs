//! Per-launch material for the native Pi terminal.
#[cfg(test)]
pub(crate) use guild_terminal::terminal::pi_status::Identity;
pub(crate) use guild_terminal::terminal::pi_status::{Event, Tracker, UsageBinding, Witness};
use std::{io, path::Path};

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
    let (dir, cwd, delivery_socket) = guild_terminal::terminal::pi_managed::prepare_extension(
        command, session, runtime, cwd, socket, prompt, managed,
    )?;
    Ok((dir, Tracker::new(cwd, delivery_socket)))
}

pub(crate) use guild_terminal::terminal::pi_compatible as compatible;
pub(crate) use guild_terminal::terminal::pi_delivery as delivery;
