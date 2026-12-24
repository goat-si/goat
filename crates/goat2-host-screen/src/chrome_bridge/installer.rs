//! 3-OS Native Messaging host installer, uninstaller, status reporter, and doctor CLI:
//! `goat2-host chrome-bridge <install|uninstall|status|doctor>`.
//!
//! Guarantees:
//! - macOS: user-scope `~/Library/Application Support/.../NativeMessagingHosts/` across 10 Chromium
//!   browsers (`sudo` never required).
//! - Linux: user-scope `$XDG_CONFIG_HOME/.../NativeMessagingHosts/` across 9 Chromium browsers,
//!   plus Flatpak/Snap sandbox detection and guidance in `doctor`.
//! - Windows: stable wrapper copy at `%LOCALAPPDATA%\GOAT\chrome-bridge\goat2-chrome-native-host.exe`
//!   (tolerating locked running copies) + Win32 `HKCU` Registry registration across 4 browsers via
//!   `windows-sys` (`reg.exe` shell calls = 0).
//! - Never edits Chrome `Preferences` or `Local State` (respects extension removal tombstones).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::auth::{bridge_token_path, validate_extension_id};
use super::ipc::{unix_socket_path, verify_secure_run_dir};
use super::{NATIVE_HOST_FLAG, NATIVE_HOST_NAME, NATIVE_HOST_NAME_DEV};

/// Default published Chrome extension ID placeholder for local dev/unpacked overrides when the
/// user supplies `--extension-id`; `install` requires a valid 32-char `[a-p]` ID (or `GOAT2_CHROME_EXTENSION_ID`).
pub const DEV_EXTENSION_ID_ENV: &str = "GOAT2_CHROME_EXTENSION_ID";

/// Native Messaging host registration channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BridgeChannel {
    Stable,
    Dev,
}

impl BridgeChannel {
    pub fn host_name(self) -> &'static str {
        match self {
            Self::Stable => NATIVE_HOST_NAME,
            Self::Dev => NATIVE_HOST_NAME_DEV,
        }
    }

    pub fn manifest_filename(self) -> String {
        format!("{}.json", self.host_name())
    }

    /// Derive the default Native Messaging registration channel for a GOAT data home so a Dev app
    /// does not collide with Stable/Nightly registrations.
    pub fn for_data_dir(data_dir: &Path) -> Self {
        let is_dev = data_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with("-dev") || lower.contains("goat2-dev") || lower == "dev"
            });
        if is_dev { Self::Dev } else { Self::Stable }
    }
}

/// Target operating system for path discovery (injectable for cross-OS unit tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetOs {
    MacOs,
    Linux,
    Windows,
}

impl TargetOs {
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
        {
            Self::Linux
        }
    }
}

/// One supported Chromium-family browser target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTarget {
    pub id: &'static str,
    pub display_name: &'static str,
    /// Directory whose presence indicates the browser is installed (for POSIX targets).
    pub detect_dir: PathBuf,
    /// Directory where `com.goat.browser_bridge.json` is written (POSIX) or manifest path (Windows).
    pub manifest_dir: PathBuf,
    /// Windows `HKCU` registry subkey (present only on Windows).
    pub windows_registry_key: Option<String>,
}

/// Injectable environment paths so macOS/Linux/Windows installation logic is testable on any OS.
#[derive(Debug, Clone)]
pub struct InstallEnv {
    pub os: TargetOs,
    pub home_dir: PathBuf,
    pub xdg_config_home: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub host_binary: PathBuf,
}

impl InstallEnv {
    pub fn from_system(data_dir: PathBuf, host_binary: Option<PathBuf>) -> Result<Self, String> {
        let home_dir = goat2_engine_api::home::host_home()
            .ok_or_else(|| "could not determine user home directory".to_owned())?;
        let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let local_app_data = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let resolved_bin = match host_binary {
            Some(p) => p,
            None => std::env::current_exe()
                .map_err(|e| format!("could not resolve current executable path: {e}"))?,
        };
        Ok(Self {
            os: TargetOs::current(),
            home_dir,
            xdg_config_home,
            local_app_data,
            data_dir,
            host_binary: resolved_bin,
        })
    }

    /// Stable wrapper path referenced by the Chrome Native Messaging manifest `path` field.
    pub fn wrapper_path(&self) -> PathBuf {
        match self.os {
            TargetOs::MacOs | TargetOs::Linux => self
                .data_dir
                .join("chrome-bridge")
                .join("goat2-chrome-native-host"),
            TargetOs::Windows => self
                .windows_bridge_dir()
                .join("goat2-chrome-native-host.exe"),
        }
    }

