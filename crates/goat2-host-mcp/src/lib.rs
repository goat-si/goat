//! GOAT 2 host: the authenticated agent MCP router (`Service`, `describe`, Code Mode's `code_run`,
//! the circuit breaker, long-running operations, and the router halves of the dispatch files), moved out
//! of goat2-host (PART_HOT Wave 2 W2-mcp, `docs/lanes/PART_HOT_W2.md`). The router reaches the host only
//! through `McpHost` (goat2-host-ports); goat2-host re-exports this crate at `goat2_host::mcp` and keeps
//! the host halves (`handle_host`, `authorize_*`, `precheck_write`) at their old paths.
//!
//! The module keeps its folder (`src/mcp/`) so every moved file is a git rename.
//!
//! `external_mailbox` (the external MCP session mailbox store) and `remote_mcp_tunnel` (Remote MCP
//! Connect: config, grants proxy and the outbound WebSocket bridge) moved here from
//! `goat2-host-core::core` (host-core extraction Wave E); goat2-host-core re-exports both at their old
//! `crate::core::*` paths.

pub mod external_mailbox;
pub mod goat_app_servers;
pub mod goat_app_sidecars;
pub mod human_approval_lease;
mod mcp;
pub mod oauth;
pub mod remote_mcp_tunnel;
pub mod teleport;

pub use mcp::*;

// Path aliases for the moved bodies: `crate::api::...`, `crate::control::machine::...` and the rest name
// what goat2-host re-exports at those paths.
pub(crate) use goat2_host_assets::html_render;
pub(crate) use goat2_host_engines::providers;
pub(crate) use goat2_host_kit::{auth, http_guard, util};
pub(crate) use goat2_host_ports::{api, bot, control, core};
pub(crate) use goat2_host_screen::screen;

// Linked so its isolation runs before the tests: the vault stays out of the system keyring.
#[cfg(test)]
use goat2_host_testkit as _;
