//! Cross-OS validation rejecting dangerous Windows file link targets and special paths.
//!
//! Enforced identically on Linux, macOS, and Windows so cross-OS policies, archives, and
//! link targets can never reference:
//! - Windows reserved DOS device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`,
//!   including spaces before extensions, trailing dots/spaces, or Win32 superscript digits `¹`/`²`/`³`).
//! - NTFS Alternate Data Streams (`:` anywhere outside a single Windows drive-letter prefix).
//! - Network shares (`\\server\share`, `//server/share`, `\\?\UNC\server\share`, including mixed or repeated
//!   slashes and `IPC$`). Windows signs in to the server with the user's NTLM credentials as soon as such a path is
//!   looked up, so it has to be refused before anything touches it.
//! - Drives as Git Bash names them (`/proc/cygdrive/c`, `/cygdrive/c`): a Windows program reads that text as a folder,
//!   so no other check sees that a whole drive is behind it.
//! - Win32/NT device namespaces (`\\.\...`, `\??\...`, `\\?\GLOBALROOT`,
//!   and any non-drive, non-UNC `\\?\...` target).
//!
//! On Windows the same checks then ask where the path leads (crate::windows_links), because a link in it or its drive can
//! stand for a share as well.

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

const NETWORK_SHARE: &str = "a network share is forbidden: looking it up signs in to its server";
const GIT_BASH_DRIVE: &str = "a Git Bash drive path (/proc/cygdrive/<drive>) is forbidden";

/// Whether "raw" names a server. Any two leading slashes do on Windows, also "\\?\UNC\".
fn is_network_share(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let server = match strip_extended_prefix(raw) {
        Some(rest) => strip_unc_keyword(rest),
        None if bytes.len() > 2 && is_slash(bytes[0]) && is_slash(bytes[1]) => Some(&raw[2..]),
        None => None,
    };
    server.is_some_and(|server| server.bytes().any(|byte| !is_slash(byte)))
}

/// Whether Git Bash finds a drive, or the list of them, at "raw". "." and ".." are taken out first. A relative path that
/// climbs out of the folder it starts in may end up anywhere, so it counts as one from the root.
fn is_git_bash_drive(raw: &str) -> bool {
    let mut from_root = raw.as_bytes().first().is_some_and(|&byte| is_slash(byte));
    let mut names: Vec<&str> = Vec::new();
    for name in raw.split(['/', '\\']) {
        match name {
            "" | "." => {}
            ".." => from_root |= names.pop().is_none(),
            _ => names.push(name),
        }
    }
    if !from_root {
        return false;
    }
    let is =
        |name: Option<&&str>, wanted: &str| name.is_some_and(|n| n.eq_ignore_ascii_case(wanted));
    let mut names = names.as_slice();
    // /proc/<process>/root is the root again.
    while is(names.first(), "proc") && is(names.get(2), "root") {
        names = &names[3..];
    }
    is(names.first(), "cygdrive") || (is(names.first(), "proc") && is(names.get(1), "cygdrive"))
}

/// Why this path must not be used on this computer before anything looks it up: a share (only Windows gives two
/// leading slashes that meaning), a Git Bash drive, or on Windows a path that leads to a share.
pub(crate) fn remote_or_drive_reason(raw: &str) -> Option<&'static str> {
    if is_git_bash_drive(raw) {
        return Some(GIT_BASH_DRIVE);
    }
    #[cfg(windows)]
    {
        if is_network_share(raw) {
            return Some(NETWORK_SHARE);
        }
        crate::windows_links::refusal(crate::windows_links::PROGRAM, raw)
    }
    #[cfg(not(windows))]
    None
}

/// Whether a look at "path" stays on this computer. Only Windows has paths that do not say so.
pub(crate) fn stays_here(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        use crate::windows_links::{Leads, resolve};
        matches!(resolve(path), Ok(Leads::Here(_) | Leads::Missing(_)))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        true
    }
}

