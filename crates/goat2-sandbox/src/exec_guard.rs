//! POSIX exec hijacking guard (`PATH` and relative executable validation).
//!
//! Defends against CWD / relative-`PATH` / world-writable-`PATH` binary hijacking:
//! - Empty `PATH` entries (leading `:`, trailing `:`, `::`) mean `.` under POSIX `execvp`.
//! - Relative `PATH` entries (`.`, `./bin`, `scripts`, `../bin`) let an untrusted checkout supply
//!   shadowed binaries (`git`, `sh`, `node`, `cargo`).
//! - Relative program paths (`./tool`, `../tool`, `bin/tool`) can execute untrusted binaries from
//!   an arbitrary working directory.
//! - On Unix, world-writable directories in `PATH` (mode `0o002` without sticky bit, or `/tmp` /
//!   `/var/tmp` / `/dev/shm`) allow another local user or writable temp drop to hijack bare command
//!   resolution.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::SandboxError;

/// World-writable scratch roots that must never appear in a sanitized POSIX `PATH`.
const UNSAFE_POSIX_PATH_DIRS: &[&str] = &[
    "/tmp",
    "/private/tmp",
    "/var/tmp",
    "/private/var/tmp",
    "/dev/shm",
];

/// Returns `Some(reason)` if a single POSIX `PATH` segment is unsafe for executable lookup.
pub fn unsafe_posix_path_entry_reason(entry: &str) -> Option<&'static str> {
    if entry.is_empty() {
        return Some("empty PATH entry resolves to current working directory");
    }
    if entry.contains('\0') {
        return Some("PATH entry contains NUL byte");
    }
    if !entry.starts_with('/') {
        return Some("relative PATH entry is forbidden (POSIX exec hijacking risk)");
    }
    if entry.split('/').any(|seg| seg == "..") {
        return Some("PATH entry contains parent-directory traversal (`..`)");
    }
    let normalized = crate::unix_paths::normalize_lexical_unix(entry);
    if UNSAFE_POSIX_PATH_DIRS
        .iter()
        .any(|bad| normalized == *bad || normalized.starts_with(&format!("{bad}/")))
    {
        return Some("temporary/world-writable directory is forbidden in PATH");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Ok(meta) = std::fs::metadata(&normalized) {
            let mode = meta.mode();
            // Reject world-writable directories (o+w, whether sticky or not) in PATH.
            if (mode & 0o002) != 0 {
                return Some("world-writable directory is forbidden in PATH");
            }
        }
    }
    None
}

/// Validate a POSIX `PATH` environment variable fail-closed.
///
/// Rejects empty `PATH`, empty segments (`:a`, `a:`, `a::b`), relative entries (`.`, `bin`),
/// traversal (`..`), and temp/world-writable directories.
pub fn validate_posix_path_env(raw_path: &str) -> Result<(), SandboxError> {
    if raw_path.is_empty() {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "PATH must not be empty".to_string(),
        });
    }
    for entry in raw_path.split(':') {
        if let Some(reason) = unsafe_posix_path_entry_reason(entry) {
            return Err(SandboxError::ExecHijackBlocked {
                detail: format!("unsafe PATH entry {entry:?}: {reason}"),
            });
        }
    }
    Ok(())
}

/// Sanitize a POSIX `PATH` string by removing unsafe entries (empty, relative, `..`, temp/world-writable).
///
/// Fails closed if no safe absolute `PATH` entries remain.
pub fn sanitize_posix_path_env(raw_path: &str) -> Result<String, SandboxError> {
    let mut safe: Vec<&str> = Vec::new();
    for entry in raw_path.split(':') {
        if unsafe_posix_path_entry_reason(entry).is_none() && !safe.contains(&entry) {
            safe.push(entry);
        }
    }
    if safe.is_empty() {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "no safe absolute directories remain in PATH after sanitization".to_string(),
        });
    }
    Ok(safe.join(":"))
}

