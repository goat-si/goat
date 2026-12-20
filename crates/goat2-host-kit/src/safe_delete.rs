//! Reusable destructive-delete path safety validator and bounded iterative directory remover.
//!
//! Fail-closed guarantees:
//! - Rejects empty, relative, control-character, and `..`-containing raw paths.
//! - Rejects filesystem roots (`/` and Windows/WSL drive roots, UNC share roots).
//! - Rejects `$HOME` / `USERPROFILE` (and ancestors), `/root`, `/Users/<u?>`, `/home/<u?>`,
//!   `C:\Users\<u?>`, and WSL `/mnt/<drive>/Users/<u?>`.
//! - Rejects system roots (`/etc`, `/usr`, `/System`, `/bin`, `/sbin`, `/lib*`, `/boot`, `/dev`,
//!   `/proc`, `/sys`, `/run`, `/var`, `/tmp`, `/private`, `/Library`, `/Applications`, `/Volumes`,
//!   `/Volumes/<disk>`, `/mnt`, `C:\Windows`, `C:\Program Files*`, `C:\ProgramData`, and WSL
//!   equivalents), while permitting safe nested targets under temp/user/volume directories.
//! - Rejects top-level symlinks, intermediate symlink escapes under `allowed_root`, targets equal
//!   to or outside `allowed_root`, directory trees deeper than [`MAX_DELETE_TRAVERSAL_DEPTH`]
//!   (200 levels relative to the target), and directory/symlink loops.

#[cfg(unix)]
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Maximum permitted directory nesting depth relative to the deletion target root.
pub const MAX_DELETE_TRAVERSAL_DEPTH: usize = 200;

/// Why a destructive delete target was rejected fail-closed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SafeDeleteError {
    #[error("delete target path is empty")]
    EmptyPath,
    #[error("delete target path must be absolute")]
    RelativePath,
    #[error("delete target path contains NUL or control characters")]
    ControlOrNulChar,
    #[error("delete target path contains parent traversal ('..')")]
    ParentTraversalComponent,
    #[error("refusing to delete filesystem or volume root")]
    FilesystemRoot,
    #[error("refusing to delete home or user profile root")]
    HomeOrUserProfileRoot,
    #[error("refusing to delete protected system directory")]
    SystemRoot,
    #[error("refusing to delete through a symlink or symlink escape")]
    SymlinkEscape,
    #[error("delete target is outside or equal to the allowed deletion root")]
    OutsideAllowedRoot,
    #[error("delete target exceeds maximum directory traversal depth ({max_depth} levels)")]
    DepthLimitExceeded { max_depth: usize },
    #[error("directory or symlink loop detected while validating delete target")]
    SymlinkLoopDetected,
    #[error("failed to validate or delete target: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedAbsPath {
    Unix(Vec<String>),
    WindowsDrive {
        drive: char,
        parts: Vec<String>,
    },
    WindowsUnc {
        share_root_parts: usize,
        parts: Vec<String>,
    },
}

fn parse_lexical_abs(raw: &str) -> Result<ParsedAbsPath, SafeDeleteError> {
    if raw.is_empty() {
        return Err(SafeDeleteError::EmptyPath);
    }
    if raw.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(SafeDeleteError::ControlOrNulChar);
    }

    // Strip Windows verbatim (`\\?\UNC\...`, `\\?\C:\...`) and Win32 device (`\\.\C:\...`) prefixes.
    if let Some(rest) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"//?/UNC/"))
    {
        return parse_unc_rest(rest);
    }
    if raw.starts_with(r"\\.\GLOBALROOT")
        || raw.starts_with("//./GLOBALROOT")
        || raw.starts_with(r"\\?\GLOBALROOT")
        || raw.starts_with("//?/GLOBALROOT")
    {
        return Err(SafeDeleteError::SystemRoot);
    }
    let normalized = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .or_else(|| raw.strip_prefix("//./"))
        .unwrap_or(raw);

    if let Some(rest) = normalized
        .strip_prefix(r"\\")
        .or_else(|| normalized.strip_prefix("//"))
    {
        return parse_unc_rest(rest);
    }

    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        // Require `C:\...`, `C:/...`, or bare `C:`.
        if bytes.len() > 2 && !matches!(bytes[2], b'\\' | b'/') {
            return Err(SafeDeleteError::RelativePath);
        }
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let rest = if bytes.len() > 2 {
            &normalized[3..]
        } else {
            ""
        };
        let parts = split_clean_components(rest)?;
        return Ok(ParsedAbsPath::WindowsDrive { drive, parts });
    }

    if let Some(rest) = normalized.strip_prefix('/') {
        let parts = split_clean_components(rest)?;
        return Ok(ParsedAbsPath::Unix(parts));
    }

    Err(SafeDeleteError::RelativePath)
}

