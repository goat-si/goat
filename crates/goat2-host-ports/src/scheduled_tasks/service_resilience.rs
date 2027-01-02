//! Resilience service methods (`set_overrun_policy`, `resilience_state`, view enrichment) kept
//! outside `service.rs` to stay below the file-size ratchet.

use super::time::format_rfc3339_ms;
use super::{
    OverrunPolicy, RoutineResilience, ScheduleError, ScheduleStore, ScheduledTaskService,
    TaskRecord, TaskView,
};

pub(super) fn attach_resilience_view(
    store: &ScheduleStore,
    record: &TaskRecord,
    view: &mut TaskView,
) -> Result<(), ScheduleError> {
    let resilience = store.resilience_state(&record.id)?.unwrap_or_default();
    if record.schedule.is_periodic() {
        view.overrun_policy = Some(resilience.overrun_policy);
    }
    if resilience.consecutive_failures > 0 {
        view.consecutive_failures = Some(resilience.consecutive_failures);
    }
    view.auto_disabled_at = resilience.auto_disabled_at_ms.map(format_rfc3339_ms);
    if resilience.skipped_overrun_count > 0 {
        view.skipped_overrun_count = Some(resilience.skipped_overrun_count);
    }
    view.last_overrun_skip = resilience.last_overrun_skip;
    Ok(())
}

impl ScheduledTaskService {
    /// Persist a periodic routine's `overrun_policy` (`skip_next_run` or `coalesce_one`).
    pub fn set_overrun_policy(
        &self,
        id: &str,
        caller_project_id: Option<&str>,
        policy: OverrunPolicy,
    ) -> Result<TaskView, ScheduleError> {
        let now_ms = self.now_ms();
        let view = {
            let mut store = self.store().lock().unwrap_or_else(|p| p.into_inner());
            let task = store.get_task(id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{id}' not found"))
            })?;
            task.check_caller(caller_project_id)?;
            store.set_overrun_policy(&task.id, policy, now_ms)?;
            let updated = store.get_task(id)?.ok_or_else(|| {
                ScheduleError::NotFound(format!("scheduled task '{id}' not found"))
            })?;
            let mut view = updated.to_view();
            attach_resilience_view(&store, &updated, &mut view)?;
            view
        };
        self.poke();
        Ok(view)
    }

    /// Read persisted failure-streak and overrun telemetry state for `id`.
    pub fn resilience_state(&self, id: &str) -> Result<Option<RoutineResilience>, ScheduleError> {
        let store = self.store().lock().unwrap_or_else(|p| p.into_inner());
        store.resilience_state(id)
    }

    /// Sync webhook endpoints after an automatic circuit-breaker disable without failing the caller.
    pub fn sync_webhook_endpoints_after_auto_disable(&self, id: &str) {
        self.sync_webhook_endpoints_logged(std::slice::from_ref(&id.to_owned()));
    }
}
