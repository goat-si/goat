//! Restart settlement (PRD runtime.md "재시작"), after the store opened.
//!
//! The store settles runs left active when it opens (lane A `Store::open`, DESIGN.md "Startup"
//! step 4): a run that reached the engine ends `interrupted`; one that did not ends `unknown` and
//! opens `resend:<runId>` holding its inputs, never re-sent automatically. Here the host does the
//! rest:
//! - a worker that was running wakes its parent with `child.reported(interrupted_by_restart)`;
//! - a parent whose child finished without a report (crash in between) gets that report;
//! - a parent whose settled run recorded a child result for a wait that died with the process
//!   is woken with that result;
//! - queued inputs start in order ([resume_queued_runs], when the startup barrier opens: P4-B).

use std::collections::{HashMap, HashSet};

use goat2_contracts::{ChildResultStatus, LogEvent, RunId, RunOutcome, ThreadCursor, ThreadId};

use super::actor::{Msg, wake_input};
use super::{ChildOutcome, Host};
use crate::store::StoreResult;

const RECOVERY_PAGE_LINES: usize = 512;

pub(crate) async fn settle_interrupted_runs(host: &Host, settled: &[ThreadId]) -> StoreResult<()> {
    let store = host.inner.store.clone();
    let restarted: HashSet<&ThreadId> = settled.iter().collect();
    // Threads are picked from their cards first: a fold can read the thread's whole log, and
    // start time must not grow with idle threads (PRD Part 1, demo criterion 1). Only parents
    // can hold lost child results or children to report; only queued or needs-you threads (and
    // the ones the store just settled) need their actor woken (card status precedence:
    // docs/structure/20_data.md, thread-store fold::refresh_status).
    let cards = store.cards();
    // Blocker S6 (v1 SecretRequestTool.ts / openHandoffEnds.ts): secret requests belong to the
    // asking run and never survive a host restart. Close any left open before new runs can start
    // (filtering by `open_asks > 0` so idle threads are never folded at startup).
    for card in cards.iter().filter(|c| c.open_asks > 0) {
        let Some(fold) = store.fold(&card.id) else {
            continue;
        };
        for request in fold
            .open_requests
            .into_iter()
            .filter(|r| r.kind == goat2_contracts::RequestKind::Secret)
        {
            super::secret_ledger::close_secret_request_if_open(
                host,
                &card.id,
                &request.request_id,
                goat2_contracts::RequestOutcome::Cancel,
            );
        }
    }
    // Re-check every inactive parent with children, including completed parents: a crash can
    // cut off the wake after recording a result regardless of the parent's last outcome.
    let mut recheck: Vec<ThreadId> = settled.to_vec();
    let mut recheck_seen: HashSet<ThreadId> = settled.iter().cloned().collect();
    for card in cards.iter().filter(|c| c.children.total > 0) {
        if let Some(fold) = store.fold(&card.id)
            && fold.active_run_id.is_none()
            && recheck_seen.insert(card.id.clone())
        {
            recheck.push(card.id.clone());
        }
    }
    for parent in &recheck {
        let completed = !restarted.contains(parent)
            && store
                .fold(parent)
                .is_some_and(|fold| fold.last_run_outcome == Some(RunOutcome::Completed));
        rewake_lost_wait_results(host, parent, completed).await;
    }
    // Parents are picked by having children at all, never by the card's running count: once the
    // store derives that from the children's cards (children with an active run), a child this
    // start just settled counts as not running. The unreported children are the parent fold's
    // running_child_ids, walked below.
    for parent in cards.iter().filter(|c| c.children.total > 0) {
        let Some(fold) = store.fold(&parent.id) else {
            continue;
        };
        for child_id in &fold.running_child_ids {
            let (Some(child), Some(child_fold)) = (store.card(child_id), store.fold(child_id))
            else {
                continue;
            };
            // A run settled now is reported even if the child has queued follow-ups; otherwise
            // a busy child reports after its next run.
            let settled_now = restarted.contains(child_id);
            // A child whose preparation failed holds its task until Retry: it stays running for
            // the parent, which is told of the failure once (P1-01.7).
            if !settled_now
                && child_fold.active_run_id.is_none()
                && !child_fold.queued_inputs.is_empty()
                && child.workspace.as_ref().is_some_and(|w| {
                    w.preparation == Some(goat2_contracts::WorktreePreparation::Failed)
                })
            {
                super::child_preparation::resend_if_missing(host, &parent.id, child_id);
                continue;
            }
            if !settled_now
                && (child_fold.active_run_id.is_some() || !child_fold.queued_inputs.is_empty())
            {
                continue;
            }
            let registration = fold
                .running_child_registrations
                .iter()
                .find(|r| r.child_thread_id == *child_id);
            let never_started = registration
                .and_then(|r| r.accepted_inputs_before)
                .is_some_and(|before| child_fold.counters.inputs == before)
                || (registration
                    .and_then(|r| r.accepted_inputs_before)
                    .is_none()
                    && child_fold.counters.inputs == 0
                    && child_fold.counters.runs == 0);
            let status = if let Some(report) = &child_fold.report {
                match &report.outcome {
                    goat2_contracts::ThreadReportOutcome::Succeeded => ChildResultStatus::Completed,
                    goat2_contracts::ThreadReportOutcome::Failed
                    | goat2_contracts::ThreadReportOutcome::Blocked => ChildResultStatus::Failed,
                    goat2_contracts::ThreadReportOutcome::Cancelled => {
                        ChildResultStatus::Interrupted
                    }
                    goat2_contracts::ThreadReportOutcome::Unknown(_) => {
                        ChildResultStatus::KnownUnknown
                    }
                }
            } else if never_started {
                ChildResultStatus::NotStarted
            } else if settled_now {
                ChildResultStatus::InterruptedByRestart
            } else {
                match child_fold.last_run_outcome {
                    Some(RunOutcome::Completed) => ChildResultStatus::Completed,
                    Some(RunOutcome::Failed) => ChildResultStatus::Failed,
                    Some(RunOutcome::Interrupted) => ChildResultStatus::Interrupted,
                    _ => ChildResultStatus::KnownUnknown,
                }
            };
            host.send(
                &parent.id,
                Msg::ChildResult {
                    outcome: ChildOutcome {
                        child_thread_id: child_id.clone(),
                        child_run_id: child_fold
                            .report
                            .as_ref()
                            .map(|report| report.run_id.clone()),
                        status,
                        summary: goat2_contracts::text::clamp_bytes(
                            &if let Some(report) = &child_fold.report {
                                match &report.outcome {
                                    goat2_contracts::ThreadReportOutcome::Blocked => {
                                        format!("blocked: {}", report.summary)
                                    }
                                    goat2_contracts::ThreadReportOutcome::Cancelled => {
                                        format!("cancelled: {}", report.summary)
                                    }
                                    _ => report.summary.clone(),
                                }
                            } else if never_started {
                                "Child did not start: no input was accepted.".into()
                            } else {
                                child.latest_answer_excerpt.clone()
                            },
                            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
                        ),
                        cursor: ThreadCursor {
                            epoch: child.epoch.clone(),
                            seq: store.last_seq(child_id).unwrap_or(child.applied_seq),
                        },
                    },
                    delivered_in_wait: false,
                },
            );
        }
    }
    Ok(())
}

