//! Device hub HTTP operations (`list_devices`, `boot_device`, `attach_device`, `shutdown_device`,
//! `erase_device`, `screenshot`) and PNG extraction/header parsing.
//!
//! Port of GOAT 1 `DeviceHubOperations.ts` and `packages/shared/src/png.ts` (`916b5ccc1b2`).
//! Re-exports `read_detail` and `run_action` from `actions.rs`.
use std::future::Future;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};

pub use super::actions::{read_detail, run_action};

use super::actions::{ACTION_TIMEOUT, run_direct_command};
use super::{DeviceError, DevicePlatform, DeviceScreenshot, DeviceSummary};
const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(20);
const HUB_JSON_TIMEOUT: Duration = Duration::from_secs(15);
const ANDROID_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(45);
const LIST_TIMEOUT: Duration = Duration::from_secs(40);
const ERASE_TIMEOUT: Duration = Duration::from_secs(60);
const SIMCTL_LIST_TIMEOUT: Duration = Duration::from_secs(10);
const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];
const AVDMANAGER_LIST_FAILED: &str = "[android-utils] Failed to run `avdmanager list avd`";

fn simulator_list_failed_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\[apple-utils\] (?:Failed to (?:run `xcrun simctl list devices|parse JSON output:|list devices:)|`xcrun simctl list devices --json` did not respond within )",
        )
        .expect("valid simulator list failure regex")
    })
}

fn core_sim_plist_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"/CoreSimulator/Devices/[^/]+/device\.plist:$").expect("valid plist regex")
    })
}

fn enoent_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?:^Error:\s*ENOENT:|\bcode:\s*['"]ENOENT['"])"#).expect("valid enoent regex")
    })
}

fn disk_space_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)insufficient.*(?:disk|space)|not enough.*(?:disk|space)|no space left")
            .expect("valid disk space regex")
    })
}

fn timeout_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)timed? out|timeout").expect("valid timeout regex"))
}

/// Strictly validate a simulator UDID or device identifier (never shell-injectable or flag-like).
pub fn validate_udid(udid: &str) -> Result<(), DeviceError> {
    if udid.starts_with('[') {
        return super::android_adb::validate_adb_address(udid).map(|_| ());
    }
    if super::android_adb::is_spaced_mdns_serial(udid) {
        return Ok(());
    }
    if udid.is_empty()
        || udid.len() > 256
        || !udid.as_bytes()[0].is_ascii_alphanumeric()
        || udid.contains("..")
        || udid.contains("::")
        || udid.ends_with(':')
        || !udid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(DeviceError::invalid_input(format!(
            "Invalid device identifier: {udid}"
        )));
    }
    Ok(())
}

pub fn is_android_emulator_serial(id: &str) -> bool {
    id.strip_prefix("emulator-")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

/// Strictly validate an iOS Simulator RFC-4122 UUID (`8-4-4-4-12` hex digits) so bulk `simctl`
/// selectors such as `"all"`, `"booted"`, or `"unavailable"` can never reach `simctl`.
pub fn validate_simulator_uuid(udid: &str) -> Result<(), DeviceError> {
    let parts: Vec<&str> = udid.split('-').collect();
    let valid = udid.len() == 36
        && parts.len() == 5
        && parts[0].len() == 8
        && parts[1].len() == 4
        && parts[2].len() == 4
        && parts[3].len() == 4
        && parts[4].len() == 12
        && parts
            .iter()
            .all(|p| p.bytes().all(|b| b.is_ascii_hexdigit()));
    if !valid {
        return Err(DeviceError::invalid_input(format!(
            "Invalid iOS Simulator UUID: {udid}"
        )));
    }
    Ok(())
}

/// Return the first complete PNG image embedded in `bytes`, or `None`.
pub fn extract_png(bytes: &[u8]) -> Option<&[u8]> {
    let start = bytes
        .windows(PNG_SIGNATURE.len())
        .position(|w| w == PNG_SIGNATURE)?;
    let mut chunk = start.checked_add(PNG_SIGNATURE.len())?;
    while chunk.checked_add(12)? <= bytes.len() {
        let len = u32::from_be_bytes([
            bytes[chunk],
            bytes[chunk + 1],
            bytes[chunk + 2],
            bytes[chunk + 3],
        ]) as usize;
        let end = chunk.checked_add(12)?.checked_add(len)?;
        if end > bytes.len() {
            return None;
        }
        if &bytes[chunk + 4..chunk + 8] == b"IEND" {
            return Some(&bytes[start..end]);
        }
        chunk = end;
    }
    None
}

/// Parse PNG width and height from the leading IHDR chunk.
pub fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || png[0..8] != PNG_SIGNATURE || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    Some((width, height))
}

fn vendor_prefix(platform: DevicePlatform) -> &'static str {
    match platform {
        DevicePlatform::Ios => "/vendor/serve-sim",
        DevicePlatform::Android => "/vendor/serve-emu",
    }
}

pub(crate) fn bound_diagnostics(text: &str) -> String {
    if text.chars().count() <= 2_000 {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(1_999).collect();
    out.push('…');
    out
}

fn error_head(error: &str) -> String {
    let lines: Vec<&str> = error.lines().collect();
    let first_frame = lines
        .iter()
        .position(|line| {
            let trimmed_start = line.trim_start();
            line.len() > trimmed_start.len() && trimmed_start.starts_with("at ")
        })
        .unwrap_or(lines.len());
    lines[..first_frame]
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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
            && core_sim_plist_re().is_match(&entry.message)
            && enoent_re().is_match(entry.error.as_deref().unwrap_or(""))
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
            .any(|e| simulator_list_failed_re().is_match(&e.message));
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
        let reason = if disk_space_re().is_match(&diagnostics) {
            "disk_space"
        } else if timeout_re().is_match(&diagnostics) {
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

/// UDIDs of the iOS Simulators `simctl` lists as booted; `None` when `simctl` failed or its answer is unreadable.
pub(crate) async fn booted_simulators() -> Option<std::collections::BTreeSet<String>> {
    let output = run_direct_command(
        "xcrun",
        &["simctl", "list", "devices", "booted", "--json"],
        None,
        SIMCTL_LIST_TIMEOUT,
    )
    .await
    .ok()?;
    output
        .status
        .success()
        .then(|| parse_booted_simulators(&output.stdout))
        .flatten()
}

fn parse_booted_simulators(json: &[u8]) -> Option<std::collections::BTreeSet<String>> {
    #[derive(Deserialize)]
    struct Listing {
        devices: std::collections::HashMap<String, Vec<Simulator>>,
    }
    #[derive(Deserialize)]
    struct Simulator {
        udid: String,
        state: String,
    }
    let listing: Listing = serde_json::from_slice(json).ok()?;
    Some(
        listing
            .devices
            .into_values()
            .flatten()
            .filter(|sim| sim.state == "Booted")
            .map(|sim| sim.udid)
            .collect(),
    )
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

/// Capture a PNG screenshot from the device hub, falling back to `xcrun simctl io` (iOS) or
/// `adb exec-out screencap -p` (Android) when the hub rejects the request (`hub_rejected`).
pub async fn screenshot(
    http: &reqwest::Client,
    origin: &str,
    device: &DeviceSummary,
) -> Result<DeviceScreenshot, DeviceError> {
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
    let tmp_path = std::env::temp_dir().join(format!(
        "goat2-sim-shot-{}.png",
        uuid::Uuid::new_v4().simple()
    ));
    let _cleanup = TempFileGuard(tmp_path.clone());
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

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::fake_png as minimal_png;
    use super::*;
    use axum::extract::Query;
    use axum::http::StatusCode;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// #6553: every way expo-device-hub 0.19.1 drops its Android list makes GOAT list adb itself, so a running
    /// emulator on the configured adb server shows booted under its serial.
    #[test]
    fn any_android_discovery_failure_of_the_hub_lists_adb_directly() {
        let entry = |message: &str| HubErrorEntry {
            message: message.to_owned(),
            error: Some("adb: failed to start daemon".to_owned()),
        };
        for message in [
            "[android-utils] Failed to run `avdmanager list avd`:",
            "[android-utils] Failed to run `adb devices -l`:",
            "[android-utils] Failed to read getprop for emulator-5690:",
            "[android-utils] Failed to read AVD name for emulator-5690:",
            "[android-utils] Failed to list devices:",
        ] {
            assert!(needs_own_adb_listing(&[entry(message)]), "{message}");
        }
        assert!(!needs_own_adb_listing(&[]));
        assert!(!needs_own_adb_listing(&[entry(
            "[apple-utils] Failed to run `xcrun simctl list devices`"
        )]));
    }

    /// #6582: when the hub fails `avdmanager list avd` and GOAT could not find `avdmanager`
    /// anywhere, host status details name `avdmanager` and the places tried.
    #[test]
    fn hub_avdmanager_failure_reports_missing_avdmanager_places_tried() {
        let discovery = super::super::android_env::AndroidSdkDiscovery {
            sdk: Some(super::super::android_env::AndroidSdkInfo {
                root: PathBuf::from("/Users/studio/Library/Android/sdk"),
                adb: PathBuf::from("/Users/studio/Library/Android/sdk/platform-tools/adb"),
                emulator: Some(PathBuf::from(
                    "/Users/studio/Library/Android/sdk/emulator/emulator",
                )),
                avdmanager: None,
                has_sdk_root: true,
            }),
            env_hints: vec![
                (
                    "ANDROID_HOME",
                    Some(PathBuf::from("/Users/studio/Library/Android/sdk")),
                ),
                ("ANDROID_SDK_ROOT", None),
            ],
            adb_tried: Vec::new(),
            emulator_tried: Vec::new(),
            avdmanager_tried: vec![
                PathBuf::from(
                    "/Users/studio/Library/Android/sdk/cmdline-tools/latest/bin/avdmanager",
                ),
                PathBuf::from("/opt/homebrew/bin/avdmanager"),
            ],
            path_dir_count: 2,
            platform: "macos",
        };
        let hub_errors = vec![HubErrorEntry {
            message: "[android-utils] Failed to run `avdmanager list avd`:".to_owned(),
            error: Some("spawn avdmanager ENOENT".to_owned()),
        }];
        let mut details = Vec::new();
        append_missing_android_tool_details(&hub_errors, true, true, &discovery, &mut details);
        let joined = details.join("\n");
        assert!(joined.contains("avdmanager"), "{joined}");
        assert!(
            joined.contains("/opt/homebrew/bin/avdmanager"),
            "must include Homebrew path tried: {joined}"
        );
    }

    #[test]
    fn b9_booted_simulators_are_read_from_simctl_json() {
        // B9: only Simulators simctl calls booted count as running; an unreadable answer is no answer.
        let json = br#"{"devices":{"iOS-27-0":[{"udid":"A","state":"Booted"},{"udid":"B","state":"Shutting Down"}],"iOS-26-0":[]}}"#;
        assert_eq!(
            parse_booted_simulators(json),
            Some(std::collections::BTreeSet::from(["A".to_owned()]))
        );
        assert_eq!(parse_booted_simulators(b"error"), None);
    }

    #[test]
    fn validate_udid_enforces_strict_identifier_charset() {
        assert!(validate_udid("192.168.1.5:4321").is_ok());
        assert!(validate_udid("[::1]:5555").is_ok());
        for bad in ["[::1]:0", "[not-ipv6]:5555", "[::1]:5555;sh"] {
            assert!(validate_udid(bad).is_err());
        }
        for bad in [
            ".hidden",
            "_hidden",
            "a..b",
            "a::b",
            "a:",
            "",
            "-flag",
            "abc; rm -rf /",
            "../etc/passwd",
            "id with space",
        ] {
            assert!(validate_udid(bad).is_err(), "{bad}");
        }
        assert!(validate_udid("A1B2C3D4-E5F6-7890-ABCD-EF1234567890").is_ok());
        assert!(validate_udid("emulator-5554").is_ok());
    }
    #[test]
    fn extract_png_and_dimensions_parse_valid_and_wrapped_payloads() {
        let png = minimal_png(390, 844);
        assert_eq!(extract_png(&png), Some(png.as_slice()));
        assert_eq!(png_dimensions(&png), Some((390, 844)));
        let wrapped = [
            b"WARNING: multiple displays\n".as_slice(),
            &png,
            b"trailing noise",
        ]
        .concat();
        let extracted = extract_png(&wrapped).expect("extract wrapped png");
        assert_eq!(extracted, png.as_slice());
        assert_eq!(png_dimensions(extracted), Some((390, 844)));
        assert_eq!(extract_png(&png[..png.len() - 2]), None);
        assert_eq!(png_dimensions(&png[..16]), None);
    }
    #[tokio::test]
    async fn mock_hub_list_boot_attach_and_screenshot_fallback() {
        let attach_hits = Arc::new(AtomicUsize::new(0));
        let attach_hits_clone = attach_hits.clone();
        let shot_png = minimal_png(120, 240);
        let shot_png_clone = shot_png.clone();
        let app = Router::new()
            .route(
                "/api/devices",
                get(|| async {
                    Json(json!({
                        "simulators": [{
                            "id": "SIM-1234",
                            "name": "iPhone 16 Pro",
                            "version": "iOS 26.0",
                            "platform": "ios",
                            "booted": false,
                            "physical": false
                        }],
                        "emulators": [],
                        "errors": []
                    }))
                }),
            )
            .route(
                "/api/devices/boot",
                post(|| async { Json(json!({ "ok": true, "id": "SIM-1234" })) }),
            )
            .route(
                "/vendor/serve-sim/grid/api/start",
                post(move || {
                    let hits = attach_hits_clone.clone();
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        Json(json!({ "ok": true }))
                    }
                }),
            )
            .route(
                "/vendor/serve-sim/api/screenshot",
                post(move |Query(params): Query<HashMap<String, String>>| {
                    let png = shot_png_clone.clone();
                    async move {
                        if params.get("device").map(String::as_str) == Some("FALLBACK-SIM") {
                            (StatusCode::INTERNAL_SERVER_ERROR, Vec::<u8>::new())
                        } else {
                            (StatusCode::OK, png)
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let origin = format!("http://{addr}");
        let http = reqwest::Client::new();
        let listed = list_devices(&http, &origin, "local", true, false)
            .await
            .unwrap();
        assert_eq!(listed.devices.len(), 1);
        assert_eq!(listed.devices[0].id, "SIM-1234");
        let booted_id = boot_device(&http, &origin, "local", &listed.devices[0])
            .await
            .unwrap();
        assert_eq!(booted_id, "SIM-1234");
        assert_eq!(attach_hits.load(Ordering::SeqCst), 1);
        attach_device(&http, &origin, &listed.devices[0])
            .await
            .unwrap();
        assert_eq!(attach_hits.load(Ordering::SeqCst), 2);
        let shot = screenshot(&http, &origin, &listed.devices[0])
            .await
            .unwrap();
        assert_eq!(shot.mime_type, "image/png");
        assert_eq!((shot.width, shot.height), (Some(120), Some(240)));
        let mut fallback_dev = listed.devices[0].clone();
        fallback_dev.id = "FALLBACK-SIM".to_owned();
        let fallback_png = minimal_png(320, 640);
        let fallback_shot = screenshot_with_fallback(
            &http,
            &origin,
            &fallback_dev,
            || async move { Ok(fallback_png) },
        )
        .await
        .unwrap();
        assert_eq!(
            (fallback_shot.width, fallback_shot.height),
            (Some(320), Some(640))
        );
        server.abort();
    }

    #[tokio::test]
    async fn android_hub_503_screenshot_falls_back_to_adb_and_preserves_hub_reason_on_failure() {
        let app = Router::new().route(
            "/vendor/serve-emu/api/screenshot",
            post(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({
                        "ok": false,
                        "error": "ffmpeg not found or unusable (tried \"ffmpeg\"): spawn ffmpeg ENOENT"
                    })),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let origin = format!("http://{addr}");
        let http = reqwest::Client::new();
        let android_dev = DeviceSummary {
            host_id: "local".to_owned(),
            id: "emulator-5690".to_owned(),
            name: "goat-dev".to_owned(),
            version: "Android 15.0".to_owned(),
            platform: DevicePlatform::Android,
            booted: true,
            physical: false,
            transport: None,
            locked: None,
            allow_control: None,
            paused: None,
            wait_auth: None,
        };

        let fallback_png = minimal_png(1080, 2400);
        let shot =
            screenshot_with_fallback(
                &http,
                &origin,
                &android_dev,
                || async move { Ok(fallback_png) },
            )
            .await
            .expect("Android hub_rejected 503 should fall back to adb screencap");
        assert_eq!(shot.mime_type, "image/png");
        assert_eq!((shot.width, shot.height), (Some(1080), Some(2400)));

        let err = screenshot_with_fallback(&http, &origin, &android_dev, || async move {
            Err(DeviceError::operation_failed(
                "screenshot",
                "command_failed",
                "adb screencap failed: device offline",
                true,
            ))
        })
        .await
        .expect_err("double failure must report why hub rejected and what to do");
        assert!(
            err.message.contains("ffmpeg not found"),
            "missing hub error detail: {}",
            err.message
        );
        assert!(
            err.message.contains("adb screencap failed"),
            "missing fallback detail: {}",
            err.message
        );
        assert!(
            !err.message.contains(".."),
            "must not emit double periods: {}",
            err.message
        );
        assert!(
            err.message.contains("Verify the device is booted"),
            "missing actionable guidance: {}",
            err.message
        );

        let empty_err =
            screenshot_with_fallback(&http, &origin, &android_dev, || async move { Ok(vec![]) })
                .await
                .expect_err("empty fallback output must fail");
        assert!(
            empty_err.message.contains("ffmpeg not found"),
            "empty fallback dropped hub reason: {}",
            empty_err.message
        );
        assert!(
            empty_err
                .message
                .contains("adb screencap fallback returned 0 bytes"),
            "empty fallback misattributed cause: {}",
            empty_err.message
        );

        server.abort();
    }

    #[tokio::test]
    async fn hub_error_detail_extraction_and_screencap_serial_validation_are_bounded_and_safe() {
        assert_eq!(extract_hub_error_detail(b""), None);
        assert_eq!(
            extract_hub_error_detail(br#"{"message":"stream unavailable."}"#).as_deref(),
            Some("stream unavailable")
        );
        assert_eq!(
            extract_hub_error_detail(b"plain text failure.").as_deref(),
            Some("plain text failure")
        );
        let oversized = vec![b'x'; MAX_HUB_ERROR_BODY_BYTES + 512];
        let bounded = extract_hub_error_detail(&oversized).expect("oversized text bounded");
        assert!(bounded.len() <= 2048);

        for bad in ["-flag", "../bad", "emulator 5690", ""] {
            let err = super::super::actions_android::screencap_png_result(bad)
                .await
                .expect_err("invalid serial must be rejected");
            assert_eq!(err.code, "invalid_input", "{bad}: {err:?}");
        }

        let app = Router::new().route(
            "/vendor/serve-emu/api/screenshot",
            post(|| async move {
                let mut body = b"{\"ok\":false,\"error\":\"".to_vec();
                body.extend(std::iter::repeat_n(b'z', MAX_HUB_ERROR_BODY_BYTES * 3));
                body.extend_from_slice(b"\"}");
                (StatusCode::SERVICE_UNAVAILABLE, body)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind oversized 503 hub");
        let addr = listener.local_addr().expect("local addr");
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("http client");
        let origin = format!("http://{addr}");
        let android_dev = DeviceSummary {
            host_id: "local".to_owned(),
            id: "emulator-5690".to_owned(),
            name: "goat-dev".to_owned(),
            version: "Android 15.0".to_owned(),
            platform: DevicePlatform::Android,
            booted: true,
            physical: false,
            transport: None,
            locked: None,
            allow_control: None,
            paused: None,
            wait_auth: None,
        };
        let err = screenshot_with_fallback(&http, &origin, &android_dev, || async move {
            Err(DeviceError::operation_failed(
                "screenshot",
                "command_failed",
                "adb failed",
                true,
            ))
        })
        .await
        .expect_err("double failure returns bounded error");
        assert!(
            err.message.len() < MAX_HUB_ERROR_BODY_BYTES,
            "oversized hub error body was not bounded: len={}",
            err.message.len()
        );
        server.abort();
    }
}
