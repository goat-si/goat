//! Agent device targeting, executable shim, config file management, and session release.
//!
//! Port of GOAT 1 `AgentDeviceShim.ts`, `AgentDeviceTarget.ts`, `AgentSessionRelease.ts`, and
//! `agentDeviceQuickStart` from `mcp/toolkits/device/handlers.ts` (`916b5ccc1b2`).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;

use super::local_host::{AgentDaemonEndpoint, is_pid_alive, read_daemon_file};
use super::toolchain::{
    agent_device_state_dir, ensure_agent_device, is_agent_device_installed, resolve_node_executable,
};
use super::{DeviceError, DevicePlatform, DeviceSession, DeviceSummary, LOCAL_DEVICE_HOST_ID};

const SHIM_DIR_REL: &str = "device/bin";
const AGENT_CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AgentEndpointConfig {
    daemon_base_url: String,
    daemon_auth_token: String,
}

fn sha256_prefix_24(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
    }
    hex[..24].to_owned()
}

/// Deterministic per-host (and optional per-project) config path under `<dataDir>/device/hosts/`.
pub fn agent_device_config_path(data_dir: &Path, host_id: &str) -> PathBuf {
    agent_device_config_path_for(data_dir, host_id, None)
}

pub fn agent_device_config_path_for(
    data_dir: &Path,
    host_id: &str,
    project_id: Option<&str>,
) -> PathBuf {
    let key = match project_id {
        Some(pid) => format!("{host_id}\0{pid}"),
        None => host_id.to_owned(),
    };
    let hash = sha256_prefix_24(&key);
    data_dir
        .join("device")
        .join("hosts")
        .join(format!("{hash}.json"))
}

fn agent_config_meta_path(config_file: &Path) -> PathBuf {
    config_file.with_extension("meta.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentEndpointMeta {
    host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_id: Option<String>,
}

/// Deterministic session id: `t3-<sha256(threadId + "\0" + hostId + "\0" + deviceId)[..24]>`.
pub fn agent_device_session(thread_id: &str, host_id: &str, device_id: &str) -> String {
    let key = format!("{thread_id}\0{host_id}\0{device_id}");
    format!("t3-{}", sha256_prefix_24(&key))
}

/// Atomically write `{ daemonBaseUrl, daemonAuthToken }` with mode `0o600`.
pub async fn write_agent_device_config(
    file: &Path,
    daemon_base_url: &str,
    daemon_auth_token: &str,
) -> Result<(), DeviceError> {
    write_agent_device_config_for(
        file,
        daemon_base_url,
        daemon_auth_token,
        LOCAL_DEVICE_HOST_ID,
        None,
    )
    .await
}

/// Atomically write a scoped `0o600` config and its non-secret scope metadata sidecar.
pub async fn write_agent_device_config_for(
    file: &Path,
    daemon_base_url: &str,
    daemon_auth_token: &str,
    host_id: &str,
    project_id: Option<&str>,
) -> Result<(), DeviceError> {
    let parent = file.parent().ok_or_else(|| {
        DeviceError::operation_failed(
            "configure agent",
            "settings_failed",
            "Invalid agent device config path.",
            false,
        )
    })?;
    tokio::fs::create_dir_all(parent).await.map_err(|err| {
        DeviceError::operation_failed(
            "configure agent",
            "settings_failed",
            format!("Failed creating agent host config directory: {err}"),
            true,
        )
    })?;

    let content = serde_json::to_string(&AgentEndpointConfig {
        daemon_base_url: daemon_base_url.to_owned(),
        daemon_auth_token: daemon_auth_token.to_owned(),
    })
    .map_err(|err| {
        DeviceError::operation_failed(
            "configure agent",
            "invalid_payload",
            format!("Failed encoding agent config JSON: {err}"),
            false,
        )
    })?;

    if let Ok(existing) = tokio::fs::read_to_string(file).await
        && existing == content
    {
        ensure_mode_0600(file)?;
        let meta = serde_json::to_vec(&AgentEndpointMeta {
            host_id: host_id.to_owned(),
            project_id: project_id.map(str::to_owned),
        })
        .unwrap_or_default();
        let _ = tokio::fs::write(agent_config_meta_path(file), meta).await;
        return Ok(());
    }

    let tmp = parent.join(format!(".endpoint-{}.tmp", uuid::Uuid::new_v4().simple()));
    if let Err(err) = write_secret_temp_file(&tmp, content.as_bytes()) {
        let _ = std::fs::remove_file(&tmp);
        return Err(DeviceError::operation_failed(
            "configure agent",
            "settings_failed",
            format!("Failed writing agent device config: {err}"),
            true,
        ));
    }

    if let Err(err) = tokio::fs::rename(&tmp, file).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(DeviceError::operation_failed(
            "configure agent",
            "settings_failed",
            format!("Failed publishing agent device config: {err}"),
            true,
        ));
    }
    let meta = serde_json::to_vec(&AgentEndpointMeta {
        host_id: host_id.to_owned(),
        project_id: project_id.map(str::to_owned),
    })
    .unwrap_or_default();
    let _ = tokio::fs::write(agent_config_meta_path(file), meta).await;
    Ok(())
}

