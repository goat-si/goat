//! 3-OS Native Messaging host installer, uninstaller, status reporter, and doctor CLI:
//! `goat2-host chrome-bridge <install|uninstall|status|doctor>`.
//!
//! Guarantees:
//! - macOS: user-scope `~/Library/Application Support/.../NativeMessagingHosts/` across 11 Chromium
//!   browsers (`sudo` never required).
//! - Linux: user-scope `$XDG_CONFIG_HOME/.../NativeMessagingHosts/` across 11 Chromium browsers,
//!   plus Flatpak/Snap sandbox detection and guidance in `doctor`.
//! - Windows: stable wrapper copy at `%LOCALAPPDATA%\GOAT\chrome-bridge\goat2-chrome-native-host.exe`
//!   (a running copy is renamed first) + Win32 `HKCU` Registry registration across 10 browsers via
//!   `windows-sys` (`reg.exe` shell calls = 0).
//! - Never edits Chrome `Preferences` or `Local State` (respects extension removal tombstones).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::auth::{bridge_token_path, validate_extension_id};
use super::ipc::{unix_socket_path, verify_secure_run_dir};
use super::{NATIVE_HOST_FLAG, NATIVE_HOST_NAME, NATIVE_HOST_NAME_DEV};

mod cli;
mod targets;
pub use cli::run_cli;
pub use targets::{BrowserTarget, InstallEnv, TargetOs};

/// The ID the Chrome Web Store gave GOAT Browser Bridge.
pub const PUBLISHED_EXTENSION_ID: &str = "fodmohimalfkpfejpkcfcjmibgjncleo";
/// Its store page.
pub const CHROME_WEB_STORE_URL: &str =
    "https://chromewebstore.google.com/detail/goat-browser-bridge/fodmohimalfkpfejpkcfcjmibgjncleo";
/// Replaces [PUBLISHED_EXTENSION_ID] for a development build of the extension.
pub const DEV_EXTENSION_ID_ENV: &str = "GOAT2_CHROME_EXTENSION_ID";

/// The extension an install allows when nobody names one.
pub fn configured_extension_id() -> String {
    extension_id_or_published(std::env::var(DEV_EXTENSION_ID_ENV).ok().as_deref())
}

fn extension_id_or_published(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|id| validate_extension_id(id))
        .unwrap_or(PUBLISHED_EXTENSION_ID)
        .to_owned()
}

/// The store page of `extension_id`, None for an extension that is not in the store.
pub fn store_url_for(extension_id: &str) -> Option<&'static str> {
    (extension_id == PUBLISHED_EXTENSION_ID).then_some(CHROME_WEB_STORE_URL)
}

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
        for leftover in replaced_wrappers(&wrapper_path, &["old", "new"]) {
            if let Err(err) = std::fs::remove_file(&leftover) {
                warnings.push(format!("could not remove {}: {err}", leftover.display()));
            }
        }
        if let Some(parent) = wrapper_path.parent() {
            let sidecar = parent.join(super::shim::WRAPPER_DATA_DIR_SIDECAR);
            // It proves whose the programs are, so it stays while one of them does.
            let programs_left = wrapper_path.exists()
                || !replaced_wrappers(&wrapper_path, &["old", "new"]).is_empty();
            if sidecar.exists() && !programs_left {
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
            next_step: Some("Run `goat2-host chrome-bridge install`.".to_owned()),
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
            next_step: Some("Run `goat2-host chrome-bridge install`.".to_owned()),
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
                match replace_windows_wrapper(&env.host_binary, wrapper_path) {
                    Ok(()) => {}
                    Err(err) if wrapper_path.exists() => {
                        warnings.push(format!(
                            "kept the existing Windows wrapper at {} ({err})",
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

/// Puts `source` in place of a wrapper a browser may be running: Windows lets a running program be renamed, not
/// overwritten or deleted. The new copy is complete before the old one moves, and a failed swap moves it back.
fn replace_windows_wrapper(source: &Path, wrapper: &Path) -> std::io::Result<()> {
    // A number of its own per install, so that two at once never share a file.
    let install = uuid::Uuid::new_v4().as_u128();
    let beside = |kind: &str| {
        let mut name = wrapper.as_os_str().to_owned();
        name.push(format!(".{kind}-{install}"));
        PathBuf::from(name)
    };
    let (new, old) = (beside("new"), beside("old"));
    let swapped = std::fs::copy(source, &new).and_then(|_| {
        let replaces = wrapper.exists();
        if replaces {
            std::fs::rename(wrapper, &old)?;
        }
        std::fs::rename(&new, wrapper).inspect_err(|_| {
            if replaces {
                let _ = std::fs::rename(&old, wrapper);
            }
        })
    });
    if swapped.is_err() {
        // `old` may be the only wrapper left, so only the new copy goes.
        let _ = std::fs::remove_file(&new);
        return swapped;
    }
    for old in replaced_wrappers(wrapper, &["old"]) {
        // One that still runs stays until a later install.
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// The files [replace_windows_wrapper] left beside `wrapper`, named exactly `<wrapper>.<kind>-<digits>`.
pub(super) fn replaced_wrappers(wrapper: &Path, kinds: &[&str]) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (
        wrapper.parent(),
        wrapper.file_name().and_then(|n| n.to_str()),
    ) else {
        return Vec::new();
    };
    let leftover = |file: &str| {
        let Some((kind, stamp)) = file
            .strip_prefix(name)
            .and_then(|rest| rest.strip_prefix('.'))
            .and_then(|rest| rest.split_once('-'))
        else {
            return false;
        };
        kinds.contains(&kind) && !stamp.is_empty() && stamp.bytes().all(|b| b.is_ascii_digit())
    };
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(leftover))
        .map(|entry| entry.path())
        .collect()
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

pub(super) fn write_file_atomic(target: &Path, bytes: &[u8], unix_mode: u32) -> Result<(), String> {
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
