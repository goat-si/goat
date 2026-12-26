//! Stdio MCP servers start on a session's first call and stop after
//! [goat2_contracts::limits::MCP_LAZY_IDLE_RECLAIM_SECS] idle, through `goat2-acp-mcp-bridge lazy-stdio`
//! (PERF-P0-09, docs/design/devlog/2026-12-08-perf-p0-09-mcp-lazy-spawn.md).
//!
//! Perf-R5 (docs/design/devlog/2026-12-11-perf-r5-mcp-lazy-scan-loop.md): on Unix every user-configured stdio
//! server is lazy by default. A server named in `HostSettings.mcp_eager_servers` starts with the session as before.
//! `GOAT2_MCP_LAZY_DEFAULT=0` turns the default off for this host process; then only the servers named in
//! `HostSettings.mcp_lazy_start_servers` (the PERF-P0-09 opt-in list, otherwise redundant) are lazy.

use goat2_contracts::HostSettings;
use goat2_engine_api::{ExternalMcpTransport, ResolvedExternalMcpServer};
use goat2_host_gateway::mcp_servers::lazy::{
    LAZY_CACHE_DIR, LazyStdioLaunch, PRIVATE_STARTS_DIR, load_or_create_cache_key, wrap_lazy_stdio,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Host process kill switch: `0`, `false`, `off` or `no` turns lazy-by-default off (opt-in list only).
const LAZY_DEFAULT_ENV: &str = "GOAT2_MCP_LAZY_DEFAULT";

/// Whether stdio servers are lazy unless listed as eager, from the value of [LAZY_DEFAULT_ENV].
fn lazy_default_enabled(value: Option<&str>) -> bool {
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
fn lazy_server_names(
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

/// Where the on-demand servers of one session keep their lists and events.
#[derive(Debug, Clone, Copy)]
pub struct CacheFolders<'a> {
    /// The host's. The key for the names of the lists stays in it, where no agent behind the Vault fence can read it.
    pub data_dir: &'a Path,
    /// The session's own folder when it runs behind the fence, which hides [LAZY_CACHE_DIR]. None = [LAZY_CACHE_DIR].
    pub session: Option<&'a Path>,
}

/// Rewrites the session's on-demand stdio launches to the lazy proxy. Anything that prevents it (no bridge beside the
/// host, an unreadable cache key, Windows) leaves those servers starting with the session, as before. `locate_bridge`
/// gets the data dir, so that a host under test finds only its own bridge.
pub fn apply(
    folders: CacheFolders<'_>,
    settings: &HostSettings,
    driver_kind: &str,
    resolved: &goat2_contracts::EngineConfig,
    servers: &mut [ResolvedExternalMcpServer],
    locate_bridge: fn(&Path) -> Option<PathBuf>,
) -> usize {
    apply_with(
        folders,
        settings,
        driver_kind,
        &resolved.cwd,
        servers,
        lazy_default_from_env(),
        locate_bridge,
    )
}

fn apply_with(
    folders: CacheFolders<'_>,
    settings: &HostSettings,
    driver_kind: &str,
    cwd: &str,
    servers: &mut [ResolvedExternalMcpServer],
    lazy_default: bool,
    locate_bridge: fn(&Path) -> Option<PathBuf>,
) -> usize {
    let data_dir = folders.data_dir;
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
    let shared = || data_dir.join(LAZY_CACHE_DIR);
    let cache_dir = folders.session.map_or_else(shared, Path::to_path_buf);
    let cache_key = match load_or_create_cache_key(data_dir) {
        Ok(key) => key,
        Err(err) => {
            tracing::warn!(error = %err.kind(), "MCP lazy cache key unavailable; on-demand MCP servers start with the session");
            return 0;
        }
    };
    let launch = LazyStdioLaunch {
        bridge,
        cache_dir,
        private_starts: data_dir.join(PRIVATE_STARTS_DIR),
        cache_key,
        idle: Duration::from_secs(goat2_contracts::limits::MCP_LAZY_IDLE_RECLAIM_SECS),
        driver_kind: driver_kind.to_owned(),
        // The session's resolved EngineConfig (engine_in_workspace), where the provider starts its servers.
        cwd: cwd.to_owned(),
    };
    wrap_lazy_stdio(servers, &lazy, &launch)
}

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

    /// Wraps `servers` for a host in its own data dir that finds [BRIDGE].
    fn run(
        settings: &HostSettings,
        servers: &mut [ResolvedExternalMcpServer],
        lazy_default: bool,
    ) -> usize {
        let dir = tempfile::tempdir().unwrap();
        run_in(shared(dir.path()), settings, servers, lazy_default)
    }

    fn shared(data_dir: &Path) -> CacheFolders<'_> {
        CacheFolders {
            data_dir,
            session: None,
        }
    }

    fn run_in(
        folders: CacheFolders<'_>,
        settings: &HostSettings,
        servers: &mut [ResolvedExternalMcpServer],
        lazy_default: bool,
    ) -> usize {
        apply_with(
            folders,
            settings,
            "codex",
            "/work",
            servers,
            lazy_default,
            |_| Some(BRIDGE.into()),
        )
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
            shared(dir.path()),
            &HostSettings::default(),
            "codex",
            "/work",
            &mut servers,
            true,
            |_| None,
        );
        assert_eq!(wrapped, 0);
        assert_eq!(command(&servers[0]), "files");
    }

    /// The folders of the list and of the events in a launch.
    #[cfg(unix)]
    fn folders_of(server: &ResolvedExternalMcpServer) -> [&Path; 2] {
        let ExternalMcpTransport::Stdio { args, .. } = &server.transport else {
            panic!("stdio expected");
        };
        ["--cache", "--events-spool"].map(|flag| {
            let at = args.iter().position(|arg| arg == flag).unwrap();
            Path::new(&args[at + 1]).parent().unwrap()
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_fenced_session_uses_its_own_folder_and_every_other_one_the_shared() {
        let dir = tempfile::tempdir().unwrap();
        let common = dir.path().join("cache/mcp-lazy");
        let own = common.join("t1");
        let fenced = CacheFolders {
            session: Some(&own),
            ..shared(dir.path())
        };
        for (folders, expected) in [(shared(dir.path()), &common), (fenced, &own)] {
            let mut servers = [stdio("files")];
            let settings = HostSettings::default();
            assert_eq!(run_in(folders, &settings, &mut servers, true), 1);
            assert_eq!(folders_of(&servers[0]), [expected, expected]);
        }
        // The key is in neither of them.
        assert!(dir.path().join("keys/mcp-lazy.key").is_file());
        assert!(!common.join("key").exists() && !own.join("key").exists());
    }
}