    /// Windows stable bridge directory (`%LOCALAPPDATA%\GOAT\chrome-bridge`).
    pub fn windows_bridge_dir(&self) -> PathBuf {
        self.local_app_data
            .clone()
            .unwrap_or_else(|| self.home_dir.join("AppData").join("Local"))
            .join("GOAT")
            .join("chrome-bridge")
    }

    /// Enumerate every browser target for `self.os` and `channel`.
    pub fn browser_targets(&self, channel: BridgeChannel) -> Vec<BrowserTarget> {
        match self.os {
            TargetOs::MacOs => {
                let app_support = self.home_dir.join("Library").join("Application Support");
                let specs: &[(&str, &str, &str)] = &[
                    ("chrome", "Google Chrome", "Google/Chrome"),
                    ("chrome-beta", "Google Chrome Beta", "Google/Chrome Beta"),
                    (
                        "chrome-canary",
                        "Google Chrome Canary",
                        "Google/Chrome Canary",
                    ),
                    (
                        "chrome-for-testing",
                        "Google Chrome for Testing",
                        "Google/Chrome for Testing",
                    ),
                    ("chromium", "Chromium", "Chromium"),
                    ("brave", "Brave", "BraveSoftware/Brave-Browser"),
                    ("edge", "Microsoft Edge", "Microsoft Edge"),
                    ("arc", "Arc", "Arc/User Data"),
                    ("vivaldi", "Vivaldi", "Vivaldi"),
                    ("opera", "Opera", "com.operasoftware.Opera"),
                ];
                specs
                    .iter()
                    .map(|(id, name, rel)| {
                        let base = app_support.join(rel);
                        BrowserTarget {
                            id,
                            display_name: name,
                            detect_dir: base.clone(),
                            manifest_dir: base.join("NativeMessagingHosts"),
                            windows_registry_key: None,
                        }
                    })
                    .collect()
            }
            TargetOs::Linux => {
                let cfg = self
                    .xdg_config_home
                    .clone()
                    .unwrap_or_else(|| self.home_dir.join(".config"));
                let specs: &[(&str, &str, &str)] = &[
                    ("chrome", "Google Chrome", "google-chrome"),
                    ("chrome-beta", "Google Chrome Beta", "google-chrome-beta"),
                    (
                        "chrome-unstable",
                        "Google Chrome Unstable",
                        "google-chrome-unstable",
                    ),
                    (
                        "chrome-for-testing",
                        "Google Chrome for Testing",
                        "google-chrome-for-testing",
                    ),
                    ("chromium", "Chromium", "chromium"),
                    ("brave", "Brave", "BraveSoftware/Brave-Browser"),
                    ("edge", "Microsoft Edge", "microsoft-edge"),
                    ("vivaldi", "Vivaldi", "vivaldi"),
                    ("opera", "Opera", "opera"),
                ];
                specs
                    .iter()
                    .map(|(id, name, rel)| {
                        let base = cfg.join(rel);
                        BrowserTarget {
                            id,
                            display_name: name,
                            detect_dir: base.clone(),
                            manifest_dir: base.join("NativeMessagingHosts"),
                            windows_registry_key: None,
                        }
                    })
                    .collect()
            }
            TargetOs::Windows => {
                let host_name = channel.host_name();
                let bridge_dir = self.windows_bridge_dir();
                let specs: &[(&str, &str, &str)] = &[
                    ("chrome", "Google Chrome", "Software\\Google\\Chrome"),
                    ("chromium", "Chromium", "Software\\Chromium"),
                    ("brave", "Brave", "Software\\BraveSoftware\\Brave-Browser"),
                    ("edge", "Microsoft Edge", "Software\\Microsoft\\Edge"),
                ];
                specs
                    .iter()
                    .map(|(id, name, reg_base)| BrowserTarget {
                        id,
                        display_name: name,
                        detect_dir: bridge_dir.clone(),
                        manifest_dir: bridge_dir.clone(),
                        windows_registry_key: Some(format!(
                            "{reg_base}\\NativeMessagingHosts\\{host_name}"
                        )),
                    })
                    .collect()
            }
        }
    }
}

/// JSON schema of a Chrome Native Messaging host manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeMessagingManifest {
    pub name: String,
    pub description: String,
    pub path: String,
    #[serde(rename = "type")]
    pub host_type: String,
    pub allowed_origins: Vec<String>,
}

