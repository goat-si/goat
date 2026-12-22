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
pub(crate) const MAX_SYMLINK_HOPS: usize = 16;

/// Home folders that hold keys: a write root may not be one, contain one, or sit inside one.
pub(crate) const HOME_KEY_STORES: &[&str] = &[".ssh", ".gnupg"];

/// GOAT's data folders in the home (host token, thread store, settings): the same rule as
/// [HOME_KEY_STORES], except for folders strictly inside [GOAT_WORKTREES_DIR], where GOAT-managed
/// worktrees live.
pub(crate) const GOAT_DATA_DIRS: &[&str] = &[".goat2", ".goat2-dev", ".goat2-release"];
pub(crate) const GOAT_WORKTREES_DIR: &str = "worktrees";

/// Critical system and top-level Unix roots that must never be granted broad write
/// access via `write_paths` (either directly or through symlink resolution).
pub(crate) const FORBIDDEN_WRITE_ROOTS: &[&str] = &[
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

pub(crate) fn is_symlink_loop_error(err: &io::Error) -> bool {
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
pub(crate) fn candidate_home_dirs() -> Vec<String> {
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

/// Union of [`candidate_home_dirs`] and any Unix-absolute `HOME` configured in `policy.env.set`.
///
/// Captured before `clear_process_environment()` so macOS Seatbelt credential masking and Linux
/// Bubblewrap credential masking still protect the user's home directory after environment wipe.
pub fn candidate_home_dirs_with_policy(policy: &crate::policy::SandboxPolicy) -> Vec<String> {
    let mut homes = candidate_home_dirs();
    if let Some(policy_home) = policy.env.set.get("HOME")
        && is_unix_absolute(policy_home)
        && !homes.contains(policy_home)
    {
        homes.push(policy_home.clone());
    }
    homes
}

/// `path` and, on macOS, the same path without the `/System/Volumes/Data` firmlink prefix.
fn path_variants(path: &str) -> Vec<&str> {
    let mut variants = vec![path];
    if let Some(mapped) = strip_macos_data_volume(path) {
        variants.push(mapped);
    }
    variants
}

/// True when `ancestor` is `path` or one of its parent folders (both normalized absolute paths).
fn is_same_or_ancestor(ancestor: &str, path: &str) -> bool {
    path == ancestor
        || ancestor == "/"
        || path
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The lexical and canonical forms of `path` (a home or a folder in it).
fn lexical_and_canonical(path: &str) -> Vec<String> {
    let norm = normalize_lexical_unix(path);
    let mut forms = vec![norm.clone()];
    if let Ok(canon) = canonicalize_unix_path("write_paths", path, &norm)
        && canon != norm
    {
        forms.push(canon);
    }
    forms
}

/// True when a write root at `path` would reach the home `home_str` or what it protects: the
/// home itself or a folder containing it, or a key store ([HOME_KEY_STORES]) or GOAT data folder
/// ([GOAT_DATA_DIRS]) itself, a folder containing one, or anything inside one (files included),
/// except folders strictly inside a data folder's [GOAT_WORKTREES_DIR].
fn reaches_protected_home(path: &str, home_str: &str) -> bool {
    let norm_home = normalize_lexical_unix(home_str);
    // A home of `/` (service accounts): every path is inside it, so only its key stores and data
    // folders are protected (`/` itself is a static forbidden root).
    let (mut above, base) = if norm_home == "/" {
        (Vec::new(), "")
    } else {
        (lexical_and_canonical(&norm_home), norm_home.as_str())
    };
    let mut key_stores = Vec::new();
    let mut data_dirs = Vec::new();
    let mut worktrees = Vec::new();
    for dir in HOME_KEY_STORES.iter().chain(GOAT_DATA_DIRS) {
        let forms = lexical_and_canonical(&format!("{base}/{dir}"));
        above.extend(forms.iter().cloned());
        if GOAT_DATA_DIRS.contains(dir) {
            worktrees.extend(forms.iter().map(|f| format!("{f}/{GOAT_WORKTREES_DIR}")));
            data_dirs.extend(forms);
        } else {
            key_stores.extend(forms);
        }
    }
    let variants = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .flat_map(|p| path_variants(p).into_iter().map(str::to_owned))
            .collect()
    };
    let (above, key_stores, data_dirs, worktrees) = (
        variants(&above),
        variants(&key_stores),
        variants(&data_dirs),
        variants(&worktrees),
    );
    path_variants(path).into_iter().any(|candidate| {
        let contains_protected = above.iter().any(|g| is_same_or_ancestor(candidate, g));
        // The worktree exception covers GOAT data folders only, never a key store (one that is a
        // symlink into a worktree stays protected under its real path).
        let in_key_store = key_stores.iter().any(|s| is_same_or_ancestor(s, candidate));
        let in_data_dir = data_dirs.iter().any(|d| is_same_or_ancestor(d, candidate));
        let in_worktrees = worktrees
            .iter()
            .any(|w| candidate != w && is_same_or_ancestor(w, candidate));
        contains_protected || in_key_store || (in_data_dir && !in_worktrees)
    })
}

fn is_forbidden_write_root_for_homes(path: &str, homes: &[String]) -> bool {
    is_static_forbidden_write_root(path)
        || homes.iter().any(|home| reaches_protected_home(path, home))
}

/// Returns `true` if `path` (assumed lexically normalized) names a forbidden critical Unix
/// system root, or would reach the current user's home (resolved via `$HOME` and the
/// `getpwuid_r` fallback): the home or a folder containing it, its key stores and GOAT data
/// folders or a folder containing them, or anything inside a key store.
pub(crate) fn is_forbidden_write_root(path: &str) -> bool {
    is_forbidden_write_root_for_homes(path, &candidate_home_dirs())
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

#[path = "unix_paths_raw.rs"]
mod raw;
#[cfg(target_os = "linux")]
pub(crate) use raw::validate_resolved_write_os_path;
#[cfg(unix)]
pub(crate) use raw::{
    canonicalize_unix_os_path, is_static_forbidden_write_root_bytes, validate_unix_write_os_path,
};
#[cfg(not(unix))]
pub(crate) use raw::{canonicalize_unix_os_path, validate_unix_write_os_path};
pub(crate) use raw::{is_same_or_ancestor_bytes, normalize_lexical_unix_bytes};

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

    /// A write root may sit inside the home, never at or above it or above the folders that hold
    /// keys and GOAT's data, and never inside a key store.
    #[test]
    fn write_roots_never_reach_home_its_key_stores_or_goat_data() {
        let homes = vec!["/data/users/bob".to_string()];
        for refused in [
            "/data",
            "/data/users",
            "/data/users/bob",
            "/data/users/bob/.ssh",
            "/data/users/bob/.ssh/keys",
            "/data/users/bob/.gnupg/private-keys-v1.d",
            "/data/users/bob/.goat2",
            "/data/users/bob/.goat2-dev",
            "/data/users/bob/.goat2-release",
            "/data/users/bob/.goat2/host.json",
            "/data/users/bob/.goat2/state",
            "/data/users/bob/.goat2/worktrees",
            "/data/users/bob/.goat2-dev/worktreesx/lane",
            "/System/Volumes/Data/data/users",
            "/System/Volumes/Data/data/users/bob/.goat2/host.json",
        ] {
            assert!(
                is_forbidden_write_root_for_homes(refused, &homes),
                "{refused} must be refused"
            );
        }
        for allowed in [
            "/data/users/alice",
            "/data/users/bobby",
            "/data/users/bob/projects/app",
            "/data/users/bob/.goat2/worktrees/goat2/lane",
            "/data/users/bob/.goat2-release/worktrees/lane/src/main.rs",
            "/data/users/bob/.sshx",
            "/tmp/work",
        ] {
            assert!(
                !is_forbidden_write_root_for_homes(allowed, &homes),
                "{allowed} must stay allowed"
            );
        }

        // A home of `/` refuses `/` (a static root) and its key stores and data folders, not
        // every path.
        let root_home = vec!["/".to_string()];
        for refused in [
            "/",
            "/.ssh",
            "/.ssh/authorized_keys",
            "/.goat2",
            "/.goat2/host.json",
        ] {
            assert!(
                is_forbidden_write_root_for_homes(refused, &root_home),
                "{refused} must be refused for a home of /"
            );
        }
        assert!(!is_forbidden_write_root_for_homes("/srv/work", &root_home));
        assert!(!is_forbidden_write_root_for_homes(
            "/.goat2/worktrees/lane",
            &root_home
        ));
    }

    /// Symlinks never move a protected folder out of reach: a home reached through a symlink is
    /// protected under its real path, and a key store that is a symlink into a GOAT worktree
    /// keeps its protection (the worktree exception never covers key stores).
    #[cfg(unix)]
    #[test]
    fn symlinked_homes_and_key_stores_keep_their_protection() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap().join("real/bob");
        std::fs::create_dir_all(real.join(".ssh")).unwrap();
        let link = dir.path().join("homes");
        std::os::unix::fs::symlink(real.parent().unwrap(), &link).unwrap();
        let linked_home = vec![link.join("bob").to_str().unwrap().to_owned()];
        let real_str = real.to_str().unwrap();
        for refused in [
            real.parent().unwrap().to_str().unwrap().to_owned(),
            format!("{real_str}/.ssh"),
            format!("{real_str}/.ssh/sub"),
        ] {
            assert!(
                is_forbidden_write_root_for_homes(&refused, &linked_home),
                "{refused} must be refused for a symlinked home"
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("bob");
        let keys = home.join(".goat2/worktrees/project/keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::os::unix::fs::symlink(&keys, home.join(".ssh")).unwrap();
        let homes = vec![home.to_str().unwrap().to_owned()];
        for refused in [keys.clone(), keys.join("authorized_keys")] {
            assert!(
                is_forbidden_write_root_for_homes(refused.to_str().unwrap(), &homes),
                "{} is the key store and must be refused",
                refused.display()
            );
        }
        assert!(!is_forbidden_write_root_for_homes(
            home.join(".goat2/worktrees/project/src").to_str().unwrap(),
            &homes
        ));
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