/// Remove every issued agent host config file under `<dataDir>/device/hosts/`.
pub async fn remove_all_agent_device_configs(data_dir: &Path) {
    let dir = data_dir.join("device").join("hosts");
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let _ = tokio::fs::remove_file(entry.path()).await;
    }
}

/// Remove issued config files whose scope is no longer authorized, preserving allowed projects.
pub async fn reconcile_agent_device_configs<F>(data_dir: &Path, is_allowed: F)
where
    F: Fn(Option<&str>) -> bool,
{
    let dir = data_dir.join("device").join("hosts");
    let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".json") || name.ends_with(".meta.json") {
            continue;
        }
        let meta_path = agent_config_meta_path(&path);
        let project_id = tokio::fs::read_to_string(&meta_path)
            .await
            .ok()
            .and_then(|raw| serde_json::from_str::<AgentEndpointMeta>(&raw).ok())
            .and_then(|m| m.project_id);
        if !is_allowed(project_id.as_deref()) {
            let _ = tokio::fs::remove_file(&path).await;
            let _ = tokio::fs::remove_file(&meta_path).await;
        }
    }
}

fn write_secret_temp_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn ensure_mode_0600(path: &Path) -> Result<(), DeviceError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|err| {
            DeviceError::operation_failed(
                "configure agent",
                "settings_failed",
                format!("Failed setting 0600 permissions on agent config: {err}"),
                false,
            )
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Publish `bytes` at `path` with `mode` (unix) by writing a temp file in the same directory,
/// syncing and closing it, then renaming it over `path`. The published inode is never truncated
/// or written in place, so an agent that runs the shim while `device.open` refreshes it gets the
/// old or the new file, never a half-written script and never ETXTBSY from this write. A file that
/// already holds `bytes` with `mode` is left alone, so repeated opens do not churn the inode.
fn publish_file_atomically(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write as _;
    if std::fs::read(path).is_ok_and(|existing| existing == bytes) && has_mode(path, mode) {
        return Ok(());
    }
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("path has no parent directory"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = parent.join(format!(".{name}-{}.tmp", uuid::Uuid::new_v4().simple()));
    let written = (|| {
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        }
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(unix)]
fn has_mode(path: &Path, mode: u32) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o7777 == mode)
}

#[cfg(not(unix))]
fn has_mode(_path: &Path, _mode: u32) -> bool {
    true
}

fn posix_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn shell_quote_if_needed(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b':' | b'-'))
    {
        value.to_owned()
    } else {
        posix_single_quote(value)
    }
}

