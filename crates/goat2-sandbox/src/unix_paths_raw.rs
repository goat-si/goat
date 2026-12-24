//! Raw-byte (`OsStrExt::as_bytes`) Unix path normalization, canonicalization, and protected-root
//! validation so Linux Bubblewrap can pass raw `OsString` mount paths without `to_string_lossy()`.

#[cfg(unix)]
use std::path::{Path, PathBuf};

#[cfg(unix)]
use crate::error::SandboxError;
#[cfg(unix)]
use crate::policy::is_unix_absolute;
#[cfg(unix)]
use crate::unix_paths::{
    FORBIDDEN_WRITE_ROOTS, GOAT_DATA_DIRS, GOAT_WORKTREES_DIR, HOME_KEY_STORES, MAX_SYMLINK_HOPS,
    candidate_home_dirs, is_symlink_loop_error, normalize_lexical_unix,
};

/// Lexically normalize a raw Unix byte path (collapsing redundant `/` and `.` segments) without
/// lossy UTF-8 conversion.
pub(crate) fn normalize_lexical_unix_bytes(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len().max(1));
    for seg in raw.split(|&b| b == b'/') {
        if seg.is_empty() || seg == b"." {
            continue;
        }
        out.push(b'/');
        out.extend_from_slice(seg);
    }
    if out.is_empty() {
        out.push(b'/');
    }
    out
}

/// Returns `true` when `candidate` is identical to or strictly beneath `ancestor` (raw Unix bytes).
pub(crate) fn is_same_or_ancestor_bytes(ancestor: &[u8], candidate: &[u8]) -> bool {
    ancestor == candidate
        || ancestor == b"/"
        || candidate
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with(b"/"))
}

/// Returns `true` when normalized Unix byte path matches a static forbidden write root.
#[cfg(unix)]
pub(crate) fn is_static_forbidden_write_root_bytes(normalized: &[u8]) -> bool {
    FORBIDDEN_WRITE_ROOTS
        .iter()
        .any(|&root| root.as_bytes() == normalized)
}

#[cfg(unix)]
fn unix_path_variants_bytes(path: &[u8]) -> Vec<&[u8]> {
    let mut out = vec![path];
    if let Some(rest) = path.strip_prefix(b"/System/Volumes/Data") {
        if rest.is_empty() {
            out.push(b"/");
        } else if rest.starts_with(b"/") {
            out.push(rest);
        }
    }
    if let Some(rest) = path.strip_prefix(b"/private")
        && (matches!(rest, b"/var" | b"/tmp" | b"/etc")
            || path.starts_with(b"/private/var/")
            || path.starts_with(b"/private/tmp/")
            || path.starts_with(b"/private/etc/"))
    {
        out.push(rest);
    }
    out
}

#[cfg(unix)]
fn reaches_protected_home_bytes(path: &[u8], home: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let norm_home = normalize_lexical_unix(home);
    if norm_home == "/" {
        return false;
    }
    let home_bytes = norm_home.as_bytes();
    let mut above: Vec<Vec<u8>> = vec![home_bytes.to_vec()];
    let mut key_stores: Vec<Vec<u8>> = Vec::new();
    let mut data_dirs: Vec<Vec<u8>> = Vec::new();
    let mut worktrees: Vec<Vec<u8>> = Vec::new();

    for &name in HOME_KEY_STORES {
        let mut p = Vec::with_capacity(home_bytes.len() + 1 + name.len());
        p.extend_from_slice(home_bytes);
        p.push(b'/');
        p.extend_from_slice(name.as_bytes());
        if let Ok(canon) = std::fs::canonicalize(Path::new(OsStr::from_bytes(&p))) {
            let cb = normalize_lexical_unix_bytes(canon.as_os_str().as_bytes());
            above.push(cb.clone());
            key_stores.push(cb);
        }
        above.push(p.clone());
        key_stores.push(p);
    }
    for &name in GOAT_DATA_DIRS {
        let mut d = Vec::with_capacity(home_bytes.len() + 1 + name.len());
        d.extend_from_slice(home_bytes);
        d.push(b'/');
        d.extend_from_slice(name.as_bytes());
        let mut wt = d.clone();
        wt.push(b'/');
        wt.extend_from_slice(GOAT_WORKTREES_DIR.as_bytes());
        if let Ok(canon) = std::fs::canonicalize(Path::new(OsStr::from_bytes(&d))) {
            let cb = normalize_lexical_unix_bytes(canon.as_os_str().as_bytes());
            let mut cwt = cb.clone();
            cwt.push(b'/');
            cwt.extend_from_slice(GOAT_WORKTREES_DIR.as_bytes());
            above.push(cb.clone());
            data_dirs.push(cb);
            worktrees.push(cwt);
        }
        above.push(d.clone());
        data_dirs.push(d);
        worktrees.push(wt);
    }

    unix_path_variants_bytes(path).into_iter().any(|candidate| {
        let contains_protected = above
            .iter()
            .any(|g| is_same_or_ancestor_bytes(candidate, g));
        let in_key_store = key_stores
            .iter()
            .any(|s| is_same_or_ancestor_bytes(s, candidate));
        let in_data_dir = data_dirs
            .iter()
            .any(|d| is_same_or_ancestor_bytes(d, candidate));
        let in_worktrees = worktrees
            .iter()
            .any(|w| candidate != w.as_slice() && is_same_or_ancestor_bytes(w, candidate));
        contains_protected || in_key_store || (in_data_dir && !in_worktrees)
    })
}