/// Build the Native Messaging manifest JSON structure for `channel`, `wrapper_path`, and `extension_ids`.
pub fn build_manifest(
    channel: BridgeChannel,
    wrapper_path: &Path,
    extension_ids: &[String],
) -> Result<NativeMessagingManifest, String> {
    if extension_ids.is_empty() {
        return Err("at least one 32-character [a-p] Chrome extension ID is required".to_owned());
    }
    let mut allowed_origins = Vec::with_capacity(extension_ids.len());
    for id in extension_ids {
        if !validate_extension_id(id) {
            return Err(format!(
                "invalid Chrome extension ID '{id}' (expected 32 lowercase characters a-p)"
            ));
        }
        let origin = format!("chrome-extension://{id}/");
        if !allowed_origins.contains(&origin) {
            allowed_origins.push(origin);
        }
    }
    Ok(NativeMessagingManifest {
        name: channel.host_name().to_owned(),
        description: "GOAT Local Browser Automation Bridge".to_owned(),
        path: wrapper_path.to_string_lossy().into_owned(),
        host_type: "stdio".to_owned(),
        allowed_origins,
    })
}

/// Options for `chrome-bridge install`.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub channel: BridgeChannel,
    pub extension_ids: Vec<String>,
    pub all_browsers: bool,
    pub browsers: Vec<String>,
}

/// Per-browser registration outcome.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserRegistrationStatus {
    pub browser_id: String,
    pub display_name: String,
    pub detected: bool,
    pub installed: bool,
    pub manifest_path: String,
    pub wrapper_matches: bool,
    pub allowed_origins: Vec<String>,
}

/// Structured output for `install` / `uninstall` / `status` / `doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeCliReport {
    pub command: String,
    pub ok: bool,
    pub channel: BridgeChannel,
    pub host_name: String,
    pub wrapper_path: String,
    pub wrapper_exists: bool,
    pub browsers: Vec<BrowserRegistrationStatus>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<DoctorCheck>,
}

/// One diagnostic check row emitted by `chrome-bridge doctor`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorCheck {
    pub name: String,
    pub status: String, // "ok" | "warn" | "error"
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}

/// Install the stable wrapper and Native Messaging manifests idempotently.
pub fn install(env: &InstallEnv, opts: &InstallOptions) -> Result<BridgeCliReport, String> {
    let wrapper_path = env.wrapper_path();
    let manifest = build_manifest(opts.channel, &wrapper_path, &opts.extension_ids)?;
    let manifest_json =
        serde_json::to_string_pretty(&manifest).map_err(|e| format!("serialize manifest: {e}"))?;

    let mut warnings = Vec::new();
    install_wrapper(env, &wrapper_path, &mut warnings)?;

    let targets = env.browser_targets(opts.channel);
    let mut results = Vec::new();
    let manifest_file = opts.channel.manifest_filename();

    for target in targets {
        let detected = target.detect_dir.exists();
        let selected = if !opts.browsers.is_empty() {
            opts.browsers.iter().any(|b| b == target.id)
        } else {
            opts.all_browsers || detected || env.os == TargetOs::Windows
        };
        let manifest_path = target.manifest_dir.join(&manifest_file);
        if selected {
            write_manifest_atomic(&manifest_path, &manifest_json)?;
            #[cfg(windows)]
            if let Some(reg_key) = &target.windows_registry_key {
                windows_registry::write_hkcu_default(reg_key, &manifest_path)?;
            }
            results.push(BrowserRegistrationStatus {
                browser_id: target.id.to_owned(),
                display_name: target.display_name.to_owned(),
                detected,
                installed: true,
                manifest_path: manifest_path.display().to_string(),
                wrapper_matches: true,
                allowed_origins: manifest.allowed_origins.clone(),
            });
        } else {
            results.push(BrowserRegistrationStatus {
                browser_id: target.id.to_owned(),
                display_name: target.display_name.to_owned(),
                detected,
                installed: false,
                manifest_path: manifest_path.display().to_string(),
                wrapper_matches: false,
                allowed_origins: Vec::new(),
            });
        }
    }

    let any_installed = results.iter().any(|r| r.installed);
    if !any_installed {
        warnings.push(
            "no supported Chromium browser data directories were detected; re-run with --all-browsers to pre-register manifests".to_owned(),
        );
    }

    Ok(BridgeCliReport {
        command: "install".to_owned(),
        ok: any_installed,
        channel: opts.channel,
        host_name: opts.channel.host_name().to_owned(),
        wrapper_path: wrapper_path.display().to_string(),
        wrapper_exists: wrapper_path.exists(),
        browsers: results,
        warnings,
        diagnostics: Vec::new(),
    })
}

/// Remove all installed Native Messaging manifests, registry keys (Windows), and wrapper script.
pub fn uninstall(env: &InstallEnv, channel: BridgeChannel) -> Result<BridgeCliReport, String> {
    uninstall_inner(env, channel, false)
}

