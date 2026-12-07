//! One running cua-driver: spawn, typed calls, shutdown.
//!
//! The driver is started as `cua-driver mcp --direct --embedded` with a cleared environment:
//! only the names goat-cu's own embedded host passes through (cua-driver-sdk embedded.rs
//! `allowed_environment_name`) plus GOAT's fixed settings, so no GOAT credential, provider key
//! or user policy file reaches it. Embedded mode ties its lifetime to this process (kqueue on
//! macOS, parent-death signal on Linux) and its TCC identity to the app the host runs in.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use cua_driver_contract::{ToolInput, ToolOutput};
use goat2_engine_api::spawn_guard::spawn_locked;
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::transport::TokioChildProcess;
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use tokio::io::AsyncBufReadExt;

use super::cursor_sync::{FrameOutcome, HOST_CURSOR_SESSION, HostCursorFrame};
use super::{manifest, pin};

/// Environment variable naming the driver executable, for a host that ships none beside itself
/// (cargo runs, the live tests). A packaged app's bundled driver always wins ([DriverLaunch::for_host]).
pub const DRIVER_ENV: &str = "GOAT2_CUA_DRIVER";

/// The bundled driver's file name beside goat2-host (the Dev app: Contents/Resources/bin, where
/// scripts/build-dev-app.sh puts the release asset scripts/fetch-cua-driver.sh verified).
pub const BUNDLED_DRIVER: &str = if cfg!(windows) {
    "cua-driver.exe"
} else {
    "cua-driver"
};

/// How long one call may take before GOAT stops waiting. The driver may still have acted, so a
/// timeout is reported as unverifiable, never as "nothing happened".
pub const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// The capability manifest's file name in [DriverLaunch::state_dir].
const MANIFEST_FILE: &str = "capability-manifest.yaml";

/// Names passed through from the host environment: goat-cu's embedded allow list
/// (cua-driver-sdk/src/embedded.rs `allowed_environment_name`, unchanged from 4691caa3 to the
/// pinned 47b4f00f) minus the CUA_*
/// settings GOAT sets itself.
const PASSED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "TMP",
    "TEMP",
    "LANG",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "COMSPEC",
    "PATHEXT",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "CUA_DRIVER_RS_ENABLE_WAYLAND",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "NO_AT_BRIDGE",
    "XAUTHORITY",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "KDE_FULL_SESSION",
    "GNOME_SHELL_SESSION_MODE",
    "AT_SPI_BUS_ADDRESS",
    "NIRI_SOCKET",
    "QT_ACCESSIBILITY",
    "GTK_MODULES",
];

/// Allowlisted Linux display/session/a11y variables hydrated from `systemctl --user
/// show-environment` when running under SSH or a `systemd --user` service without `DISPLAY` or
/// `WAYLAND_DISPLAY`. Never includes credentials or arbitrary environment variables.
#[cfg(any(target_os = "linux", test))]
const LINUX_SYSTEMD_HYDRATED_ENV: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "CUA_DRIVER_RS_ENABLE_WAYLAND",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_DATA_DIRS",
    "SWAYSOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "NIRI_SOCKET",
    "KDE_FULL_SESSION",
    "GNOME_SHELL_SESSION_MODE",
    "AT_SPI_BUS_ADDRESS",
    "QT_ACCESSIBILITY",
    "GTK_MODULES",
];

/// Parses `KEY=VALUE` lines from `systemctl --user show-environment` and fills ONLY missing
/// allowlisted display/session/a11y keys into `env` when both `WAYLAND_DISPLAY` and `DISPLAY` are
/// absent. Existing keys in `env` are never overwritten.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn merge_linux_systemd_display_env(
    env: &mut Vec<(String, String)>,
    systemd_output: &str,
) {
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    for line in systemd_output.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if value.is_empty() || !LINUX_SYSTEMD_HYDRATED_ENV.contains(&key) {
            continue;
        }
        if env
            .iter()
            .any(|(existing, val)| existing == key && !val.is_empty())
        {
            continue;
        }
        env.retain(|(existing, _)| existing != key);
        env.push((key.to_owned(), value.to_owned()));
    }
}

/// Returns whether `CUA_DRIVER_RS_ENABLE_WAYLAND=1` should be injected for a Linux session
/// (`WL-204`): pure Wayland (`WAYLAND_DISPLAY` set, `DISPLAY` unset), not already set explicitly,
/// and not running GNOME Shell 50+ (where `winrects@cua` is unsupported for session safety).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn should_inject_wayland_opt_in(
    env: &[(String, String)],
    gnome_shell_major: Option<u32>,
) -> bool {
    let lookup = |name: &str| {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    };
    if lookup("CUA_DRIVER_RS_ENABLE_WAYLAND").is_some() {
        return false;
    }
    let has_wayland = lookup("WAYLAND_DISPLAY").is_some();
    let has_x11 = lookup("DISPLAY").is_some();
    if !has_wayland || has_x11 {
        return false;
    }
    let is_gnome = lookup("XDG_CURRENT_DESKTOP")
        .or_else(|| lookup("XDG_SESSION_DESKTOP"))
        .or_else(|| lookup("DESKTOP_SESSION"))
        .is_some_and(|d| d.to_ascii_lowercase().contains("gnome"));
    if is_gnome && gnome_shell_major.is_some_and(|major| major >= 50) {
        return false;
    }
    true
}

/// Conditionally injects `CUA_DRIVER_RS_ENABLE_WAYLAND=1` on pure Wayland sessions (`WL-204`).
#[cfg(any(target_os = "linux", test))]
pub(crate) fn apply_linux_wayland_env(
    env: &mut Vec<(String, String)>,
    gnome_shell_major: Option<u32>,
) {
    if should_inject_wayland_opt_in(env, gnome_shell_major) {
        env.push(("CUA_DRIVER_RS_ENABLE_WAYLAND".into(), "1".into()));
    }
}

/// Blocking bounded (<= 500 ms) `systemctl --user show-environment` hydration shared with
/// `permissions::probe_linux_preflight` so preflight checks and driver launches agree (`WL-209`).
#[cfg(target_os = "linux")]
pub(crate) fn hydrate_linux_display_env_sync(env: &mut Vec<(String, String)>) {
    use std::io::Read;
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    let mut cmd = std::process::Command::new("systemctl");
    cmd.args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(mut child) = spawn_locked(|| cmd.spawn()) else {
        return;
    };
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return;
                }
                let mut buf = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(64 * 1024).read_to_end(&mut buf);
                }
                let text = String::from_utf8_lossy(&buf);
                merge_linux_systemd_display_env(env, &text);
                return;
            }
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(15));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
        }
    }
}

/// Bounded (<= 500 ms), read-only `systemctl --user show-environment` probe used on Linux when
/// `WAYLAND_DISPLAY` and `DISPLAY` are both unset (e.g. SSH or `systemd --user` service shells).
#[cfg(target_os = "linux")]
async fn hydrate_linux_display_env_if_needed(env: &mut Vec<(String, String)>) {
    let has_display = env
        .iter()
        .any(|(k, v)| (k == "WAYLAND_DISPLAY" || k == "DISPLAY") && !v.trim().is_empty());
    if has_display {
        return;
    }
    let mut cmd = tokio::process::Command::new("systemctl");
    cmd.args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(child) = spawn_locked(|| cmd.spawn()) else {
        return;
    };
    let Ok(Ok(output)) =
        tokio::time::timeout(Duration::from_millis(500), child.wait_with_output()).await
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    merge_linux_systemd_display_env(env, &text);
}

/// Environment variable naming a computer use helper app (`.app`), for a host outside an app
/// bundle (cargo runs, the live tests). A packaged host uses only the helper in its own bundle.
pub const HELPER_ENV: &str = "GOAT2_CUA_HELPER";

/// CLI flag carrying the overlay/safety Unix socket descriptor to a GOAT 2 computer use helper.
/// On macOS the host launches helpers via direct `posix_spawn` (`POSIX_SPAWN_CLOEXEC_DEFAULT` +
/// `posix_spawn_file_actions_adddup2` onto fd 3) so no `pre_exec` fork+exec runs and no descriptor
/// ever has `FD_CLOEXEC` cleared in the parent process. Passing `--overlay-fd 3` exercises the
/// helper's explicit-fd path while preserving fd-3 safety-channel compatibility with older
/// installed GOAT 2 generations (during busy/deferred/rejected updates or grant-loss rollback).
pub const OVERLAY_FD_ARG: &str = "--overlay-fd";

/// Overlay/safety Unix socket descriptor placed atomically in the helper child via
/// `posix_spawn_file_actions_adddup2` on macOS (and child-only `pre_exec` on non-macOS Unix tests).
#[cfg(unix)]
const OVERLAY_CHILD_FD: libc::c_int = 3;

/// Bundle ids of the GOAT 2 computer use helpers (`GOAT Computer Use.app`, built by
/// `scripts/build-computer-use-helper.sh`). Their grants are the ones computer use counts.
pub const HELPER_BUNDLE_IDS: &[&str] = &[
    "si.goat.goat2.dev.computer-use",
    "si.goat.goat2.nightly.computer-use",
    "si.goat.goat2.computer-use",
];

/// Wire transport used to speak to a running `cua-driver` process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverTransport {
    /// JSON-RPC MCP over child stdio (used by the macOS `.app` helper and legacy direct MCP tests).
    McpStdio,
    /// Embedded daemon mode (`cua-driver serve --embedded --socket <endpoint> --parent-liveness-stdio`)
    /// using newline-delimited `DaemonRequest`/`DaemonResponse` frames over a private Unix socket
    /// or Windows Named Pipe while holding stdin open for parent-liveness teardown.
    EmbeddedDaemon,
}

/// Turn-end lifecycle reason forwarded to `cua-driver`'s `turn_ended` daemon RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEndReason {
    Stop,
    Interrupt,
    SubagentStop,
}

impl From<crate::screen::app_port::TurnEndReason> for TurnEndReason {
    fn from(reason: crate::screen::app_port::TurnEndReason) -> Self {
        match reason {
            crate::screen::app_port::TurnEndReason::Stop => Self::Stop,
            crate::screen::app_port::TurnEndReason::Interrupt => Self::Interrupt,
            crate::screen::app_port::TurnEndReason::SubagentStop => Self::SubagentStop,
        }
    }
}

/// Ordered startup phases of a computer-use driver launch for exact timeout diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum DriverStartupPhase {
    Resolve = 0,
    Spawn = 1,
    EndpointReady = 2,
    Metadata = 3,
    SessionInit = 4,
}

impl DriverStartupPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resolve => "resolve",
            Self::Spawn => "spawn",
            Self::EndpointReady => "endpoint_ready",
            Self::Metadata => "metadata",
            Self::SessionInit => "session_init",
        }
    }

    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Resolve,
            1 => Self::Spawn,
            2 => Self::EndpointReady,
            3 => Self::Metadata,
            _ => Self::SessionInit,
        }
    }
}

/// Atomic tracker updated across startup stages so cancellation/timeout reports the exact phase.
#[derive(Debug)]
pub struct StartupPhaseTracker(std::sync::atomic::AtomicU8);

impl StartupPhaseTracker {
    pub fn new(initial: DriverStartupPhase) -> Self {
        Self(std::sync::atomic::AtomicU8::new(initial as u8))
    }

    pub fn set(&self, phase: DriverStartupPhase) {
        self.0
            .store(phase as u8, std::sync::atomic::Ordering::Release);
    }

    pub fn get(&self) -> DriverStartupPhase {
        DriverStartupPhase::from_u8(self.0.load(std::sync::atomic::Ordering::Acquire))
    }
}

/// Deterministic cleanup summary returned by the embedded daemon's `turn_ended` RPC.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnEndedOutcome {
    pub session_id: String,
    pub turn_id: String,
    pub reason: TurnEndReason,
    pub idempotent_replay: bool,
    pub released_held_inputs: usize,
    pub released_leases: usize,
    pub cursor_parked: bool,
    pub handles_closed: bool,
}

/// The helper app that holds computer use's TCC grants and runs the driver as its own child:
/// the host starts its executable in `--mcp` mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperApp {
    pub app: PathBuf,
    pub executable: PathBuf,
    pub bundle_id: String,
    pub source: super::helper::HelperSource,
}

impl HelperApp {
    /// The helper app at `app`, accepted only when its code signature passes GOAT's Team-ID pin
    /// policy ([super::permissions::verify_goat_bundle] under
    /// [super::permissions::BundleTrustMode::AllowAdHocDevOnly]: release/nightly helpers ALWAYS
    /// require Developer ID `U9ATA49N28` + strict deep `-R=`; dev helpers signed with a Team ID
    /// must be `U9ATA49N28`; ad-hoc is allowed only for `.dev` helpers) and its bundle id is in
    /// [HELPER_BUNDLE_IDS].
    pub fn at(app: &Path) -> Option<Self> {
        Self::at_with_mode(app, super::permissions::BundleTrustMode::AllowAdHocDevOnly)
    }

    /// Like [HelperApp::at], under an explicit [super::permissions::BundleTrustMode]. When the
    /// enclosing app is Developer ID signed (even `.dev`), callers pass
    /// [super::permissions::BundleTrustMode::StrictTeamPin] so ad-hoc helpers are refused.
    #[cfg(target_os = "macos")]
    pub fn at_with_mode(app: &Path, mode: super::permissions::BundleTrustMode) -> Option<Self> {
        Self::at_with_mode_and_sig(app, mode).map(|(helper, _, _)| helper)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn at_with_mode_and_sig(
        app: &Path,
        mode: super::permissions::BundleTrustMode,
    ) -> Option<(Self, super::permissions::CodeSignatureInfo, Option<String>)> {
        let info = super::permissions::read_code_signature(app)?;
        if !HELPER_BUNDLE_IDS.contains(&info.bundle_id.as_str()) {
            return None;
        }
        let requirement = super::permissions::required_goat_requirement(&info, None, mode).ok()?;
        if !super::permissions::verify_bundle_signature_strict_deep(app, requirement.as_deref()) {
            return None;
        }
        let name = super::permissions::bundle_executable(app)?;
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return None;
        }
        let executable = app.join("Contents").join("MacOS").join(&name);
        let is_regular =
            std::fs::symlink_metadata(&executable).is_ok_and(|meta| meta.file_type().is_file());
        is_regular.then(|| {
            let helper = Self {
                app: app.to_path_buf(),
                executable,
                bundle_id: info.bundle_id.clone(),
                source: super::helper::HelperSource::Bundled,
            };
            (helper, info, requirement)
        })
    }

    #[cfg(not(target_os = "macos"))]
    pub fn at_with_mode(_app: &Path, _mode: super::permissions::BundleTrustMode) -> Option<Self> {
        None
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn at_with_mode_and_sig(
        _app: &Path,
        _mode: super::permissions::BundleTrustMode,
    ) -> Option<(Self, super::permissions::CodeSignatureInfo, Option<String>)> {
        None
    }

    /// The person-facing name of the app the grants belong to.
    pub fn display_name(&self) -> &'static str {
        helper_display_name(&self.bundle_id)
    }
}

/// The person-facing name of a GOAT 2 computer use helper by its bundle id.
pub fn helper_display_name(bundle_id: &str) -> &'static str {
    match bundle_id {
        "si.goat.goat2.dev.computer-use" => "GOAT 2 Computer Use (Dev)",
        "si.goat.goat2.nightly.computer-use" => "GOAT 2 Computer Use (Nightly)",
        _ if bundle_id.ends_with(".dev.computer-use") => "GOAT 2 Computer Use (Dev)",
        _ => "GOAT 2 Computer Use",
    }
}

/// Bundled helper plus already-verified signature metadata so `install_managed_helper` avoids
/// duplicate `codesign` subprocesses (`DF-102`).
#[derive(Debug, Clone)]
pub(crate) struct VerifiedBundledHelper {
    pub helper: HelperApp,
    pub app_sig: Option<super::permissions::CodeSignatureInfo>,
    pub source_sig: super::permissions::CodeSignatureInfo,
    pub verified_requirement: Option<String>,
}

/// Finds a verified GOAT 2 helper bundle inside `<app>/Contents/Helpers/`, returning the host app
/// and helper signature info read during discovery so callers do not re-run `codesign` (`DF-102`).
pub(crate) fn find_bundled_helper_with_sigs(app: &Path) -> Option<VerifiedBundledHelper> {
    #[cfg(target_os = "macos")]
    let app_sig = super::permissions::read_code_signature(app);
    #[cfg(not(target_os = "macos"))]
    let app_sig: Option<super::permissions::CodeSignatureInfo> = None;

    let mode = super::permissions::mode_for_enclosing_app(app_sig.as_ref());
    let helpers = app.join("Contents").join("Helpers");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&helpers)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "app"))
        .collect();
    found.sort();
    found.iter().find_map(|p| {
        let (helper, source_sig, verified_requirement) = HelperApp::at_with_mode_and_sig(p, mode)?;
        Some(VerifiedBundledHelper {
            helper,
            app_sig: app_sig.clone(),
            source_sig,
            verified_requirement,
        })
    })
}

/// Finds a verified GOAT 2 helper bundle inside `<app>/Contents/Helpers/`.
pub fn find_bundled_helper(app: &Path) -> Option<HelperApp> {
    find_bundled_helper_with_sigs(app).map(|v| v.helper)
}

/// The helper a host uses: in a packaged host, the GOAT 2 helper in its own app's
/// `Contents/Helpers` (ad-hoc and dev helpers run in place); elsewhere the one [HELPER_ENV]
/// names. None when there is none (the host then runs its bundled driver directly).
fn find_helper(host_exe: Option<&Path>, env: Option<std::ffi::OsString>) -> Option<HelperApp> {
    let host_exe = host_exe?;
    match enclosing_bundle(host_exe) {
        Some(app) => find_bundled_helper(&app),
        None => env
            .filter(|v| !v.is_empty())
            .and_then(|p| HelperApp::at(Path::new(&p))),
    }
}

/// The `.app` a path lies in (`<X>.app/Contents/...`), outermost first.
pub fn enclosing_bundle(path: &Path) -> Option<PathBuf> {
    let mut built = PathBuf::new();
    let parts: Vec<_> = path.components().collect();
    for (i, part) in parts.iter().enumerate() {
        built.push(part);
        if let std::path::Component::Normal(name) = part
            && Path::new(name).extension().is_some_and(|e| e == "app")
            && matches!(parts.get(i + 1), Some(std::path::Component::Normal(n)) if *n == "Contents")
        {
            return Some(built);
        }
    }
    None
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
    /// Full async resolution for a host ([super::helper::resolve_helper]): GOAT 2's atomic managed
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
        let cached = super::helper::resolve_launch_cached(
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
    fn plan(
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

    pub fn manifest_path(&self) -> PathBuf {
        self.state_dir.join(MANIFEST_FILE)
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
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`).
    pub fn environment_with_extra(
        &self,
        host_env: impl IntoIterator<Item = (String, String)>,
        extra_env: &[(String, String)],
    ) -> Vec<(String, String)> {
        let mut env: Vec<(String, String)> = host_env
            .into_iter()
            .filter(|(name, _)| PASSED_ENV.iter().any(|p| p.eq_ignore_ascii_case(name)))
            .collect();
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
            if matches!(
                name.as_str(),
                super::private_mode::DRIVER_ALLOWED_PIDS_ENV
                    | super::private_mode::DRIVER_EXCLUDED_BUNDLES_ENV
            ) {
                env.push((name.clone(), value.clone()));
            }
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
    if super::provision::is_packaged_host(host_exe)
        || super::provision::is_ephemeral_appimage_mount(host_exe)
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

#[derive(Debug, thiserror::Error)]
pub enum CuaError {
    #[error("computer use driver could not start: {0}")]
    Start(String),
    #[error(
        "computer use driver reports version {got}, GOAT pins {}",
        pin::DRIVER_VERSION
    )]
    Version { got: String },
    #[error("{tool} is not allowed by GOAT's capability manifest; nothing was sent")]
    NotAllowed { tool: String },
    #[error("{tool} request is invalid: {reason}; nothing was sent")]
    Invalid { tool: String, reason: String },
    /// The driver answered with `isError`: a refusal or a failure it reported.
    #[error("{tool}: {message}")]
    Tool {
        tool: String,
        code: Option<String>,
        message: String,
        /// The refusal or failure record as the driver sent it.
        structured: Option<Box<Value>>,
    },
    /// The call left GOAT but no usable answer came back: it may have acted.
    #[error("{tool}: no answer from the driver ({reason}); the action may have happened")]
    Unverifiable { tool: String, reason: String },
    #[error("{tool} answer does not match the pinned contract: {reason}")]
    Protocol { tool: String, reason: String },
}

/// An image content item of a driver answer (window screenshots, zoom), as sent: the caller
/// gets the picture itself, never only a count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolImage {
    pub mime_type: String,
    pub data_base64: String,
}

/// A driver answer that was not an error.
#[derive(Debug, Clone)]
pub struct ToolReply {
    pub tool: String,
    pub structured: Option<Value>,
    /// The text content items joined by newlines.
    pub text: String,
    /// Image content items in answer order.
    pub images: Vec<ToolImage>,
}

impl ToolReply {
    /// The structured result as the contract's output record (cua-driver-sdk typed_success).
    pub fn typed<O: ToolOutput>(self) -> Result<O, CuaError> {
        let tool = self.tool;
        let structured = self.structured.ok_or_else(|| CuaError::Protocol {
            tool: tool.clone(),
            reason: "no structuredContent".into(),
        })?;
        let output: O = serde_json::from_value(structured).map_err(|e| CuaError::Protocol {
            tool: tool.clone(),
            reason: e.to_string(),
        })?;
        output
            .validate()
            .map_err(|reason| CuaError::Protocol { tool, reason })?;
        Ok(output)
    }
}

/// The helper service's hello (written to stderr before the driver starts, while stdout belongs
/// to MCP): the pid of the process that holds the grants, its bundle id and the features it
/// advertises (GOAT 2 requires [super::helper::GOAT2_HELPER_FEATURES]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelperHello {
    pub pid: u32,
    pub bundle_id: String,
    pub features: Vec<String>,
}

impl HelperHello {
    fn parse(line: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(line).ok()?;
        if value.get("type").and_then(Value::as_str) != Some("hello") {
            return None;
        }
        if value.get("protocol").and_then(Value::as_u64)
            != Some(super::helper::HELPER_PROTOCOL_VERSION)
        {
            return None;
        }
        Some(Self {
            pid: u32::try_from(value.get("pid")?.as_u64()?).ok()?,
            bundle_id: value.get("bundleId")?.as_str()?.to_owned(),
            features: super::helper::hello_features(&value),
        })
    }
}

/// How long the host waits for a helper's hello after MCP is up (it is written before the
/// driver starts, so it is normally already there).
const HELLO_WAIT: Duration = Duration::from_secs(2);

/// Count of currently running drivers launched through a helper app. Used to tell the managed
/// helper installer whether a helper is busy so it never swaps binaries under an active session.
static ACTIVE_HELPERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// True while at least one driver launched through a computer use helper is active in this host.
pub fn is_helper_busy() -> bool {
    ACTIVE_HELPERS.load(std::sync::atomic::Ordering::SeqCst) > 0
}

struct ActiveHelperGuard {
    _peer_lock: Option<super::helper::HelperPeerLockGuard>,
}

impl ActiveHelperGuard {
    fn acquire(helper: Option<&HelperApp>) -> Self {
        ACTIVE_HELPERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let peer_lock = helper.and_then(|h| {
            if h.source == super::helper::HelperSource::Installed {
                h.app.parent().and_then(|root| {
                    super::helper::acquire_helper_peer_lock(root, None, Some("goat2-host")).ok()
                })
            } else {
                None
            }
        });
        Self {
            _peer_lock: peer_lock,
        }
    }
}

impl Drop for ActiveHelperGuard {
    fn drop(&mut self) {
        ACTIVE_HELPERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// EventSourceUserData tag (`"GOATCUA1"` ASCII big-endian) stamped on synthetic CGEvents by
/// `cua-driver` so the host/helper can discard driver-generated events defense-in-depth.
pub const DRIVER_EVENT_USER_DATA_TAG: i64 = 0x474F_4154_4355_4131;

/// Callback invoked immediately when the helper's overlay/safety channel emits `{"personStop": ...}`.
pub type EmergencyStopCallback = std::sync::Arc<dyn Fn(String) + Send + Sync>;

/// Callback invoked when the helper's overlay/safety channel emits `{"humanInput": ...}`.
pub type HumanInputCallback =
    std::sync::Arc<dyn Fn(i64, Option<super::input_log::InputKind>) + Send + Sync>;

/// Callbacks wired to the helper's overlay/safety channel (`--overlay-fd` on GOAT 2 helpers).
#[derive(Default, Clone)]
pub struct DriverCallbacks {
    pub on_emergency_stop: Option<EmergencyStopCallback>,
    pub on_human_input: Option<HumanInputCallback>,
}

/// Overlay command acknowledgement sent back over the helper's overlay/safety channel
/// (`{"ack": <seq>, "ok"?: <bool>, "reason"?: <str>}`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayAck {
    pub ok: bool,
    pub reason: Option<String>,
}

/// Result of sending an overlay command and waiting for its matching `ack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayHideOutcome {
    NoChannel,
    Confirmed,
    Unconfirmed(Option<String>),
    TimedOut,
    ChannelClosed,
}

type PendingOverlayAcks = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<u64, tokio::sync::oneshot::Sender<OverlayAck>>>,
>;

/// Handle returned by [CuaDriver::enqueue_overlay_wait] after synchronously pushing a command onto
/// fd 3 so callers can await its acknowledgement outside any mutex.
pub struct PendingOverlayWait {
    acks: PendingOverlayAcks,
    seq: u64,
    rx: Option<tokio::sync::oneshot::Receiver<OverlayAck>>,
    immediate: Option<OverlayHideOutcome>,
}

impl PendingOverlayWait {
    pub async fn wait(mut self, timeout: Duration) -> OverlayHideOutcome {
        if let Some(outcome) = self.immediate.take() {
            self.seq = 0;
            return outcome;
        }
        let Some(rx) = self.rx.take() else {
            self.seq = 0;
            return OverlayHideOutcome::NoChannel;
        };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(OverlayAck { ok: true, .. })) => {
                self.seq = 0;
                OverlayHideOutcome::Confirmed
            }
            Ok(Ok(OverlayAck { ok: false, reason })) => {
                self.seq = 0;
                OverlayHideOutcome::Unconfirmed(reason)
            }
            Ok(Err(_)) => {
                self.seq = 0;
                OverlayHideOutcome::ChannelClosed
            }
            Err(_) => {
                // Drop removes `self.seq` from `self.acks` both on timeout and if `wait()` is
                // cancelled mid-await.
                OverlayHideOutcome::TimedOut
            }
        }
    }
}

impl Drop for PendingOverlayWait {
    fn drop(&mut self) {
        if self.seq > 0 {
            self.acks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.seq);
        }
    }
}

/// Grace window between graceful shutdown (`SIGTERM` on Unix; `shutdown` RPC + stdin liveness EOF
/// on Windows) and forceful process-tree termination (`SIGKILL` / `TerminateJobObject`).
const SIGTERM_GRACE: Duration = Duration::from_millis(200);
/// Maximum time `CuaDriver::shutdown` waits for `rmcp`'s `client.cancel().await` on `McpStdio`
/// before escalating to process-group termination (prevents a hung `spawn_blocking` worker inside
/// `cua-driver` from stalling stdin EOF cleanup past `shutdown_driver_cancel_safe`'s budget).
const MCP_CANCEL_GRACE: Duration = Duration::from_millis(500);

const SIGTERM_POLL: Duration = Duration::from_millis(10);

/// Maximum time to wait for a newly spawned embedded daemon to pass its `metadata` handshake.
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
thread_local! {
    /// Test-only: a longer handshake limit for the calling test's thread (`#[tokio::test]` runs
    /// the driver start on that thread), so a slow fake driver under load is not cut off by it.
    static DAEMON_START_TIMEOUT_OVERRIDE: std::cell::Cell<Option<Duration>> =
        const { std::cell::Cell::new(None) };
}

/// Test-only: overrides [DAEMON_START_TIMEOUT] for driver starts on the current thread until the
/// returned guard drops (also on panic), which restores the previous value.
#[cfg(test)]
#[must_use = "the override ends when the guard drops"]
pub(crate) fn override_daemon_start_timeout_for_current_thread(
    timeout: Duration,
) -> DaemonStartTimeoutGuard {
    let previous = DAEMON_START_TIMEOUT_OVERRIDE.with(|cell| cell.replace(Some(timeout)));
    DaemonStartTimeoutGuard { previous }
}

#[cfg(test)]
pub(crate) struct DaemonStartTimeoutGuard {
    previous: Option<Duration>,
}

#[cfg(test)]
impl Drop for DaemonStartTimeoutGuard {
    fn drop(&mut self) {
        DAEMON_START_TIMEOUT_OVERRIDE.with(|cell| cell.set(self.previous));
    }
}

fn daemon_start_timeout() -> Duration {
    #[cfg(test)]
    if let Some(timeout) = DAEMON_START_TIMEOUT_OVERRIDE.with(std::cell::Cell::get) {
        return timeout;
    }
    DAEMON_START_TIMEOUT
}

/// Bounded timeout for fast best-effort cursor/shutdown daemon RPCs.
const DAEMON_CONTROL_TIMEOUT: Duration = Duration::from_millis(500);

/// Socket file name inside the verified `0700` Unix `state_dir`.
#[cfg(unix)]
const DAEMON_SOCKET_FILE: &str = "cua-driver.sock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum DaemonObservationOrigin {
    Direct,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct DaemonRequest {
    method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_origin: Option<DaemonObservationOrigin>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct DaemonResponse {
    ok: bool,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    exit_code: Option<i32>,
}

#[derive(Debug, serde::Deserialize)]
struct DaemonMetadata {
    driver_version: String,
    embedded: bool,
    #[serde(default)]
    #[allow(dead_code)]
    pid: u32,
}

#[cfg(unix)]
fn verify_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(dir)?;
    let meta = std::fs::symlink_metadata(dir)?;
    // SAFETY: geteuid has no preconditions and cannot fail.
    let me = unsafe { libc::geteuid() };
    if !meta.file_type().is_dir() || meta.uid() != me {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} is not a directory this user owns", dir.display()),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_socket_if_socket(path: &Path) {
    use std::os::unix::fs::FileTypeExt as _;
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_socket()) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
const UNIX_SUN_PATH_LIMIT: usize = 104;

/// Computes and prepares a private Unix daemon socket path, falling back to `$XDG_RUNTIME_DIR`
/// (verified `0700` owned by euid) or `/tmp/goat2-cua-<uid>/` when `<state_dir>/cua-driver.sock`
/// would exceed the 104-byte `sockaddr_un.sun_path` cap (`WL-208`).
#[cfg(unix)]
pub(crate) fn prepare_unix_daemon_endpoint_with_runtime(
    state_dir: &Path,
    xdg_runtime_dir: Option<&Path>,
) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::FileTypeExt as _;

    verify_private_dir(state_dir)?;
    let primary = state_dir.join(DAEMON_SOCKET_FILE);
    let sock_path = if primary.as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT {
        primary
    } else {
        let digest = Sha256::digest(state_dir.as_os_str().as_bytes());
        let hash = format!(
            "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            digest[0], digest[1], digest[2], digest[3], digest[4], digest[5]
        );
        let runtime_candidate = xdg_runtime_dir
            .filter(|p| !p.as_os_str().is_empty())
            .and_then(|rt| {
                verify_private_dir(rt).ok()?;
                let candidate = rt.join(format!("goat2-cua-{hash}.sock"));
                (candidate.as_os_str().as_bytes().len() < UNIX_SUN_PATH_LIMIT).then_some(candidate)
            });
        if let Some(candidate) = runtime_candidate {
            candidate
        } else {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let uid = unsafe { libc::geteuid() };
            let fallback_dir = PathBuf::from(format!("/tmp/goat2-cua-{uid}"));
            verify_private_dir(&fallback_dir)?;
            let candidate = fallback_dir.join(format!("s-{hash}.sock"));
            if candidate.as_os_str().as_bytes().len() >= UNIX_SUN_PATH_LIMIT {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "embedded daemon socket path exceeds Unix sun_path limit: {}",
                        candidate.display()
                    ),
                ));
            }
            candidate
        }
    };

    if let Ok(meta) = std::fs::symlink_metadata(&sock_path) {
        if meta.file_type().is_socket() {
            std::fs::remove_file(&sock_path)?;
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to overwrite non-socket at {}",
                    sock_path.display()
                ),
            ));
        }
    }
    sock_path.into_os_string().into_string().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "embedded daemon socket path is not valid UTF-8",
        )
    })
}

