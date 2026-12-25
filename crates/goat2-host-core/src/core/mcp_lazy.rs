//! Where this host finds the lazy stdio proxy of [goat2_host_ports::core::mcp_lazy].

use goat2_contracts::HostSettings;
use goat2_engine_api::ResolvedExternalMcpServer;
use std::path::Path;

pub(crate) fn apply(
    data_dir: &Path,
    settings: &HostSettings,
    driver_kind: &str,
    resolved: &goat2_contracts::EngineConfig,
    servers: &mut [ResolvedExternalMcpServer],
) -> usize {
    goat2_host_ports::core::mcp_lazy::apply(
        data_dir,
        settings,
        driver_kind,
        resolved,
        servers,
        || locate_bridge(data_dir),
    )
}

#[cfg(not(test))]
fn locate_bridge(_data_dir: &Path) -> Option<std::path::PathBuf> {
    crate::engine::acp::locate_mcp_bridge()
}

/// Unit tests see only the bridge set for their own host's data dir: never one from the environment or beside the
/// test binary, and never one another test set in parallel.
#[cfg(test)]
fn locate_bridge(data_dir: &Path) -> Option<std::path::PathBuf> {
    TEST_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(data_dir)
        .cloned()
}

/// Test-only bridge path per host data dir (no process-wide environment change).
#[cfg(test)]
pub(crate) static TEST_BRIDGE: std::sync::Mutex<
    std::collections::BTreeMap<std::path::PathBuf, std::path::PathBuf>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());