/// Returns true iff the wrapper at `env.wrapper_path()` belongs to `env`.
/// On macOS/Linux each `data_dir` has its own wrapper path; on Windows the executable under
/// `%LOCALAPPDATA%\GOAT\chrome-bridge` is shared across installs, so ownership requires the
/// adjacent data-dir sidecar file to match `env.data_dir`.
pub fn wrapper_owned_by_env(env: &InstallEnv) -> bool {
    if env.os != TargetOs::Windows {
        return true;
    }
    let wrapper_path = env.wrapper_path();
    let Some(parent) = wrapper_path.parent() else {
        return false;
    };
    let sidecar = parent.join(super::shim::WRAPPER_DATA_DIR_SIDECAR);
    let Ok(raw) = std::fs::read_to_string(sidecar) else {
        return false;
    };
    raw.trim() == env.data_dir.to_string_lossy().as_ref()
}

/// Returns true iff a Native Messaging manifest's `path` belongs to THIS GOAT installation.
pub fn manifest_owned_by_env(env: &InstallEnv, manifest_path_field: &str) -> bool {
    manifest_path_field == env.wrapper_path().to_string_lossy().as_ref()
        && wrapper_owned_by_env(env)
}

/// Remove only Native Messaging manifests owned by THIS host (never deleting
/// registrations owned by another GOAT installation), plus this host's wrapper script.
pub fn uninstall_owned(
    env: &InstallEnv,
    channel: BridgeChannel,
) -> Result<BridgeCliReport, String> {
    uninstall_inner(env, channel, true)
}

fn uninstall_inner(
    env: &InstallEnv,
    channel: BridgeChannel,
    only_owned: bool,
) -> Result<BridgeCliReport, String> {
    let wrapper_path = env.wrapper_path();
    let manifest_file = channel.manifest_filename();
    let mut results = Vec::new();
    let mut warnings = Vec::new();
    let mut any_foreign_kept = false;

    for target in env.browser_targets(channel) {
        let manifest_path = target.manifest_dir.join(&manifest_file);
        let parsed = std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<NativeMessagingManifest>(&raw).ok());
        let owned_by_other = only_owned
            && parsed
                .as_ref()
                .is_some_and(|manifest| !manifest_owned_by_env(env, &manifest.path));
        if owned_by_other {
            any_foreign_kept = true;
            let allowed = parsed.map(|m| m.allowed_origins).unwrap_or_default();
            results.push(BrowserRegistrationStatus {
                browser_id: target.id.to_owned(),
                display_name: target.display_name.to_owned(),
                detected: target.detect_dir.exists(),
                installed: true,
                manifest_path: manifest_path.display().to_string(),
                wrapper_matches: false,
                allowed_origins: allowed,
            });
            continue;
        }
        if manifest_path.exists()
            && let Err(err) = std::fs::remove_file(&manifest_path)
        {
            warnings.push(format!(
                "could not remove {}: {err}",
                manifest_path.display()
            ));
        }
        #[cfg(windows)]
        if let Some(reg_key) = &target.windows_registry_key
            && let Err(err) = windows_registry::delete_hkcu_key(reg_key)
        {
            warnings.push(format!("could not remove HKCU\\{reg_key}: {err}"));
        }
        results.push(BrowserRegistrationStatus {
            browser_id: target.id.to_owned(),
            display_name: target.display_name.to_owned(),
            detected: target.detect_dir.exists(),
            installed: false,
            manifest_path: manifest_path.display().to_string(),
            wrapper_matches: false,
            allowed_origins: Vec::new(),
        });
    }

    let other_channel = match channel {
        BridgeChannel::Stable => BridgeChannel::Dev,
        BridgeChannel::Dev => BridgeChannel::Stable,
    };
    let other_file = other_channel.manifest_filename();
    let other_channel_installed = env
        .browser_targets(other_channel)
        .iter()
        .any(|t| t.manifest_dir.join(&other_file).exists());

    let may_remove_wrapper = !other_channel_installed
        && (!only_owned || (!any_foreign_kept && wrapper_owned_by_env(env)));
    if may_remove_wrapper {
        if wrapper_path.exists()
            && let Err(err) = std::fs::remove_file(&wrapper_path)
        {
            warnings.push(format!(
                "could not remove wrapper {}: {err}",
                wrapper_path.display()
            ));
        }
        if let Some(parent) = wrapper_path.parent() {
            let sidecar = parent.join(super::shim::WRAPPER_DATA_DIR_SIDECAR);
            if sidecar.exists() {
                let _ = std::fs::remove_file(sidecar);
            }
        }
    }

    Ok(BridgeCliReport {
        command: "uninstall".to_owned(),
        ok: warnings.is_empty(),
        channel,
        host_name: channel.host_name().to_owned(),
        wrapper_path: wrapper_path.display().to_string(),
        wrapper_exists: wrapper_path.exists(),
        browsers: results,
        warnings,
        diagnostics: Vec::new(),
    })
}

