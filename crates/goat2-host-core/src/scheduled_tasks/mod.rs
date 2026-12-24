//! Persistent scheduled tasks (interval, fixed-time, and webhook triggers).
//!
//! Storage and CRUD ([ScheduledTaskService]) live in `goat2-host-ports::scheduled_tasks`.
//! The background ticker, dispatch runner, and webhook consumer live above host-core in
//! `goat2-host-scheduler` (P16-1 C1.4), installed through [crate::core::HostOptions::scheduler_runner].
//! The MCP write gate lives in `goat2-host-mcp-dispatch::scheduled_tasks::gate`.

use std::sync::Arc;

use async_trait::async_trait;

pub use goat2_host_ports::scheduled_tasks::*;

use crate::core::{Host, HostOptions};

const NO_SCHEDULER_RUNNER: &str =
    "This host was opened without its scheduled-task runner (goat2-host installs it).";

/// Background ticker, manual dispatch, wake cancellation, and webhook ingress implemented by
/// `goat2-host-scheduler` (L6) and installed by `goat2-host`.
#[async_trait]
pub trait SchedulerPort: Send + Sync + 'static {
    fn start_background(&self, service: &Arc<ScheduledTaskService>, host: &Host);

    fn start_webhook_consumer(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    );

    async fn run_now(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError>;

    async fn purge_wakes(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        task_id: &str,
        wakes: guards::ScheduleWakes,
    );

    /// Runs the task's gate script once without running the task. `script` and `timeout_ms` replace the stored ones.
    async fn test_gate(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        task_id: &str,
        script: Option<String>,
        timeout_ms: Option<u64>,
    ) -> Result<goat2_contracts::GateScriptTest, ScheduleError>;

    /// Lists declarative team routines stored under `<dataDir>/team-routines/` plus non-fatal parse issues.
    fn list_team_routines(
        &self,
        host: &Host,
    ) -> Result<goat2_contracts::TeamRoutinesListResult, ScheduleError>;
}

impl Host {
    /// Start the scheduled-task background ticker if a runner is installed.
    pub fn start_scheduler_background(&self) {
        if let Some(runner) = &self.inner.opts.scheduler_runner {
            runner.start_background(self.scheduled_tasks(), self);
        }
    }

    /// Start the scheduled-task webhook consumer if a runner is installed.
    pub fn start_scheduler_webhook_consumer(
        &self,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
        if let Some(runner) = &self.inner.opts.scheduler_runner {
            runner.start_webhook_consumer(self.scheduled_tasks(), self, gateway);
        }
    }

    /// Trigger a non-webhook scheduled task immediately through the installed runner.
    pub async fn run_scheduled_task_now(
        &self,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        let Some(runner) = &self.inner.opts.scheduler_runner else {
            return Err(ScheduleError::Internal(NO_SCHEDULER_RUNNER.to_owned()));
        };
        let bound = self
            .scheduled_tasks()
            .get_task(task_id)?
            .and_then(|task| task.bound_thread_id);
        let effect = runner.run_now(self.scheduled_tasks(), self, task_id, caller_project_id);
        if !bound.is_some_and(|id| self.is_bot_conversation(&goat2_contracts::ThreadId::new(id))) {
            return effect.await;
        }
        let write = self
            .bot_runtime()
            .begin_bot_write(self)
            .await
            .map_err(ScheduleError::PermissionDenied)?;
        let outcome = write.scope(self, effect).await;
        write.finish(self).await.map_err(ScheduleError::Internal)?;
        outcome
    }

    /// Cancel queued wakes of a deleted scheduled task through the installed runner.
    pub async fn purge_scheduled_task_wakes(&self, task_id: &str, wakes: guards::ScheduleWakes) {
        if let Some(runner) = &self.inner.opts.scheduler_runner {
            runner
                .purge_wakes(self.scheduled_tasks(), self, task_id, wakes)
                .await;
        }
    }

    /// [SchedulerPort::test_gate] through the installed runner.
    pub async fn test_gate_script(
        &self,
        task_id: &str,
        script: Option<String>,
        timeout_ms: Option<u64>,
    ) -> Result<goat2_contracts::GateScriptTest, ScheduleError> {
        let runner = (self.inner.opts.scheduler_runner.as_ref())
            .ok_or_else(|| ScheduleError::Internal(NO_SCHEDULER_RUNNER.to_owned()))?;
        runner
            .test_gate(self.scheduled_tasks(), self, task_id, script, timeout_ms)
            .await
    }

    /// List declarative team routines stored under `<dataDir>/team-routines/`.
    pub fn list_team_routines(
        &self,
    ) -> Result<goat2_contracts::TeamRoutinesListResult, ScheduleError> {
        let Some(runner) = &self.inner.opts.scheduler_runner else {
            return Err(ScheduleError::Internal(NO_SCHEDULER_RUNNER.to_owned()));
        };
        runner.list_team_routines(self)
    }
}

impl HostOptions {
    /// Installs the scheduled-task background runner (`goat2-host-scheduler`).
    pub fn with_scheduler_runner(mut self, runner: Arc<dyn SchedulerPort>) -> Self {
        self.scheduler_runner = Some(runner);
        self
    }
}

pub mod runner {
    pub(crate) use goat2_host_ports::scheduled_tasks::guards::ScheduleWakes;
}

pub mod quiet {
    use goat2_contracts::{RunId, RunOutcome, ThreadId};
    use goat2_host_ports::scheduled_tasks::quiet_endings::{
        is_silent_reply, run_carries_only_scheduled_inputs,
    };

    use crate::core::Host;

    /// A bot run's final answer is a silent marker that no one should see in the chat: the run
    /// completed, its answer is a silent marker, and it carried only scheduled firings.
    pub fn silent_scheduled_bot_answer(
        host: &Host,
        thread: &ThreadId,
        run: &RunId,
        outcome: &RunOutcome,
        last_answer: &str,
    ) -> bool {
        if *outcome != RunOutcome::Completed || !is_silent_reply(last_answer) {
            return false;
        }
        match host.store().read_after(thread, 0) {
            Ok(lines) => run_carries_only_scheduled_inputs(&lines, run),
            Err(err) => {
                tracing::warn!(%thread, %err, "silent bot answer: log unreadable; answer is sent");
                false
            }
        }
    }
}
