//! The bridge program for on-demand MCP servers (goat2_host_engines::mcp_lazy), as this host finds it.

use std::path::{Path, PathBuf};

#[cfg(not(test))]
pub(crate) fn locate_bridge(_data_dir: &Path) -> Option<PathBuf> {
    crate::engine::acp::locate_mcp_bridge()
}

/// Unit tests see only the bridge set for their own host's data dir: never one from the environment or beside the
/// test binary, and never one another test set in parallel.
#[cfg(test)]
pub(crate) fn locate_bridge(data_dir: &Path) -> Option<PathBuf> {
    TEST_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(data_dir)
        .cloned()
}

/// Test-only bridge path per host data dir (no process-wide environment change).
#[cfg(test)]
pub(crate) static TEST_BRIDGE: std::sync::Mutex<std::collections::BTreeMap<PathBuf, PathBuf>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
