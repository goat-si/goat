//! On-demand MCP servers (goat2_host_engines::mcp_lazy) in this host: their bridge program and their folder.

use goat2_host_engines::mcp_lazy::{self, CacheFolders};
use std::path::{Path, PathBuf};

/// Rewrites the on-demand servers of `spec`. The Vault fence hides the shared folder, so the servers of a fenced session
/// use the thread's own, which exists before the session, and the host reads their events there.
pub(crate) fn apply(
    data_dir: &Path,
    settings: &goat2_contracts::HostSettings,
    driver: &str,
    spec: &mut crate::engine::SessionSpec,
) {
    let session = (spec.vault_fence.as_ref()).and_then(|_| {
        crate::projects::vault_fence::mcp_cache_folder(data_dir, spec.thread_id.as_str())
    });
    let folders = CacheFolders {
        data_dir,
        session: session.as_deref(),
    };
    let servers = &mut spec.external_mcp_servers;
    let wrapped = mcp_lazy::apply(
        folders,
        settings,
        driver,
        &spec.engine,
        servers,
        locate_bridge,
    );
    if let Some(folder) = session.filter(|_| wrapped > 0) {
        goat2_host_mcp::events::global_mcp_event_bus().attach_session_folder(&folder);
    }
}

#[cfg(not(test))]
fn locate_bridge(_data_dir: &Path) -> Option<PathBuf> {
    crate::engine::acp::locate_mcp_bridge()
}

/// Unit tests see only the bridge set for their own host's data dir: never one from the environment or beside the
/// test binary, and never one another test set in parallel.
#[cfg(test)]
fn locate_bridge(data_dir: &Path) -> Option<PathBuf> {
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

#[cfg(all(test, unix))]
#[path = "mcp_lazy_tests.rs"]
mod tests;
