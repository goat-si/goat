//! Cross-OS validation rejecting dangerous Windows file link targets and special paths.
//!
//! Enforced identically on Linux, macOS, and Windows so cross-OS policies, archives, and
//! link targets can never reference:
//! - Windows reserved DOS device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`,
//!   including trailing dots/spaces, extensions, or Win32 superscript digits `¹`/`²`/`³`).
//! - NTFS Alternate Data Streams (`:` anywhere outside a single Windows drive-letter prefix).
//! - UNC `IPC$` shares (`\\server\IPC$`, `//server/IPC$`, `\\?\UNC\server\IPC$`) and Win32
//!   device namespaces (`\\.\...`, `//./...`).

use crate::error::SandboxError;

/// Returns `true` if a single path segment names a Windows reserved DOS device.
///
/// Matches ASCII case-insensitively after stripping trailing ASCII spaces and dots and taking
/// the stem before the first `.` or `:`, while keeping safe near-names (`COM0`, `COM10`, `LPT0`,
/// `LPT10`, `CON1`, `console.txt`, `nullable.rs`) allowed.
pub fn is_windows_reserved_device_segment(segment: &str) -> bool {
    let before_stream = segment.split(':').next().unwrap_or(segment);
    let trimmed = before_stream.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return false;
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed);
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    if let Some(rest) = upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
    {
        let mut chars = rest.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            return matches!(ch, '1'..='9' | '\u{00B9}' | '\u{00B2}' | '\u{00B3}');
        }
    }
    false
}

/// Returns `true` if `raw` targets a Win32 device namespace (`\\.\`, `//./`) or NT object
/// manager prefix (`\??\`, `\\?\GLOBALROOT\`).
fn is_win32_device_namespace(raw: &str) -> bool {
    raw.starts_with(r"\\.\")
        || raw.starts_with("//./")
        || raw.starts_with(r"\\./")
        || raw.starts_with(r"//.\")
        || raw.starts_with(r"\??\")
        || raw.starts_with("/??/")
        || (raw.len() >= 15
            && (raw.starts_with(r"\\?\") || raw.starts_with("//?/"))
            && raw[4..14].eq_ignore_ascii_case("GLOBALROOT")
            && matches!(raw.as_bytes().get(14), Some(b'\\' | b'/')))
}

/// Extracts the `(server, share)` pair if `raw` is a UNC path (standard `\\server\share`,
/// forward-slash `//server/share`, or extended `\\?\UNC\server\share` / `//?/UNC/server/share`).
fn parse_unc_server_and_share(raw: &str) -> Option<(&str, &str)> {
    let after_prefix = if raw.len() >= 8
        && (raw.starts_with(r"\\?\")
            || raw.starts_with("//?/")
            || raw.starts_with(r"\\?/")
            || raw.starts_with(r"//?\"))
    {
        let rest = &raw[4..];
        if rest.len() >= 4
            && rest[..3].eq_ignore_ascii_case("UNC")
            && matches!(rest.as_bytes().get(3), Some(b'\\' | b'/'))
        {
            &rest[4..]
        } else {
            return None;
        }
    } else if raw.starts_with(r"\\") || raw.starts_with("//") {
        &raw[2..]
    } else {
        return None;
    };

    let mut parts = after_prefix.split(['\\', '/']);
    let server = parts.next()?;
    let share = parts.next()?;
    if server.is_empty() || share.is_empty() {
        return None;
    }
    Some((server, share))
}

fn strip_extended_prefix(raw: &str) -> &str {
    if raw.len() >= 4
        && (raw.starts_with(r"\\?\")
            || raw.starts_with("//?/")
            || raw.starts_with(r"\\?/")
            || raw.starts_with(r"//?\"))
    {
        &raw[4..]
    } else {
        raw
    }
}

/// Reject dangerous cross-OS Windows file link targets and special paths:
/// - Win32 device namespace (`\\.\...`, `//./...`)
/// - UNC `IPC$` shares (`\\server\IPC$`, `//server/IPC$`, `\\?\UNC\server\IPC$`)
/// - NTFS Alternate Data Streams (`:` anywhere outside a valid drive-letter prefix)
/// - Windows reserved DOS device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`)
pub fn validate_windows_file_link_target(
    field: &'static str,
    raw: &str,
) -> Result<(), SandboxError> {
    if raw.is_empty() {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "file link target must not be empty",
        });
    }
    if raw.contains('\0') {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "file link target must not contain NUL bytes",
        });
    }
    if is_win32_device_namespace(raw) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "Win32 device namespace target is forbidden",
        });
    }
    if let Some((_server, share)) = parse_unc_server_and_share(raw)
        && share
            .trim_end_matches([' ', '.'])
            .eq_ignore_ascii_case("IPC$")
    {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "UNC IPC$ share target is forbidden",
        });
    }

    let body = strip_extended_prefix(raw);
    let after_drive = if crate::policy::is_windows_drive_absolute(body) {
        &body[3..]
    } else if body.len() >= 2
        && body.as_bytes()[0].is_ascii_alphabetic()
        && body.as_bytes()[1] == b':'
    {
        // Drive-relative like `C:foo` or `C:CON` — skip only the drive prefix so ADS check still
        // catches `C:foo:ads`, and device check catches `C:CON`.
        &body[2..]
    } else {
        body
    };

    if after_drive.contains(':') {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "NTFS Alternate Data Stream (`:`) target is forbidden",
        });
    }

    for seg in after_drive.split(['/', '\\']) {
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        if is_windows_reserved_device_segment(seg) {
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "Windows reserved device name target (CON/NUL/PRN/AUX/COM1-9/LPT1-9) is forbidden",
            });
        }
    }

    Ok(())
}

/// Convenience predicate returning `true` when `raw` is rejected by
/// [`validate_windows_file_link_target`].
pub fn is_dangerous_windows_link_target(raw: &str) -> bool {
    validate_windows_file_link_target("link_target", raw).is_err()
}
