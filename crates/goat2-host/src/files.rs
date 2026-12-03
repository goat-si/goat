//! Moved to goat2-host-assets (PART_HOT Wave 1c); `crate::files::...` keeps resolving.
//!
//! `files/ws.rs` (the `workspace_list_entries` / `subscribe_workspace` WebSocket glue) needs `WsHost`,
//! the connection types and the worktree wiring, so it stays in the facade at its old path.

pub use goat2_host_assets::files::*;

pub(crate) mod ws;