/// Write `<dataDir>/device/bin/agent-device-launcher.mjs` and executable `agent-device` shim.
///
/// Matches v1 `AgentDeviceShim.ts`:
/// - Rejects non-help invocations missing `--config <val>` or `--session <val>`
/// - Strips `AGENT_DEVICE_DAEMON_BASE_URL`, `AGENT_DEVICE_DAEMON_AUTH_TOKEN`, `AGENT_DEVICE_CONFIG`
/// - Unlike v1 (the app's Electron binary as Node), runs on the real `node`, sets no
///   `ELECTRON_RUN_AS_NODE` and drops an inherited one, so Electron apps agent-device starts open.
pub async fn ensure_agent_device_shim(
    data_dir: &Path,
    node_path: &Path,
    entry_path: &Path,
) -> Result<PathBuf, DeviceError> {
    let shim_dir = data_dir.join(SHIM_DIR_REL);
    tokio::fs::create_dir_all(&shim_dir).await.map_err(|err| {
        DeviceError::operation_failed(
            "prepare agent shim",
            "command_failed",
            format!("Could not create agent-device shim directory: {err}"),
            true,
        )
    })?;

    let node_str = node_path.to_string_lossy().into_owned();
    let entry_str = entry_path.to_string_lossy().into_owned();
    let node_json = serde_json::to_string(&node_str).expect("valid string json");
    let entry_json = serde_json::to_string(&entry_str).expect("valid string json");
    let error_msg = serde_json::to_string(
        "Call device.open first and include its --config and --session flags.",
    )
    .expect("valid string json");

    let launcher_path = shim_dir.join("agent-device-launcher.mjs");
    let config_file_json = serde_json::to_string(
        &data_dir
            .join("device")
            .join("config.json")
            .to_string_lossy(),
    )
    .expect("valid path json");
    let launcher_script = format!(
        r#"import {{ spawn }} from "node:child_process";
import {{ existsSync, readFileSync }} from "node:fs";
const args = process.argv.slice(2);
const informational = args.length === 1 && ["help", "--help", "-h", "--version", "version"].includes(args[0]);
const flagValue = flag => {{ const index = args.indexOf(flag); return index >= 0 && !!args[index + 1] && !args[index + 1].startsWith("--") ? args[index + 1] : null; }};
const configArg = flagValue("--config");
const sessionArg = flagValue("--session");
if (!informational && !(configArg && sessionArg)) {{
  console.error({error_msg});
  process.exit(1);
}}
if (!informational && configArg) {{
  if (!existsSync(configArg)) {{
    console.error("Agent device access has been revoked for this project.");
    process.exit(1);
  }}
  if (existsSync({config_file_json})) {{
    try {{
      const cfg = JSON.parse(readFileSync({config_file_json}, "utf8"));
      const metaPath = configArg.replace(/\.json$/, ".meta.json");
      const meta = existsSync(metaPath) ? JSON.parse(readFileSync(metaPath, "utf8")) : null;
      const pid = meta && typeof meta.projectId === "string" ? meta.projectId : null;
      const overrides = cfg && typeof cfg.projectAgentAccess === "object" && cfg.projectAgentAccess ? cfg.projectAgentAccess : {{}};
      const allowed = Boolean(cfg && cfg.enableDeviceSupport) && (pid && Object.prototype.hasOwnProperty.call(overrides, pid) ? Boolean(overrides[pid]) : Boolean(cfg && cfg.enableAgentDeviceAccess));
      if (!allowed) {{
        console.error("Agent device access is turned off for this project.");
        process.exit(1);
      }}
    }} catch {{
      console.error("Agent device access could not be verified.");
      process.exit(1);
    }}
  }}
}}
const env = {{ ...process.env }};
for (const key of Object.keys(env)) if ((process.platform === "win32" ? key.toUpperCase() : key) === "ELECTRON_RUN_AS_NODE") delete env[key];
delete env.AGENT_DEVICE_DAEMON_BASE_URL;
delete env.AGENT_DEVICE_DAEMON_AUTH_TOKEN;
delete env.AGENT_DEVICE_CONFIG;
const child = spawn({node_json}, [{entry_json}, ...args], {{ stdio: "inherit", env }});
child.on("error", error => {{ console.error(error.message); process.exitCode = 1; }});
child.on("exit", code => {{ process.exitCode = code ?? 1; }});
"#
    );

    publish_file_atomically(&launcher_path, launcher_script.as_bytes(), 0o644).map_err(|err| {
        DeviceError::operation_failed(
            "prepare agent shim",
            "command_failed",
            format!("Could not write agent-device launcher: {err}"),
            true,
        )
    })?;

    #[cfg(windows)]
    {
        let shim_path = shim_dir.join("agent-device.cmd");
        let launcher_str = launcher_path.to_string_lossy();
        let script = format!(
            "@echo off\r\nsetlocal EnableExtensions DisableDelayedExpansion\r\n\"{node_str}\" \"{launcher_str}\" %*\r\n"
        );
        publish_file_atomically(&shim_path, script.as_bytes(), 0o644).map_err(|err| {
            DeviceError::operation_failed(
                "prepare agent shim",
                "command_failed",
                format!("Could not write agent-device.cmd shim: {err}"),
                true,
            )
        })?;
        Ok(shim_path)
    }

    #[cfg(not(windows))]
    {
        let shim_path = shim_dir.join("agent-device");
        let launcher_str = launcher_path.to_string_lossy();
        let command = format!(
            "{} {}",
            posix_single_quote(&node_str),
            posix_single_quote(&launcher_str)
        );
        let script = format!("#!/bin/sh\nexec {command} \"$@\"\n");
        publish_file_atomically(&shim_path, script.as_bytes(), 0o755).map_err(|err| {
            DeviceError::operation_failed(
                "prepare agent shim",
                "command_failed",
                format!("Could not write agent-device shim: {err}"),
                true,
            )
        })?;
        Ok(shim_path)
    }
}

