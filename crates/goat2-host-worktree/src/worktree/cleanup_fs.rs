//! Folder reads of the storage cleanup run that need no host (moved out of goat2-host-core
//! worktree/cleanup_run.rs; PART_HOT: the facade only shrinks): how long ago a worktree no thread
//! names was last used, and the expiry of retained trash.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;
/// Retained trash is kept 7 days, never removed younger than 1 hour (owner, removal decision).
const TRASH_DAYS_MS: i64 = 7 * DAY_MS;

/// How long ago a worktree no thread names was last used. The newest change time among the
/// folder itself, its Git admin files (HEAD, index, logs/HEAD: any checkout, commit or add), and
/// its entries a few levels down (a file edited in a subfolder changes neither the root's mtime
/// nor Git's files; cc-03 P3 on 1c79b2e9ec9). The walk is bounded (depth and entries), skips
/// symlinks and the usual build/dependency folders, and only ever makes the worktree look newer,
/// which keeps it (the safe side).
pub fn folder_age_ms(path: &Path, now: i64) -> Option<i64> {
    const DEPTH: usize = 3;
    const ENTRIES: usize = 5_000;
    const SKIP: &[&str] = &[".git", "node_modules", "target", ".venv", "dist", "build"];
    fn ms(meta: &std::fs::Metadata) -> Option<i64> {
        let at = meta.modified().ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
    }
    let root = std::fs::symlink_metadata(path).ok()?;
    let mut newest = ms(&root)?;
    // The admin dir named by the worktree's `.git` file (`gitdir: <common>/worktrees/<id>`).
    if let Ok(text) = std::fs::read_to_string(path.join(".git"))
        && let Some(dir) = text.trim().strip_prefix("gitdir:")
    {
        let admin = path.join(dir.trim());
        for f in ["HEAD", "index", "logs/HEAD"] {
            if let Some(at) = std::fs::metadata(admin.join(f)).ok().as_ref().and_then(ms) {
                newest = newest.max(at);
            }
        }
    }
    let mut seen = 0usize;
    let mut stack = vec![(path.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > ENTRIES {
                return Some(now - newest);
            }
            // DirEntry::metadata does not follow symlinks.
            let Ok(meta) = entry.metadata() else { continue };
            if let Some(at) = ms(&meta) {
                newest = newest.max(at);
            }
            let name = entry.file_name();
            if meta.is_dir()
                && depth + 1 < DEPTH
                && !SKIP.iter().any(|s| name == std::ffi::OsStr::new(s))
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Some(now - newest)
}

/// Computes `folder_age_ms` for a batch of worktree paths on a blocking thread so the async runtime
/// never stalls walking directories.
pub async fn folder_ages(paths: Vec<PathBuf>, now: i64) -> HashMap<PathBuf, i64> {
    if paths.is_empty() {
        return HashMap::new();
    }
    tokio::task::spawn_blocking(move || {
        paths
            .into_iter()
            .filter_map(|p| folder_age_ms(&p, now).map(|age| (p, age)))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Retained trash older than 7 days goes (never younger than 1 hour).
pub fn expire_trash(trash_root: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(trash_root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Aged by the move time in the name (removal.rs move_aside: <name>-<UTC stamp>-<id>), never
        // by the folder's mtime: a rename keeps it, so an inactive worktree would look weeks old the
        // moment it was moved (cc-03 P1 on 1c79b2e9ec9). A name without a stamp is never removed.
        let Some(moved_at) = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(moved_at_ms)
        else {
            continue;
        };
        if now - moved_at > TRASH_DAYS_MS.max(HOUR_MS)
            && let Err(e) =
                goat2_host_kit::safe_delete::safe_remove_dir_all(&path, Some(trash_root))
        {
            tracing::warn!(path = %path.display(), error = %e, "could not remove expired worktree trash");
        }
    }
}

/// The move time in a trash entry's name: `<name>-<YYYYMMDDTHHMMSSZ>-<8 hex>`.
pub fn moved_at_ms(name: &str) -> Option<i64> {
    let mut parts = name.rsplitn(3, '-');
    let id = parts.next()?;
    let stamp = parts.next()?;
    parts.next()?;
    if id.len() != 8 || !id.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let at = chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ").ok()?;
    Some(at.and_utc().timestamp_millis())
}
