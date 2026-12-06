//! The portable terminal core: the emulator state, the PTY reader, the OSC
//! parsing (OSC 7, 133, 7501, XTVERSION and the semantic queue), the OSC 7501
//! record table and process ownership. The PTY's bounded transport is shared
//! through `guild-session`. No GPUI: a headless process can own a terminal and
//! a test can check it without a window. `just boundaries` forbids GPUI here.

pub mod terminal;
pub use guild_session::transport;