/// Build the target flags handed to agents (`--platform ... --udid/--serial ... --config ... --session ...`).
pub fn agent_device_target_args(
    device_id: &str,
    platform: DevicePlatform,
    config_path: &Path,
    session: &str,
) -> Vec<String> {
    let mut args = match platform {
        DevicePlatform::Ios => vec![
            "--platform".to_owned(),
            "ios".to_owned(),
            "--udid".to_owned(),
            device_id.to_owned(),
        ],
        DevicePlatform::Android => vec![
            "--platform".to_owned(),
            "android".to_owned(),
            "--serial".to_owned(),
            device_id.to_owned(),
        ],
    };
    args.push("--config".to_owned());
    args.push(config_path.to_string_lossy().into_owned());
    args.push("--session".to_owned());
    args.push(session.to_owned());
    args
}

/// One-line next step for a physical iOS Phone Use error code, appended to agent-facing
/// errors so an agent recovers (or stops and asks) instead of retrying blindly.
pub fn physical_ios_recovery_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "sensor_conflict_9022" => {
            "Another live view holds the iPhone's media sensor (CoreDevice 9022): call stop-all-streams for this device, then retry once."
        }
        "device_locked" => {
            "The iPhone is locked: ask the person to unlock it, call wait-auth, then observe again before acting."
        }
        "stale_screen" => {
            "The screen changed since your observation: call observe again and act on the new observation id."
        }
        "control_disabled" => {
            "Control is off for this iPhone (read-only): stop device actions and ask the person to allow control in the Device panel."
        }
        "device_paused" => {
            "The person paused this device: stop device actions and wait until they resume it from the Device panel."
        }
        _ => return None,
    })
}

