//! Remote-thread Files, terminal and Git/Version Control routing over authenticated Pen 2 peers.
//!
//! Mirrors GOAT 1's environment-routed panels (`packages/client-runtime/src/state/projectCommands.ts:143-230`,
//! `state/terminal.ts:45-105`, `state/vcs.ts`, `rpc/client.ts:188-196` @ 916b5ccc1b2):
//! - Unary panel commands and reads travel over `/mesh/rpc` (`PeerRpcBody::UiThreadPanel`).
//! - Live terminal I/O (`subscribe_terminal`, `terminal_input`, `terminal_resize`), workspace watches
//!   (`subscribe_workspace`), and pull request leases (`subscribe_pull_request`) travel over `/mesh/panel_stream`.
//! - Every peer request MUST bind to an existing local `threadId` on the owning host and confines
//!   filesystem, git, and terminal operations to that thread's workspace or terminals. Never bounces two hops.
//!
//! This is the router half (PART_HOT Wave 2 W2-ws): the UI connection's panel streams. The functions that
//! execute a peer's panel frame on the owning host take a whole `Host` and stay in goat2-host's
//! `ws/remote_panel/mod.rs`, which re-exports this module (PART_HOT_W2 §3 rule 2).

mod git_action_stream;
mod stream;
// The peer workspace and terminal checks live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP remote
// dispatch and the host functions below both validate with them.
use goat2_host_ports::ws::remote_panel::validate;

pub(crate) use stream::RemotePanelConn;
pub(super) use stream::handle_ui_frame;
pub(crate) use validate::{
    WorkspaceAccess, validate_peer_git_repo_boundary, validate_peer_terminal_owner,
    validate_peer_thread_cwd,
};

// The closed peer panel-frame deserializer and its allowlist live in goat2-host-peer (PART_HOT Wave 0b).
pub(crate) use goat2_host_peer::remote_panel::{panel_machine, panel_thread_id};

// `clear_panel_machine` and `is_mutating_panel_frame` live in goat2-host-ports (PART_HOT Wave 2 W2-ports): the MCP
// remote dispatch and the host functions below both use them.
pub(crate) use goat2_host_ports::ws::remote_panel::is_mutating_panel_frame;

#[cfg(test)]
mod tests;