/// Wakes the actors with queued work as recovery ends; their runs start once the barrier opens.
pub(crate) fn resume_queued_runs(host: &Host, settled: &[ThreadId]) {
    super::actor::board_wake::start(host);
    let store = host.inner.store.clone();
    let restarted: HashSet<&ThreadId> = settled.iter().collect();
    let cards = store.cards();
    for card in cards.iter().filter(|c| {
        restarted.contains(&c.id)
            || matches!(
                c.status,
                goat2_contracts::ThreadStatus::Queued
                    | goat2_contracts::ThreadStatus::NeedsYou
                    | goat2_contracts::ThreadStatus::Running
            )
    }) {
        // Queued inputs need their actor; so does a session sign-in or a runless engine request
        // left open by the previous process (an idle thread too): its actor closes it when it
        // starts. Held inputs too: an engine continuation cut off by the restart must be
        // dropped, never resent (a held queue stays blocked, so waking runs nothing).
        if store.fold(&card.id).is_some_and(|f| {
            !f.queued_inputs.is_empty()
                || !f.held_inputs.is_empty()
                || f.open_requests.iter().any(|r| {
                    r.kind == goat2_contracts::RequestKind::Signin
                        || (r.run_id.is_none()
                            && r.item_id.as_ref().is_some_and(|i| {
                                i.as_str()
                                    .starts_with(super::actor::SESSION_REQUEST_ITEM_PREFIX)
                            }))
                })
        }) {
            host.send(&card.id, Msg::Tick);
        }
    }
    // P5-W: a workspace left `preparing` by the previous process shows as a failed preparation
    // with Retry; its actor records that when it starts (actor::settle_interrupted_preparation).
    for card in cards.iter().filter(|c| {
        c.workspace
            .as_ref()
            .is_some_and(|w| w.preparation == Some(goat2_contracts::WorktreePreparation::Preparing))
    }) {
        host.send(&card.id, Msg::Tick);
    }
}

