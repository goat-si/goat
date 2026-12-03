//! Moved to goat2-host-forge (PART_HOT Wave 1c); `crate::forge::...` and `goat2_host::forge::...`
//! keep resolving.
//!
//! The WebSocket handlers (`forge/ws.rs`) reach up into `WsHost`, worktree wiring and the files
//! module, so they stay in the facade at their old path (PART_HOT sections 2 and 4).

pub use goat2_host_forge::*;

pub mod ws;
