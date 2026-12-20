//! Quiet endings and retries for scheduled runs (the host-free part; goat2-host-core keeps the
//! bot-chat and read-mark side). Moved out of goat2-host-core scheduled_tasks/quiet.rs (Wave F).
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

use goat2_contracts::{DeliveryOutcome, InputId, InputSource, LogEvent, LogLine, RunId};
pub use goat2_host_kit::push::silence::is_silent_reply;
use goat2_host_kit::push::silence::{TriageDecision, parse_triage_decision};

use super::{
    LastRunRecord, ScheduleStore, StoredNotificationPolicy, StoredSchedule, StoredTiming,
    defer_into_active_hours, is_scheduled_firing_id,
};

/// First retry delay after a failed automatic firing.
pub const BACKOFF_FIRST_MS: i64 = 2 * 60 * 1000;
/// Longest retry delay.
pub const BACKOFF_MAX_MS: i64 = 2 * 60 * 60 * 1000;

/// Whether a settled run notifies the person under its policy. A successful silent run never does,
/// and `ImportantUpdates` honors standalone `<decision>DONT_NOTIFY</decision>` outside code blocks.
pub fn should_notify_for_run(
    policy: StoredNotificationPolicy,
    succeeded: bool,
    reply: Option<&str>,
) -> bool {
    if succeeded && reply.is_some_and(is_silent_reply) {
        return false;
    }
    match policy {
        StoredNotificationPolicy::AllRuns => true,
        StoredNotificationPolicy::ImportantUpdates => {
            if !succeeded {
                return true;
            }
            reply.and_then(parse_triage_decision) != Some(TriageDecision::DontNotify)
        }
        StoredNotificationPolicy::FailedRunsOnly => !succeeded,
    }
}

/// Failed runs at the head of the history (newest first), skipping runs still in flight.
pub fn consecutive_failures(recent_runs: &[LastRunRecord]) -> u32 {
    let count = recent_runs
        .iter()
        .filter(|run| run.status != "running")
        .take_while(|run| run.status == "failed")
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Retry delay after `failures` consecutive failures: 2 min doubling, capped at 2 h.
pub fn backoff_delay_ms(failures: u32) -> i64 {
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
pub fn apply_failure_backoff(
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
    // Event-triggered tasks have no timer: a backoff "retry" would turn them into timed runs.
    if !task.enabled
        || task.schedule.is_event_triggered()
        || (&task.schedule, &task.timing) != fired_with
    {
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
pub fn run_carries_only_scheduled_inputs(lines: &[LogLine], run: &RunId) -> bool {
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