/// Computes and prepares the private embedded daemon IPC endpoint for `state_dir`.
///
/// - Unix: `<state_dir>/cua-driver.sock` inside a verified `0700` user-owned non-symlink directory
///   (falling back to `$XDG_RUNTIME_DIR` or `/tmp/goat2-cua-<uid>/` when `sun_path >= 104`,
///   `WL-208`, and removing any stale socket file only if it is actually a Unix socket).
/// - Windows: unique named pipe `\\.\pipe\cua-driver-host-<pid>-<nonce>`.
fn prepare_daemon_endpoint(state_dir: &Path) -> std::io::Result<String> {
    #[cfg(unix)]
    {
        let xdg_rt = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        prepare_unix_daemon_endpoint_with_runtime(state_dir, xdg_rt.as_deref())
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(state_dir)?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        Ok(format!(
            r"\\.\pipe\cua-driver-host-{}-{}",
            std::process::id(),
            &nonce[..8]
        ))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = state_dir;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "embedded daemon transport is not supported on this platform",
        ))
    }
}

#[derive(Debug)]
enum DaemonExchangeError {
    Transport(String),
    Protocol(String),
    TimedOut,
    Aborted,
}

async fn daemon_exchange_raw(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
) -> Result<DaemonResponse, DaemonExchangeError> {
    daemon_exchange_raw_with_phase(endpoint, request, deadline, None).await
}

async fn daemon_exchange_raw_with_phase(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
    connected_phase: Option<&StartupPhaseTracker>,
) -> Result<DaemonResponse, DaemonExchangeError> {
    use tokio::io::AsyncWriteExt as _;

    let payload = serde_json::to_string(request)
        .map_err(|e| DaemonExchangeError::Protocol(format!("serialize daemon request: {e}")))?
        + "\n";

    // Strict pre-delivery vs post-delivery boundary: connect retries (Windows ERROR_PIPE_BUSY)
    // occur strictly BEFORE any request bytes are written. Once bytes are written to the
    // socket/pipe, any read EOF/error/timeout returns immediately with ZERO auto-retry or
    // relaunch so side-effecting calls can never double-actuate.
    let exchange_fut = async {
        #[cfg(unix)]
        {
            let stream = tokio::net::UnixStream::connect(endpoint)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("connect {endpoint}: {e}")))?;
            if let Some(tracker) = connected_phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let (read_half, mut write_half) = stream.into_split();
            write_half
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("write request: {e}")))?;
            write_half
                .flush()
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("flush request: {e}")))?;
            let mut reader = tokio::io::BufReader::new(read_half);
            let mut line = String::new();
            let n = reader
                .read_line(&mut line)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("read response: {e}")))?;
            if n == 0 {
                return Err(DaemonExchangeError::Transport(
                    "daemon closed connection without response".into(),
                ));
            }
            serde_json::from_str::<DaemonResponse>(line.trim_end())
                .map_err(|e| DaemonExchangeError::Protocol(format!("parse daemon response: {e}")))
        }
        #[cfg(windows)]
        {
            const ERROR_PIPE_BUSY: i32 = 231;
            let pipe = loop {
                match tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
                    Ok(pipe) => break pipe,
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        if tokio::time::Instant::now() >= deadline {
                            return Err(DaemonExchangeError::TimedOut);
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    Err(e) => {
                        return Err(DaemonExchangeError::Transport(format!(
                            "connect {endpoint}: {e}"
                        )));
                    }
                }
            };
            if let Some(tracker) = connected_phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let mut pipe = tokio::io::BufReader::new(pipe);
            pipe.get_mut()
                .write_all(payload.as_bytes())
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("write request: {e}")))?;
            pipe.get_mut()
                .flush()
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("flush request: {e}")))?;
            let mut line = String::new();
            let n = pipe
                .read_line(&mut line)
                .await
                .map_err(|e| DaemonExchangeError::Transport(format!("read response: {e}")))?;
            if n == 0 {
                return Err(DaemonExchangeError::Transport(
                    "daemon closed connection without response".into(),
                ));
            }
            serde_json::from_str::<DaemonResponse>(line.trim_end())
                .map_err(|e| DaemonExchangeError::Protocol(format!("parse daemon response: {e}")))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (endpoint, payload, connected_phase);
            Err(DaemonExchangeError::Transport(
                "embedded daemon transport is unsupported on this platform".into(),
            ))
        }
    };

    tokio::time::timeout_at(deadline, exchange_fut)
        .await
        .map_err(|_| DaemonExchangeError::TimedOut)?
}

async fn daemon_exchange_cancellable(
    endpoint: &str,
    request: &DaemonRequest,
    deadline: tokio::time::Instant,
    abort_rx: &mut tokio::sync::watch::Receiver<bool>,
    eof_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<DaemonResponse, DaemonExchangeError> {
    if *abort_rx.borrow() {
        return Err(DaemonExchangeError::Aborted);
    }
    if *eof_rx.borrow() {
        return Err(DaemonExchangeError::Transport(
            "embedded daemon closed".into(),
        ));
    }
    tokio::select! {
        biased;
        _ = abort_rx.wait_for(|stopped| *stopped) => Err(DaemonExchangeError::Aborted),
        _ = eof_rx.wait_for(|closed| *closed) => Err(DaemonExchangeError::Transport(
            "embedded daemon closed".into(),
        )),
        res = daemon_exchange_raw(endpoint, request, deadline) => res,
    }
}

async fn send_daemon_shutdown(endpoint: &str, timeout: Duration) {
    let req = DaemonRequest {
        method: "shutdown".into(),
        name: None,
        args: None,
        session_id: None,
        observation_origin: Some(DaemonObservationOrigin::Direct),
    };
    let _ = daemon_exchange_raw(endpoint, &req, tokio::time::Instant::now() + timeout).await;
}

/// Orphan-free Windows process tree lifecycle backed by an anonymous Win32 Job Object
/// (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) and a duplicated process handle for `GetExitCodeProcess`.
#[cfg(windows)]
mod win_process {
    use std::ffi::c_void;
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    type Handle = *mut c_void;

    const STILL_ACTIVE: u32 = 259;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const DUPLICATE_SAME_ACCESS: u32 = 0x0000_0002;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SET_QUOTA: u32 = 0x0100;

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> Handle;
        fn SetInformationJobObject(
            h_job: Handle,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> i32;
        fn TerminateJobObject(h_job: Handle, u_exit_code: u32) -> i32;
        fn GetExitCodeProcess(h_process: Handle, lp_exit_code: *mut u32) -> i32;
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32)
        -> Handle;
        fn GetCurrentProcess() -> Handle;
        fn DuplicateHandle(
            h_source_process_handle: Handle,
            h_source_handle: Handle,
            h_target_process_handle: Handle,
            lp_target_handle: *mut Handle,
            dw_desired_access: u32,
            b_inherit_handle: i32,
            dw_options: u32,
        ) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    struct OwnedWinHandle(Handle);

    // SAFETY: Windows kernel process and job handles are process-global and thread-safe.
    unsafe impl Send for OwnedWinHandle {}
    unsafe impl Sync for OwnedWinHandle {}

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a live kernel handle uniquely owned by this guard.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn create_kill_on_close_job() -> io::Result<OwnedWinHandle> {
        // SAFETY: anonymous Job Object with default security attributes.
        let raw = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedWinHandle(raw);
        let mut info: JobObjectExtendedLimitInformation = unsafe { std::mem::zeroed() };
        info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `job.0` is an open Job Object and `info` has exact Win32 ABI size.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    }

    pub(super) struct WinChildLifecycle {
        job: OwnedWinHandle,
        process: OwnedWinHandle,
        liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
        endpoint: Option<String>,
    }

    impl WinChildLifecycle {
        pub(super) fn attach_raw_handle(
            raw_process: Handle,
            liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
            endpoint: Option<String>,
        ) -> io::Result<Arc<Self>> {
            if raw_process.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "null Windows process handle",
                ));
            }
            let mut dup: Handle = std::ptr::null_mut();
            // SAFETY: duplicates our child process handle in the current process.
            let ok = unsafe {
                let current = GetCurrentProcess();
                DuplicateHandle(
                    current,
                    raw_process,
                    current,
                    &mut dup,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                )
            };
            if ok == 0 || dup.is_null() {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedWinHandle(dup);
            let job = create_kill_on_close_job()?;
            // SAFETY: `job.0` and `process.0` are valid owned kernel handles.
            if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Arc::new(Self {
                job,
                process,
                liveness_stdin,
                endpoint,
            }))
        }

        pub(super) fn attach_pid(
            pid: u32,
            liveness_stdin: Arc<Mutex<Option<tokio::process::ChildStdin>>>,
            endpoint: Option<String>,
        ) -> io::Result<Arc<Self>> {
            // SAFETY: opens our own direct child process for job assignment and exit-code polling.
            let raw = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SET_QUOTA,
                    0,
                    pid,
                )
            };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let process = OwnedWinHandle(raw);
            let job = create_kill_on_close_job()?;
            // SAFETY: `job.0` and `process.0` are valid owned kernel handles.
            if unsafe { AssignProcessToJobObject(job.0, process.0) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Arc::new(Self {
                job,
                process,
                liveness_stdin,
                endpoint,
            }))
        }

        pub(super) fn is_alive(&self) -> bool {
            let mut exit_code: u32 = 0;
            // SAFETY: `self.process.0` is an open owned process handle.
            let queried = unsafe { GetExitCodeProcess(self.process.0, &mut exit_code) } != 0;
            queried && exit_code == STILL_ACTIVE
        }

        pub(super) fn close_liveness_stdin(&self) {
            let _ = self
                .liveness_stdin
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }

        pub(super) fn terminate_job(&self) {
            // SAFETY: `self.job.0` is an owned Job Object handle containing only our driver tree.
            unsafe {
                let _ = TerminateJobObject(self.job.0, 1);
            }
        }

        pub(super) fn kill_with_grace(self: &Arc<Self>, grace: Duration) {
            self.close_liveness_stdin();
            if !self.is_alive() {
                return;
            }
            let lifecycle = Arc::clone(self);
            let endpoint = self.endpoint.clone();
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    if let Some(ep) = endpoint.as_deref() {
                        super::send_daemon_shutdown(ep, grace.min(Duration::from_millis(100)))
                            .await;
                    }
                    let deadline = tokio::time::Instant::now() + grace;
                    while tokio::time::Instant::now() < deadline {
                        if !lifecycle.is_alive() {
                            return;
                        }
                        tokio::time::sleep(super::SIGTERM_POLL).await;
                    }
                    if lifecycle.is_alive() {
                        lifecycle.terminate_job();
                    }
                });
            } else {
                let _ = std::thread::Builder::new()
                    .name("cua-win-job-terminate".into())
                    .spawn(move || {
                        let deadline = std::time::Instant::now() + grace;
                        while std::time::Instant::now() < deadline {
                            if !lifecycle.is_alive() {
                                return;
                            }
                            std::thread::sleep(super::SIGTERM_POLL);
                        }
                        if lifecycle.is_alive() {
                            lifecycle.terminate_job();
                        }
                    });
            }
        }
    }
}

#[cfg(unix)]
fn is_child_pid_running(pid: u32) -> bool {
    let pid_id = libc::id_t::from(pid);
    if pid_id <= 1 {
        return false;
    }
    // SAFETY: siginfo_t is plain data; zeroed is a valid initial state.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: non-reaping query of this process's own child.
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid_id,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if r != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    let exited = unsafe { info.si_pid() } != 0;
    #[cfg(target_os = "macos")]
    let exited = info.si_pid != 0;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let exited = false;
    !exited
}

#[cfg(unix)]
fn is_child_leader_unreaped(pid: u32) -> bool {
    let pid = libc::id_t::from(pid);
    if pid <= 1 {
        return false;
    }
    // SAFETY: siginfo_t is plain data, zeroed is a valid value; waitid only writes it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: a read of this process's own child state; nothing is reaped (WNOWAIT).
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    r == 0
}

#[cfg(unix)]
fn process_group_alive(pid: u32) -> bool {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    if raw_pid <= 1 {
        return false;
    }
    // SAFETY: signal 0 checks only whether any process remains in the group.
    let r = unsafe { libc::killpg(raw_pid, 0) };
    if r == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(unix)]
fn signal_child(pid: u32, is_process_group: bool, sig: libc::c_int) {
    let Ok(raw_pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if is_process_group {
        // SAFETY: signals only the process group whose leader is our unreaped child.
        unsafe {
            libc::killpg(raw_pid, sig);
        }
    } else {
        // SAFETY: signals only our own unreaped direct child process.
        unsafe {
            libc::kill(raw_pid, sig);
        }
    }
}

/// Defense-in-depth check for the driver's `GOATCUA1` synthetic event user-data tag.
#[cfg_attr(not(unix), allow(dead_code))]
fn is_driver_tagged_user_data(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Number(n)) => {
            n.as_i64() == Some(DRIVER_EVENT_USER_DATA_TAG)
                || n.as_u64() == Some(DRIVER_EVENT_USER_DATA_TAG as u64)
        }
        Some(Value::String(s)) => {
            s == "GOATCUA1" || s.parse::<i64>().ok() == Some(DRIVER_EVENT_USER_DATA_TAG)
        }
        _ => false,
    }
}

/// Parses an fd 3 `{"humanInput": ...}` frame into `(at_ms, kind)`, discarding driver-tagged
/// `GOATCUA1` events and malformed/negative/non-finite ages.
#[cfg_attr(not(unix), allow(dead_code))]
fn parse_human_input_event(
    msg: &Value,
    now_ms: i64,
) -> Option<(i64, Option<super::input_log::InputKind>)> {
    let hi = msg.get("humanInput")?.as_object()?;
    if is_driver_tagged_user_data(hi.get("userData")) {
        return None;
    }
    let age_ms = match hi.get("ageMs") {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                if i < 0 {
                    return None;
                }
                i
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).unwrap_or(i64::MAX)
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() || f < 0.0 {
                    return None;
                }
                f as i64
            } else {
                return None;
            }
        }
        None => 0,
        Some(_) => return None,
    };
    let at = now_ms.saturating_sub(age_ms.max(0));
    let kind = match hi.get("source").and_then(Value::as_str) {
        Some("pointer") => Some(super::input_log::InputKind::Pointer),
        Some("keyboard") => Some(super::input_log::InputKind::Keyboard),
        _ => None,
    };
    Some((at, kind))
}

#[cfg(target_os = "macos")]
mod macos_spawn {
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use rmcp::RoleClient;
    use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
    use rmcp::transport::Transport;
    use rmcp::transport::async_rw::AsyncRwTransport;

    use super::{OVERLAY_CHILD_FD, is_child_leader_unreaped, signal_child};

    const CHILD_MIN_SRC_FD: libc::c_int = OVERLAY_CHILD_FD + 1;
    const GRACEFUL_WAIT_TIMEOUT: Duration = Duration::from_secs(3);

    fn set_cloexec(fd: &OwnedFd) -> std::io::Result<()> {
        let raw = fd.as_raw_fd();
        // SAFETY: `fd` is an open descriptor owned by this caller.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if flags & libc::FD_CLOEXEC == 0 {
            // SAFETY: setting `FD_CLOEXEC` on our owned descriptor.
            if unsafe { libc::fcntl(raw, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    fn clear_nonblocking(fd: &OwnedFd) -> std::io::Result<()> {
        let raw = fd.as_raw_fd();
        // SAFETY: `fd` is an open descriptor owned by this caller.
        let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
        if flags < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if flags & libc::O_NONBLOCK != 0 {
            // SAFETY: clearing `O_NONBLOCK` on our owned child pipe end; `FD_CLOEXEC` is
            // controlled by `F_SETFD` and remains untouched.
            if unsafe { libc::fcntl(raw, libc::F_SETFL, flags & !libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }

    /// Moves `fd` to a descriptor `>= min_fd` with `FD_CLOEXEC` set atomically so `adddup2`
    /// onto `0..=3` can never collide with any source descriptor.
    fn ensure_fd_at_least(fd: OwnedFd, min_fd: libc::c_int) -> std::io::Result<OwnedFd> {
        let raw = fd.as_raw_fd();
        if raw >= min_fd {
            set_cloexec(&fd)?;
            return Ok(fd);
        }
        // SAFETY: `raw` is open and owned by `fd`; `F_DUPFD_CLOEXEC` duplicates it atomically
        // onto the lowest available descriptor `>= min_fd` with `FD_CLOEXEC` set.
        let duped = unsafe { libc::fcntl(raw, libc::F_DUPFD_CLOEXEC, min_fd) };
        if duped < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `duped` is a freshly created descriptor owned solely here.
        let moved = unsafe { OwnedFd::from_raw_fd(duped) };
        drop(fd);
        Ok(moved)
    }

    /// Creates an anonymous pipe on macOS with `FD_CLOEXEC` set atomically in the kernel on
    /// both descriptors at `open()` time (zero `pipe()` -> `F_SETFD` leak window). Uses a `0600`
    /// FIFO in the already-verified `0700` `dir`, opens both ends with `O_CLOEXEC | O_NOFOLLOW |
    /// O_NONBLOCK`, verifies matching user-owned `S_IFIFO` `(st_dev, st_ino)`, and unlinks the
    /// path immediately. Both returned descriptors start `O_NONBLOCK` and `FD_CLOEXEC`.
    fn make_atomic_cloexec_pipe(dir: &Path) -> std::io::Result<(OwnedFd, OwnedFd)> {
        struct UnlinkOnDrop(CString);
        impl Drop for UnlinkOnDrop {
            fn drop(&mut self) {
                // SAFETY: `self.0` is a valid NUL-terminated path created in `dir`.
                unsafe {
                    libc::unlink(self.0.as_ptr());
                }
            }
        }

        let fifo_path = dir.join(format!(
            ".cua-pipe-{}-{}.fifo",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let fifo_c = os_str_to_cstring(fifo_path.as_os_str())?;
        // SAFETY: `fifo_c` is a valid NUL-terminated path inside user-owned `0700` `dir`.
        if unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let unlink_guard = UnlinkOnDrop(fifo_c);

        // SAFETY: `O_CLOEXEC` sets `FD_CLOEXEC` atomically at open time; `O_NOFOLLOW` refuses
        // symlinks; `O_NONBLOCK` returns immediately before the writer opens.
        let r_raw = unsafe {
            libc::open(
                unlink_guard.0.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if r_raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `r_raw` is a newly opened descriptor owned exclusively here.
        let read_fd = unsafe { OwnedFd::from_raw_fd(r_raw) };

        // SAFETY: `read_fd` is already open on the FIFO, so `O_WRONLY | O_NONBLOCK` succeeds
        // immediately with `FD_CLOEXEC` set atomically in the kernel.
        let w_raw = unsafe {
            libc::open(
                unlink_guard.0.as_ptr(),
                libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if w_raw < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `w_raw` is a newly opened descriptor owned exclusively here.
        let write_fd = unsafe { OwnedFd::from_raw_fd(w_raw) };

        // Unlink immediately so the FIFO stays anonymous on disk.
        drop(unlink_guard);

        // SAFETY: `stat` is plain data; `fstat` only reads our owned descriptors.
        let (r_stat, w_stat, me) = unsafe {
            let mut rs: libc::stat = std::mem::zeroed();
            let mut ws: libc::stat = std::mem::zeroed();
            if libc::fstat(read_fd.as_raw_fd(), &mut rs) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fstat(write_fd.as_raw_fd(), &mut ws) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            (rs, ws, libc::geteuid())
        };
        if (r_stat.st_mode & libc::S_IFMT) != libc::S_IFIFO
            || (w_stat.st_mode & libc::S_IFMT) != libc::S_IFIFO
            || r_stat.st_uid != me
            || r_stat.st_dev != w_stat.st_dev
            || r_stat.st_ino != w_stat.st_ino
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "anonymous pipe inode verification failed",
            ));
        }

        Ok((read_fd, write_fd))
    }

    fn os_str_to_cstring(s: &OsStr) -> std::io::Result<CString> {
        CString::new(s.as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "argument or path contains interior NUL byte",
            )
        })
    }

    struct FileActionsGuard(libc::posix_spawn_file_actions_t);

    impl FileActionsGuard {
        fn new() -> std::io::Result<Self> {
            let mut raw: libc::posix_spawn_file_actions_t = std::ptr::null_mut();
            // SAFETY: initializes `posix_spawn_file_actions_t`.
            let rc = unsafe { libc::posix_spawn_file_actions_init(&mut raw) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(Self(raw))
        }

        fn add_dup2(&mut self, src: libc::c_int, dst: libc::c_int) -> std::io::Result<()> {
            // SAFETY: `self.0` is an initialized file actions object.
            let rc = unsafe { libc::posix_spawn_file_actions_adddup2(&mut self.0, src, dst) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(())
        }

        fn add_chdir(&mut self, cwd: &CString) -> std::io::Result<()> {
            // SAFETY: `self.0` is initialized and `cwd` is a valid NUL-terminated path.
            let rc =
                unsafe { libc::posix_spawn_file_actions_addchdir_np(&mut self.0, cwd.as_ptr()) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(())
        }
    }

    impl Drop for FileActionsGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was initialized in `FileActionsGuard::new`.
            unsafe {
                let _ = libc::posix_spawn_file_actions_destroy(&mut self.0);
            }
        }
    }

    struct SpawnAttrGuard(libc::posix_spawnattr_t);

    impl SpawnAttrGuard {
        fn new() -> std::io::Result<Self> {
            let mut raw: libc::posix_spawnattr_t = std::ptr::null_mut();
            // SAFETY: initializes `posix_spawnattr_t`.
            let rc = unsafe { libc::posix_spawnattr_init(&mut raw) };
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            Ok(Self(raw))
        }
    }

    impl Drop for SpawnAttrGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` was initialized in `SpawnAttrGuard::new`.
            unsafe {
                let _ = libc::posix_spawnattr_destroy(&mut self.0);
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ReapState {
        /// Direct child `pid` has not been reaped by `waitpid` yet; because `pid` remains our
        /// unreaped direct child, XNU guarantees neither PID `pid` nor PGID `pid` can be recycled
        /// by any unrelated process.
        Unreaped(libc::pid_t),
        /// A single blocking reaper exclusively owns waiting for leader `pid`, draining any
        /// descendants in PGID `pid` while `pid` remains unreaped as the kernel ownership anchor,
        /// and calling `waitpid(pid, 0)` only once PGID `pid` is empty.
        Reaping,
        /// Leader `pid` exited, all PGID `pid` descendants exited before `waitpid`, and `pid` has
        /// now been reaped (or `waitid` confirmed `ECHILD`); zero signals may ever be sent again.
        Reaped,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum LeaderState {
        Running,
        Zombie,
        NotOurChild,
        /// waitid failed with an error other than ECHILD/EINTR: neither alive nor gone is
        /// proven, so callers send no signal, reap nothing and keep the stop unconfirmed.
        Unknown,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum ReapPoll {
        StillRunning,
        Reaping,
        Reaped,
    }

    /// `<sys/proc_info.h>`: list PIDs belonging to a single process group (`pgid`).
    const PROC_PGRP_ONLY: u32 = 2;

    /// Queries our direct child `pid` WITHOUT reaping (`WNOWAIT`), retrying `EINTR`.
    fn query_leader_state(pid: libc::pid_t) -> LeaderState {
        let Ok(u_pid) = u32::try_from(pid) else {
            return LeaderState::NotOurChild;
        };
        if u_pid <= 1 {
            return LeaderState::NotOurChild;
        }
        loop {
            // SAFETY: `siginfo_t` is plain data; `waitid(WNOWAIT)` inspects our own child without
            // reaping it.
            let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::waitid(
                    libc::P_PID,
                    u_pid,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if r == 0 {
                return if info.si_pid == 0 {
                    LeaderState::Running
                } else {
                    LeaderState::Zombie
                };
            }
            if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return leader_state_for_waitid_errno(std::io::Error::last_os_error().raw_os_error());
        }
    }

    /// Only ECHILD proves the leader is no longer our child; any other waitid error fails closed.
    fn leader_state_for_waitid_errno(errno: Option<libc::c_int>) -> LeaderState {
        if errno == Some(libc::ECHILD) {
            LeaderState::NotOurChild
        } else {
            LeaderState::Unknown
        }
    }

    /// Waits up to `deadline` for our unreaped direct child `pid` to exit WITHOUT reaping it
    /// (`WNOWAIT`), preserving `pid` as the kernel ownership anchor for PGID `pid`.
    fn wait_leader_exit_unreaped(pid: libc::pid_t, deadline: std::time::Instant) -> LeaderState {
        loop {
            match query_leader_state(pid) {
                LeaderState::Running => {
                    if std::time::Instant::now() >= deadline {
                        return LeaderState::Running;
                    }
                    std::thread::sleep(super::SIGTERM_POLL);
                }
                other => return other,
            }
        }
    }

    /// Returns `true` if any process OTHER than the unreaped group leader `leader_pid` still
    /// belongs to process group `leader_pid`, failing closed (`true`) on query errors or cap
    /// exhaustion. Caller MUST hold `leader_pid` unreaped so PGID `leader_pid` cannot be reused.
    fn has_live_pgrp_descendants(leader_pid: libc::pid_t) -> bool {
        let Ok(pgid) = u32::try_from(leader_pid) else {
            return false;
        };
        if pgid <= 1 {
            return false;
        }
        // SAFETY: null buffer queries the required byte count from XNU `libproc`.
        let estimated =
            unsafe { libc::proc_listpids(PROC_PGRP_ONLY, pgid, std::ptr::null_mut(), 0) };
        if estimated < 0 {
            return true;
        }
        if estimated == 0 {
            return false;
        }
        let pid_size = std::mem::size_of::<libc::pid_t>();
        let mut cap_pids = (estimated as usize / pid_size).saturating_add(16).max(16);
        const MAX_CAP_PIDS: usize = 65_536;
        loop {
            let mut buf: Vec<libc::pid_t> = vec![0; cap_pids];
            let Ok(buf_bytes) = libc::c_int::try_from(cap_pids.saturating_mul(pid_size)) else {
                return true;
            };
            // SAFETY: `buf` is uniquely owned and `buf_bytes` equals its byte length.
            let got = unsafe {
                libc::proc_listpids(
                    PROC_PGRP_ONLY,
                    pgid,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf_bytes,
                )
            };
            if got < 0 {
                return true;
            }
            let count = (got as usize) / pid_size;
            if buf[..count].iter().any(|&p| p > 0 && p != leader_pid) {
                return true;
            }
            if count < cap_pids {
                return false;
            }
            if cap_pids >= MAX_CAP_PIDS {
                return true;
            }
            cap_pids = cap_pids.saturating_mul(2).min(MAX_CAP_PIDS);
        }
    }

    /// Single-owner coordinator for every signal, liveness query, and reap of one `posix_spawn`
    /// helper child. Shared by `PosixSpawnTransport`, `CuaDriver`, and `DriverKillHandle` so
    /// signalling and reaping can never race (preventing signals to recycled PIDs/groups) and
    /// cancelling `close()` can never launch a second concurrent `waitpid`.
    pub(super) struct ChildLifecycle {
        state: Mutex<ReapState>,
        done: Condvar,
        transport_eof: tokio::sync::watch::Sender<bool>,
    }

    impl ChildLifecycle {
        pub(super) fn new(pid: libc::pid_t) -> Arc<Self> {
            let (transport_eof, _) = tokio::sync::watch::channel(false);
            Arc::new(Self {
                state: Mutex::new(ReapState::Unreaped(pid)),
                done: Condvar::new(),
                transport_eof,
            })
        }

        pub(super) fn mark_transport_eof(&self) {
            // `send_replace` retains `true` even when no subscriber currently exists (e.g., EOF
            // occurring between tool calls), so subsequent `is_transport_eof()` and
            // `subscribe_transport_eof()` calls observe the closed state.
            let _ = self.transport_eof.send_replace(true);
        }

        pub(super) fn is_transport_eof(&self) -> bool {
            *self.transport_eof.borrow()
        }

        pub(super) fn subscribe_transport_eof(&self) -> tokio::sync::watch::Receiver<bool> {
            self.transport_eof.subscribe()
        }

        pub(super) fn pid(&self) -> Option<u32> {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => u32::try_from(pid).ok(),
                ReapState::Reaping | ReapState::Reaped => None,
            }
        }

        pub(super) fn is_running(&self) -> bool {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => matches!(query_leader_state(pid), LeaderState::Running),
                ReapState::Reaping | ReapState::Reaped => false,
            }
        }

        pub(super) fn is_alive(&self, is_group: bool) -> bool {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        false
                    }
                    LeaderState::Running => true,
                    LeaderState::Unknown => true,
                    LeaderState::Zombie => {
                        if has_live_pgrp_descendants(pid) {
                            // Keep leader `pid` unreaped as the kernel ownership anchor until all
                            // descendants in PGID `pid` exit.
                            is_group
                        } else {
                            let mut status: libc::c_int = 0;
                            // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero
                            // remaining descendants, so reaping cannot race with PGID signals.
                            let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                            if waited == pid
                                || (waited < 0
                                    && std::io::Error::last_os_error().raw_os_error()
                                        == Some(libc::ECHILD))
                            {
                                *guard = ReapState::Reaped;
                                self.done.notify_all();
                                false
                            } else {
                                true
                            }
                        }
                    }
                },
                // `force_kill_and_start_reap` transitions to `Reaping` BEFORE the single reaper
                // finishes waiting for the leader, draining descendants, and reaping the leader.
                ReapState::Reaping => true,
                ReapState::Reaped => false,
            }
        }

        #[cfg(test)]
        pub(super) fn is_reaped(&self) -> bool {
            let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            *guard == ReapState::Reaped
        }

        #[cfg(test)]
        pub(super) fn set_reaping_for_test(&self) {
            *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaping;
        }

        #[cfg(test)]
        pub(super) fn set_reaped_for_test(&self) {
            *self.state.lock().unwrap_or_else(|e| e.into_inner()) = ReapState::Reaped;
        }

        #[cfg(test)]
        pub(super) async fn wait_until_reap_cycle_ends_for_test(self: &Arc<Self>) {
            self.wait_until_reap_cycle_ends().await;
        }

        /// Sends `sig` to the unreaped child (or its process group) while holding the lifecycle
        /// mutex, guaranteeing `waitpid` cannot reap the child and allow PID/PGID reuse between
        /// the unreaped check and `killpg`/`kill`.
        pub(super) fn signal(&self, is_group: bool, sig: libc::c_int) -> bool {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Unreaped(pid) => {
                    let Ok(u_pid) = u32::try_from(pid) else {
                        return false;
                    };
                    match query_leader_state(pid) {
                        LeaderState::NotOurChild => {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            false
                        }
                        LeaderState::Running => {
                            signal_child(u_pid, is_group, sig);
                            true
                        }
                        LeaderState::Unknown => false,
                        LeaderState::Zombie => {
                            if is_group && has_live_pgrp_descendants(pid) {
                                // SAFETY: leader `pid` is still our unreaped zombie under
                                // `self.state`, so PGID `pid` cannot be recycled.
                                unsafe {
                                    let _ = libc::killpg(pid, sig);
                                }
                                true
                            } else {
                                false
                            }
                        }
                    }
                }
                ReapState::Reaping | ReapState::Reaped => false,
            }
        }

        fn try_reap_nonblocking(&self) -> ReapPoll {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match *guard {
                ReapState::Reaped => ReapPoll::Reaped,
                ReapState::Reaping => ReapPoll::Reaping,
                ReapState::Unreaped(pid) => match query_leader_state(pid) {
                    LeaderState::NotOurChild => {
                        *guard = ReapState::Reaped;
                        self.done.notify_all();
                        ReapPoll::Reaped
                    }
                    LeaderState::Running | LeaderState::Unknown => ReapPoll::StillRunning,
                    LeaderState::Zombie => {
                        if has_live_pgrp_descendants(pid) {
                            // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid`
                            // stays reserved; sweep descendants WITHOUT reaping `pid` yet.
                            unsafe {
                                let _ = libc::killpg(pid, libc::SIGKILL);
                            }
                            return ReapPoll::StillRunning;
                        }
                        let mut status: libc::c_int = 0;
                        // SAFETY: `pid` is our unreaped zombie and PGID `pid` has zero descendants.
                        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                        if waited == pid
                            || (waited < 0
                                && std::io::Error::last_os_error().raw_os_error()
                                    == Some(libc::ECHILD))
                        {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            ReapPoll::Reaped
                        } else {
                            ReapPoll::StillRunning
                        }
                    }
                },
            }
        }

        /// Idempotently transitions `Unreaped(pid) -> Reaping` under the mutex, sends `SIGKILL`
        /// to the child's process group under the same mutex, and starts at most ONE blocking
        /// reaper task that keeps leader `pid` unreaped until every PGID descendant has exited,
        /// only then calling `waitpid(pid, 0)` to transition `Reaping -> Reaped`. If the leader or
        /// any descendant outlives `SIGTERM_GRACE`, returns to `Unreaped(pid)` without reaping so
        /// PGID ownership remains kernel-anchored and the engine stays fenced.
        pub(super) fn force_kill_and_start_reap(self: &Arc<Self>) {
            let pid_to_reap = {
                let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
                match *guard {
                    ReapState::Reaped | ReapState::Reaping => return,
                    ReapState::Unreaped(pid) => match query_leader_state(pid) {
                        LeaderState::NotOurChild => {
                            *guard = ReapState::Reaped;
                            self.done.notify_all();
                            return;
                        }
                        // Unproven ownership: send no signal and stay unreaped (fenced).
                        LeaderState::Unknown => return,
                        LeaderState::Zombie => {
                            if !has_live_pgrp_descendants(pid) {
                                let mut status: libc::c_int = 0;
                                // SAFETY: `pid` is our unreaped zombie and PGID `pid` is empty.
                                let waited =
                                    unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                                if waited == pid
                                    || (waited < 0
                                        && std::io::Error::last_os_error().raw_os_error()
                                            == Some(libc::ECHILD))
                                {
                                    *guard = ReapState::Reaped;
                                    self.done.notify_all();
                                    return;
                                }
                            }
                            // SAFETY: leader `pid` is still our unreaped zombie, so PGID `pid` is
                            // kernel-anchored and cannot be recycled.
                            unsafe {
                                let _ = libc::killpg(pid, libc::SIGKILL);
                            }
                            *guard = ReapState::Reaping;
                            pid
                        }
                        LeaderState::Running => {
                            // SAFETY: signals only the process group led by our unreaped child.
                            if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                                // SAFETY: fallback to the unreaped direct child itself.
                                unsafe {
                                    libc::kill(pid, libc::SIGKILL);
                                }
                            }
                            *guard = ReapState::Reaping;
                            pid
                        }
                    },
                }
            };

            let lifecycle = Arc::clone(self);
            let reap = move || {
                let deadline = std::time::Instant::now() + super::SIGTERM_GRACE;
                let final_state = match wait_leader_exit_unreaped(pid_to_reap, deadline) {
                    LeaderState::NotOurChild => ReapState::Reaped,
                    LeaderState::Running | LeaderState::Unknown => ReapState::Unreaped(pid_to_reap),
                    LeaderState::Zombie => {
                        while has_live_pgrp_descendants(pid_to_reap) {
                            // SAFETY: `pid_to_reap` is still our unreaped zombie, so PGID
                            // `pid_to_reap` cannot be recycled by any unrelated process.
                            unsafe {
                                let _ = libc::killpg(pid_to_reap, libc::SIGKILL);
                            }
                            if std::time::Instant::now() >= deadline {
                                break;
                            }
                            std::thread::sleep(super::SIGTERM_POLL);
                        }
                        if has_live_pgrp_descendants(pid_to_reap) {
                            ReapState::Unreaped(pid_to_reap)
                        } else {
                            reap_blocking(pid_to_reap);
                            ReapState::Reaped
                        }
                    }
                };
                let mut guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
                *guard = final_state;
                lifecycle.done.notify_all();
            };
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn_blocking(reap);
            } else {
                reap();
            }
        }

        async fn wait_until_reap_cycle_ends(self: &Arc<Self>) {
            let lifecycle = Arc::clone(self);
            let _ = tokio::task::spawn_blocking(move || {
                let guard = lifecycle.state.lock().unwrap_or_else(|e| e.into_inner());
                let _guard = lifecycle
                    .done
                    .wait_while(guard, |state| *state == ReapState::Reaping)
                    .unwrap_or_else(|e| e.into_inner());
            })
            .await;
        }

        pub(super) async fn wait_or_kill_and_reap(self: &Arc<Self>, timeout: Duration) {
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                match self.try_reap_nonblocking() {
                    ReapPoll::Reaped => return,
                    ReapPoll::Reaping => {
                        self.wait_until_reap_cycle_ends().await;
                        return;
                    }
                    ReapPoll::StillRunning => {}
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.force_kill_and_start_reap();
            self.wait_until_reap_cycle_ends().await;
        }
    }

    fn kill_unreaped_child_group(pid: libc::pid_t) {
        if let Ok(u_pid) = u32::try_from(pid)
            && is_child_leader_unreaped(u_pid)
        {
            // SAFETY: signals only the process group led by our unreaped direct child.
            if unsafe { libc::killpg(pid, libc::SIGKILL) } != 0 {
                // SAFETY: fallback to the unreaped direct child itself.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    fn reap_blocking(pid: libc::pid_t) {
        let mut status: libc::c_int = 0;
        loop {
            // SAFETY: `pid` is our own unreaped direct child.
            let r = unsafe { libc::waitpid(pid, &mut status, 0) };
            if r == pid
                || (r < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR))
            {
                break;
            }
        }
    }

    /// Bridges a macOS anonymous FIFO read end into Tokio's `AsyncRead` without relying on
    /// `kqueue` `EV_EOF`. On macOS XNU, `fifo_kqfilter` does not emit `EV_EOF` on `EVFILT_READ`
    /// when the last writer closes an unlinked `mkfifo`, which leaves
    /// `tokio::net::unix::pipe::Receiver` blocked until call deadlines even after the helper
    /// exits or closes stdout/stderr. A blocking `read(2)` on the `O_CLOEXEC` FIFO wakes
    /// immediately with `0` bytes on writer close while preserving atomic `O_CLOEXEC` creation.
    pub(super) struct FifoAsyncReader {
        rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
        pending: Vec<u8>,
        offset: usize,
    }

    impl tokio::io::AsyncRead for FifoAsyncReader {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if buf.remaining() == 0 {
                return std::task::Poll::Ready(Ok(()));
            }
            loop {
                if self.offset < self.pending.len() {
                    let avail = &self.pending[self.offset..];
                    let take = avail.len().min(buf.remaining());
                    buf.put_slice(&avail[..take]);
                    self.offset += take;
                    if self.offset == self.pending.len() {
                        self.pending.clear();
                        self.offset = 0;
                    }
                    return std::task::Poll::Ready(Ok(()));
                }
                match self.rx.poll_recv(cx) {
                    std::task::Poll::Pending => return std::task::Poll::Pending,
                    std::task::Poll::Ready(Some(Ok(chunk))) => {
                        if chunk.is_empty() {
                            continue;
                        }
                        self.pending = chunk;
                        self.offset = 0;
                    }
                    std::task::Poll::Ready(Some(Err(err))) => {
                        return std::task::Poll::Ready(Err(err));
                    }
                    std::task::Poll::Ready(None) => return std::task::Poll::Ready(Ok(())),
                }
            }
        }
    }

    fn spawn_fifo_async_reader(
        read_fd: OwnedFd,
        thread_name: &'static str,
    ) -> std::io::Result<FifoAsyncReader> {
        clear_nonblocking(&read_fd)?;
        let (tx, rx) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(32);
        std::thread::Builder::new()
            .name(thread_name.to_owned())
            .spawn(move || {
                let mut buf = vec![0u8; 8192];
                loop {
                    // SAFETY: `read_fd` is exclusively owned by this thread and `buf` is valid for
                    // writes of up to `buf.len()` bytes.
                    let n = unsafe {
                        libc::read(
                            read_fd.as_raw_fd(),
                            buf.as_mut_ptr().cast::<libc::c_void>(),
                            buf.len(),
                        )
                    };
                    if n < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        let _ = tx.blocking_send(Err(err));
                        break;
                    }
                    if n == 0 {
                        break;
                    }
                    let count = usize::try_from(n).unwrap_or(0);
                    if tx.blocking_send(Ok(buf[..count].to_vec())).is_err() {
                        break;
                    }
                }
            })?;
        Ok(FifoAsyncReader {
            rx,
            pending: Vec::new(),
            offset: 0,
        })
    }

