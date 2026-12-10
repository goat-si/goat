//! Trusted helper configuration from the environment or layout discovery, and helper readiness.

use super::*;

/// Trusted host configuration for spawning the headless `@goat2/browser-helper` child.
#[derive(Clone, Debug)]
pub struct BrowserHelperConfig {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub run_as_node: bool,
    pub executable_path: Option<PathBuf>,
    pub chrome_headless_shell_dir: Option<PathBuf>,
    pub max_tabs_per_thread: Option<u32>,
    pub max_tabs_total: Option<u32>,
    pub idle_timeout_ms: Option<u64>,
    pub init_timeout: Duration,
}

/// V8 old-space ceiling of the browser helper (PERF-P1-04). Idle it holds about 30 MB of heap; page snapshots and
/// screenshots pass through it. Past the ceiling it dies with V8's out-of-memory error and the next browser call
/// starts it again.
pub(super) const BROWSER_HELPER_HEAP_MB: u32 = 512;

/// The heap ceiling, then the helper's entry.
pub(super) fn helper_args(entry: OsString) -> Vec<OsString> {
    vec![
        goat2_engine_api::process::node_heap_limit_arg(BROWSER_HELPER_HEAP_MB),
        entry,
    ]
}

impl BrowserHelperConfig {
    /// Builds configuration strictly from environment variables.
    ///
    /// Returns `None` if `GOAT2_BROWSER_HELPER=0`, if `GOAT2_BROWSER_HELPER_ENTRY` is unset,
    /// empty, or does not exist on disk, or if no Node executable can be resolved.
    pub fn from_env() -> Option<Self> {
        Self::from_env_vars(
            std::env::var_os(ENV_BROWSER_HELPER),
            std::env::var_os(ENV_BROWSER_HELPER_ENTRY),
            std::env::var_os(ENV_BROWSER_HELPER_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_RUN_AS_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_EXECUTABLE),
            std::env::var_os("PATH"),
        )
    }

    /// Discovers a browser helper configuration from environment variables or standard layout
    /// paths relative to the current executable.
    ///
    /// Returns `None` if `GOAT2_BROWSER_HELPER=0`. If `GOAT2_BROWSER_HELPER_ENTRY` is set at all,
    /// delegates strictly to [Self::from_env] with no silent fallback.
    pub fn discover() -> Option<Self> {
        let exe = std::env::current_exe()
            .ok()
            .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
        Self::discover_with(
            std::env::var_os(ENV_BROWSER_HELPER),
            std::env::var_os(ENV_BROWSER_HELPER_ENTRY),
            std::env::var_os(ENV_BROWSER_HELPER_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_RUN_AS_NODE),
            std::env::var_os(ENV_BROWSER_HELPER_EXECUTABLE),
            std::env::var_os("PATH"),
            exe.as_deref(),
        )
    }

    pub(super) fn from_env_vars(
        switch: Option<OsString>,
        entry: Option<OsString>,
        node: Option<OsString>,
        run_as_node: Option<OsString>,
        executable_path: Option<OsString>,
        path_var: Option<OsString>,
    ) -> Option<Self> {
        if switch.as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        let entry_path = entry.filter(|v| !v.is_empty()).map(PathBuf::from)?;
        if !entry_path.is_file() {
            return None;
        }
        let program = resolve_node_program(node.as_deref(), path_var.as_deref())?;
        Some(Self {
            program,
            args: helper_args(entry_path.into_os_string()),
            run_as_node: run_as_node.as_deref() == Some(OsStr::new("1")),
            executable_path: executable_path.filter(|v| !v.is_empty()).map(PathBuf::from),
            chrome_headless_shell_dir: std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            max_tabs_per_thread: None,
            max_tabs_total: None,
            idle_timeout_ms: None,
            init_timeout: DEFAULT_INIT_TIMEOUT,
        })
    }

    pub(super) fn discover_with(
        switch: Option<OsString>,
        entry: Option<OsString>,
        node: Option<OsString>,
        run_as_node: Option<OsString>,
        executable_path: Option<OsString>,
        path_var: Option<OsString>,
        current_exe: Option<&Path>,
    ) -> Option<Self> {
        if switch.as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        if entry.is_some() {
            return Self::from_env_vars(
                switch,
                entry,
                node,
                run_as_node,
                executable_path,
                path_var,
            );
        }
        let found_entry = find_candidate_entry(current_exe)?;
        let (program, effective_run_as_node) =
            if let Some(explicit_node) = node.as_deref().filter(|v| !v.is_empty()) {
                (
                    resolve_node_program(Some(explicit_node), path_var.as_deref())?,
                    run_as_node.as_deref() == Some(OsStr::new("1")),
                )
            } else if run_as_node.as_deref() != Some(OsStr::new("0"))
                && is_packaged_app_entry(current_exe, &found_entry)
                && let Some(electron_bin) = resolve_packaged_electron_program(current_exe)
            {
                (electron_bin, true)
            } else if let Some(bundled) = current_exe
                .and_then(Path::parent)
                .and_then(goat2_engine_api::process::bundled_node)
            {
                // A headless install: the Node the server archive ships beside goat2-host.
                (bundled, run_as_node.as_deref() == Some(OsStr::new("1")))
            } else {
                (
                    resolve_node_in_path(path_var.as_deref())?,
                    run_as_node.as_deref() == Some(OsStr::new("1")),
                )
            };
        Some(Self {
            program,
            args: helper_args(found_entry.into_os_string()),
            run_as_node: effective_run_as_node,
            executable_path: executable_path.filter(|v| !v.is_empty()).map(PathBuf::from),
            chrome_headless_shell_dir: std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            max_tabs_per_thread: None,
            max_tabs_total: None,
            idle_timeout_ms: None,
            init_timeout: DEFAULT_INIT_TIMEOUT,
        })
    }

