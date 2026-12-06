//! Shared Unix path normalization, symlink canonicalization, and forbidden write-root checks.
//!
//! Compiled on all target platforms so cross-platform Seatbelt and Landlock policy
//! planners can validate Unix paths everywhere. The `getpwuid_r` passwd fallback is
//! enabled on `cfg(unix)` so stripped-environment invocations still protect the
//! invoking user's home directory.

use std::io;
use std::path::{Path, PathBuf};

use crate::error::SandboxError;
use crate::policy::is_unix_absolute;

/// Maximum symlink indirections followed when resolving dangling symlinks.
const MAX_SYMLINK_HOPS: usize = 16;

/// Critical system and top-level Unix roots that must never be granted broad write
/// access via `write_paths` (either directly or through symlink resolution).
const FORBIDDEN_WRITE_ROOTS: &[&str] = &[
    "/",
    "/etc",
    "/usr",
    "/bin",
    "/sbin",
    "/lib",
    "/lib64",
    "/boot",
    "/dev",
    "/proc",
    "/sys",
    "/home",
    "/root",
    "/var",
    // macOS system & top-level roots (also matched when resolving symlinks like `/etc` -> `/private/etc`).
    "/System",
    "/Library",
    "/Applications",
    "/Users",
    "/Volumes",
    "/private",
    "/private/etc",
    "/private/var",
];

/// Lexically normalize a validated Unix absolute path by collapsing redundant
/// slashes and `.` segments.
pub(crate) fn normalize_lexical_unix(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Resolve a symlink target (which may be relative and may contain `..`)
/// against `link_parent`, returning a normalized Unix absolute path.
fn resolve_symlink_target_lexically(link_parent: &Path, target: &Path) -> Option<String> {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        link_parent.join(target)
    };
    let raw = combined.to_str()?;
    if !is_unix_absolute(raw) {
        return None;
    }
    let mut stack: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        Some("/".to_string())
    } else {
        Some(format!("/{}", stack.join("/")))
    }
}

fn is_symlink_loop_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    #[cfg(not(unix))]
    let _ = err;
    false
}

/// Resolve `normalized` to its real canonical path using `std::fs::canonicalize`
/// (`realpath`). When the leaf does not yet exist, walk up to the deepest
/// existing ancestor, canonicalize that ancestor, and re-append the normalized
/// relative tail.
pub(crate) fn canonicalize_unix_path(
    field: &'static str,
    raw: &str,
    normalized: &str,
) -> Result<String, SandboxError> {
    let mut current = PathBuf::from(normalized);

    for _hop in 0..=MAX_SYMLINK_HOPS {
        match std::fs::canonicalize(&current) {
            Ok(canon) => {
                let Some(s) = canon.to_str() else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "canonicalized path must be valid UTF-8",
                    });
                };
                return Ok(normalize_lexical_unix(s));
            }
            Err(err) if is_symlink_loop_error(&err) => {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "symlink loop detected during path canonicalization",
                });
            }
            Err(_) => {}
        }

        // Walk up ancestors until we find either a canonicalizable existing
        // ancestor or a dangling symlink whose target we can follow.
        let mut cursor = current.clone();
        let mut tail: Vec<String> = Vec::new();
        let mut followed_dangling = false;

        loop {
            if let Ok(meta) = std::fs::symlink_metadata(&cursor)
                && meta.file_type().is_symlink()
            {
                let link_target =
                    std::fs::read_link(&cursor).map_err(|_| SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "failed to read symlink target during path canonicalization",
                    })?;
                let raw_parent = cursor.parent().unwrap_or_else(|| Path::new("/"));
                let canonical_parent = match std::fs::canonicalize(raw_parent) {
                    Ok(canon) => canon,
                    Err(err) if is_symlink_loop_error(&err) => {
                        return Err(SandboxError::InvalidPath {
                            field,
                            path: raw.to_string(),
                            reason: "symlink loop detected during path canonicalization",
                        });
                    }
                    Err(_) => raw_parent.to_path_buf(),
                };
                let Some(mut resolved) =
                    resolve_symlink_target_lexically(&canonical_parent, &link_target)
                else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "symlink target must resolve to a valid UTF-8 Unix path",
                    });
                };
                for seg in tail.iter().rev() {
                    if resolved == "/" {
                        resolved.push_str(seg);
                    } else {
                        resolved.push('/');
                        resolved.push_str(seg);
                    }
                }
                current = PathBuf::from(normalize_lexical_unix(&resolved));
                followed_dangling = true;
                break;
            }

            let Some(name) = cursor.file_name() else {
                // Reached root without canonicalizing (e.g. non-Unix host).
                let Some(s) = current.to_str() else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "path must be valid UTF-8",
                    });
                };
                return Ok(normalize_lexical_unix(s));
            };
            let Some(name_str) = name.to_str() else {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "path must be valid UTF-8",
                });
            };
            tail.push(name_str.to_string());

            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent.to_path_buf();

            match std::fs::canonicalize(&cursor) {
                Ok(canon_parent) => {
                    let Some(parent_str) = canon_parent.to_str() else {
                        return Err(SandboxError::InvalidPath {
                            field,
                            path: raw.to_string(),
                            reason: "canonicalized ancestor path must be valid UTF-8",
                        });
                    };
                    let mut rebuilt = normalize_lexical_unix(parent_str);
                    for seg in tail.iter().rev() {
                        if rebuilt == "/" {
                            rebuilt.push_str(seg);
                        } else {
                            rebuilt.push('/');
                            rebuilt.push_str(seg);
                        }
                    }
                    return Ok(normalize_lexical_unix(&rebuilt));
                }
                Err(err) if is_symlink_loop_error(&err) => {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "symlink loop detected during path canonicalization",
                    });
                }
                Err(_) => continue,
            }
        }

        if !followed_dangling {
            break;
        }
    }

    Err(SandboxError::InvalidPath {
        field,
        path: raw.to_string(),
        reason: "exceeded maximum symlink resolution depth",
    })
}