/// Raw-byte Unix canonicalization with deepest-existing-ancestor and dangling-symlink resolution,
/// preserving non-UTF-8 OS bytes with zero `to_string_lossy()`.
#[cfg(unix)]
pub(crate) fn canonicalize_unix_os_path(
    field: &'static str,
    normalized: &Path,
) -> Result<PathBuf, SandboxError> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let diag = |p: &Path| {
        p.to_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("<non-utf8-unix-path len={}>", p.as_os_str().len()))
    };
    let mut current = PathBuf::from(OsStr::from_bytes(&normalize_lexical_unix_bytes(
        normalized.as_os_str().as_bytes(),
    )));

    for _hop in 0..=MAX_SYMLINK_HOPS {
        match std::fs::canonicalize(&current) {
            Ok(canon) => {
                let norm = normalize_lexical_unix_bytes(canon.as_os_str().as_bytes());
                return Ok(PathBuf::from(OsStr::from_bytes(&norm)));
            }
            Err(err) if is_symlink_loop_error(&err) => {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: diag(normalized),
                    reason: "symlink loop detected during path canonicalization",
                });
            }
            Err(_) => {}
        }

        let mut cursor = current.clone();
        let mut tail: Vec<Vec<u8>> = Vec::new();
        let mut followed_dangling = false;

        loop {
            if let Ok(meta) = std::fs::symlink_metadata(&cursor)
                && meta.file_type().is_symlink()
            {
                let link_target =
                    std::fs::read_link(&cursor).map_err(|_| SandboxError::InvalidPath {
                        field,
                        path: diag(normalized),
                        reason: "failed to read symlink target during path canonicalization",
                    })?;
                let raw_parent = cursor.parent().unwrap_or_else(|| Path::new("/"));
                let canonical_parent = match std::fs::canonicalize(raw_parent) {
                    Ok(canon) => canon,
                    Err(err) if is_symlink_loop_error(&err) => {
                        return Err(SandboxError::InvalidPath {
                            field,
                            path: diag(normalized),
                            reason: "symlink loop detected during path canonicalization",
                        });
                    }
                    Err(_) => raw_parent.to_path_buf(),
                };
                let combined = if link_target.is_absolute() {
                    link_target
                } else {
                    canonical_parent.join(link_target)
                };
                let cbytes = combined.as_os_str().as_bytes();
                if cbytes.first() != Some(&b'/') {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: diag(normalized),
                        reason: "symlink target must resolve to an absolute Unix path",
                    });
                }
                let mut stack: Vec<&[u8]> = Vec::new();
                for seg in cbytes.split(|&b| b == b'/') {
                    match seg {
                        b"" | b"." => {}
                        b".." => {
                            stack.pop();
                        }
                        other => stack.push(other),
                    }
                }
                let mut resolved = Vec::new();
                for seg in stack {
                    resolved.push(b'/');
                    resolved.extend_from_slice(seg);
                }
                if resolved.is_empty() {
                    resolved.push(b'/');
                }
                for seg in tail.iter().rev() {
                    if resolved != b"/" {
                        resolved.push(b'/');
                    }
                    resolved.extend_from_slice(seg);
                }
                current =
                    PathBuf::from(OsStr::from_bytes(&normalize_lexical_unix_bytes(&resolved)));
                followed_dangling = true;
                break;
            }

            let Some(name) = cursor.file_name() else {
                let norm = normalize_lexical_unix_bytes(current.as_os_str().as_bytes());
                return Ok(PathBuf::from(OsStr::from_bytes(&norm)));
            };
            tail.push(name.as_bytes().to_vec());

            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent.to_path_buf();

            match std::fs::canonicalize(&cursor) {
                Ok(canon_parent) => {
                    let mut rebuilt =
                        normalize_lexical_unix_bytes(canon_parent.as_os_str().as_bytes());
                    for seg in tail.iter().rev() {
                        if rebuilt != b"/" {
                            rebuilt.push(b'/');
                        }
                        rebuilt.extend_from_slice(seg);
                    }
                    return Ok(PathBuf::from(OsStr::from_bytes(
                        &normalize_lexical_unix_bytes(&rebuilt),
                    )));
                }
                Err(err) if is_symlink_loop_error(&err) => {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: diag(normalized),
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
        path: diag(normalized),
        reason: "exceeded maximum symlink resolution depth",
    })
}

