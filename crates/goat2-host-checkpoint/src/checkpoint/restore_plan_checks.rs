//! Plan-time path safety checks: refuses links/files on the way to planned paths, folders
//! replaced by files (unless fully deleted), and differently cased collisions on case-insensitive
//! filesystems.

use std::collections::HashSet;
use std::path::Path;

use super::restore_plan::{CheckpointPlanError, Entry, unsupported};

/// Entries walked inside a folder the checkpoint replaces with a file.
const FOLDER_WALK_MAX: usize = 10_000;

/// Resolves one path component in `dir` to its on-disk name and whether the spelling matched
/// byte-for-byte. On a case-insensitive disk, `lstat(dir/part)` can succeed for a differently
/// cased entry; on Unix we match by `(dev, ino)` so Unicode normalization is caught too.
fn resolve_component(dir: &Path, part: &str) -> Option<(String, bool)> {
    let target_meta = std::fs::symlink_metadata(dir.join(part)).ok()?;
    let exact = std::ffi::OsStr::new(part);
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback: Option<String> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == exact {
            return Some((part.to_owned(), true));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(meta) = entry.metadata()
                && meta.dev() == target_meta.dev()
                && meta.ino() == target_meta.ino()
            {
                fallback = name.to_str().map(str::to_owned);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = &target_meta;
            if let Some(text) = name.to_str()
                && text.to_lowercase() == part.to_lowercase()
            {
                fallback = Some(text.to_owned());
            }
        }
    }
    fallback.map(|actual| (actual, false))
}

/// Resolves every component of `path` under `root` to its actual on-disk spelling and whether
/// every component matched `path` exactly. Returns `None` if any component is missing or non-UTF-8.
fn actual_rel_path(root: &Path, path: &str) -> Option<(String, bool)> {
    let mut at = root.to_path_buf();
    let mut actual = Vec::new();
    let mut all_exact = true;
    for (i, part) in path.split('/').enumerate() {
        if i > 0 && !std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_dir()) {
            return None;
        }
        let (found, exact) = resolve_component(&at, part)?;
        all_exact &= exact;
        at.push(&found);
        actual.push(found);
    }
    Some((actual.join("/"), all_exact))
}

/// Returns true only when `dir_rel` and every nested subdirectory under it contain at least one
/// entry and every non-directory descendant is scheduled for deletion in `deleted` (within
/// `FOLDER_WALK_MAX`). Empty directories are refused because `remove_path` only prunes parents of
/// deleted files.
fn dir_fully_deleted(root: &Path, dir_rel: &str, deleted: &HashSet<&str>) -> bool {
    let mut stack = vec![dir_rel.to_owned()];
    let mut walked = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(children) = std::fs::read_dir(root.join(&dir)) else {
            return false;
        };
        let mut saw_child = false;
        for child in children.flatten() {
            saw_child = true;
            walked += 1;
            let name = child.file_name();
            let Some(name) = name.to_str() else {
                return false;
            };
            let rel = format!("{dir}/{name}");
            let is_dir = child.file_type().is_ok_and(|t| t.is_dir());
            if walked > FOLDER_WALK_MAX || (!is_dir && !deleted.contains(rel.as_str())) {
                return false;
            }
            if is_dir {
                stack.push(rel);
            }
        }
        if !saw_child {
            return false;
        }
    }
    true
}

/// Refuses a link or a file on the way to a planned path (unless it is deleted first), a folder
/// where the checkpoint has a file (unless everything inside it is deleted), and any differently
/// cased file or parent folder on a case-insensitive disk that is not itself being deleted.
pub(crate) fn check_parents(root: &Path, entries: &[Entry]) -> Result<(), CheckpointPlanError> {
    let deleted: HashSet<&str> = entries
        .iter()
        .filter(|e| e.target.is_none())
        .map(|e| e.path.as_str())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    let refuse = |path: &str| {
        unsupported(&format!(
            "The path to {path} goes through a link, a file or a folder that a restore would have to replace, so this restore cannot apply it."
        ))
    };
    let refuse_case = |path: &str, actual: &str| {
        unsupported(&format!(
            "Restoring {path} would collide with {actual} on this disk (different letter case), so this restore cannot apply it without overwriting that file."
        ))
    };
    for entry in entries {
        let parts: Vec<&str> = entry.path.split('/').collect();
        for end in 1..parts.len() {
            let prefix = parts[..end].join("/");
            if !seen.insert(prefix.clone()) {
                continue;
            }
            match std::fs::symlink_metadata(root.join(&prefix)) {
                Err(_) => break,
                Ok(meta) => match actual_rel_path(root, &prefix) {
                    Some((_, true)) if meta.is_dir() => {}
                    Some((_, true)) if deleted.contains(prefix.as_str()) => break,
                    Some((_, true)) => return Err(refuse(&entry.path)),
                    Some((actual, false)) if meta.is_dir() => {
                        if dir_fully_deleted(root, &actual, &deleted) {
                            break;
                        }
                        return Err(refuse_case(&entry.path, &actual));
                    }
                    Some((actual, false)) => {
                        if deleted.contains(actual.as_str()) {
                            break;
                        }
                        return Err(refuse_case(&entry.path, &actual));
                    }
                    None => return Err(refuse(&entry.path)),
                },
            }
        }
        if entry.target.is_some()
            && let Ok(meta) = std::fs::symlink_metadata(root.join(&entry.path))
        {
            if meta.is_dir() {
                let Some((actual, _)) = actual_rel_path(root, &entry.path) else {
                    return Err(refuse(&entry.path));
                };
                if !dir_fully_deleted(root, &actual, &deleted) {
                    return Err(refuse(&entry.path));
                }
            } else if entry.current.is_none() {
                match actual_rel_path(root, &entry.path) {
                    Some((actual, false)) if deleted.contains(actual.as_str()) => {}
                    Some((actual, _)) => return Err(refuse_case(&entry.path, &actual)),
                    None => return Err(refuse(&entry.path)),
                }
            }
        }
    }
    Ok(())
}
