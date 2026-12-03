//! Moved to goat2-host-terminal (PART_HOT Wave 1c); `crate::terminal::...` keeps resolving.
//!
//! `ws.rs` (the WebSocket handlers) reaches up into the thread host and `crate::ws`, so it stays in
//! the facade at its old path (PART_HOT sections 2 and 4).

pub use goat2_host_terminal::*;

pub(crate) mod ws;

// Terminal tests that need the facade (a whole `Host`, core, the store, engines or `ws`), split out of
// `terminal/tests.rs` when the rest moved, and the TUI tests, which drive a whole `Host`.
#[cfg(all(test, unix))]
mod host_tests;
#[cfg(all(test, unix))]
mod tui_tests;
