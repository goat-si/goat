//! Host-core's side of `crate::bot::watchdog` (goat2-host-bot): the work rows and stall answers the UI
//! commands read. The switch and the pure rules live in `goat2_host_ports::bot::watchdog`.

use goat2_contracts::{BotId, BotWorkRow, RunId, ThreadId};

use crate::core::Host;

pub use goat2_host_ports::bot::watchdog::*;

pub(crate) fn serves_rows(host: &Host) -> bool {
    host.bot_runtime().serves_rows(host)
}

pub fn work_rows(host: &Host, bot_id: &BotId) -> Vec<BotWorkRow> {
    host.bot_runtime().work_rows(host, bot_id)
}

pub(crate) fn stall_can_stop(
    host: &Host,
    thread: &ThreadId,
    run_id: &RunId,
    last_activity_at: &str,
) -> bool {
    host.bot_runtime()
        .stall_can_stop(host, thread, run_id, last_activity_at)
}

pub fn stall_wait(host: &Host, thread: &ThreadId, run_id: &RunId, last_activity_at: &str) -> bool {
    host.bot_runtime()
        .stall_wait(host, thread, run_id, last_activity_at)
}
