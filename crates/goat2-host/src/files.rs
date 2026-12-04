//! Moved to goat2-host-assets (PART_HOT Wave 1c); `crate::files::...` keeps resolving.
//!
//! `files/ws.rs` (the `workspace_list_entries` / `subscribe_workspace` WebSocket glue, crate-private)
//! needs `WsHost` and the connection types; it moved to goat2-host-ws with the router (PART_HOT Wave 2
//! W2-ws), where only the router uses it.

pub use goat2_host_assets::files::*;
