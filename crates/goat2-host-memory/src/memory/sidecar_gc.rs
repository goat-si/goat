//! Disk retention of the per-thread memory sidecars: `.sessions/<thread>.json` (the frozen L1 block a
//! resumed session reuses) and `.receipts/<thread>.json` (which memories each turn used). Both are
//! rewritten after every turn, so a file's change time is the thread's last activity. Nothing else
//! under the memory root is touched: pages, `.history`, `.archive`, `.sync` and the index have their
//! own rules.
//!
//! Losing a sidecar loses no knowledge. A resumed session builds a fresh L1 block, and an old turn no
//! longer lists its memories. A bot is the exception: without its session sidecar the bot brief
//! cannot tell what the session was given and starts a new conversation. A bot's file does not always
//! name the bot (with memory off it holds no L1 block), so only a file whose block says it is a
//! shared one is ever removed.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use goat2_memory::paths::resolve_no_symlinks;

use super::context::{PersistedSessionMemoryState, SESSIONS_DIR};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Held while a session sidecar is written and while one is checked and removed, so a removal never
/// takes a file a resumed thread has just replaced.
pub(super) static SESSION_SIDECARS: Mutex<()> = Mutex::new(());

/// What stays on disk, per folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SidecarRetention {
    /// A file unchanged for this long goes.
    pub max_idle: Duration,
    /// Above this many bytes the oldest files go before `max_idle` ...
    pub target_bytes: u64,
    /// ... but never one changed within this time, so the folder can stay above the target.
    pub min_idle: Duration,
}

impl Default for SidecarRetention {
    fn default() -> Self {
        Self {
            max_idle: 14 * DAY,
            target_bytes: 8 * 1024 * 1024,
            min_idle: 7 * DAY,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SidecarSweep {
    pub removed: u64,
    pub removed_bytes: u64,
}

struct Sidecar {
    rel: PathBuf,
    name: String,
    modified: SystemTime,
    bytes: u64,
}

/// The plain `<name>.json` files of `folder`, oldest first. Links, folders, dot files and files of
/// another kind are left out, so they are never removed.
fn sidecars(root: &Path, folder: &str) -> std::io::Result<Vec<Sidecar>> {
    let Ok(dir) = resolve_no_symlinks(root, Path::new(folder)) else {
        return Ok(Vec::new());
    };
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        let Some(name) = file_name
            .strip_suffix(".json")
            .filter(|name| !name.is_empty() && !name.starts_with('.'))
        else {
            continue;
        };
        // DirEntry::metadata does not follow links.
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if meta.is_file() {
            out.push(Sidecar {
                rel: Path::new(folder).join(&file_name),
                name: name.to_owned(),
                modified,
                bytes: meta.len(),
            });
        }
    }
    out.sort_by(|a, b| (a.modified, &a.name).cmp(&(b.modified, &b.name)));
    Ok(out)
}

/// Applies `keep` to one folder. `removable` is asked last, right before a file goes.
pub(super) fn sweep_folder(
    root: &Path,
    folder: &str,
    keep: SidecarRetention,
    now: SystemTime,
    mut removable: impl FnMut(&str, &Path) -> bool,
) -> std::io::Result<SidecarSweep> {
    let files = sidecars(root, folder)?;
    let mut total: u64 = files.iter().map(|f| f.bytes).sum();
    let mut sweep = SidecarSweep::default();
    for file in files {
        // A change time in the future counts as just changed.
        let idle = now.duration_since(file.modified).unwrap_or_default();
        let over_target = total > keep.target_bytes && idle > keep.min_idle;
        if idle <= keep.max_idle && !over_target {
            // Oldest first: every later file is younger, and the total only shrinks.
            break;
        }
        let Ok(path) = resolve_no_symlinks(root, &file.rel) else {
            continue;
        };
        let unchanged = fs::symlink_metadata(&path).is_ok_and(|meta| {
            meta.is_file() && meta.modified().is_ok_and(|at| at == file.modified)
        });
        if unchanged && removable(&file.name, &path) && fs::remove_file(&path).is_ok() {
            total -= file.bytes;
            sweep.removed += 1;
            sweep.removed_bytes += file.bytes;
        }
    }
    Ok(sweep)
}

/// Removes the session sidecars of idle threads that are not a bot's.
pub fn sweep_sessions(
    root: &Path,
    keep: SidecarRetention,
    now: SystemTime,
) -> std::io::Result<SidecarSweep> {
    let _writes = SESSION_SIDECARS.lock().unwrap_or_else(|p| p.into_inner());
    sweep_folder(root, SESSIONS_DIR, keep, now, |_, path| {
        fs::read(path)
            .ok()
            .and_then(|raw| serde_json::from_slice::<PersistedSessionMemoryState>(&raw).ok())
            .and_then(|state| state.frozen_l1)
            .is_some_and(|l1| l1.scope == "shared")
    })
}

#[cfg(test)]
#[path = "sidecar_gc_tests.rs"]
mod tests;
