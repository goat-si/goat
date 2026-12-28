//! How the driver is launched: [DriverLaunch] and the choice of the driver executable for a host.

use super::*;

/// Opt-in environment variable enabling isolated background sessions in `cua-driver`.
/// Forwarded as `"1"` only when explicitly opted in via host or extra environment.
pub const DRIVER_ENABLE_ISOLATED_SESSIONS_ENV: &str = "CUA_DRIVER_RS_ENABLE_ISOLATED_SESSIONS";

fn is_truthy_env_flag(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Computes the lowercase hex SHA-256 digest of a capability manifest's UTF-8 bytes.
pub fn capability_manifest_sha256(manifest_text: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(manifest_text.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Atomically replaces `CUA_DRIVER_CAPABILITY_MANIFEST_FILE` inside `state_dir` (0600 sibling
/// temp file + `sync_all` + atomic rename) and returns `(manifest_path, sha256_hex)`.
pub fn write_capability_manifest_atomic(
    state_dir: &Path,
    manifest_text: &str,
) -> std::io::Result<(PathBuf, String)> {
    let path = write_private(state_dir, MANIFEST_FILE, manifest_text)?;
    Ok((path, capability_manifest_sha256(manifest_text)))
}

/// MCP session mode flags (`--compact` and `--read-only`).
/// Never forwarded as CLI flags to external pinned `cua-driver`; enforced in GOAT's native helper
/// (`McpNativeSession`) and across all `CuaDriver` transports (`McpStdio`, `EmbeddedDaemon`,
/// shared helper sessions).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct McpSessionFlags {
    pub compact: bool,
    pub read_only: bool,
}

impl McpSessionFlags {
    pub const fn to_bits(self) -> u8 {
        (if self.compact { 1 } else { 0 }) | (if self.read_only { 2 } else { 0 })
    }

    pub const fn from_bits(bits: u8) -> Self {
        Self {
            compact: (bits & 1) != 0,
            read_only: (bits & 2) != 0,
        }
    }

    /// Strict default-deny read-only tool check shared across all `CuaDriver` call paths.
    pub fn allows_tool(self, tool: &str, args: &serde_json::Value) -> bool {
        if !self.read_only {
            return true;
        }
        if matches!(
            tool,
            "check_permissions"
                | "list_apps"
                | "list_windows"
                | "get_window_state"
                | "zoom"
                | "wait_for_window_settle"
                | "read_structured_text"
                | "list_menubar_shortcuts"
                | "list_notifications"
                | "wait_notification"
        ) {
            return true;
        }
        tool == "menu_bar_extras" && super::is_menu_bar_extras_read_only(args)
    }
}

#[cfg(all(test, unix))]
fn test_versions() -> std::sync::MutexGuard<'static, std::collections::HashMap<PathBuf, String>> {
    static VERSIONS: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, String>>,
    > = std::sync::LazyLock::new(Default::default);
    VERSIONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs the driver of "state_dir" as if "version" were the pinned release, for tests of a later one.
#[cfg(all(test, unix))]
pub(crate) fn expect_driver_version_for_test(state_dir: &Path, version: &str) {
    test_versions().insert(state_dir.to_owned(), version.to_owned());
}

/// Arguments of a driver on this process's stdio. --embedded also keeps the whole tool list: without it (or with
/// --socket alone, trycua/cua#10593) mcp serves three packed tools the host does not speak.
pub(super) const STDIO_ARGS: [&str; 3] = ["mcp", "--direct", "--embedded"];

/// Arguments of a driver daemon at "endpoint". serve speaks the daemon protocol and has no packed surface.
pub(super) fn daemon_args(endpoint: &str) -> [&str; 5] {
    [
        "serve",
        "--embedded",
        "--socket",
        endpoint,
        "--parent-liveness-stdio",
    ]
}

/// Where the driver is and where its private state goes.
#[derive(Debug, Clone)]
pub struct DriverLaunch {
    pub executable: PathBuf,
    /// Private directory (0700): the capability manifest and the driver's home.
    pub state_dir: PathBuf,
    /// Run through this helper (its executable is [DriverLaunch::executable]) instead of the
    /// driver directly.
    pub helper: Option<HelperApp>,
}

impl DriverLaunch {
    /// Full async resolution for a host ([crate::cua::helper::resolve_helper]): GOAT 2's atomic managed
    /// helper install at `<data_dir>/computer-use-helper/GOAT Computer Use.app` or its bundled
    /// helper in `Contents/Helpers/` (zero legacy fallback), backed by the in-memory
    /// stat-fingerprint cache (`DF-102`). Returns the resolved launch (if any) and an optional
    /// diagnostic note.
    pub async fn resolve_for_host(
        data_dir: &Path,
        state_dir: impl Into<PathBuf>,
        busy: bool,
    ) -> (Option<Self>, Option<String>) {
        let state_dir = state_dir.into();
        let host_exe = std::env::current_exe().ok();
        let helper_env = std::env::var_os(HELPER_ENV);
        let driver_env = std::env::var_os(DRIVER_ENV);
        let cached = crate::cua::helper::resolve_launch_cached(
            data_dir,
            host_exe.as_deref(),
            helper_env.as_deref(),
            driver_env.as_deref(),
            busy,
        )
        .await;
        if let Some(helper) = cached.helper.helper {
            return (
                Some(Self::through(helper, state_dir)),
                cached.helper.diagnostic_reason,
            );
        }
        let launch = cached.direct_driver.map(|executable| Self {
            executable,
            state_dir,
            helper: None,
        });
        (launch, cached.helper.diagnostic_reason)
    }

    /// The driver this host uses: the one shipped beside goat2-host when there is one; a host in
    /// an app bundle never runs a driver an inherited environment names; any other host may use
    /// [DRIVER_ENV] ([choose_executable]). None when computer use has no driver here.
    pub fn for_host(state_dir: impl Into<PathBuf>) -> Option<Self> {
        let host_exe = std::env::current_exe().ok();
        Self::plan(
            host_exe.as_deref(),
            std::env::var_os(HELPER_ENV),
            std::env::var_os(DRIVER_ENV),
            state_dir.into(),
        )
    }

    /// [DriverLaunch::for_host]'s rule for a host at `host_exe`: its helper; else, for a
    /// packaged host, nothing (the grants belong to the helper, never to the app: a packaged build
    /// runs computer use only through its helper), so it answers `driver_unavailable` and never
    /// runs a bare or inherited driver; else an unpackaged host's driver ([choose_executable]).
    pub(super) fn plan(
        host_exe: Option<&Path>,
        helper_env: Option<std::ffi::OsString>,
        driver_env: Option<std::ffi::OsString>,
        state_dir: PathBuf,
    ) -> Option<Self> {
        if let Some(helper) = find_helper(host_exe, helper_env) {
            return Some(Self::through(helper, state_dir));
        }
        if host_exe.and_then(enclosing_bundle).is_some() {
            return None;
        }
        Some(Self {
            executable: choose_executable(host_exe, driver_env)?,
            state_dir,
            helper: None,
        })
    }

    /// Through `helper`, which runs the driver as its child.
    pub fn through(helper: HelperApp, state_dir: impl Into<PathBuf>) -> Self {
        Self {
            executable: helper.executable.clone(),
            state_dir: state_dir.into(),
            helper: Some(helper),
        }
    }

    /// The driver named by [DRIVER_ENV]; None when computer use is not configured.
    pub fn from_env(state_dir: impl Into<PathBuf>) -> Option<Self> {
        let executable = std::env::var_os(DRIVER_ENV).filter(|v| !v.is_empty())?;
        Some(Self {
            executable: executable.into(),
            state_dir: state_dir.into(),
            helper: None,
        })
    }

    /// The helper named by [HELPER_ENV] (the live tests); None when unset or not a GOAT 2 helper.
    pub fn from_helper_env(state_dir: impl Into<PathBuf>) -> Option<Self> {
        let app = std::env::var_os(HELPER_ENV).filter(|v| !v.is_empty())?;
        Some(Self::through(HelperApp::at(Path::new(&app))?, state_dir))
    }

    /// The one driver version this launch may run: the pinned release.
    pub(crate) fn expected_version(&self) -> String {
        #[cfg(all(test, unix))]
        if let Some(version) = test_versions().get(&self.state_dir) {
            return version.clone();
        }
        pin::DRIVER_VERSION.to_owned()
    }

    /// The capability manifest for "applications" that the driver of this launch is started with.
    pub fn capability_manifest(
        &self,
        applications: &[manifest::AdmittedApp],
        read_only: bool,
    ) -> String {
        let tools = manifest::ToolSet::of_version(&self.expected_version());
        manifest::capability_manifest(applications, Some(&tools.startup_tools(read_only)))
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.state_dir.join(MANIFEST_FILE)
    }

    /// Atomically writes `manifest_text` to [Self::manifest_path] and returns `(path, sha256_hex)`.
    pub fn write_capability_manifest(
        &self,
        manifest_text: &str,
    ) -> std::io::Result<(PathBuf, String)> {
        write_capability_manifest_atomic(&self.state_dir, manifest_text)
    }

    /// Recommended transport for this launch: macOS `.app` helpers run over `McpStdio` with their
    /// fd-3 overlay channel; direct launches (Windows, Linux, unpackaged macOS) use `EmbeddedDaemon`.
    pub fn default_transport(&self) -> DriverTransport {
        if self.helper.is_some() {
            DriverTransport::McpStdio
        } else {
            DriverTransport::EmbeddedDaemon
        }
    }

    /// The exact environment the driver gets, from `host_env`.
    pub fn environment(
        &self,
        host_env: impl IntoIterator<Item = (String, String)>,
    ) -> Vec<(String, String)> {
        self.environment_with_extra(host_env, &[])
    }

    /// The exact environment the driver gets, from `host_env`, plus allowlisted display-mask
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`,
    /// `CUA_DRIVER_SECRET_FILL_HOST_KEY`) and opt-in `CUA_DRIVER_RS_ENABLE_ISOLATED_SESSIONS=1`.
    pub fn environment_with_extra(
        &self,
        host_env: impl IntoIterator<Item = (String, String)>,
        extra_env: &[(String, String)],
    ) -> Vec<(String, String)> {
        let mut isolated_sessions_opt_in = false;
        let mut env: Vec<(String, String)> = Vec::new();
        for (name, value) in host_env {
            if name.eq_ignore_ascii_case(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV) {
                isolated_sessions_opt_in = is_truthy_env_flag(&value);
                continue;
            }
            if PASSED_ENV.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
                env.push((name, value));
            }
        }
        let path = |p: PathBuf| p.to_string_lossy().into_owned();
        for (name, value) in [
            ("CUA_DRIVER_RS_HOME", path(self.state_dir.join("home"))),
            ("CUA_DRIVER_RS_TELEMETRY_ENABLED", "false".into()),
            ("CUA_TELEMETRY_ENABLED", "false".into()),
            ("CUA_DRIVER_RS_UPDATE_CHECK", "false".into()),
            ("CUA_DRIVER_PERMISSION_MODE", "standard".into()),
            ("CUA_DRIVER_DISABLE_UNRESTRICTED", "1".into()),
            (
                "CUA_DRIVER_CAPABILITY_MANIFEST_FILE",
                path(self.manifest_path()),
            ),
            ("CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED", "1".into()),
        ] {
            env.push((name.into(), value));
        }
        for (name, value) in extra_env {
            if name.eq_ignore_ascii_case(DRIVER_ENABLE_ISOLATED_SESSIONS_ENV) {
                isolated_sessions_opt_in = is_truthy_env_flag(value);
                continue;
            }
            if matches!(
                name.as_str(),
                crate::cua::private_mode::DRIVER_ALLOWED_PIDS_ENV
                    | crate::cua::private_mode::DRIVER_EXCLUDED_BUNDLES_ENV
                    | crate::cua::private_mode::DRIVER_SECRET_FILL_HOST_KEY_ENV
            ) {
                env.push((name.clone(), value.clone()));
            }
        }
        if isolated_sessions_opt_in {
            env.push((DRIVER_ENABLE_ISOLATED_SESSIONS_ENV.into(), "1".into()));
        }
        env
    }
}

/// True when `host_exe` resides inside a packaged GOAT 2 install on any supported OS (`WL-103` /
/// `WL-205`):
/// - macOS `.app` bundle (`<X>.app/Contents/...`),
/// - Windows or Linux packaged Electron app (`.../resources/bin/<exe>`, case-insensitive),
/// - Linux ephemeral AppImage mount (`/tmp/.mount_*` or `/var/tmp/.mount_*`),
/// - Packaged server core archive (`runtime-manifest.json` regular file beside `host_exe`).
pub fn is_packaged_executable(host_exe: &Path) -> bool {
    if crate::cua::provision::is_packaged_host(host_exe)
        || crate::cua::provision::is_ephemeral_appimage_mount(host_exe)
    {
        return true;
    }
    let Some(parent) = host_exe.parent() else {
        return false;
    };
    parent
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
        && parent
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("resources"))
}

/// [DriverLaunch::for_host]'s rule: a bundled driver that is a regular file wins; a host inside a
/// packaged install (macOS `.app/Contents/`, Windows/Linux `resources/bin/`, Linux AppImage mount,
/// or packaged server archive with `runtime-manifest.json`) runs its bundled driver or none, never
/// one an inherited [DRIVER_ENV] names (a broken package answers `driver_unavailable`); any other
/// host may use a non-empty [DRIVER_ENV] (cargo runs, the live tests). An unknown host path counts
/// as packaged.
pub(crate) fn choose_executable(
    host_exe: Option<&std::path::Path>,
    env: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let host_exe = host_exe?;
    let beside = host_exe.parent()?.join(BUNDLED_DRIVER);
    if std::fs::symlink_metadata(&beside).is_ok_and(|meta| meta.file_type().is_file()) {
        return Some(beside);
    }
    if is_packaged_executable(host_exe) {
        return None;
    }
    env.filter(|v| !v.is_empty()).map(PathBuf::from)
}
