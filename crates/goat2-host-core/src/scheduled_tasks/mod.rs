//! Persistent scheduled tasks (interval, fixed-time, and webhook triggers) and background
//! dispatch runner for GOAT 2.
//!
//! Storage lives in `<dataDir>/scheduled-tasks.sqlite` (WAL mode, foreign keys enabled).
//! Tasks are dispatched asynchronously into bound or freshly-created host threads without
//! ever blocking callers on an agent turn.
//!
//! The model (records, `ScheduleStore`, time) lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the CLI,
//! the MCP router and the runner all use it. The runner and its gate stay here.

pub(crate) mod gate;
pub(crate) mod quiet;
pub mod runner;
mod webhook_template;

#[cfg(test)]
mod cadence_tests;
#[cfg(test)]
mod tests;

pub use goat2_host_ports::scheduled_tasks::*;
pub use runner::ScheduledTaskService;

/// Add host-owned bot binding information at the serving boundary.
pub(crate) fn view_for_host(host: &crate::core::Host, mut view: TaskView) -> TaskView {
    view.routine_mode = view
        .bound_thread_id
        .as_deref()
        .filter(|id| {
            crate::bot::registry::is_bot_thread(host, &goat2_contracts::ThreadId::new(*id))
        })
        .map(|_| "check_in".to_owned());
    view
}
