//! Pinned device toolchain management (`expo-device-hub` and `agent-device`).
//!
//! Port of GOAT 1 `DeviceToolchain.ts` and `deviceToolMaintenance.ts` (`916b5ccc1b2`).
//! Loads exact pinned package versions from `apps/server/src/device/deviceToolVersions.json`
//! at compile time, installs lazily into `<dataDir>/tools/<pkg>/<ver>/` via atomic temp staging
//! + `.install-complete` sentinel, and reports local host platform/tool diagnostics.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::Mutex;

use super::{
    DeviceError, DeviceHostDiagnostics, DevicePlatform, DevicePlatformAvailability,
    DeviceToolVersion, DeviceToolVersions,
};

const TOOL_VERSIONS_JSON: &str =
    include_str!("../../../../apps/server/src/device/deviceToolVersions.json");

pub const DEVICE_HUB_PACKAGE: &str = "expo-device-hub";
pub const AGENT_DEVICE_PACKAGE: &str = "agent-device";

const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);

const HUB_ENTRY: &[&str] = &["dist", "server", "cli.mjs"];
const AGENT_DEVICE_ENTRY: &[&str] = &["bin", "agent-device.mjs"];

/// Exact pinned tool versions loaded from `deviceToolVersions.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PinnedToolVersions {
    #[serde(rename = "expo-device-hub")]
    pub expo_device_hub: String,
    #[serde(rename = "agent-device")]
    pub agent_device: String,
}

/// Which managed device tool to operate on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceToolKind {
    Hub,
    Agent,
}

/// Resolved filesystem paths for one pinned tool installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceToolPaths {
    pub install_dir: PathBuf,
    pub entry_path: PathBuf,
    pub sentinel_path: PathBuf,
}

/// Helper binaries bundled inside `expo-device-hub`'s vendored `serve-sim`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceHelperPaths {
    pub serve_sim_ax_settings: Option<PathBuf>,
    pub serve_sim_cli: Option<PathBuf>,
}

struct ToolSpec {
    name: &'static str,
    version: &'static str,
    entry: &'static [&'static str],
}

/// Return the compile-time pinned tool versions from `deviceToolVersions.json`.
pub fn pinned_versions() -> &'static PinnedToolVersions {
    static VERSIONS: OnceLock<PinnedToolVersions> = OnceLock::new();
    VERSIONS.get_or_init(|| {
        serde_json::from_str::<PinnedToolVersions>(TOOL_VERSIONS_JSON)
            .expect("embedded deviceToolVersions.json must be valid")
    })
}

pub fn device_hub_version() -> &'static str {
    &pinned_versions().expo_device_hub
}

pub fn agent_device_version() -> &'static str {
    &pinned_versions().agent_device
}

fn hub_spec() -> ToolSpec {
    ToolSpec {
        name: DEVICE_HUB_PACKAGE,
        version: device_hub_version(),
        entry: HUB_ENTRY,
    }
}

fn agent_spec() -> ToolSpec {
    ToolSpec {
        name: AGENT_DEVICE_PACKAGE,
        version: agent_device_version(),
        entry: AGENT_DEVICE_ENTRY,
    }
}

fn hub_install_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn agent_install_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn version_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[a-zA-Z0-9.-]+)?$").expect("valid semver regex")
    })
}

/// Compute paths for a specific tool name + version under `data_dir`.
pub fn tool_paths_for(
    data_dir: &Path,
    package: &str,
    version: &str,
    entry: &[&str],
) -> DeviceToolPaths {
    let install_dir = data_dir.join("tools").join(package).join(version);
    let mut entry_path = install_dir.join("node_modules").join(package);
    for segment in entry {
        entry_path.push(segment);
    }
    let sentinel_path = install_dir.join(".install-complete");
    DeviceToolPaths {
        install_dir,
        entry_path,
        sentinel_path,
    }
}

/// Paths for the pinned `expo-device-hub` installation.
pub fn hub_tool_paths(data_dir: &Path) -> DeviceToolPaths {
    let spec = hub_spec();
    tool_paths_for(data_dir, spec.name, spec.version, spec.entry)
}

/// Paths for the pinned `agent-device` installation.
pub fn agent_tool_paths(data_dir: &Path) -> DeviceToolPaths {
    let spec = agent_spec();
    tool_paths_for(data_dir, spec.name, spec.version, spec.entry)
}

