//! Authenticated agent MCP endpoint. The router (`Service`, `describe`, Code Mode's `code_run`, the
//! circuit breaker, operations and the router halves of the dispatch files) moved to goat2-host-mcp
//! (PART_HOT Wave 2 W2-mcp); `crate::mcp::...` and `goat2_host::mcp::...` keep resolving.
//!
//! What core needs stays here or comes straight from the crates below the router: the host halves of
//! the split files (each re-exports its router half), `keys` (its host test), `host_status`,
//! `schedule`'s host status fan-out and `remote_dispatch` (host side, whole), the shared MCP model from
//! goat2-host-ports and the catalog from goat2-host-mcp-catalog.

pub use goat2_host_mcp::*;

pub use goat2_host_mcp_catalog::SCREEN_TARGET_API;
pub(crate) use goat2_host_mcp_catalog::listed;
use goat2_host_ports::mcp::failure_classes;
pub use goat2_host_ports::mcp::{cell_recover, code_mode};
pub(crate) use goat2_host_ports::mcp::{code_run, key_domains, outbound, workspace_path};

pub mod control_extended;
pub mod device_dispatch;
pub(crate) mod docs;
pub(crate) mod environment;
pub mod extra_dispatch;
pub(crate) mod host_status;
pub mod keys;
pub mod part5_ops;
pub mod remote_dispatch;
pub mod schedule;

// MCP router tests that need a whole `Host`.
#[cfg(test)]
#[path = "mcp/host_tests.rs"]
mod tests;
