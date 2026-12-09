//! Symlink-safe scan of the memory tree: iCloud eviction placeholders and regular-file reads.

use sha2::Digest;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{fs, io};

use sha2::Sha256;

use super::{
    normalize_lf, normalize_rel_path, should_ignore_dir_component, should_ignore_memory_rel_path,
};

/// Returns `true` when macOS iCloud Drive replaced `norm_rel` with a `.<filename>.icloud`
/// eviction placeholder in the same directory (symlink-safe).
pub(super) fn has_icloud_eviction_placeholder(memory_root: &Path, norm_rel: &str) -> bool {
    let mut segments: Vec<&str> = norm_rel.split('/').collect();
    let Some(file_name) = segments.pop() else {
        return false;
    };
    if file_name.is_empty() || file_name == "." || file_name == ".." {
        return false;
    }
    let Ok(root_meta) = fs::symlink_metadata(memory_root) else {
        return false;
    };
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return false;
    }
    let mut dir = memory_root.to_path_buf();
    for seg in segments {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
        dir.push(seg);
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            return false;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return false;
        }
    }
    let placeholder = dir.join(format!(".{file_name}.icloud"));
    fs::symlink_metadata(&placeholder).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file())
}

/// Reads a single regular UTF-8 file under `memory_root` without following any symlinks.
pub(super) fn read_regular_file_no_symlinks(memory_root: &Path, norm_rel: &str) -> Option<String> {
    if let Ok(meta) = fs::symlink_metadata(memory_root) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
    } else {
        return None;
    }
    let mut cur = memory_root.to_path_buf();
    for segment in norm_rel.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        cur.push(segment);
        let meta = fs::symlink_metadata(&cur).ok()?;
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    let meta = fs::symlink_metadata(&cur).ok()?;
    if !meta.is_file() {
        return None;
    }
    fs::read_to_string(&cur).ok()
}

/// Walks `memory_root` skipping symlinks and ignored paths, returning deterministic
/// `rel_path -> (lf_content, sha256_hex)`.
pub(super) fn scan_memory_tree(
    memory_root: &Path,
) -> io::Result<BTreeMap<String, (String, String)>> {
    let mut results = BTreeMap::new();
    match fs::symlink_metadata(memory_root) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Ok(results);
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(results),
        Err(err) => return Err(err),
    }

    let mut stack: Vec<(PathBuf, PathBuf)> = vec![(memory_root.to_path_buf(), PathBuf::new())];
    while let Some((abs_dir, rel_dir)) = stack.pop() {
        let entries = match fs::read_dir(&abs_dir) {
            Ok(rd) => rd,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };

        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() {
                continue;
            }
            let file_name = entry.file_name();
            let rel_path = rel_dir.join(&file_name);

            if file_type.is_dir() {
                let name_str = file_name.to_string_lossy();
                if should_ignore_dir_component(&name_str) {
                    continue;
                }
                stack.push((entry.path(), rel_path));
                continue;
            }

            if !file_type.is_file() {
                continue;
            }
            if should_ignore_memory_rel_path(&rel_path) {
                continue;
            }
            let Some(norm_rel) = normalize_rel_path(&rel_path) else {
                continue;
            };

            let raw = match fs::read_to_string(entry.path()) {
                Ok(text) => text,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) if err.kind() == io::ErrorKind::InvalidData => {
                    tracing::debug!(
                        target: "goat2_host_memory::memory::watcher",
                        path = %norm_rel,
                        "skipping non-UTF-8 memory file"
                    );
                    continue;
                }
                Err(err) => {
                    tracing::debug!(
                        target: "goat2_host_memory::memory::watcher",
                        path = %norm_rel,
                        error = %err,
                        "failed to read memory file"
                    );
                    continue;
                }
            };
            let normalized = normalize_lf(&raw);
            let digest = Sha256::digest(normalized.as_bytes());
            let mut sha256 = String::with_capacity(64);
            for byte in digest {
                let _ = write!(&mut sha256, "{byte:02x}");
            }
            results.insert(norm_rel, (normalized, sha256));
        }
    }

    Ok(results)
}