/// State directory for the local `agent-device` daemon and `hub.json`.
pub fn agent_device_state_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("device").join("agent-device")
}

/// Resolve `serve-sim` helper paths inside an installed `expo-device-hub` directory.
pub fn resolve_helper_paths(hub_paths: &DeviceToolPaths) -> DeviceHelperPaths {
    let serve_sim_dist = hub_paths
        .install_dir
        .join("node_modules")
        .join(DEVICE_HUB_PACKAGE)
        .join("vendor")
        .join("serve-sim")
        .join("dist");
    let ax = serve_sim_dist.join("simax").join("serve-sim-ax-settings");
    let cli = serve_sim_dist.join("serve-sim.js");
    DeviceHelperPaths {
        serve_sim_ax_settings: ax.is_file().then_some(ax),
        serve_sim_cli: cli.is_file().then_some(cli),
    }
}

/// Expected staging directory path inside `<dataDir>/tools/<pkg>/.staging-<nonce>`.
pub fn staging_dir_path(install_dir: &Path, nonce: &str) -> PathBuf {
    let parent = install_dir.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(".staging-{nonce}"))
}

/// Verify both the entry file and the `.install-complete` sentinel match `version`.
pub fn is_tool_installed_at(paths: &DeviceToolPaths, version: &str) -> bool {
    if !paths.entry_path.is_file() {
        return false;
    }
    match std::fs::read_to_string(&paths.sentinel_path) {
        Ok(raw) => raw.trim() == version,
        Err(_) => false,
    }
}

pub fn is_device_hub_installed(data_dir: &Path) -> bool {
    let paths = hub_tool_paths(data_dir);
    is_tool_installed_at(&paths, device_hub_version())
}

pub fn is_agent_device_installed(data_dir: &Path) -> bool {
    let paths = agent_tool_paths(data_dir);
    is_tool_installed_at(&paths, agent_device_version())
}

/// Entry path of the first installed `agent-device` among `versions`; never installs.
pub fn installed_agent_device_entry(data_dir: &Path, versions: &[&str]) -> Option<PathBuf> {
    for version in versions {
        let paths = tool_paths_for(data_dir, AGENT_DEVICE_PACKAGE, version, AGENT_DEVICE_ENTRY);
        if is_tool_installed_at(&paths, version) {
            return Some(paths.entry_path);
        }
    }
    None
}

/// Ensure `expo-device-hub@<pinned>` is installed lazily on demand.
pub async fn ensure_device_hub(data_dir: &Path) -> Result<DeviceToolPaths, DeviceError> {
    let _guard = hub_install_lock().lock().await;
    let spec = hub_spec();
    let paths = hub_tool_paths(data_dir);
    install_tool(&spec, &paths).await
}

/// Ensure `agent-device@<pinned>` is installed lazily on demand.
pub async fn ensure_agent_device(data_dir: &Path) -> Result<DeviceToolPaths, DeviceError> {
    let _guard = agent_install_lock().lock().await;
    let spec = agent_spec();
    let paths = agent_tool_paths(data_dir);
    install_tool(&spec, &paths).await
}

async fn install_tool(
    spec: &ToolSpec,
    paths: &DeviceToolPaths,
) -> Result<DeviceToolPaths, DeviceError> {
    if is_tool_installed_at(paths, spec.version) {
        return Ok(paths.clone());
    }

    let parent_dir = paths.install_dir.parent().ok_or_else(|| {
        DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            format!("Invalid install directory for {}", spec.name),
            false,
        )
    })?;

    if paths.install_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&paths.install_dir).await;
    }
    tokio::fs::create_dir_all(parent_dir).await.map_err(|err| {
        DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            format!(
                "Installing {} failed while preparing the install directory: {err}",
                spec.name
            ),
            true,
        )
    })?;

    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let staging_dir = staging_dir_path(&paths.install_dir, &nonce);
    tokio::fs::create_dir_all(&staging_dir)
        .await
        .map_err(|err| {
            DeviceError::operation_failed(
                "install_tool",
                "command_failed",
                format!(
                    "Installing {} failed while creating staging directory: {err}",
                    spec.name
                ),
                true,
            )
        })?;

    let outcome = run_staged_npm_install(spec, &staging_dir, paths).await;
    if outcome.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging_dir).await;
    }
    outcome
}