/// Inspect installed manifests and wrapper status without modifying disk.
pub fn status(env: &InstallEnv, channel: BridgeChannel) -> BridgeCliReport {
    let wrapper_path = env.wrapper_path();
    let wrapper_str = wrapper_path.to_string_lossy().into_owned();
    let manifest_file = channel.manifest_filename();
    let mut results = Vec::new();

    for target in env.browser_targets(channel) {
        let manifest_path = target.manifest_dir.join(&manifest_file);
        let parsed = std::fs::read_to_string(&manifest_path)
            .ok()
            .and_then(|raw| serde_json::from_str::<NativeMessagingManifest>(&raw).ok());
        let (installed, wrapper_matches, allowed_origins) = match parsed {
            Some(m) => (
                true,
                m.path == wrapper_str && wrapper_path.exists(),
                m.allowed_origins,
            ),
            None => (false, false, Vec::new()),
        };
        results.push(BrowserRegistrationStatus {
            browser_id: target.id.to_owned(),
            display_name: target.display_name.to_owned(),
            detected: target.detect_dir.exists(),
            installed,
            manifest_path: manifest_path.display().to_string(),
            wrapper_matches,
            allowed_origins,
        });
    }

    let ok = wrapper_path.exists() && results.iter().any(|r| r.installed && r.wrapper_matches);
    BridgeCliReport {
        command: "status".to_owned(),
        ok,
        channel,
        host_name: channel.host_name().to_owned(),
        wrapper_path: wrapper_str,
        wrapper_exists: wrapper_path.exists(),
        browsers: results,
        warnings: Vec::new(),
        diagnostics: Vec::new(),
    }
}

