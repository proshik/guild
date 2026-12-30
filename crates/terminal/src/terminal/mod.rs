//! The portable core of the terminal: the emulator state, the PTY reader, the
//! OSC parsing (OSC 7, 133, 7501, XTVERSION and the semantic queue), the OSC
//! 7501 record table and process ownership. There is no GPUI here: a headless
//! process can own a terminal and a test can check it without a window.

pub mod continuation;
pub mod emulator;
pub mod failure;
pub mod launch_prefix;
pub mod opencode_service;
pub mod ownership;
pub mod pi_compatible;
pub mod pi_delivery;
pub mod pi_managed;
pub mod pi_options;
pub mod pi_runtime;
pub mod pi_status;
pub mod program_status;
pub mod reply;
pub mod resize;
pub mod retiring;
mod semantic;
pub mod shell_integration;
mod shell_state;
pub mod xtversion;