/// Format agent quick-start instructions matching v1 `mcp/toolkits/device/handlers.ts:34-66`.
pub fn agent_device_quick_start(
    device: &DeviceSummary,
    target_args: &[String],
    command: &str,
) -> String {
    let executable = shell_quote_if_needed(command);
    let target = target_args
        .iter()
        .map(|arg| shell_quote_if_needed(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let platform_notes = match (device.platform, device.physical) {
        (DevicePlatform::Ios, false) => {
            "iOS Simulator: First use builds an XCTest runner and can take a couple of minutes; later commands are fast."
        }
        (DevicePlatform::Ios, true) => {
            "Physical iOS/iPadOS: Driven over GOAT's CoreDevice Phone Use bridge (no XCTest runner needed). Prefer observe with axIncludeFrames for visual highlight bounding-box recovery and ax_press for unlabeled or capture-protected accessibility controls. Errors carry a hint: sensor_conflict_9022 -> stop-all-streams then retry once; device_locked -> ask the person to unlock, then wait-auth; stale_screen -> observe again; control_disabled or device_paused -> stop and ask the person (only they can re-enable)."
        }
        (DevicePlatform::Android, physical) => {
            if physical {
                "Physical Android (USB or Wi-Fi ADB): The Android snapshot helper installs itself on first use."
            } else {
                "Android emulator: The Android snapshot helper installs itself on first use."
            }
        }
    };
    [
        format!(
            "The user is watching {} ({}) in the Device panel.",
            device.name, device.version
        ),
        format!(
            "Drive it with {executable}. Use this exact executable path; login shells may reset PATH. Always pass {target}."
        ),
        "Typical loop:".to_owned(),
        format!("  {executable} open <bundle-or-package-id> {target}     # or: open <app> <deep-link-url>"),
        format!("  {executable} snapshot -i {target}                     # accessibility tree with @eN refs"),
        format!("  {executable} click @e3 {target}"),
        if device.platform == DevicePlatform::Android && device.physical {
            format!("  {executable} fill @e5 \"text\" --test-ime {target}  # --test-ime for Korean/CJK/Unicode on physical Android")
        } else {
            format!("  {executable} fill @e5 \"text\" {target}")
        },
        format!("  {executable} screenshot /tmp/shot.png {target}        # or call goat_device_screenshot"),
        format!("  {executable} orientation <portrait|portrait-upside-down|landscape-left|landscape-right> {target}  # rotate screen (renamed from rotate; use 'gesture rotate' for two-finger rotation)"),
        format!("  {executable} install <app> <path-to-.app-or-.apk> {target}"),
        format!(
            "Prefer snapshot refs over coordinates. Run {executable} help for workflow guides and {executable} <command> --help for flags."
        ),
        "Prefer agent-device for driving this device. simctl, adb, and xcrun remain available for anything it does not cover."
            .to_owned(),
        "For remote hosts, arrange builds, app installation, and any Metro reverse forwarding yourself. GOAT provides discovery, streaming, and control only."
            .to_owned(),
        "Keep the returned --config and --session flags on every command. Other hosts can be used concurrently; opening one does not switch these commands."
            .to_owned(),
        "Tier 1 (Default — Hands-Free Execution): Assume the user cannot touch their keyboard, mouse, phone, or iPad. Never punt taps, gestures, typing, navigation, or verification to the user; exhaust permitted tools to execute and visually verify end-to-end. Sensitive-app blocking is opt-in (off by default once agent control is enabled; if the operator enables sensitive-app blocking in settings, blocked banking/wallet/password bundles fail closed with blocked_bundle).".to_owned(),
        "Tier 2 (Approval-Gated Actions): For payments, external sends/posts, or irreversible deletes, ask only for a lightweight Yes/No approval using decision.request; once approved, execute every tap and step yourself.".to_owned(),
        "Tier 3 (Hard OS/Platform Human Boundaries ONLY): Pause with a minimal one-step prompt only for Face ID, Touch ID, device passcode, or CAPTCHA; never bypass these boundaries, and resume automatically once cleared.".to_owned(),
        if device.platform == DevicePlatform::Android {
            if device.physical {
                "Use agent-device snapshot -i for the UIAutomator accessibility tree; if needed, use adb -s <serial> shell uiautomator dump /dev/tty as a structured fallback. Inspect device detail and foreground app with dumpsys window. For Korean, CJK, Unicode, or emoji on physical Android, adb shell input text is ASCII-only and breaks text: pass --test-ime with agent-device fill @eN \"...\" --test-ime or agent-device type \"...\" --test-ime and verify the committed text via snapshot -i or screenshot readback; for ADB fallback use clipboard paste, ADBKeyBoard broadcast, or a base64 IME. Pairing uses a separate ephemeral port: connect using the IP:CONNECT_PORT on the main Wireless debugging screen, never the pairing port. Never run adb kill-server or adb reboot; never shut down physical devices or user-launched emulators. Keep --config and --session consistent per thread/device and let GOAT idle lease and session cleanup release resources.".to_owned()
            } else {
                "Use agent-device snapshot -i for the UIAutomator accessibility tree; if needed, use adb -s <serial> shell uiautomator dump /dev/tty as a structured fallback. Inspect device detail and foreground app with dumpsys window. For Korean, CJK, Unicode, or emoji, adb shell input text is ASCII-only and breaks text: prefer agent-device fill @eN or agent-device type (and verify committed text via snapshot -i or screenshot readback); for ADB fallback use clipboard paste, ADBKeyBoard broadcast, or a base64 IME. Pairing uses a separate ephemeral port: connect using the IP:CONNECT_PORT on the main Wireless debugging screen, never the pairing port. Never run adb kill-server or adb reboot; never shut down physical devices or user-launched emulators. Keep --config and --session consistent per thread/device and let GOAT idle lease and session cleanup release resources.".to_owned()
            }
        } else if device.physical {
            "For Korean, CJK, Unicode, or emoji on physical iOS, Phone Use defaults to PasteboardCmdV so non-Latin keyboards never mangle typed text; use ax_press for unlabeled or capture-protected buttons (or observe with axIncludeFrames to recover highlight bounds) and verify the committed state via snapshot -i or screenshot readback before continuing; if an IME composition candidate bar is active, confirm/commit before tapping Submit.".to_owned()
        } else {
            "For Korean, CJK, Unicode, or emoji on iOS, use agent-device fill @eN or agent-device type and verify the committed text via snapshot -i or screenshot readback before continuing; if an IME composition candidate bar is active, confirm/commit before tapping Submit.".to_owned()
        },
        platform_notes.to_owned(),
    ]
    .into_iter()
    .filter(|line| !line.is_empty())
    .collect::<Vec<_>>()
    .join("\n")
}

/// One agent-device session GOAT named for a thread's device.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentSessionTarget {
    pub thread_id: String,
    pub host_id: String,
    pub device_id: String,
}

impl AgentSessionTarget {
    pub fn new(
        thread_id: impl Into<String>,
        host_id: impl Into<String>,
        device_id: impl Into<String>,
    ) -> Self {
        Self {
            thread_id: thread_id.into(),
            host_id: host_id.into(),
            device_id: device_id.into(),
        }
    }
}

/// Result of attempting to close one `agent-device` session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCloseResult {
    Closed,
    Absent,
    Pending,
}

/// Classification of `agent-device close --json` process output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCloseOutcome {
    Closed,
    Absent,
    Unreachable,
    Failed,
}