/// Run end-to-end diagnostics (wrapper, manifests, IPC directory/socket, Flatpak/Snap portals).
pub fn doctor(env: &InstallEnv, channel: BridgeChannel) -> BridgeCliReport {
    let mut report = status(env, channel);
    report.command = "doctor".to_owned();
    let mut checks = Vec::new();

    // 1) Wrapper binary/script check.
    let wrapper_path = env.wrapper_path();
    if wrapper_path.exists() {
        checks.push(DoctorCheck {
            name: "native_host_wrapper".to_owned(),
            status: "ok".to_owned(),
            detail: format!("wrapper present at {}", wrapper_path.display()),
            next_step: None,
        });
    } else {
        checks.push(DoctorCheck {
            name: "native_host_wrapper".to_owned(),
            status: "error".to_owned(),
            detail: format!("wrapper missing at {}", wrapper_path.display()),
            next_step: Some(
                "Run `goat2-host chrome-bridge install --extension-id <32-char-id>`.".to_owned(),
            ),
        });
    }

    // 2) Manifest registration check.
    let installed_count = report.browsers.iter().filter(|b| b.installed).count();
    let matching_count = report
        .browsers
        .iter()
        .filter(|b| b.installed && b.wrapper_matches)
        .count();
    if installed_count == 0 {
        checks.push(DoctorCheck {
            name: "native_messaging_manifests".to_owned(),
            status: "error".to_owned(),
            detail: "no Native Messaging manifests registered".to_owned(),
            next_step: Some(
                "Run `goat2-host chrome-bridge install --extension-id <32-char-id>`.".to_owned(),
            ),
        });
    } else if matching_count < installed_count {
        checks.push(DoctorCheck {
            name: "native_messaging_manifests".to_owned(),
            status: "warn".to_owned(),
            detail: format!(
                "{installed_count} manifest(s) found, but {} point to a stale wrapper path",
                installed_count - matching_count
            ),
            next_step: Some(
                "Re-run `goat2-host chrome-bridge install` to repair stale paths.".to_owned(),
            ),
        });
    } else {
        checks.push(DoctorCheck {
            name: "native_messaging_manifests".to_owned(),
            status: "ok".to_owned(),
            detail: format!("{installed_count} browser manifest(s) registered and up to date"),
            next_step: None,
        });
    }

    // 3) Local IPC directory & daemon liveness check.
    let run_dir = env.data_dir.join("run");
    if run_dir.exists() {
        match verify_secure_run_dir(&run_dir) {
            Ok(()) => checks.push(DoctorCheck {
                name: "ipc_run_dir".to_owned(),
                status: "ok".to_owned(),
                detail: format!("{} permissions verified (0700)", run_dir.display()),
                next_step: None,
            }),
            Err(err) => checks.push(DoctorCheck {
                name: "ipc_run_dir".to_owned(),
                status: "error".to_owned(),
                detail: err.to_string(),
                next_step: Some(format!(
                    "Ensure {} is a non-symlink directory with mode 0700.",
                    run_dir.display()
                )),
            }),
        }
    } else {
        checks.push(DoctorCheck {
            name: "ipc_run_dir".to_owned(),
            status: "warn".to_owned(),
            detail: "host daemon run directory does not exist yet (goat2-host may not be running)"
                .to_owned(),
            next_step: Some("Start `goat2-host` or the GOAT desktop app.".to_owned()),
        });
    }

    let token_exists = bridge_token_path(&env.data_dir).exists();
    let sock_exists = env.os != TargetOs::Windows && unix_socket_path(&env.data_dir).exists();
    if token_exists && (env.os == TargetOs::Windows || sock_exists) {
        checks.push(DoctorCheck {
            name: "host_bridge_daemon".to_owned(),
            status: "ok".to_owned(),
            detail: "local bridge token and endpoint present".to_owned(),
            next_step: None,
        });
    } else {
        checks.push(DoctorCheck {
            name: "host_bridge_daemon".to_owned(),
            status: "warn".to_owned(),
            detail: "goat2-host Chrome bridge endpoint is not currently active".to_owned(),
            next_step: Some("Start `goat2-host` to activate the Chrome bridge broker.".to_owned()),
        });
    }

    // 4) Linux Flatpak / Snap sandbox portal diagnostics.
    if env.os == TargetOs::Linux {
        let flatpak_chrome = env.home_dir.join(".var/app/com.google.Chrome");
        let flatpak_chromium = env.home_dir.join(".var/app/org.chromium.Chromium");
        let snap_chromium = env.home_dir.join("snap/chromium");
        if flatpak_chrome.exists() || flatpak_chromium.exists() {
            checks.push(DoctorCheck {
                name: "linux_flatpak_sandbox".to_owned(),
                status: "warn".to_owned(),
                detail: "Flatpak-sandboxed Chrome/Chromium detected (~/.var/app/...)".to_owned(),
                next_step: Some(
                    "Flatpak isolates NativeMessagingHosts; install the host manifest inside the Flatpak config path or use a non-sandboxed Chrome/Chromium package."
                        .to_owned(),
                ),
            });
        }
        if snap_chromium.exists() {
            checks.push(DoctorCheck {
                name: "linux_snap_sandbox".to_owned(),
                status: "warn".to_owned(),
                detail: "Snap-sandboxed Chromium detected (~/snap/chromium)".to_owned(),
                next_step: Some(
                    "Snap Chromium requires xdg-desktop-portal NativeMessaging support (Ubuntu 22.10+); if connection fails, prefer the native .deb/.rpm Chrome build."
                        .to_owned(),
                ),
            });
        }
    }

    // 5) Extension installation note (never inspects/modifies Chrome Preferences tombstones).
    checks.push(DoctorCheck {
        name: "extension_tombstone_policy".to_owned(),
        status: "ok".to_owned(),
        detail: "Chrome Preferences and Local State are never modified; install or re-enable GOAT Browser Bridge from chrome://extensions or the Chrome Web Store."
            .to_owned(),
        next_step: None,
    });

    report.ok = !checks.iter().any(|c| c.status == "error");
    report.diagnostics = checks;
    report
}

fn install_wrapper(
    env: &InstallEnv,
    wrapper_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    if let Some(parent) = wrapper_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create wrapper directory {}: {e}", parent.display()))?;
    }

    match env.os {
        TargetOs::MacOs | TargetOs::Linux => {
            let escaped_bin = shell_single_quote(&env.host_binary.to_string_lossy());
            let escaped_data = shell_single_quote(&env.data_dir.to_string_lossy());
            let script = format!(
                "#!/bin/sh\n# Managed by goat2-host chrome-bridge install.\nexec {escaped_bin} {NATIVE_HOST_FLAG} --data-dir {escaped_data} \"$@\"\n"
            );
            write_file_atomic(wrapper_path, script.as_bytes(), 0o755)?;
        }
        TargetOs::Windows => {
            // Copy host executable to a stable path under %LOCALAPPDATA%\GOAT\chrome-bridge\
            // so auto-updater version directory changes never break Chrome's manifest path.
            if env.host_binary != wrapper_path {
                match std::fs::copy(&env.host_binary, wrapper_path) {
                    Ok(_) => {}
                    Err(err) if wrapper_path.exists() => {
                        warnings.push(format!(
                            "kept existing locked Windows wrapper at {} ({err})",
                            wrapper_path.display()
                        ));
                    }
                    Err(err) => {
                        return Err(format!(
                            "copy Windows wrapper to {}: {err}",
                            wrapper_path.display()
                        ));
                    }
                }
            }
            // Record the target data_dir next to the Windows wrapper so Chrome's flagless launch
            // resolves custom/dev data directories reliably.
            if let Some(parent) = wrapper_path.parent() {
                let sidecar = parent.join(super::shim::WRAPPER_DATA_DIR_SIDECAR);
                write_file_atomic(&sidecar, env.data_dir.to_string_lossy().as_bytes(), 0o600)?;
            }
        }
    }
    Ok(())
}

