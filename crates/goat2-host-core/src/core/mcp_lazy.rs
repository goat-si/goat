//! Stdio MCP servers start on a session's first call and stop after
//! [goat2_contracts::limits::MCP_LAZY_IDLE_RECLAIM_SECS] idle, through `goat2-acp-mcp-bridge lazy-stdio`
//! (PERF-P0-09, docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).
//!
//! Perf-R5 (docs/design/devlog/2026-12-11-perf-r5-mcp-lazy-scan-loop.md): on Unix every user-configured stdio
//! server is lazy by default. A server named in `HostSettings.mcp_eager_servers` starts with the session as before.
//! `GOAT2_MCP_LAZY_DEFAULT=0` turns the default off for this host process; then only the servers named in
//! `HostSettings.mcp_lazy_start_servers` (the PERF-P0-09 opt-in list, otherwise redundant) are lazy.

use crate::mcp_servers::lazy::{
    LAZY_CACHE_DIR, LazyStdioLaunch, load_or_create_cache_key, wrap_lazy_stdio,
};
use goat2_contracts::HostSettings;
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Host process kill switch: `0`, `false`, `off` or `no` turns lazy-by-default off (opt-in list only).
pub(crate) const LAZY_DEFAULT_ENV: &str = "GOAT2_MCP_LAZY_DEFAULT";

/// Whether stdio servers are lazy unless listed as eager, from the value of [LAZY_DEFAULT_ENV].
pub(crate) fn lazy_default_enabled(value: Option<&str>) -> bool {
    !matches!(
        value.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("0" | "false" | "off" | "no")
    )
}

fn lazy_default_from_env() -> bool {
    let value = std::env::var_os(LAZY_DEFAULT_ENV);
    lazy_default_enabled(value.as_ref().and_then(|v| v.to_str()))
}

/// The session's stdio servers that start on demand: every one when `lazy_default` holds, else only the opted-in
/// ones; a server named in `mcp_eager_servers` never is. HTTP servers are not started by the provider and stay as
/// they are.
pub(crate) fn lazy_server_names(
    settings: &HostSettings,
    servers: &[ResolvedExternalMcpServer],
    lazy_default: bool,
) -> Vec<String> {
    servers
        .iter()
        .filter(|s| matches!(s.transport, ExternalMcpTransport::Stdio { .. }))
        .filter(|s| !settings.mcp_eager_servers.iter().any(|n| n == &s.name))
        .filter(|s| lazy_default || settings.mcp_lazy_start_servers.iter().any(|n| n == &s.name))
        .map(|s| s.name.clone())
        .collect()
}

/// Rewrites the session's on-demand stdio launches to the lazy proxy. Anything that prevents it (no bridge beside the
/// host, an unreadable cache key, Windows) leaves those servers starting with the session, as before.
pub(crate) fn apply(
    data_dir: &Path,
    settings: &HostSettings,
    driver_kind: &str,
    resolved: &goat2_contracts::EngineConfig,
    servers: &mut [ResolvedExternalMcpServer],
) -> usize {
    apply_with(
        data_dir,
        settings,
        driver_kind,
        &resolved.cwd,
        servers,
        lazy_default_from_env(),
    )
}

pub(crate) fn apply_with(
    data_dir: &Path,
    settings: &HostSettings,
    driver_kind: &str,
    cwd: &str,
    servers: &mut [ResolvedExternalMcpServer],
    lazy_default: bool,
) -> usize {
    let lazy = lazy_server_names(settings, servers, lazy_default);
    if lazy.is_empty() {
        return 0;
    }
    if !cfg!(unix) {
        tracing::debug!(
            "on-demand MCP servers need Unix process groups; starting them with the session"
        );
        return 0;
    }
    let Some(bridge) = locate_bridge(data_dir).filter(|p| p.is_absolute()) else {
        // Once per process: with lazy-by-default every session with a stdio server reaches this.
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                "goat2-acp-mcp-bridge not found beside goat2-host; on-demand MCP servers start with the session"
            );
        }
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
        cwd: cwd.to_owned(),
    };
    wrap_lazy_stdio(servers, &lazy, &launch)
}