/// Reject dangerous cross-OS Windows file link targets and special paths:
/// - Win32/NT device namespaces (`\\.\...`, `\??\...`, `\\?\GLOBALROOT`, non-drive/non-UNC `\\?\...`)
/// - Network shares (`\\server\share`, `//server/share`, `\\?\UNC\server\share`, mixed/repeated slashes)
/// - Git Bash drives (`/proc/cygdrive/c`, `/cygdrive/c`)
/// - NTFS Alternate Data Streams (`:` anywhere outside a valid drive-letter prefix)
/// - Windows reserved DOS device names (`CON`, `NUL`, `PRN`, `AUX`, `COM1`-`COM9`, `LPT1`-`LPT9`)
///
/// On Windows a path that passes is also followed, one name at a time, and refused when a link in it or its drive leads
/// to another computer, or when nobody can tell. That reads this computer's disk and contacts no other one. A relative
/// path counts from the folder of this process, as it does for every program that opens it.
pub fn validate_windows_file_link_target(
    field: &'static str,
    raw: &str,
) -> Result<(), SandboxError> {
    validate_text(field, raw)?;
    #[cfg(windows)]
    if let Some(reason) = crate::windows_links::refusal(field, raw) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason,
        });
    }
    Ok(())
}

/// The part that reads the text alone, the same on every system.
fn validate_text(field: &'static str, raw: &str) -> Result<(), SandboxError> {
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
    let refused = if is_network_share(raw) {
        Some(NETWORK_SHARE)
    } else if is_git_bash_drive(raw) {
        Some(GIT_BASH_DRIVE)
    } else {
        None
    };
    if let Some(reason) = refused {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason,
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
        if crate::policy::is_windows_drive_absolute(ext_rest) {
            ext_rest
        } else {
            // Other `\\?\` targets directly address the Win32 `\??` object namespace.
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "Win32 extended device namespace target is forbidden",
            });
        }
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

/// Only a failed probe of a drive root may discard a grant. A denied file is
/// never evidence that an entire volume is locked.
#[cfg(any(windows, test))]
pub(crate) fn unavailable_volume(code: u32) -> bool {
    matches!(code, 5 | 0x80310000) // ERROR_ACCESS_DENIED, FVE_E_LOCKED_VOLUME
}

#[cfg(windows)]
pub(crate) fn skip_locked_grants(policy: &mut crate::policy::SandboxPolicy) {
    use std::path::PathBuf;
    let mut skip = std::collections::BTreeMap::new();
    let mut available = |path: &PathBuf| {
        let Some(root) = path.ancestors().last().filter(|p| p.is_absolute()) else {
            return true;
        };
        !*skip.entry(root.to_owned()).or_insert_with(|| {
            std::fs::metadata(root).is_err_and(|e| {
                e.raw_os_error()
                    .is_some_and(|code| unavailable_volume(code as u32))
            })
        })
    };
    policy.read_paths.retain(&mut available);
    policy.write_paths.retain(&mut available);
    policy.scratch_paths.retain(&mut available);
}

#[cfg(any(windows, test))]
pub(crate) fn retry_acl(mut write: impl FnMut() -> u32) -> u32 {
    for delay in [5, 15, 45] {
        let status = write();
        if status != 32 {
            return status;
        } // ERROR_SHARING_VIOLATION
        std::thread::sleep(std::time::Duration::from_millis(delay));
    }
    write()
}

#[cfg(any(windows, test))]
pub(crate) fn desktop_path(station: Option<&str>, name: &str) -> Option<String> {
    station
        .filter(|s| !s.is_empty())
        .map(|s| format!("{s}\\{name}"))
}

#[test]
fn volume_and_acl_errors_are_scoped_and_bounded() {
    assert!(unavailable_volume(0x80310000));
    assert!(unavailable_volume(5));
    assert!(!unavailable_volume(32));
    let mut calls = 0;
    assert_eq!(
        retry_acl(|| {
            calls += 1;
            if calls < 3 { 32 } else { 0 }
        }),
        0
    );
    assert_eq!(calls, 3);
    calls = 0;
    assert_eq!(
        retry_acl(|| {
            calls += 1;
            32
        }),
        32
    );
    assert_eq!(calls, 4);
    calls = 0;
    assert_eq!(
        retry_acl(|| {
            calls += 1;
            5
        }),
        5
    );
    assert_eq!(calls, 1);
}

#[test]
fn desktop_uses_current_station_or_inheritance() {
    assert_eq!(
        desktop_path(Some("Service-1"), "app"),
        Some("Service-1\\app".to_string())
    );
    assert_eq!(desktop_path(None, "app"), None);
}
