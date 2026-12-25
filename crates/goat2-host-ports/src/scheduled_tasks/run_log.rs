//! Reads of a scheduled firing's thread log: the parent run of a launched child, a run's final reply
//! and whether it was notified, and the outcome a card shows. Moved out of goat2-host-core's
//! scheduled_tasks/runner.rs (host-core extraction Wave F).

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use goat2_contracts::leaf_directives::strip_leaf_directives;
use goat2_contracts::{
    AssistantMessagePhase, InputId, InputSource, LatestRunOutcome, LogEvent, NotifyKind, RunId,
    ThreadId, ThreadStatus, TurnItemBody,
};
use goat2_host_store::ThreadStore;

use super::guards::ActiveScheduledRun;
use super::{StoredNotificationPolicy, StoredSchedule, StoredTiming, is_scheduled_firing_id};

/// Extract the parent `RunId` encoded in `ParentRef::by_item_id` (`mcp:<run_id>:thread.start:...`).
pub fn parse_parent_run_from_item_id(by_item_id: &str) -> Option<RunId> {
    let rest = by_item_id.strip_prefix("mcp:")?;
    let (run_id, _) = rest.split_once(":thread.start:")?;
    (!run_id.is_empty()).then(|| RunId::new(run_id.to_owned()))
}

/// Find the parent `RunId` that was active when `ChildStarted { child_thread_id }` was appended.
pub fn find_parent_run_for_child(
    store: &Arc<dyn ThreadStore>,
    parent_tid: &ThreadId,
    child_tid: &ThreadId,
) -> Option<RunId> {
    let lines = store.read_after(parent_tid, 0).ok()?;
    let mut active_run: Option<RunId> = None;
    for line in &lines {
        match &line.event {
            LogEvent::RunStarted(started) => active_run = Some(started.run_id.clone()),
            LogEvent::RunFinished(finished) if active_run.as_ref() == Some(&finished.run_id) => {
                active_run = None;
            }
            LogEvent::ChildStarted(child) if &child.child_thread_id == child_tid => {
                return active_run;
            }
            _ => {}
        }
    }
    None
}

/// One dispatched firing the run watcher settles.
pub struct WatchedFiring {
    pub task_id: String,
    pub task_title: String,
    pub notification_policy: StoredNotificationPolicy,
    pub firing_id: String,
    pub thread_id: ThreadId,
    /// A ticker firing (failures retry with backoff); manual and webhook firings are not.
    pub automatic: bool,
    /// The schedule and timing the firing ran under (a stale failure schedules no retry).
    pub fired_with: (StoredSchedule, StoredTiming),
}

/// Log lines a backward read of a run takes per page.
pub const RUN_READ_PAGE: usize = 256;

/// The run's last top-level assistant text and whether its result was notified, read backward
/// from the head down to the run's own `run.started` (P1-03.7 (c), the upstream t3code invariant
/// of `88df74df7a` #48256: finding a scheduled turn reads that turn, never the thread's run
/// history). Every line of a run comes after its start, and a run id starts once (actor.rs
/// `new_id("run")`), so the answer equals a scan of the whole log. A read error answers nothing,
/// as that scan did. Working notes and lines that are only an engine directive are no reply.
pub fn run_reply_and_notified(
    store: &dyn ThreadStore,
    thread: &ThreadId,
    run: &RunId,
) -> (Option<String>, bool) {
    let mut reply: Option<String> = None;
    let mut notified = false;
    let Some(head) = store.last_seq(thread) else {
        return (None, false);
    };
    let mut before = head.saturating_add(1);
    loop {
        let Ok((lines, more, first)) = store.read_page_cursor(thread, before, RUN_READ_PAGE) else {
            return (None, false);
        };
        for line in lines.iter().rev() {
            match &line.event {
                LogEvent::RunStarted(started) if &started.run_id == run => {
                    return (reply, notified);
                }
                LogEvent::ItemCompleted(done)
                    if &done.run_id == run && done.item.parent_item_id.is_none() =>
                {
                    if reply.is_none()
                        && let TurnItemBody::AssistantMessage { text, phase, .. } = &done.item.body
                        && !matches!(
                            phase,
                            Some(
                                AssistantMessagePhase::Commentary
                                    | AssistantMessagePhase::PartialAnswer
                            )
                        )
                    {
                        reply = match strip_leaf_directives(text, false) {
                            Cow::Owned(rest) if rest.trim().is_empty() => None,
                            // The line break before a directive goes with it.
                            Cow::Owned(rest) => Some(rest.trim_end().to_owned()),
                            Cow::Borrowed(whole) => Some(whole.to_owned()),
                        };
                    }
                }
                LogEvent::UserNotified(n)
                    if n.run_id.as_ref() == Some(run) && n.kind == NotifyKind::Result =>
                {
                    notified = true;
                }
                _ => {}
            }
        }
        match first {
            Some(first) if more && first < before => before = first,
            _ => return (reply, notified),
        }
    }
}

