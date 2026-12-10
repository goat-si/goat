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
    pub child_result_fallback_after: Duration,
    pub child_result_streaming_grace: Duration,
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
        }
    }
}

pub(crate) fn nudge_is_stale(host: &Host, thread: &ThreadId, run: &RunId) -> bool {
    host.bot_runtime().nudge_is_stale(host, thread, run)
}

pub(crate) fn schedule_created(host: &Host, run: &RunId) {
    host.bot_runtime().schedule_created(host, run)
}

pub(crate) fn schedule_finished(host: &Host, run: &RunId) {
    host.bot_runtime().schedule_finished(host, run)
}

pub(crate) async fn check_promise(host: &Host, thread: &ThreadId, run: &RunId, answer: &str) {
    host.bot_runtime()
        .check_promise(host, thread, run, answer)
        .await
}

pub(crate) fn child_reports_answered_by_thread(host: &Host, thread: &ThreadId) {
    host.bot_runtime()
        .child_reports_answered_by_thread(host, thread)
}

pub(crate) fn child_reports_stopped(host: &Host, run: &RunId) {
    host.bot_runtime().child_reports_stopped(host, run)
}

pub(crate) fn watch_child_report(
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

pub(crate) fn observed(host: &Host, thread: &ThreadId, lines: &[LogLine]) {
    host.bot_runtime().observed(host, thread, lines)
}

pub(crate) fn may_send(host: &Host, run: &RunId, kind: NotifyKind) -> bool {
    host.bot_runtime().may_send(host, run, kind)
}

pub(crate) fn sent(host: &Host, run: &RunId, kind: NotifyKind, text: &str) {
    host.bot_runtime().sent(host, run, kind, text)
}