#[derive(Deserialize)]
struct AgentCloseJson {
    #[serde(default)]
    success: Option<bool>,
    #[serde(default)]
    error: Option<AgentCloseJsonError>,
}

#[derive(Deserialize)]
struct AgentCloseJsonError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// Classify `agent-device close --json` stdout + exit code matching v1 `AgentSessionRelease.ts`.
pub fn classify_agent_close(code: Option<i32>, stdout: &str) -> AgentCloseOutcome {
    let Ok(parsed) = serde_json::from_str::<AgentCloseJson>(stdout) else {
        return AgentCloseOutcome::Failed;
    };
    if parsed.success == Some(true) && code == Some(0) {
        return AgentCloseOutcome::Closed;
    }
    if let Some(err) = parsed.error {
        if err.code.as_deref() == Some("SESSION_NOT_FOUND") {
            return AgentCloseOutcome::Absent;
        }
        if err
            .message
            .as_deref()
            .is_some_and(|m| m.to_ascii_lowercase().contains("daemon is unavailable"))
        {
            return AgentCloseOutcome::Unreachable;
        }
    }
    AgentCloseOutcome::Failed
}

struct PendingDrop {
    target: AgentSessionTarget,
    drop_gen: u64,
}

#[derive(Default)]
struct ReleaserState {
    drops: u64,
    pending: HashMap<AgentSessionTarget, PendingDrop>,
    admissions: HashMap<AgentSessionTarget, Arc<AsyncMutex<()>>>,
    target_configs: HashMap<AgentSessionTarget, PathBuf>,
}

/// Tracks dropped device sessions and serializes open/close per `(threadId, hostId, deviceId)`.
///
/// Port of GOAT 1 `makePendingAgentCloses` (`AgentSessionRelease.ts:57-117`).
#[derive(Clone, Default)]
pub struct AgentSessionReleaser {
    state: Arc<StdMutex<ReleaserState>>,
}

impl AgentSessionReleaser {
    pub fn new() -> Self {
        Self::default()
    }

    fn admission_lock(&self, target: &AgentSessionTarget) -> Arc<AsyncMutex<()>> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard
            .admissions
            .entry(target.clone())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// Run `fut` exclusively for `target` so closing never overlaps reopening the same session.
    pub async fn exclusive<F, Fut, T>(&self, target: &AgentSessionTarget, fut: F) -> T
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = T>,
    {
        let lock = self.admission_lock(target);
        let _permit = lock.lock().await;
        fut().await
    }

    /// Record any sessions present in `previous` that are absent from `next`.
    pub fn track(&self, previous: &[DeviceSession], next: &[DeviceSession]) {
        let kept: HashSet<AgentSessionTarget> = next
            .iter()
            .map(|s| AgentSessionTarget::new(&s.thread_id, &s.host_id, &s.device_id))
            .collect();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for session in previous {
            let target =
                AgentSessionTarget::new(&session.thread_id, &session.host_id, &session.device_id);
            if !kept.contains(&target) {
                guard.drops += 1;
                let drop_gen = guard.drops;
                guard
                    .pending
                    .insert(target.clone(), PendingDrop { target, drop_gen });
            }
        }
    }

