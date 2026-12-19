//! Cross-OS validation rejecting dangerous Windows file link targets and special paths.
//!
//! Enforced identically on Linux, macOS, and Windows so cross-OS policies, archives, and
//! link targets can never reference:
//! - Windows reserved DOS device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`,
//!   including spaces before extensions, trailing dots/spaces, or Win32 superscript digits `¹`/`²`/`³`).
//! - NTFS Alternate Data Streams (`:` anywhere outside a single Windows drive-letter prefix).
//! - UNC `IPC$` shares (`\\server\IPC$`, `//server/IPC$`, `\\?\UNC\server\IPC$`, including mixed
//!   or repeated slashes) and Win32/NT device namespaces (`\\.\...`, `\??\...`, `\\?\GLOBALROOT`,
//!   and any non-drive, non-UNC `\\?\...` target).

use crate::error::SandboxError;

const fn is_slash(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// Returns `true` if a single path segment names a Windows reserved DOS device.
///
/// Matches ASCII case-insensitively after stripping trailing ASCII spaces and dots from both the
/// full segment and the stem before the first `.` (matching Windows `RtlIsDosDeviceName_U`),
/// while keeping safe near-names (`COM0`, `COM10`, `LPT0`, `LPT10`, `CON1`, `console.txt`,
/// `nullable.rs`) allowed.
pub fn is_windows_reserved_device_segment(segment: &str) -> bool {
    let before_stream = segment.split(':').next().unwrap_or(segment);
    let trimmed = before_stream.trim_end_matches([' ', '.']);
    if trimmed.is_empty() {
        return false;
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches([' ', '.']);
    if stem.is_empty() {
        return false;
    }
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

/// Returns `true` if `bytes` starts with `\\.\` (any slash combination, optional trailing slash)
/// or `\??\` (any slash combination, optional trailing slash).
fn is_device_or_nt_prefix(bytes: &[u8]) -> bool {
    // `\\.\` / `//./` / `\/.\` / `/\./` or exact `\\.`
    if bytes.len() >= 3
        && is_slash(bytes[0])
        && is_slash(bytes[1])
        && bytes[2] == b'.'
        && (bytes.len() == 3 || is_slash(bytes[3]))
    {
        return true;
    }
    // `\??\` / `/??/` / `\??/` / `/??\` or exact `\??`
    if bytes.len() >= 3
        && is_slash(bytes[0])
        && bytes[1] == b'?'
        && bytes[2] == b'?'
        && (bytes.len() == 3 || is_slash(bytes[3]))
    {
        return true;
    }
    false
}

/// If `raw` begins with an extended Win32 prefix (`\\?\`, `//?/`, `\/?\`, etc.), returns the
/// UTF-8 remainder immediately after the 4 ASCII prefix bytes.
fn strip_extended_prefix(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 4
        && is_slash(bytes[0])
        && is_slash(bytes[1])
        && bytes[2] == b'?'
        && is_slash(bytes[3])
    {
        // SAFETY of UTF-8 boundary: first 4 bytes were verified ASCII (`\`|`/` and `?`).
        Some(&raw[4..])
    } else {
        None
    }
}

/// If `rest` begins with `UNC<slash>` (ASCII case-insensitive), returns the remainder after
/// `UNC<slash>` safely without slicing into multi-byte UTF-8 characters.
fn strip_unc_keyword(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    if bytes.len() >= 4
        && bytes
            .get(0..3)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"UNC"))
        && bytes.get(3).is_some_and(|&b| is_slash(b))
    {
        // First 4 bytes are verified ASCII (`U`/`N`/`C` and slash).
        Some(&rest[4..])
    } else {
        None
    }
}

/// Returns `true` if `rest` starts with `GLOBALROOT` (ASCII case-insensitive, at end or followed
/// by a slash), safely on raw bytes.
fn is_globalroot_target(rest: &str) -> bool {
    let bytes = rest.as_bytes();
    bytes
        .get(0..10)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"GLOBALROOT"))
        && (bytes.len() == 10 || bytes.get(10).is_some_and(|&b| is_slash(b)))
}

/// Extracts `(server, share)` from a UNC body (the part after `\\` / `//` / `\\?\UNC\`),
/// skipping repeated slashes so `//server//IPC$` and `\\?\UNC\\server\\IPC$` cannot evade detection.
fn parse_unc_server_and_share_body(body: &str) -> Option<(&str, &str)> {
    let mut parts = body.split(['\\', '/']).filter(|s| !s.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    Some((server, share))
}

fn check_unc_ipc_share(field: &'static str, raw: &str, unc_body: &str) -> Result<(), SandboxError> {
    if let Some((_server, share)) = parse_unc_server_and_share_body(unc_body)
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
    Ok(())
}

/// Reject dangerous cross-OS Windows file link targets and special paths:
/// - Win32/NT device namespaces (`\\.\...`, `\??\...`, `\\?\GLOBALROOT`, non-drive/non-UNC `\\?\...`)
/// - UNC `IPC$` shares (`\\server\IPC$`, `//server/IPC$`, `\\?\UNC\server\IPC$`, mixed/repeated slashes)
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

    let bytes = raw.as_bytes();
    if is_device_or_nt_prefix(bytes) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "Win32 device namespace target is forbidden",
        });
    }

    let after_prefix = if let Some(ext_rest) = strip_extended_prefix(raw) {
        if is_globalroot_target(ext_rest) {
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "Win32 device namespace target is forbidden",
            });
        }
        if let Some(unc_body) = strip_unc_keyword(ext_rest) {
            check_unc_ipc_share(field, raw, unc_body)?;
            unc_body
        } else if crate::policy::is_windows_drive_absolute(ext_rest) {
            ext_rest
        } else {
            // Non-drive, non-UNC `\\?\` targets directly address the Win32 `\??` object namespace.
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "Win32 extended device namespace target is forbidden",
            });
        }
    } else if bytes.len() >= 2 && is_slash(bytes[0]) && is_slash(bytes[1]) {
        // Any 2+ leading slash prefix (including mixed `\/`, `/\`, `///`) is checked for UNC `IPC$`.
        let unc_body = &raw[2..];
        check_unc_ipc_share(field, raw, unc_body)?;
        unc_body
    } else {
        raw
    };

    let after_drive = if crate::policy::is_windows_drive_absolute(after_prefix) {
        &after_prefix[3..]
    } else if after_prefix.len() >= 2
        && after_prefix.as_bytes()[0].is_ascii_alphabetic()
        && after_prefix.as_bytes()[1] == b':'
    {
        // Drive-relative like `C:foo` or `C:CON` — skip only the 2 ASCII drive bytes.
        &after_prefix[2..]
    } else {
        after_prefix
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
