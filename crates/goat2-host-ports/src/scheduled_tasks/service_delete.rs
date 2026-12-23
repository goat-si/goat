//! Deleting one routine (split out of `service.rs` to keep it under the file-size ratchet).

use goat2_contracts::ThreadId;

use super::guards::{ScheduleWakes, add_wake};
use super::{ScheduleError, ScheduledTaskService, TaskRecord};

impl ScheduledTaskService {
    /// Delete a scheduled task by ID, enforcing `caller_project_id` match when provided.
    /// Returns `Ok(true)` if deleted, `Ok(false)` if not found.
    pub fn delete_task(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<bool, ScheduleError> {
        self.delete_task_checked(id, caller_project_id, |_| Ok(()))
    }

    /// [Self::delete_task] when `check` allows it, asked with the stored routine under the store lock.
    pub fn delete_task_checked(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
        check: impl FnOnce(&TaskRecord) -> Result<(), ScheduleError>,
    ) -> Result<bool, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let deleted = {
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            let Some(existing) = store.get_task(id)? else {
                return Ok(false);
            };
            if let Some(caller_pid) = caller_project_id
                && existing.project_id != caller_pid
            {
                return Err(ScheduleError::PermissionDenied(format!(
                    "scheduled task '{id}' belongs to a different project"
                )));
            }
            check(&existing)?;
            let was_webhook = existing.schedule.is_webhook();
            (store.delete_task(id)?, was_webhook)
        };
        let (deleted, was_webhook) = deleted;
        if deleted {
            self.poke();
        }
        if deleted && was_webhook {
            self.sync_webhook_endpoints_logged(&[id.to_owned()]);
        }
        Ok(deleted)
    }

    /// [Self::delete_task] that also returns the stored, unfinished firings of the deleted task
    /// (its records go with it); the caller hands them to `purge_wakes` after letting go of
    /// any thread fence it holds.
    pub fn delete_task_with_wakes(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
        check: impl FnOnce(&TaskRecord) -> Result<(), ScheduleError>,
    ) -> Result<Option<ScheduleWakes>, ScheduleError> {
        let task = self
            .store()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_task(id)?;
        if !self.delete_task_checked(id, caller_project_id, check)? {
            return Ok(None);
        }
        let open = task
            .iter()
            .flat_map(|t| t.recent_runs.iter().chain(&t.last_run));
        let mut wakes = ScheduleWakes::new();
        for run in open.filter(|run| run.completed_at.is_none()) {
            if let Some(thread) = &run.thread_id {
                add_wake(&mut wakes, ThreadId::new(thread.clone()), &run.firing_id);
            }
        }
        Ok(Some(wakes))
    }
}