fn parse_unc_rest(rest: &str) -> Result<ParsedAbsPath, SafeDeleteError> {
    let parts = split_clean_components(rest)?;
    if parts.len() < 2 {
        return Err(SafeDeleteError::FilesystemRoot);
    }
    Ok(ParsedAbsPath::WindowsUnc {
        share_root_parts: 2,
        parts,
    })
}

fn split_clean_components(rest: &str) -> Result<Vec<String>, SafeDeleteError> {
    let mut parts = Vec::new();
    for seg in rest.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(SafeDeleteError::ParentTraversalComponent);
        }
        parts.push(seg.to_owned());
    }
    Ok(parts)
}

fn check_windows_drive_parts(parts: &[String]) -> Result<(), SafeDeleteError> {
    if parts.is_empty() {
        return Err(SafeDeleteError::FilesystemRoot);
    }
    let first = parts[0].to_ascii_lowercase();
    match first.as_str() {
        "users" if parts.len() <= 2 => {
            return Err(SafeDeleteError::HomeOrUserProfileRoot);
        }
        "windows" => {
            return Err(SafeDeleteError::SystemRoot);
        }
        "program files"
        | "program files (x86)"
        | "programdata"
        | "system volume information"
        | "$recycle.bin"
            if parts.len() == 1 =>
        {
            return Err(SafeDeleteError::SystemRoot);
        }
        _ => {}
    }
    Ok(())
}

fn is_immutable_unix_system_root(first: &str) -> bool {
    matches!(
        first,
        "etc" | "usr" | "bin" | "sbin" | "lib" | "lib64" | "boot" | "dev" | "proc" | "sys" | "run"
    ) || first.eq_ignore_ascii_case("system")
}

fn is_protected_unix_container_exact(parts: &[String]) -> bool {
    match parts.len() {
        1 => {
            matches!(parts[0].as_str(), "var" | "tmp" | "private" | "opt" | "mnt")
                || parts[0].eq_ignore_ascii_case("library")
                || parts[0].eq_ignore_ascii_case("applications")
                || parts[0].eq_ignore_ascii_case("volumes")
        }
        2 => {
            matches!(
                (parts[0].as_str(), parts[1].as_str()),
                ("private", "var" | "tmp") | ("var", "folders" | "tmp")
            ) || parts[0].eq_ignore_ascii_case("volumes")
        }
        3 => {
            matches!(
                (parts[0].as_str(), parts[1].as_str(), parts[2].as_str()),
                ("private", "var", "folders" | "tmp")
            )
        }
        _ => false,
    }
}

fn check_unix_parts(parts: &[String]) -> Result<(), SafeDeleteError> {
    if parts.is_empty() {
        return Err(SafeDeleteError::FilesystemRoot);
    }
    let first = parts[0].as_str();

    // Immutable OS roots (reject both exact root and any subpath beneath).
    if is_immutable_unix_system_root(first) {
        return Err(SafeDeleteError::SystemRoot);
    }
    if first == "private" && parts.get(1).map(String::as_str) == Some("etc") {
        return Err(SafeDeleteError::SystemRoot);
    }

    // Standard Unix/macOS user profile roots.
    if first == "root" && parts.len() == 1 {
        return Err(SafeDeleteError::HomeOrUserProfileRoot);
    }
    if (first == "home" || first.eq_ignore_ascii_case("users")) && parts.len() <= 2 {
        return Err(SafeDeleteError::HomeOrUserProfileRoot);
    }

    // WSL mounted Windows drives: `/mnt/<single-letter>/...`.
    if first == "mnt" {
        if parts.len() == 1 {
            return Err(SafeDeleteError::SystemRoot);
        }
        let drive = &parts[1];
        if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
            return check_windows_drive_parts(&parts[2..]);
        }
    }

    // Protected top-level container directories (exact match only; safe subdirs allowed).
    if is_protected_unix_container_exact(parts) {
        return Err(SafeDeleteError::SystemRoot);
    }

    Ok(())
}

