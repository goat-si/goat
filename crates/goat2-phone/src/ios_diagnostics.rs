//! Shared physical iOS Developer Mode diagnostics (#6351).
//!
//! Kept in `goat2-phone` so `goat2-phone`, `goat2-host-device`, and `goat2-host-screen` share
//! one bounded, fail-closed classifier and one remediation message without echoing raw untrusted
//! text from device drivers or sidecars.

use serde_json::Value;

/// Canonical refusal/error code when Developer Mode is disabled on a physical iPhone or iPad.
pub const DEVELOPER_MODE_DISABLED_CODE: &str = "developer_mode_disabled";

/// Fixed user-facing remediation text when Developer Mode is disabled on a physical iOS device.
pub const DEVELOPER_MODE_REMEDIATION: &str = "Enable Developer Mode on the iOS device: Settings -> Privacy & Security -> Developer Mode, restart the device and confirm.";

/// Refusal code when no Developer Disk Image is mounted on a physical iPhone or iPad.
pub const DDI_NOT_MOUNTED_CODE: &str = "ddi_not_mounted";

/// Fixed reason beside [DDI_NOT_MOUNTED_CODE].
pub const DDI_NOT_MOUNTED_REASON: &str =
    "the Developer Disk Image for this iOS version is not mounted on the device";

/// Returns `true` when `code` says no Developer Disk Image is mounted.
pub fn is_ddi_not_mounted_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "ddi_not_mounted" | "ios.ddi.not_mounted"
    )
}

/// Returns `true` when a read explicitly flags the missing Developer Disk Image.
pub(crate) fn reports_ddi_not_mounted(detail: &Value) -> bool {
    ["ddiNotMounted", "ddi_not_mounted"]
        .iter()
        .any(|key| detail.get(*key) == Some(&Value::Bool(true)))
}

/// Hard cap on diagnostic text scanned so oversized daemon messages remain bounded.
const MAX_SCAN_BYTES: usize = 4096;

/// Returns `true` when `code` explicitly identifies disabled iOS Developer Mode.
pub fn is_developer_mode_disabled_code(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "developer_mode_disabled"
            | "ios.devmode.disabled"
            | "ios_devmode_disabled"
            | "devmode_disabled"
            | "developermodedisabled"
    )
}

/// Returns `true` when `raw` (scanned up to [`MAX_SCAN_BYTES`], ignoring path-like tokens)
/// describes an iOS Developer Mode disabled failure (for example CoreDeviceError 12040 /
/// `kAMDMobileImageMounterDiskImageRestricted` / `"Developer mode is not enabled"`).
pub fn is_developer_mode_disabled_text(raw: &str) -> bool {
    let mut end = raw.len().min(MAX_SCAN_BYTES);
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let haystack = raw[..end]
        .split_whitespace()
        .filter(|word| !word.contains(['/', '\\']))
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join(" ");
    if haystack.is_empty() {
        return false;
    }
    const DIRECT_NEEDLES: &[&str] = &[
        "developer_mode_disabled",
        "ios.devmode.disabled",
        "ios_devmode_disabled",
        "developermodedisabled",
        "developer mode is not enabled",
        "developer mode is disabled",
        "developer mode is off",
        "developer mode disabled",
        "developer mode off",
        "developer mode required",
        "kamdmobileimagemounterdiskimagerestricted",
    ];
    if DIRECT_NEEDLES
        .iter()
        .any(|needle| haystack.contains(needle))
    {
        return true;
    }
    // CoreDeviceError 12040 is Apple's documented code for Developer Mode disabled on DDI mount.
    // Require exact token "12040" and explicit CoreDevice/disk-image context so substrings like
    // "120400" or unrelated port numbers cannot match.
    let has_code_12040 = haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == "12040");
    has_code_12040
        && (haystack.contains("coredevice")
            || haystack.contains("disk image")
            || haystack.contains("diskimage")
            || haystack.contains("mounter"))
}

/// Returns `true` when either the error code or its message identifies Developer Mode disabled.
pub fn is_developer_mode_disabled_error(code: &str, message: &str) -> bool {
    is_developer_mode_disabled_code(code) || is_developer_mode_disabled_text(message)
}

/// Extracts an optional boolean Developer Mode state from a sidecar device descriptor or status
/// JSON object (`developerMode`, `developerModeEnabled`, `developerModeStatus`, or snake_case).
pub fn parse_developer_mode_value(val: &Value) -> Option<bool> {
    let obj = val.as_object()?;
    for key in [
        "developerMode",
        "developer_mode",
        "developerModeEnabled",
        "developer_mode_enabled",
        "developerModeStatus",
        "developer_mode_status",
    ] {
        let Some(field) = obj.get(key) else {
            continue;
        };
        if let Some(flag) = field.as_bool() {
            return Some(flag);
        }
        if let Some(text) = field.as_str() {
            match text.trim().to_ascii_lowercase().as_str() {
                "enabled" | "on" | "true" => return Some(true),
                "disabled" | "off" | "false" => return Some(false),
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn matches_documented_developer_mode_disabled_codes_and_messages() {
        for code in [
            "developer_mode_disabled",
            "DEVELOPER_MODE_DISABLED",
            "ios.devmode.disabled",
            "ios_devmode_disabled",
            "DeveloperModeDisabled",
        ] {
            assert!(is_developer_mode_disabled_code(code), "{code}");
            assert!(is_developer_mode_disabled_error(code, ""), "{code}");
        }

        for msg in [
            "Developer mode is not enabled on device (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040)",
            "mount_failed: kAMDMobileImageMounterDiskImageRestricted",
            "CoreDeviceError 12040: disk image restricted",
            "Developer Mode is disabled on the device",
            "Developer mode is not enabled.",
            "ios.devmode.disabled",
        ] {
            assert!(is_developer_mode_disabled_text(msg), "{msg}");
            assert!(
                is_developer_mode_disabled_error("transport_error", msg),
                "{msg}"
            );
        }
    }

    #[test]
    fn rejects_enabled_status_unrelated_numbers_paths_and_oversized_tails() {
        for benign in [
            "Developer Mode is enabled",
            "Developer Mode Status: Enabled",
            "Developer Mode is not required on iOS < 16",
            "socket io failed on port 12040",
            "CoreDeviceError 120400: unrelated code",
            "transport_error: /tmp/developer_mode_disabled/socket refused",
            "device socket io failed",
        ] {
            assert!(
                !is_developer_mode_disabled_text(benign),
                "must not match {benign:?}"
            );
        }
        let oversized = format!("{} Developer mode is not enabled", "a ".repeat(3000));
        assert!(!is_developer_mode_disabled_text(&oversized));
    }

    #[test]
    fn parses_developer_mode_json_fields() {
        assert_eq!(
            parse_developer_mode_value(&json!({"developerMode": false})),
            Some(false)
        );
        assert_eq!(
            parse_developer_mode_value(&json!({"developer_mode_enabled": true})),
            Some(true)
        );
        assert_eq!(
            parse_developer_mode_value(&json!({"developerModeStatus": "Disabled"})),
            Some(false)
        );
        assert_eq!(
            parse_developer_mode_value(&json!({"developerModeStatus": "Enabled"})),
            Some(true)
        );
        assert_eq!(
            parse_developer_mode_value(&json!({"developerModeStatus": "unknown"})),
            None
        );
        assert_eq!(parse_developer_mode_value(&json!({"locked": false})), None);
    }
}