    #[cfg(test)]
    pub(super) fn make_atomic_cloexec_pipe_for_test(
        dir: &Path,
    ) -> std::io::Result<(OwnedFd, OwnedFd)> {
        make_atomic_cloexec_pipe(dir)
    }

    #[cfg(test)]
    pub(super) fn spawn_fifo_async_reader_for_test(
        read_fd: OwnedFd,
    ) -> std::io::Result<FifoAsyncReader> {
        spawn_fifo_async_reader(read_fd, "cua-helper-fifo-test")
    }

    /// MCP client transport backed by a helper spawned directly with macOS `posix_spawn`:
    /// zero `pre_exec`, zero `fork()`, atomic `O_CLOEXEC` pipes, and single-owner reaping.
    pub(super) struct PosixSpawnTransport {
        lifecycle: Arc<ChildLifecycle>,
        transport: AsyncRwTransport<RoleClient, FifoAsyncReader, tokio::net::unix::pipe::Sender>,
    }

    impl PosixSpawnTransport {
        pub(super) fn id(&self) -> Option<u32> {
            self.lifecycle.pid()
        }

        pub(super) fn lifecycle(&self) -> Arc<ChildLifecycle> {
            Arc::clone(&self.lifecycle)
        }
    }

    impl Drop for PosixSpawnTransport {
        fn drop(&mut self) {
            self.lifecycle.force_kill_and_start_reap();
        }
    }

    impl Transport<RoleClient> for PosixSpawnTransport {
        type Error = std::io::Error;

        fn send(
            &mut self,
            item: TxJsonRpcMessage<RoleClient>,
        ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
            self.transport.send(item)
        }

        fn receive(
            &mut self,
        ) -> impl std::future::Future<Output = Option<RxJsonRpcMessage<RoleClient>>> + Send
        {
            let lifecycle = Arc::clone(&self.lifecycle);
            let fut = self.transport.receive();
            async move {
                let msg = fut.await;
                if msg.is_none() {
                    lifecycle.mark_transport_eof();
                }
                msg
            }
        }

        async fn close(&mut self) -> Result<(), Self::Error> {
            let res = self.transport.close().await;
            self.lifecycle
                .wait_or_kill_and_reap(GRACEFUL_WAIT_TIMEOUT)
                .await;
            res
        }
    }

    pub(super) struct SpawnedHelper {
        pub(super) transport: PosixSpawnTransport,
        pub(super) stderr: FifoAsyncReader,
        pub(super) overlay_host: std::os::unix::net::UnixStream,
    }

    /// Spawns a macOS computer use helper via kernel `posix_spawn` with
    /// `POSIX_SPAWN_CLOEXEC_DEFAULT`, `POSIX_SPAWN_SETPGROUP`, `POSIX_SPAWN_SETSIGDEF` (SIGPIPE),
    /// `POSIX_SPAWN_SETSIGMASK`, `posix_spawn_file_actions_addchdir_np`, and atomic child-only
    /// `posix_spawn_file_actions_adddup2` onto fds 0/1/2/3.
    ///
    /// Neither the overlay socket nor any stdio descriptor ever has `FD_CLOEXEC` cleared in the
    /// parent process, so unrelated concurrent spawns in the host cannot inherit them.
    pub(super) fn spawn_helper(
        executable: &Path,
        args: &[&OsStr],
        env: &[(String, String)],
        cwd: &Path,
    ) -> std::io::Result<SpawnedHelper> {
        let resolved_exe = if executable.is_relative() {
            std::env::current_dir()?.join(executable)
        } else {
            executable.to_path_buf()
        };
        let exe_c = os_str_to_cstring(resolved_exe.as_os_str())?;
        let cwd_c = os_str_to_cstring(cwd.as_os_str())?;

        let mut argv_c = Vec::with_capacity(args.len() + 1);
        argv_c.push(exe_c.clone());
        for arg in args {
            argv_c.push(os_str_to_cstring(arg)?);
        }
        let mut argv_ptrs: Vec<*mut libc::c_char> =
            argv_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
        argv_ptrs.push(std::ptr::null_mut());

        // Deduplicate env keys (last wins, matching std::process::Command::envs).
        let mut deduped: Vec<(&str, &str)> = Vec::with_capacity(env.len());
        for (k, v) in env {
            if let Some(slot) = deduped.iter_mut().find(|(ek, _)| *ek == k.as_str()) {
                slot.1 = v.as_str();
            } else {
                deduped.push((k.as_str(), v.as_str()));
            }
        }
        let mut envp_c = Vec::with_capacity(deduped.len());
        for (k, v) in deduped {
            if k.contains('=') || k.as_bytes().contains(&0) || v.as_bytes().contains(&0) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid helper environment entry",
                ));
            }
            envp_c.push(CString::new(format!("{k}={v}")).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "helper environment contains NUL byte",
                )
            })?);
        }
        let mut envp_ptrs: Vec<*mut libc::c_char> =
            envp_c.iter().map(|s| s.as_ptr().cast_mut()).collect();
        envp_ptrs.push(std::ptr::null_mut());

        let (stdin_r, stdin_w) = make_atomic_cloexec_pipe(cwd)?;
        let (stdout_r, stdout_w) = make_atomic_cloexec_pipe(cwd)?;
        let (stderr_r, stderr_w) = make_atomic_cloexec_pipe(cwd)?;
        let (overlay_host, overlay_child_stream) = super::overlay_channel_pair()?;
        overlay_host.set_nonblocking(true)?;
        // Child ends must be blocking (matching standard stdio pipes); parent ends keep O_NONBLOCK
        // for Tokio pipe registration. `FD_CLOEXEC` was set atomically at open() and is never cleared.
        clear_nonblocking(&stdin_r)?;
        clear_nonblocking(&stdout_w)?;
        clear_nonblocking(&stderr_w)?;

        // Ensure every child source descriptor is >= 4 with FD_CLOEXEC intact so adddup2 onto
        // 0, 1, 2, 3 has zero overlap and parent descriptors remain strictly close-on-exec.
        let stdin_r = ensure_fd_at_least(stdin_r, CHILD_MIN_SRC_FD)?;
        let stdout_w = ensure_fd_at_least(stdout_w, CHILD_MIN_SRC_FD)?;
        let stderr_w = ensure_fd_at_least(stderr_w, CHILD_MIN_SRC_FD)?;
        let overlay_child =
            ensure_fd_at_least(OwnedFd::from(overlay_child_stream), CHILD_MIN_SRC_FD)?;

        let mut actions = FileActionsGuard::new()?;
        actions.add_chdir(&cwd_c)?;
        actions.add_dup2(stdin_r.as_raw_fd(), libc::STDIN_FILENO)?;
        actions.add_dup2(stdout_w.as_raw_fd(), libc::STDOUT_FILENO)?;
        actions.add_dup2(stderr_w.as_raw_fd(), libc::STDERR_FILENO)?;
        actions.add_dup2(overlay_child.as_raw_fd(), OVERLAY_CHILD_FD)?;

        let mut attr = SpawnAttrGuard::new()?;
        // SAFETY: `attr.0` is initialized; flags isolate child fds, start a new process group,
        // clear inherited signal mask, and reset SIGPIPE to SIG_DFL (matching Rust std).
        unsafe {
            let flags = (libc::POSIX_SPAWN_CLOEXEC_DEFAULT
                | libc::POSIX_SPAWN_SETPGROUP
                | libc::POSIX_SPAWN_SETSIGDEF
                | libc::POSIX_SPAWN_SETSIGMASK) as libc::c_short;
            let rc = libc::posix_spawnattr_setflags(&mut attr.0, flags);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let rc = libc::posix_spawnattr_setpgroup(&mut attr.0, 0);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let mut sigdef: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut sigdef);
            libc::sigaddset(&mut sigdef, libc::SIGPIPE);
            let rc = libc::posix_spawnattr_setsigdefault(&mut attr.0, &sigdef);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
            let mut sigmask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut sigmask);
            let rc = libc::posix_spawnattr_setsigmask(&mut attr.0, &sigmask);
            if rc != 0 {
                return Err(std::io::Error::from_raw_os_error(rc));
            }
        }

        let mut child_pid: libc::pid_t = 0;
        // `POSIX_SPAWN_CLOEXEC_DEFAULT` already keeps the helper from inheriting anything else; the
        // spawn lock is taken anyway so every spawn in the host goes through it (spawn_guard).
        // SAFETY: all pointers (`exe_c`, `actions.0`, `attr.0`, `argv_ptrs`, `envp_ptrs`) are
        // valid and null-terminated for the duration of this synchronous `posix_spawn` call.
        let rc = super::spawn_locked(|| unsafe {
            libc::posix_spawn(
                &mut child_pid,
                exe_c.as_ptr(),
                &actions.0,
                &attr.0,
                argv_ptrs.as_ptr(),
                envp_ptrs.as_ptr(),
            )
        });
        // Close all child ends in the parent immediately (on both success and failure) so EOF
        // fires cleanly when the helper exits.
        drop(stdin_r);
        drop(stdout_w);
        drop(stderr_w);
        drop(overlay_child);
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc));
        }

        let stdin_tx =
            tokio::net::unix::pipe::Sender::from_owned_fd(stdin_w).inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;
        let stdout_rx =
            spawn_fifo_async_reader(stdout_r, "cua-helper-stdout").inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;
        let stderr_rx =
            spawn_fifo_async_reader(stderr_r, "cua-helper-stderr").inspect_err(|_| {
                kill_unreaped_child_group(child_pid);
                reap_blocking(child_pid);
            })?;

        let transport = PosixSpawnTransport {
            lifecycle: ChildLifecycle::new(child_pid),
            transport: AsyncRwTransport::new(stdout_rx, stdin_tx),
        };
        Ok(SpawnedHelper {
            transport,
            stderr: stderr_rx,
            overlay_host,
        })
    }

    #[cfg(test)]
    mod waitid_errno_tests {
        use super::*;

        #[test]
        fn only_echild_proves_the_leader_is_no_longer_our_child() {
            assert_eq!(
                leader_state_for_waitid_errno(Some(libc::ECHILD)),
                LeaderState::NotOurChild
            );
            assert_eq!(
                leader_state_for_waitid_errno(Some(libc::EINVAL)),
                LeaderState::Unknown
            );
            assert_eq!(leader_state_for_waitid_errno(None), LeaderState::Unknown);
        }
    }
}

fn spawn_stderr_reader(
    stderr: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>>,
) {
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut seen = hello.lock().unwrap_or_else(|e| e.into_inner());
            if seen.is_none()
                && let Some(h) = HelperHello::parse(&line)
            {
                *seen = Some(h);
                continue;
            }
            drop(seen);
            tracing::debug!(target: "goat2_host::cua::driver", "{line}");
        }
    });
}

/// The Computer Use overlay channel: the host keeps the first end, the helper gets the second on fd 3.
/// Made under the spawn lock, so no guarded spawn on another thread inherits an end before both are
/// close-on-exec (macOS sets it in a second call; docs/backlog/P1.md).
#[cfg(unix)]
fn overlay_channel_pair() -> std::io::Result<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    goat2_engine_api::spawn_guard::unix_stream_pair()
}

#[cfg(unix)]
fn attach_overlay_channel(
    host_stream: std::os::unix::net::UnixStream,
    on_emergency_stop: Option<EmergencyStopCallback>,
    on_human_input: Option<HumanInputCallback>,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
    let Ok(tokio_stream) = tokio::net::UnixStream::from_std(host_stream) else {
        return (None, OverlayTaskGuard(Vec::new()));
    };
    attach_overlay_tokio_stream(
        tokio_stream,
        on_emergency_stop,
        on_human_input,
        overlay_acks,
    )
}

#[cfg(unix)]
fn attach_overlay_tokio_stream(
    tokio_stream: tokio::net::UnixStream,
    on_emergency_stop: Option<EmergencyStopCallback>,
    on_human_input: Option<HumanInputCallback>,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
    let mut overlay_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let (read_half, mut write_half) = tokio_stream.into_split();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    overlay_tasks.push(tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        while let Some(line) = rx.recv().await {
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    }));
    let acks_reader = overlay_acks.clone();
    overlay_tasks.push(tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("personStop").is_some_and(|v| !v.is_null())
                && let Some(cb) = on_emergency_stop.as_ref()
            {
                cb(super::leases::EMERGENCY_STOP_ESC_REASON.to_owned());
            }
            if let Some(seq) = msg.get("ack").and_then(Value::as_u64) {
                let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let reason = msg.get("reason").and_then(Value::as_str).map(str::to_owned);
                if let Some(waiter) = acks_reader
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&seq)
                {
                    let _ = waiter.send(OverlayAck { ok, reason });
                }
            }
            if let Some((at, kind)) = parse_human_input_event(&msg, now_wall_ms())
                && let Some(cb) = on_human_input.as_ref()
            {
                cb(at, kind);
            }
        }
        // Channel closed (EOF/error): wake every pending ack waiter immediately.
        acks_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }));
    (Some(tx), OverlayTaskGuard(overlay_tasks))
}

#[cfg(unix)]
fn now_wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Non-blocking kill handle for an active driver process, stored outside the engine's async
/// mutex so emergency stop can immediately abort in-flight calls and terminate the driver
/// without waiting on any call deadline.
pub struct DriverKillHandle {
    cancel_token: Option<rmcp::service::RunningServiceCancellationToken>,
    // Windows kills through `win_lifecycle`; the pid, group flag and endpoint drive the Unix path.
    #[cfg_attr(not(unix), allow(dead_code))]
    pid: Option<u32>,
    #[cfg_attr(not(unix), allow(dead_code))]
    is_process_group: bool,
    #[cfg(target_os = "macos")]
    lifecycle: Option<std::sync::Arc<macos_spawn::ChildLifecycle>>,
    #[cfg(windows)]
    win_lifecycle: Option<std::sync::Arc<win_process::WinChildLifecycle>>,
    daemon_liveness_stdin:
        Option<std::sync::Arc<std::sync::Mutex<Option<tokio::process::ChildStdin>>>>,
    #[cfg_attr(not(unix), allow(dead_code))]
    daemon_endpoint: Option<String>,
    abort_tx: tokio::sync::watch::Sender<bool>,
    overlay_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    /// Control handle for a driver multiplexed over a shared helper service (`openSession`);
    /// provides liveness without `waitid` on grandchild PIDs and routes `kill_now()` to
    /// `stopSession` (C-Gate P1).
    shared_session_handle: Option<super::helper::SharedSessionHandle>,
}

struct OverlayTaskGuard(Vec<tokio::task::JoinHandle<()>>);

impl Drop for OverlayTaskGuard {
    fn drop(&mut self) {
        for task in self.0.drain(..) {
            task.abort();
        }
    }
}

impl DriverKillHandle {
    /// Queues an overlay command JSON line (`{"seq":0,"command":<command>}\n`) on the helper's
    /// fd 3 channel without taking/closing the sender, so non-blocking callbacks and drop guards
    /// can hide or transition the overlay without holding the engine mutex.
    pub fn send_overlay_command(&self, command: Value) {
        if let Some(tx) = self.overlay_tx.as_ref() {
            let payload = serde_json::json!({
                "seq": 0,
                "command": command,
            });
            let _ = tx.send(format!("{payload}\n"));
        }
    }

    /// Immediately hides any active native overlay without taking/closing the overlay sender.
    pub fn send_overlay_hide(&self) {
        self.send_overlay_command(serde_json::json!({"op": "hide"}));
    }

    /// Immediately hides any active native overlay with an explicit machine reason (e.g.
    /// `"human_input"` or `"screen_locked"`) without taking/closing the overlay sender.
    pub fn send_overlay_hide_with_reason(&self, reason: &str) {
        self.send_overlay_command(serde_json::json!({"op": "hide", "reason": reason}));
    }

    /// True when this kill handle tracks a directly-owned OS process or process group whose
    /// termination can be positively observed by the kernel via [`Self::is_alive`].
    ///
    /// Shared helper sessions ALWAYS return `false`: their `SharedSessionHandle::is_alive()` flips
    /// `false` client-side as soon as `lease.close()` runs (even if `closeSession` timed out while
    /// sibling claims kept the helper service alive), so shared sessions MUST keep requiring
    /// `cancel_ok && !kill.is_alive()` to preserve `unconfirmed_stop_fence`.
    pub(crate) fn has_process_handle(&self) -> bool {
        if self.shared_session_handle.is_some() {
            return false;
        }
        #[cfg(target_os = "macos")]
        if self.lifecycle.is_some() {
            return true;
        }
        #[cfg(windows)]
        if self.win_lifecycle.is_some() {
            return true;
        }
        #[cfg(unix)]
        if self.pid.is_some() {
            return true;
        }
        false
    }

    /// True when the underlying driver process (or its process group) is still alive and unreaped.
    pub fn is_alive(&self) -> bool {
        if let Some(shared) = self.shared_session_handle.as_ref() {
            return shared.is_alive();
        }
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            return lifecycle.is_alive(self.is_process_group);
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            return win_lifecycle.is_alive();
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid {
            if !is_child_leader_unreaped(pid) {
                return false;
            }
            return if self.is_process_group {
                process_group_alive(pid)
            } else {
                is_child_pid_running(pid)
            };
        }
        false
    }

    /// Immediately hides any active native overlay, aborts all in-flight calls on this driver,
    /// cancels the client service, and terminates the child process/group (`SIGTERM` on Unix or
    /// graceful `shutdown` + stdin liveness EOF on Windows, escalating to `SIGKILL` /
    /// `TerminateJobObject` after a 200 ms grace window if still alive).
    pub fn kill_now(&mut self) {
        self.kill_now_with_grace(SIGTERM_GRACE);
    }

    /// Like [DriverKillHandle::kill_now], with a configurable graceful-to-forceful grace window.
    // On Windows the early return after `kill_with_grace` is the last statement.
    #[cfg_attr(windows, allow(clippy::needless_return))]
    pub fn kill_now_with_grace(&mut self, grace: Duration) {
        if let Some(tx) = self.overlay_tx.take() {
            let _ = tx.send("{\"seq\":0,\"command\":{\"op\":\"hide\"}}\n".to_owned());
        }
        let _ = self.abort_tx.send(true);
        if let Some(token) = self.cancel_token.take() {
            token.cancel();
        }
        if let Some(stdin) = self.daemon_liveness_stdin.as_ref() {
            let _ = stdin.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
        if let Some(shared) = self.shared_session_handle.as_ref() {
            shared.stop_now();
            return;
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            win_lifecycle.kill_with_grace(grace);
            return;
        }
        #[cfg(not(any(unix, windows)))]
        let _ = grace;
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.lifecycle.as_ref() {
            let is_group = self.is_process_group;
            if lifecycle.signal(is_group, libc::SIGTERM) {
                let lifecycle = std::sync::Arc::clone(lifecycle);
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(async move {
                        let deadline = tokio::time::Instant::now() + grace;
                        while tokio::time::Instant::now() < deadline {
                            if !lifecycle.is_alive(is_group) {
                                return;
                            }
                            tokio::time::sleep(SIGTERM_POLL).await;
                        }
                        if lifecycle.is_alive(is_group) {
                            lifecycle.signal(is_group, libc::SIGKILL);
                        }
                    });
                } else {
                    let _ = std::thread::Builder::new()
                        .name("cua-sigkill-escalate".into())
                        .spawn(move || {
                            let deadline = tokio::time::Instant::now() + grace;
                            while tokio::time::Instant::now() < deadline {
                                if !lifecycle.is_alive(is_group) {
                                    return;
                                }
                                std::thread::sleep(SIGTERM_POLL);
                            }
                            if lifecycle.is_alive(is_group) {
                                lifecycle.signal(is_group, libc::SIGKILL);
                            }
                        });
                }
            }
            return;
        }
        #[cfg(unix)]
        if let Some(pid) = self.pid
            && is_child_leader_unreaped(pid)
        {
            let is_group = self.is_process_group;
            let endpoint = self.daemon_endpoint.clone();
            let still_alive = |pid: u32, is_group: bool| -> bool {
                if !is_child_leader_unreaped(pid) {
                    return false;
                }
                if is_group {
                    process_group_alive(pid)
                } else {
                    is_child_pid_running(pid)
                }
            };
            signal_child(pid, is_group, libc::SIGTERM);
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    if let Some(ep) = endpoint.as_deref() {
                        send_daemon_shutdown(ep, grace.min(Duration::from_millis(50))).await;
                    }
                    let deadline = tokio::time::Instant::now() + grace;
                    while tokio::time::Instant::now() < deadline {
                        if !still_alive(pid, is_group) {
                            return;
                        }
                        tokio::time::sleep(SIGTERM_POLL).await;
                    }
                    if still_alive(pid, is_group) {
                        signal_child(pid, is_group, libc::SIGKILL);
                    }
                });
            } else {
                let _ = std::thread::Builder::new()
                    .name("cua-sigkill-escalate".into())
                    .spawn(move || {
                        let deadline = std::time::Instant::now() + grace;
                        while std::time::Instant::now() < deadline {
                            if !still_alive(pid, is_group) {
                                return;
                            }
                            std::thread::sleep(SIGTERM_POLL);
                        }
                        if still_alive(pid, is_group) {
                            signal_child(pid, is_group, libc::SIGKILL);
                        }
                    });
            }
        }
    }
}

struct EmbeddedDaemonClient {
    endpoint: String,
    liveness_stdin: std::sync::Arc<std::sync::Mutex<Option<tokio::process::ChildStdin>>>,
    child: std::sync::Arc<tokio::sync::Mutex<Option<tokio::process::Child>>>,
    closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    eof_tx: tokio::sync::watch::Sender<bool>,
    eof_rx: tokio::sync::watch::Receiver<bool>,
}

impl Drop for EmbeddedDaemonClient {
    fn drop(&mut self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = self.eof_tx.send_replace(true);
        let _ = self
            .liveness_stdin
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        #[cfg(unix)]
        remove_socket_if_socket(Path::new(&self.endpoint));
    }
}

enum DriverBackend {
    McpStdio(RunningService<RoleClient, ()>),
    EmbeddedDaemon(EmbeddedDaemonClient),
}

/// A running driver. Dropping it kills the child; [CuaDriver::shutdown] closes it cleanly.
pub struct CuaDriver {
    backend: DriverBackend,
    manifest: String,
    pid: Option<u32>,
    version: String,
    helper: Option<HelperHello>,
    abort_tx: tokio::sync::watch::Sender<bool>,
    abort_rx: tokio::sync::watch::Receiver<bool>,
    #[cfg(not(target_os = "macos"))]
    transport_eof: Option<tokio::sync::watch::Receiver<bool>>,
    overlay_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    overlay_seq: std::sync::atomic::AtomicU64,
    overlay_acks: PendingOverlayAcks,
    _overlay_tasks: OverlayTaskGuard,
    /// The child's process group, ended with the driver (used on non-`macos_spawn` Unix paths;
    /// macOS `posix_spawn` helpers coordinate group kill + reaping exclusively through
    /// `child_lifecycle`).
    _group: Option<ProcessGroup>,
    #[cfg(target_os = "macos")]
    child_lifecycle: Option<std::sync::Arc<macos_spawn::ChildLifecycle>>,
    #[cfg(windows)]
    win_lifecycle: Option<std::sync::Arc<win_process::WinChildLifecycle>>,
    _active_helper: Option<ActiveHelperGuard>,
    shared_session: Option<super::helper::SharedHelperSessionLease>,
}

#[cfg(not(target_os = "macos"))]
// Report EOF before rmcp waits for its child cleanup, so in-flight calls can fence promptly.
struct EofTransport {
    inner: TokioChildProcess,
    eof: tokio::sync::watch::Sender<bool>,
}

#[cfg(not(target_os = "macos"))]
impl rmcp::transport::Transport<RoleClient> for EofTransport {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: rmcp::service::TxJsonRpcMessage<RoleClient>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.inner.send(item)
    }

    async fn receive(&mut self) -> Option<rmcp::service::RxJsonRpcMessage<RoleClient>> {
        let message = self.inner.receive().await;
        if message.is_none() {
            self.eof.send_replace(true);
        }
        message
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        self.inner.close().await
    }
}

/// A child started as the leader of its own process group: dropping this sends SIGKILL to the
/// whole group, so a helper's service and driver never outlive the host's handle on them.
pub struct ProcessGroup(pub u32);

impl ProcessGroup {
    /// Whether the group's leader is still this process's unreaped child (running or a zombie):
    /// only then can the group id not have been handed to another group. waitid with WNOWAIT
    /// reaps nothing; a leader already reaped answers ECHILD.
    pub fn leader_unreaped(&self) -> bool {
        #[cfg(unix)]
        {
            is_child_leader_unreaped(self.0)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        // Only while the leader is still ours (lane G P2): once it has been reaped and its group
        // is gone, the id may belong to an unrelated group, which must never be signalled.
        #[cfg(unix)]
        if self.leader_unreaped()
            && let Ok(pgid) = libc::pid_t::try_from(self.0)
        {
            // SAFETY: signals only the group whose leader is this host's unreaped child.
            unsafe {
                libc::killpg(pgid, libc::SIGKILL);
            }
        }
    }
}

impl CuaDriver {
    /// The wire transport backing this running driver.
    pub fn transport(&self) -> DriverTransport {
        match &self.backend {
            DriverBackend::McpStdio(_) => DriverTransport::McpStdio,
            DriverBackend::EmbeddedDaemon(_) => DriverTransport::EmbeddedDaemon,
        }
    }

