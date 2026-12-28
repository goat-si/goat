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
use std::ffi::OsString;
use std::path::{Path, PathBuf};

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
    if let Some(reason) = crate::windows_paths::remote_or_drive_reason(entry) {
        return Some(reason);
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

    if let Some(reason) = crate::windows_paths::remote_or_drive_reason(raw) {
        return Err(SandboxError::ExecHijackBlocked {
            detail: format!("executable path {raw:?}: {reason}"),
        });
    }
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

/// Parsed direct command invocation separating leading `KEY=VALUE` env assignments from the
/// executable target without misclassifying absolute paths containing `=` (e.g. `/opt/v=2/tool`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDirectExec {
    pub env_assignments: Vec<(String, String)>,
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Returns `true` ONLY when `token` is a strict POSIX environment variable assignment
/// (`^[A-Za-z_][A-Za-z0-9_]*=...`) and NOT a path containing `/` (such as `/opt/app=v2/run`).
pub fn is_posix_env_assignment_token(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    if name.is_empty() || name.contains('/') {
        return false;
    }
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Parse a direct command token slice into optional leading `KEY=VALUE` assignments plus the
/// executable path and arguments.
///
/// Absolute paths containing `=` (such as `/opt/tool=v2/bin/run=fast`) are never misclassified as
/// environment assignments and are returned verbatim as `program`.
pub fn parse_direct_exec_target(tokens: &[&str]) -> Result<ParsedDirectExec, SandboxError> {
    if tokens.is_empty() {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "command invocation must not be empty".to_string(),
        });
    }
    let mut env_assignments = Vec::new();
    let mut idx = 0usize;
    while idx < tokens.len() && is_posix_env_assignment_token(tokens[idx]) {
        if let Some((k, v)) = tokens[idx].split_once('=') {
            env_assignments.push((k.to_owned(), v.to_owned()));
        }
        idx += 1;
    }
    let Some(&prog) = tokens.get(idx) else {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "command contains only environment assignments and no executable".to_string(),
        });
    };
    if prog.is_empty() || prog.contains('\0') {
        return Err(SandboxError::ExecHijackBlocked {
            detail: "target executable must be non-empty and free of NUL bytes".to_string(),
        });
    }
    let args = tokens[idx + 1..].iter().map(|s| (*s).to_owned()).collect();
    Ok(ParsedDirectExec {
        env_assignments,
        program: PathBuf::from(prog),
        args,
    })
}

/// Validated POSIX exec target paired with the exact `argv[0]` to preserve across symlinks
/// (critical for BusyBox multicall applets like `/bin/sh -> /bin/busybox`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedExecTarget {
    pub exec_path: PathBuf,
    pub argv0: OsString,
    pub is_busybox_multicall: bool,
}

/// Validate `program` against POSIX exec-hijacking rules while preserving its original `argv[0]`
/// for BusyBox multicall binaries and supporting absolute paths containing `=`.
pub fn resolve_exec_target_preserving_argv0(
    program: &Path,
    scrubbed_env: &BTreeMap<String, String>,
) -> Result<ResolvedExecTarget, SandboxError> {
    validate_posix_exec_target(program, scrubbed_env)?;

    let argv0 = program.as_os_str().to_os_string();
    let is_busybox_multicall = is_busybox_symlink_target(program);
    Ok(ResolvedExecTarget {
        exec_path: program.to_path_buf(),
        argv0,
        is_busybox_multicall,
    })
}

fn is_busybox_symlink_target(program: &Path) -> bool {
    let Ok(canonical) = std::fs::canonicalize(program) else {
        return false;
    };
    let Some(canon_name) = canonical.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let is_busybox_bin = canon_name.eq_ignore_ascii_case("busybox")
        || canon_name.to_ascii_lowercase().starts_with("busybox-");
    let orig_name = program.file_name().and_then(|s| s.to_str());
    is_busybox_bin && orig_name != Some(canon_name)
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
    fn programs_and_path_entries_on_git_bash_drives_and_windows_shares_are_blocked() {
        let env = |path: &str| BTreeMap::from([("PATH".to_string(), path.to_string())]);
        let blocked = |program: &str, path: &str| {
            matches!(
                validate_posix_exec_target(Path::new(program), &env(path)),
                Err(SandboxError::ExecHijackBlocked { .. })
            )
        };
        assert!(blocked("/proc/cygdrive/c/Windows/tool", "/usr/bin"));
        assert!(blocked("/cygdrive/d/tool", "/usr/bin"));
        assert!(blocked("sh", "/usr/bin:/proc/cygdrive/c/tools"));
        // Two slashes are the same as one on Unix and the start of a server's name on Windows.
        assert_eq!(blocked("//server/share/tool", "/usr/bin"), cfg!(windows));
        assert_eq!(blocked("sh", "//server/share:/usr/bin"), cfg!(windows));
        assert!(!blocked("/usr/bin/env", "/usr/bin"));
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
