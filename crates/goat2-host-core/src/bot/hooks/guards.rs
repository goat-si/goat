//! Host-core's side of `crate::bot::guards` (goat2-host-bot): the guard timers and the hooks the actor
//! and the MCP surfaces call ([crate::bot::runtime::BotRuntime]).

use goat2_contracts::{InputId, LogLine, RunId, ThreadId};

use crate::core::{ChildOutcome, Host};

pub use goat2_host_ports::bot::guard_options::GuardOptions;

pub fn nudge_is_stale(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    host.bot_runtime().nudge_is_stale(host, thread, run)
}

pub fn schedule_created(host: &Host, run: &RunId) {
    host.bot_runtime().schedule_created(host, run)
}

pub fn schedule_finished(host: &Host, run: &RunId) {
    host.bot_runtime().schedule_finished(host, run)
}

pub async fn check_promise(host: &Host, thread: &ThreadId, run: &RunId, answer: &str) {
    host.bot_runtime()
        .check_promise(host, thread, run, answer)
        .await
}

pub fn watch_child_report(
    host: &Host,
    thread: &ThreadId,
    outcome: &ChildOutcome,
    title: &str,
    input: &InputId,
    run: Option<RunId>,
) {
    host.bot_runtime()
        .watch_child_report(host, thread, outcome, title, input, run)
}

pub fn observed(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    host.bot_runtime().observed(host, thread, lines)
}
