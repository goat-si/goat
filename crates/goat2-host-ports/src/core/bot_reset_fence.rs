//! Durable bot memory-reset fence (`<dataDir>/bots/<botId>/memory_reset.json`).
//!
//! Persists a monotonic `reset_epoch`, an `in_progress` marker, and every provider
//! `engine_ref.id` that existed on any thread belonging to a bot BEFORE `reset_bot_memory`
//! begins mutating memory. This guarantees:
//! - Concurrent in-flight starts observe the bumped `reset_epoch` / `in_progress` under the
//!   memory send fence and shut down instead of admitting pre-wipe sessions.
//! - Stopped sessions, evicted actors, and post-restart sessions never resume a pre-wipe
//!   provider context window.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotMemoryResetFence {
    #[serde(default)]
    reset_epoch: u64,
    #[serde(default)]
    in_progress: bool,
    #[serde(default)]
    reset_at: String,
    #[serde(default)]
    invalidated_refs: BTreeSet<String>,
}

fn fence_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir.join("bots").join(bot_id).join("memory_reset.json")
}

fn read_fence(path: &Path) -> BotMemoryResetFence {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return BotMemoryResetFence::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_fence(path: &Path, fence: &BotMemoryResetFence) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_vec_pretty(fence)
        .map_err(|err| std::io::Error::other(format!("serialize memory_reset.json: {err}")))?;
    let tmp = path.with_extension(format!("json.tmp.{}", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, body)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// Current monotonic reset epoch for `bot_id` (0 if never reset).
pub fn current_epoch(data_dir: &Path, bot_id: &str) -> u64 {
    read_fence(&fence_path(data_dir, bot_id)).reset_epoch
}

/// Returns `true` while a `reset_bot_memory` operation for `bot_id` is in progress.
pub fn is_in_progress(data_dir: &Path, bot_id: &str) -> bool {
    read_fence(&fence_path(data_dir, bot_id)).in_progress
}

/// Step 1 of `reset_bot_memory`: atomically bump `reset_epoch`, mark `in_progress = true`, and
/// durably record all `engine_refs` BEFORE any memory file is deleted.
pub fn begin_reset(
    data_dir: &Path,
    bot_id: &str,
    engine_refs: impl IntoIterator<Item = String>,
) -> std::io::Result<u64> {
    let path = fence_path(data_dir, bot_id);
    let mut fence = read_fence(&path);
    fence.reset_epoch = fence.reset_epoch.saturating_add(1);
    fence.in_progress = true;
    fence.reset_at = chrono::Utc::now().to_rfc3339();
    for r in engine_refs {
        if !r.trim().is_empty() {
            fence.invalidated_refs.insert(r);
        }
    }
    write_fence(&path, &fence)?;
    Ok(fence.reset_epoch)
}

/// Final step of `reset_bot_memory`: mark `in_progress = false` ONLY if `reset_epoch` still
/// matches `expected_epoch`, keeping `reset_epoch` and `invalidated_refs` durably persisted so an
/// older reset can never lift a newer reset's fence.
pub fn finish_reset(data_dir: &Path, bot_id: &str, expected_epoch: u64) -> std::io::Result<()> {
    let path = fence_path(data_dir, bot_id);
    let mut fence = read_fence(&path);
    if fence.reset_epoch != expected_epoch {
        return Ok(());
    }
    fence.in_progress = false;
    write_fence(&path, &fence)
}

/// A `reset_bot_memory` that failed before it changed any memory (the memory store's preflight
/// refused, or a live session could not be withdrawn) lifts `in_progress` for `expected_epoch`, so
/// the bot is not fenced forever by a reset that never happened. Like [finish_reset] it keeps
/// `reset_epoch` and `invalidated_refs` (sessions that were already withdrawn start fresh) and never
/// lifts a newer reset's fence.
pub fn abort_reset(data_dir: &Path, bot_id: &str, expected_epoch: u64) -> std::io::Result<()> {
    finish_reset(data_dir, bot_id, expected_epoch)
}

/// Lists every `(bot_id, reset_epoch)` whose durable `memory_reset.json` still has
/// `in_progress == true` (e.g. after a host crash mid-reset), so host startup can finish recovery
/// and clear `in_progress` bound to that exact epoch.
pub fn list_in_progress_resets(data_dir: &Path) -> Vec<(String, u64)> {
    let bots_dir = data_dir.join("bots");
    let Ok(entries) = std::fs::read_dir(&bots_dir) else {
        return Vec::new();
    };
    let mut pending = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        let Some(bot_id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if bot_id.starts_with('.') {
            continue;
        }
        let fence = read_fence(&entry.path().join("memory_reset.json"));
        if fence.in_progress {
            pending.push((bot_id, fence.reset_epoch));
        }
    }
    pending.sort_by(|a, b| a.0.cmp(&b.0));
    pending
}

/// Returns `true` if `engine_ref_id` predates a durable `reset_bot_memory` for `bot_id` (or a
/// reset is currently in progress) and must not be resumed.
pub fn invalidates_ref(data_dir: &Path, bot_id: &str, engine_ref_id: &str) -> bool {
    if engine_ref_id.trim().is_empty() {
        return false;
    }
    let fence = read_fence(&fence_path(data_dir, bot_id));
    fence.in_progress || fence.invalidated_refs.contains(engine_ref_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_fence_tracks_epoch_in_progress_and_invalidated_refs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(current_epoch(dir.path(), "goat"), 0);
        assert!(!is_in_progress(dir.path(), "goat"));

        let ep1 = begin_reset(dir.path(), "goat", ["ref-old-1".to_owned()]).unwrap();
        assert_eq!(ep1, 1);
        assert!(is_in_progress(dir.path(), "goat"));
        assert_eq!(
            list_in_progress_resets(dir.path()),
            vec![("goat".to_owned(), 1)]
        );
        assert!(invalidates_ref(dir.path(), "goat", "ref-old-1"));
        assert!(invalidates_ref(
            dir.path(),
            "goat",
            "any-ref-while-in-progress"
        ));

        // Stale epoch must NOT lift in_progress!
        finish_reset(dir.path(), "goat", 0).unwrap();
        assert!(is_in_progress(dir.path(), "goat"));

        finish_reset(dir.path(), "goat", ep1).unwrap();
        assert!(!is_in_progress(dir.path(), "goat"));
        assert!(list_in_progress_resets(dir.path()).is_empty());
        assert!(invalidates_ref(dir.path(), "goat", "ref-old-1"));
        assert!(!invalidates_ref(dir.path(), "goat", "ref-fresh-2"));
        assert!(!invalidates_ref(dir.path(), "other", "ref-old-1"));

        let ep2 = begin_reset(dir.path(), "goat", ["ref-old-2".to_owned()]).unwrap();
        assert_eq!(ep2, 2);
        finish_reset(dir.path(), "goat", ep1).unwrap();
        assert!(
            is_in_progress(dir.path(), "goat"),
            "older epoch finish must not clear newer in_progress reset"
        );
        finish_reset(dir.path(), "goat", ep2).unwrap();
        assert!(!is_in_progress(dir.path(), "goat"));
        assert!(invalidates_ref(dir.path(), "goat", "ref-old-1"));
        assert!(invalidates_ref(dir.path(), "goat", "ref-old-2"));
    }
}