async fn run_staged_npm_install(
    spec: &ToolSpec,
    staging_dir: &Path,
    paths: &DeviceToolPaths,
) -> Result<DeviceToolPaths, DeviceError> {
    let package_spec = format!("{}@{}", spec.name, spec.version);
    let staging_str = staging_dir.to_string_lossy().into_owned();
    let install_args = [
        "install",
        "--prefix",
        &staging_str,
        "--no-fund",
        "--no-audit",
        &package_spec,
    ];

    let output = match run_installer_command("npm", &install_args).await {
        Ok(out) => out,
        Err(InstallerSpawnError::NotFound) => {
            let mut pnpm_args = vec!["--package=npm@11", "dlx", "npm"];
            pnpm_args.extend_from_slice(&install_args);
            match run_installer_command("pnpm", &pnpm_args).await {
                Ok(out) => out,
                Err(InstallerSpawnError::NotFound) => {
                    return Err(DeviceError::operation_failed(
                        "install_tool",
                        "npm_not_found",
                        "Device support needs npm, which is not on the GOAT server's PATH. \
                         Install npm (it comes with Node.js from nodejs.org), restart GOAT, then retry.",
                        false,
                    ));
                }
                Err(InstallerSpawnError::Other(msg)) => {
                    return Err(DeviceError::operation_failed(
                        "install_tool",
                        "command_failed",
                        format!(
                            "Installing {} failed while running npm install: {msg}",
                            spec.name
                        ),
                        true,
                    ));
                }
            }
        }
        Err(InstallerSpawnError::Other(msg)) => {
            return Err(DeviceError::operation_failed(
                "install_tool",
                "command_failed",
                format!(
                    "Installing {} failed while running npm install: {msg}",
                    spec.name
                ),
                true,
            ));
        }
    };

    if !output.status.success() {
        let code = output.status.code();
        let suffix = code.map_or_else(String::new, |c| format!(" (exit code {c})"));
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        let message = if detail.is_empty() {
            format!(
                "Installing {} failed while running npm install{suffix}.",
                spec.name
            )
        } else {
            let clipped: String = detail.chars().take(400).collect();
            format!(
                "Installing {} failed while running npm install{suffix}: {clipped}",
                spec.name
            )
        };
        return Err(DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            message,
            true,
        ));
    }

    let mut staged_entry = staging_dir.join("node_modules").join(spec.name);
    for segment in spec.entry {
        staged_entry.push(segment);
    }
    if !staged_entry.is_file() {
        return Err(DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            format!(
                "Installing {} failed while verifying the installed entry point.",
                spec.name
            ),
            true,
        ));
    }

    let staged_sentinel = staging_dir.join(".install-complete");
    tokio::fs::write(&staged_sentinel, format!("{}\n", spec.version))
        .await
        .map_err(|err| {
            DeviceError::operation_failed(
                "install_tool",
                "command_failed",
                format!(
                    "Installing {} failed while recording the completed install: {err}",
                    spec.name
                ),
                true,
            )
        })?;

    if let Err(err) = tokio::fs::rename(staging_dir, &paths.install_dir).await {
        if is_tool_installed_at(paths, spec.version) {
            return Ok(paths.clone());
        }
        return Err(DeviceError::operation_failed(
            "install_tool",
            "command_failed",
            format!(
                "Installing {} failed while publishing the install: {err}",
                spec.name
            ),
            true,
        ));
    }

    Ok(paths.clone())
}

enum InstallerSpawnError {
    NotFound,
    Other(String),
}

