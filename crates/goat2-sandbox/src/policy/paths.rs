//! Path and network allowlist validation helpers for [`super::SandboxPolicy`].

use std::net::IpAddr;
use std::path::{Component, Path};

use crate::error::SandboxError;

/// A host name, an IP address, or "*." and a name of at least two labels, which stands for every name
/// below that one.
pub(crate) fn validate_allowlist_host(host: &str) -> Result<(), SandboxError> {
    if let Some(parent) = host.strip_prefix("*.") {
        if !parent.contains('.') || parent.parse::<IpAddr>().is_ok() {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: a wildcard needs a name of at least two labels"
            )));
        }
        return validate_plain_host(parent);
    }
    validate_plain_host(host)
}

fn validate_plain_host(host: &str) -> Result<(), SandboxError> {
    if host.is_empty() || host.len() > 253 {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: length must be 1..=253"
        )));
    }
    if host
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b.is_ascii_whitespace())
    {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: contains control or whitespace characters"
        )));
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(());
    }
    if host.starts_with('.') || host.ends_with('.') {
        return Err(SandboxError::InvalidNetworkPolicy(format!(
            "invalid allowlist host {host:?}: leading or trailing dot is forbidden"
        )));
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: invalid DNS label length"
            )));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: DNS label must not start or end with '-'"
            )));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(SandboxError::InvalidNetworkPolicy(format!(
                "invalid allowlist host {host:?}: contains forbidden characters"
            )));
        }
    }
    Ok(())
}

/// Checks whether a string represents a Windows drive-qualified absolute path
/// such as `C:\work` or `C:/work`.
pub(crate) fn is_windows_drive_absolute(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// The drive path in "raw", without the prefix `\\?\${B} that Windows gives resolved paths.
pub(crate) fn windows_drive_path(raw: &str) -> Option<&str> {
    let plain = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    is_windows_drive_absolute(plain).then_some(plain)
}

/// Checks whether a string represents a Unix absolute path (leading `/`).
pub(crate) fn is_unix_absolute(raw: &str) -> bool {
    raw.starts_with('/')
}

pub(super) fn validate_policy_path(
    field: &'static str,
    path: &Path,
    reject_root: bool,
) -> Result<(), SandboxError> {
    let Some(raw) = path.to_str() else {
        #[cfg(unix)]
        {
            return validate_raw_unix_policy_path(field, path, reject_root);
        }
        #[cfg(not(unix))]
        {
            return Err(SandboxError::InvalidPath {
                field,
                path: path.to_string_lossy().into_owned(),
                reason: "path must be valid UTF-8",
            });
        }
    };

    if raw.is_empty() {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not be empty",
        });
    }

    if raw.contains('\0') {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain NUL bytes",
        });
    }

    if contains_invisible_or_bidi_control(raw) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path contains invisible or bidirectional Unicode control characters",
        });
    }

    // Cross-OS check rejecting dangerous Windows device names, NTFS ADS (`:`), Win32 device
    // namespaces (`\\.\`), and UNC `IPC$` targets regardless of the host OS.
    crate::windows_paths::validate_windows_file_link_target(field, raw)?;

    let is_unix = is_unix_absolute(raw);
    let drive_path = windows_drive_path(raw);
    if !is_unix && drive_path.is_none() {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must be absolute",
        });
    }
    // Behind the prefix Windows takes names as they are. Without it they would mean another file.
    if let Some(plain) = drive_path.filter(|plain| plain.len() < raw.len())
        && (plain.contains('/') || plain.split('\\').any(|name| name.ends_with(['.', ' '])))
    {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "a path with the prefix \\\\?\\ needs backslashes and no name that ends with a dot or a blank",
        });
    }

    // Reject parent-directory traversal both via `std::path::Component` and
    // cross-platform separator splitting so Windows paths are checked on Unix
    // and Unix paths are checked on Windows.
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }
    let remainder = drive_path.map_or(&raw[1..], |plain| &plain[3..]);
    if remainder.split(['/', '\\']).any(|seg| seg == "..") {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }

    if reject_root {
        let has_non_trivial_segment = remainder
            .split(['/', '\\'])
            .any(|seg| !seg.is_empty() && seg != ".");
        if !has_non_trivial_segment {
            return Err(SandboxError::InvalidPath {
                field,
                path: raw.to_string(),
                reason: "filesystem or drive root is forbidden for write access",
            });
        }
        if is_unix {
            let normalized = crate::unix_paths::normalize_lexical_unix(raw);
            if crate::unix_paths::is_static_forbidden_write_root(&normalized) {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "system or top-level root is forbidden for write access",
                });
            }
        }
    }

    Ok(())
}

fn contains_invisible_or_bidi_control(path: &str) -> bool {
    path.chars().any(|c| {
        matches!(
            c,
            '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{feff}'
        )
    })
}

/// Validate a non-UTF-8 Unix raw-byte path (`OsStrExt::as_bytes`) without lossy UTF-8 conversion.
///
/// Platforms that require UTF-8 (macOS SBPL, Windows Win32/ACL, Linux Landlock) continue to
/// enforce UTF-8 in their own planners; Linux Bubblewrap consumes raw `OsString` paths directly.
#[cfg(unix)]
fn validate_raw_unix_policy_path(
    field: &'static str,
    path: &Path,
    reject_root: bool,
) -> Result<(), SandboxError> {
    use std::os::unix::ffi::OsStrExt;

    let bytes = path.as_os_str().as_bytes();
    let diag_path = || format!("<non-utf8-unix-path len={}>", bytes.len());

    if bytes.is_empty() {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(),
            reason: "path must not be empty",
        });
    }
    if bytes.contains(&0) {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(),
            reason: "path must not contain NUL bytes",
        });
    }
    if bytes[0] != b'/' {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(),
            reason: "path must be absolute",
        });
    }
    if path.components().any(|c| matches!(c, Component::ParentDir))
        || bytes[1..]
            .split(|&b| b == b'/' || b == b'\\')
            .any(|seg| seg == b"..")
    {
        return Err(SandboxError::InvalidPath {
            field,
            path: diag_path(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }
    if reject_root {
        let has_non_trivial = bytes[1..]
            .split(|&b| b == b'/' || b == b'\\')
            .any(|seg| !seg.is_empty() && seg != b".");
        if !has_non_trivial {
            return Err(SandboxError::InvalidPath {
                field,
                path: diag_path(),
                reason: "filesystem or drive root is forbidden for write access",
            });
        }
        let normalized = crate::unix_paths::normalize_lexical_unix_bytes(bytes);
        if crate::unix_paths::is_static_forbidden_write_root_bytes(&normalized) {
            return Err(SandboxError::InvalidPath {
                field,
                path: diag_path(),
                reason: "system or top-level root is forbidden for write access",
            });
        }
    }
    Ok(())
}
