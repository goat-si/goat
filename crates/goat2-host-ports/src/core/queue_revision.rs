//! Durable monotonic `queueRevision` CAS store, hold state, and snapshot builder for queued-turn
//! RPCs (`thread.queue.{hold,reorder,edit,cancel,list}` and legacy `queue.*`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use goat2_contracts::{Fold, QueuedInput, ThreadId, ThreadQueueSnapshot};
use serde_json::json;

use crate::api::{CommandError, Reason, command_error};

const HELD_QUEUES_FILE: &str = "held-queues.json";
const QUEUE_REVISIONS_FILE: &str = "queue-revisions.json";

/// Combined per-thread held-queue set and durable monotonic `queueRevision` table.
///
/// Storing both under the existing `Inner.held_queues` mutex avoids adding any new field or lock
/// to `goat2-host-core`'s `Inner` struct while keeping revisions strictly monotonic across host
/// restarts (including hold/resume toggles that do not append a log line).
#[derive(Debug, Default)]
pub struct QueueHoldStore {
    held: HashSet<ThreadId>,
    revisions: HashMap<ThreadId, u64>,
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
        Self { held, revisions }
    }

    pub fn is_held(&self, id: &ThreadId) -> bool {
        self.held.contains(id)
    }

    /// Current monotonic queue revision for `id`, floored at `applied_seq`.
    pub fn current_revision(&self, id: &ThreadId, applied_seq: u64) -> u64 {
        self.revisions
            .get(id)
            .copied()
            .unwrap_or(0)
            .max(applied_seq)
    }

    /// Advance the monotonic queue revision for `id` (strictly greater than both prior stored
    /// revision and `applied_seq`) and persist atomically.
    pub fn bump_revision(
        &mut self,
        data_dir: &Path,
        id: &ThreadId,
        applied_seq: u64,
    ) -> std::io::Result<u64> {
        let next = self
            .current_revision(id, applied_seq)
            .saturating_add(1)
            .min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);
        self.revisions.insert(id.clone(), next);
        write_json_atomic(&data_dir.join(QUEUE_REVISIONS_FILE), &self.revisions)?;
        Ok(next)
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
        let changed = if held {
            self.held.insert(id.clone())
        } else {
            self.held.remove(id)
        };
        if !changed {
            return Ok((false, self.current_revision(id, applied_seq)));
        }
        let ids: Vec<&ThreadId> = self.held.iter().collect();
        write_json_atomic(&data_dir.join(HELD_QUEUES_FILE), &ids)?;
        let rev = self.bump_revision(data_dir, id, applied_seq)?;
        Ok((true, rev))
    }

    /// Remove persisted hold and revision entries when a thread is deleted.
    pub fn forget(&mut self, data_dir: &Path, id: &ThreadId) -> std::io::Result<()> {
        let held_removed = self.held.remove(id);
        let rev_removed = self.revisions.remove(id).is_some();
        if held_removed {
            let ids: Vec<&ThreadId> = self.held.iter().collect();
            write_json_atomic(&data_dir.join(HELD_QUEUES_FILE), &ids)?;
        }
        if rev_removed {
            write_json_atomic(&data_dir.join(QUEUE_REVISIONS_FILE), &self.revisions)?;
        }
        Ok(())
    }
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

fn write_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec(value)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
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
    fn revisions_survive_restart_and_never_regress_after_hold_toggles() {
        let dir = tempfile::tempdir().unwrap();
        let tid = ThreadId::new("thr_cas_1");
        let mut store = QueueHoldStore::load(dir.path());
        assert_eq!(store.current_revision(&tid, 4), 4);
        let (changed, r1) = store.set_held(dir.path(), &tid, true, 4).unwrap();
        assert!(changed);
        assert_eq!(r1, 5);
        let (changed_again, r1_same) = store.set_held(dir.path(), &tid, true, 4).unwrap();
        assert!(!changed_again);
        assert_eq!(r1_same, 5);
        let (released, r2) = store.set_held(dir.path(), &tid, false, 4).unwrap();
        assert!(released);
        assert_eq!(r2, 6);

        let reloaded = QueueHoldStore::load(dir.path());
        assert!(!reloaded.is_held(&tid));
        assert_eq!(reloaded.current_revision(&tid, 4), 6);
        assert!(check_queue_revision_cas(6, Some(6)).is_ok());
        let mismatch = check_queue_revision_cas(6, Some(5)).unwrap_err();
        assert_eq!(mismatch.reason, "queue_revision_mismatch");
        assert!(mismatch.retryable);
        assert_eq!(
            mismatch.details,
            Some(json!({ "expectedQueueRevision": 5, "currentQueueRevision": 6 }))
        );
    }
}