async fn run_installer_command(
    program: &str,
    args: &[&str],
) -> Result<std::process::Output, InstallerSpawnError> {
    // A bare `npm` never reaches Node's `npm.cmd` on Windows: std appends only `.exe`. Spawn the
    // PATHEXT match from an absolute PATH entry instead; std quotes a `.cmd` target's arguments and
    // refuses ones cmd.exe would reinterpret (docs/design/windows-landmine-audit.md WA-2).
    #[cfg(windows)]
    let target = find_command_on_path(program).ok_or(InstallerSpawnError::NotFound)?;
    #[cfg(not(windows))]
    let target = program;
    let mut cmd = Command::new(target);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    cmd.args(args)
        .env("FORCE_COLOR", "0")
        .env("NO_COLOR", "1")
        .kill_on_drop(true);
    // On Windows the job in `tree` holds npm and every lifecycle script it starts: it is closed
    // when npm exits (a script holding the pipes cannot stall the read) and dropped with this
    // future on a timeout, which ends them all (WA-3).
    cmd.stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let spawned = goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
    });
    let fut = async move {
        let (child, tree) = spawned?;
        tree.wait_with_output(child).await
    };
    match tokio::time::timeout(INSTALL_TIMEOUT, fut).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(err)) if err.kind() == std::io::ErrorKind::NotFound => {
            Err(InstallerSpawnError::NotFound)
        }
        Ok(Err(err)) => Err(InstallerSpawnError::Other(err.to_string())),
        Err(_) => Err(InstallerSpawnError::Other(format!(
            "{program} timed out after {} seconds",
            INSTALL_TIMEOUT.as_secs()
        ))),
    }
}

/// Inspect installed and running versions of `expo-device-hub` and `agent-device`.
pub fn inspect_tool_versions(
    data_dir: &Path,
    running_hub: Option<&str>,
    running_agent: Option<&str>,
) -> DeviceToolVersions {
    DeviceToolVersions {
        hub: inspect_single_tool(data_dir, &hub_spec(), running_hub),
        agent: inspect_single_tool(data_dir, &agent_spec(), running_agent),
    }
}

fn inspect_single_tool(
    data_dir: &Path,
    spec: &ToolSpec,
    running_version: Option<&str>,
) -> DeviceToolVersion {
    let dir = data_dir.join("tools").join(spec.name);
    let mut installed = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(version) = name.to_str() else {
                continue;
            };
            if !version_regex().is_match(version) {
                continue;
            }
            let paths = tool_paths_for(data_dir, spec.name, version, spec.entry);
            if is_tool_installed_at(&paths, version) {
                installed.push(version.to_owned());
            }
        }
    }
    installed.sort();
    DeviceToolVersion {
        required_version: spec.version.to_owned(),
        installed_versions: installed,
        running_version: running_version.map(str::to_owned),
    }
}