#[cfg(not(test))]
fn locate_bridge(_data_dir: &Path) -> Option<std::path::PathBuf> {
    goat2_engine_acp::McpBridgeCommand::locate().map(|b| b.program)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const BRIDGE: &str = "/opt/goat/bin/goat2-acp-mcp-bridge";

    fn stdio(name: &str) -> ResolvedExternalMcpServer {
        ResolvedExternalMcpServer {
            name: name.into(),
            provider_name: format!("{name}_goat"),
            transport: ExternalMcpTransport::Stdio {
                command: name.into(),
                args: vec!["--flag".into()],
                env: BTreeMap::from([("API_KEY".into(), "secret".into())]),
            },
        }
    }

    fn http(name: &str) -> ResolvedExternalMcpServer {
        ResolvedExternalMcpServer {
            name: name.into(),
            provider_name: format!("{name}_goat"),
            transport: ExternalMcpTransport::Http {
                url: "https://mcp.example.invalid/mcp".into(),
                headers: BTreeMap::new(),
            },
        }
    }

    fn command(server: &ResolvedExternalMcpServer) -> &str {
        match &server.transport {
            ExternalMcpTransport::Stdio { command, .. } => command,
            ExternalMcpTransport::Http { url, .. } => url,
        }
    }

    /// Wraps `servers` for a host in its own data dir with the test bridge set.
    fn run(
        settings: &HostSettings,
        servers: &mut [ResolvedExternalMcpServer],
        lazy_default: bool,
    ) -> usize {
        let dir = tempfile::tempdir().unwrap();
        TEST_BRIDGE
            .lock()
            .unwrap()
            .insert(dir.path().to_path_buf(), BRIDGE.into());
        let wrapped = apply_with(
            dir.path(),
            settings,
            "codex",
            "/work",
            servers,
            lazy_default,
        );
        TEST_BRIDGE.lock().unwrap().remove(dir.path());
        wrapped
    }

    #[test]
    fn default_settings_wrap_every_stdio_server_lazily() {
        let settings = HostSettings::default();
        let mut servers = [stdio("files"), http("linear"), stdio("search")];
        let wrapped = run(&settings, &mut servers, true);
        if cfg!(unix) {
            assert_eq!(wrapped, 2);
            assert_eq!(command(&servers[0]), BRIDGE);
            assert_eq!(command(&servers[2]), BRIDGE);
        } else {
            // Windows keeps the direct launch (no process-group stop there).
            assert_eq!(wrapped, 0);
            assert_eq!(command(&servers[0]), "files");
        }
        assert_eq!(command(&servers[1]), "https://mcp.example.invalid/mcp");
    }

    #[test]
    fn a_server_named_in_mcp_eager_servers_keeps_its_launch() {
        let settings = HostSettings {
            mcp_eager_servers: vec!["files".into()],
            // An eager server stays eager even when the older opt-in list also names it.
            mcp_lazy_start_servers: vec!["files".into()],
            ..HostSettings::default()
        };
        let mut servers = [stdio("files"), stdio("search")];
        let wrapped = run(&settings, &mut servers, true);
        assert_eq!(command(&servers[0]), "files");
        assert_eq!(wrapped, usize::from(cfg!(unix)));
        if cfg!(unix) {
            assert_eq!(command(&servers[1]), BRIDGE);
        }
        assert_eq!(
            lazy_server_names(&settings, &[stdio("files"), stdio("search")], true),
            ["search"]
        );
    }

    #[test]
    fn the_kill_switch_turns_the_default_off_and_keeps_the_opt_in_list() {
        for off in ["0", "false", "OFF", " no "] {
            assert!(!lazy_default_enabled(Some(off)), "{off}");
        }
        for on in [None, Some("1"), Some("true"), Some("")] {
            assert!(lazy_default_enabled(on), "{on:?}");
        }
        let mut servers = [stdio("files"), stdio("search")];
        assert_eq!(run(&HostSettings::default(), &mut servers, false), 0);
        assert_eq!(command(&servers[0]), "files");
        assert_eq!(command(&servers[1]), "search");

        let opted = HostSettings {
            mcp_lazy_start_servers: vec!["search".into()],
            ..HostSettings::default()
        };
        assert_eq!(
            lazy_server_names(&opted, &[stdio("files"), stdio("search")], false),
            ["search"]
        );
    }

    #[test]
    fn no_bridge_for_this_host_keeps_every_launch() {
        let dir = tempfile::tempdir().unwrap();
        let mut servers = [stdio("files")];
        let wrapped = apply_with(
            dir.path(),
            &HostSettings::default(),
            "codex",
            "/work",
            &mut servers,
            true,
        );
        assert_eq!(wrapped, 0);
        assert_eq!(command(&servers[0]), "files");
    }
}
