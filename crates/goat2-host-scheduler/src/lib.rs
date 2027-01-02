//! GOAT 2 host: scheduled task background ticker, dispatch runner, watch settlement, and webhook
//! consumer, moved up out of `goat2-host-core` (P16-1 C1.4).
//!
//! `goat2-host-core` reaches this crate only through [goat2_host_core::scheduled_tasks::SchedulerPort],
//! which [SchedulerDispatch] implements and `goat2-host` installs on [HostOptions::with_scheduler_runner].

// Linked so its isolation runs before the tests.
#[cfg(test)]
use goat2_host_testkit as _;

use std::sync::Arc;

use async_trait::async_trait;
use goat2_host_core::api::{Command, CommandError, CommandValue};
use goat2_host_core::core::Host;
use goat2_host_core::scheduled_tasks::{
    RunNowOutcome, ScheduleError, ScheduledTaskService, SchedulerPort, guards::ScheduleWakes,
};

pub mod app_events;
pub mod auto_resume;
pub mod auto_resume_http;
pub mod email_trigger;
pub mod gate_script;
mod gate_test;
pub mod mcp_event_trigger;
pub mod quiet;
pub mod runner;
pub mod team_routines;
pub mod thread_event_trigger;
mod webhook_filter;

// Path aliases so moved files keep resolving `crate::...` paths cleanly.
pub(crate) use goat2_host_core::{api, bot, core, gateway, util};
#[cfg(test)]
pub(crate) use goat2_host_core::{engine, stall, store, test_store};
#[cfg(test)]
pub(crate) use goat2_host_ports::scheduled_tasks::*;
#[cfg(not(test))]
pub(crate) use goat2_host_ports::scheduled_tasks::{
    LastRunRecord, RunSettlement, ScheduleClock, ScheduleStore, StoredSchedule, TaskRecord,
    WebhookDeliveryRecord, time,
};

/// Installs the scheduled-task background runner on [HostOptions::with_scheduler_runner].
pub struct SchedulerDispatch;

#[async_trait]
impl SchedulerPort for SchedulerDispatch {
    fn start_background(&self, service: &Arc<ScheduledTaskService>, host: &Host) {
        let runner = runner::Runner(Arc::clone(service));
        runner.start_background(host);
        // B-15: `mcp_event` routines fire from the host's `goat://mcp/events` bus.
        mcp_event_trigger::start(&runner, host);
        // L1-P2-03: opt-in thread auto-resume with fire-time standing verification.
        auto_resume::start(host);
    }

    fn start_webhook_consumer(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        gateway: Arc<crate::gateway::store::GatewayStore>,
    ) {
        runner::Runner(Arc::clone(service)).start_webhook_consumer(host, gateway);
    }

    async fn run_now(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        task_id: &str,
        caller_project_id: Option<&str>,
    ) -> Result<RunNowOutcome, ScheduleError> {
        runner::Runner(Arc::clone(service))
            .run_now(host, task_id, caller_project_id)
            .await
    }

    async fn purge_wakes(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        task_id: &str,
        wakes: ScheduleWakes,
    ) {
        runner::Runner(Arc::clone(service))
            .purge_wakes(host, task_id, wakes)
            .await;
    }

    async fn test_gate(
        &self,
        service: &Arc<ScheduledTaskService>,
        host: &Host,
        frame: Command,
    ) -> Result<CommandValue, CommandError> {
        gate_test::answer(service, host, frame).await
    }

    fn list_team_routines(
        &self,
        host: &Host,
    ) -> Result<goat2_contracts::TeamRoutinesListResult, ScheduleError> {
        team_routines::list_team_routines_for_ui(&host.options().data_dir.join("team-routines"))
    }
}

#[cfg(test)]
pub(crate) mod scheduled_tasks {
    #[allow(unused_imports)] // reason: re-exported for moved test modules
    pub use goat2_host_ports::scheduled_tasks::*;
}

#[cfg(test)]
mod app_event_tests;
#[cfg(test)]
mod cadence_tests;
#[cfg(test)]
mod gateway_routine_tests;
mod gateway_webhook_tests;
#[cfg(test)]
mod outbound_webhook_tests;
#[cfg(test)]
mod part8_autonomy_tests;
#[cfg(test)]
mod semantic_webhook_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod webhook_durability_tests;
