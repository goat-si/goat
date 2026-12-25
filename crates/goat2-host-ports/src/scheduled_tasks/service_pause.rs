//! Pausing every routine of one thread at once.

use goat2_contracts::ThreadId;

use super::{ScheduleError, ScheduledTaskService};

impl ScheduledTaskService {
    /// Turns off the enabled routines bound to `thread`, all or none, and answers their ids. A run in progress goes on.
    pub fn pause_thread_automations(
        &self,
        thread: &ThreadId,
    ) -> Result<Vec<String>, ScheduleError> {
        let _writes = self.webhook_write_guard();
        let now = self.now_ms();
        let paused = (self.store().lock())
            .unwrap_or_else(|p| p.into_inner())
            .pause_tasks_by_bound_thread(thread.as_str(), now)?;
        if !paused.is_empty() {
            self.poke();
        }
        let ids = |webhooks_only: bool| {
            let kept = paused.iter().filter(move |task| !webhooks_only || task.1);
            kept.map(|task| task.0.clone()).collect::<Vec<_>>()
        };
        // The gateway stops taking requests for them.
        self.sync_webhook_endpoints_logged(&ids(true));
        Ok(ids(false))
    }
}

#[cfg(test)]
#[path = "service_pause_tests.rs"]
mod tests;