fn shell_single_quote(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    out.push('\'');
    for ch in input.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn write_manifest_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create manifest directory {}: {e}", parent.display()))?;
    }
    write_file_atomic(path, content.as_bytes(), 0o644)
}

fn write_file_atomic(target: &Path, bytes: &[u8], unix_mode: u32) -> Result<(), String> {
    use std::io::Write as _;

    let parent = target
        .parent()
        .ok_or_else(|| format!("target {} has no parent directory", target.display()))?;
    let tmp = parent.join(format!(
        ".tmp-goat2-cb-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(unix_mode);
    }
    let mut file = opts
        .open(&tmp)
        .map_err(|e| format!("create temp file {}: {e}", tmp.display()))?;
    file.write_all(bytes)
        .map_err(|e| format!("write temp file {}: {e}", tmp.display()))?;
    file.sync_all()
        .map_err(|e| format!("sync temp file {}: {e}", tmp.display()))?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(unix_mode))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    #[cfg(not(unix))]
    let _ = unix_mode;

    std::fs::rename(&tmp, target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), target.display())
    })?;
    Ok(())
}

/// CLI entrypoint for `goat2-host chrome-bridge <install|uninstall|status|doctor> [flags]`.
pub fn run_cli(args: &[String]) -> i32 {
    let parsed = match parse_cli_args(args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("goat2-host chrome-bridge: {msg}");
            return 2;
        }
    };
    let env = match InstallEnv::from_system(parsed.data_dir, parsed.host_bin) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("goat2-host chrome-bridge: {err}");
            return 1;
        }
    };
    let report = match parsed.subcommand.as_str() {
        "install" => match install(
            &env,
            &InstallOptions {
                channel: parsed.channel,
                extension_ids: parsed.extension_ids,
                all_browsers: parsed.all_browsers,
                browsers: parsed.browsers,
            },
        ) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("goat2-host chrome-bridge install: {err}");
                return 1;
            }
        },
        "uninstall" => match uninstall(&env, parsed.channel) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("goat2-host chrome-bridge uninstall: {err}");
                return 1;
            }
        },
        "status" => status(&env, parsed.channel),
        "doctor" => doctor(&env, parsed.channel),
        other => {
            eprintln!("goat2-host chrome-bridge: unknown subcommand '{other}'");
            return 2;
        }
    };

    if parsed.json {
        if let Ok(text) = serde_json::to_string_pretty(&report) {
            println!("{text}");
        }
    } else {
        print_human_report(&report);
    }
    if report.ok { 0 } else { 1 }
}

struct ParsedBridgeCli {
    subcommand: String,
    data_dir: PathBuf,
    host_bin: Option<PathBuf>,
    channel: BridgeChannel,
    extension_ids: Vec<String>,
    all_browsers: bool,
    browsers: Vec<String>,
    json: bool,
}