/// Validate a Unix write path (lexical and canonical) on raw OS bytes without lossy UTF-8 conversion.
#[cfg(unix)]
pub(crate) fn validate_unix_write_os_path(
    field: &'static str,
    normalized: &Path,
    canonical: &Path,
    extra_homes: &[String],
) -> Result<(), SandboxError> {
    use std::os::unix::ffi::OsStrExt;

    let norm_bytes = normalize_lexical_unix_bytes(normalized.as_os_str().as_bytes());
    let canon_bytes = normalize_lexical_unix_bytes(canonical.as_os_str().as_bytes());
    let mut homes = candidate_home_dirs();
    for h in extra_homes {
        if is_unix_absolute(h) && !homes.contains(h) {
            homes.push(h.clone());
        }
    }

    let forbidden = |bytes: &[u8]| -> bool {
        is_static_forbidden_write_root_bytes(bytes)
            || homes
                .iter()
                .any(|home| reaches_protected_home_bytes(bytes, home))
    };

    if forbidden(&norm_bytes) || forbidden(&canon_bytes) {
        let diag = normalized
            .to_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("<non-utf8-unix-path len={}>", norm_bytes.len()));
        return Err(SandboxError::InvalidPath {
            field,
            path: diag,
            reason: "resolved path targets a forbidden system or home root for write access",
        });
    }
    Ok(())
}

/// Re-validate a resolved write path (`Path`) on raw OS bytes right before mount/exec.
#[cfg(target_os = "linux")]
pub(crate) fn validate_resolved_write_os_path(
    resolved: &Path,
    extra_homes: &[String],
) -> Result<(), SandboxError> {
    use std::os::unix::ffi::OsStrExt;

    let bytes = resolved.as_os_str().as_bytes();
    if bytes.first() != Some(&b'/') {
        return Err(SandboxError::InvalidPath {
            field: "write_paths",
            path: format!("<non-absolute-unix-path len={}>", bytes.len()),
            reason: "resolved write path must be a Unix absolute path",
        });
    }
    validate_unix_write_os_path("write_paths", resolved, resolved, extra_homes)
}

/// [canonicalize_unix_os_path] for plans made on Windows, where paths are Unicode.
#[cfg(not(unix))]
pub(crate) fn canonicalize_unix_os_path(
    field: &'static str,
    normalized: &std::path::Path,
) -> Result<std::path::PathBuf, crate::error::SandboxError> {
    let raw = unicode(field, normalized)?;
    crate::unix_paths::canonicalize_unix_path(field, raw, raw).map(std::path::PathBuf::from)
}

/// [validate_unix_write_os_path] for plans made on Windows, where paths are Unicode.
#[cfg(not(unix))]
pub(crate) fn validate_unix_write_os_path(
    field: &'static str,
    normalized: &std::path::Path,
    canonical: &std::path::Path,
    _extra_homes: &[String],
) -> Result<(), crate::error::SandboxError> {
    let norm = unicode(field, normalized)?;
    crate::unix_paths::validate_unix_write_path(field, norm, norm, unicode(field, canonical)?)
}

#[cfg(not(unix))]
fn unicode<'a>(
    field: &'static str,
    path: &'a std::path::Path,
) -> Result<&'a str, crate::error::SandboxError> {
    std::str::from_utf8(path.as_os_str().as_encoded_bytes()).map_err(|_| {
        crate::error::SandboxError::InvalidPath {
            field,
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid Unicode",
        }
    })
}