fn same_or_ancestor(candidate: &ParsedAbsPath, home: &ParsedAbsPath) -> bool {
    match (candidate, home) {
        (ParsedAbsPath::Unix(c), ParsedAbsPath::Unix(h)) => {
            c.len() <= h.len() && c.iter().zip(h.iter()).all(|(a, b)| a == b)
        }
        (
            ParsedAbsPath::WindowsDrive {
                drive: cd,
                parts: cp,
            },
            ParsedAbsPath::WindowsDrive {
                drive: hd,
                parts: hp,
            },
        ) => {
            cd == hd
                && cp.len() <= hp.len()
                && cp
                    .iter()
                    .zip(hp.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        }
        (
            ParsedAbsPath::WindowsUnc { parts: cp, .. },
            ParsedAbsPath::WindowsUnc { parts: hp, .. },
        ) => {
            cp.len() <= hp.len()
                && cp
                    .iter()
                    .zip(hp.iter())
                    .all(|(a, b)| a.eq_ignore_ascii_case(b))
        }
        _ => false,
    }
}

/// Pure lexical path safety validator that works cross-platform (Unix, Windows, and WSL paths).
pub fn validate_safe_delete_path_with_home(
    raw_path: &Path,
    home: Option<&Path>,
) -> Result<(), SafeDeleteError> {
    let raw = raw_path.to_str().ok_or(SafeDeleteError::ControlOrNulChar)?;
    let parsed = parse_lexical_abs(raw)?;
    match &parsed {
        ParsedAbsPath::Unix(parts) => check_unix_parts(parts)?,
        ParsedAbsPath::WindowsDrive { parts, .. } => check_windows_drive_parts(parts)?,
        ParsedAbsPath::WindowsUnc {
            share_root_parts,
            parts,
        } => {
            if parts.len() <= *share_root_parts {
                return Err(SafeDeleteError::FilesystemRoot);
            }
        }
    }
    if let Some(home_path) = home
        && let Some(home_str) = home_path.to_str()
        && let Ok(parsed_home) = parse_lexical_abs(home_str)
        && same_or_ancestor(&parsed, &parsed_home)
    {
        return Err(SafeDeleteError::HomeOrUserProfileRoot);
    }
    Ok(())
}

fn current_host_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

fn is_loop_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    let _ = err;
    false
}