    /// The macOS helper owns the native cursor when this driver was launched through it.
    pub fn helper_owns_overlay(&self) -> bool {
        self.helper.is_some()
    }

    /// Write `manifest_text` to the private state dir, start the driver and check its version.
    pub async fn start(launch: &DriverLaunch, manifest_text: &str) -> Result<Self, CuaError> {
        Self::start_with_callbacks(launch, manifest_text, None).await
    }

    /// Start the driver with an optional immediate emergency-stop callback wired to the helper's
    /// fd 3 overlay/safety channel (`{"personStop": ...}`).
    pub async fn start_with_callbacks(
        launch: &DriverLaunch,
        manifest_text: &str,
        on_emergency_stop: Option<EmergencyStopCallback>,
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks(
            launch,
            manifest_text,
            DriverCallbacks {
                on_emergency_stop,
                on_human_input: None,
            },
        )
        .await
    }

    /// Start the driver with an optional emergency-stop callback and allowlisted display-mask
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`).
    pub async fn start_with_options(
        launch: &DriverLaunch,
        manifest_text: &str,
        on_emergency_stop: Option<EmergencyStopCallback>,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks_and_options(
            launch,
            manifest_text,
            DriverCallbacks {
                on_emergency_stop,
                on_human_input: None,
            },
            extra_env,
        )
        .await
    }

    /// Start the driver with fd 3 overlay/safety callbacks (`personStop`, `humanInput`, and
    /// overlay command `ack` tracking).
    pub async fn start_with_driver_callbacks(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
    ) -> Result<Self, CuaError> {
        Self::start_with_driver_callbacks_and_options(launch, manifest_text, callbacks, &[]).await
    }

    /// Start the driver with fd 3 overlay/safety callbacks and allowlisted display-mask
    /// environment entries (`CUA_DRIVER_ALLOWED_PIDS`, `CUA_DRIVER_EXCLUDED_BUNDLES`).
    ///
    /// Keeps `DriverTransport::McpStdio` by default for compatibility with existing engine callers;
    /// callers opting into direct embedded daemon transport pass [DriverTransport::EmbeddedDaemon]
    /// (or [DriverLaunch::default_transport]) to [CuaDriver::start_with_transport].
    pub async fn start_with_driver_callbacks_and_options(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_transport(
            launch,
            DriverTransport::McpStdio,
            manifest_text,
            callbacks,
            extra_env,
        )
        .await
    }

    /// Start the driver over an explicit [DriverTransport] (`McpStdio` for macOS `.app` helpers or
    /// `EmbeddedDaemon` for direct Windows/Linux/unpackaged macOS launches).
    pub async fn start_with_transport(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
    ) -> Result<Self, CuaError> {
        Self::start_with_transport_and_phase(
            launch,
            transport,
            manifest_text,
            callbacks,
            extra_env,
            None,
        )
        .await
    }

    /// Like [CuaDriver::start_with_transport], updating `phase` as startup progresses across
    /// `spawn` -> `endpoint_ready` -> `metadata` so external timeouts report the exact phase.
    pub async fn start_with_transport_and_phase(
        launch: &DriverLaunch,
        transport: DriverTransport,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
    ) -> Result<Self, CuaError> {
        if let Some(tracker) = phase {
            tracker.set(DriverStartupPhase::Spawn);
        }
        match transport {
            DriverTransport::McpStdio => {
                Self::start_mcp_stdio(launch, manifest_text, callbacks, extra_env, phase).await
            }
            DriverTransport::EmbeddedDaemon => {
                Self::start_embedded_daemon(launch, manifest_text, extra_env, phase).await
            }
        }
    }

    async fn start_embedded_daemon(
        launch: &DriverLaunch,
        manifest_text: &str,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
    ) -> Result<Self, CuaError> {
        if launch.helper.is_some() {
            return Err(CuaError::Start(
                "embedded daemon transport is only supported for direct driver launches".into(),
            ));
        }
        write_private(&launch.state_dir, MANIFEST_FILE, manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        let endpoint = prepare_daemon_endpoint(&launch.state_dir)
            .map_err(|e| CuaError::Start(format!("preparing embedded daemon endpoint: {e}")))?;
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut env = launch.environment_with_extra(std::env::vars(), extra_env);
        #[cfg(target_os = "linux")]
        {
            hydrate_linux_display_env_if_needed(&mut env).await;
            let gnome_major = super::permissions::probe_gnome_shell_major_for_env(&env);
            apply_linux_wayland_env(&mut env, gnome_major);
        }

        let mut command = tokio::process::Command::new(&launch.executable);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
        command
            .args([
                "serve",
                "--embedded",
                "--socket",
                &endpoint,
                "--parent-liveness-stdio",
            ])
            .env_clear()
            .envs(env)
            .current_dir(&launch.state_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = spawn_locked(|| command.spawn()).map_err(|e| {
            CuaError::Start(format!(
                "startup_phase={}: {}: {e}",
                DriverStartupPhase::Spawn.as_str(),
                launch.executable.display()
            ))
        })?;
        if let Some(tracker) = phase {
            tracker.set(DriverStartupPhase::EndpointReady);
        }
        let pid = child.id();
        let liveness_stdin = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
        let hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>> = Default::default();
        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_reader(stderr, hello);
        }

        #[cfg(windows)]
        let win_lifecycle = {
            let raw = child.raw_handle().ok_or_else(|| {
                let _ = child.start_kill();
                CuaError::Start("spawned Windows driver has no process handle".into())
            })?;
            match win_process::WinChildLifecycle::attach_raw_handle(
                raw,
                liveness_stdin.clone(),
                Some(endpoint.clone()),
            ) {
                Ok(lc) => Some(lc),
                Err(e) => {
                    let _ = child.start_kill();
                    return Err(CuaError::Start(format!(
                        "assigning Windows driver to Job Object: {e}"
                    )));
                }
            }
        };

        let group = {
            #[cfg(unix)]
            {
                pid.map(ProcessGroup)
            }
            #[cfg(not(unix))]
            {
                None
            }
        };

        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);
        let child_slot = std::sync::Arc::new(tokio::sync::Mutex::new(Some(child)));

        // Fail-closed metadata handshake before any tool call is allowed.
        let start_timeout = daemon_start_timeout();
        let handshake_deadline = tokio::time::Instant::now() + start_timeout;
        let metadata_req = DaemonRequest {
            method: "metadata".into(),
            name: None,
            args: None,
            session_id: None,
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        // Only Unix can see the socket file appear; the Windows named pipe has no file to probe.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut endpoint_ready = false;
        let metadata = loop {
            #[cfg(unix)]
            if !endpoint_ready && std::fs::symlink_metadata(Path::new(&endpoint)).is_ok() {
                endpoint_ready = true;
                if let Some(tracker) = phase {
                    tracker.set(DriverStartupPhase::Metadata);
                }
            }
            {
                let mut guard = child_slot.lock().await;
                if let Some(c) = guard.as_mut()
                    && let Ok(Some(status)) = c.try_wait()
                {
                    let _ = eof_tx.send_replace(true);
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    let current_phase = if endpoint_ready {
                        DriverStartupPhase::Metadata
                    } else {
                        DriverStartupPhase::EndpointReady
                    };
                    return Err(CuaError::Start(format!(
                        "startup_phase={}: embedded daemon exited before metadata handshake ({status})",
                        current_phase.as_str()
                    )));
                }
            }
            let remaining =
                handshake_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                drop(liveness_stdin);
                drop(group);
                #[cfg(windows)]
                if let Some(lc) = win_lifecycle.as_ref() {
                    lc.terminate_job();
                }
                #[cfg(unix)]
                remove_socket_if_socket(Path::new(&endpoint));
                let current_phase = if endpoint_ready {
                    DriverStartupPhase::Metadata
                } else {
                    DriverStartupPhase::EndpointReady
                };
                return Err(CuaError::Start(format!(
                    "startup_phase={}: embedded daemon did not answer metadata within {}s",
                    current_phase.as_str(),
                    start_timeout.as_secs()
                )));
            }
            let attempt_deadline =
                tokio::time::Instant::now() + remaining.min(Duration::from_millis(250));
            match daemon_exchange_raw_with_phase(&endpoint, &metadata_req, attempt_deadline, phase)
                .await
            {
                Ok(resp) if resp.ok => {
                    if !endpoint_ready && let Some(tracker) = phase {
                        tracker.set(DriverStartupPhase::Metadata);
                    }
                    let Some(result) = resp.result else {
                        drop(liveness_stdin);
                        drop(group);
                        #[cfg(windows)]
                        if let Some(lc) = win_lifecycle.as_ref() {
                            lc.terminate_job();
                        }
                        #[cfg(unix)]
                        remove_socket_if_socket(Path::new(&endpoint));
                        return Err(CuaError::Start(
                            "embedded daemon metadata response omitted result".into(),
                        ));
                    };
                    match serde_json::from_value::<DaemonMetadata>(result) {
                        Ok(meta) => break meta,
                        Err(e) => {
                            drop(liveness_stdin);
                            drop(group);
                            #[cfg(windows)]
                            if let Some(lc) = win_lifecycle.as_ref() {
                                lc.terminate_job();
                            }
                            #[cfg(unix)]
                            remove_socket_if_socket(Path::new(&endpoint));
                            return Err(CuaError::Start(format!(
                                "invalid embedded daemon metadata payload: {e}"
                            )));
                        }
                    }
                }
                Ok(resp) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start(format!(
                        "embedded daemon metadata request failed: {}",
                        resp.error.unwrap_or_else(|| "unknown error".into())
                    )));
                }
                Err(DaemonExchangeError::Transport(_) | DaemonExchangeError::TimedOut) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(DaemonExchangeError::Protocol(reason)) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start(format!(
                        "embedded daemon metadata protocol error: {reason}"
                    )));
                }
                Err(DaemonExchangeError::Aborted) => {
                    drop(liveness_stdin);
                    drop(group);
                    #[cfg(windows)]
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    #[cfg(unix)]
                    remove_socket_if_socket(Path::new(&endpoint));
                    return Err(CuaError::Start("embedded daemon startup aborted".into()));
                }
            }
        };

        let driver = Self {
            backend: DriverBackend::EmbeddedDaemon(EmbeddedDaemonClient {
                endpoint,
                liveness_stdin,
                child: child_slot,
                closed: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                eof_tx,
                eof_rx,
            }),
            manifest: manifest_text.to_owned(),
            pid,
            version: metadata.driver_version.clone(),
            helper: None,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: None,
            overlay_tx: None,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks: Default::default(),
            _overlay_tasks: OverlayTaskGuard(Vec::new()),
            _group: group,
            #[cfg(target_os = "macos")]
            child_lifecycle: None,
            #[cfg(windows)]
            win_lifecycle,
            _active_helper: None,
            shared_session: None,
        };

        if !metadata.embedded {
            driver.shutdown().await;
            return Err(CuaError::Start(
                "computer use daemon reported embedded=false; refusing non-embedded daemon".into(),
            ));
        }
        if metadata.driver_version != pin::DRIVER_VERSION {
            let got = metadata.driver_version;
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }

    async fn start_mcp_stdio(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        phase: Option<&StartupPhaseTracker>,
    ) -> Result<Self, CuaError> {
        let DriverCallbacks {
            on_emergency_stop,
            on_human_input,
        } = callbacks;
        write_private(&launch.state_dir, MANIFEST_FILE, manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut env = launch.environment_with_extra(std::env::vars(), extra_env);
        #[cfg(target_os = "linux")]
        {
            hydrate_linux_display_env_if_needed(&mut env).await;
            let gnome_major = super::permissions::probe_gnome_shell_major_for_env(&env);
            apply_linux_wayland_env(&mut env, gnome_major);
        }
        let _active_helper = launch
            .helper
            .as_ref()
            .map(|h| ActiveHelperGuard::acquire(Some(h)));
        let hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>> = Default::default();
        let overlay_acks: PendingOverlayAcks = Default::default();

        #[cfg(target_os = "macos")]
        let (pid, child_lifecycle, overlay_tx, overlay_tasks, client) = if launch.helper.is_some() {
            let manifest_path = launch.manifest_path();
            let fd_arg = OVERLAY_CHILD_FD.to_string();
            let args: Vec<&std::ffi::OsStr> = vec![
                std::ffi::OsStr::new("--mcp"),
                std::ffi::OsStr::new("--capability-manifest"),
                manifest_path.as_os_str(),
                std::ffi::OsStr::new(OVERLAY_FD_ARG),
                std::ffi::OsStr::new(&fd_arg),
            ];
            let spawned =
                macos_spawn::spawn_helper(&launch.executable, &args, &env, &launch.state_dir)
                    .map_err(|e| {
                        CuaError::Start(format!("{}: {e}", launch.executable.display()))
                    })?;
            let pid = spawned.transport.id();
            let lifecycle = spawned.transport.lifecycle();
            let (overlay_tx, overlay_tasks) = attach_overlay_channel(
                spawned.overlay_host,
                on_emergency_stop,
                on_human_input,
                &overlay_acks,
            );
            spawn_stderr_reader(spawned.stderr, hello.clone());
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(spawned.transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, Some(lifecycle), overlay_tx, overlay_tasks, client)
        } else {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            command
                .args(["mcp", "--direct", "--embedded"])
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true)
                .process_group(0);
            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ().serve(transport).await.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=metadata: MCP initialize failed: {e}"
                ))
            })?;
            (pid, None, None, OverlayTaskGuard(Vec::new()), client)
        };

        #[cfg(all(not(target_os = "macos"), windows))]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof, win_lifecycle) = {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
            } else {
                command.args(["mcp", "--direct", "--embedded"]);
            }
            command
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true);
            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let (transport, stderr) = spawn_locked(|| builder.spawn()).map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            // WL-107: Attach the Windows Job Object immediately after spawn (BEFORE MCP
            // initialize) so a handshake timeout or failure never leaks an orphaned process tree.
            let win_lifecycle = match pid {
                Some(child_pid) => match win_process::WinChildLifecycle::attach_pid(
                    child_pid,
                    std::sync::Arc::new(std::sync::Mutex::new(None)),
                    None,
                ) {
                    Ok(lc) => Some(lc),
                    Err(e) => {
                        drop(transport);
                        return Err(CuaError::Start(format!(
                            "assigning Windows driver to Job Object: {e}"
                        )));
                    }
                },
                None => None,
            };
            let _ = (on_emergency_stop, on_human_input);
            let (overlay_tx, overlay_tasks) = (None, OverlayTaskGuard(Vec::new()));
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await
                .map_err(|e| {
                    if let Some(lc) = win_lifecycle.as_ref() {
                        lc.terminate_job();
                    }
                    CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {e}"
                    ))
                })?;
            (
                pid,
                overlay_tx,
                overlay_tasks,
                client,
                transport_eof,
                win_lifecycle,
            )
        };

        #[cfg(all(not(target_os = "macos"), not(windows)))]
        let (pid, overlay_tx, overlay_tasks, client, transport_eof) = {
            let mut command = tokio::process::Command::new(&launch.executable);
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
            if launch.helper.is_some() {
                command
                    .arg("--mcp")
                    .arg("--capability-manifest")
                    .arg(launch.manifest_path());
                #[cfg(unix)]
                command
                    .arg(OVERLAY_FD_ARG)
                    .arg(OVERLAY_CHILD_FD.to_string());
            } else {
                command.args(["mcp", "--direct", "--embedded"]);
            }
            command
                .env_clear()
                .envs(env)
                .current_dir(&launch.state_dir)
                .kill_on_drop(true);
            #[cfg(unix)]
            command.process_group(0);

            #[cfg(unix)]
            let mut overlay_host: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            let mut overlay_child: Option<std::os::unix::net::UnixStream> = None;
            #[cfg(unix)]
            if launch.helper.is_some() {
                let (host_stream, child_stream) = overlay_channel_pair()
                    .map_err(|e| CuaError::Start(format!("overlay channel socketpair: {e}")))?;
                host_stream
                    .set_nonblocking(true)
                    .map_err(|e| CuaError::Start(format!("overlay channel nonblocking: {e}")))?;
                let child_fd = std::os::unix::io::AsRawFd::as_raw_fd(&child_stream);
                // Non-macOS Unix (test-only helper path; real macOS helpers use `macos_spawn`
                // above without `pre_exec`): bind `child_fd` onto fd 3 in the child only so
                // `FD_CLOEXEC` is never cleared in the parent process.
                // SAFETY: pre_exec runs in the forked child before exec; only async-signal-safe
                // libc functions (dup2, fcntl) are invoked.
                unsafe {
                    command.pre_exec(move || {
                        if child_fd != OVERLAY_CHILD_FD
                            && libc::dup2(child_fd, OVERLAY_CHILD_FD) < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        let flags = libc::fcntl(OVERLAY_CHILD_FD, libc::F_GETFD);
                        if flags < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::fcntl(OVERLAY_CHILD_FD, libc::F_SETFD, flags & !libc::FD_CLOEXEC)
                            < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                overlay_host = Some(host_stream);
                overlay_child = Some(child_stream);
            }

            let builder = TokioChildProcess::builder(command).stderr(Stdio::piped());
            let spawned = spawn_locked(|| builder.spawn());
            #[cfg(unix)]
            drop(overlay_child);
            let (transport, stderr) = spawned.map_err(|e| {
                CuaError::Start(format!(
                    "startup_phase=spawn: {}: {e}",
                    launch.executable.display()
                ))
            })?;
            let pid = transport.id();
            #[cfg(unix)]
            let (overlay_tx, overlay_tasks) = match overlay_host {
                Some(host_stream) => attach_overlay_channel(
                    host_stream,
                    on_emergency_stop,
                    on_human_input,
                    &overlay_acks,
                ),
                None => (None, OverlayTaskGuard(Vec::new())),
            };
            #[cfg(not(unix))]
            let (overlay_tx, overlay_tasks) = {
                let _ = (on_emergency_stop, on_human_input);
                (None, OverlayTaskGuard(Vec::new()))
            };
            if let Some(stderr) = stderr {
                spawn_stderr_reader(stderr, hello.clone());
            }
            let (eof, transport_eof) = tokio::sync::watch::channel(false);
            if let Some(tracker) = phase {
                tracker.set(DriverStartupPhase::Metadata);
            }
            let client = ()
                .serve(EofTransport {
                    inner: transport,
                    eof,
                })
                .await
                .map_err(|e| {
                    CuaError::Start(format!(
                        "startup_phase=metadata: MCP initialize failed: {e}"
                    ))
                })?;
            (pid, overlay_tx, overlay_tasks, client, transport_eof)
        };

        #[cfg(target_os = "macos")]
        let group = if child_lifecycle.is_some() {
            None
        } else {
            pid.map(ProcessGroup)
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let group = pid.map(ProcessGroup);
        #[cfg(not(unix))]
        let group: Option<ProcessGroup> = None;

        let version = client
            .peer_info()
            .and_then(|info| info.server_info.as_ref().map(|i| i.version.clone()))
            .unwrap_or_default();
        let helper = match &launch.helper {
            None => None,
            Some(app) => {
                let waited = tokio::time::Instant::now() + HELLO_WAIT;
                let seen = loop {
                    let seen = hello.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    if seen.is_some() || tokio::time::Instant::now() >= waited {
                        break seen;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                };
                match seen {
                    Some(h) if h.bundle_id == app.bundle_id => {
                        // GOAT 2 never runs an older helper generation (owner 2026-12-05): its
                        // overlay acks lack `ok` (every screenshot fails closed) and it cannot
                        // serve private live frames.
                        if let Err(why) = super::helper::require_goat2_helper_features(&h) {
                            drop(overlay_tasks);
                            let _ = client.cancel().await;
                            return Err(CuaError::Start(why));
                        }
                        Some(h)
                    }
                    other => {
                        drop(overlay_tasks);
                        let _ = client.cancel().await;
                        return Err(CuaError::Start(format!(
                            "the computer use helper did not identify itself as {} ({other:?})",
                            app.bundle_id
                        )));
                    }
                }
            }
        };
        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let driver = Self {
            backend: DriverBackend::McpStdio(client),
            manifest: manifest_text.to_owned(),
            pid,
            version,
            helper,
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: Some(transport_eof),
            overlay_tx,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks,
            _overlay_tasks: overlay_tasks,
            _group: group,
            #[cfg(target_os = "macos")]
            child_lifecycle,
            #[cfg(windows)]
            win_lifecycle,
            _active_helper,
            shared_session: None,
        };
        if driver.version != pin::DRIVER_VERSION {
            let got = driver.version.clone();
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }

    /// Starts a driver session multiplexed over a shared `GOAT Computer Use.app` service via
    /// `openSession` + per-session `"mcp"` and `"overlay"` Unix socket channels (`DF-106`),
    /// sharing one helper service process across concurrent sessions instead of spawning a new
    /// helper app per session.
    #[cfg(unix)]
    pub async fn start_shared_helper_session(
        launch: &DriverLaunch,
        manifest_text: &str,
        callbacks: DriverCallbacks,
        extra_env: &[(String, String)],
        manager: &super::helper::HelperServiceManager,
    ) -> Result<Self, CuaError> {
        let Some(helper_app) = launch.helper.as_ref() else {
            return Err(CuaError::Start(
                "shared helper session requires a configured helper app".into(),
            ));
        };
        let DriverCallbacks {
            on_emergency_stop,
            on_human_input,
        } = callbacks;
        let manifest_path = write_private(&launch.state_dir, MANIFEST_FILE, manifest_text)
            .map_err(|e| CuaError::Start(format!("writing the capability manifest: {e}")))?;
        let active_helper = ActiveHelperGuard::acquire(Some(helper_app));
        let lease = manager
            .open_agent_session(helper_app, &manifest_path, extra_env)
            .await
            .map_err(CuaError::Start)?;
        let descriptor = lease.descriptor().clone();
        let (mcp_stream, mcp_info) =
            super::helper::attach_session_channel(&descriptor, "mcp", Duration::from_secs(5))
                .await
                .map_err(CuaError::Start)?;

        let overlay_acks: PendingOverlayAcks = Default::default();
        let (overlay_tx, overlay_tasks) = match super::helper::attach_session_channel(
            &descriptor,
            "overlay",
            Duration::from_secs(2),
        )
        .await
        {
            Ok((overlay_stream, _)) => attach_overlay_tokio_stream(
                overlay_stream,
                on_emergency_stop,
                on_human_input,
                &overlay_acks,
            ),
            Err(err) => {
                tracing::debug!(
                    target: "goat2_host::cua::driver",
                    "shared helper session overlay attach skipped: {err}"
                );
                (None, OverlayTaskGuard(Vec::new()))
            }
        };

        let (read_half, write_half) = tokio::io::split(mcp_stream);
        let client = ().serve((read_half, write_half)).await.map_err(|e| {
            CuaError::Start(format!(
                "startup_phase=metadata: shared session MCP initialize failed: {e}"
            ))
        })?;
        let version = client
            .peer_info()
            .and_then(|info| info.server_info.as_ref().map(|i| i.version.clone()))
            .unwrap_or_default();
        let helper_hello = HelperHello {
            pid: mcp_info.service_pid,
            bundle_id: mcp_info
                .bundle_id
                .unwrap_or_else(|| descriptor.bundle_id.clone()),
            features: descriptor.features.clone(),
        };
        if let Err(why) = super::helper::require_goat2_helper_features(&helper_hello) {
            drop(overlay_tasks);
            let _ = client.cancel().await;
            lease.close().await;
            return Err(CuaError::Start(why));
        }

        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);
        let driver = Self {
            backend: DriverBackend::McpStdio(client),
            manifest: manifest_text.to_owned(),
            pid: mcp_info.driver_pid,
            version,
            helper: Some(helper_hello),
            abort_tx,
            abort_rx,
            #[cfg(not(target_os = "macos"))]
            transport_eof: None,
            overlay_tx,
            overlay_seq: std::sync::atomic::AtomicU64::new(0),
            overlay_acks,
            _overlay_tasks: overlay_tasks,
            _group: None,
            #[cfg(target_os = "macos")]
            child_lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            _active_helper: Some(active_helper),
            shared_session: Some(lease),
        };
        if driver.version != pin::DRIVER_VERSION {
            let got = driver.version.clone();
            driver.shutdown().await;
            return Err(CuaError::Version { got });
        }
        Ok(driver)
    }

    /// Creates a lock-free kill handle for immediately aborting calls and stopping this driver.
    pub fn kill_handle(&self) -> DriverKillHandle {
        #[cfg(target_os = "macos")]
        let is_process_group = self.child_lifecycle.is_some() || self._group.is_some();
        #[cfg(not(target_os = "macos"))]
        let is_process_group = self._group.is_some();
        let (cancel_token, daemon_liveness_stdin, daemon_endpoint) = match &self.backend {
            DriverBackend::McpStdio(client) => (Some(client.cancellation_token()), None, None),
            DriverBackend::EmbeddedDaemon(daemon) => (
                None,
                Some(daemon.liveness_stdin.clone()),
                Some(daemon.endpoint.clone()),
            ),
        };
        DriverKillHandle {
            cancel_token,
            pid: self.pid,
            is_process_group,
            #[cfg(target_os = "macos")]
            lifecycle: self.child_lifecycle.clone(),
            #[cfg(windows)]
            win_lifecycle: self.win_lifecycle.clone(),
            daemon_liveness_stdin,
            daemon_endpoint,
            abort_tx: self.abort_tx.clone(),
            overlay_tx: self.overlay_tx.clone(),
            shared_session_handle: self
                .shared_session
                .as_ref()
                .map(super::helper::SharedHelperSessionLease::control_handle),
        }
    }

    /// Sends a native overlay command JSON line (`{"seq": N, "command": <command>}\n`) to the
    /// helper over fd 3. Returns `true` when queued on an active overlay channel.
    pub fn send_overlay(&self, command: Value) -> bool {
        let Some(tx) = self.overlay_tx.as_ref() else {
            return false;
        };
        let seq = self
            .overlay_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let payload = serde_json::json!({
            "seq": seq,
            "command": command,
        });
        tx.send(format!("{payload}\n")).is_ok()
    }

    /// Synchronously enqueues an overlay command on fd 3 and registers its ack waiter so callers
    /// can hold an ordering lock while pushing onto the FIFO channel and await the ack outside it.
    pub fn enqueue_overlay_wait(&self, command: Value) -> PendingOverlayWait {
        let Some(tx) = self.overlay_tx.as_ref() else {
            // L3b fail-closed: a helper-backed driver whose fd 3 channel is gone reports
            // ChannelClosed (the overlay may still be on screen); only a driver without a helper
            // overlay at all reports NoChannel.
            let outcome = if self.helper.is_some() {
                OverlayHideOutcome::ChannelClosed
            } else {
                OverlayHideOutcome::NoChannel
            };
            return PendingOverlayWait {
                acks: self.overlay_acks.clone(),
                seq: 0,
                rx: None,
                immediate: Some(outcome),
            };
        };
        let seq = self
            .overlay_seq
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        self.overlay_acks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(seq, ack_tx);
        let payload = serde_json::json!({
            "seq": seq,
            "command": command,
        });
        if tx.send(format!("{payload}\n")).is_err() {
            self.overlay_acks
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&seq);
            return PendingOverlayWait {
                acks: self.overlay_acks.clone(),
                seq,
                rx: None,
                immediate: Some(OverlayHideOutcome::ChannelClosed),
            };
        }
        PendingOverlayWait {
            acks: self.overlay_acks.clone(),
            seq,
            rx: Some(ack_rx),
            immediate: None,
        }
    }

    /// Sends a native overlay command JSON line (`{"seq": N, "command": <command>}\n`) to the
    /// helper over fd 3 and waits up to `timeout` for the matching `{"ack": N, ...}` reply.
    pub async fn send_overlay_and_wait(
        &self,
        command: Value,
        timeout: Duration,
    ) -> OverlayHideOutcome {
        self.enqueue_overlay_wait(command).wait(timeout).await
    }

    /// True when the child process is still running (neither exited/zombie nor reaped).
    pub fn is_child_running(&self) -> bool {
        if let Some(shared) = self.shared_session.as_ref() {
            return shared.is_alive();
        }
        #[cfg(target_os = "macos")]
        if let Some(lifecycle) = self.child_lifecycle.as_ref() {
            return lifecycle.is_running();
        }
        #[cfg(windows)]
        if let Some(win_lifecycle) = self.win_lifecycle.as_ref() {
            return win_lifecycle.is_alive();
        }
        #[cfg(unix)]
        {
            self.pid.is_some_and(is_child_pid_running)
        }
        // Without a Job Object lifecycle there is no handle to poll; report not running, as `is_alive` does.
        #[cfg(windows)]
        {
            false
        }
        #[cfg(not(any(unix, windows)))]
        {
            self.pid.is_some()
        }
    }

    /// True when the driver transport or child process is dead/closed/aborted.
    pub fn is_connection_lost(&self) -> bool {
        #[cfg(not(target_os = "macos"))]
        if self.transport_eof.as_ref().is_some_and(|rx| *rx.borrow()) {
            return true;
        }
        #[cfg(target_os = "macos")]
        if self
            .child_lifecycle
            .as_ref()
            .is_some_and(|lifecycle| lifecycle.is_transport_eof())
        {
            return true;
        }
        let backend_closed = match &self.backend {
            DriverBackend::McpStdio(client) => client.is_transport_closed() || client.is_closed(),
            DriverBackend::EmbeddedDaemon(daemon) => {
                daemon.closed.load(std::sync::atomic::Ordering::Acquire) || *daemon.eof_rx.borrow()
            }
        };
        backend_closed || *self.abort_rx.borrow() || !self.is_child_running()
    }

    /// Sends the embedded daemon's `turn_ended` lifecycle RPC (`stop` | `interrupt` |
    /// `subagent_stop`) to release held inputs, focus leases, and cursor overlays deterministically.
    ///
    /// On `DriverTransport::McpStdio`, returns `Ok(None)` as a clean no-op.
    pub async fn send_turn_ended(
        &self,
        session_id: &str,
        turn_id: &str,
        reason: TurnEndReason,
        timeout: Duration,
    ) -> Result<Option<TurnEndedOutcome>, CuaError> {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return Ok(None);
        };
        if session_id.trim().is_empty() || turn_id.trim().is_empty() {
            return Err(CuaError::Invalid {
                tool: "turn_ended".into(),
                reason: "session_id and turn_id must be non-empty".into(),
            });
        }
        let req = DaemonRequest {
            method: "turn_ended".into(),
            name: None,
            args: Some(serde_json::json!({
                "session_id": session_id,
                "turn_id": turn_id,
                "reason": reason,
            })),
            session_id: Some(session_id.to_owned()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + timeout;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        let resp = daemon_exchange_cancellable(
            &daemon.endpoint,
            &req,
            deadline,
            &mut abort_rx,
            &mut eof_rx,
        )
        .await
        .map_err(|err| CuaError::Unverifiable {
            tool: "turn_ended".into(),
            reason: format!("{err:?}"),
        })?;
        if !resp.ok {
            return Err(CuaError::Tool {
                tool: "turn_ended".into(),
                code: None,
                message: resp.error.unwrap_or_else(|| "turn_ended failed".into()),
                structured: None,
            });
        }
        let result = resp.result.ok_or_else(|| CuaError::Protocol {
            tool: "turn_ended".into(),
            reason: "turn_ended response omitted result".into(),
        })?;
        let outcome =
            serde_json::from_value::<TurnEndedOutcome>(result).map_err(|e| CuaError::Protocol {
                tool: "turn_ended".into(),
                reason: e.to_string(),
            })?;
        Ok(Some(outcome))
    }

    /// Streams one monotonic [HostCursorFrame] over `host_cursor_frame` on `EmbeddedDaemon`.
    ///
    /// On `McpStdio` (macOS `.app` helper, which uses fd-3 overlay commands), or on invalid
    /// non-finite coordinates / transport failure, returns [FrameOutcome::NotDelivered].
    pub async fn send_host_cursor_frame(&self, frame: &HostCursorFrame) -> FrameOutcome {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return FrameOutcome::NotDelivered;
        };
        if !frame.is_valid() {
            return FrameOutcome::NotDelivered;
        }
        let Ok(args) = serde_json::to_value(frame) else {
            return FrameOutcome::NotDelivered;
        };
        let req = DaemonRequest {
            method: "host_cursor_frame".into(),
            name: None,
            args: Some(args),
            session_id: Some(frame.key.clone()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + DAEMON_CONTROL_TIMEOUT;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        let Ok(resp) = daemon_exchange_cancellable(
            &daemon.endpoint,
            &req,
            deadline,
            &mut abort_rx,
            &mut eof_rx,
        )
        .await
        else {
            return FrameOutcome::NotDelivered;
        };
        if !resp.ok {
            return FrameOutcome::NotDelivered;
        }
        let Some(result) = resp.result else {
            return FrameOutcome::Applied;
        };
        match result.get("outcome").and_then(Value::as_str) {
            Some("applied") | None => FrameOutcome::Applied,
            Some("stale") => FrameOutcome::Stale,
            Some("not_delivered") | Some(_) => FrameOutcome::NotDelivered,
        }
    }

    /// Releases host-driven cursor tracking for `key` over `host_cursor_forget` on
    /// `EmbeddedDaemon`. Clean no-op (`false`) on `McpStdio`.
    pub async fn send_host_cursor_forget(&self, key: &str) -> bool {
        let DriverBackend::EmbeddedDaemon(daemon) = &self.backend else {
            return false;
        };
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return false;
        }
        let req = DaemonRequest {
            method: "host_cursor_forget".into(),
            name: None,
            args: Some(serde_json::json!({ "key": trimmed })),
            session_id: Some(trimmed.to_owned()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let deadline = tokio::time::Instant::now() + DAEMON_CONTROL_TIMEOUT;
        let mut abort_rx = self.abort_rx.clone();
        let mut eof_rx = daemon.eof_rx.clone();
        daemon_exchange_cancellable(&daemon.endpoint, &req, deadline, &mut abort_rx, &mut eof_rx)
            .await
            .is_ok_and(|resp| resp.ok)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The helper service that holds the grants, when the driver runs through one.
    pub fn helper(&self) -> Option<&HelperHello> {
        self.helper.as_ref()
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// One typed call: the contract's tool name, input validation and output record.
    pub async fn call<I: ToolInput, O: ToolOutput>(&self, input: &I) -> Result<O, CuaError> {
        input.validate().map_err(|reason| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason,
        })?;
        let args = serde_json::to_value(input).map_err(|e| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason: e.to_string(),
        })?;
        self.call_raw(I::TOOL_NAME, args).await?.typed()
    }

    /// [CuaDriver::call] that also returns the answer's images (get_window_state with
    /// `include_screenshot`, zoom): the typed record and the pictures it describes.
    pub async fn call_with_images<I: ToolInput, O: ToolOutput>(
        &self,
        input: &I,
    ) -> Result<(O, Vec<ToolImage>), CuaError> {
        input.validate().map_err(|reason| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason,
        })?;
        let args = serde_json::to_value(input).map_err(|e| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason: e.to_string(),
        })?;
        let mut reply = self.call_raw(I::TOOL_NAME, args).await?;
        let images = std::mem::take(&mut reply.images);
        Ok((reply.typed()?, images))
    }

    /// A tool outside the contract's typed slice (`check_permissions`, `launch_app`, ...).
    /// Refused here, before anything is sent, when the manifest does not allow it.
    pub async fn call_raw(&self, tool: &str, args: Value) -> Result<ToolReply, CuaError> {
        if !manifest::manifest_allows_tool(&self.manifest, tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        if tool == "menu_bar_extras" && !is_menu_bar_extras_read_only(&args) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let Value::Object(arguments) = args else {
            return Err(CuaError::Invalid {
                tool: tool.into(),
                reason: "arguments must be a JSON object".into(),
            });
        };
        match &self.backend {
            DriverBackend::McpStdio(client) => {
                let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
                let result =
                    match tokio::time::timeout(CALL_TIMEOUT, client.call_tool(params)).await {
                        Ok(Ok(result)) => result,
                        Ok(Err(e)) => {
                            return Err(CuaError::Unverifiable {
                                tool: tool.into(),
                                reason: e.to_string(),
                            });
                        }
                        Err(_) => {
                            return Err(CuaError::Unverifiable {
                                tool: tool.into(),
                                reason: format!("no answer within {}s", CALL_TIMEOUT.as_secs()),
                            });
                        }
                    };
                let content = serde_json::to_value(&result.content).unwrap_or(Value::Null);
                reply_from_parts(
                    tool,
                    content,
                    result.structured_content,
                    result.is_error == Some(true),
                )
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                let session_id = arguments
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| HOST_CURSOR_SESSION.to_owned());
                let req = DaemonRequest {
                    method: "call".into(),
                    name: Some(tool.to_owned()),
                    args: Some(Value::Object(arguments)),
                    session_id: Some(session_id),
                    observation_origin: Some(DaemonObservationOrigin::Direct),
                };
                let deadline = tokio::time::Instant::now() + CALL_TIMEOUT;
                let mut abort_rx = self.abort_rx.clone();
                let mut eof_rx = daemon.eof_rx.clone();
                let resp = daemon_exchange_cancellable(
                    &daemon.endpoint,
                    &req,
                    deadline,
                    &mut abort_rx,
                    &mut eof_rx,
                )
                .await
                .map_err(|err| match err {
                    DaemonExchangeError::TimedOut => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason: format!("no answer within {}s", CALL_TIMEOUT.as_secs()),
                    },
                    DaemonExchangeError::Aborted => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason: "driver stopped".into(),
                    },
                    DaemonExchangeError::Transport(reason)
                    | DaemonExchangeError::Protocol(reason) => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason,
                    },
                })?;
                if !resp.ok {
                    return Err(CuaError::Tool {
                        tool: tool.into(),
                        code: None,
                        message: resp.error.unwrap_or_else(|| "daemon call failed".into()),
                        structured: None,
                    });
                }
                let result = resp.result.unwrap_or(Value::Null);
                let content = result.get("content").cloned().unwrap_or(Value::Null);
                let structured = result.get("structuredContent").cloned();
                let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
                reply_from_parts(tool, content, structured, is_error)
            }
        }
    }

    /// Close the driver cleanly and wait for it to exit. If `kill_now()` already triggered
    /// graceful shutdown, wait up to the grace window for the child to exit cleanly
    /// (`HeldJournal::drop`) before forcing termination.
    ///
    /// For directly-owned OS process/group handles (`has_process_handle() == true`), returns `true`
    /// once the child process/group is positively confirmed not alive after bounded `client.cancel`
    /// and escalation through `SIGTERM -> SIGKILL`. For shared helper sessions and handle-less
    /// transports, returns `true` ONLY when transport shutdown succeeded (`cancel_ok`) AND the
    /// session is no longer alive.
    pub async fn shutdown(self) -> bool {
        if *self.abort_rx.borrow() && self.is_child_running() {
            let deadline = tokio::time::Instant::now() + SIGTERM_GRACE;
            while tokio::time::Instant::now() < deadline && self.is_child_running() {
                tokio::time::sleep(SIGTERM_POLL).await;
            }
        }
        let mut kill = self.kill_handle();
        let cancel_ok = match self.backend {
            DriverBackend::McpStdio(client) => {
                match tokio::time::timeout(MCP_CANCEL_GRACE, client.cancel()).await {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) => {
                        tracing::warn!("cua-driver shutdown: {e}");
                        false
                    }
                    Err(_) => {
                        tracing::warn!(
                            "cua-driver shutdown: client.cancel() exceeded {}ms grace; escalating to process termination",
                            MCP_CANCEL_GRACE.as_millis()
                        );
                        false
                    }
                }
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                if !*self.abort_rx.borrow() {
                    send_daemon_shutdown(&daemon.endpoint, DAEMON_CONTROL_TIMEOUT).await;
                }
                daemon
                    .closed
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = daemon.eof_tx.send_replace(true);
                let _ = daemon
                    .liveness_stdin
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                let wait_deadline = tokio::time::Instant::now() + SIGTERM_GRACE;
                let mut child_guard = daemon.child.lock().await;
                if let Some(child) = child_guard.as_mut() {
                    let _ = tokio::time::timeout_at(wait_deadline, child.wait()).await;
                    if child.try_wait().ok().flatten().is_none() {
                        #[cfg(windows)]
                        if let Some(lc) = self.win_lifecycle.as_ref() {
                            lc.terminate_job();
                        }
                        let _ = child.start_kill();
                        let _ =
                            tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
                    }
                }
                drop(child_guard);
                drop(daemon);
                true
            }
        };
        drop(self.overlay_tx);
        drop(self._overlay_tasks);
        if let Some(lease) = self.shared_session {
            lease.close().await;
        }
        drop(self._group);
        drop(self._active_helper);
        #[cfg(windows)]
        if kill.is_alive()
            && let Some(lc) = self.win_lifecycle.as_ref()
        {
            lc.terminate_job();
        }
        if kill.is_alive() {
            // Escalate through `kill_now()` (`SIGTERM` -> `SIGTERM_GRACE` -> `SIGKILL`) when a
            // wedged child ignored stdin EOF or survived initial teardown, and poll past the
            // escalation window so the OS reaps the process and releases `desktop-input.lock`.
            kill.kill_now();
            let deadline = tokio::time::Instant::now() + SIGTERM_GRACE + Duration::from_millis(300);
            while tokio::time::Instant::now() < deadline && kill.is_alive() {
                tokio::time::sleep(SIGTERM_POLL).await;
            }
        }
        if kill.has_process_handle() {
            !kill.is_alive()
        } else {
            cancel_ok && !kill.is_alive()
        }
    }
}

/// Maximum decoded size accepted for a computer-use screenshot image block (`25 MiB`, GOAT 1
/// `ComputerUseDriverReply.ts` `COMPUTER_USE_SCREENSHOT_MAX_BYTES`, `DF-408`).
pub const COMPUTER_USE_SCREENSHOT_MAX_BYTES: usize = 25 * 1024 * 1024;

const PNG_MAGIC: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const JPEG_MAGIC: &[u8] = &[0xFF, 0xD8, 0xFF];

/// Validates a driver MCP image block (`mimeType` + base64 `data`) BEFORE decoding the full payload
/// (`DF-408`, GOAT 1 `ComputerUseDriverReply.ts` `withheldReason`):
/// - MIME type must be `image/png` or `image/jpeg` (case-insensitive);
/// - `data` must be valid standard base64 with decoded size `<= 25 MiB`;
/// - Decoded leading bytes must match the declared PNG or JPEG magic bytes.
///
/// Returns `None` when the image may pass, or `Some(reason)` when it must be withheld.
pub fn withheld_screenshot_reason(mime_type: &str, data_base64: &str) -> Option<&'static str> {
    use base64::Engine as _;

    let (canonical_mime, expected_magic): (&'static str, &'static [u8]) =
        match mime_type.trim().to_ascii_lowercase().as_str() {
            "image/png" => ("image/png", PNG_MAGIC),
            "image/jpeg" => ("image/jpeg", JPEG_MAGIC),
            _ => return Some("it is not a PNG or JPEG image"),
        };

    let bytes = data_base64.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Some("its data is not base64");
    }
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let body = &bytes[..bytes.len() - padding];
    if !body
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
    {
        return Some("its data is not base64");
    }
    let decoded_len = (bytes.len() / 4).saturating_mul(3).saturating_sub(padding);
    if decoded_len > COMPUTER_USE_SCREENSHOT_MAX_BYTES {
        return Some("it is larger than 25 MiB");
    }
    // Decode only the first 16 base64 characters (12 bytes) to verify magic bytes in O(1).
    let head_end = bytes.len().min(16);
    let Ok(head) = base64::engine::general_purpose::STANDARD.decode(&bytes[..head_end]) else {
        return Some("its data is not base64");
    };
    if !head.starts_with(expected_magic) {
        return Some(if canonical_mime == "image/png" {
            "its bytes are not image/png"
        } else {
            "its bytes are not image/jpeg"
        });
    }
    None
}

/// Who holds macOS Automation consent on this host (GOAT 1 `ComputerUseAutomationRefusal.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationHolder {
    Helper,
    App,
}

impl AutomationHolder {
    fn as_wire(self) -> &'static str {
        match self {
            Self::Helper => "helper",
            Self::App => "app",
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            Self::Helper => "GOAT Computer Use",
            Self::App => "GOAT",
        }
    }
}

fn extract_automation_refusal_detail(
    structured: &serde_json::Map<String, Value>,
) -> Option<&'static str> {
    let map_code = |code: &str| match code {
        "automation_denied" => Some("automation_not_allowed"),
        "automation_timeout" => Some("automation_pending"),
        _ => None,
    };
    let nested = structured.get("refusal").and_then(Value::as_object);
    for candidate in [
        structured.get("code").and_then(Value::as_str),
        structured.get("cause").and_then(Value::as_str),
        nested.and_then(|r| r.get("code")).and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(detail) = map_code(candidate) {
            return Some(detail);
        }
    }
    if structured.get("code").and_then(Value::as_str) == Some("background_unavailable")
        && let Some(msg) = nested
            .and_then(|r| r.get("message"))
            .and_then(Value::as_str)
        && let Some(rest) = msg.split("scripting interface did not complete (").nth(1)
        && let Some((cause, _)) = rest.split_once(": ")
    {
        return map_code(cause);
    }
    None
}