    /// Sets the fallback `<data_dir>/tools/chrome-headless-shell` cache root when not already set.
    pub fn with_default_data_dir(mut self, data_dir: &Path) -> Self {
        // The first root html.preview installs into (goat2_host_kit::chromium::cache_roots), made absolute
        // so the helper resolves a relative override the same way.
        let root = self
            .chrome_headless_shell_dir
            .take()
            .unwrap_or_else(|| goat2_host_kit::chromium::default_cache_root(data_dir));
        self.chrome_headless_shell_dir = Some(goat2_host_kit::chromium::absolute(&root));
        self
    }

    /// The helper a host runs: discovered (bundled or checkout) on a real host, or only from
    /// `GOAT2_BROWSER_HELPER_ENTRY` on a fake-engine test host, with the data directory's cache root.
    pub fn for_host(real_engine: bool, data_dir: &Path) -> Option<Self> {
        let config = if real_engine {
            Self::discover()
        } else {
            Self::from_env()
        };
        config.map(|config| config.with_default_data_dir(data_dir))
    }

    /// The headless fallback a host runs and whether it is the direct CDP backend
    /// ([crate::direct_cdp::headless_backend] of `flag`, the `GOAT2_HEADLESS_CDP_DIRECT` variable).
    /// `None` when the chosen backend is switched off or (Node helper) not found.
    pub fn for_headless_host(
        real_engine: bool,
        data_dir: &Path,
        flag: Option<&OsStr>,
    ) -> Option<(Self, bool)> {
        match crate::direct_cdp::headless_backend(flag, real_engine) {
            crate::direct_cdp::HeadlessBackend::DirectCdp => {
                Self::for_direct_cdp(data_dir).map(|config| (config, true))
            }
            crate::direct_cdp::HeadlessBackend::NodeHelper => {
                Self::for_host(real_engine, data_dir).map(|config| (config, false))
            }
        }
    }

    /// The configuration of the direct CDP backend (the default headless backend of real hosts): the
    /// same explicit executable, cache root and `GOAT2_BROWSER_HELPER=0` switch as the Node helper.
    /// `program` and `args` stay empty: the direct backend starts no helper child, it runs the browser itself.
    pub fn for_direct_cdp(data_dir: &Path) -> Option<Self> {
        if std::env::var_os(ENV_BROWSER_HELPER).as_deref() == Some(OsStr::new("0")) {
            return None;
        }
        let config = Self {
            program: PathBuf::new(),
            args: Vec::new(),
            run_as_node: false,
            executable_path: std::env::var_os(ENV_BROWSER_HELPER_EXECUTABLE)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            chrome_headless_shell_dir: std::env::var_os(ENV_CHROME_HEADLESS_SHELL_DIR)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            max_tabs_per_thread: None,
            max_tabs_total: None,
            idle_timeout_ms: None,
            init_timeout: DEFAULT_INIT_TIMEOUT,
        };
        Some(config.with_default_data_dir(data_dir))
    }

    /// Fast synchronous probe for an installed Chrome/Chromium binary before spawning Node.
    pub fn has_browser_binary(&self) -> bool {
        if let Some(path) = &self.executable_path {
            return path.is_file();
        }
        has_playwright_chromium_in_env()
            || has_system_browser_binary()
            || self
                .chrome_headless_shell_dir
                .as_deref()
                .is_some_and(has_verified_chrome_headless_shell_in_dir)
    }

    /// [Self::has_browser_binary] without the system and Playwright locations: the explicit executable or the
    /// GOAT cache only (tests on machines that have Chrome installed).
    #[cfg(test)]
    pub(super) fn has_explicit_or_cached_browser(&self) -> bool {
        if let Some(path) = &self.executable_path {
            return path.is_file();
        }
        self.chrome_headless_shell_dir
            .as_deref()
            .is_some_and(has_verified_chrome_headless_shell_in_dir)
    }

    pub(super) fn helper_files_present(&self) -> bool {
        let program_ok = if self.program.is_absolute() || self.program.components().count() > 1 {
            self.program.is_file()
        } else {
            resolve_program_in_path(
                self.program.as_os_str(),
                std::env::var_os("PATH").as_deref(),
            )
            .is_some()
        };
        if !program_ok {
            return false;
        }
        // The entry is the first argument that is not a flag (the heap ceiling comes before it).
        if let Some(entry) = self
            .args
            .iter()
            .find(|arg| !arg.to_str().is_some_and(|s| s.starts_with('-')))
            && !Path::new(entry).is_file()
        {
            return false;
        }
        true
    }
}

/// Authoritative or probed readiness of the headless browser helper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserHelperReadiness {
    Ready,
    BrowserNotInstalled,
    HelperUnavailable,
}
