//! The terminal: ours, on top of `alacritty_terminal`.
//!
//! The off-the-shelf `gpui-terminal` 0.1.0 was tried and dropped. It does
//! not handle `Flags::DIM` — and `claude` sends that flag dozens of times,
//! it is how hints are drawn — so they came out at full brightness,
//! indistinguishable from typed text. `INVERSE`, `HIDDEN` and `STRIKEOUT`
//! were lost along with `DIM`. It cannot be fixed from outside: the flags
//! are lost inside its own rendering.
//!
//! ANSI parsing is still done by `alacritty_terminal`. Ours here is only what
//! touches the screen: colours, line runs, keys, size.
//!
//! The emulator core — the PTY, the grid state, the OSC parsing (OSC 7, 133,
//! 7501, XTVERSION and the semantic queue), the OSC 7501 record table, process
//! ownership and the byte/item transport — lives in `guild_terminal`, a crate
//! without GPUI. The desktop re-exports it here so the rest of the window keeps
//! its `crate::terminal::…` paths.

pub mod emulator {
    pub use super::launch::Emulator;
    #[cfg(feature = "adaptive-terminal-refresh")]
    pub(super) use guild_terminal::terminal::emulator::demand;
    #[cfg(all(test, feature = "adaptive-terminal-refresh"))]
    pub(super) use guild_terminal::terminal::emulator::test_batched_output;
    pub use guild_terminal::terminal::emulator::{
        GridSize, Listener, SharedTerm, TerminalError, TerminalEvent, command_line,
    };
    pub(crate) use guild_terminal::terminal::emulator::{INPUT_BYTES, JobCompletion};
    #[cfg(test)]
    pub(super) use guild_terminal::terminal::emulator::{text_of, wait_for};
}
pub use guild_terminal::terminal::failure;
pub(crate) mod ownership {
    pub(crate) use guild_terminal::terminal::ownership::{
        Holder, Snapshot, await_holders, monotonic_birth, quiescent_session,
    };
}
pub use guild_terminal::terminal::program_status;
pub use guild_terminal::terminal::reply;
pub use guild_terminal::terminal::resize;
pub mod retiring {
    pub use guild_terminal::terminal::retiring::{alive, wait_gone};
    #[cfg(test)]
    pub(crate) use guild_terminal::terminal::retiring::{
        begin_for_test as begin, end_for_test as end,
    };
}
pub(crate) use guild_terminal::terminal::shell_integration;
pub use guild_terminal::terminal::xtversion;

pub mod facts;
pub mod find;
mod find_worker;
pub mod font;
pub(crate) mod geometry;
pub mod keys;
mod launch;
mod launch_prefix;
pub mod links;
pub mod mouse;
pub mod paint;
pub mod palette;
pub mod scroll;
pub mod select;
pub mod shell;
pub mod sprite;
pub mod view;

#[cfg(feature = "adaptive-terminal-refresh")]
pub(crate) mod refresh;