/// Port of GOAT 1 `ComputerUseAutomationRefusal.ts` (`DF-408`): adds GOAT's typed refusal
/// (`automation_not_allowed` -> `permissionsNotGranted`, `automation_pending` ->
/// `permissionsPending`), `block`, and guidance note when the driver refused a call for macOS
/// Automation consent.
pub fn type_automation_refusal(
    envelope: &mut Value,
    holder: Option<AutomationHolder>,
    target_bundle_id: Option<&str>,
) {
    let Some(holder) = holder else {
        return;
    };
    let Some(result) = envelope.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let Some(structured) = result.get("structuredContent").and_then(Value::as_object) else {
        return;
    };
    let marked_refused = match structured.get("effect") {
        None => structured.get("status").and_then(Value::as_str) == Some("refused"),
        Some(effect) => effect.as_str() == Some("refused"),
    };
    if !marked_refused {
        return;
    }
    let Some(detail) = extract_automation_refusal_detail(structured) else {
        return;
    };
    let refused = if detail == "automation_not_allowed" {
        "permissionsNotGranted"
    } else {
        "permissionsPending"
    };
    let target = target_bundle_id
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            structured
                .get("app")
                .or_else(|| structured.get("bundle_id"))
                .or_else(|| structured.get("bundleId"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        });
    let mut block = serde_json::Map::new();
    block.insert(
        "reason".into(),
        Value::String("permissionsNotGranted".into()),
    );
    block.insert("missing".into(), serde_json::json!(["automation"]));
    block.insert("holder".into(), Value::String(holder.as_wire().into()));
    if let Some(ref t) = target {
        block.insert("target".into(), Value::String(t.clone()));
    }
    let holder_name = holder.display_name();
    let note = if detail == "automation_not_allowed" {
        let target_label = target.as_deref().unwrap_or("the target app");
        format!(
            "GOAT: macOS Automation permission is off for {holder_name} to control {target_label} (System Settings > Privacy & Security > Automation). Tell the person which app it is, and do not try this route again until they say they have allowed it."
        )
    } else {
        let target_label = target.as_deref().unwrap_or("The app");
        format!(
            "GOAT: {target_label} did not answer the Apple Events in time; macOS may be showing its Automation prompt for {holder_name} on this Mac. Ask the person to answer it, observe the window, then try once more."
        )
    };
    if let Some(structured_mut) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured_mut.insert("refused".into(), Value::String(refused.into()));
        structured_mut.insert("detail".into(), Value::String(detail.into()));
        if let Some(t) = target {
            structured_mut.insert("app".into(), Value::String(t));
        }
        structured_mut.insert("block".into(), Value::Object(block));
    }
    let content_arr = result
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = content_arr.as_array_mut() {
        arr.push(serde_json::json!({"type": "text", "text": note}));
    }
}

const MANIFEST_REFUSAL_NOTE: &str = "GOAT: this is outside what GOAT lets agents do with computer use on this host, not a missing macOS permission. Do not ask the person to change Privacy & Security for it. If the app opened after computer use started, ask for it with goat_computer_use_request; once it is available, observe it again before acting on it. Otherwise use another route or tell the person.";

/// Port of GOAT 1 `ComputerUseManifestRefusal.ts` (`DF-408`): when the driver refuses a call
/// outside GOAT's capability manifest with `permission_denied`, types it as
/// `refused: "targetRefused"`, `detail: "outside_manifest"` so agents never confuse it with a
/// missing macOS Privacy & Security grant.
pub fn type_manifest_refusal(envelope: &mut Value) {
    let Some(result) = envelope.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let Some(structured) = result.get("structuredContent").and_then(Value::as_object) else {
        return;
    };
    if structured.contains_key("refused") {
        return;
    }
    let nested = structured.get("refusal").and_then(Value::as_object);
    let is_perm_denied = structured.get("code").and_then(Value::as_str)
        == Some("permission_denied")
        || nested.and_then(|r| r.get("code")).and_then(Value::as_str) == Some("permission_denied");
    if !is_perm_denied {
        return;
    }
    let mentions_manifest = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .chain(
            nested
                .and_then(|r| r.get("message"))
                .and_then(Value::as_str),
        )
        .chain(structured.get("message").and_then(Value::as_str))
        .any(|text| text.contains("capability manifest"));
    if !mentions_manifest {
        return;
    }
    if let Some(structured_mut) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured_mut.insert("refused".into(), Value::String("targetRefused".into()));
        structured_mut.insert("detail".into(), Value::String("outside_manifest".into()));
    }
    let content_arr = result
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = content_arr.as_array_mut() {
        arr.push(serde_json::json!({"type": "text", "text": MANIFEST_REFUSAL_NOTE}));
    }
}

/// A picture in a driver answer with the pixel size its header gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizedImage {
    pub mime_type: String,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
}

/// The pixel size a PNG or JPEG header gives; None for anything else or a header cut short.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let be = |at: usize| {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        return Some((be(16), be(20)));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2;
        while at + 4 <= bytes.len() {
            if bytes[at] != 0xFF {
                return None;
            }
            let marker = bytes[at + 1];
            if marker == 0xFF {
                at += 1;
                continue;
            }
            let length = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
            let frame = (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker);
            if frame && at + 9 <= bytes.len() {
                let height = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]);
                let width = u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]);
                return Some((u32::from(width), u32::from(height)));
            }
            at += 2 + length;
        }
    }
    None
}

/// A structured driver answer for the desktop engine: the envelope `{ status, result?: { content,
/// structuredContent?, isError }, error? }` read by `cua::driver_outcome` and
/// `cua::desktop::driver_replies`, and the answer's pictures with their pixel sizes. `status` is
/// `"settled"` for an answer, `"not_started"` when GOAT refused before sending (manifest,
/// arguments) and `"unknown_outcome"` when the call left and no usable answer came back by its
/// deadline.
#[derive(Debug, Clone)]
pub struct EnvelopeReply {
    pub envelope: Value,
    pub images: Vec<SizedImage>,
}

/// Host-enforced read-only boundary for `menu_bar_extras` (S1-12): GOAT 2 only ever allows
/// `operation: "system"` or `operation: "list"` and refuses mutating keys (`item`, `menu_item`,
/// `open_handle`) or operations (`open`, `click`, `close`).
pub fn is_menu_bar_extras_read_only(args: &Value) -> bool {
    let Some(map) = args.as_object() else {
        return false;
    };
    let op = map.get("operation").and_then(Value::as_str);
    if !matches!(op, Some("system" | "list")) {
        return false;
    }
    !["item", "menu_item", "open_handle"]
        .iter()
        .any(|forbidden| map.contains_key(*forbidden))
}

/// True when an `unknown_outcome` envelope came from an actual driver transport/process loss
/// rather than a single slow call timing out on a still-healthy live driver.
pub fn is_driver_connection_lost(envelope: &Value) -> bool {
    envelope.get("status").and_then(Value::as_str) == Some("unknown_outcome")
        && envelope
            .get("error")
            .and_then(|e| e.get("transportLost"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// True when an `unknown_outcome` envelope came from a driver call timing out before answering.
pub fn is_driver_call_timed_out(envelope: &Value) -> bool {
    envelope.get("status").and_then(Value::as_str) == Some("unknown_outcome")
        && envelope
            .get("error")
            .and_then(|e| e.get("timedOut"))
            .and_then(Value::as_bool)
            == Some(true)
}

impl CuaDriver {
    /// One call answered as a structured driver envelope; never an Err: every outcome is an
    /// envelope the engine classifies consistently.
    pub async fn call_envelope(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        use base64::Engine as _;
        let refused = |detail: &str, message: String| EnvelopeReply {
            envelope: serde_json::json!({
                "status": "not_started",
                "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": message}],
                    "structuredContent": {"refused": "unsupported", "detail": detail, "message": message},
                },
            }),
            images: Vec::new(),
        };
        if !manifest::manifest_allows_tool(&self.manifest, tool) {
            return refused(
                "outside_manifest",
                format!("{tool} is not in GOAT's capability manifest; nothing was sent."),
            );
        }
        if tool == "menu_bar_extras" && !is_menu_bar_extras_read_only(&args) {
            return refused(
                "outside_manifest",
                "menu_bar_extras is restricted to read-only system/list operations; nothing was sent."
                    .to_owned(),
            );
        }
        let sent_args = args.clone();
        let Value::Object(arguments) = args else {
            return refused(
                "invalid_target",
                format!("{tool} arguments must be a JSON object; nothing was sent."),
            );
        };
        let lost = |reason: String, transport_lost: bool, timed_out: bool| EnvelopeReply {
            envelope: serde_json::json!({
                "status": "unknown_outcome",
                "error": {
                    "code": -32000,
                    "message": reason,
                    "transportLost": transport_lost,
                    "timedOut": timed_out,
                },
            }),
            images: Vec::new(),
        };
        let mut abort_rx = self.abort_rx.clone();
        if *abort_rx.borrow() {
            return lost(format!("{tool}: driver stopped"), true, false);
        }

        let (content, structured_content, is_error) = match &self.backend {
            DriverBackend::McpStdio(client) => {
                let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
                #[cfg(target_os = "macos")]
                let mut eof_rx = self
                    .child_lifecycle
                    .as_ref()
                    .map(|lifecycle| lifecycle.subscribe_transport_eof());
                #[cfg(not(target_os = "macos"))]
                let mut eof_rx = self.transport_eof.clone();
                if eof_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
                    return lost(format!("{tool}: driver stdout closed"), true, false);
                }
                let call_fut = client.call_tool(params);
                let wait_eof = async {
                    if let Some(rx) = eof_rx.as_mut() {
                        let _ = rx.wait_for(|closed| *closed).await;
                        return;
                    }
                    std::future::pending::<()>().await;
                };
                let result = tokio::select! {
                    biased;
                    _ = abort_rx.wait_for(|stopped| *stopped) => {
                        return lost(format!("{tool}: stopped by person"), true, false);
                    }
                    _ = wait_eof => {
                        return lost(format!("{tool}: driver stdout closed"), true, false);
                    }
                    timed = tokio::time::timeout_at(deadline, call_fut) => {
                        match timed {
                            Ok(Ok(result)) => result,
                            Ok(Err(e)) => {
                                let transport_lost = matches!(
                                    &e,
                                    rmcp::ServiceError::TransportClosed
                                        | rmcp::ServiceError::TransportSend(_)
                                        | rmcp::ServiceError::Cancelled { .. }
                                ) || self.is_connection_lost();
                                return lost(
                                    format!("{tool}: no answer from the driver ({e})"),
                                    transport_lost,
                                    false,
                                );
                            }
                            Err(_) => {
                                let transport_lost = self.is_connection_lost();
                                return lost(
                                    format!("{tool}: no answer before the call's deadline"),
                                    transport_lost,
                                    true,
                                );
                            }
                        }
                    }
                };
                (
                    serde_json::to_value(&result.content).unwrap_or(Value::Null),
                    result.structured_content,
                    result.is_error == Some(true),
                )
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                let session_id = arguments
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| HOST_CURSOR_SESSION.to_owned());
                let req = DaemonRequest {
                    method: "call".into(),
                    name: Some(tool.to_owned()),
                    args: Some(Value::Object(arguments)),
                    session_id: Some(session_id),
                    observation_origin: Some(DaemonObservationOrigin::Direct),
                };
                let mut eof_rx = daemon.eof_rx.clone();
                if *eof_rx.borrow() {
                    return lost(format!("{tool}: embedded daemon closed"), true, false);
                }
                let resp = match daemon_exchange_cancellable(
                    &daemon.endpoint,
                    &req,
                    deadline,
                    &mut abort_rx,
                    &mut eof_rx,
                )
                .await
                {
                    Ok(resp) => resp,
                    Err(DaemonExchangeError::Aborted) => {
                        return lost(format!("{tool}: stopped by person"), true, false);
                    }
                    Err(DaemonExchangeError::TimedOut) => {
                        return lost(
                            format!("{tool}: no answer before the call's deadline"),
                            self.is_connection_lost(),
                            true,
                        );
                    }
                    Err(DaemonExchangeError::Transport(reason)) => {
                        return lost(
                            format!("{tool}: no answer from the driver ({reason})"),
                            true,
                            false,
                        );
                    }
                    Err(DaemonExchangeError::Protocol(reason)) => {
                        return lost(
                            format!("{tool}: invalid daemon reply ({reason})"),
                            self.is_connection_lost(),
                            false,
                        );
                    }
                };
                if !resp.ok {
                    let message = resp.error.unwrap_or_else(|| "daemon call failed".into());
                    let body = serde_json::json!({
                        "content": [{"type": "text", "text": message}],
                        "isError": true,
                    });
                    return EnvelopeReply {
                        envelope: super::driver_outcome::mark_unverified(
                            Some(tool),
                            serde_json::json!({"status": "settled", "result": body}),
                            Some(&sent_args),
                        ),
                        images: Vec::new(),
                    };
                }
                let result = resp.result.unwrap_or(Value::Null);
                (
                    result.get("content").cloned().unwrap_or(Value::Null),
                    result.get("structuredContent").cloned(),
                    result.get("isError").and_then(Value::as_bool) == Some(true),
                )
            }
        };
        let mut texts = Vec::new();
        let mut images = Vec::new();
        for item in content.as_array().into_iter().flatten() {
            match item.get("type").and_then(Value::as_str) {
                Some("image") => {
                    let (Some(mime), Some(data)) = (
                        item.get("mimeType").and_then(Value::as_str),
                        item.get("data").and_then(Value::as_str),
                    ) else {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": "GOAT withheld a screenshot from this result: its image fields are missing.",
                        }));
                        continue;
                    };
                    if let Some(reason) = withheld_screenshot_reason(mime, data) {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": format!("GOAT withheld a screenshot from this result: {reason}."),
                        }));
                        continue;
                    }
                    let size = base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .ok()
                        .and_then(|bytes| image_size(&bytes));
                    if let Some((width, height)) = size {
                        images.push(SizedImage {
                            mime_type: mime.to_owned(),
                            data_base64: data.to_owned(),
                            width,
                            height,
                        });
                    } else {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": "GOAT withheld a screenshot from this result: its image header is incomplete.",
                        }));
                    }
                }
                _ => texts.push(item.clone()),
            }
        }
        let mut body = serde_json::Map::new();
        body.insert("content".into(), Value::Array(texts));
        if let Some(structured) = structured_content {
            body.insert("structuredContent".into(), structured);
        }
        body.insert("isError".into(), Value::Bool(is_error));
        // Mark unverified replies: an input error that may have acted becomes effect
        // "unverifiable", so it reads back as unknown_outcome.
        let mut envelope = super::driver_outcome::mark_unverified(
            Some(tool),
            serde_json::json!({"status": "settled", "result": body}),
            Some(&sent_args),
        );
        let holder = if cfg!(target_os = "macos") {
            Some(if self.helper.is_some() {
                AutomationHolder::Helper
            } else {
                AutomationHolder::App
            })
        } else {
            None
        };
        let arg_bundle = sent_args
            .get("bundle_id")
            .or_else(|| sent_args.get("bundleId"))
            .or_else(|| sent_args.get("app"))
            .and_then(Value::as_str);
        type_automation_refusal(&mut envelope, holder, arg_bundle);
        type_manifest_refusal(&mut envelope);
        EnvelopeReply { envelope, images }
    }
}

/// Split an MCP tool result into a reply or the driver's own error (cua-driver-sdk
/// normalize_result / refusal_message: `code` or `refusal.code`, `message` or
/// `refusal.message`, else the text), enforcing 25 MiB + PNG/JPEG magic-byte screenshot
/// validation (`DF-408`).
fn reply_from_parts(
    tool: &str,
    content: Value,
    structured: Option<Value>,
    is_error: bool,
) -> Result<ToolReply, CuaError> {
    let items = content.as_array().cloned().unwrap_or_default();
    let mut text_parts: Vec<String> = Vec::new();
    let mut images: Vec<ToolImage> = Vec::new();
    for item in &items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    text_parts.push(t.to_owned());
                }
            }
            Some("image") => {
                let (Some(mime), Some(data)) = (
                    item.get("mimeType").and_then(Value::as_str),
                    item.get("data").and_then(Value::as_str),
                ) else {
                    text_parts.push(
                        "GOAT withheld a screenshot from this result: its image fields are missing."
                            .to_owned(),
                    );
                    continue;
                };
                if let Some(reason) = withheld_screenshot_reason(mime, data) {
                    text_parts.push(format!(
                        "GOAT withheld a screenshot from this result: {reason}."
                    ));
                    continue;
                }
                images.push(ToolImage {
                    mime_type: mime.to_owned(),
                    data_base64: data.to_owned(),
                });
            }
            _ => {}
        }
    }
    let text = text_parts.join("\n");
    let structured = structured.filter(Value::is_object);
    if is_error {
        let field = |key: &str| {
            structured.as_ref().and_then(|s| {
                s.get(key)
                    .and_then(Value::as_str)
                    .or_else(|| s.get("refusal")?.get(key)?.as_str())
                    .map(str::to_owned)
            })
        };
        return Err(CuaError::Tool {
            tool: tool.into(),
            code: field("code"),
            message: field("message").unwrap_or_else(|| text.clone()),
            structured: structured.map(Box::new),
        });
    }
    Ok(ToolReply {
        tool: tool.into(),
        structured,
        text,
        images,
    })
}

/// Publish `text` as `dir`/`name`, readable by this user only (writes to a private temp file and
/// renames): `dir` must be a real directory this user owns (a wider mode is narrowed to 0700, a
/// symlink or someone else's directory is refused), the text goes to a new 0600 file that did not
/// exist before, is synced, and is renamed over `name`, so an existing file, or a symlink planted
/// at `name`, is replaced, never written through.
fn write_private(dir: &Path, name: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is not a directory this user owns", dir.display()),
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.file_type().is_dir()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is a symlink or reparse point", dir.display()),
            ));
        }
    }
    #[cfg(not(any(unix, windows)))]
    builder.create(dir)?;
    let target = dir.join(name);
    let temp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let written = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.map(|()| target)
}

#[cfg(test)]
mod tests {
    #[test]
    fn call_timeout_default_is_sixty_seconds() {
        assert_eq!(super::CALL_TIMEOUT, std::time::Duration::from_secs(60));
    }

