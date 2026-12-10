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

use goat2_contracts::{LogEvent, LogLine, RunId, RunOutcome, ThreadId};

use crate::core::Host;

// The markers, failure backoff and the scheduled-input check live in goat2-host-ports (Wave F).
pub(crate) use goat2_host_ports::scheduled_tasks::quiet_endings::*;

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
