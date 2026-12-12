//! GOAT 2 host: terminals for the drawer and panel tabs (the herdr-core client, the terminal
//! service, its replay buffers and the TUI launch relay), moved out of goat2-host (PART_HOT Wave 1c,
//! `docs/structure/41_host_crates.md`). goat2-host re-exports it at `goat2_host::terminal` and keeps
//! the glue that needs the thread host there (`terminal/ws.rs`, the WebSocket handlers).
//!
//! The module keeps its folder (`src/terminal/`) so every moved file is a git rename.

pub mod bg_process;
mod terminal;

pub use terminal::*;

// Moved out of goat2-host: the old in-crate path `crate::engine::...` keeps resolving.
pub(crate) use goat2_host_engines::engine;