    /// The overlay socketpair is made under the spawn lock: while another thread holds it, the pair
    /// is not made, and it is made once the lock is released.
    #[cfg(unix)]
    #[test]
    fn overlay_channel_pair_waits_for_the_descriptor_lock() {
        use std::sync::mpsc;
        use std::time::Duration;

        let (held_tx, held_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            goat2_engine_api::spawn_guard::create_locked(|| {
                held_tx.send(()).expect("signal held");
                release_rx
                    .recv_timeout(Duration::from_secs(30))
                    .expect("the test releases the lock");
            })
        });
        held_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the holder took the lock");
        let (attempt_tx, attempt_rx) = mpsc::channel::<()>();
        let (made_tx, made_rx) = mpsc::channel::<()>();
        let maker = std::thread::spawn(move || {
            attempt_tx.send(()).expect("signal attempt");
            let pair = super::overlay_channel_pair();
            let _ = made_tx.send(());
            pair
        });
        attempt_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("inconclusive: the maker never started");
        let made_while_held = made_rx.recv_timeout(Duration::from_millis(500)).is_ok();
        release_tx.send(()).expect("release the holder");
        holder.join().expect("holder thread");
        let pair = maker.join().expect("maker thread");
        assert!(
            !made_while_held,
            "the overlay socketpair was made while another thread held the descriptor lock"
        );
        pair.expect("overlay socketpair after the release");
    }

    #[test]
    fn a_bundled_driver_wins_over_the_environment() {
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("goat2-host");
        let bundled = dir.path().join(BUNDLED_DRIVER);
        let named = Some(std::ffi::OsString::from("/elsewhere/cua-driver"));
        // Nothing beside a host outside an app: the environment names it (cargo runs, live tests).
        assert_eq!(
            choose_executable(Some(&host), named.clone()),
            Some(PathBuf::from("/elsewhere/cua-driver"))
        );
        std::fs::write(&bundled, b"").unwrap();
        // A driver beside the host: that copy, whatever the inherited environment says.
        assert_eq!(
            choose_executable(Some(&host), named.clone()),
            Some(bundled.clone())
        );
        // A directory of that name is not a driver; an empty variable names nothing; an unknown
        // host path gets no driver.
        let other = dir.path().join("other");
        std::fs::create_dir_all(other.join(BUNDLED_DRIVER)).unwrap();
        assert_eq!(
            choose_executable(
                Some(&other.join("goat2-host")),
                Some(std::ffi::OsString::new())
            ),
            None
        );
        assert_eq!(choose_executable(None, named.clone()), None);
        // A host inside an app bundle whose driver is missing (or a directory): none, never the
        // environment's.
        let app_bin = dir.path().join("GOAT 2 (Dev).app/Contents/Resources/bin");
        std::fs::create_dir_all(&app_bin).unwrap();
        assert_eq!(
            choose_executable(Some(&app_bin.join("goat2-host")), named.clone()),
            None
        );
        std::fs::create_dir(app_bin.join(BUNDLED_DRIVER)).unwrap();
        assert_eq!(
            choose_executable(Some(&app_bin.join("goat2-host")), named),
            None
        );
    }
    use serde_json::json;

    use super::*;

    #[test]
    fn image_sizes_come_from_png_and_jpeg_headers() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        assert_eq!(image_size(&png), Some((800, 600)));
        assert_eq!(image_size(&png[..20]), None);
        // SOI, an APP0 segment of 16 bytes, then SOF0 with height 300 and width 400.
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        jpeg.extend_from_slice(&[0; 14]);
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x01, 0x90]);
        assert_eq!(image_size(&jpeg), Some((400, 300)));
        // A DHT segment (C4) is not a frame header.
        let dht = [
            0xFF, 0xD8, 0xFF, 0xC4, 0x00, 0x02, 0xFF, 0xC2, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00,
            0x03,
        ];
        assert_eq!(image_size(&dht), Some((3, 2)));
        assert_eq!(image_size(b"GIF89a"), None);
    }

    /// G36 (lane G check 3): a packaged host without its helper has no computer use: not the
    /// driver beside it, not an inherited GOAT2_CUA_DRIVER or GOAT2_CUA_HELPER.
    #[test]
    fn a_packaged_host_without_its_helper_runs_no_driver() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("G.app/Contents/Resources/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(BUNDLED_DRIVER), "").unwrap();
        let host = bin.join("goat2-host");
        assert!(
            DriverLaunch::plan(
                Some(&host),
                Some("/elsewhere/H.app".into()),
                Some("/elsewhere/cua-driver".into()),
                dir.path().join("cua"),
            )
            .is_none()
        );
        // An unpackaged host still runs the driver beside it.
        let plain = dir.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        std::fs::write(plain.join(BUNDLED_DRIVER), "").unwrap();
        let launch = DriverLaunch::plan(
            Some(&plain.join("goat2-host")),
            None,
            None,
            dir.path().join("cua"),
        )
        .expect("the driver beside an unpackaged host");
        assert_eq!(launch.executable, plain.join(BUNDLED_DRIVER));
        assert!(launch.helper.is_none());
    }

    /// Lane G P2: the group is killed only while its leader is still this host's unreaped
    /// child; after it was reaped, dropping the handle signals nothing.
    #[cfg(unix)]
    #[test]
    fn a_process_group_is_killed_only_while_its_leader_is_ours() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let group = ProcessGroup(child.id());
        assert!(group.leader_unreaped());
        drop(group);
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        // Reaped now: the id is no longer ours to signal.
        let after = ProcessGroup(child.id());
        assert!(!after.leader_unreaped());
        drop(after);
        assert!(!ProcessGroup(1).leader_unreaped());
    }

    #[test]
    fn a_helper_hello_names_its_pid_and_bundle() {
        assert_eq!(
            HelperHello::parse(
                r#"{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use"}"#
            ),
            Some(HelperHello {
                pid: 4242,
                bundle_id: "si.goat.goat2.dev.computer-use".into(),
                features: Vec::new(),
            })
        );
        assert_eq!(
            HelperHello::parse(
                r#"{"type":"hello","protocol":1,"pid":7,"bundleId":"b","features":["watch","sessions","overlayAck"]}"#
            )
            .map(|h| h.features),
            Some(vec!["watch".into(), "sessions".into(), "overlayAck".into()])
        );
        for line in [
            r#"{"type":"refused","reason":"untrusted_parent"}"#,
            r#"{"type":"hello","pid":-1,"bundleId":"x"}"#,
            r#"{"type":"hello","bundleId":"x"}"#,
            "GOAT 2 Computer Use: Start the helper through its launcher.",
            "",
        ] {
            assert_eq!(HelperHello::parse(line), None, "{line}");
        }
    }

    #[test]
    fn the_helper_is_looked_for_only_in_the_hosts_own_bundle() {
        assert_eq!(
            enclosing_bundle(Path::new(
                "/Applications/GOAT 2 (Dev).app/Contents/Resources/bin/goat2-host"
            )),
            Some(PathBuf::from("/Applications/GOAT 2 (Dev).app"))
        );
        assert_eq!(enclosing_bundle(Path::new("/opt/goat2/goat2-host")), None);
        assert_eq!(enclosing_bundle(Path::new("/x/Not.app/goat2-host")), None);
        // A packaged host never takes a helper an inherited environment names.
        let dir = tempfile::tempdir().unwrap();
        let host = dir.path().join("G.app/Contents/Resources/bin/goat2-host");
        std::fs::create_dir_all(host.parent().unwrap()).unwrap();
        assert_eq!(
            find_helper(Some(&host), Some("/elsewhere/H.app".into())),
            None
        );
        // An unpackaged host with a path that is no signed GOAT 2 helper gets none.
        assert_eq!(
            find_helper(Some(Path::new("/opt/goat2-host")), Some(dir.path().into())),
            None
        );
    }

    /// G36 live: the real helper (GOAT2_CUA_HELPER, scripts/build-computer-use-helper.sh) runs
    /// the pinned driver as its child, says who it is, and the driver reports the helper service
    /// as its responsible process, so its grants are the helper's.
    #[tokio::test]
    #[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
    async fn the_helper_runs_the_driver_under_its_own_responsibility() {
        let state = tempfile::tempdir().unwrap();
        let launch = DriverLaunch::from_helper_env(state.path().join("cua"))
            .expect("GOAT2_CUA_HELPER names a signed GOAT 2 helper");
        let text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let driver = CuaDriver::start(&launch, &text)
            .await
            .expect("helper starts");
        assert_eq!(driver.version(), pin::DRIVER_VERSION);
        let hello = driver.helper().cloned().expect("hello");
        assert_eq!(hello.bundle_id, launch.helper.as_ref().unwrap().bundle_id);
        let reply = driver
            .call_raw("check_permissions", serde_json::json!({}))
            .await
            .expect("check_permissions");
        let source = reply
            .structured
            .as_ref()
            .and_then(|v| v.get("source"))
            .cloned();
        eprintln!("hello: {hello:?}; source: {source:?}");
        let source = source.expect("source");
        assert_eq!(
            source["responsible_pid"].as_u64(),
            Some(u64::from(hello.pid))
        );
        assert_ne!(source["pid"].as_u64(), Some(u64::from(hello.pid)));
        // Prove the real compiled macOS helper attached its overlay/safety socket via
        // `--overlay-fd` (no pre_exec) and acknowledges a hide command before clean shutdown.
        assert_eq!(
            driver
                .send_overlay_and_wait(serde_json::json!({"op": "hide"}), Duration::from_secs(2))
                .await,
            OverlayHideOutcome::Confirmed
        );
        driver.shutdown().await;
    }

    fn launch() -> DriverLaunch {
        DriverLaunch {
            executable: "/opt/cua-driver".into(),
            state_dir: "/data/cua".into(),
            helper: None,
        }
    }

    #[test]
    fn the_driver_gets_no_goat_secrets_and_cannot_be_switched_to_unrestricted() {
        let host = [
            ("PATH", "/usr/bin"),
            ("HOME", "/Users/me"),
            ("GOAT2_MCP_TOKEN", "secret"),
            ("OPENAI_API_KEY", "sk-x"),
            ("CUA_DRIVER_PERMISSION_MODE", "unrestricted"),
            ("CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS", "1"),
            ("CUA_DRIVER_POLICY_FILE", "/tmp/p"),
            ("DYLD_INSERT_LIBRARIES", "/tmp/x.dylib"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let env = launch().environment(host);
        let get = |name: &str| {
            let values: Vec<&str> = env
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, v)| v.as_str())
                .collect();
            assert!(values.len() <= 1, "{name} set twice");
            values.first().copied()
        };
        assert_eq!(get("PATH"), Some("/usr/bin"));
        assert_eq!(get("HOME"), Some("/Users/me"));
        for gone in [
            "GOAT2_MCP_TOKEN",
            "OPENAI_API_KEY",
            "CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS",
            "CUA_DRIVER_POLICY_FILE",
            "DYLD_INSERT_LIBRARIES",
        ] {
            assert_eq!(get(gone), None, "{gone} must not reach the driver");
        }
        assert_eq!(get("CUA_DRIVER_PERMISSION_MODE"), Some("standard"));
        assert_eq!(get("CUA_DRIVER_DISABLE_UNRESTRICTED"), Some("1"));
        assert_eq!(get("CUA_DRIVER_RS_TELEMETRY_ENABLED"), Some("false"));
        assert_eq!(get("CUA_DRIVER_RS_UPDATE_CHECK"), Some("false"));
        // The manifest path is joined with the platform separator (a backslash on Windows).
        let manifest = std::path::Path::new("/data/cua").join(MANIFEST_FILE);
        assert_eq!(
            get("CUA_DRIVER_CAPABILITY_MANIFEST_FILE"),
            manifest.to_str()
        );
        assert_eq!(get("CUA_DRIVER_CAPABILITY_MANIFEST_APPROVED"), Some("1"));
        let driver_home = std::path::Path::new("/data/cua").join("home");
        assert_eq!(get("CUA_DRIVER_RS_HOME"), driver_home.to_str());
    }

    #[test]
    fn both_refusal_shapes_carry_their_code_and_message() {
        // Window-target paths: {"code", "effect": "refused", "message"}.
        let flat = reply_from_parts(
            "click",
            json!([{"type": "text", "text": "refused"}]),
            Some(json!({"code": "os_security_prompt", "effect": "refused", "message": "SecurityAgent is showing"})),
            true,
        )
        .unwrap_err();
        let CuaError::Tool { code, message, .. } = flat else {
            panic!("{flat:?}")
        };
        assert_eq!(code.as_deref(), Some("os_security_prompt"));
        assert_eq!(message, "SecurityAgent is showing");
        // Element-token and daemon paths: {"status": "refused", "refusal": {code, message}}.
        let nested = reply_from_parts(
            "click",
            json!([]),
            Some(json!({"status": "refused", "refusal": {"code": "stale_token", "message": "snapshot changed"}})),
            true,
        )
        .unwrap_err();
        let CuaError::Tool { code, message, .. } = nested else {
            panic!("{nested:?}")
        };
        assert_eq!(code.as_deref(), Some("stale_token"));
        assert_eq!(message, "snapshot changed");
        // No structure: the text is the message.
        let bare = reply_from_parts(
            "click",
            json!([{"type": "text", "text": "boom"}]),
            None,
            true,
        )
        .unwrap_err();
        let CuaError::Tool { code, message, .. } = bare else {
            panic!("{bare:?}")
        };
        assert_eq!((code, message.as_str()), (None, "boom"));
    }

    #[test]
    fn a_success_without_the_contract_shape_is_a_protocol_error() {
        let reply =
            reply_from_parts("list_apps", json!([]), Some(json!({"apps": "nope"})), false).unwrap();
        let error = reply
            .typed::<cua_driver_contract::ListAppsOutput>()
            .unwrap_err();
        assert!(matches!(error, CuaError::Protocol { .. }), "{error:?}");
        let missing = reply_from_parts("list_apps", json!([]), None, false).unwrap();
        assert!(matches!(
            missing.typed::<cua_driver_contract::ListAppsOutput>(),
            Err(CuaError::Protocol { .. })
        ));
    }

    #[test]
    fn images_reach_the_caller_with_their_data() {
        let reply = reply_from_parts(
            "get_window_state",
            json!([
                {"type": "text", "text": "window"},
                {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="},
                {"type": "image", "mimeType": "image/jpeg", "data": "/9j/4AAQ"}
            ]),
            Some(json!({"pid": 1, "window_id": 2})),
            false,
        )
        .unwrap();
        assert_eq!(
            reply.images,
            [
                ToolImage {
                    mime_type: "image/png".into(),
                    data_base64: "iVBORw0KGgo=".into()
                },
                ToolImage {
                    mime_type: "image/jpeg".into(),
                    data_base64: "/9j/4AAQ".into()
                },
            ]
        );
        assert_eq!(reply.text, "window");
    }

    #[cfg(unix)]
    #[test]
    fn the_manifest_is_private_and_never_written_through_a_planted_link() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("cua");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Someone left a link where the manifest goes, pointing at a file they want rewritten.
        let victim = root.path().join("victim.txt");
        std::fs::write(&victim, "keep me").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join(MANIFEST_FILE)).unwrap();

        let path = write_private(&dir, MANIFEST_FILE, "version: 3\n").unwrap();
        assert_eq!(path, dir.join(MANIFEST_FILE));
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        let meta = std::fs::symlink_metadata(&path).unwrap();
        assert!(
            meta.file_type().is_file(),
            "the link was replaced, not followed"
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "version: 3\n");
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "a wider state dir is narrowed");
        // A rewrite replaces the file; no temp file is left behind.
        write_private(&dir, MANIFEST_FILE, "version: 3\n# again\n").unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [std::ffi::OsString::from(MANIFEST_FILE)]);
    }

    #[test]
    fn display_mask_env_plumbing_and_menu_bar_extras_read_only_guard() {
        // Forward-compatible DisplayMaskPolicy env allowlist plumbing + strict read-only guard.
        let policy = crate::cua::private_mode::DisplayMaskPolicy::default_security(true)
            .with_allowed_pids([101, 202]);
        let mut extra = policy.to_driver_env();
        extra.push(("UNRELATED_SECRET".into(), "never-pass".into()));
        let env = launch().environment_with_extra(Vec::<(String, String)>::new(), &extra);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("CUA_DRIVER_ALLOWED_PIDS"), Some("101,202"));
        assert!(
            get("CUA_DRIVER_EXCLUDED_BUNDLES")
                .is_some_and(|v| v.contains("com.apple.securityagent"))
        );
        assert_eq!(get("UNRELATED_SECRET"), None);

        assert!(is_menu_bar_extras_read_only(
            &json!({"operation": "system"})
        ));
        assert!(is_menu_bar_extras_read_only(
            &json!({"operation": "list", "pid": 42})
        ));
        for forbidden in [
            json!({"operation": "open", "pid": 42, "item": "Wi-Fi"}),
            json!({"operation": "click", "pid": 42, "open_handle": "h1", "menu_item": "Quit"}),
            json!({"operation": "close", "pid": 42, "open_handle": "h1"}),
            json!({"operation": "list", "pid": 42, "item": "Wi-Fi"}),
            json!({"operation": "list", "pid": 42, "open_handle": "h1"}),
            json!({"pid": 42}),
        ] {
            assert!(!is_menu_bar_extras_read_only(&forbidden), "{forbidden}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_state_dir_that_is_a_link_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let real = root.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = root.path().join("cua");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let error = write_private(&link, MANIFEST_FILE, "version: 3\n").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(
            std::fs::read_dir(&real).unwrap().next().is_none(),
            "nothing written"
        );
    }

    #[test]
    fn parse_human_input_event_filters_goatcua1_and_invalid_ages() {
        use super::super::input_log::InputKind;
        let now = 10_000;
        // Driver-tagged numeric and string GOATCUA1 events are discarded.
        for bad in [
            json!({"humanInput": {"source": "pointer", "ageMs": 5, "userData": DRIVER_EVENT_USER_DATA_TAG}}),
            json!({"humanInput": {"source": "keyboard", "ageMs": 5, "userData": "GOATCUA1"}}),
            json!({"humanInput": {"source": "pointer", "ageMs": 5, "userData": DRIVER_EVENT_USER_DATA_TAG.to_string()}}),
            json!({"humanInput": {"source": "pointer", "ageMs": -1}}),
            json!({"humanInput": {"source": "pointer", "ageMs": -0.5}}),
            json!({"humanInput": {"source": "pointer", "ageMs": "bad"}}),
            json!({"other": true}),
        ] {
            assert_eq!(parse_human_input_event(&bad, now), None, "{bad}");
        }
        assert_eq!(
            parse_human_input_event(
                &json!({"humanInput": {"source": "pointer", "ageMs": 42}}),
                now
            ),
            Some((9_958, Some(InputKind::Pointer)))
        );
        assert_eq!(
            parse_human_input_event(
                &json!({"humanInput": {"source": "keyboard", "ageMs": 0, "userData": 123}}),
                now
            ),
            Some((10_000, Some(InputKind::Keyboard)))
        );
        assert_eq!(
            parse_human_input_event(
                &json!({"humanInput": {"source": "scroll", "ageMs": 10}}),
                now
            ),
            Some((9_990, None))
        );
    }

    #[cfg(unix)]
    use super::super::test_script::write_fake_executable;

    #[cfg(unix)]
    fn spawn_fake_child(
        command: &mut std::process::Command,
    ) -> std::io::Result<std::process::Child> {
        for attempt in 0..50 {
            match command.spawn() {
                Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempt < 49 => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                result => return result,
            }
        }
        unreachable!()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fake_child_retries_text_file_busy_without_masking_other_errors() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("busy-child");
        write_fake_executable(&script, "#!/bin/sh\nexit 0\n");
        let writer = std::fs::OpenOptions::new()
            .write(true)
            .open(&script)
            .unwrap();
        let error = std::process::Command::new(&script).spawn().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            drop(writer);
        });
        let mut child = spawn_fake_child(&mut std::process::Command::new(&script)).unwrap();
        release.join().unwrap();
        assert!(child.wait().unwrap().success());
        let error = spawn_fake_child(&mut std::process::Command::new(dir.path().join("missing")))
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn driver_kill_now_sends_sigterm_first_and_escalates_to_sigkill_if_ignored() {
        use std::os::unix::process::{CommandExt, ExitStatusExt};

        let dir = tempfile::tempdir().unwrap();

        // 1. Child with SIGTERM handler: must receive SIGTERM first, run cleanup, and exit cleanly.
        let ready1 = dir.path().join("child1.ready");
        let cleaned1 = dir.path().join("child1.cleaned");
        let script1 = dir.path().join("graceful-child.py");
        write_fake_executable(
            &script1,
            format!(
                r#"#!/usr/bin/env python3
import signal, sys, time
def on_term(_sig, _frame):
    with open({cleaned:?}, "w") as f:
        f.write("cleaned\n")
        f.flush()
    sys.exit(0)
signal.signal(signal.SIGTERM, on_term)
with open({ready:?}, "w") as f:
    f.write("ready\n")
    f.flush()
while True:
    time.sleep(0.05)
"#,
                cleaned = cleaned1.display().to_string(),
                ready = ready1.display().to_string(),
            ),
        );
        let mut child1 =
            spawn_fake_child(std::process::Command::new(&script1).process_group(0)).unwrap();
        let wait_ready1 = std::time::Instant::now();
        while !ready1.exists() {
            assert!(
                wait_ready1.elapsed() < Duration::from_secs(10),
                "graceful fake child never became ready"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (abort_tx1, _abort_rx1) = tokio::sync::watch::channel(false);
        let mut handle1 = DriverKillHandle {
            cancel_token: None,
            pid: Some(child1.id()),
            is_process_group: true,
            #[cfg(target_os = "macos")]
            lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            daemon_liveness_stdin: None,
            daemon_endpoint: None,
            abort_tx: abort_tx1,
            overlay_tx: None,
            shared_session_handle: None,
        };
        // Generous grace for the graceful-SIGTERM sub-case so signal cleanup never races
        // CPU load; sub-case 2 exercises the real 200ms SIGKILL escalation grace.
        handle1.kill_now_with_grace(Duration::from_secs(2));
        let status1 = tokio::task::spawn_blocking(move || child1.wait().unwrap())
            .await
            .unwrap();
        assert!(
            cleaned1.exists(),
            "child must run SIGTERM cleanup before any SIGKILL (status: {status1:?})"
        );
        assert!(
            status1.success(),
            "graceful child must exit 0 on SIGTERM, got {status1:?}"
        );

        // 2. Child ignoring SIGTERM: must be forcefully killed with SIGKILL after the 200ms grace.
        let ready2 = dir.path().join("child2.ready");
        let script2 = dir.path().join("stubborn-child.py");
        write_fake_executable(
            &script2,
            format!(
                r#"#!/usr/bin/env python3
import signal, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
with open({ready:?}, "w") as f:
    f.write("ready\n")
    f.flush()
while True:
    time.sleep(0.05)
"#,
                ready = ready2.display().to_string(),
            ),
        );
        let mut child2 =
            spawn_fake_child(std::process::Command::new(&script2).process_group(0)).unwrap();
        let wait_ready2 = std::time::Instant::now();
        while !ready2.exists() {
            assert!(
                wait_ready2.elapsed() < Duration::from_secs(10),
                "stubborn fake child never became ready"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let (abort_tx2, _abort_rx2) = tokio::sync::watch::channel(false);
        let mut handle2 = DriverKillHandle {
            cancel_token: None,
            pid: Some(child2.id()),
            is_process_group: true,
            #[cfg(target_os = "macos")]
            lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            daemon_liveness_stdin: None,
            daemon_endpoint: None,
            abort_tx: abort_tx2,
            overlay_tx: None,
            shared_session_handle: None,
        };
        let kill_started = std::time::Instant::now();
        handle2.kill_now();
        let status2 = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::task::spawn_blocking(move || child2.wait().unwrap()),
        )
        .await
        .expect("SIGKILL escalation must finish promptly")
        .unwrap();
        assert_eq!(
            status2.signal(),
            Some(libc::SIGKILL),
            "child ignoring SIGTERM must be terminated by SIGKILL"
        );
        assert!(
            kill_started.elapsed() >= Duration::from_millis(150),
            "SIGKILL must wait for the SIGTERM grace window, elapsed {:?}",
            kill_started.elapsed()
        );

        // 3. Process-group leader exited as an unreaped zombie while a grandchild in the group
        //    is still alive: kill_now must still signal the group (F6).
        let gc_ready = dir.path().join("gc.ready");
        let gc_pid_file = dir.path().join("gc.pid");
        let script3 = dir.path().join("zombie-leader.sh");
        write_fake_executable(
            &script3,
            format!(
                "#!/bin/sh\n/bin/sleep 30 &\necho $! > \"{pidf}\"\necho ready > \"{ready}\"\nexit 0\n",
                pidf = gc_pid_file.display(),
                ready = gc_ready.display(),
            ),
        );
        let mut child3 =
            spawn_fake_child(std::process::Command::new(&script3).process_group(0)).unwrap();
        let wait_gc = std::time::Instant::now();
        while !gc_ready.exists() || is_child_pid_running(child3.id()) {
            assert!(
                wait_gc.elapsed() < Duration::from_secs(10),
                "zombie leader + grandchild setup timed out"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Leader is now an unreaped zombie, yet grandchild is still alive in the process group!
        assert!(!is_child_pid_running(child3.id()));
        assert!(is_child_leader_unreaped(child3.id()));
        let gc_pid: libc::pid_t = std::fs::read_to_string(&gc_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 checks grandchild existence.
        assert_eq!(unsafe { libc::kill(gc_pid, 0) }, 0);

        let (abort_tx3, _abort_rx3) = tokio::sync::watch::channel(false);
        let mut handle3 = DriverKillHandle {
            cancel_token: None,
            pid: Some(child3.id()),
            is_process_group: true,
            #[cfg(target_os = "macos")]
            lifecycle: None,
            #[cfg(windows)]
            win_lifecycle: None,
            daemon_liveness_stdin: None,
            daemon_endpoint: None,
            abort_tx: abort_tx3,
            overlay_tx: None,
            shared_session_handle: None,
        };
        handle3.kill_now();
        let wait_dead = std::time::Instant::now();
        while unsafe { libc::kill(gc_pid, 0) } == 0 {
            assert!(
                wait_dead.elapsed() < Duration::from_secs(5),
                "grandchild in zombie leader's process group was not terminated"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let _ = child3.wait();
    }

    /// Antigravity run on Nightly 3e6d0dcfa68e: an older helper generation (GOAT 1's, hello
    /// features watch/frames/captureCheck/sessions, bare fd-3 acks) is refused at start with a reason that
    /// names what it lacks, instead of failing every screenshot later.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_older_helper_generation_is_refused_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-goat1-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let version = pin::DRIVER_VERSION;
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, sys

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "frames", "captureCheck", "sessions"]}}) + "\n")
sys.stderr.flush()

for raw in sys.stdin:
    req = json.loads(raw)
    if req.get("method") == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req.get("id"),
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
        );
        write_fake_executable(&exe, script);
        let helper = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Installed,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let err = match CuaDriver::start_with_driver_callbacks(
            &launch,
            &manifest_text,
            DriverCallbacks {
                on_emergency_stop: None,
                on_human_input: None,
            },
        )
        .await
        {
            Ok(_) => panic!("an older helper generation must not start"),
            Err(err) => err.to_string(),
        };
        assert!(err.contains("older than GOAT 2 needs"), "{err}");
        assert!(err.contains("missing: overlayAck, framesPrivacy"), "{err}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn fd3_overlay_ack_human_input_and_channel_close() {
        let dir = tempfile::tempdir().unwrap();
        let ready_file = dir.path().join("fd3.ready");
        let exe = dir.path().join("fake-helper-fd3");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let version = pin::DRIVER_VERSION;
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

def fd3_loop():
    argv = sys.argv[1:]
    assert "--overlay-fd" in argv, f"missing --overlay-fd in {{argv!r}}"
    ov_fd = int(argv[argv.index("--overlay-fd") + 1])
    fd = os.dup(ov_fd)
    f_in = os.fdopen(fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        mode = cmd.get("mode")
        if mode == "ok":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif mode == "fail":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False, "reason": "panel_failed"}}) + "\n").encode())
        elif mode == "missing":
            os.write(ov_fd, (json.dumps({{"ack": seq}}) + "\n").encode())
        elif mode == "malformed":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": "true"}}) + "\n").encode())
        elif mode == "emit_human":
            # Send GOATCUA1-tagged event (must be filtered) then real keyboard event.
            os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5, "userData": {tag}}}}}) + "\n").encode())
            os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "keyboard", "ageMs": 15}}}}) + "\n").encode())
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif mode == "close":
            os.close(ov_fd)
            f_in.close()
            return
        # mode == "silent": intentionally do not ack