    /// Remember the exact config path issued for `target` so release closes against it.
    pub fn record_target_config(&self, target: &AgentSessionTarget, config_path: PathBuf) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        guard.target_configs.insert(target.clone(), config_path);
    }

    /// Return the config path previously issued for `target`, if any.
    pub fn target_config(&self, target: &AgentSessionTarget) -> Option<PathBuf> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .target_configs
            .get(target)
            .cloned()
    }

    /// Whether any dropped device session is still waiting for its `agent-device close` to finish.
    pub fn has_pending(&self) -> bool {
        !self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pending
            .is_empty()
    }

    pub fn has_pending_for(&self, device_id: &str) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .keys()
            .any(|target| target.device_id == device_id)
    }

    fn retire(&self, target: &AgentSessionTarget, drop_gen: u64) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if guard
            .pending
            .get(target)
            .is_some_and(|entry| entry.drop_gen == drop_gen)
        {
            guard.pending.remove(target);
            guard.target_configs.remove(target);
        }
    }

    /// Number of sessions currently queued for retry/close.
    pub fn pending_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .pending
            .len()
    }

    /// Flush all pending closes for `thread_id`; failures stay queued for the next close/release.
    pub async fn flush<GetOpen, GetOpenFut, CloseFn, CloseFut>(
        &self,
        thread_id: &str,
        get_open: GetOpen,
        close_fn: CloseFn,
    ) -> Result<(), DeviceError>
    where
        GetOpen: Fn() -> GetOpenFut,
        GetOpenFut: Future<Output = Vec<DeviceSession>>,
        CloseFn: Fn(AgentSessionTarget) -> CloseFut,
        CloseFut: Future<Output = Result<AgentCloseResult, DeviceError>>,
    {
        let entries: Vec<(AgentSessionTarget, u64)> = {
            let guard = self
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            guard
                .pending
                .values()
                .filter(|entry| entry.target.thread_id == thread_id)
                .map(|entry| (entry.target.clone(), entry.drop_gen))
                .collect()
        };

        let mut first_error: Option<DeviceError> = None;
        for (target, drop_gen) in entries {
            let lock = self.admission_lock(&target);
            let _permit = lock.lock().await;
            let open = get_open().await;
            let reopened = open.iter().any(|s| {
                s.thread_id == target.thread_id
                    && s.host_id == target.host_id
                    && s.device_id == target.device_id
            });
            if reopened {
                self.retire(&target, drop_gen);
                continue;
            }
            match close_fn(target.clone()).await {
                Ok(AgentCloseResult::Closed | AgentCloseResult::Absent) => {
                    self.retire(&target, drop_gen);
                }
                Ok(AgentCloseResult::Pending) => {}
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

pub(crate) struct CloseConfigFile {
    path: PathBuf,
    delete_on_drop: bool,
}

impl CloseConfigFile {
    fn existing(path: PathBuf) -> Self {
        Self {
            path,
            delete_on_drop: false,
        }
    }

    fn temp(path: PathBuf) -> Self {
        Self {
            path,
            delete_on_drop: true,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CloseConfigFile {
    fn drop(&mut self) {
        if self.delete_on_drop {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) enum CloseConfigResolution {
    File(CloseConfigFile),
    DaemonDead,
    Missing,
}

fn close_cmd_err(msg: impl Into<String>) -> DeviceError {
    DeviceError::operation_failed("close agent session", "command_failed", msg, true)
}

async fn write_temp_close_config(
    hosts_dir: &Path,
    daemon_base_url: String,
    daemon_auth_token: String,
) -> Result<CloseConfigResolution, DeviceError> {
    tokio::fs::create_dir_all(hosts_dir).await.map_err(|err| {
        close_cmd_err(format!(
            "Failed creating agent host config directory: {err}"
        ))
    })?;
    let content = serde_json::to_vec(&AgentEndpointConfig {
        daemon_base_url,
        daemon_auth_token,
    })
    .map_err(|err| {
        DeviceError::operation_failed(
            "close agent session",
            "invalid_payload",
            format!("Failed encoding temporary agent close config: {err}"),
            false,
        )
    })?;
    let tmp = hosts_dir.join(format!(".close-{}.tmp", uuid::Uuid::new_v4().simple()));
    if let Err(err) = write_secret_temp_file(&tmp, &content) {
        let _ = std::fs::remove_file(&tmp);
        return Err(close_cmd_err(format!(
            "Failed writing temporary agent close config: {err}"
        )));
    }
    Ok(CloseConfigResolution::File(CloseConfigFile::temp(tmp)))
}

/// Resolve the `agent-device` endpoint config to use when closing a session on `host_id`.
///
/// For `LOCAL_DEVICE_HOST_ID`, prefers host-owned daemon authority (`host_authority` or
/// `daemon.json`) independently of project grants so concurrent project revocation can never break
/// local session cleanup. Falls back to issued/legacy/scanned host configs when no local daemon
/// record exists.
pub(crate) async fn resolve_agent_close_config(
    data_dir: &Path,
    host_id: &str,
    host_authority: Option<&AgentDaemonEndpoint>,
    issued_config: Option<&Path>,
) -> Result<CloseConfigResolution, DeviceError> {
    let hosts_dir = data_dir.join("device").join("hosts");
    if host_id == LOCAL_DEVICE_HOST_ID {
        if let Some(ep) = host_authority {
            if ep.pid.is_some_and(|pid| !is_pid_alive(pid)) {
                return Ok(CloseConfigResolution::DaemonDead);
            }
            return write_temp_close_config(&hosts_dir, ep.base_url.clone(), ep.token.clone())
                .await;
        }
        let daemon_file = agent_device_state_dir(data_dir).join("daemon.json");
        if let Some(daemon) = read_daemon_file(&daemon_file).await {
            if daemon.pid.is_some_and(|pid| !is_pid_alive(pid)) {
                return Ok(CloseConfigResolution::DaemonDead);
            }
            return write_temp_close_config(
                &hosts_dir,
                format!("http://127.0.0.1:{}", daemon.http_port),
                daemon.token,
            )
            .await;
        }
    }

    if let Some(path) = issued_config
        && path.is_file()
    {
        return Ok(CloseConfigResolution::File(CloseConfigFile::existing(
            path.to_path_buf(),
        )));
    }

    let shared = agent_device_config_path(data_dir, host_id);
    if shared.is_file() {
        return Ok(CloseConfigResolution::File(CloseConfigFile::existing(
            shared,
        )));
    }

    if let Ok(mut entries) = tokio::fs::read_dir(&hosts_dir).await {
        let mut candidates = Vec::new();
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.ends_with(".json") && !name.ends_with(".meta.json") && path.is_file() {
                candidates.push(path);
            }
        }
        candidates.sort();
        for path in candidates {
            let meta_path = agent_config_meta_path(&path);
            let matches_host = tokio::fs::read_to_string(&meta_path)
                .await
                .ok()
                .and_then(|raw| serde_json::from_str::<AgentEndpointMeta>(&raw).ok())
                .is_some_and(|meta| meta.host_id == host_id);
            if matches_host {
                return Ok(CloseConfigResolution::File(CloseConfigFile::existing(path)));
            }
        }
    }

    Ok(CloseConfigResolution::Missing)
}

/// Close one `agent-device` session through the pinned CLI (matching v1 `makeAgentSessionClose`).
pub async fn close_agent_session_via_cli(
    data_dir: &Path,
    target: &AgentSessionTarget,
    host_authority: Option<&AgentDaemonEndpoint>,
    issued_config: Option<&Path>,
) -> Result<AgentCloseResult, DeviceError> {
    if !is_agent_device_installed(data_dir) {
        return Ok(AgentCloseResult::Pending);
    }
    let config_file =
        match resolve_agent_close_config(data_dir, &target.host_id, host_authority, issued_config)
            .await?
        {
            CloseConfigResolution::File(file) => file,
            CloseConfigResolution::DaemonDead => return Ok(AgentCloseResult::Absent),
            CloseConfigResolution::Missing => return Ok(AgentCloseResult::Pending),
        };
    let tool = ensure_agent_device(data_dir).await?;
    let Some(node_path) = resolve_node_executable() else {
        return Ok(AgentCloseResult::Pending);
    };
    run_close_agent_session_with_config(data_dir, target, config_file, &node_path, &tool.entry_path)
        .await
}

pub(crate) async fn run_close_agent_session_with_config(
    data_dir: &Path,
    target: &AgentSessionTarget,
    config_file: CloseConfigFile,
    node_path: &Path,
    entry_path: &Path,
) -> Result<AgentCloseResult, DeviceError> {
    let session = agent_device_session(&target.thread_id, &target.host_id, &target.device_id);
    let mut cmd = Command::new(node_path);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    cmd.arg(entry_path)
        .args(["close", "--config"])
        .arg(config_file.path())
        .args(["--session", &session, "--json"])
        .env("AGENT_DEVICE_NO_UPDATE_NOTIFIER", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);

    let output = tokio::time::timeout(
        AGENT_CLOSE_TIMEOUT,
        goat2_engine_api::spawn_guard::tokio_output(&mut cmd),
    )
    .await
    .map_err(|_| close_cmd_err("agent-device close timed out."))?
    .map_err(|err| close_cmd_err(format!("Failed running agent-device close: {err}")))?;
    drop(config_file);

    let stdout = String::from_utf8_lossy(&output.stdout);
    match classify_agent_close(output.status.code(), &stdout) {
        AgentCloseOutcome::Closed => Ok(AgentCloseResult::Closed),
        AgentCloseOutcome::Absent => Ok(AgentCloseResult::Absent),
        AgentCloseOutcome::Unreachable if target.host_id == LOCAL_DEVICE_HOST_ID => {
            let daemon_file = agent_device_state_dir(data_dir).join("daemon.json");
            if let Some(daemon) = read_daemon_file(&daemon_file).await
                && let Some(pid) = daemon.pid
                && !is_pid_alive(pid)
            {
                return Ok(AgentCloseResult::Absent);
            }
            Err(close_cmd_err(format!(
                "agent-device close unreachable (exit {:?}): {}",
                output.status.code(),
                stdout.chars().take(400).collect::<String>()
            )))
        }
        AgentCloseOutcome::Unreachable | AgentCloseOutcome::Failed => Err(close_cmd_err(format!(
            "agent-device close exited {:?}: {}",
            output.status.code(),
            stdout.chars().take(400).collect::<String>()
        ))),
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
