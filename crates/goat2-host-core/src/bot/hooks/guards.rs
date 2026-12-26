//! Host-core's side of `crate::bot::guards` (goat2-host-bot): the guard timers and the hooks the actor
//! and the MCP surfaces call ([crate::bot::runtime::BotRuntime]).

use std::time::Duration;

use goat2_contracts::{InputId, LogLine, NotifyKind, RunId, ThreadId};

use crate::core::{ChildOutcome, Host};

/// Guard timers; [Default] is v1's values, tests shrink them.
#[derive(Debug, Clone)]
pub struct GuardOptions {
    pub ack_after: Duration,
    pub fixed_after: Duration,
    pub check_every: Duration,
    /// How often expired agent asks are closed ([super::expiry]).
    pub expiry_tick: Duration,
    /// The bot's own time to tell the person a worker's result, from the report or from the wake
    /// that asks for it.
    pub child_result_fallback_after: Duration,
    /// More of it while the bot's answer is being written.
    pub child_result_streaming_grace: Duration,
    /// The longest a completed result waits for other work of the bot. Longer than the watchdog's
    /// stall alert (20 minutes), so a worker that hangs is dealt with first, and short enough that
    /// the person hears the finished part of long work.
    pub child_result_hold_max: Duration,
    /// The longest a failed or stopped result waits for a busy bot, and the longest a woken bot
    /// may work on its answer.
    pub child_failure_hold_max: Duration,
}

impl Default for GuardOptions {
    fn default() -> Self {
        Self {
            ack_after: Duration::from_millis(20_000),
            fixed_after: Duration::from_millis(55_000),
            check_every: Duration::from_millis(5_000),
            expiry_tick: Duration::from_millis(5_000),
            child_result_fallback_after: Duration::from_secs(120),
            child_result_streaming_grace: Duration::from_secs(30),
            child_result_hold_max: Duration::from_secs(30 * 60),
            child_failure_hold_max: Duration::from_secs(5 * 60),
        }
    }
}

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

/// The person stopped the bot: what it holds is written as short lines, without waking it.
pub fn held_results_stopped(host: &Host, thread: &ThreadId) {
    host.bot_runtime().held_results_stopped(host, thread)
}

/// The bot asked the person something in `run`.
pub fn held_results_asked(host: &Host, thread: &ThreadId, run: &RunId) {
    host.bot_runtime().held_results_asked(host, thread, run)
}

/// The queued wakes for held results that ask for nothing any more.
pub fn withdrawn_held_wakes(
    host: &Host,
    thread: &ThreadId,
    queued: &[goat2_contracts::QueuedInput],
) -> Vec<InputId> {
    host.bot_runtime()
        .withdrawn_held_wakes(host, thread, queued)
}

/// Whether this input is a wake whose results were settled while it was on its way.
pub fn held_wake_is_stale(host: &Host, client_request_id: &str) -> bool {
    host.bot_runtime()
        .held_wake_is_stale(host, client_request_id)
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

pub fn may_send(host: &Host, run: &RunId, kind: NotifyKind) -> bool {
    host.bot_runtime().may_send(host, run, kind)
}

pub fn sent(host: &Host, thread: &ThreadId, run: &RunId, kind: NotifyKind, text: &str) {
    host.bot_runtime().sent(host, thread, run, kind, text)
}