/// Strip the macOS APFS Data volume prefix (`/System/Volumes/Data`) so firmlink-canonicalized
/// paths such as `/System/Volumes/Data/home` map back to `/home`.
fn strip_macos_data_volume(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/System/Volumes/Data")?;
    if rest.is_empty() {
        Some("/")
    } else if rest.starts_with('/') {
        Some(rest)
    } else {
        None
    }
}

/// Pure lexical check against static critical Unix system and top-level roots.
pub(crate) fn is_static_forbidden_write_root(path: &str) -> bool {
    if FORBIDDEN_WRITE_ROOTS.contains(&path) {
        return true;
    }
    if let Some(mapped) = strip_macos_data_volume(path)
        && FORBIDDEN_WRITE_ROOTS.contains(&mapped)
    {
        return true;
    }
    false
}

/// Safely look up `pw_dir` for `uid` via thread-safe `libc::getpwuid_r`.
#[cfg(unix)]
fn passwd_home_for_uid(uid: libc::uid_t) -> Option<String> {
    use std::ffi::CStr;

    const MIN_BUF_LEN: usize = 4096;
    const MAX_INITIAL_BUF_LEN: usize = 64 * 1024;
    const MAX_BUF_LEN: usize = 1024 * 1024;

    // SAFETY: `sysconf(_SC_GETPW_R_SIZE_MAX)` is a standard POSIX query.
    let suggested = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    let mut buf_len = usize::try_from(suggested)
        .ok()
        .filter(|&n| n >= 1024)
        .unwrap_or(MIN_BUF_LEN)
        .clamp(MIN_BUF_LEN, MAX_INITIAL_BUF_LEN);

    loop {
        let mut buf = vec![0u8; buf_len];
        // SAFETY: `libc::passwd` is a plain C struct safe to zero-initialize.
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut result: *mut libc::passwd = std::ptr::null_mut();

        // SAFETY: `pwd` and `buf` are valid writable buffers of length `buf.len()`;
        // `result` receives `&mut pwd` on match or null when absent/errored.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut pwd,
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == 0 {
            if result.is_null() || pwd.pw_dir.is_null() {
                return None;
            }
            // SAFETY: `pwd.pw_dir` points to a NUL-terminated string inside `buf`.
            let cstr = unsafe { CStr::from_ptr(pwd.pw_dir) };
            let home_str = cstr.to_str().ok()?;
            return is_unix_absolute(home_str).then(|| home_str.to_string());
        }
        if rc == libc::ERANGE && buf_len < MAX_BUF_LEN {
            buf_len = (buf_len * 2).min(MAX_BUF_LEN);
            continue;
        }
        return None;
    }
}

/// Collect candidate home directories from both `$HOME` (if set) and the Unix passwd
/// database (`getpwuid_r` for real/effective UID) so stripped-env invocations still
/// protect the user's home directory.
fn candidate_home_dirs() -> Vec<String> {
    let mut homes = Vec::with_capacity(3);
    if let Some(home_os) = std::env::var_os("HOME")
        && let Some(home_str) = home_os.to_str()
        && is_unix_absolute(home_str)
    {
        homes.push(home_str.to_string());
    }
    #[cfg(unix)]
    {
        // SAFETY: `getuid`/`geteuid` are always safe, infallible POSIX queries.
        let uid = unsafe { libc::getuid() };
        let euid = unsafe { libc::geteuid() };
        if let Some(pw_home) = passwd_home_for_uid(uid)
            && !homes.contains(&pw_home)
        {
            homes.push(pw_home);
        }
        if euid != uid
            && let Some(pw_ehome) = passwd_home_for_uid(euid)
            && !homes.contains(&pw_ehome)
        {
            homes.push(pw_ehome);
        }
    }
    homes
}

