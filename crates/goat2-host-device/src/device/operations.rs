//! Device hub HTTP operations (`list_devices`, `boot_device`, `attach_device`, `shutdown_device`,
//! `erase_device`, `screenshot`) and PNG extraction/header parsing.
//!
//! Port of GOAT 1 `DeviceHubOperations.ts` and `packages/shared/src/png.ts` (`916b5ccc1b2`).
//! Re-exports `read_detail` and `run_action` from `actions.rs`.
use std::future::Future;
use std::sync::OnceLock;
use std::time::Duration;

use goat2_engine_api::vault_fence::HostFolder;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

pub use super::actions::{read_detail, run_action};

use super::actions::{ACTION_TIMEOUT, run_direct_command};
use super::{DeviceError, DevicePlatform, DeviceScreenshot, DeviceSummary};

mod ids;
pub(crate) use ids::bound_diagnostics;
use ids::{error_head, vendor_prefix};
pub use ids::{
    extract_png, is_android_emulator_serial, png_dimensions, validate_simulator_uuid, validate_udid,
};
const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);
const HUB_JSON_TIMEOUT: Duration = Duration::from_secs(15);
const ANDROID_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(45);
const LIST_TIMEOUT: Duration = Duration::from_secs(40);
const ERASE_TIMEOUT: Duration = Duration::from_secs(60);
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const AVDMANAGER_LIST_FAILED: &str = "[android-utils] Failed to run `avdmanager list avd`";