/// Visit the durable tail newest first. None signals the end of retained history.
async fn scan_back<T: Send + 'static>(
    host: &Host,
    id: &ThreadId,
    mut visit: impl FnMut(Option<LogEvent>) -> Option<T> + Send + 'static,
) -> StoreResult<Option<T>> {
    let (store, id) = (host.inner.store.clone(), id.clone());
    tokio::task::spawn_blocking(move || {
        let mut before = u64::MAX;
        loop {
            let (page, more, first) = store.read_page_cursor(&id, before, RECOVERY_PAGE_LINES)?;
            if let Some(found) = page
                .into_iter()
                .rev()
                .find_map(|line| visit(Some(line.event)))
            {
                return Ok(Some(found));
            }
            match first {
                Some(next) if more && next < before => before = next,
                _ => return Ok(visit(None)),
            }
        }
    })
    .await
    .map_err(std::io::Error::other)?
}

pub(super) fn goal_control(text: &str) -> bool {
    text.split_whitespace().next() == Some("/goal")
}

/// Checkpoint the latest start, but only an accepted prompt consumes a warning.
/// Queued inputs can precede the interrupted run, so resolve controls by input ID.
pub(super) async fn previous_run(host: &Host, id: &ThreadId) -> StoreResult<Option<(RunId, bool)>> {
    use goat2_contracts::{TurnItemBody as Body, TurnItemStatus as Status};
    use goat2_engine_api::{EngineInputKind, classify_input};
    let mut latest = None;
    let mut accepted = None;
    let mut pending = HashMap::<_, (_, Option<String>)>::new();
    let mut tools = HashMap::new();
    let mut warn = false;
    scan_back(host, id, move |event| {
        let Some(event) = event else {
            return latest.take().map(|id| (id, warn));
        };
        match event {
            LogEvent::InputChanged(goat2_contracts::InputChanged {
                input_id,
                text: Some(text),
                ..
            }) if let Some((_, edit)) = pending.get_mut(&input_id) => {
                edit.get_or_insert(text);
            }
            LogEvent::InputAccepted(input)
                if let Some((driver, edit)) = pending.remove(&input.input_id) =>
            {
                let text = edit.as_deref().unwrap_or(&input.text);
                let kind = classify_input(&driver, text, false);
                if !input.attachments.is_empty()
                    || !input.context_records.is_empty()
                    || (!goal_control(text) && matches!(kind, EngineInputKind::Prompt))
                {
                    return latest.take().map(|id| (id, false));
                }
            }
            _ if warn => {}
            LogEvent::RunFinished(end) if end.outcome == RunOutcome::Completed => {
                accepted = Some(None)
            }
            LogEvent::RunAccepted(run) => accepted = Some(run.engine_turn_ref),
            LogEvent::RunStarted(run) => {
                latest.get_or_insert_with(|| run.run_id.clone());
                warn = tools
                    .iter()
                    .any(|((id, _), &risk)| id == &run.run_id && risk);
                if !warn && let Some(turn) = accepted.take() {
                    let (Some(turn), [input]) = (turn, run.input_ids.as_slice()) else {
                        return latest.take().map(|id| (id, false));
                    };
                    pending.insert(input.clone(), (turn.driver, None));
                }
            }
            LogEvent::ItemCompleted(item)
                if matches!(
                    item.item.body,
                    Body::CommandExecution { .. }
                        | Body::DynamicTool { .. }
                        | Body::FileChange { .. }
                        | Body::ScreenCell { .. }
                        | Body::WebSearch { .. }
                        | Body::FileSearch { .. }
                ) =>
            {
                let uncertain = matches!(
                    item.item.status,
                    Status::Interrupted | Status::Running | Status::Unknown(_)
                );
                let key = (item.run_id, item.item.id);
                tools.entry(key).or_insert(uncertain);
            }
            _ => {}
        }
        if warn && pending.is_empty() {
            return latest.take().map(|id| (id, true));
        }
        None
    })
    .await
}

