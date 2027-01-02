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

/// Whether a firing that never started, the newest record, is news to the person. It is not when the firing before it
/// never started either and nothing has succeeded since: that is a retry of a failure the phone already told. A run
/// that did start is not enough, because one that was stopped, or cut off by a restart, failed without an alert.
pub fn is_first_failed_start(recent_runs: &[LastRunRecord]) -> bool {
    let Some(before) = recent_runs.get(1) else {
        return true;
    };
    let told = before.thread_id.is_some()
        && matches!(before.dispatch_status.as_str(), "failed" | "gate_failed");
    // Older runs can end later than that firing. Both times have the same fixed format.
    !told
        || recent_runs
            .iter()
            .any(|run| run.status == "completed" && run.completed_at > before.completed_at)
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
/// run was already recomputed under the new rules. A retry never comes before a start set since.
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
        || !task.started_at(now_ms)
        || task.schedule.is_event_triggered()
        || (&task.schedule, &task.timing) != fired_with
    {
        return;
    }
    let persisted = store
        .resilience_state(&task.id)
        .ok()
        .flatten()
        .map_or(0, |r| r.consecutive_failures);
    let failures = if persisted > 0 {
        persisted
    } else {
        consecutive_failures(&task.recent_runs)
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        thread: Option<&str>,
        status: &str,
        dispatch: &str,
        ended: Option<&str>,
    ) -> LastRunRecord {
        LastRunRecord {
            firing_id: "fire".to_owned(),
            run_id: None,
            thread_id: thread.map(str::to_owned),
            status: status.to_owned(),
            dispatch_status: dispatch.to_owned(),
            requested_at: "2026-12-25T00:00:00.000Z".to_owned(),
            dispatched_at: None,
            completed_at: ended.map(|time| format!("2026-12-25T00:{time}:00.000Z")),
            error: None,
            notification_suppressed: None,
            nothing_to_do: None,
        }
    }

    #[test]
    fn only_a_retry_of_a_failure_the_person_was_told_is_no_news() {
        let t = Some("thr_1");
        let now = run(t, "failed", "gate_failed", Some("30"));
        let not_started = run(t, "failed", "failed", Some("20"));
        for (name, older, news) in [
            ("the first run ever", vec![], true),
            ("a retry", vec![not_started.clone()], false),
            (
                "a failure without a thread rang nowhere",
                vec![run(None, "failed", "failed", Some("20"))],
                true,
            ),
            (
                "a run that was stopped or cut off by a restart",
                vec![run(t, "failed", "accepted", Some("20"))],
                true,
            ),
            (
                "after a success",
                vec![run(t, "completed", "accepted", Some("20"))],
                true,
            ),
            (
                "the run before is still going",
                vec![run(t, "running", "accepted", None), not_started.clone()],
                true,
            ),
            (
                "an older run succeeded after that failure",
                vec![
                    not_started.clone(),
                    run(t, "completed", "accepted", Some("25")),
                ],
                true,
            ),
            (
                "an older run succeeded before that failure",
                vec![not_started, run(t, "completed", "accepted", Some("10"))],
                false,
            ),
        ] {
            let runs: Vec<_> = std::iter::once(now.clone()).chain(older).collect();
            assert_eq!(is_first_failed_start(&runs), news, "{name}");
        }
    }
}
