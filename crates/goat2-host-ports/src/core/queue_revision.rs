//! Durable monotonic `queueRevision` CAS store, hold state, and snapshot builder for queued-turn
//! RPCs (`thread.queue.{hold,reorder,edit,cancel,list}` and legacy `queue.*`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use goat2_contracts::{Fold, QueuedInput, ThreadId, ThreadQueueSnapshot};
use serde_json::json;

use crate::api::{CommandError, Reason, command_error};

const HELD_QUEUES_FILE: &str = "held-queues.json";
const QUEUE_REVISIONS_FILE: &str = "queue-revisions.json";
static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Combined per-thread held-queue set and durable monotonic `queueRevision` table.
///
/// Storing both under the existing `Inner.held_queues` mutex avoids adding any new field or lock
/// to `goat2-host-core`'s `Inner` struct while keeping revisions strictly monotonic across host
/// restarts (including hold/resume toggles that do not append a log line).
#[derive(Debug, Default)]
pub struct QueueHoldStore {
    held: HashSet<ThreadId>,
    revisions: HashMap<ThreadId, u64>,
    dirty_gen: u64,
    flushed_gen: u64,
    data_dir: Option<PathBuf>,
}

impl QueueHoldStore {
    pub fn load(data_dir: &Path) -> Self {
        let held = read_json_file::<Vec<ThreadId>>(&data_dir.join(HELD_QUEUES_FILE))
            .unwrap_or_default()
            .into_iter()
            .collect();
        let revisions =
            read_json_file::<HashMap<ThreadId, u64>>(&data_dir.join(QUEUE_REVISIONS_FILE))
                .unwrap_or_default();
        Self {
            held,
            revisions,
            dirty_gen: 0,
            flushed_gen: 0,
            data_dir: Some(data_dir.to_path_buf()),
        }
    }

    pub fn is_held(&self, id: &ThreadId) -> bool {
        self.held.contains(id)
    }

    /// Current monotonic queue revision for `id`.
    ///
    /// Purely driven by persisted queue/hold mutations (never floored by unrelated `applied_seq`
    /// log appends such as `ItemCompleted` or `GoalUpdated`, so active turns never cause spurious
    /// CAS conflicts).
    pub fn current_revision(&self, id: &ThreadId, _applied_seq: u64) -> u64 {
        self.revisions.get(id).copied().unwrap_or(0)
    }

