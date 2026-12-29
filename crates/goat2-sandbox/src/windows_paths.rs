//! Reject Windows device namespaces, DOS devices (including superscript digits), alternate streams
//! outside a drive prefix, shares and Git Bash drive aliases on every OS. Git Bash can expose a
//! whole drive under `/proc/cygdrive` or `/cygdrive`.
//! Reject UNC paths including mixed or repeated slashes before lookup can send NTLM credentials. On
//! Windows `crate::windows_links` also checks drives and links for hidden shares.

use crate::error::SandboxError;

const fn is_slash(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// Match DOS devices ASCII case-insensitively like `RtlIsDosDeviceName_U`. Trim trailing spaces and
/// dots from both segment and stem, leaving near matches like `COM10` valid.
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

/// Match `\\.\` or `\??\` with mixed separators and optional final slash.
fn is_device_or_nt_prefix(bytes: &[u8]) -> bool {
    if bytes.len() >= 3
        && is_slash(bytes[0])
        && is_slash(bytes[1])
        && bytes[2] == b'.'
        && (bytes.len() == 3 || is_slash(bytes[3]))
    {
        return true;
    }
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

/// Strip the four ASCII bytes of an extended Win32 prefix, accepting mixed slashes.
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

/// Strip ASCII `UNC` and a slash case-insensitively at a UTF-8 boundary.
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

/// Match `GLOBALROOT` case-insensitively at a component boundary.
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

/// Reject Git Bash drives everywhere. On Windows also reject shares and redirects before lookup.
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

/// Reject device namespaces, shares, Git Bash drives, alternate streams and reserved DOS names on
/// every OS. Windows also walks each component locally from the process CWD for relative paths,
/// refusing remote or indeterminate drives and links without contacting a server.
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

/// Whether [`validate_windows_file_link_target`] rejects `raw`.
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
