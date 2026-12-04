//! Moved to goat2-host-terminal (PART_HOT Wave 1c); `crate::terminal::...` keeps resolving.
//!
//! `ws.rs` (the WebSocket handlers) names `WsHost`; core and the WebSocket router both call it, so it moved
//! to goat2-host-ports (PART_HOT Wave 2 W2-ports) and is re-exported here.

pub use goat2_host_terminal::*;

pub(crate) use goat2_host_ports::terminal::ws;

// Terminal tests that need the facade (a whole `Host`, core, the store, engines or `ws`), split out of
// `terminal/tests.rs` when the rest moved, and the TUI tests, which drive a whole `Host`.
#[cfg(all(test, unix))]
mod host_tests;
#[cfg(all(test, unix))]
mod tui_tests;