    /// Import remapped queues before their threads become visible. Persist holds
    /// first, so an interrupted batch can only leave a held, revisionless row.
    /// Replaying the batch completes that row without incrementing a source CAS.
    pub fn restore_queues(
        &mut self,
        data_dir: &Path,
        queues: &[(ThreadId, bool, u64)],
    ) -> std::io::Result<()> {
        use goat2_host_kit::durable_fs::write_file_atomic;
        let mut held = self.held.clone();
        let mut revisions = self.revisions.clone();
        for (id, stop, revision) in queues {
            if *revision > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER
                || (*stop && *revision == 0)
                || (held.contains(id) && !stop)
                || revisions
                    .get(id)
                    .is_some_and(|prior| prior != revision || held.contains(id) != *stop)
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "conflicting restored queue",
                ));
            }
            if *stop {
                held.insert(id.clone());
            }
            if *revision != 0 {
                revisions.insert(id.clone(), *revision);
            }
        }
        if held != self.held {
            write_file_atomic(
                &data_dir.join(HELD_QUEUES_FILE),
                &serde_json::to_vec(&held)?,
            )?;
            self.held = held;
        }
        if revisions != self.revisions {
            write_file_atomic(
                &data_dir.join(QUEUE_REVISIONS_FILE),
                &serde_json::to_vec(&revisions)?,
            )?;
            self.revisions = revisions;
            self.data_dir = Some(data_dir.to_path_buf());
            self.dirty_gen = self.dirty_gen.saturating_add(1);
            self.flushed_gen = self.dirty_gen;
        }
        Ok(())
    }

    /// Advance the monotonic queue revision for `id` and persist atomically before updating
    /// in-memory state so disk and memory never diverge on write failure.
    pub fn bump_revision(
        &mut self,
        data_dir: &Path,
        id: &ThreadId,
        _applied_seq: u64,
    ) -> std::io::Result<u64> {
        let next = self
            .revisions
            .get(id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1)
            .min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);
        let mut next_map = self.revisions.clone();
        next_map.insert(id.clone(), next);
        write_json_atomic(&data_dir.join(QUEUE_REVISIONS_FILE), &next_map)?;
        self.revisions = next_map;
        self.data_dir = Some(data_dir.to_path_buf());
        self.dirty_gen = self.dirty_gen.saturating_add(1);
        self.flushed_gen = self.dirty_gen;
        Ok(next)
    }

    /// Advance the monotonic queue revision for `id` in memory only (O(1), zero disk I/O),
    /// marking the store dirty for a coalesced/debounced background flush.
    ///
    /// Durability tradeoff: explicit hold/forget/restore mutations remain synchronously written
    /// to disk, and `Drop` flushes any remaining dirty revisions on clean shutdown; a hard
    /// `SIGKILL` within the debounce window (50 ms) may lose an unflushed revision bump.
    pub fn bump_revision_in_memory(&mut self, data_dir: &Path, id: &ThreadId) -> u64 {
        let next = self
            .revisions
            .get(id)
            .copied()
            .unwrap_or(0)
            .saturating_add(1)
            .min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);
        self.revisions.insert(id.clone(), next);
        self.data_dir = Some(data_dir.to_path_buf());
        self.dirty_gen = self.dirty_gen.saturating_add(1);
        next
    }

    /// Snapshot pending revision changes for out-of-lock serialization and temp-file writing.
    /// Returns `None` when disk is already caught up with in-memory state.
    pub fn snapshot_dirty_revisions(&self) -> Option<(u64, PathBuf, HashMap<ThreadId, u64>)> {
        if self.dirty_gen <= self.flushed_gen {
            return None;
        }
        let dir = self.data_dir.clone()?;
        Some((self.dirty_gen, dir, self.revisions.clone()))
    }

    /// Atomically commit a previously written temp file for `snap_gen` while holding the
    /// `QueueHoldStore` lock. Only renames if `snap_gen > self.flushed_gen`, preventing a stale
    /// background write from overwriting a newer synchronous `set_held`/`forget`/`restore_queues`
    /// write. Always cleans up `tmp_path` on stale skip or rename error.
    pub fn commit_revisions_temp(
        &mut self,
        snap_gen: u64,
        tmp_path: &Path,
        target_path: &Path,
    ) -> std::io::Result<bool> {
        if snap_gen <= self.flushed_gen {
            let _ = std::fs::remove_file(tmp_path);
            return Ok(false);
        }
        if let Err(err) = std::fs::rename(tmp_path, target_path) {
            let _ = std::fs::remove_file(tmp_path);
            return Err(err);
        }
        self.flushed_gen = snap_gen;
        Ok(true)
    }

    /// Update the persisted hold flag for `id`. When the flag changes, advances and persists the
    /// monotonic queue revision too. Returns `(changed, current_or_new_revision)`.
    pub fn set_held(
        &mut self,
        data_dir: &Path,
        id: &ThreadId,
        held: bool,
        applied_seq: u64,
    ) -> std::io::Result<(bool, u64)> {
        let currently_held = self.held.contains(id);
        if currently_held == held {
            return Ok((false, self.current_revision(id, applied_seq)));
        }
        let mut next_held = self.held.clone();
        if held {
            next_held.insert(id.clone());
        } else {
            next_held.remove(id);
        }
        let ids: Vec<&ThreadId> = next_held.iter().collect();
        write_json_atomic(&data_dir.join(HELD_QUEUES_FILE), &ids)?;
        let rev = self.bump_revision(data_dir, id, applied_seq)?;
        self.held = next_held;
        Ok((true, rev))
    }

    /// Remove persisted hold and revision entries when a thread is deleted.
    pub fn forget(&mut self, data_dir: &Path, id: &ThreadId) -> std::io::Result<()> {
        let held_removed = self.held.remove(id);
        let rev_removed = self.revisions.remove(id).is_some();
        if rev_removed {
            // Advance dirty_gen before any disk I/O so an early error writing held-queues.json
            // still leaves dirty_gen > flushed_gen for a later flush or Drop.
            self.data_dir = Some(data_dir.to_path_buf());
            self.dirty_gen = self.dirty_gen.saturating_add(1);
        }
        if held_removed {
            let ids: Vec<&ThreadId> = self.held.iter().collect();
            write_json_atomic(&data_dir.join(HELD_QUEUES_FILE), &ids)?;
        }
        if rev_removed {
            write_json_atomic(&data_dir.join(QUEUE_REVISIONS_FILE), &self.revisions)?;
            self.flushed_gen = self.dirty_gen;
        }
        Ok(())
    }
}

impl Drop for QueueHoldStore {
    fn drop(&mut self) {
        if self.dirty_gen > self.flushed_gen
            && let Some(dir) = &self.data_dir
        {
            let _ = write_json_atomic(&dir.join(QUEUE_REVISIONS_FILE), &self.revisions);
            self.flushed_gen = self.dirty_gen;
        }
    }
}

/// Serialize `revisions` to a unique temporary file beside `queue-revisions.json` without holding
/// the `QueueHoldStore` lock. Pair with [QueueHoldStore::commit_revisions_temp].
pub fn write_revisions_temp_file(
    data_dir: &Path,
    revisions: &HashMap<ThreadId, u64>,
) -> std::io::Result<(PathBuf, PathBuf)> {
    let target = data_dir.join(QUEUE_REVISIONS_FILE);
    let tmp = write_json_temp(&target, revisions)?;
    Ok((tmp, target))
}