pub fn outcome_from_card(card: &goat2_contracts::ThreadCard) -> (bool, Option<String>) {
    match card.latest_run_outcome.as_ref() {
        Some(LatestRunOutcome::Completed) => (true, None),
        Some(other) => (
            false,
            Some(format!("run ended with outcome {}", other.as_str())),
        ),
        None => match card.status {
            ThreadStatus::Failed => (false, Some("thread ended in failed status".to_owned())),
            _ => (true, None),
        },
    }
}

/// Whether one of the active firings (a snapshot) runs on `tid`: as `rid` itself, as a fresh
/// thread's firing whose run has not started yet, or as the input of the thread's active run.
/// Without `rid` any firing on the thread matches.
pub fn active_run_matches(
    store: &dyn ThreadStore,
    active: &[ActiveScheduledRun],
    tid: &ThreadId,
    rid: Option<&RunId>,
) -> bool {
    let fold = store.fold(tid);
    for entry in active {
        if &entry.thread_id != tid {
            continue;
        }
        if let Some(target_rid) = rid {
            if entry.run_id.as_ref() == Some(target_rid) {
                return true;
            }
            if entry.fresh_thread && entry.run_id.is_none() {
                return true;
            }
            if let (Some(input_id), Some(fold)) = (entry.input_id.as_ref(), fold.as_ref())
                && fold.active_run_id.as_ref() == Some(target_rid)
                && fold.active_run_input_ids.contains(input_id)
            {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

/// The durable scheduled-origin check: whether the run (or, walking `parent` / `launched_by`
/// ancestry up to 16 threads, one of its ancestors) carried a scheduled firing. `Err(())` when a
/// log cannot be read, so callers fail closed.
pub fn scheduled_ancestry(
    store: &Arc<dyn ThreadStore>,
    descendants: &HashSet<ThreadId>,
    active: &[ActiveScheduledRun],
    start_tid: ThreadId,
    start_rid: RunId,
) -> Result<bool, ()> {
    const MAX_ANCESTRY_DEPTH: usize = 16;
    let mut visited: HashSet<ThreadId> = HashSet::new();
    let mut cur_tid = start_tid;
    let mut cur_rid: Option<RunId> = Some(start_rid);

    for _ in 0..MAX_ANCESTRY_DEPTH {
        if !visited.insert(cur_tid.clone()) {
            break;
        }
        if descendants.contains(&cur_tid) {
            return Ok(true);
        }
        let lines = store.read_after(&cur_tid, 0).map_err(|_| ())?;
        let mut scheduled_inputs: HashSet<InputId> = HashSet::new();
        let mut first_input_is_scheduled: Option<bool> = None;
        for line in &lines {
            match &line.event {
                LogEvent::InputAccepted(input) => {
                    let is_sched = input.from == InputSource::System
                        && (is_scheduled_firing_id(&input.client_request_id)
                            || input.client_request_id.starts_with(super::TEAM_STEP_PREFIX));
                    if first_input_is_scheduled.is_none() {
                        first_input_is_scheduled = Some(is_sched);
                    }
                    if is_sched {
                        scheduled_inputs.insert(input.input_id.clone());
                    }
                }
                LogEvent::RunStarted(started)
                    if cur_rid.as_ref() == Some(&started.run_id)
                        && started
                            .input_ids
                            .iter()
                            .any(|id| scheduled_inputs.contains(id)) =>
                {
                    return Ok(true);
                }
                LogEvent::InputDelivered(delivered)
                    if cur_rid.as_ref() == Some(&delivered.run_id)
                        && scheduled_inputs.contains(&delivered.input_id) =>
                {
                    return Ok(true);
                }
                _ => {}
            }
        }
        // For an ancestor reached via `launched_by` without a recorded `run_id`,
        // treat a fresh scheduled thread (whose first input was a scheduled firing)
        // as scheduled origin.
        if cur_rid.is_none() && first_input_is_scheduled == Some(true) {
            return Ok(true);
        }

        let Some(card) = store.card(&cur_tid) else {
            break;
        };
        if let Some(parent_ref) = card.parent {
            let parent_tid = parent_ref.thread_id;
            let parent_rid = parse_parent_run_from_item_id(parent_ref.by_item_id.as_str())
                .or_else(|| find_parent_run_for_child(store, &parent_tid, &cur_tid));
            if active.iter().any(|entry| {
                entry.thread_id == parent_tid
                    && match parent_rid.as_ref() {
                        Some(rid) => {
                            entry.run_id.as_ref() == Some(rid)
                                || (entry.fresh_thread && entry.run_id.is_none())
                        }
                        None => true,
                    }
            }) {
                return Ok(true);
            }
            cur_tid = parent_tid;
            cur_rid = parent_rid;
        } else if let Some(lineage) = card.launched_by
            && lineage.environment_id.is_none()
        {
            let launcher_tid = ThreadId::new(lineage.thread_id.as_str().to_owned());
            let launcher_rid = lineage
                .run_id
                .as_ref()
                .map(|r| RunId::new(r.as_str().to_owned()));
            if active.iter().any(|entry| {
                entry.thread_id == launcher_tid
                    && match launcher_rid.as_ref() {
                        Some(rid) => {
                            entry.run_id.as_ref() == Some(rid)
                                || (entry.fresh_thread && entry.run_id.is_none())
                        }
                        None => true,
                    }
            }) {
                return Ok(true);
            }
            cur_tid = launcher_tid;
            cur_rid = launcher_rid;
        } else {
            break;
        }
    }
    Ok(false)
}

/// Check if the dispatched input/run has already finished according to the store's card and fold.
pub fn check_already_settled(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    input_id: &InputId,
    tracked_run_id: Option<&RunId>,
) -> Option<(bool, Option<String>)> {
    let Some(card) = store.card(thread_id) else {
        return Some((false, Some("target thread was deleted".to_owned())));
    };
    let fold = store.fold(thread_id)?;

    let still_queued = fold.queued_inputs.iter().any(|q| &q.input_id == input_id)
        || fold.steered_inputs.iter().any(|q| &q.input_id == input_id)
        || fold.pending_steers.iter().any(|q| &q.input_id == input_id);
    if still_queued {
        return None;
    }

    if let Some(run_id) = tracked_run_id {
        if fold.active_run_id.as_ref() == Some(run_id) {
            return None;
        }
    } else if fold.active_run_input_ids.contains(input_id) || fold.active_run_id.is_some() {
        return None;
    }

    // Input is neither queued nor part of an active run, and a finished outcome is on the card.
    if card.latest_run_outcome.is_some() {
        Some(outcome_from_card(&card))
    } else {
        None
    }
}