/// Validate a POSIX executable target and scrubbed environment before `exec`.
///
/// Security invariants:
/// 1. `program` must be non-empty, valid UTF-8, and free of NUL bytes.
/// 2. Relative paths containing `/` (such as `./sh`, `../bin/tool`, `bin/tool`) are strictly
///    rejected so untrusted working directories cannot hijack execution.
/// 3. Absolute paths containing `..` traversal are rejected.
/// 4. If `program` is a bare name (no `/`), `scrubbed_env` MUST contain a validated safe `PATH`
///    (and if `PATH` is present for an absolute `program`, it is still validated so child shells
///    never inherit a hijacked `PATH`).
pub fn validate_posix_exec_target(
    program: &Path,
    scrubbed_env: &BTreeMap<String, String>,
) -> Result<(), SandboxError> {
    let Some(raw) = program.to_str() else {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "target executable path must be valid UTF-8".to_string(),
        });
    };
    if raw.is_empty() {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "target executable path must not be empty".to_string(),
        });
    }
    if raw.contains('\0') {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "target executable path must not contain NUL bytes".to_string(),
        });
    }

    let is_absolute = raw.starts_with('/');
    let has_slash = raw.contains('/');

    if has_slash && !is_absolute {
        return Err(SandboxError::ExecHijackBlocked {
            detail: format!("relative executable path {raw:?} is forbidden (POSIX exec hijacking)"),
        });
    }
    if raw.split('/').any(|seg| seg == "..") {
        return Err(SandboxError::ExecHijackBlocked {
            detail: format!("executable path {raw:?} must not contain `..` traversal"),
        });
    }
    if raw == "." || raw == ".." {
        return Err(SandboxError::ExecHijackBlocked {
            detail: format!("relative executable name {raw:?} is forbidden"),
        });
    }

    match scrubbed_env.get("PATH") {
        Some(path_val) => validate_posix_path_env(path_val)?,
        None if !is_absolute => {
            return Err(SandboxError::ExecHijackBlocked {
                detail: format!(
                    "bare executable {raw:?} requires an explicit safe PATH in scrubbed environment"
                ),
            });
        }
        None => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_relative_traversal_and_tmp_path_entries() {
        for bad in [
            "",
            ":/usr/bin",
            "/usr/bin:",
            "/usr/bin::/bin",
            ".:/usr/bin",
            "./bin:/usr/bin",
            "bin:/usr/bin",
            "/usr/bin:/usr/../bin",
            "/tmp:/usr/bin",
            "/var/tmp:/usr/bin",
            "/private/tmp/drop:/usr/bin",
            "/dev/shm:/usr/bin",
        ] {
            assert!(
                matches!(
                    validate_posix_path_env(bad),
                    Err(SandboxError::ExecHijackBlocked { .. })
                ),
                "PATH {bad:?} must be rejected"
            );
        }

        // The runner may grant all users write access to /usr/local/bin.
        validate_posix_path_env("/usr/bin:/bin").unwrap();
    }

    #[test]
    fn sanitize_posix_path_strips_unsafe_entries_and_fails_closed_when_empty() {
        assert_eq!(
            sanitize_posix_path_env(".:/tmp::/usr/bin:./local:/bin:/usr/bin").unwrap(),
            "/usr/bin:/bin"
        );
        assert!(matches!(
            sanitize_posix_path_env(".:./bin:/tmp::"),
            Err(SandboxError::ExecHijackBlocked { .. })
        ));
    }

    #[test]
    fn validate_posix_exec_target_blocks_relative_exec_and_hijacked_path() {
        let safe_env = BTreeMap::from([("PATH".to_string(), "/usr/bin:/bin".to_string())]);
        let hijacked_env = BTreeMap::from([("PATH".to_string(), ".:/usr/bin:/bin".to_string())]);
        let empty_env = BTreeMap::new();

        // Safe absolute and bare targets with clean PATH pass.
        assert!(validate_posix_exec_target(Path::new("/bin/sh"), &safe_env).is_ok());
        assert!(validate_posix_exec_target(Path::new("/bin/sh"), &empty_env).is_ok());
        assert!(validate_posix_exec_target(Path::new("sh"), &safe_env).is_ok());

        // Relative exec targets fail closed even with a clean PATH.
        for bad_prog in [
            "./sh",
            "../bin/sh",
            "bin/sh",
            ".",
            "..",
            "",
            "/usr/../bin/sh",
        ] {
            assert!(
                matches!(
                    validate_posix_exec_target(Path::new(bad_prog), &safe_env),
                    Err(SandboxError::ExecHijackBlocked { .. })
                ),
                "program {bad_prog:?} must be blocked"
            );
        }

        // Bare target without PATH or with hijacked PATH fails closed.
        assert!(matches!(
            validate_posix_exec_target(Path::new("sh"), &empty_env),
            Err(SandboxError::ExecHijackBlocked { .. })
        ));
        assert!(matches!(
            validate_posix_exec_target(Path::new("sh"), &hijacked_env),
            Err(SandboxError::ExecHijackBlocked { .. })
        ));
        // Absolute target with hijacked PATH also fails closed so child shells never inherit it.
        assert!(matches!(
            validate_posix_exec_target(Path::new("/bin/sh"), &hijacked_env),
            Err(SandboxError::ExecHijackBlocked { .. })
        ));
    }
}
