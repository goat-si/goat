//! Quiet endings and retries for scheduled runs.
//!
//! A routine with nothing to report ends its reply with a silent marker: exactly `[SILENT]` (or
//! `[SILENT]` followed by a reason), or exactly `nothing_to_do` / `[NOTHING_TO_DO]`. Such a run is
//! a normal completion recorded as `nothingToDo`: no notification, no bot chat line and no unread
//! dot. A marker quoted inside other text is ordinary text and is delivered.
//!
//! A failed automatic firing is retried after 2, 4, 8 ... minutes (at most 2 hours), never later
//! than the next regular run and only inside the task's `activeHours`. The count of consecutive
//! failures comes from the run history, so any success or nothing-to-do run resets it.

use std::collections::HashSet;

use goat2_contracts::{
    DeliveryOutcome, InputId, InputSource, LogEvent, LogLine, RunId, RunOutcome, ThreadId,
};

use super::{
    LastRunRecord, ScheduleStore, StoredNotificationPolicy, StoredSchedule, StoredTiming,
    defer_into_active_hours, is_scheduled_firing_id,
};
use crate::core::Host;

const SILENT_MARKER: &str = "[SILENT]";
const NOTHING_TO_DO_MARKERS: [&str; 2] = ["nothing_to_do", "[NOTHING_TO_DO]"];

/// First retry delay after a failed automatic firing.
pub(crate) const BACKOFF_FIRST_MS: i64 = 2 * 60 * 1000;
/// Longest retry delay.
pub(crate) const BACKOFF_MAX_MS: i64 = 2 * 60 * 60 * 1000;

/// Whether a reply is a silent marker (see the module docs). Trimmed whole-reply matches only.
pub(crate) fn is_silent_reply(text: &str) -> bool {
    let trimmed = text.trim();
    if NOTHING_TO_DO_MARKERS
        .iter()
        .any(|marker| trimmed.eq_ignore_ascii_case(marker))
    {
        return true;
    }
    trimmed
        .strip_prefix(SILENT_MARKER)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
}

/// Whether a settled run notifies the person under its policy. A successful silent run never does.
pub(crate) fn should_notify_for_run(
    policy: StoredNotificationPolicy,
    succeeded: bool,
    reply: Option<&str>,
) -> bool {
    if succeeded && reply.is_some_and(is_silent_reply) {
        return false;
    }
    match policy {
        StoredNotificationPolicy::AllRuns | StoredNotificationPolicy::ImportantUpdates => true,
        StoredNotificationPolicy::FailedRunsOnly => !succeeded,
    }
}

