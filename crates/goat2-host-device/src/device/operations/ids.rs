//! Device id checks, PNG reading and the short form of hub error text.

use super::*;

/// Strictly validate a simulator UDID or device identifier (never shell-injectable or flag-like).
pub fn validate_udid(udid: &str) -> Result<(), DeviceError> {
    if udid.starts_with('[') {
        return super::super::android_adb::validate_adb_address(udid).map(|_| ());
    }
    if super::super::android_adb::is_spaced_mdns_serial(udid) {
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

pub(super) fn vendor_prefix(platform: DevicePlatform) -> &'static str {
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

pub(super) fn error_head(error: &str) -> String {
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