fn path_matches_candidate(path: &str, candidate: &str) -> bool {
    if path == candidate {
        return true;
    }
    if let Some(mapped_path) = strip_macos_data_volume(path)
        && mapped_path == candidate
    {
        return true;
    }
    if let Some(mapped_cand) = strip_macos_data_volume(candidate) {
        if path == mapped_cand {
            return true;
        }
        if let Some(mapped_path) = strip_macos_data_volume(path)
            && mapped_path == mapped_cand
        {
            return true;
        }
    }
    false
}

fn matches_home_root(path: &str, home_str: &str) -> bool {
    let norm_home = normalize_lexical_unix(home_str);
    if path_matches_candidate(path, &norm_home) {
        return true;
    }
    if let Ok(canon_home) = canonicalize_unix_path("write_paths", home_str, &norm_home)
        && path_matches_candidate(path, &canon_home)
    {
        return true;
    }
    false
}

/// Returns `true` if `path` (assumed lexically normalized) names a forbidden critical
/// Unix system root or the current user's home directory (resolved via `$HOME` and
/// `getpwuid_r` fallback).
pub(crate) fn is_forbidden_write_root(path: &str) -> bool {
    if is_static_forbidden_write_root(path) {
        return true;
    }
    for home_str in candidate_home_dirs() {
        if matches_home_root(path, &home_str) {
            return true;
        }
    }
    false
}

/// Enforce that neither the lexically normalized nor canonicalized target of a Unix
/// `write_paths` entry resolves to a forbidden system or home root.
pub(crate) fn validate_unix_write_path(
    field: &'static str,
    raw: &str,
    normalized: &str,
    canonical: &str,
) -> Result<(), SandboxError> {
    if is_forbidden_write_root(normalized) || is_forbidden_write_root(canonical) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "resolved path targets a forbidden system or home root for write access",
        });
    }
    Ok(())
}

/// Re-validate an already-canonicalized filesystem path (e.g. immediately after
/// `std::fs::canonicalize` in `apply_linux`) against forbidden write roots.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn validate_resolved_write_path(resolved: &Path) -> Result<(), SandboxError> {
    let Some(resolved_str) = resolved.to_str() else {
        return Err(SandboxError::InvalidPath {
            field: "write_paths",
            path: resolved.to_string_lossy().into_owned(),
            reason: "resolved write path must be valid UTF-8",
        });
    };
    if !is_unix_absolute(resolved_str) {
        return Err(SandboxError::InvalidPath {
            field: "write_paths",
            path: resolved_str.to_string(),
            reason: "resolved write path must be a Unix absolute path",
        });
    }
    let normalized = normalize_lexical_unix(resolved_str);
    if is_forbidden_write_root(&normalized) {
        return Err(SandboxError::InvalidPath {
            field: "write_paths",
            path: resolved_str.to_string(),
            reason: "resolved path targets a forbidden system or home root for write access",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn passwd_home_lookup_protects_user_home_but_allows_subdirectories() {
        let uid = unsafe { libc::getuid() };
        let pw_home = passwd_home_for_uid(uid).expect("current uid must have a passwd home dir");
        let norm_home = normalize_lexical_unix(&pw_home);

        assert!(
            is_forbidden_write_root(&norm_home),
            "passwd home {norm_home:?} must be forbidden as a write root"
        );
        assert!(
            validate_resolved_write_path(Path::new(&norm_home)).is_err(),
            "validate_resolved_write_path must reject passwd home {norm_home:?}"
        );

        let subdir = format!("{norm_home}/workspace/project");
        assert!(
            !is_forbidden_write_root(&subdir),
            "subdirectory under home {subdir:?} must remain writable"
        );
        assert!(validate_resolved_write_path(Path::new(&subdir)).is_ok());
    }

    #[test]
    fn validate_resolved_write_path_rejects_all_forbidden_roots_and_allows_subdirs() {
        for forbidden in [
            "/",
            "/etc",
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/boot",
            "/dev",
            "/proc",
            "/sys",
            "/home",
            "/root",
            "/var",
            "/System",
            "/Library",
            "/Applications",
            "/Users",
            "/Volumes",
            "/private",
            "/private/etc",
            "/private/var",
            "/System/Volumes/Data",
            "/System/Volumes/Data/home",
            "/System/Volumes/Data/etc",
        ] {
            assert!(
                matches!(
                    validate_resolved_write_path(Path::new(forbidden)),
                    Err(SandboxError::InvalidPath {
                        field: "write_paths",
                        ..
                    })
                ),
                "expected forbidden root {forbidden:?} to be rejected"
            );
        }

        for allowed in ["/tmp/work", "/private/tmp/work", "/var/folders/demo"] {
            assert!(
                validate_resolved_write_path(Path::new(allowed)).is_ok(),
                "expected subdirectory {allowed:?} to be allowed"
            );
        }
    }
}