fn parse_cli_args(args: &[String]) -> Result<ParsedBridgeCli, String> {
    let Some(subcommand) = args.first().cloned() else {
        return Err("expected subcommand: install | uninstall | status | doctor".to_owned());
    };
    if !matches!(
        subcommand.as_str(),
        "install" | "uninstall" | "status" | "doctor"
    ) {
        return Err(format!(
            "unknown subcommand '{subcommand}' (expected install | uninstall | status | doctor)"
        ));
    }

    let mut data_dir: Option<PathBuf> = goat2_engine_api::home::data_dir_env().map(PathBuf::from);
    let mut host_bin: Option<PathBuf> = None;
    let mut channel = BridgeChannel::Stable;
    let mut extension_ids: Vec<String> = Vec::new();
    let mut all_browsers = false;
    let mut browsers = Vec::new();
    let mut json = false;

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--all-browsers" => all_browsers = true,
            "--data-dir" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --data-dir".to_owned())?;
                data_dir = Some(PathBuf::from(val));
            }
            "--host-bin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --host-bin".to_owned())?;
                host_bin = Some(PathBuf::from(val));
            }
            "--channel" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --channel".to_owned())?;
                channel = match val.as_str() {
                    "stable" => BridgeChannel::Stable,
                    "dev" => BridgeChannel::Dev,
                    _ => return Err(format!("invalid channel '{val}' (expected stable | dev)")),
                };
            }
            "--extension-id" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --extension-id".to_owned())?;
                extension_ids.push(val.clone());
            }
            "--browser" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --browser".to_owned())?;
                browsers.push(val.clone());
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    if extension_ids.is_empty()
        && let Ok(env_id) = std::env::var(DEV_EXTENSION_ID_ENV)
        && !env_id.trim().is_empty()
    {
        extension_ids.push(env_id.trim().to_owned());
    }

    let resolved_data_dir = match data_dir {
        Some(d) => d,
        None => goat2_engine_api::home::host_home()
            .map(|h| h.join(".goat2"))
            .ok_or_else(|| "could not resolve default data dir".to_owned())?,
    };

    Ok(ParsedBridgeCli {
        subcommand,
        data_dir: resolved_data_dir,
        host_bin,
        channel,
        extension_ids,
        all_browsers,
        browsers,
        json,
    })
}

fn print_human_report(report: &BridgeCliReport) {
    println!(
        "chrome-bridge {} ({}): {}",
        report.command,
        report.host_name,
        if report.ok { "ok" } else { "needs attention" }
    );
    println!(
        "  wrapper: {} (exists: {})",
        report.wrapper_path, report.wrapper_exists
    );
    for b in &report.browsers {
        if b.installed || b.detected {
            println!(
                "  browser {:24} detected={} installed={} manifest={}",
                b.display_name, b.detected, b.installed, b.manifest_path
            );
        }
    }
    for check in &report.diagnostics {
        println!("  [{}] {}: {}", check.status, check.name, check.detail);
        if let Some(next) = &check.next_step {
            println!("         next: {next}");
        }
    }
    for warn in &report.warnings {
        println!("  warning: {warn}");
    }
}

#[cfg(windows)]
pub(super) mod windows_registry {
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteKeyW, RegSetValueExW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn write_hkcu_default(subkey: &str, manifest_path: &Path) -> Result<(), String> {
        let wide_subkey = to_wide(subkey);
        let wide_val = to_wide(&manifest_path.to_string_lossy());
        let mut hkey: HKEY = ptr::null_mut();
        // SAFETY: `wide_subkey` is NUL-terminated UTF-16 and `hkey` receives the opened key.
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide_subkey.as_ptr(),
                0,
                ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyExW failed with code {rc}"));
        }
        let byte_len = (wide_val.len() * 2) as u32;
        // SAFETY: `hkey` is open and `wide_val` is a NUL-terminated UTF-16 string of `byte_len` bytes.
        let set_rc = unsafe {
            RegSetValueExW(
                hkey,
                ptr::null(),
                0,
                REG_SZ,
                wide_val.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        // SAFETY: `hkey` was opened by `RegCreateKeyExW`.
        unsafe { RegCloseKey(hkey) };
        if set_rc != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW failed with code {set_rc}"));
        }
        Ok(())
    }

    pub fn delete_hkcu_key(subkey: &str) -> Result<(), String> {
        let wide_subkey = to_wide(subkey);
        // SAFETY: `wide_subkey` is NUL-terminated UTF-16.
        let rc = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide_subkey.as_ptr()) };
        if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("RegDeleteKeyW failed with code {rc}"))
        }
    }

    /// Deletes `subkey` only while its default value is `manifest_path`; a key of another install stays.
    pub fn delete_hkcu_key_naming(subkey: &str, manifest_path: &Path) -> Result<(), String> {
        use windows_sys::Win32::System::Registry::{RRF_RT_REG_SZ, RegGetValueW};
        let wide_subkey = to_wide(subkey);
        let mut value = vec![0u16; 32 * 1024];
        let mut bytes = (value.len() * 2) as u32;
        // SAFETY: `wide_subkey` is NUL-terminated and `value` holds the `bytes` it is said to hold.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide_subkey.as_ptr(),
                ptr::null(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                value.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if rc != ERROR_SUCCESS {
            return Err(format!("RegGetValueW failed with code {rc}"));
        }
        let len = value.iter().position(|c| *c == 0).unwrap_or(value.len());
        let named = String::from_utf16_lossy(&value[..len]);
        if named.eq_ignore_ascii_case(&manifest_path.to_string_lossy()) {
            delete_hkcu_key(subkey)
        } else {
            Ok(())
        }
    }
}