threading.Thread(target=fd3_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            bundle_id = bundle_id,
            ready_file = ready_file.display().to_string(),
            tag = DRIVER_EVENT_USER_DATA_TAG,
            version = version,
        );
        write_fake_executable(&exe, script);

        let helper = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let seen_human = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_clone = seen_human.clone();
        let mut driver = CuaDriver::start_with_driver_callbacks(
            &launch,
            &manifest_text,
            DriverCallbacks {
                on_emergency_stop: None,
                on_human_input: Some(std::sync::Arc::new(move |at, kind| {
                    seen_clone.lock().unwrap().push((at, kind));
                })),
            },
        )
        .await
        .expect("start fake helper");

        let wait_ready = std::time::Instant::now();
        while !ready_file.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide", "mode": "ok"}), Duration::from_secs(2))
                .await,
            OverlayHideOutcome::Confirmed
        );
        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "fail"}),
                    Duration::from_secs(2)
                )
                .await,
            OverlayHideOutcome::Unconfirmed(Some("panel_failed".into()))
        );
        for mode in ["missing", "malformed"] {
            assert_eq!(
                driver
                    .send_overlay_and_wait(
                        json!({"op": "hide", "mode": mode}),
                        Duration::from_secs(2)
                    )
                    .await,
                OverlayHideOutcome::Unconfirmed(None)
            );
        }
        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "silent"}),
                    Duration::from_millis(60)
                )
                .await,
            OverlayHideOutcome::TimedOut
        );
        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "emit_human"}),
                    Duration::from_secs(2)
                )
                .await,
            OverlayHideOutcome::Confirmed
        );
        let wait_hi = std::time::Instant::now();
        while seen_human.lock().unwrap().is_empty() {
            assert!(wait_hi.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let events = seen_human.lock().unwrap().clone();
        assert_eq!(
            events.len(),
            1,
            "GOATCUA1 pointer event must be ignored, only keyboard event delivered: {events:?}"
        );
        assert_eq!(
            events[0].1,
            Some(super::super::input_log::InputKind::Keyboard)
        );

        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "close"}),
                    Duration::from_secs(2)
                )
                .await,
            OverlayHideOutcome::ChannelClosed
        );
        driver.overlay_tx = None;
        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(1))
                .await,
            OverlayHideOutcome::ChannelClosed
        );
        driver.helper = None;
        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(1))
                .await,
            OverlayHideOutcome::NoChannel
        );
        driver.shutdown().await;
    }

    #[test]
    fn helper_bundle_ids_only_include_goat2_helpers() {
        for bundle_id in HELPER_BUNDLE_IDS {
            assert!(
                bundle_id.starts_with("si.goat.goat2."),
                "{bundle_id} must be a GOAT 2 helper bundle id"
            );
        }
        assert!(!HELPER_BUNDLE_IDS.contains(&"si.goat.desktop.nightly.computer-use"));
        assert!(!HELPER_BUNDLE_IDS.contains(&"si.goat.desktop.computer-use"));
        assert!(!HELPER_BUNDLE_IDS.contains(&"com.example.other"));
    }

    #[test]
    fn passed_env_includes_linux_desktop_session_variables() {
        let host = [
            ("XDG_DATA_HOME", "/home/me/.local/share"),
            ("SWAYSOCK", "/run/user/1000/sway-ipc.sock"),
            ("HYPRLAND_INSTANCE_SIGNATURE", "sig-123"),
            ("NIRI_SOCKET", "/run/user/1000/niri.sock"),
            ("KDE_FULL_SESSION", "true"),
            ("GNOME_SHELL_SESSION_MODE", "ubuntu"),
            ("AT_SPI_BUS_ADDRESS", "unix:path=/run/user/1000/at-spi/bus"),
            ("QT_ACCESSIBILITY", "1"),
            ("GTK_MODULES", "gail:atk-bridge"),
            ("UNRELATED_SECRET", "drop-me"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let env = launch().environment(host);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("XDG_DATA_HOME"), Some("/home/me/.local/share"));
        assert_eq!(get("SWAYSOCK"), Some("/run/user/1000/sway-ipc.sock"));
        assert_eq!(get("HYPRLAND_INSTANCE_SIGNATURE"), Some("sig-123"));
        assert_eq!(get("NIRI_SOCKET"), Some("/run/user/1000/niri.sock"));
        assert_eq!(get("KDE_FULL_SESSION"), Some("true"));
        assert_eq!(get("GNOME_SHELL_SESSION_MODE"), Some("ubuntu"));
        assert_eq!(
            get("AT_SPI_BUS_ADDRESS"),
            Some("unix:path=/run/user/1000/at-spi/bus")
        );
        assert_eq!(get("QT_ACCESSIBILITY"), Some("1"));
        assert_eq!(get("GTK_MODULES"), Some("gail:atk-bridge"));
        assert_eq!(get("UNRELATED_SECRET"), None);
    }

    #[test]
    fn passed_env_preserves_wayland_enable_and_xdg_config_home() {
        let host = [
            ("CUA_DRIVER_RS_ENABLE_WAYLAND", "1"),
            ("XDG_CONFIG_HOME", "/home/me/.config"),
            ("SECRET_TOKEN", "drop-me"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let env = launch().environment(host);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("CUA_DRIVER_RS_ENABLE_WAYLAND"), Some("1"));
        assert_eq!(get("XDG_CONFIG_HOME"), Some("/home/me/.config"));
        assert_eq!(get("SECRET_TOKEN"), None);
    }

    #[test]
    fn packaged_windows_and_linux_installs_fail_closed_without_bundled_driver() {
        let dir = tempfile::tempdir().unwrap();
        let env_driver = Some(std::ffi::OsString::from("/untrusted/cua-driver"));
        // Packaged Linux/Windows Electron desktop layout: .../resources/bin/goat2-host(.exe)
        let desktop_bin = dir.path().join("GOAT 2/resources/bin");
        std::fs::create_dir_all(&desktop_bin).unwrap();
        assert_eq!(
            choose_executable(Some(&desktop_bin.join("goat2-host")), env_driver.clone()),
            None
        );
        assert_eq!(
            choose_executable(
                Some(&desktop_bin.join("goat2-host.exe")),
                env_driver.clone()
            ),
            None
        );
        // Packaged server core archive: sibling runtime-manifest.json beside goat2-host
        let server_dir = dir.path().join("goat2-server");
        std::fs::create_dir_all(&server_dir).unwrap();
        std::fs::write(server_dir.join("runtime-manifest.json"), "{}").unwrap();
        assert_eq!(
            choose_executable(Some(&server_dir.join("goat2-host")), env_driver),
            None
        );
    }

    #[test]
    fn screenshot_validation_rejects_bad_magic_bad_mime_and_oversized_images() {
        // Spoofed MIME (SVG or PNG bytes claiming image/jpeg) must be withheld.
        let reply = reply_from_parts(
            "get_window_state",
            json!([
                {"type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz48L3N2Zz4="},
                {"type": "image", "mimeType": "image/jpeg", "data": "iVBORw0KGgo="},
                {"type": "image", "mimeType": "image/png", "data": "not-base64!!!"},
                {"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgo="}
            ]),
            None,
            false,
        )
        .unwrap();
        assert_eq!(reply.images.len(), 1, "only valid PNG image should pass");
        assert_eq!(reply.images[0].mime_type, "image/png");
        assert!(
            reply.text.contains("GOAT withheld a screenshot"),
            "withheld images must emit a note: {}",
            reply.text
        );

        // 25 MiB exact boundary: > 25 MiB is rejected BEFORE decoding without allocating the full payload.
        assert_eq!(
            withheld_screenshot_reason("image/png", "iVBORw0KGgo="),
            None
        );
        assert_eq!(withheld_screenshot_reason("image/jpeg", "/9j/4AAQ"), None);
        assert_eq!(
            withheld_screenshot_reason("image/gif", "R0lGODlh"),
            Some("it is not a PNG or JPEG image")
        );
        // Construct a base64 string whose decoded length is 25 MiB + 3 bytes (starts with PNG magic).
        let over_limit_b64_len = ((COMPUTER_USE_SCREENSHOT_MAX_BYTES / 3) + 2) * 4;
        let mut oversized = String::with_capacity(over_limit_b64_len);
        oversized.push_str("iVBORw0KGgoA");
        while oversized.len() < over_limit_b64_len {
            oversized.push('A');
        }
        assert_eq!(
            withheld_screenshot_reason("image/png", &oversized),
            Some("it is larger than 25 MiB")
        );
    }

    #[test]
    fn automation_and_manifest_refusal_mapping_matches_goat1_semantics() {
        // 1. automation_denied -> permissionsNotGranted / automation_not_allowed + block + note.
        let mut auto_denied = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{"type": "text", "text": "Apple Events denied"}],
                "structuredContent": {
                    "effect": "refused",
                    "code": "automation_denied"
                }
            }
        });
        type_automation_refusal(
            &mut auto_denied,
            Some(AutomationHolder::Helper),
            Some("com.apple.TextEdit"),
        );
        let sc = &auto_denied["result"]["structuredContent"];
        assert_eq!(sc["refused"], "permissionsNotGranted");
        assert_eq!(sc["detail"], "automation_not_allowed");
        assert_eq!(sc["app"], "com.apple.TextEdit");
        assert_eq!(sc["block"]["holder"], "helper");
        assert_eq!(sc["block"]["target"], "com.apple.TextEdit");
        assert_eq!(sc["block"]["missing"], json!(["automation"]));

        // 2. background_unavailable wrapping automation_timeout -> permissionsPending / automation_pending.
        let mut auto_timeout = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [],
                "structuredContent": {
                    "status": "refused",
                    "code": "background_unavailable",
                    "refusal": {
                        "message": "scripting interface did not complete (automation_timeout: timed out)"
                    }
                }
            }
        });
        type_automation_refusal(&mut auto_timeout, Some(AutomationHolder::App), None);
        assert_eq!(
            auto_timeout["result"]["structuredContent"]["refused"],
            "permissionsPending"
        );
        assert_eq!(
            auto_timeout["result"]["structuredContent"]["detail"],
            "automation_pending"
        );

        // 3. Manifest denial (permission_denied + "capability manifest") -> targetRefused / outside_manifest.
        let mut manifest_denied = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{"type": "text", "text": "denied by capability manifest"}],
                "structuredContent": {
                    "code": "permission_denied",
                    "effect": "refused"
                }
            }
        });
        type_manifest_refusal(&mut manifest_denied);
        assert_eq!(
            manifest_denied["result"]["structuredContent"]["refused"],
            "targetRefused"
        );
        assert_eq!(
            manifest_denied["result"]["structuredContent"]["detail"],
            "outside_manifest"
        );
        assert!(
            manifest_denied["result"]["content"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("not a missing macOS permission")))
        );

        // Non-manifest permission_denied passes through untouched.
        let mut normal_denied = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "content": [{"type": "text", "text": "missing accessibility"}],
                "structuredContent": {"code": "permission_denied"}
            }
        });
        type_manifest_refusal(&mut normal_denied);
        assert!(
            normal_denied["result"]["structuredContent"]
                .get("refused")
                .is_none()
        );
    }

    #[test]
    fn linux_systemd_display_hydration_only_fills_missing_allowlisted_keys() {
        let systemd_out = "\
WAYLAND_DISPLAY=wayland-0
DISPLAY=:0
XAUTHORITY=/run/user/1000/.mutter-Xwaylandauth.ABC
XDG_CURRENT_DESKTOP=ubuntu:GNOME
AT_SPI_BUS_ADDRESS=unix:path=/run/user/1000/at-spi/bus
GOAT2_MCP_TOKEN=must-never-leak
SSH_AUTH_SOCK=/run/user/1000/ssh
";
        // When DISPLAY and WAYLAND_DISPLAY are unset, hydrate allowlisted keys only without
        // overwriting pre-existing keys or leaking non-allowlisted secrets.
        let mut env = vec![("XDG_CURRENT_DESKTOP".into(), "existing-desktop".into())];
        merge_linux_systemd_display_env(&mut env, systemd_out);
        let get = |name: &str| env.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str());
        assert_eq!(get("WAYLAND_DISPLAY"), Some("wayland-0"));
        assert_eq!(get("DISPLAY"), Some(":0"));
        assert_eq!(
            get("XAUTHORITY"),
            Some("/run/user/1000/.mutter-Xwaylandauth.ABC")
        );
        assert_eq!(get("XDG_CURRENT_DESKTOP"), Some("existing-desktop"));
        assert_eq!(
            get("AT_SPI_BUS_ADDRESS"),
            Some("unix:path=/run/user/1000/at-spi/bus")
        );
        assert_eq!(get("GOAT2_MCP_TOKEN"), None);
        assert_eq!(get("SSH_AUTH_SOCK"), None);

        // When WAYLAND_DISPLAY is already set, hydration is a no-op.
        let mut already_graphical = vec![("WAYLAND_DISPLAY".into(), "wayland-1".into())];
        merge_linux_systemd_display_env(&mut already_graphical, systemd_out);
        assert_eq!(already_graphical.len(), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_never_retries_after_request_bytes_written() {
        use tokio::io::AsyncBufReadExt as _;

        let dir = tempfile::Builder::new()
            .prefix("cua-no-retry-")
            .tempdir_in("/tmp")
            .unwrap();
        let sock = dir.path().join("drop-after-read.sock");
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let accepts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let accepts_server = accepts.clone();
        let server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                accepts_server.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut reader = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                let _ = reader.read_line(&mut line).await;
                // Close connection immediately after reading request without answering.
                drop(reader);
            }
        });

        let req = DaemonRequest {
            method: "call".into(),
            name: Some("click".into()),
            args: Some(json!({"x": 10, "y": 20})),
            session_id: Some(HOST_CURSOR_SESSION.into()),
            observation_origin: Some(DaemonObservationOrigin::Direct),
        };
        let err = daemon_exchange_raw(
            sock.to_str().unwrap(),
            &req,
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, DaemonExchangeError::Transport(_)), "{err:?}");
        server.await.unwrap();
        assert_eq!(
            accepts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "post-write transport drop must never auto-retry a daemon call"
        );
    }

    #[test]
    fn default_transport_selects_embedded_daemon_for_direct_and_mcp_stdio_for_helper() {
        assert_eq!(
            launch().default_transport(),
            DriverTransport::EmbeddedDaemon
        );
        let helper = HelperApp {
            app: PathBuf::from("/Applications/Helper.app"),
            executable: PathBuf::from("/Applications/Helper.app/Contents/MacOS/Helper"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::helper::HelperSource::Bundled,
        };
        assert_eq!(
            DriverLaunch::through(helper, "/data/cua").default_transport(),
            DriverTransport::McpStdio
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn goat2_helper_passes_explicit_overlay_fd_and_inherits_only_that_socket() {
        use std::os::unix::io::AsRawFd;

        let dir = tempfile::tempdir().unwrap();
        let ready_file = dir.path().join("explicit-fd.ready");
        let meta_file = dir.path().join("explicit-fd.meta.json");
        let exe = dir.path().join("fake-helper-explicit-fd");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let version = pin::DRIVER_VERSION;

        // Open a CLOEXEC sentinel file in the parent so we prove the child never inherits
        // unrelated parent descriptors, and also occupy low fds so child_fd > 3.
        let sentinel_path = dir.path().join("sentinel.txt");
        std::fs::write(&sentinel_path, "secret-sentinel").unwrap();
        let sentinel_file = std::fs::File::open(&sentinel_path).unwrap();
        let sentinel_fd = sentinel_file.as_raw_fd();

        let script = format!(
            r#"#!/usr/bin/env python3
import errno, json, os, stat, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

argv = sys.argv[1:]
assert {overlay_flag:?} in argv, f"missing --overlay-fd in {{argv!r}}"
idx = argv.index({overlay_flag:?})
ov_fd = int(argv[idx + 1])

sentinel_inherited = True
try:
    os.fstat({sentinel_fd})
except OSError as e:
    if e.errno == errno.EBADF:
        sentinel_inherited = False
    else:
        raise

st = os.fstat(ov_fd)
assert stat.S_ISSOCK(st.st_mode), f"fd {{ov_fd}} is not a socket"

with open({meta_file:?}, "w") as mf:
    json.dump({{"ov_fd": ov_fd, "sentinel_inherited": sentinel_inherited, "argv": argv}}, mf)
    mf.flush()

def overlay_loop():
    dup_fd = os.dup(ov_fd)
    f_in = os.fdopen(dup_fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        if cmd.get("mode") == "person_stop":
            os.write(ov_fd, b'{{"personStop":"person_esc"}}\n')
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif cmd.get("op") == "hide":
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=overlay_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            bundle_id = bundle_id,
            overlay_flag = OVERLAY_FD_ARG,
            sentinel_fd = sentinel_fd,
            meta_file = meta_file.display().to_string(),
            ready_file = ready_file.display().to_string(),
            version = version,
        );
        write_fake_executable(&exe, script);

        let helper = HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let stops = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stops_clone = stops.clone();
        let driver = CuaDriver::start_with_callbacks(
            &launch,
            &manifest_text,
            Some(std::sync::Arc::new(move |reason| {
                stops_clone.lock().unwrap().push(reason);
            })),
        )
        .await
        .expect("start GOAT 2 fake helper");

        let wait_ready = std::time::Instant::now();
        while !ready_file.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let meta: Value =
            serde_json::from_str(&std::fs::read_to_string(&meta_file).unwrap()).unwrap();
        assert_eq!(
            meta["sentinel_inherited"].as_bool(),
            Some(false),
            "unrelated CLOEXEC sentinel fd must not be inherited: {meta}"
        );
        assert!(
            meta["ov_fd"].as_i64().is_some_and(|fd| fd >= 3),
            "explicit --overlay-fd must be >= 3: {meta}"
        );

        assert_eq!(
            driver
                .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(2))
                .await,
            OverlayHideOutcome::Confirmed
        );
        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "person_stop"}),
                    Duration::from_secs(2)
                )
                .await,
            OverlayHideOutcome::Confirmed
        );
        let wait_stop = std::time::Instant::now();
        while stops.lock().unwrap().is_empty() {
            assert!(wait_stop.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            stops.lock().unwrap().as_slice(),
            &[super::super::leases::EMERGENCY_STOP_ESC_REASON.to_owned()]
        );

        drop(sentinel_file);
        driver.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn older_installed_goat2_helper_without_overlay_fd_flag_support_keeps_safety_channel() {
        // Simulates an older signed GOAT 2 Installed helper retained across a busy/deferred/
        // rejected update or grant-loss rollback (helper.rs:1403-1417, 1464-1477, 1659-1674):
        // it ignores unknown CLI flags like `--overlay-fd` and attaches strictly to fixed fd 3.
        let dir = tempfile::tempdir().unwrap();
        let ready_file = dir.path().join("old-installed.ready");
        let exe = dir.path().join("fake-older-installed-goat2-helper");
        let bundle_id = "si.goat.goat2.computer-use";
        let version = pin::DRIVER_VERSION;

        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, stat, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

# Older GOAT 2 Overlay.swift ignores --overlay-fd and hardcodes channel = 3.
st = os.fstat(3)
assert stat.S_ISSOCK(st.st_mode), "older installed GOAT 2 helper expects overlay socket on fd 3"

def legacy_fd3_loop():
    dup_fd = os.dup(3)
    f_in = os.fdopen(dup_fd, "r", buffering=1)
    with open({ready_file:?}, "w") as rf:
        rf.write("ready\n")
        rf.flush()
    for line in f_in:
        msg = json.loads(line)
        seq = msg.get("seq", 0)
        cmd = msg.get("command", {{}})
        if cmd.get("mode") == "person_stop":
            os.write(3, b'{{"personStop":"person_esc"}}\n')
            os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
        elif cmd.get("op") == "hide":
            os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=legacy_fd3_loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    method = req.get("method")
    req_id = req.get("id")
    if method == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
            bundle_id = bundle_id,
            ready_file = ready_file.display().to_string(),
            version = version,
        );
        write_fake_executable(&exe, script);

        let helper = HelperApp {
            app: dir.path().join("GOAT Computer Use.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Installed,
        };
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let stops = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stops_clone = stops.clone();
        let driver = CuaDriver::start_with_callbacks(
            &launch,
            &manifest_text,
            Some(std::sync::Arc::new(move |reason| {
                stops_clone.lock().unwrap().push(reason);
            })),
        )
        .await
        .expect("start older installed GOAT 2 helper");

        let wait_ready = std::time::Instant::now();
        while !ready_file.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(
            driver
                .send_overlay_and_wait(
                    json!({"op": "hide", "mode": "person_stop"}),
                    Duration::from_secs(2)
                )
                .await,
            OverlayHideOutcome::Confirmed
        );
        let wait_stop = std::time::Instant::now();
        while stops.lock().unwrap().is_empty() {
            assert!(wait_stop.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            stops.lock().unwrap().as_slice(),
            &[super::super::leases::EMERGENCY_STOP_ESC_REASON.to_owned()]
        );

        driver.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concurrent_unrelated_spawns_never_inherit_overlay_socket_or_pipes() {
        // Proves that launching CUA helpers never leaves non-CLOEXEC sockets or stdio pipes in
        // the parent process: unrelated concurrent `Command::spawn` calls (e.g. engine/agent
        // spawns) must never inherit any non-baseline Unix socket OR any CUA anonymous FIFO pipe
        // (identified by `state_dir`'s `st_dev`, distinguishing our atomic `O_CLOEXEC` FIFOs from
        // `st_dev == 0` `pipe()` fds created by unrelated parallel Rust tests calling std::Command).
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().unwrap();
        let state_dev = std::fs::metadata(dir.path()).unwrap().dev();
        let probe_exe = dir.path().join("unrelated-fd-probe");
        write_fake_executable(
            &probe_exe,
            format!(
                r#"#!/usr/bin/env python3
import errno, json, os, stat, sys
STATE_DEV = {state_dev}
descriptors = []
for fd in range(3, 128):
    try:
        st = os.fstat(fd)
        if stat.S_ISSOCK(st.st_mode) or (stat.S_ISFIFO(st.st_mode) and st.st_dev == STATE_DEV):
            descriptors.append([fd, stat.S_IFMT(st.st_mode), st.st_dev, st.st_ino])
    except OSError as e:
        if e.errno != errno.EBADF:
            raise
if len(sys.argv) > 1 and sys.argv[1] == "--dump":
    sys.stdout.write(json.dumps(descriptors))
    sys.exit(0)
baseline = {{tuple(x) for x in json.loads(sys.argv[1])}}
leaked = [d for d in descriptors if tuple(d) not in baseline]
if leaked:
    sys.stderr.write(f"LEAKED_FDS={{leaked}}\n")
    sys.exit(2)
"#,
                state_dev = state_dev,
            ),
        );
        let baseline_out = std::process::Command::new(&probe_exe)
            .arg("--dump")
            .output()
            .expect("baseline unrelated probe");
        assert!(baseline_out.status.success());
        let baseline_json = String::from_utf8(baseline_out.stdout).unwrap();

        let helper_exe = dir.path().join("fake-helper-concurrent");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let version = pin::DRIVER_VERSION;
        write_fake_executable(
            &helper_exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, sys, threading

sys.stderr.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["watch", "sessions", "overlayAck"]}}) + "\n")
sys.stderr.flush()

argv = sys.argv[1:]
ov_fd = int(argv[argv.index("--overlay-fd") + 1])

def loop():
    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as f_in:
        for line in f_in:
            msg = json.loads(line)
            seq = msg.get("seq", 0)
            os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())

threading.Thread(target=loop, daemon=True).start()