/// Rejects any symlink component strictly between `allowed_root` and `path` (not above
/// `allowed_root`, so OS symlinks like macOS `/var -> /private/var` or `/tmp -> /private/tmp` do
/// not trigger false positives). Fails closed if `path` does not actually traverse through a
/// non-symlink anchor resolving to `canon_root` (preventing external symlinks pointing into
/// `allowed_root` or alias-mismatch bypasses).
fn check_no_intermediate_symlinks(
    allowed_root: &Path,
    canon_root: &Path,
    path: &Path,
) -> Result<(), SafeDeleteError> {
    let (anchor, rel) = if let Ok(rel) = path.strip_prefix(allowed_root) {
        (allowed_root.to_path_buf(), rel.to_path_buf())
    } else if let Ok(rel) = path.strip_prefix(canon_root) {
        (canon_root.to_path_buf(), rel.to_path_buf())
    } else {
        // Walk prefixes of `path` to locate the real (non-symlink) directory resolving to
        // `canon_root` (handles e.g. `/tmp/trash/...` vs `/private/tmp/trash` on macOS while
        // failing closed on external symlinks like `/tmp/ext_link -> /tmp/trash/victim`).
        let mut cursor = PathBuf::new();
        let mut matched: Option<PathBuf> = None;
        for comp in path.components() {
            cursor.push(comp);
            let meta = fs::symlink_metadata(&cursor).map_err(|e| {
                if is_loop_error(&e) {
                    SafeDeleteError::SymlinkLoopDetected
                } else {
                    SafeDeleteError::Io(e.to_string())
                }
            })?;
            if meta.file_type().is_symlink() {
                if let Ok(resolved) = fs::canonicalize(&cursor)
                    && (resolved == canon_root || resolved.starts_with(canon_root))
                {
                    return Err(SafeDeleteError::SymlinkEscape);
                }
                continue;
            }
            if let Ok(resolved) = fs::canonicalize(&cursor)
                && resolved == canon_root
            {
                matched = Some(cursor.clone());
                break;
            }
        }
        let anchor = matched.ok_or(SafeDeleteError::SymlinkEscape)?;
        let rel = path
            .strip_prefix(&anchor)
            .map_err(|_| SafeDeleteError::SymlinkEscape)?
            .to_path_buf();
        (anchor, rel)
    };

    let mut cursor = anchor;
    for comp in rel.components() {
        cursor.push(comp);
        let meta = fs::symlink_metadata(&cursor).map_err(|e| {
            if is_loop_error(&e) {
                SafeDeleteError::SymlinkLoopDetected
            } else {
                SafeDeleteError::Io(e.to_string())
            }
        })?;
        if meta.file_type().is_symlink() {
            return Err(SafeDeleteError::SymlinkEscape);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn dir_identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

/// Iteratively validates directory depth (`<= MAX_DELETE_TRAVERSAL_DEPTH`) and checks for
/// directory/symlink loops without following symlinks or using recursion.
fn validate_tree_bounds(root: &Path) -> Result<(), SafeDeleteError> {
    #[cfg(unix)]
    let root_meta = fs::symlink_metadata(root).map_err(|e| SafeDeleteError::Io(e.to_string()))?;
    #[cfg(unix)]
    let mut ancestors: HashSet<(u64, u64)> = HashSet::from([dir_identity(&root_meta)]);

    enum Frame {
        Enter(PathBuf, usize),
        #[cfg(unix)]
        Leave((u64, u64)),
    }

    let mut stack = vec![Frame::Enter(root.to_path_buf(), 0)];
    while let Some(frame) = stack.pop() {
        match frame {
            #[cfg(unix)]
            Frame::Leave(id) => {
                ancestors.remove(&id);
            }
            Frame::Enter(dir, depth) => {
                let entries = fs::read_dir(&dir).map_err(|e| {
                    if is_loop_error(&e) {
                        SafeDeleteError::SymlinkLoopDetected
                    } else {
                        SafeDeleteError::Io(e.to_string())
                    }
                })?;
                for entry in entries {
                    let entry = entry.map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    let child = entry.path();
                    let meta = fs::symlink_metadata(&child).map_err(|e| {
                        if is_loop_error(&e) {
                            SafeDeleteError::SymlinkLoopDetected
                        } else {
                            SafeDeleteError::Io(e.to_string())
                        }
                    })?;
                    // Never follow symlinks inside the tree; they will be unlinked directly.
                    if meta.file_type().is_symlink() {
                        continue;
                    }
                    if meta.is_dir() {
                        let next_depth = depth.saturating_add(1);
                        if next_depth > MAX_DELETE_TRAVERSAL_DEPTH {
                            return Err(SafeDeleteError::DepthLimitExceeded {
                                max_depth: MAX_DELETE_TRAVERSAL_DEPTH,
                            });
                        }
                        #[cfg(unix)]
                        {
                            let id = dir_identity(&meta);
                            if !ancestors.insert(id) {
                                return Err(SafeDeleteError::SymlinkLoopDetected);
                            }
                            stack.push(Frame::Leave(id));
                        }
                        stack.push(Frame::Enter(child, next_depth));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Validates that `path` is safe to delete destructively, optionally confined strictly inside
/// `allowed_root` (never equal to `allowed_root` itself).
///
/// Returns the verified canonical path on success.
pub fn validate_safe_delete_target(
    path: &Path,
    allowed_root: Option<&Path>,
) -> Result<PathBuf, SafeDeleteError> {
    let home = current_host_home();
    validate_safe_delete_path_with_home(path, home.as_deref())?;

    let top_meta = fs::symlink_metadata(path).map_err(|e| {
        if is_loop_error(&e) {
            SafeDeleteError::SymlinkLoopDetected
        } else {
            SafeDeleteError::Io(e.to_string())
        }
    })?;
    if top_meta.file_type().is_symlink() {
        return Err(SafeDeleteError::SymlinkEscape);
    }

    let canon_target = fs::canonicalize(path).map_err(|e| {
        if is_loop_error(&e) {
            SafeDeleteError::SymlinkLoopDetected
        } else {
            SafeDeleteError::Io(e.to_string())
        }
    })?;

    let canon_home = home
        .as_deref()
        .and_then(|h| fs::canonicalize(h).ok())
        .or(home);
    validate_safe_delete_path_with_home(&canon_target, canon_home.as_deref())?;

    if let Some(root) = allowed_root {
        let canon_root = fs::canonicalize(root).map_err(|e| SafeDeleteError::Io(e.to_string()))?;
        if !canon_target.starts_with(&canon_root) || canon_target == canon_root {
            return Err(SafeDeleteError::OutsideAllowedRoot);
        }
        check_no_intermediate_symlinks(root, &canon_root, path)?;
    }

    if top_meta.is_dir() {
        validate_tree_bounds(&canon_target)?;
    }

    Ok(canon_target)
}

fn make_entry_writable(path: &Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::symlink_metadata(path)
            && !meta.file_type().is_symlink()
        {
            let mode = meta.permissions().mode();
            let add = if is_dir { 0o700 } else { 0o200 };
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode | add));
        }
    }
    #[cfg(windows)]
    {
        let _ = is_dir;
        if let Ok(meta) = fs::symlink_metadata(path)
            && !meta.file_type().is_symlink()
        {
            let mut perms = meta.permissions();
            if perms.readonly() {
                #[allow(clippy::permissions_set_readonly_false)] // -- Windows RO blocks unlink
                perms.set_readonly(false);
                let _ = fs::set_permissions(path, perms);
            }
        }
    }
}

fn unlink_non_dir(path: &Path, is_symlink: bool) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            if !is_symlink {
                make_entry_writable(path, false);
            }
            fs::remove_file(path).or_else(|e| {
                // On Windows, directory symlinks/junctions are removed with remove_dir.
                if is_symlink {
                    fs::remove_dir(path)
                } else {
                    Err(e)
                }
            })
        }
        Err(err) if is_symlink => fs::remove_dir(path).or(Err(err)),
        Err(err) => Err(err),
    }
}

/// Validates `path` via [`validate_safe_delete_target`] and then deletes it iteratively without
/// following symlinks, clearing read-only bits on permission denied so git packs and Go caches
/// delete cleanly.
pub fn safe_remove_dir_all(
    path: &Path,
    allowed_root: Option<&Path>,
) -> Result<(), SafeDeleteError> {
    let canon = validate_safe_delete_target(path, allowed_root)?;
    let meta = fs::symlink_metadata(&canon).map_err(|e| SafeDeleteError::Io(e.to_string()))?;
    if !meta.is_dir() {
        return unlink_non_dir(&canon, false).map_err(|e| SafeDeleteError::Io(e.to_string()));
    }

    enum Step {
        Expand(PathBuf, usize),
        RemoveDir(PathBuf),
    }

    let mut stack = vec![Step::Expand(canon, 0)];
    while let Some(step) = stack.pop() {
        match step {
            Step::RemoveDir(dir) => {
                if let Err(err) = fs::remove_dir(&dir) {
                    if err.kind() == io::ErrorKind::PermissionDenied {
                        make_entry_writable(&dir, true);
                        fs::remove_dir(&dir).map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    } else {
                        return Err(SafeDeleteError::Io(err.to_string()));
                    }
                }
            }
            Step::Expand(dir, depth) => {
                make_entry_writable(&dir, true);
                let entries = fs::read_dir(&dir).map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                stack.push(Step::RemoveDir(dir));
                for entry in entries {
                    let entry = entry.map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    let child = entry.path();
                    let child_meta = fs::symlink_metadata(&child)
                        .map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    if child_meta.file_type().is_symlink() {
                        unlink_non_dir(&child, true)
                            .map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    } else if child_meta.is_dir() {
                        let next_depth = depth.saturating_add(1);
                        if next_depth > MAX_DELETE_TRAVERSAL_DEPTH {
                            return Err(SafeDeleteError::DepthLimitExceeded {
                                max_depth: MAX_DELETE_TRAVERSAL_DEPTH,
                            });
                        }
                        stack.push(Step::Expand(child, next_depth));
                    } else {
                        unlink_non_dir(&child, false)
                            .map_err(|e| SafeDeleteError::Io(e.to_string()))?;
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "safe_delete_tests.rs"]
mod tests;
