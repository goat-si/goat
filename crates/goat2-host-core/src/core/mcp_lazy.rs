//! PERF-P0-09: opted-in stdio MCP servers start on a session's first call and stop after
//! [goat2_contracts::limits::MCP_LAZY_IDLE_RECLAIM_SECS] idle, through `goat2-acp-mcp-bridge lazy-stdio`
//! (docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).

use crate::mcp_servers::lazy::{
    LAZY_CACHE_DIR, LazyStdioLaunch, load_or_create_cache_key, wrap_lazy_stdio,
};
use goat2_contracts::HostSettings;
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use std::path::Path;
use std::time::Duration;

/// Rewrites the session's opted-in stdio launches to the lazy proxy. Anything that prevents it (no bridge beside the
/// host, an unreadable cache key, Windows) leaves those servers starting with the session, as before, with a warning.
pub(crate) fn apply(
    data_dir: &Path,
    settings: &HostSettings,
    driver_kind: &str,
    resolved: &goat2_contracts::EngineConfig,
    servers: &mut [ResolvedExternalMcpServer],
) -> usize {
    let opted = &settings.mcp_lazy_start_servers;
    let wanted = servers.iter().any(|s| {
        matches!(s.transport, ExternalMcpTransport::Stdio { .. })
            && opted.iter().any(|n| n == &s.name)
    });
    if !wanted {
        return 0;
    }
    if !cfg!(unix) {
        tracing::debug!(
            "on-demand MCP servers need Unix process groups; starting them with the session"
        );
        return 0;
    }
    let Some(bridge) = locate_bridge().filter(|p| p.is_absolute()) else {
        tracing::warn!(
            "goat2-acp-mcp-bridge not found beside goat2-host; on-demand MCP servers start with the session"
        );
        return 0;
    };
    let cache_dir = data_dir.join(LAZY_CACHE_DIR);
    let cache_key = match load_or_create_cache_key(&cache_dir) {
        Ok(key) => key,
        Err(err) => {
            tracing::warn!(error = %err.kind(), "MCP lazy cache key unavailable; on-demand MCP servers start with the session");
            return 0;
        }
    };
    let launch = LazyStdioLaunch {
        bridge,
        cache_dir,
        cache_key,
        idle: Duration::from_secs(goat2_contracts::limits::MCP_LAZY_IDLE_RECLAIM_SECS),
        driver_kind: driver_kind.to_owned(),
        // The session's resolved EngineConfig (engine_in_workspace), where the provider starts its servers.
        cwd: resolved.cwd.clone(),
    };
    wrap_lazy_stdio(servers, opted, &launch)
}

fn locate_bridge() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(path) = TEST_BRIDGE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return Some(path);
    }
    goat2_engine_acp::McpBridgeCommand::locate().map(|b| b.program)
}

/// Test-only bridge path (no process-wide environment change); only sessions with opted-in servers read it.
#[cfg(test)]
pub(crate) static TEST_BRIDGE: std::sync::Mutex<Option<std::path::PathBuf>> =
    std::sync::Mutex::new(None);