for raw in sys.stdin:
    req = json.loads(raw)
    if req.get("method") == "initialize":
        resp = {{
            "jsonrpc": "2.0",
            "id": req.get("id"),
            "result": {{
                "protocolVersion": req.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}
        sys.stdout.write(json.dumps(resp) + "\n")
        sys.stdout.flush()
"#,
                bundle_id = bundle_id,
                version = version,
            ),
        );

        let stop_probes = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let completed_probes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let leaked_probes = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));

        let mut probe_threads = Vec::new();
        for _ in 0..2 {
            let stop = stop_probes.clone();
            let completed = completed_probes.clone();
            let leaked = leaked_probes.clone();
            let exe = probe_exe.clone();
            let baseline = baseline_json.clone();
            probe_threads.push(std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    // Production spawns take the spawn lock (spawn_guard); the overlay socket is
                    // protected against those, so the probes take it too.
                    let out = goat2_engine_api::spawn_guard::spawn_locked(|| {
                        std::process::Command::new(&exe)
                            .arg(&baseline)
                            .stdout(std::process::Stdio::null())
                            .stderr(std::process::Stdio::piped())
                            .spawn()
                    })
                    .expect("spawn unrelated probe")
                    .wait_with_output()
                    .expect("wait for unrelated probe");
                    if !out.status.success() {
                        leaked.lock().unwrap().push(format!(
                            "status={:?} stderr={}",
                            out.status,
                            String::from_utf8_lossy(&out.stderr)
                        ));
                    }
                    completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }));
        }

        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        for round in 0..6 {
            let helper = HelperApp {
                app: dir.path().join("FakeHelper.app"),
                executable: helper_exe.clone(),
                bundle_id: bundle_id.to_owned(),
                source: super::super::helper::HelperSource::Bundled,
            };
            let launch = DriverLaunch::through(helper, dir.path().join(format!("cua-{round}")));
            let driver = CuaDriver::start(&launch, &manifest_text)
                .await
                .expect("start helper concurrently with unrelated spawns");
            assert_eq!(
                driver
                    .send_overlay_and_wait(json!({"op": "hide"}), Duration::from_secs(2))
                    .await,
                OverlayHideOutcome::Confirmed
            );
            driver.shutdown().await;
        }

        // Wait until at least 8 unrelated spawns have run concurrently before stopping them.
        let wait_probes = std::time::Instant::now();
        while completed_probes.load(std::sync::atomic::Ordering::Relaxed) < 8 {
            assert!(wait_probes.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        stop_probes.store(true, std::sync::atomic::Ordering::Relaxed);
        for handle in probe_threads {
            handle.join().unwrap();
        }
        let leaks = leaked_probes.lock().unwrap().clone();
        assert!(
            leaks.is_empty(),
            "unrelated concurrent spawns inherited socket/pipe fd(s): {leaks:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn posix_spawn_lifecycle_serializes_kill_now_cancellation_and_reap() {
        use std::os::unix::process::CommandExt;

        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("stubborn.ready");
        let script = dir.path().join("stubborn-reap.py");
        write_fake_executable(
            &script,
            format!(
                r#"#!/usr/bin/env python3
import signal, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
with open({ready:?}, "w") as rf:
    rf.write("ready\n")
    rf.flush()
while True:
    time.sleep(0.05)
"#,
                ready = ready.display().to_string(),
            ),
        );

        let child = spawn_fake_child(std::process::Command::new(&script).process_group(0)).unwrap();
        let raw_pid = libc::pid_t::try_from(child.id()).unwrap();
        // Transfer reap ownership to ChildLifecycle (prevent std::process::Child from racing).
        std::mem::forget(child);
        let wait_ready = std::time::Instant::now();
        while !ready.exists() {
            assert!(wait_ready.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let lifecycle = macos_spawn::ChildLifecycle::new(raw_pid);
        assert!(lifecycle.is_running());

        // Start a graceful wait and cancel it mid-flight, then race force_kill_and_start_reap +
        // signal calls from multiple tasks; exactly one reaper must run and all post-reap
        // signals must return false.
        let lc_cancel = std::sync::Arc::clone(&lifecycle);
        let _ = tokio::time::timeout(
            Duration::from_millis(30),
            lc_cancel.wait_or_kill_and_reap(Duration::from_secs(10)),
        )
        .await;

        let mut tasks = Vec::new();
        for _ in 0..4 {
            let lc = std::sync::Arc::clone(&lifecycle);
            tasks.push(tokio::spawn(async move {
                let _ = lc.signal(true, libc::SIGTERM);
                lc.force_kill_and_start_reap();
                lc.wait_or_kill_and_reap(Duration::from_secs(2)).await;
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert!(lifecycle.is_reaped());
        assert!(!lifecycle.is_running());
        assert!(!lifecycle.signal(true, libc::SIGKILL));
        assert!(!is_child_leader_unreaped(raw_pid as u32));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn reaping_state_counts_as_alive_until_reaped() {
        let lifecycle = macos_spawn::ChildLifecycle::new(1);
        lifecycle.set_reaping_for_test();
        assert!(
            lifecycle.is_alive(true),
            "Reaping must remain alive/unconfirmed until waitpid + group drain finish"
        );
        assert!(lifecycle.is_alive(false));
        lifecycle.set_reaped_for_test();
        assert!(!lifecycle.is_alive(true));
        assert!(!lifecycle.is_alive(false));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn fifo_async_reader_reports_eof_promptly_when_writer_closes() {
        use std::os::fd::AsRawFd;
        use tokio::io::AsyncBufReadExt;

        let dir = tempfile::tempdir().unwrap();
        let (read_fd, write_fd) =
            macos_spawn::make_atomic_cloexec_pipe_for_test(dir.path()).unwrap();
        let reader = macos_spawn::spawn_fifo_async_reader_for_test(read_fd).unwrap();
        let mut lines = tokio::io::BufReader::new(reader).lines();

        let msg = b"hello\n";
        let written = unsafe {
            libc::write(
                write_fd.as_raw_fd(),
                msg.as_ptr().cast::<libc::c_void>(),
                msg.len(),
            )
        };
        assert_eq!(written, msg.len() as isize);

        let first = tokio::time::timeout(Duration::from_secs(2), lines.next_line())
            .await
            .expect("first line arrives")
            .unwrap();
        assert_eq!(first.as_deref(), Some("hello"));

        let eof_task = tokio::spawn(async move { lines.next_line().await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        drop(write_fd);

        let eof = tokio::time::timeout(Duration::from_secs(2), eof_task)
            .await
            .expect("FIFO EOF must wake promptly on writer close (no macOS kqueue hang)")
            .unwrap()
            .unwrap();
        assert_eq!(eof, None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn transport_eof_persists_when_marked_before_first_subscriber() {
        // When EOF happens between tool calls, no watch::Receiver exists yet; `send_replace(true)`
        // must still retain the closed state for both `is_transport_eof()` and later subscribers.
        let lifecycle = macos_spawn::ChildLifecycle::new(1);
        assert!(!lifecycle.is_transport_eof());
        lifecycle.mark_transport_eof();
        assert!(
            lifecycle.is_transport_eof(),
            "mark_transport_eof must retain true with zero active receivers"
        );
        let rx = lifecycle.subscribe_transport_eof();
        assert!(
            *rx.borrow(),
            "subscriber attached after EOF must immediately observe true"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn stale_or_non_child_pid_never_signals_and_transitions_to_reaped() {
        use std::os::unix::process::CommandExt;

        // 1. Live non-child PID (our own process): signaling would kill this test process;
        //    `ChildLifecycle` must confirm `NotOurChild` (`ECHILD`), send zero signals, and mark
        //    itself `Reaped`.
        let self_pid = libc::pid_t::try_from(std::process::id()).unwrap();
        let non_child = macos_spawn::ChildLifecycle::new(self_pid);
        assert!(!non_child.signal(true, libc::SIGKILL));
        assert!(!non_child.is_alive(true));
        assert!(non_child.is_reaped());

        // 2. Stale already-reaped child PID: must never signal even if the OS later reuses it.
        let mut child =
            spawn_fake_child(std::process::Command::new("/usr/bin/true").process_group(0)).unwrap();
        let stale_pid = libc::pid_t::try_from(child.id()).unwrap();
        let status = child.wait().unwrap();
        assert!(status.success());

        let stale = macos_spawn::ChildLifecycle::new(stale_pid);
        assert!(!stale.signal(true, libc::SIGKILL));
        assert!(!stale.is_alive(true));
        assert!(stale.is_reaped());
        stale.force_kill_and_start_reap();
        assert!(stale.is_reaped());
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn zombie_leader_stays_unreaped_while_pgrp_descendant_lives_then_reaps_cleanly() {
        use std::os::unix::process::CommandExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("leader-with-descendant.py");
        let desc_pid_file = dir.path().join("desc.pid");
        let desc_ready = dir.path().join("desc.ready");
        write_fake_executable(
            &script,
            format!(
                r#"#!/usr/bin/env python3
import os, time
pid = os.fork()
if pid == 0:
    with open({desc_pid:?}, "w") as f:
        f.write(str(os.getpid()))
    with open({desc_ready:?}, "w") as f:
        f.write("ready\n")
    while True:
        time.sleep(0.05)
os._exit(0)
"#,
                desc_pid = desc_pid_file.display().to_string(),
                desc_ready = desc_ready.display().to_string(),
            ),
        );

        let child = spawn_fake_child(std::process::Command::new(&script).process_group(0)).unwrap();
        let leader_pid = libc::pid_t::try_from(child.id()).unwrap();
        // Transfer reap ownership to ChildLifecycle so std::process::Child never races waitpid.
        std::mem::forget(child);
        let lifecycle = macos_spawn::ChildLifecycle::new(leader_pid);
        struct ReapOnDrop(std::sync::Arc<macos_spawn::ChildLifecycle>);
        impl Drop for ReapOnDrop {
            fn drop(&mut self) {
                self.0.force_kill_and_start_reap();
            }
        }
        let _cleanup = ReapOnDrop(std::sync::Arc::clone(&lifecycle));

        // Wait until descendant is live AND leader has exited into zombie state.
        let wait_start = std::time::Instant::now();
        while !desc_ready.exists() || lifecycle.is_running() {
            assert!(
                wait_start.elapsed() < Duration::from_secs(10),
                "descendant started and leader became zombie"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let desc_pid: libc::pid_t = std::fs::read_to_string(&desc_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        // While the descendant is alive, `is_alive(true)` must report true AND keep the zombie
        // leader unreaped as our kernel ownership anchor for PGID `leader_pid`.
        assert!(lifecycle.is_alive(true));
        assert!(
            !lifecycle.is_reaped(),
            "leader must stay unreaped while PGID descendant is alive"
        );
        assert!(
            is_child_leader_unreaped(leader_pid as u32),
            "zombie leader must remain kernel-anchored until PGID drains"
        );

        // Now force-kill and drain: reaper kills PGID while leader stays unreaped, then reaps
        // leader only once the descendant has exited.
        lifecycle.force_kill_and_start_reap();
        lifecycle.wait_until_reap_cycle_ends_for_test().await;

        assert!(lifecycle.is_reaped());
        assert!(!lifecycle.is_alive(true));
        assert!(!is_child_leader_unreaped(leader_pid as u32));
        // Descendant must be gone (no leaked child process).
        let desc_check = unsafe { libc::kill(desc_pid, 0) };
        assert!(
            desc_check != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH),
            "descendant {desc_pid} must be dead after ownership-safe PGID drain"
        );
    }

    #[cfg(unix)]
    fn write_mock_embedded_daemon(
        script_path: &Path,
        version: &str,
        embedded: bool,
        log_path: &Path,
        spawn_grandchild_pid_file: Option<&Path>,
    ) {
        let gc_block = match spawn_grandchild_pid_file {
            Some(pid_file) => format!(
                r#"
import subprocess
gc = subprocess.Popen(["/bin/sleep", "30"])
with open({pid_file:?}, "w") as pf:
    pf.write(str(gc.pid))
    pf.flush()
"#,
                pid_file = pid_file.display().to_string(),
            ),
            None => String::new(),
        };
        let embedded_py = if embedded { "True" } else { "False" };
        write_fake_executable(
            script_path,
            format!(
                r#"#!/usr/bin/env python3
import json, os, socket, sys, threading

LOG_PATH = {log_path:?}

def log(obj):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(obj) + "\n")
        f.flush()

log({{"argv": sys.argv[1:]}})
if "--socket" not in sys.argv:
    sys.exit(2)
sock_path = sys.argv[sys.argv.index("--socket") + 1]
{gc_block}
stop_event = threading.Event()
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)
srv.settimeout(0.05)

def watch_stdin():
    try:
        sys.stdin.read()
    finally:
        log({{"stdin_eof": True}})
        stop_event.set()

threading.Thread(target=watch_stdin, daemon=True).start()

seen_turns = set()
frame_calls = 0

while not stop_event.is_set():
    try:
        conn, _ = srv.accept()
    except socket.timeout:
        continue
    except OSError:
        break
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8").strip())
        log({{"req": req}})
        method = req.get("method")
        if method == "metadata":
            resp = {{
                "ok": True,
                "result": {{
                    "driver_version": {version:?},
                    "embedded": {embedded_py},
                    "pid": os.getpid(),
                }},
            }}
        elif method == "call":
            name = req.get("name")
            args = req.get("args") or {{}}
            if name == "list_apps":
                resp = {{
                    "ok": True,
                    "result": {{
                        "content": [{{"type": "text", "text": "ok"}}],
                        "structuredContent": {{"apps": [{{"pid": 42, "name": "Demo", "bundle_id": "com.example.demo"}}]}},
                        "isError": False,
                    }},
                }}
            else:
                resp = {{
                    "ok": True,
                    "result": {{
                        "content": [{{"type": "text", "text": "ok"}}],
                        "structuredContent": {{"echo": name, "args": args, "origin": req.get("observation_origin")}},
                        "isError": False,
                    }},
                }}
        elif method == "turn_ended":
            args = req.get("args") or {{}}
            key = (args.get("session_id"), args.get("turn_id"))
            replay = key in seen_turns
            seen_turns.add(key)
            resp = {{
                "ok": True,
                "result": {{
                    "session_id": args.get("session_id"),
                    "turn_id": args.get("turn_id"),
                    "reason": args.get("reason"),
                    "idempotent_replay": replay,
                    "released_held_inputs": 0 if replay else 1,
                    "released_leases": 0 if replay else 1,
                    "cursor_parked": True,
                    "handles_closed": True,
                }},
            }}
        elif method == "host_cursor_frame":
            frame_calls += 1
            args = req.get("args") or {{}}
            if frame_calls == 2:
                outcome = "not_delivered"
            elif args.get("generation") == 0:
                outcome = "stale"
            else:
                outcome = "applied"
            resp = {{"ok": True, "result": {{"outcome": outcome}}}}
        elif method == "host_cursor_forget":
            resp = {{"ok": True, "result": {{"forgotten": True}}}}
        elif method == "shutdown":
            resp = {{"ok": True, "result": {{"shutdown": True}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
            stop_event.set()
            break
        else:
            resp = {{"ok": False, "error": f"Unknown method: {{method}}", "exit_code": 65}}
        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))

srv.close()
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass
"#,
                log_path = log_path.display().to_string(),
                version = version,
                embedded_py = embedded_py,
                gc_block = gc_block,
            ),
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_verifies_metadata_routes_calls_turn_ended_cursor_frames_and_shuts_down()
     {
        use std::os::unix::fs::PermissionsExt as _;

        // Keep tempdir short under /tmp so the Unix sun_path stays well under 104 bytes on macOS.
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = dir.path().join("mock-daemon.py");
        let log = dir.path().join("daemon.jsonl");
        let state_dir = dir.path().join("cua");
        write_mock_embedded_daemon(&exe, pin::DRIVER_VERSION, true, &log, None);

        let launch = DriverLaunch {
            executable: exe,
            state_dir: state_dir.clone(),
            helper: None,
        };
        let manifest_text =
            manifest::capability_manifest(&[], Some(&["list_apps", "check_permissions"]));
        let driver = CuaDriver::start_with_transport(
            &launch,
            DriverTransport::EmbeddedDaemon,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
        )
        .await
        .expect("embedded daemon starts");

        assert_eq!(driver.transport(), DriverTransport::EmbeddedDaemon);
        assert_eq!(driver.version(), pin::DRIVER_VERSION);
        assert!(driver.is_child_running());
        assert!(!driver.is_connection_lost());

        // Socket parent directory must be strictly 0700.
        let mode = std::fs::metadata(&state_dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);

        // Typed/raw call routes with method="call" and observation_origin="direct".
        let reply = driver
            .call_raw("check_permissions", json!({"probe": true}))
            .await
            .expect("call_raw over embedded daemon");
        assert_eq!(
            reply.structured.as_ref().unwrap()["origin"],
            json!("direct")
        );

        // Envelope call works identically to MCP.
        let env_reply = driver
            .call_envelope(
                "list_apps",
                json!({}),
                tokio::time::Instant::now() + Duration::from_secs(5),
            )
            .await;
        assert_eq!(env_reply.envelope["status"], json!("settled"));
        assert_eq!(
            env_reply.envelope["result"]["structuredContent"]["apps"][0]["pid"],
            json!(42)
        );

        // turn_ended RPC works and replays idempotently.
        let t1 = driver
            .send_turn_ended(
                HOST_CURSOR_SESSION,
                "turn-1",
                TurnEndReason::Stop,
                Duration::from_secs(2),
            )
            .await
            .expect("turn_ended")
            .expect("embedded daemon returns outcome");
        assert!(!t1.idempotent_replay);
        assert_eq!(t1.released_held_inputs, 1);
        assert!(t1.cursor_parked);

        let t1_replay = driver
            .send_turn_ended(
                HOST_CURSOR_SESSION,
                "turn-1",
                TurnEndReason::Stop,
                Duration::from_secs(2),
            )
            .await
            .expect("turn_ended replay")
            .expect("outcome");
        assert!(t1_replay.idempotent_replay);
        assert_eq!(t1_replay.released_held_inputs, 0);

        // Monotonic cursor frames via HostCursorEmitter + host_cursor_forget.
        let mut emitter = super::super::cursor_sync::HostCursorEmitter::new();
        let (f1, o1) = super::super::cursor_sync::emit_host_cursor_frame(
            &driver,
            &mut emitter,
            "t1:win:7",
            100.0,
            200.0,
            true,
            false,
        )
        .await
        .unwrap();
        assert_eq!((f1.epoch, f1.generation, o1), (1, 1, FrameOutcome::Applied));
        assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

        // Second call returns NotDelivered from mock -> acked generation must stay (1, 1).
        let (f2, o2) = super::super::cursor_sync::emit_host_cursor_frame(
            &driver,
            &mut emitter,
            "t1:win:7",
            110.0,
            210.0,
            true,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            (f2.epoch, f2.generation, o2),
            (1, 2, FrameOutcome::NotDelivered)
        );
        assert_eq!(emitter.acked_generation("t1:win:7"), Some((1, 1)));

        // Non-finite coords return NotDelivered without hitting the daemon.
        assert_eq!(
            driver
                .send_host_cursor_frame(&HostCursorFrame {
                    epoch: 1,
                    generation: 3,
                    key: "t1:win:7".into(),
                    x: f64::NAN,
                    y: 210.0,
                    visible: true,
                    pressed: false,
                })
                .await,
            FrameOutcome::NotDelivered
        );

        assert!(
            super::super::cursor_sync::forget_host_cursor(&driver, &mut emitter, "t1:win:7").await
        );
        assert_eq!(emitter.acked_generation("t1:win:7"), None);

        assert!(driver.shutdown().await, "clean embedded daemon shutdown");
        assert!(!state_dir.join(DAEMON_SOCKET_FILE).exists());

        // Verify spawn CLI flags included serve --embedded --socket <path> --parent-liveness-stdio.
        let logged: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let argv = logged[0]["argv"].as_array().unwrap();
        assert_eq!(argv[0], json!("serve"));
        assert!(argv.contains(&json!("--embedded")));
        assert!(argv.contains(&json!("--socket")));
        assert!(argv.contains(&json!("--parent-liveness-stdio")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_fails_closed_on_wrong_version_or_non_embedded_metadata() {
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-bad-")
            .tempdir_in("/tmp")
            .unwrap();
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));

        // 1. Wrong version -> CuaError::Version.
        let bad_ver = dir.path().join("bad-ver.py");
        let log1 = dir.path().join("bad-ver.jsonl");
        write_mock_embedded_daemon(&bad_ver, "0.0.1-wrong", true, &log1, None);
        let launch1 = DriverLaunch {
            executable: bad_ver,
            state_dir: dir.path().join("s1"),
            helper: None,
        };
        let err1 = CuaDriver::start_with_transport(
            &launch1,
            DriverTransport::EmbeddedDaemon,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
        )
        .await
        .err()
        .expect("wrong version must fail closed");
        assert!(
            matches!(err1, CuaError::Version { ref got } if got == "0.0.1-wrong"),
            "{err1:?}"
        );

        // 2. embedded == false -> CuaError::Start.
        let non_emb = dir.path().join("non-emb.py");
        let log2 = dir.path().join("non-emb.jsonl");
        write_mock_embedded_daemon(&non_emb, pin::DRIVER_VERSION, false, &log2, None);
        let launch2 = DriverLaunch {
            executable: non_emb,
            state_dir: dir.path().join("s2"),
            helper: None,
        };
        let err2 = CuaDriver::start_with_transport(
            &launch2,
            DriverTransport::EmbeddedDaemon,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
        )
        .await
        .err()
        .expect("non-embedded daemon must fail closed");
        assert!(matches!(err2, CuaError::Start(_)), "{err2:?}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn embedded_daemon_exits_on_stdin_liveness_eof_and_tears_down_process_group() {
        let dir = tempfile::Builder::new()
            .prefix("cua-emb-eof-")
            .tempdir_in("/tmp")
            .unwrap();
        let exe = dir.path().join("liveness-daemon.py");
        let log = dir.path().join("liveness.jsonl");
        let gc_pid_file = dir.path().join("gc.pid");
        write_mock_embedded_daemon(&exe, pin::DRIVER_VERSION, true, &log, Some(&gc_pid_file));

        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let driver = CuaDriver::start_with_transport(
            &launch,
            DriverTransport::EmbeddedDaemon,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
        )
        .await
        .expect("liveness daemon starts");

        let wait_gc = std::time::Instant::now();
        while !gc_pid_file.exists() {
            assert!(wait_gc.elapsed() < Duration::from_secs(5));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let gc_pid: libc::pid_t = std::fs::read_to_string(&gc_pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 checks grandchild existence.
        assert_eq!(unsafe { libc::kill(gc_pid, 0) }, 0);

        let mut kill = driver.kill_handle();
        assert!(kill.is_alive());
        kill.kill_now_with_grace(Duration::from_millis(150));

        // Dropping/shutting down must confirm both daemon and grandchild are gone.
        let _ = driver.shutdown().await;
        let wait_dead = std::time::Instant::now();
        while unsafe { libc::kill(gc_pid, 0) } == 0 {
            assert!(
                wait_dead.elapsed() < Duration::from_secs(5),
                "grandchild {gc_pid} in direct embedded daemon process group must be terminated"
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        let contents = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            contents.contains("\"stdin_eof\": true") || !kill.is_alive(),
            "parent-liveness stdin close or process group kill must stop daemon"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mcp_stdio_driver_falls_back_cleanly_for_turn_ended_and_cursor_rpcs() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-mcp-direct.py");
        let version = pin::DRIVER_VERSION;
        write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, sys
for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({{
            "jsonrpc": "2.0",
            "id": msg.get("id"),
            "result": {{
                "protocolVersion": "2025-03-26",
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {version:?}}},
            }},
        }}) + "\n")
        sys.stdout.flush()
"#
            ),
        );
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let manifest_text = manifest::capability_manifest(&[], Some(&["check_permissions"]));
        let driver = CuaDriver::start(&launch, &manifest_text)
            .await
            .expect("mcp stdio starts");
        assert_eq!(driver.transport(), DriverTransport::McpStdio);
        assert_eq!(
            driver
                .send_turn_ended(
                    HOST_CURSOR_SESSION,
                    "turn-1",
                    TurnEndReason::Stop,
                    Duration::from_secs(1),
                )
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            driver
                .send_host_cursor_frame(&HostCursorFrame {
                    epoch: 1,
                    generation: 1,
                    key: "t1:win:7".into(),
                    x: 10.0,
                    y: 20.0,
                    visible: true,
                    pressed: false,
                })
                .await,
            FrameOutcome::NotDelivered
        );
        assert!(!driver.send_host_cursor_forget("t1:win:7").await);
        driver.shutdown().await;
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn windows_named_pipe_mock_daemon_handles_metadata_call_turn_ended_and_cursor_frames() {
        use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
        use tokio::net::windows::named_pipe::ServerOptions;

        let dir = tempfile::tempdir().unwrap();
        let endpoint = prepare_daemon_endpoint(dir.path()).unwrap();
        assert!(endpoint.starts_with(r"\\.\pipe\cua-driver-host-"));

        let server_ep = endpoint.clone();
        let server_task = tokio::spawn(async move {
            let mut first = true;
            for _ in 0..5 {
                let mut opts = ServerOptions::new();
                opts.reject_remote_clients(true);
                if first {
                    opts.first_pipe_instance(true);
                    first = false;
                }
                let server = opts.create(&server_ep).unwrap();
                server.connect().await.unwrap();
                let mut reader = BufReader::new(server);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                let req: DaemonRequest = serde_json::from_str(line.trim_end()).unwrap();
                let resp = match req.method.as_str() {
                    "metadata" => DaemonResponse {
                        ok: true,
                        result: Some(json!({
                            "driver_version": pin::DRIVER_VERSION,
                            "embedded": true,
                            "pid": std::process::id(),
                        })),
                        error: None,
                        exit_code: None,
                    },
                    "call" => DaemonResponse {
                        ok: true,
                        result: Some(json!({
                            "content": [{"type": "text", "text": "ok"}],
                            "structuredContent": {"origin": req.observation_origin},
                            "isError": false,
                        })),
                        error: None,
                        exit_code: None,
                    },
                    "turn_ended" => DaemonResponse {
                        ok: true,
                        result: Some(json!({
                            "session_id": HOST_CURSOR_SESSION,
                            "turn_id": "turn-win",
                            "reason": "interrupt",
                            "idempotent_replay": false,
                            "released_held_inputs": 1,
                            "released_leases": 0,
                            "cursor_parked": true,
                            "handles_closed": true,
                        })),
                        error: None,
                        exit_code: None,
                    },
                    "host_cursor_frame" => DaemonResponse {
                        ok: true,
                        result: Some(json!({"outcome": "applied"})),
                        error: None,
                        exit_code: None,
                    },
                    "host_cursor_forget" => DaemonResponse {
                        ok: true,
                        result: Some(json!({"forgotten": true})),
                        error: None,
                        exit_code: None,
                    },
                    other => DaemonResponse {
                        ok: false,
                        result: None,
                        error: Some(format!("unexpected method: {other}")),
                        exit_code: Some(65),
                    },
                };
                let wire = serde_json::to_string(&resp).unwrap() + "\n";
                reader.get_mut().write_all(wire.as_bytes()).await.unwrap();
                reader.get_mut().flush().await.unwrap();
            }
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let meta = daemon_exchange_raw(
            &endpoint,
            &DaemonRequest {
                method: "metadata".into(),
                name: None,
                args: None,
                session_id: None,
                observation_origin: Some(DaemonObservationOrigin::Direct),
            },
            deadline,
        )
        .await
        .unwrap();
        assert!(meta.ok);
        assert_eq!(meta.result.unwrap()["driver_version"], pin::DRIVER_VERSION);

        let call = daemon_exchange_raw(
            &endpoint,
            &DaemonRequest {
                method: "call".into(),
                name: Some("check_permissions".into()),
                args: Some(json!({})),
                session_id: Some(HOST_CURSOR_SESSION.into()),
                observation_origin: Some(DaemonObservationOrigin::Direct),
            },
            deadline,
        )
        .await
        .unwrap();
        assert_eq!(
            call.result.unwrap()["structuredContent"]["origin"],
            json!("direct")
        );

        let te = daemon_exchange_raw(
            &endpoint,
            &DaemonRequest {
                method: "turn_ended".into(),
                name: None,
                args: Some(json!({
                    "session_id": HOST_CURSOR_SESSION,
                    "turn_id": "turn-win",
                    "reason": "interrupt",
                })),
                session_id: Some(HOST_CURSOR_SESSION.into()),
                observation_origin: Some(DaemonObservationOrigin::Direct),
            },
            deadline,
        )
        .await
        .unwrap();
        assert!(te.ok);

        let cf = daemon_exchange_raw(
            &endpoint,
            &DaemonRequest {
                method: "host_cursor_frame".into(),
                name: None,
                args: Some(
                    serde_json::to_value(HostCursorFrame {
                        epoch: 1,
                        generation: 1,
                        key: "t1:win:1".into(),
                        x: 50.0,
                        y: 60.0,
                        visible: true,
                        pressed: false,
                    })
                    .unwrap(),
                ),
                session_id: Some("t1:win:1".into()),
                observation_origin: Some(DaemonObservationOrigin::Direct),
            },
            deadline,
        )
        .await
        .unwrap();
        assert_eq!(cf.result.unwrap()["outcome"], json!("applied"));

        let forget = daemon_exchange_raw(
            &endpoint,
            &DaemonRequest {
                method: "host_cursor_forget".into(),
                name: None,
                args: Some(json!({"key": "t1:win:1"})),
                session_id: Some("t1:win:1".into()),
                observation_origin: Some(DaemonObservationOrigin::Direct),
            },
            deadline,
        )
        .await
        .unwrap();
        assert!(forget.ok);

        server_task.await.unwrap();
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_job_object_terminates_child_and_grandchild_and_tracks_exit_code() {
        let mut child = tokio::process::Command::new("cmd.exe")
            .args(["/C", "ping -n 30 127.0.0.1 >NUL"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn Windows child");
        let liveness = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take()));
        let lifecycle = win_process::WinChildLifecycle::attach_raw_handle(
            child.raw_handle().expect("raw handle"),
            liveness,
            None,
        )
        .expect("attach to Job Object");
        assert!(lifecycle.is_alive());

        let (abort_tx, _) = tokio::sync::watch::channel(false);
        let mut kill = DriverKillHandle {
            cancel_token: None,
            pid: child.id(),
            is_process_group: false,
            win_lifecycle: Some(lifecycle.clone()),
            daemon_liveness_stdin: None,
            daemon_endpoint: None,
            abort_tx,
            overlay_tx: None,
            shared_session_handle: None,
        };
        assert!(kill.is_alive());
        kill.kill_now_with_grace(Duration::from_millis(50));

        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .expect("Job Object terminates child and grandchild promptly")
            .expect("wait status");
        assert!(!status.success());
        assert!(!kill.is_alive());
        assert!(!lifecycle.is_alive());
    }

    #[test]
    fn wayland_opt_in_injects_only_on_pure_wayland_non_gnome50() {
        // Pure Wayland (no DISPLAY) on KDE/Sway/GNOME 49 injects CUA_DRIVER_RS_ENABLE_WAYLAND=1.
        let mut pure_wayland = vec![
            ("WAYLAND_DISPLAY".to_owned(), "wayland-0".to_owned()),
            ("XDG_CURRENT_DESKTOP".to_owned(), "GNOME".to_owned()),
        ];
        apply_linux_wayland_env(&mut pure_wayland, Some(49));
        assert!(
            pure_wayland
                .iter()
                .any(|(k, v)| k == "CUA_DRIVER_RS_ENABLE_WAYLAND" && v == "1")
        );

        // GNOME 50+ on pure Wayland does NOT inject Wayland opt-in for session safety.
        let mut gnome_50 = vec![
            ("WAYLAND_DISPLAY".to_owned(), "wayland-0".to_owned()),
            ("XDG_CURRENT_DESKTOP".to_owned(), "ubuntu:GNOME".to_owned()),
        ];
        apply_linux_wayland_env(&mut gnome_50, Some(50));
        assert!(
            !gnome_50
                .iter()
                .any(|(k, _)| k == "CUA_DRIVER_RS_ENABLE_WAYLAND")
        );

        // XWayland (both DISPLAY and WAYLAND_DISPLAY) does not force experimental Wayland opt-in.
        let mut xwayland = vec![
            ("DISPLAY".to_owned(), ":0".to_owned()),
            ("WAYLAND_DISPLAY".to_owned(), "wayland-0".to_owned()),
        ];
        apply_linux_wayland_env(&mut xwayland, None);
        assert!(
            !xwayland
                .iter()
                .any(|(k, _)| k == "CUA_DRIVER_RS_ENABLE_WAYLAND")
        );

        // Explicit CUA_DRIVER_RS_ENABLE_WAYLAND=0 is respected.
        let mut explicit_off = vec![
            ("WAYLAND_DISPLAY".to_owned(), "wayland-0".to_owned()),
            ("CUA_DRIVER_RS_ENABLE_WAYLAND".to_owned(), "0".to_owned()),
        ];
        apply_linux_wayland_env(&mut explicit_off, None);
        assert_eq!(
            explicit_off
                .iter()
                .filter(|(k, _)| k == "CUA_DRIVER_RS_ENABLE_WAYLAND")
                .count(),
            1
        );
    }

    #[test]
    fn passed_env_includes_userprofile_and_xdg_cache_and_data_dirs() {
        for key in [
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_DIRS",
            "CUA_DRIVER_RS_ENABLE_WAYLAND",
        ] {
            assert!(PASSED_ENV.contains(&key), "PASSED_ENV missing {key}");
        }
        for key in ["XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_DIRS"] {
            assert!(
                LINUX_SYSTEMD_HYDRATED_ENV.contains(&key),
                "LINUX_SYSTEMD_HYDRATED_ENV missing {key}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn prepare_unix_daemon_endpoint_falls_back_when_sun_path_exceeds_limit() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let long_state = dir
            .path()
            .join("a".repeat(45))
            .join("b".repeat(45))
            .join("c".repeat(45));
        let rt_dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(rt_dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();

        let primary_len = long_state
            .join(DAEMON_SOCKET_FILE)
            .as_os_str()
            .as_bytes()
            .len();
        assert!(primary_len >= UNIX_SUN_PATH_LIMIT);

        let ep = prepare_unix_daemon_endpoint_with_runtime(&long_state, Some(rt_dir.path()))
            .expect("should fall back to XDG_RUNTIME_DIR or /tmp");
        assert!(
            ep.len() < UNIX_SUN_PATH_LIMIT,
            "fallback endpoint must fit sun_path: {ep}"
        );
        assert!(ep.ends_with(".sock"), "{ep}");

        // Without XDG_RUNTIME_DIR, falls back cleanly to /tmp/goat2-cua-<uid>/s-<hash>.sock.
        let ep_tmp =
            prepare_unix_daemon_endpoint_with_runtime(&long_state, None).expect("tmp fallback");
        assert!(ep_tmp.len() < UNIX_SUN_PATH_LIMIT, "{ep_tmp}");
        assert!(ep_tmp.starts_with("/tmp/goat2-cua-"), "{ep_tmp}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_helper_session_driver_tracks_liveness_and_stops_on_kill_now() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("fake-shared-mcp-service");
        let sock_path = dir.path().join("shared-mcp.sock");
        let stop_log = dir.path().join("stopped.log");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let driver_ver = pin::DRIVER_VERSION;

        write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, socket, subprocess, sys, threading

sock_path = {sock_path:?}
stop_log = {stop_log:?}
bundle_id = {bundle_id:?}
driver_ver = {driver_ver:?}
try:
    os.unlink(sock_path)
except FileNotFoundError:
    pass

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)

launch_tok = "shared-launch-token-0123456789abcdef"
sessions = {{}}
conns = {{}}

def serve_mcp(conn, sid):
    buf = b""
    while True:
        try:
            chunk = conn.recv(4096)
        except OSError:
            break
        if not chunk:
            break
        buf += chunk
        while b"\n" in buf:
            line, buf = buf.split(b"\n", 1)
            line = line.strip()
            if not line:
                continue
            try:
                msg = json.loads(line.decode())
            except Exception:
                continue
            method = msg.get("method")
            rid = msg.get("id")
            if method == "initialize" and rid is not None:
                reply = {{
                    "jsonrpc": "2.0",
                    "id": rid,
                    "result": {{
                        "protocolVersion": msg.get("params", {{}}).get("protocolVersion", "2024-11-05"),
                        "capabilities": {{"tools": {{}}}},
                        "serverInfo": {{"name": "cua-driver", "version": driver_ver}},
                    }},
                }}
                conn.sendall((json.dumps(reply) + "\n").encode())
    try:
        conn.close()
    except OSError:
        pass

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        raw = b""
        while not raw.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            raw += ch
        if not raw:
            conn.close()
            continue
        req = json.loads(raw.decode())
        sid = req.get("session")
        ch_name = req.get("channel")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid]["token"] == req.get("token"):
            # Report a grandchild PID (sleep child) that is NOT a direct child of goat2-host!
            gp = sessions[sid]["driver_pid"]
            reply = {{
                "type": "attached",
                "channel": ch_name,
                "servicePid": os.getpid(),
                "driverPid": gp,
                "generation": 1,
                "bundleId": bundle_id,
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if ch_name == "mcp":
                conns[sid] = conn
                threading.Thread(target=serve_mcp, args=(conn, sid), daemon=True).start()
            else:
                # Keep overlay socket open until session stops.
                pass
        else:
            conn.sendall((json.dumps({{"type": "refused", "reason": "unauthorized"}}) + "\n").encode())
            conn.close()

threading.Thread(target=accept_loop, daemon=True).start()

sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": bundle_id, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sid = params["sessionId"]
        gp = subprocess.Popen(["/bin/sleep", "30"])
        sessions[sid] = {{"token": params["token"], "driver_pid": gp.pid, "proc": gp}}
        res = {{"sessionId": sid, "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "stopSession":
        sid = params.get("sessionId")
        info = sessions.get(sid)
        stopped = info is not None
        if info is not None:
            with open(stop_log, "a") as f:
                f.write(sid + "\n")
                f.flush()
            try:
                info["proc"].terminate()
            except OSError:
                pass
            c = conns.pop(sid, None)
            if c is not None:
                try:
                    c.close()
                except OSError:
                    pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{"stopped": stopped}}}}) + "\n")
    elif method == "closeSession":
        sid = params.get("sessionId")
        info = sessions.pop(sid, None)
        if info is not None:
            try:
                info["proc"].terminate()
                info["proc"].wait(timeout=1)
            except Exception:
                pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
                sock_path = sock_path.display().to_string(),
                stop_log = stop_log.display().to_string(),
            ),
        );

        let helper = HelperApp {
            app: dir.path().join("FakeShared.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let manager = super::super::helper::HelperServiceManager::new();
        let launch_a = DriverLaunch::through(helper.clone(), dir.path().join("state-a"));
        let launch_b = DriverLaunch::through(helper, dir.path().join("state-b"));
        let manifest_text =
            super::super::manifest::capability_manifest(&[], Some(&["check_permissions"]));

        let driver_a = CuaDriver::start_shared_helper_session(
            &launch_a,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
            &manager,
        )
        .await
        .expect("start shared session A");
        let driver_b = CuaDriver::start_shared_helper_session(
            &launch_b,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
            &manager,
        )
        .await
        .expect("start shared session B");

        // C-Gate P1: Shared-session driver with grandchild PID MUST report live (not ECHILD!).
        assert!(
            driver_a.is_child_running(),
            "shared session A must report is_child_running == true"
        );
        assert!(
            !driver_a.is_connection_lost(),
            "shared session A must report is_connection_lost == false"
        );
        assert!(driver_b.is_child_running());
        assert!(!driver_b.is_connection_lost());

        let mut kill_a = driver_a.kill_handle();
        assert!(kill_a.is_alive(), "kill_handle.is_alive() must be true");

        // C-Gate P1: Emergency stop (`kill_now`) stops ONLY session A via `stopSession` while
        // leaving sibling session B live on the same shared service!
        kill_a.kill_now();
        assert!(!kill_a.is_alive(), "kill_handle.is_alive() must flip false");
        assert!(
            !driver_a.is_child_running(),
            "driver A is_child_running must flip false"
        );
        assert!(
            driver_a.is_connection_lost(),
            "driver A is_connection_lost must flip true"
        );

        let wait_stop = tokio::time::Instant::now() + Duration::from_secs(5);
        while !stop_log.exists()
            || std::fs::read_to_string(&stop_log)
                .unwrap_or_default()
                .trim()
                .is_empty()
        {
            assert!(
                tokio::time::Instant::now() < wait_stop,
                "shared helper service did not receive stopSession after kill_now()"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Sibling session B remains completely unaffected on the shared helper service!
        assert!(driver_b.is_child_running());
        assert!(!driver_b.is_connection_lost());
        assert_eq!(manager.active_claims(bundle_id).await, 2);

        driver_a.shutdown().await;
        assert_eq!(manager.active_claims(bundle_id).await, 1);
        driver_b.shutdown().await;
        assert_eq!(manager.active_claims(bundle_id).await, 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mcp_stdio_shutdown_escalates_to_sigkill_when_child_ignores_eof_and_sigterm() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::Builder::new()
            .prefix("cua-shutdown-sigkill-")
            .tempdir_in("/tmp")
            .unwrap();
        let ready = dir.path().join("ready");
        let exe = dir.path().join("wedged-mcp-driver");
        let script = format!(
            r#"#!/usr/bin/env python3
import json, os, signal, sys, time
signal.signal(signal.SIGTERM, signal.SIG_IGN)
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    req_id = msg.get("id")
    if method == "initialize":
        open({ready:?}, "w").write(str(os.getpid()))
        send({{
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {{
                "protocolVersion": "2025-03-26",
                "capabilities": {{"tools": {{}}}},
                "serverInfo": {{"name": "cua-driver", "version": {ver:?}}}
            }}
        }})
    elif method == "tools/list":
        send({{"jsonrpc": "2.0", "id": req_id, "result": {{"tools": []}}}})
# Simulate hung Tokio blocking thread keeping process alive after stdin EOF until SIGKILL.
time.sleep(30)
"#,
            ready = ready.display().to_string(),
            ver = pin::DRIVER_VERSION,
        );
        std::fs::write(&exe, script).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();

        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let manifest = manifest::capability_manifest(&[], None);
        let driver = CuaDriver::start_with_transport_and_phase(
            &launch,
            DriverTransport::McpStdio,
            &manifest,
            DriverCallbacks::default(),
            &[],
            None,
        )
        .await
        .expect("start wedged mcp driver");

        assert!(ready.exists(), "fake driver must have recorded readiness");
        let kill = driver.kill_handle();
        assert!(
            kill.has_process_handle(),
            "direct stdio driver has an OS process handle"
        );
        assert!(kill.is_alive(), "driver must be alive before shutdown");
        let confirmed = tokio::time::timeout(Duration::from_secs(4), driver.shutdown())
            .await
            .expect("shutdown must not hang waiting on stuck stdin EOF / SIGTERM");
        assert!(
            confirmed,
            "shutdown must return true after SIGKILL confirms child exit"
        );
        assert!(
            !kill.is_alive(),
            "wedged driver process must be dead and reaped after shutdown"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shared_helper_session_requires_cancel_ok_and_does_not_bypass_unconfirmed_stop_fence() {
        let dir = tempfile::Builder::new()
            .prefix("cua-shared-fence-")
            .tempdir_in("/tmp")
            .unwrap();
        let sock_path = dir.path().join("svc.sock");
        let exe = dir.path().join("fake-shared-stall-helper");
        let bundle_id = "si.goat.goat2.dev.computer-use";
        write_fake_executable(
            &exe,
            format!(
                r#"#!/usr/bin/env python3
import json, os, socket, subprocess, sys, threading, time
sock_path = {sock_path:?}
bundle_id = "si.goat.goat2.dev.computer-use"
launch_tok = "launch-stall-1"
sessions = {{}}

def serve_mcp(conn, sid):
    buf = b""
    try:
        while True:
            chunk = conn.recv(4096)
            if not chunk:
                # Hold socket/session without clean teardown if client dropped.
                time.sleep(5)
                break
            buf += chunk
            while b"\n" in buf:
                raw, buf = buf.split(b"\n", 1)
                if not raw.strip():
                    continue
                msg = json.loads(raw.decode())
                m = msg.get("method")
                rid = msg.get("id")
                if m == "initialize":
                    resp = {{"jsonrpc": "2.0", "id": rid, "result": {{
                        "protocolVersion": "2024-11-05",
                        "capabilities": {{"tools": {{}}}},
                        "serverInfo": {{"name": "cua-driver", "version": "{ver}"}},
                    }}}}
                    conn.sendall((json.dumps(resp) + "\n").encode())
                elif m == "tools/list":
                    resp = {{"jsonrpc": "2.0", "id": rid, "result": {{"tools": []}}}}
                    conn.sendall((json.dumps(resp) + "\n").encode())
    except OSError:
        pass

srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)

def accept_loop():
    while True:
        try:
            conn, _ = srv.accept()
        except OSError:
            break
        conn.sendall((json.dumps({{"type": "challenge", "protocol": 1}}) + "\n").encode())
        raw = b""
        while not raw.endswith(b"\n"):
            ch = conn.recv(1)
            if not ch:
                break
            raw += ch
        if not raw:
            conn.close()
            continue
        req = json.loads(raw.decode())
        sid = req.get("session")
        ch_name = req.get("channel")
        if req.get("launch") == launch_tok and sid in sessions and sessions[sid]["token"] == req.get("token"):
            gp = sessions[sid]["driver_pid"]
            reply = {{
                "type": "attached",
                "channel": ch_name,
                "servicePid": os.getpid(),
                "driverPid": gp,
                "generation": 1,
                "bundleId": bundle_id,
            }}
            conn.sendall((json.dumps(reply) + "\n").encode())
            if ch_name == "mcp":
                threading.Thread(target=serve_mcp, args=(conn, sid), daemon=True).start()
        else:
            conn.close()

threading.Thread(target=accept_loop, daemon=True).start()
sys.stdout.write(json.dumps({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": bundle_id, "features": ["sessions", "overlayAck"]}}) + "\n")
sys.stdout.flush()

for line in sys.stdin:
    req = json.loads(line)
    rid = req["id"]
    method = req["method"]
    params = req.get("params") or {{}}
    if method == "openSession":
        sid = params["sessionId"]
        gp = subprocess.Popen(["/bin/sleep", "30"])
        sessions[sid] = {{"token": params["token"], "driver_pid": gp.pid, "proc": gp}}
        res = {{"sessionId": sid, "socketPath": sock_path, "servicePid": os.getpid(), "launch": launch_tok}}
        sys.stdout.write(json.dumps({{"id": rid, "result": res}}) + "\n")
    elif method == "closeSession":
        sid = params.get("sessionId")
        info = sessions.pop(sid, None)
        if info is not None:
            try:
                info["proc"].terminate()
                info["proc"].wait(timeout=1)
            except Exception:
                pass
        sys.stdout.write(json.dumps({{"id": rid, "result": {{}}}}) + "\n")
    sys.stdout.flush()
srv.close()
"#,
                sock_path = sock_path.display().to_string(),
                ver = pin::DRIVER_VERSION,
            ),
        );

        let helper = HelperApp {
            app: dir.path().join("FakeSharedStall.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let manager = super::super::helper::HelperServiceManager::new();
        let launch_a = DriverLaunch::through(helper.clone(), dir.path().join("state-a"));
        let launch_b = DriverLaunch::through(helper, dir.path().join("state-b"));
        let manifest_text =
            super::super::manifest::capability_manifest(&[], Some(&["check_permissions"]));

        let driver_a = CuaDriver::start_shared_helper_session(
            &launch_a,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
            &manager,
        )
        .await
        .expect("start shared session A");
        let driver_b = CuaDriver::start_shared_helper_session(
            &launch_b,
            &manifest_text,
            DriverCallbacks::default(),
            &[],
            &manager,
        )
        .await
        .expect("start shared session B");

        let kill_a = driver_a.kill_handle();
        // P1 invariant: shared helper sessions must NEVER report a directly-owned process handle
        // (even when `driver_pid` is populated) so `shutdown()` cannot bypass `cancel_ok`.
        assert!(
            !kill_a.has_process_handle(),
            "shared helper session must not claim a directly-owned OS process handle"
        );
        assert!(kill_a.is_alive());

        assert!(driver_a.shutdown().await, "clean shared session A shutdown");
        assert!(driver_b.shutdown().await, "clean shared session B shutdown");
    }
}