/// Verify optimistic CAS on `expected_queue_revision` against `current_revision`.
#[allow(clippy::result_large_err)] // reason: CommandError is the standard host command error type
pub fn check_queue_revision_cas(
    current_revision: u64,
    expected_queue_revision: Option<u64>,
) -> Result<(), CommandError> {
    if let Some(expected) = expected_queue_revision
        && expected != current_revision
    {
        let mut err = command_error(
            Reason::QueueRevisionMismatch,
            format!(
                "queue revision mismatch: expected {expected}, current is {current_revision}; refresh the queue and retry"
            ),
        );
        err.details = Some(json!({
            "expectedQueueRevision": expected,
            "currentQueueRevision": current_revision,
        }));
        return Err(err);
    }
    Ok(())
}

/// Pending queued inputs excluding inputs already carried by the active run.
pub fn pending_queued_inputs(fold: &Fold) -> Vec<QueuedInput> {
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .cloned()
        .collect()
}

/// Build the wire snapshot returned by all queued-turn RPCs.
pub fn build_queue_snapshot(
    thread_id: ThreadId,
    queue_revision: u64,
    held: bool,
    fold: &Fold,
) -> ThreadQueueSnapshot {
    ThreadQueueSnapshot {
        thread_id,
        queue_revision,
        held,
        queued_inputs: pending_queued_inputs(fold),
    }
}

fn read_json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_json_temp<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    Ok(tmp)
}

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let tmp = write_json_temp(path, value)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_survive_restart_ignore_unrelated_applied_seq_and_never_regress() {
        let dir = tempfile::tempdir().unwrap();
        let tid = ThreadId::new("thr_cas_1");
        let mut store = QueueHoldStore::load(dir.path());
        assert_eq!(store.current_revision(&tid, 4), 0);
        let (changed, r1) = store.set_held(dir.path(), &tid, true, 4).unwrap();
        assert!(changed);
        assert_eq!(r1, 1);
        // Unrelated non-queue log appends (applied_seq advancing to 99) must NOT change queueRevision.
        assert_eq!(store.current_revision(&tid, 99), 1);
        let (changed_again, r1_same) = store.set_held(dir.path(), &tid, true, 99).unwrap();
        assert!(!changed_again);
        assert_eq!(r1_same, 1);
        let (released, r2) = store.set_held(dir.path(), &tid, false, 99).unwrap();
        assert!(released);
        assert_eq!(r2, 2);

        let reloaded = QueueHoldStore::load(dir.path());
        assert!(!reloaded.is_held(&tid));
        assert_eq!(reloaded.current_revision(&tid, 99), 2);
        assert!(check_queue_revision_cas(2, Some(2)).is_ok());
        let mismatch = check_queue_revision_cas(2, Some(1)).unwrap_err();
        assert_eq!(mismatch.reason, "queue_revision_mismatch");
        assert!(mismatch.retryable);
        assert_eq!(
            mismatch.details,
            Some(json!({ "expectedQueueRevision": 1, "currentQueueRevision": 2 }))
        );
    }

    #[test]
    fn in_memory_bumps_coalesce_skip_stale_commits_and_flush_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let tid = ThreadId::new("thr_coalesce_1");
        {
            let mut store = QueueHoldStore::load(dir.path());
            assert_eq!(store.bump_revision_in_memory(dir.path(), &tid), 1);
            assert_eq!(store.bump_revision_in_memory(dir.path(), &tid), 2);
            // Nothing written to disk yet before flush.
            assert!(!dir.path().join(QUEUE_REVISIONS_FILE).exists());
            let (snap_gen, snap_dir, snap_map) = store.snapshot_dirty_revisions().unwrap();
            let (tmp_stale, target) = write_revisions_temp_file(&snap_dir, &snap_map).unwrap();

            // A synchronous set_held advances and persists revision 3 ahead of the stale temp.
            let (changed, rev3) = store.set_held(dir.path(), &tid, true, 10).unwrap();
            assert!(changed);
            assert_eq!(rev3, 3);

            // Committing the stale temp must be skipped and must remove its temp file.
            assert!(
                !store
                    .commit_revisions_temp(snap_gen, &tmp_stale, &target)
                    .unwrap()
            );
            assert!(!tmp_stale.exists());
            assert_eq!(
                QueueHoldStore::load(dir.path()).current_revision(&tid, 10),
                3
            );

            // Another in-memory bump (rev 4) stays dirty until Drop flushes it cleanly.
            assert_eq!(store.bump_revision_in_memory(dir.path(), &tid), 4);
            assert_eq!(
                QueueHoldStore::load(dir.path()).current_revision(&tid, 10),
                3
            );
        }
        let reloaded = QueueHoldStore::load(dir.path());
        assert!(reloaded.is_held(&tid));
        assert_eq!(reloaded.current_revision(&tid, 10), 4);
    }
}
