//! The durable `runAsCheck` ledger (`observed-checks.json`): claims, final states and in-flight marks.

use super::*;

impl ProjectScripts {
    /// Read observed check state for `(thread_id, run_id)` (v1 `readObservedCheckState`).
    pub fn read_observed_check_state(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
    ) -> ObservedCheckState {
        let guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = guard
            .file
            .entries
            .iter()
            .rev()
            .find(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        else {
            return ObservedCheckState {
                check: None,
                pending: guard
                    .in_flight
                    .contains(&(thread_id.clone(), run_id.clone())),
            };
        };
        if entry.check.status == ObservedCheckStatus::NotRun {
            return ObservedCheckState {
                check: None,
                pending: false,
            };
        }
        ObservedCheckState {
            pending: entry.check.status == ObservedCheckStatus::Running,
            check: Some(entry.check.clone()),
        }
    }

    /// Mark `(thread_id, run_id)` as having an observed-check worker queued BEFORE `run.finished`
    /// is appended, so a reader woken by `run.finished` never observes a premature `pending: false`.
    pub fn mark_in_flight(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .in_flight
            .insert((thread_id.clone(), run_id.clone()));
    }

    pub fn clear_in_flight(&self, thread_id: &ThreadId, run_id: &RunId) {
        self.checks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .in_flight
            .remove(&(thread_id.clone(), run_id.clone()));
    }

    /// Atomically claim `(thread_id, run_id)` if not yet present (v1 `INSERT ... ON CONFLICT DO NOTHING`).
    /// Returns `true` if this call inserted the row, `false` if already claimed.
    pub fn claim(&self, thread_id: &ThreadId, run_id: &RunId, check: ObservedCheck) -> bool {
        let mut guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        guard.in_flight.remove(&(thread_id.clone(), run_id.clone()));
        if guard
            .file
            .entries
            .iter()
            .any(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        {
            return false;
        }
        guard.file.entries.push(ObservedCheckEntry {
            thread_id: thread_id.clone(),
            run_id: run_id.clone(),
            check,
        });
        if guard.file.entries.len() > OBSERVED_CHECKS_MAX {
            let extra = guard.file.entries.len() - OBSERVED_CHECKS_MAX;
            guard.file.entries.drain(..extra);
        }
        self.persist_locked(&guard.file);
        true
    }

    /// Update an existing `Running` row to its final state (or `NotRun` / `Interrupted`).
    pub fn finish(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        status: ObservedCheckStatus,
        exit_code: Option<i32>,
        duration_ms: Option<u64>,
        output_tail: Option<String>,
    ) {
        let mut guard = self.checks.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = guard
            .file
            .entries
            .iter_mut()
            .rev()
            .find(|e| &e.thread_id == thread_id && &e.run_id == run_id)
        else {
            return;
        };
        if entry.check.status != ObservedCheckStatus::Running {
            return;
        }
        entry.check.status = status;
        entry.check.exit_code = exit_code;
        entry.check.duration_ms = duration_ms;
        entry.check.output_tail = output_tail;
        self.persist_locked(&guard.file);
    }

    pub(super) fn persist_locked(&self, file: &ObservedChecksFile) {
        let Ok(mut bytes) = serde_json::to_vec_pretty(file) else {
            return;
        };
        bytes.push(b'\n');
        if let Err(err) =
            goat2_host_kit::durable_fs::write_file_atomic_create_dirs(&self.checks_path, &bytes)
        {
            tracing::warn!(
                path = %self.checks_path.display(),
                %err,
                "failed to persist observed-checks.json"
            );
        }
    }
}