fn simulator_list_failed_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\[apple-utils\] (?:Failed to (?:run `xcrun simctl list devices|parse JSON output:|list devices:)|`xcrun simctl list devices --json` did not respond within )",
        )
        .ok()
    })
    .as_ref()
}

fn core_sim_plist_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"/CoreSimulator/Devices/[^/]+/device\.plist:$").ok())
        .as_ref()
}

fn enoent_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?:^Error:\s*ENOENT:|\bcode:\s*['"]ENOENT['"])"#).ok())
        .as_ref()
}

fn disk_space_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)insufficient.*(?:disk|space)|not enough.*(?:disk|space)|no space left")
            .ok()
    })
    .as_ref()
}

fn timeout_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)timed? out|timeout").ok())
        .as_ref()
}

#[derive(Debug, Deserialize)]
struct HubDevice {
    id: String,
    name: String,
    version: String,
    platform: DevicePlatform,
    booted: bool,
    physical: bool,
}
#[derive(Debug, Deserialize)]
struct HubErrorEntry {
    message: String,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct HubDeviceList {
    #[serde(default)]
    simulators: Vec<HubDevice>,
    #[serde(default)]
    emulators: Vec<HubDevice>,
    #[serde(default)]
    errors: Vec<HubErrorEntry>,
}

#[derive(Debug, Deserialize)]
struct HubActionResult {
    ok: bool,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    serial: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    errors: Vec<HubErrorEntry>,
}

/// Output of `list_devices`, preserving incomplete-platform diagnostics.
#[derive(Debug, Clone)]
pub struct ListedDevices {
    pub devices: Vec<DeviceSummary>,
    pub detail: Option<String>,
    pub android_discovery_incomplete: bool,
    pub incomplete_platforms: Vec<DevicePlatform>,
}

/// Query `GET {origin}/api/devices` and classify warnings/incomplete platforms.
pub async fn list_devices(
    http: &reqwest::Client,
    origin: &str,
    host_id: &str,
    ios_available: bool,
    android_available: bool,
) -> Result<ListedDevices, DeviceError> {
    list_devices_with_avds(
        http,
        origin,
        host_id,
        ios_available,
        android_available,
        android_available && super::toolchain::android_avds_available(),
        &super::android_tools::SystemAndroidTools,
    )
    .await
}

pub async fn list_devices_with_avds(
    http: &reqwest::Client,
    origin: &str,
    host_id: &str,
    ios_available: bool,
    android_available: bool,
    avds_available: bool,
    android: &dyn super::android_tools::AndroidTools,
) -> Result<ListedDevices, DeviceError> {
    let url = format!("{origin}/api/devices");
    let response = match tokio::time::timeout(LIST_TIMEOUT, http.get(&url).send()).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(err)) => {
            return Err(DeviceError::operation_failed(
                "list",
                "request_failed",
                format!("Device list failed: {err}"),
                true,
            ));
        }
        Err(_) => {
            let mut incomplete = Vec::new();
            if ios_available {
                incomplete.push(DevicePlatform::Ios);
            }
            if android_available {
                incomplete.push(DevicePlatform::Android);
            }
            return Ok(ListedDevices {
                devices: Vec::new(),
                detail: Some(format!(
                    "The device hub did not answer within {} seconds.",
                    LIST_TIMEOUT.as_secs()
                )),
                android_discovery_incomplete: false,
                incomplete_platforms: incomplete,
            });
        }
    };
    if !response.status().is_success() {
        return Err(DeviceError::operation_failed(
            "list",
            "request_failed",
            format!(
                "Device hub returned HTTP {} while listing devices.",
                response.status()
            ),
            true,
        ));
    }
    let hub_list: HubDeviceList = response.json().await.map_err(|err| {
        DeviceError::operation_failed(
            "list",
            "request_failed",
            format!("Could not decode device list from hub: {err}"),
            true,
        )
    })?;

    let mut devices: Vec<DeviceSummary> = hub_list
        .simulators
        .iter()
        .chain(hub_list.emulators.iter())
        .map(|d| DeviceSummary {
            host_id: host_id.to_owned(),
            id: d.id.clone(),
            platform: d.platform,
            name: d.name.clone(),
            version: d.version.clone(),
            booted: d.booted,
            physical: d.physical,
            transport: None,
            paused: None,
            allow_control: None,
            locked: None,
            wait_auth: None,
        })
        .collect();

    let mut details = Vec::new();
    for entry in &hub_list.errors {
        if !avds_available && entry.message.starts_with(AVDMANAGER_LIST_FAILED) {
            continue;
        }
        if !android_available
            && (entry.message.starts_with("[android-utils] ")
                || entry.message.starts_with(AVDMANAGER_LIST_FAILED))
        {
            continue;
        }
        if entry
            .message
            .starts_with("[apple-utils] Failed to read CoreSimulator plist at ")
            && core_sim_plist_re().is_some_and(|re| re.is_match(&entry.message))
            && enoent_re().is_some_and(|re| re.is_match(entry.error.as_deref().unwrap_or("")))
        {
            continue;
        }
        let head = error_head(entry.error.as_deref().unwrap_or(""));
        let msg = if head.is_empty() {
            entry.message.clone()
        } else {
            format!("{} {head}", entry.message)
        };
        details.push(bound_diagnostics(&msg));
    }

    let discovery = super::android_env::discover_android_sdk();
    let mut android_discovery_incomplete = false;
    // An adb server setting GOAT cannot follow is a refusal on every list, never a quiet fall back to 5037.
    if android_available && let Err(message) = super::android_env::adb_server_addr() {
        android_discovery_incomplete = true;
        details.push(message);
    }
    append_missing_android_tool_details(
        &hub_list.errors,
        android_available,
        avds_available,
        &discovery,
        &mut details,
    );
    // Read once per listing: the hub leaves out phones adb cannot use yet without saying why.
    let mut android_unlisted = false;
    if android_available {
        let hub_failed = needs_own_adb_listing(&hub_list.errors);
        match android.adb_devices().await {
            Some(entries) => {
                details.extend(super::android_adb::adb_state_notes(&entries));
                details.extend(super::android_adb::unstreamable_notes(&entries, |serial| {
                    hub_list.emulators.iter().any(|d| d.id == serial)
                }));
                if hub_failed {
                    let (found, notes) = android.describe(host_id, entries).await;
                    for device in found {
                        // A running emulator replaces its AVD's stopped entry, so it is opened by its serial.
                        if !device.physical {
                            devices.retain(|d| {
                                d.platform != DevicePlatform::Android
                                    || d.physical
                                    || d.booted
                                    || d.name != device.name
                            });
                        }
                        if !devices.iter().any(|d| d.id == device.id) {
                            devices.push(device);
                        }
                    }
                    details.extend(notes);
                }
            }
            None if hub_failed => {
                android_unlisted = true;
                android_discovery_incomplete = true;
                details.push("Could not list Android devices (adb devices -l).".into());
                if discovery.sdk.is_none() {
                    let msg = discovery.missing_tool_message(super::android_env::AndroidTool::Adb);
                    if !details.contains(&msg) {
                        details.push(msg);
                    }
                } else if let Some(problem) = super::android_adb::adb_server_problem().await
                    && !details.contains(&problem)
                {
                    details.push(problem);
                }
            }
            // The hub's own list is good; only the reasons for missing phones are not known.
            None => details.push(
                "Could not check for unauthorized or offline Android phones (adb devices -l)."
                    .into(),
            ),
        }
    }
    if avds_available {
        match android.list_avds().await {
            Ok(names) => {
                for name in names {
                    if !devices
                        .iter()
                        .any(|d| d.platform == DevicePlatform::Android && d.name == name)
                    {
                        devices.push(DeviceSummary {
                            host_id: host_id.into(),
                            id: name.clone(),
                            name,
                            platform: DevicePlatform::Android,
                            version: "Android".into(),
                            booted: false,
                            physical: false,
                            transport: None,
                            paused: None,
                            allow_control: None,
                            locked: None,
                            wait_auth: None,
                        });
                    }
                }
            }
            Err((code, error)) => {
                android_discovery_incomplete = true;
                details.push(bound_diagnostics(&format!(
                    "Could not list Android virtual devices (exit {code:?}): {error}"
                )));
                if discovery
                    .sdk
                    .as_ref()
                    .and_then(|s| s.emulator.as_ref())
                    .is_none()
                {
                    let msg =
                        discovery.missing_tool_message(super::android_env::AndroidTool::Emulator);
                    if !details.contains(&msg) {
                        details.push(msg);
                    }
                }
            }
        }
    }
    let simulators_unlisted = hub_list.simulators.is_empty()
        && hub_list
            .errors
            .iter()
            .any(|e| simulator_list_failed_re().is_some_and(|re| re.is_match(&e.message)));
    let incomplete_platforms = [
        (simulators_unlisted, DevicePlatform::Ios),
        (android_unlisted, DevicePlatform::Android),
    ]
    .into_iter()
    .filter_map(|(unlisted, platform)| unlisted.then_some(platform))
    .collect();
    Ok(ListedDevices {
        devices,
        detail: (!details.is_empty()).then(|| details.join("\n")),
        android_discovery_incomplete,
        incomplete_platforms,
    })
}

/// Whether GOAT lists adb itself after the hub's list: expo-device-hub drops its whole Android list when any step
/// of it fails (`avdmanager`, `adb devices -l`, a device's `getprop` or AVD name, an AVD's config), so a
/// running emulator would be missing or listed stopped and could not be attached by its serial (#6553).
fn needs_own_adb_listing(errors: &[HubErrorEntry]) -> bool {
    errors
        .iter()
        .any(|e| e.message.starts_with("[android-utils] "))
}

/// Appends actionable missing-tool diagnostics to host status details when Android discovery
/// failed because a required tool was not found (#6582).
fn append_missing_android_tool_details(
    hub_errors: &[HubErrorEntry],
    android_available: bool,
    avds_available: bool,
    discovery: &super::android_env::AndroidSdkDiscovery,
    details: &mut Vec<String>,
) {
    if android_available
        && avds_available
        && hub_errors
            .iter()
            .any(|e| e.message.starts_with(AVDMANAGER_LIST_FAILED))
        && discovery
            .sdk
            .as_ref()
            .and_then(|s| s.avdmanager.as_ref())
            .is_none()
    {
        let msg = bound_diagnostics(
            &discovery.missing_tool_message(super::android_env::AndroidTool::AvdManager),
        );
        if !details.contains(&msg) {
            details.push(msg);
        }
    }
}

/// Whether adb's output says it could not reach or start its server.
fn mentions_adb_server_failure(text: &str) -> bool {
    [
        "failed to start daemon",
        "cannot connect to daemon",
        "could not read ok from ADB Server",
        "Failed to run `adb devices -l`",
    ]
    .iter()
    .any(|needle| text.contains(needle))
}

async fn post_hub_action(
    http: &reqwest::Client,
    origin: &str,
    path: &str,
    body: &Value,
    operation: &str,
    timeout: Duration,
) -> Result<HubActionResult, DeviceError> {
    let url = format!("{origin}{path}");
    let response = tokio::time::timeout(timeout, http.post(&url).json(body).send())
        .await
        .map_err(|_| {
            DeviceError::operation_failed(
                operation,
                "request_failed",
                format!(
                    "Device {operation} timed out after {} seconds.",
                    timeout.as_secs()
                ),
                true,
            )
        })?
        .map_err(|err| {
            DeviceError::operation_failed(
                operation,
                "request_failed",
                format!("Could not communicate with device support during {operation}: {err}"),
                true,
            )
        })?;
    if !response.status().is_success() {
        return Err(DeviceError::operation_failed(
            operation,
            "hub_rejected",
            format!(
                "The device hub rejected {operation} with HTTP {}.",
                response.status()
            ),
            true,
        ));
    }
    response.json::<HubActionResult>().await.map_err(|err| {
        DeviceError::operation_failed(
            operation,
            "request_failed",
            format!("Invalid JSON response from device hub during {operation}: {err}"),
            true,
        )
    })
}

/// Attach `serve-sim` streaming helper to an already-booted iOS simulator (idempotent).
pub async fn attach_device(
    http: &reqwest::Client,
    origin: &str,
    device: &DeviceSummary,
) -> Result<(), DeviceError> {
    validate_udid(&device.id)?;
    if device.platform != DevicePlatform::Ios {
        return Ok(());
    }
    let result = post_hub_action(
        http,
        origin,
        "/vendor/serve-sim/grid/api/start",
        &json!({ "udid": device.id }),
        "attach stream",
        BOOT_TIMEOUT,
    )
    .await?;
    if !result.ok {
        return Err(DeviceError::operation_failed(
            "attach stream",
            "hub_rejected",
            result.error.unwrap_or_else(|| {
                "The device hub could not attach the simulator stream.".to_owned()
            }),
            true,
        ));
    }
    Ok(())
}

/// Boot a simulator via `expo-device-hub` and attach `serve-sim` on iOS.
pub async fn boot_device(
    http: &reqwest::Client,
    origin: &str,
    host_id: &str,
    device: &DeviceSummary,
) -> Result<String, DeviceError> {
    validate_udid(&device.id)?;
    let result = post_hub_action(
        http,
        origin,
        "/api/devices/boot",
        &json!({ "platform": device.platform.as_str(), "id": device.id, "name": device.name }),
        "boot",
        BOOT_TIMEOUT,
    )
    .await?;
    if !result.ok {
        let mut parts: Vec<&str> = Vec::new();
        if let Some(ref e) = result.error
            && !e.trim().is_empty()
        {
            parts.push(e.as_str());
        }
        for entry in &result.errors {
            if !entry.message.trim().is_empty() {
                parts.push(entry.message.as_str());
            }
            if let Some(ref e) = entry.error
                && !e.trim().is_empty()
            {
                parts.push(e.as_str());
            }
        }
        let diagnostics = bound_diagnostics(&parts.join("\n\n"));
        let reason = if disk_space_re().is_some_and(|re| re.is_match(&diagnostics)) {
            "disk_space"
        } else if timeout_re().is_some_and(|re| re.is_match(&diagnostics)) {
            "timeout"
        } else {
            "launch_failed"
        };
        let explanation = match reason {
            "disk_space" => "There is not enough free disk space on the environment server.",
            "timeout" => "The device did not become ready in time.",
            _ => {
                "The simulator or emulator could not start. Check its configuration on the environment server."
            }
        };
        let summary = format!(
            "Device {} on {host_id} failed to boot: {explanation}",
            device.id
        );
        let mut message = if diagnostics.is_empty() {
            summary
        } else {
            format!("{summary}\n\n{diagnostics}")
        };
        // The hub lists adb before it picks a console port: say which adb server port failed and why (#6553).
        if mentions_adb_server_failure(&diagnostics)
            && let Some(problem) = super::android_adb::adb_server_problem().await
        {
            message.push_str("\n\n");
            message.push_str(&problem);
        }
        return Err(DeviceError::boot_failed(reason, message));
    }
    if device.platform == DevicePlatform::Ios {
        attach_device(http, origin, device).await?;
    }
    let id = result
        .serial
        .or(result.id)
        .unwrap_or_else(|| device.id.clone());
    if device.platform == DevicePlatform::Android && !is_android_emulator_serial(&id) {
        return Ok(super::android_adb::resolve_avd_serial(&id)
            .await?
            .unwrap_or(id));
    }
    Ok(id)
}

/// Shut down an iOS simulator (via `serve-sim` so its capture session closes cleanly) or Android device.
pub async fn shutdown_device(
    http: &reqwest::Client,
    origin: &str,
    host_id: &str,
    device_id: &str,
    platform: DevicePlatform,
) -> Result<(), DeviceError> {
    validate_udid(device_id)?;
    match platform {
        DevicePlatform::Ios => {
            let res = post_hub_action(
                http,
                origin,
                "/vendor/serve-sim/grid/api/shutdown",
                &json!({ "udid": device_id }),
                "shutdown",
                HUB_JSON_TIMEOUT,
            )
            .await
            .and_then(|r| {
                if r.ok {
                    Ok(())
                } else {
                    Err(DeviceError::operation_failed(
                        "shutdown",
                        "hub_rejected",
                        r.error
                            .unwrap_or_else(|| "Simulator shutdown rejected.".to_owned()),
                        true,
                    ))
                }
            });
            match res {
                Ok(()) => Ok(()),
                Err(err) => {
                    if let Ok(listed) = list_devices(http, origin, host_id, true, false).await
                        && listed
                            .devices
                            .iter()
                            .any(|d| d.id == device_id && !d.booted)
                    {
                        return Ok(());
                    }
                    Err(err)
                }
            }
        }
        DevicePlatform::Android => {
            let result = post_hub_action(
                http,
                origin,
                "/api/devices/shutdown",
                &json!({ "platform": "android", "id": device_id }),
                "shutdown",
                ANDROID_SHUTDOWN_TIMEOUT,
            )
            .await
            .and_then(|result| {
                if result.ok {
                    Ok(())
                } else {
                    Err(DeviceError::operation_failed(
                        "shutdown",
                        "hub_rejected",
                        result
                            .error
                            .unwrap_or_else(|| "Android shutdown rejected.".to_owned()),
                        true,
                    ))
                }
            });
            match result {
                Err(err) => {
                    if super::android_adb::emulator_exited(device_id).await {
                        Ok(())
                    } else {
                        // The hub could not stop it: stop the emulator directly over adb.
                        tracing::warn!(error = %err, "hub Android shutdown failed; trying adb emu kill");
                        super::android_adb::kill_emulator(device_id).await
                    }
                }
                ok => ok,
            }
        }
    }
}

/// Erase an existing iOS simulator in place (shuts down first if booted; never creates new simulators).
pub async fn erase_device(
    http: &reqwest::Client,
    origin: Option<&str>,
    host_id: &str,
    device_id: &str,
    platform: DevicePlatform,
    booted: bool,
) -> Result<(), DeviceError> {
    validate_simulator_uuid(device_id)?;
    if platform != DevicePlatform::Ios {
        return Err(DeviceError::action_unavailable(
            "erase",
            platform,
            "unsupported",
        ));
    }
    if booted {
        if let Some(hub_origin) = origin {
            let _ = shutdown_device(http, hub_origin, host_id, device_id, platform).await;
        }
        let _ = run_direct_command(
            "xcrun",
            &["simctl", "shutdown", device_id],
            None,
            ACTION_TIMEOUT,
        )
        .await;
    }
    let output = run_direct_command(
        "xcrun",
        &["simctl", "erase", device_id],
        None,
        ERASE_TIMEOUT,
    )
    .await
    .map_err(|err| DeviceError::operation_failed("erase", "command_failed", err, true))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DeviceError::operation_failed(
            "erase",
            "command_failed",
            format!(
                "xcrun simctl erase failed (exit {:?}): {}",
                output.status.code(),
                stderr.trim()
            ),
            true,
        ));
    }
    Ok(())
}

/// The hub and `xcrun simctl` serve simulators only. A physical iPhone goes through CoreDevice.
pub(super) fn refuse_physical_ios(
    operation: &'static str,
    device: &DeviceSummary,
) -> Result<(), DeviceError> {
    if device.physical && device.platform == DevicePlatform::Ios {
        return Err(DeviceError::action_unavailable(
            operation,
            device.platform,
            "unsupported",
        ));
    }
    Ok(())
}

/// Capture a PNG screenshot from the device hub, falling back to `xcrun simctl io` (iOS) or
/// `adb exec-out screencap -p` (Android) when the hub rejects the request (`hub_rejected`).
pub async fn screenshot(
    http: &reqwest::Client,
    origin: &str,
    device: &DeviceSummary,
) -> Result<DeviceScreenshot, DeviceError> {
    refuse_physical_ios("screenshot", device)?;
    let device_id = device.id.clone();
    let platform = device.platform;
    screenshot_with_fallback(http, origin, device, move || async move {
        match platform {
            DevicePlatform::Ios => simctl_screenshot_fallback(&device_id).await,
            DevicePlatform::Android => {
                super::actions_android::screencap_png_result(&device_id).await
            }
        }
    })
    .await
}

const MAX_HUB_ERROR_BODY_BYTES: usize = 4096;
const HUB_ERROR_BODY_TIMEOUT: Duration = Duration::from_secs(2);

async fn read_bounded_error_body(mut resp: reqwest::Response) -> Vec<u8> {
    let mut buf = Vec::new();
    let deadline = tokio::time::Instant::now() + HUB_ERROR_BODY_TIMEOUT;
    while buf.len() < MAX_HUB_ERROR_BODY_BYTES {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, resp.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                let take = chunk.len().min(MAX_HUB_ERROR_BODY_BYTES - buf.len());
                buf.extend_from_slice(&chunk[..take]);
            }
            _ => break,
        }
    }
    buf
}

fn extract_hub_error_detail(body: &[u8]) -> Option<String> {
    if body.is_empty() {
        return None;
    }
    let slice = &body[..body.len().min(MAX_HUB_ERROR_BODY_BYTES)];
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(slice) {
        for key in ["error", "message"] {
            if let Some(msg) = json.get(key).and_then(serde_json::Value::as_str) {
                let trimmed = msg.trim().trim_end_matches('.');
                if !trimmed.is_empty() {
                    return Some(bound_diagnostics(trimmed));
                }
            }
        }
    }
    let text = String::from_utf8_lossy(slice);
    let trimmed = text.trim().trim_end_matches('.');
    (!trimmed.is_empty()).then(|| bound_diagnostics(trimmed))
}

async fn screenshot_with_fallback<F, Fut>(
    http: &reqwest::Client,
    origin: &str,
    device: &DeviceSummary,
    fallback: F,
) -> Result<DeviceScreenshot, DeviceError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Vec<u8>, DeviceError>>,
{
    validate_udid(&device.id)?;
    let encoded_id: String = url::form_urlencoded::byte_serialize(device.id.as_bytes()).collect();
    let url = format!(
        "{origin}{}/api/screenshot?device={encoded_id}",
        vendor_prefix(device.platform)
    );
    let hub_result: Result<Vec<u8>, DeviceError> =
        match tokio::time::timeout(SCREENSHOT_TIMEOUT, http.post(&url).send()).await {
            Ok(Ok(resp)) if resp.status().is_success() => {
                resp.bytes().await.map(|b| b.to_vec()).map_err(|err| {
                    DeviceError::operation_failed(
                        "screenshot",
                        "request_failed",
                        format!("Failed reading screenshot body: {err}"),
                        true,
                    )
                })
            }
            Ok(Ok(resp)) => {
                let status = resp.status();
                let body = read_bounded_error_body(resp).await;
                let message = match extract_hub_error_detail(&body) {
                    Some(detail) => {
                        format!("Device hub rejected screenshot with HTTP {status}: {detail}.")
                    }
                    None => format!("Device hub rejected screenshot with HTTP {status}."),
                };
                Err(DeviceError::operation_failed(
                    "screenshot",
                    "hub_rejected",
                    message,
                    true,
                ))
            }
            Ok(Err(err)) => Err(DeviceError::operation_failed(
                "screenshot",
                "request_failed",
                format!("Device screenshot request failed: {err}"),
                true,
            )),
            Err(_) => Err(DeviceError::operation_failed(
                "screenshot",
                "request_failed",
                "Device screenshot timed out.",
                true,
            )),
        };

    match hub_result {
        Ok(bytes) => screenshot_from_png_bytes(&bytes),
        Err(hub_err)
            if matches!(
                device.platform,
                DevicePlatform::Ios | DevicePlatform::Android
            ) && hub_err.reason == "hub_rejected" =>
        {
            let fallback_name = match device.platform {
                DevicePlatform::Ios => "simctl",
                DevicePlatform::Android => "adb screencap",
            };
            let bytes = match fallback().await {
                Ok(bytes) => bytes,
                Err(fallback_err) => {
                    let fb_msg = fallback_err.message.trim().trim_end_matches('.');
                    return Err(DeviceError::operation_failed(
                        "screenshot",
                        "hub_rejected",
                        format!(
                            "{} Direct {fallback_name} fallback also failed: {fb_msg}. Verify the device is booted and reachable, then retry.",
                            hub_err.message
                        ),
                        true,
                    ));
                }
            };
            screenshot_from_png_bytes(&bytes).map_err(|_| {
                DeviceError::operation_failed(
                    "screenshot",
                    "hub_rejected",
                    format!(
                        "{} Direct {fallback_name} fallback returned {} bytes without a complete PNG. Verify the device is booted and unlocked, then retry.",
                        hub_err.message,
                        bytes.len()
                    ),
                    true,
                )
            })
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn screenshot_from_png_bytes(raw_bytes: &[u8]) -> Result<DeviceScreenshot, DeviceError> {
    let png = extract_png(raw_bytes).ok_or_else(|| {
        DeviceError::operation_failed(
            "screenshot",
            "hub_rejected",
            format!(
                "The hub returned {} bytes without a complete PNG.",
                raw_bytes.len()
            ),
            true,
        )
    })?;
    let (width, height) = png_dimensions(png)
        .map(|(w, h)| (Some(w), Some(h)))
        .unwrap_or((None, None));
    Ok(DeviceScreenshot {
        bytes: png.to_vec(),
        mime_type: "image/png",
        width,
        height,
    })
}

async fn simctl_screenshot_fallback(udid: &str) -> Result<Vec<u8>, DeviceError> {
    validate_udid(udid)?;
    let folder = HostFolder::new("goat2-sim-shot-").map_err(|err| {
        DeviceError::operation_failed("screenshot", "command_failed", err.to_string(), true)
    })?;
    let tmp_path = folder.path().join("screen.png");
    let path_str = tmp_path.to_string_lossy().into_owned();
    let output = run_direct_command(
        "xcrun",
        &["simctl", "io", udid, "screenshot", "--type=png", &path_str],
        None,
        SCREENSHOT_TIMEOUT,
    )
    .await
    .map_err(|err| DeviceError::operation_failed("screenshot", "command_failed", err, true))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(DeviceError::operation_failed(
            "screenshot",
            "command_failed",
            format!(
                "xcrun simctl io screenshot failed (exit {:?}): {}",
                output.status.code(),
                stderr.trim()
            ),
            true,
        ));
    }
    tokio::fs::read(&tmp_path).await.map_err(|err| {
        DeviceError::operation_failed(
            "screenshot",
            "command_failed",
            format!("Failed reading fallback screenshot file: {err}"),
            true,
        )
    })
}

#[cfg(test)]
mod tests;