/// Failed runs at the head of the history (newest first), skipping runs still in flight.
pub(crate) fn consecutive_failures(recent_runs: &[LastRunRecord]) -> u32 {
    let count = recent_runs
        .iter()
        .filter(|run| run.status != "running")
        .take_while(|run| run.status == "failed")
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Retry delay after `failures` consecutive failures: 2 min doubling, capped at 2 h.
pub(crate) fn backoff_delay_ms(failures: u32) -> i64 {
    if failures == 0 {
        return 0;
    }
    let doublings = (failures - 1).min(16);
    BACKOFF_FIRST_MS
        .saturating_mul(1_i64 << doublings)
        .min(BACKOFF_MAX_MS)
}

/// After a failed automatic firing (already recorded), move the task's next run up to its retry
/// time when that comes before the next regular run. Disabled and webhook tasks are left alone,
/// and so is a task whose schedule or timing changed since the firing (`fired_with`): its next
/// run was already recomputed under the new rules.
pub(crate) fn apply_failure_backoff(
    store: &mut ScheduleStore,
    task_id: &str,
    now_ms: i64,
    fired_with: (&StoredSchedule, &StoredTiming),
) {
    let mut task = match store.get_task(task_id) {
        Ok(Some(task)) => task,
        Ok(None) => return,
        Err(err) => {
            tracing::warn!(task_id, %err, "scheduled task backoff: task unreadable");
            return;
        }
    };
    if !task.enabled || task.schedule.is_webhook() || (&task.schedule, &task.timing) != fired_with {
        return;
    }
    let failures = consecutive_failures(&task.recent_runs);
    if failures == 0 {
        return;
    }
    let Some(retry_at) = defer_into_active_hours(
        &task.id,
        &task.timing,
        now_ms.saturating_add(backoff_delay_ms(failures)),
    ) else {
        return;
    };
    let next = task
        .next_run_at_ms
        .map_or(retry_at, |regular| regular.min(retry_at));
    if task.next_run_at_ms == Some(next) {
        return;
    }
    task.next_run_at_ms = Some(next);
    task.updated_at_ms = now_ms;
    if let Err(err) = store.update_task(&task) {
        tracing::warn!(task_id, %err, "scheduled task backoff not stored");
    }
}

/// Whether every input `run` carried (at start, or steered in) is a scheduled firing: no
/// person's message is waiting for this run's answer.
pub(crate) fn run_carries_only_scheduled_inputs(lines: &[LogLine], run: &RunId) -> bool {
    let mut scheduled: HashSet<&InputId> = HashSet::new();
    let mut carried: Vec<&InputId> = Vec::new();
    for line in lines {
        match &line.event {
            LogEvent::InputAccepted(input)
                if input.from == InputSource::System
                    && is_scheduled_firing_id(&input.client_request_id) =>
            {
                scheduled.insert(&input.input_id);
            }
            LogEvent::RunStarted(started) if &started.run_id == run => {
                carried.extend(started.input_ids.iter());
            }
            LogEvent::InputDelivered(delivered)
                if &delivered.run_id == run && delivered.outcome != DeliveryOutcome::Refused =>
            {
                carried.push(&delivered.input_id);
            }
            _ => {}
        }
    }
    !carried.is_empty() && carried.iter().all(|id| scheduled.contains(id))
}

/// A bot run's final answer is a silent marker that no one should see in the chat: the run
/// completed, its answer is a silent marker, and it carried only scheduled firings.
pub(crate) fn silent_scheduled_bot_answer(
    host: &Host,
    thread: &ThreadId,
    run: &RunId,
    outcome: &RunOutcome,
    last_answer: &str,
) -> bool {
    if *outcome != RunOutcome::Completed || !is_silent_reply(last_answer) {
        return false;
    }
    match host.inner.store.read_after(thread, 0) {
        Ok(lines) => run_carries_only_scheduled_inputs(&lines, run),
        Err(err) => {
            tracing::warn!(%thread, %err, "silent bot answer: log unreadable; answer is sent");
            false
        }
    }
}

/// A silent run leaves no unread dot. Starting at the person's stored read mark (written from the
/// in-memory mark, so never ahead of it), every news line up to the one marked must belong to
/// this firing (its input or its run's items); the first news line from anyone else stops the
/// mark, so nothing someone else wrote is ever marked read.
pub(crate) async fn keep_read_after_silent_run(
    host: &Host,
    thread: &ThreadId,
    firing_id: &str,
    run_id: Option<&RunId>,
) {
    let Some(run_id) = run_id.cloned() else {
        return;
    };
    let host = host.clone();
    let thread = thread.clone();
    let firing_id = firing_id.to_owned();
    let marked = tokio::task::spawn_blocking(move || {
        let stored = crate::bot::attention::stored_marks(&host.options().data_dir)
            .get(thread.as_str())
            .copied()
            .unwrap_or(0);
        let lines = host.inner.store.read_after(&thread, stored).ok()?;
        let through = own_news_through(&lines, &firing_id, &run_id)?;
        crate::bot::attention::mark_read(&host, &thread, through)?;
        host.note_read_refreshed(&thread);
        host.publish_refreshed(&thread);
        Some(through)
    })
    .await;
    if let Err(err) = marked {
        tracing::warn!(%err, "silent scheduled run: read mark task failed");
    }
}

/// The last news line of an unbroken run of this firing's own news at the start of `lines`.
fn own_news_through(lines: &[LogLine], firing_id: &str, run_id: &RunId) -> Option<u64> {
    let mut through = None;
    for line in lines
        .iter()
        .filter(|line| crate::bot::attention::is_news(line))
    {
        let own = match &line.event {
            LogEvent::InputAccepted(input) => input.client_request_id == firing_id,
            LogEvent::ItemCompleted(done) => &done.run_id == run_id,
            _ => false,
        };
        if !own {
            break;
        }
        through = Some(line.seq);
    }
    through
}