/// A completed parent's live wait may have consumed results before its last finish.
pub(super) async fn rewake_lost_wait_results(host: &Host, parent: &ThreadId, completed: bool) {
    let mut after = Vec::new();
    let Ok(Some(mut events)) = scan_back(host, parent, move |event| {
        let event = event?;
        if matches!(
            (&event, completed),
            (LogEvent::RunFinished(_), true) | (LogEvent::RunStarted(_), false)
        ) {
            return Some(std::mem::take(&mut after));
        }
        after.push(event);
        None
    })
    .await
    else {
        return;
    };
    events.reverse();
    let mut pending_wakes: HashMap<String, usize> = HashMap::new();
    for event in &events {
        if let LogEvent::InputAccepted(input) = event {
            let key = input.client_request_id.clone();
            *pending_wakes.entry(key).or_default() += 1;
        }
    }
    // Whether a parent run was open at this line: only then can a wait have taken a result.
    let mut run_open = !completed;
    for event in &events {
        match event {
            LogEvent::RunStarted(_) => run_open = true,
            LogEvent::RunFinished(_) => run_open = false,
            LogEvent::InputAccepted(input) => {
                if let Some(count) = pending_wakes.get_mut(&input.client_request_id) {
                    *count -= 1;
                    if *count == 0 {
                        pending_wakes.remove(&input.client_request_id);
                    }
                }
                continue;
            }
            LogEvent::ChildReported(reported) => {
                // The exact wake key of this result (same as wake_input): one child can report several
                // runs, and a wake for one run does not cover another.
                let key = format!(
                    "child:{}:{}",
                    reported.child_thread_id,
                    reported
                        .child_run_id
                        .as_ref()
                        .map_or("restart", |r| r.as_str())
                );
                if pending_wakes.contains_key(&key) {
                    continue;
                }
                let child = host.inner.store.card(&reported.child_thread_id);
                // A detached child (#7242) wakes its old parent no more.
                if (child.as_ref())
                    .is_some_and(|c| c.parent.as_ref().is_none_or(|p| &p.thread_id != parent))
                {
                    continue;
                }
                let wakes = goat2_contracts::child_result_wakes_parent(
                    &reported.child_thread_id,
                    child.as_ref().and_then(|c| c.parent.as_ref()),
                    &reported.status,
                );
                let outcome = ChildOutcome {
                    child_thread_id: reported.child_thread_id.clone(),
                    child_run_id: reported.child_run_id.clone(),
                    status: reported.status.clone(),
                    summary: reported.summary.clone(),
                    cursor: reported.child_cursor.clone(),
                };
                // A quiet result recorded outside a run never had a wake; one inside a run may have
                // gone to a wait that died with the process, so it is rewoken, unless the parent's
                // board holds it (posted now when missing, never twice; a failed post wakes).
                if (!run_open && !wakes)
                    || (wakes
                        && super::actor::board_wake::route_child(host, parent, &outcome, true)
                            .await)
                {
                    continue;
                }
                // The parent was not given this child's words, so not its title either.
                let withheld = outcome.summary == super::workspace_relay::WITHHELD;
                let title = child
                    .filter(|_| !withheld)
                    .map(|c| c.title)
                    .unwrap_or_default();
                // Wait until the wake input is written before going on.
                let input = wake_input(&outcome, &title);
                if withheld {
                    host.note_withheld(parent, &input.client_request_id);
                }
                // Queued, never refused: a thread held by its terminal UI runs it once the UI exits.
                if let Err(refusal) =
                    super::commands::ask(host, parent, |tx| Msg::Wake(input, tx)).await
                {
                    tracing::warn!(thread = %parent, message = %refusal.message, "lost child result wake failed");
                } else {
                    pending_wakes.insert(key, 1);
                }
            }
            _ => {}
        }
    }
}