/// Keep the required version and the most recently modified previous version; prune older installs.
pub fn prune_old_tool_versions(data_dir: &Path, kind: DeviceToolKind) {
    let spec = match kind {
        DeviceToolKind::Hub => hub_spec(),
        DeviceToolKind::Agent => agent_spec(),
    };
    let parent = data_dir.join("tools").join(spec.name);
    let Ok(entries) = std::fs::read_dir(&parent) else {
        return;
    };
    let mut completed: Vec<(String, PathBuf, std::time::SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(version) = name.to_str() else {
            continue;
        };
        if !version_regex().is_match(version) {
            continue;
        }
        let paths = tool_paths_for(data_dir, spec.name, version, spec.entry);
        if !is_tool_installed_at(&paths, version) {
            continue;
        }
        let modified = std::fs::metadata(&paths.sentinel_path)
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        completed.push((version.to_owned(), paths.install_dir, modified));
    }
    if !completed.iter().any(|(v, _, _)| v == spec.version) {
        return;
    }
    let mut others: Vec<&(String, PathBuf, std::time::SystemTime)> = completed
        .iter()
        .filter(|(v, _, _)| v != spec.version)
        .collect();
    others.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
    let keep_previous = others.first().map(|(v, _, _)| v.clone());
    for (version, dir, _) in completed {
        if version == spec.version || keep_previous.as_deref() == Some(version.as_str()) {
            continue;
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Search `PATH` (and standard macOS prefixes) for an executable command.
#[cfg(not(windows))]
pub fn find_command_on_path(name: &str) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for fallback_dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
            let candidate = Path::new(fallback_dir).join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Search `PATH` for a command the way Windows' shell would, minus its risks: only absolute PATH
/// entries count (a `.` entry or a relative one would let the host's working folder, a cloned
/// checkout, supply `node.exe`), and the name takes PATHEXT's extensions in order, never the bare
/// name (npm's extensionless `npm` is a `sh` script) (docs/design/windows-landmine-audit.md WA-2).
#[cfg(windows)]
pub fn find_command_on_path(name: &str) -> Option<PathBuf> {
    windows_command_on_path(
        name,
        std::env::var_os("PATH").as_deref(),
        std::env::var_os("PATHEXT").as_deref(),
        &|path: &Path| is_executable_file(path),
    )
}

/// The Windows lookup of [find_command_on_path] with PATH, PATHEXT and the file test as inputs, so
/// it is tested on every platform. Only what std can start is a candidate (`.com`, `.exe`, and
/// `.bat`/`.cmd` through cmd.exe), in PATHEXT's order: a `.ps1` PATHEXT lists first would fail to
/// spawn while npm's `npm.cmd` sits beside it. Each extension is tried lower- then upper-case (a
/// folder can be case-sensitive), and PATH entries may be quoted and hold `;`.
#[cfg(any(windows, test))]
fn windows_command_on_path(
    name: &str,
    path: Option<&std::ffi::OsStr>,
    pathext: Option<&std::ffi::OsStr>,
    is_file: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let pathext = pathext
        .map(|v| v.to_string_lossy().into_owned())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_owned());
    let extensions: Vec<String> = pathext
        .split(';')
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .filter(|ext| matches!(ext.as_str(), ".com" | ".exe" | ".bat" | ".cmd"))
        .collect();
    let named_ext = name
        .rsplit_once('.')
        .map(|(_, ext)| format!(".{}", ext.to_ascii_lowercase()));
    let candidates: Vec<String> = match named_ext {
        Some(ext) if extensions.contains(&ext) => vec![name.to_owned()],
        _ => extensions
            .iter()
            .flat_map(|ext| {
                [
                    format!("{name}{ext}"),
                    format!("{name}{}", ext.to_ascii_uppercase()),
                ]
            })
            .collect(),
    };
    let path = path?.to_string_lossy().into_owned();
    for entry in split_windows_path(&path) {
        let dir = entry.trim();
        let bytes = dir.as_bytes();
        let drive_absolute = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/');
        if !drive_absolute && !dir.starts_with("\\\\") {
            continue;
        }
        let sep = if dir.ends_with(['\\', '/']) { "" } else { "\\" };
        for candidate in &candidates {
            let hit = PathBuf::from(format!("{dir}{sep}{candidate}"));
            if is_file(&hit) {
                return Some(hit);
            }
        }
    }
    None
}

/// PATH split the way Windows reads it: `;` separates entries except inside double quotes, and the
/// quotes themselves are dropped (`"C:\a;b";C:\c` is `C:\a;b` and `C:\c`).
#[cfg(any(windows, test))]
fn split_windows_path(path: &str) -> Vec<String> {
    let mut entries = vec![String::new()];
    let mut quoted = false;
    for c in path.chars() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => entries.push(String::new()),
            _ => entries.last_mut().expect("never empty").push(c),
        }
    }
    entries
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

pub fn is_command_available(name: &str) -> bool {
    find_command_on_path(name).is_some()
}

pub fn resolve_node_executable() -> Option<PathBuf> {
    find_command_on_path("node")
}

pub use super::android_env::{
    AndroidSdkInfo, android_avds_available, device_host_env_overrides_os, find_android_java_home,
    find_android_sdk,
};

pub fn find_android_sdk_root() -> Option<PathBuf> {
    find_android_sdk().map(|s| s.root)
}

/// Evaluate platform availability matching v1 `LocalDeviceHost.ts:108-122`.
pub fn platform_availability(platform: DevicePlatform) -> DevicePlatformAvailability {
    match platform {
        DevicePlatform::Ios => {
            if !cfg!(target_os = "macos") {
                return DevicePlatformAvailability {
                    platform,
                    available: false,
                    reason: Some("iOS Simulators need macOS with Xcode.".to_owned()),
                };
            }
            if !is_command_available("xcrun") {
                return DevicePlatformAvailability {
                    platform,
                    available: false,
                    reason: Some("Xcode command line tools were not found.".to_owned()),
                };
            }
            DevicePlatformAvailability {
                platform,
                available: true,
                reason: None,
            }
        }
        DevicePlatform::Android => {
            let available = find_android_sdk().is_some();
            DevicePlatformAvailability { platform, available, reason: (!available).then(|| "Android SDK Platform-Tools were not found. Install them with Android Studio or set ANDROID_HOME to your SDK directory.".to_owned()) }
        }
    }
}

/// Produce local host diagnostics (xcrun, node, platform availability).
pub fn diagnose_local_host() -> DeviceHostDiagnostics {
    let xcrun_available = cfg!(target_os = "macos") && is_command_available("xcrun");
    let node_path = resolve_node_executable();
    let node_available = node_path.is_some();
    let platforms = vec![
        platform_availability(DevicePlatform::Ios),
        platform_availability(DevicePlatform::Android),
    ];
    let detail = if !node_available {
        Some("Node.js was not found on PATH. Local device support requires Node.js.".to_owned())
    } else if !platforms.iter().any(|p| p.available) {
        platforms.iter().find_map(|p| p.reason.clone())
    } else {
        None
    };
    DeviceHostDiagnostics {
        xcrun_available,
        node_available,
        node_path: node_path.map(|p| p.to_string_lossy().into_owned()),
        platforms,
        detail,
    }
}

/// Environment overrides for child commands targeting local device tools.
pub fn device_host_env_overrides() -> HashMap<String, String> {
    device_host_env_overrides_os()
        .into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bare `npm` must reach Node's `npm.cmd` on Windows: std appends only `.exe` to a bare
    /// program, so before WA-2 every device tool install there failed with NotFound
    /// (docs/design/windows-landmine-audit.md, spawn-npm-enoent-einval).
    #[cfg(windows)]
    #[ignore = "needs Node's npm on PATH; run on a Windows machine with --ignored"]
    #[tokio::test]
    async fn bare_npm_runs_on_windows() {
        let out = match run_installer_command("npm", &["--version"]).await {
            Ok(out) => out,
            Err(InstallerSpawnError::NotFound) => panic!("npm not found"),
            Err(InstallerSpawnError::Other(e)) => panic!("npm failed to start: {e}"),
        };
        assert!(
            out.status.success(),
            "npm --version exited {:?}",
            out.status
        );
        assert!(!String::from_utf8_lossy(&out.stdout).trim().is_empty());
    }

    /// npm (here cmd.exe) exits while a lifecycle script it started still holds stdout: the
    /// install returns instead of waiting on the pipe, and the script ends with it
    /// (docs/design/windows-landmine-audit.md WA-3, reviews r1 and r2).
    #[cfg(windows)]
    #[tokio::test]
    async fn an_installer_returns_when_its_script_keeps_the_pipe() {
        let dir = std::env::temp_dir().join(format!("goat2-wa3-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("script.pid");
        // The script is a PowerShell started with `start /b`, so it inherits the installer's
        // stdout; it writes its own pid, then sleeps holding the pipe. The installer (cmd.exe)
        // waits for that pid file before it exits, so the script is running when it does.
        let script = format!(
            "Set-Content -LiteralPath '{}' -Value $PID; Start-Sleep -Seconds 60",
            pid_file.display()
        );
        let wait = format!(
            "while (-not (Test-Path -LiteralPath '{}')) {{ Start-Sleep -Milliseconds 50 }}",
            pid_file.display()
        );
        let args: Vec<String> = [
            "/d",
            "/c",
            "start",
            "/b",
            "powershell",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
        ]
        .into_iter()
        .map(String::from)
        .chain([script, "&".into(), "powershell".into(), "-NoProfile".into()])
        .chain(["-NonInteractive".into(), "-Command".into(), wait])
        .collect();
        let mut run = std::pin::pin!(async {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run_installer_command("cmd", &args)
                .await
                .map_err(|e| match e {
                    InstallerSpawnError::NotFound => "not found".to_owned(),
                    InstallerSpawnError::Other(e) => e,
                })
        });
        // The script proves it started before any deadline is armed (AGENTS.md); the install runs
        // meanwhile (it may end right after the pid file appeared).
        let started_by = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let ready = async {
            loop {
                let pid = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                if let Some(pid) = pid {
                    break pid;
                }
                if std::time::Instant::now() >= started_by {
                    panic!("the installer's script never started");
                }
                // discipline-allow: test-fixed-sleep bounded poll for the script's pid file, not a timing assumption
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        };
        let mut ended = None;
        let script_pid = tokio::select! {
            pid = ready => pid,
            result = run.as_mut() => {
                let pid = std::fs::read_to_string(&pid_file)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                ended = Some(result);
                pid.expect("the install ended before its script started")
            }
        };
        let finished = match ended {
            Some(result) => Ok(result),
            None => tokio::time::timeout(std::time::Duration::from_secs(20), run).await,
        };
        let alive = || {
            let out = std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {script_pid}"), "/FO", "CSV", "/NH"])
                .output()
                .expect("tasklist runs");
            String::from_utf8_lossy(&out.stdout).contains(&format!("\"{script_pid}\""))
        };
        let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while alive() && std::time::Instant::now() < gone_by {
            // discipline-allow: test-fixed-sleep bounded poll for the script's exit
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let survived = alive();
        if survived {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &script_pid.to_string(), "/F"])
                .status();
        }
        let _ = std::fs::remove_dir_all(&dir);
        let result = finished.expect("the install waited on its script's pipe");
        assert!(
            result.as_ref().is_ok_and(|out| out.status.success()),
            "the install failed"
        );
        assert!(!survived, "the script outlived the install");
    }

    fn files(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let set: std::collections::HashSet<String> =
            paths.iter().map(|p| (*p).to_owned()).collect();
        move |p: &Path| set.contains(p.to_string_lossy().as_ref())
    }

    #[test]
    fn windows_lookup_takes_pathext_order_never_the_bare_shim() {
        let is_file = files(&[
            r"C:\nodejs\npm",
            r"C:\nodejs\npm.ps1",
            r"C:\nodejs\npm.cmd",
            r"C:\nodejs\node.exe",
        ]);
        let path = std::ffi::OsStr::new(r"C:\nodejs");
        let find = |name: &str, pathext: Option<&str>| {
            windows_command_on_path(
                name,
                Some(path),
                pathext.map(std::ffi::OsStr::new),
                &is_file,
            )
        };
        assert_eq!(find("npm", None), Some(PathBuf::from(r"C:\nodejs\npm.cmd")));
        assert_eq!(
            find("node", None),
            Some(PathBuf::from(r"C:\nodejs\node.exe"))
        );
        assert_eq!(
            find("npm", Some(".COM;.EXE;.PS1;.CMD")),
            Some(PathBuf::from(r"C:\nodejs\npm.cmd"))
        );
        assert_eq!(find("npm", Some(".PS1;.JS")), None);
        assert_eq!(
            find("npm.cmd", None),
            Some(PathBuf::from(r"C:\nodejs\npm.cmd"))
        );
        assert_eq!(find("pnpm", None), None);
        let upper = files(&[r"C:\npm-global\codex.CMD"]);
        assert_eq!(
            windows_command_on_path(
                "codex",
                Some(std::ffi::OsStr::new(r"C:\npm-global")),
                None,
                &upper
            ),
            Some(PathBuf::from(r"C:\npm-global\codex.CMD"))
        );
    }

    #[test]
    fn windows_lookup_reads_quoted_path_entries() {
        let is_file = files(&[r"C:\a;b\node.exe"]);
        let path = std::ffi::OsStr::new(r#"C:\x;"C:\a;b";C:\y"#);
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"C:\a;b\node.exe"))
        );
    }

    /// A hand-edited PATH with an unmatched quote hides nothing after it: Windows' own process
    /// search does not read quotes (fuck-powershell path-unmatched-quote-swallows, WA-7).
    #[test]
    fn windows_lookup_survives_an_unmatched_quote() {
        let is_file = files(&[r"C:\nodejs\node.exe"]);
        let path = std::ffi::OsStr::new(r#"C:\x;"C:\broken;C:\nodejs"#);
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"C:\nodejs\node.exe"))
        );
    }

    #[test]
    fn windows_lookup_skips_relative_and_empty_path_entries() {
        let is_file = files(&[
            r".\node.exe",
            r"node.exe",
            r"tools\node.exe",
            r"D:\node\node.exe",
        ]);
        let path = std::ffi::OsStr::new(r".;;tools;D:\node\");
        assert_eq!(
            windows_command_on_path("node", Some(path), None, &is_file),
            Some(PathBuf::from(r"D:\node\node.exe"))
        );
        let unc = files(&[r"\\server\share\node.exe"]);
        assert_eq!(
            windows_command_on_path(
                "node",
                Some(std::ffi::OsStr::new(r"\\server\share")),
                None,
                &unc
            ),
            Some(PathBuf::from(r"\\server\share\node.exe"))
        );
    }

    #[test]
    fn pinned_versions_match_embedded_json() {
        let versions = pinned_versions();
        assert_eq!(versions.expo_device_hub, "0.19.1");
        assert_eq!(versions.agent_device, "0.21.36");
        assert_eq!(device_hub_version(), "0.19.1");
        assert_eq!(agent_device_version(), "0.21.36");
    }

    #[test]
    fn install_complete_detection_requires_both_entry_and_matching_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = hub_tool_paths(tmp.path());
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Entry alone without sentinel is incomplete.
        std::fs::create_dir_all(paths.entry_path.parent().unwrap()).unwrap();
        std::fs::write(&paths.entry_path, "// entry").unwrap();
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Sentinel with wrong version is incomplete.
        std::fs::write(&paths.sentinel_path, "0.0.1\n").unwrap();
        assert!(!is_tool_installed_at(&paths, device_hub_version()));

        // Sentinel matching pinned version marks install complete.
        std::fs::write(&paths.sentinel_path, format!("{}\n", device_hub_version())).unwrap();
        assert!(is_tool_installed_at(&paths, device_hub_version()));
        assert!(is_device_hub_installed(tmp.path()));
    }

    #[test]
    fn atomic_staging_path_is_sibling_of_install_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = agent_tool_paths(tmp.path());
        let staging = staging_dir_path(&paths.install_dir, "abc123");
        assert_eq!(staging.parent(), paths.install_dir.parent());
        assert_eq!(
            staging.file_name().and_then(|n| n.to_str()),
            Some(".staging-abc123")
        );
        assert!(
            paths
                .entry_path
                .ends_with("node_modules/agent-device/bin/agent-device.mjs")
        );
    }

    #[test]
    fn inspect_tool_versions_ignores_partial_and_sorts_valid() {
        let tmp = tempfile::tempdir().unwrap();
        for ver in ["0.18.0", "0.19.1"] {
            let paths = tool_paths_for(tmp.path(), DEVICE_HUB_PACKAGE, ver, HUB_ENTRY);
            std::fs::create_dir_all(paths.entry_path.parent().unwrap()).unwrap();
            std::fs::write(&paths.entry_path, "// cli").unwrap();
            std::fs::write(&paths.sentinel_path, format!("{ver}\n")).unwrap();
        }
        // Staging dir and unverified version must be ignored.
        std::fs::create_dir_all(
            tmp.path()
                .join("tools")
                .join(DEVICE_HUB_PACKAGE)
                .join(".staging-x"),
        )
        .unwrap();
        let partial = tool_paths_for(tmp.path(), DEVICE_HUB_PACKAGE, "0.17.0", HUB_ENTRY);
        std::fs::create_dir_all(partial.entry_path.parent().unwrap()).unwrap();
        std::fs::write(&partial.entry_path, "// partial").unwrap();

        let inspected = inspect_tool_versions(tmp.path(), Some("0.19.1"), None);
        assert_eq!(inspected.hub.required_version, "0.19.1");
        assert_eq!(inspected.hub.installed_versions, vec!["0.18.0", "0.19.1"]);
        assert_eq!(inspected.hub.running_version.as_deref(), Some("0.19.1"));
        assert!(inspected.agent.installed_versions.is_empty());
    }

    #[test]
    fn helper_paths_detect_vendored_serve_sim_files() {
        let tmp = tempfile::tempdir().unwrap();
        let hub = hub_tool_paths(tmp.path());
        let missing = resolve_helper_paths(&hub);
        assert!(missing.serve_sim_ax_settings.is_none());
        assert!(missing.serve_sim_cli.is_none());

        let dist = hub
            .install_dir
            .join("node_modules")
            .join(DEVICE_HUB_PACKAGE)
            .join("vendor")
            .join("serve-sim")
            .join("dist");
        std::fs::create_dir_all(dist.join("simax")).unwrap();
        std::fs::write(dist.join("simax").join("serve-sim-ax-settings"), "bin").unwrap();
        std::fs::write(dist.join("serve-sim.js"), "js").unwrap();

        let found = resolve_helper_paths(&hub);
        assert!(found.serve_sim_ax_settings.is_some());
        assert!(found.serve_sim_cli.is_some());
    }
}
