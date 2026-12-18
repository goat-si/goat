//! B-15 (owner/GOAT2GOAT addendum): opt-in `thread_event` routines. A routine whose schedule is
//! [StoredSchedule::ThreadEvent] fires when a thread in its own project completes, fails, waits for
//! input or approval, or has a linked pull request appear or change.
//!
//! Off by default: the watcher subscribes to the host's card broadcast only while at least one
//! enabled `thread_event` routine exists, and drops the subscription when none is left. It keeps a
//! small snapshot per thread (seeded from the store on subscribing, so nothing that already
//! happened fires) and turns card changes into [ThreadEventRecord]s, which go to the same consumer
//! as MCP events ([crate::mcp_event_trigger]): dedup, in-flight skip, last-firing check, cooldown,
//! hourly cap and bounded dispatch apply unchanged.
//!
//! Safety:
//! - **safe_generic payload.** Filters and prompts see only ids, kinds, status, run outcome, the
//!   kind of request waiting, and a linked pull request's repository, number, state and draft flag.
//!   Never the title, answer excerpt, needs-you summary, run reason, URLs, branches or messages.
//! - **Scope.** Only threads of the routine's own project, never bot threads, never the routine's
//!   own run threads (its bound thread and recent run threads), so a routine cannot loop on itself.
//! - **No outbound requests.** Nothing here fetches a URL; pull request data comes from the card.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::{LatestRunOutcome, RequestKind, ThreadCard};
use goat2_host_ports::scheduled_tasks::{
    ScheduleError, StoredSchedule, StoredThreadEventKind, TaskRecord,
};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use crate::api::CardUpdate;
use crate::core::Host;
use crate::mcp_event_trigger::{TriggerEvent, payload_predicate_matches};
use crate::runner::Runner;

/// Threads whose snapshot the watcher keeps at once (beyond it, new threads start unseeded).
pub const MAX_THREAD_SNAPSHOTS: usize = 20_000;
/// Thread events queued for the consumer; beyond it new events are dropped and logged.
pub const THREAD_EVENT_QUEUE: usize = 256;
/// How often the watcher checks whether any `thread_event` routine is enabled.
pub const SUBSCRIPTION_RECHECK: Duration = Duration::from_secs(5);

/// One detected thread lifecycle event with its safe_generic payload.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadEventRecord {
    pub seq: u64,
    pub at_ms: i64,
    pub kind: StoredThreadEventKind,
    pub thread_id: String,
    pub project_id: String,
    /// What makes this event distinct from an earlier one of the same kind on the thread (the
    /// run's completion time, the request kind and time, or the pull request's state); dedup key.
    pub detail: String,
    pub payload: Value,
}

/// What the watcher remembers about a thread between card changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadSnapshot {
    completed_at: Option<String>,
    needs: Option<String>,
    pull_requests: HashMap<String, String>,
}

fn text_of<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

fn pr_key(pr: &goat2_contracts::ThreadCardPullRequest) -> String {
    format!("{}/{}#{}", pr.host, pr.repository, pr.number)
}

fn pr_state(pr: &goat2_contracts::ThreadCardPullRequest) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        text_of(&pr.state),
        pr.is_draft,
        pr.updated_at.as_deref().unwrap_or(""),
        pr.merged_at.as_deref().unwrap_or(""),
        pr.closed_at.as_deref().unwrap_or("")
    )
}

/// The snapshot of a card.
pub fn snapshot(card: &ThreadCard) -> ThreadSnapshot {
    ThreadSnapshot {
        completed_at: card.latest_run_completed_at.clone(),
        needs: card.needs_you.as_ref().map(|needs| {
            format!(
                "{}|{}",
                needs.kind.as_str(),
                card.needs_you_at.as_deref().unwrap_or("")
            )
        }),
        pull_requests: card
            .pull_requests
            .iter()
            .flatten()
            .map(|pr| (pr_key(pr), pr_state(pr)))
            .collect(),
    }
}

/// The project a card belongs to, as routines name it (no project: "default").
pub fn card_project(card: &ThreadCard) -> String {
    card.project_id
        .as_ref()
        .map(|id| id.as_str().to_owned())
        .unwrap_or_else(|| "default".to_owned())
}

/// The safe_generic payload of an event on `card`: ids, kinds and states only.
pub fn safe_generic_payload(
    card: &ThreadCard,
    kind: StoredThreadEventKind,
    pull_request: Option<&goat2_contracts::ThreadCardPullRequest>,
) -> Value {
    let mut payload = json!({
        "event": kind.as_str(),
        "threadId": card.id.as_str(),
        "projectId": card_project(card),
        "threadKind": text_of(&card.kind),
        "status": text_of(&card.status),
    });
    match kind {
        StoredThreadEventKind::ThreadCompleted | StoredThreadEventKind::ThreadFailed => {
            if let Some(outcome) = &card.latest_run_outcome {
                payload["outcome"] = json!(text_of(outcome));
            }
            if let Some(run) = &card.active_run_id {
                payload["activeRunId"] = json!(run.as_str());
            }
        }
        StoredThreadEventKind::ThreadNeedsInput | StoredThreadEventKind::ApprovalRequested => {
            if let Some(needs) = &card.needs_you {
                payload["requestKind"] = json!(needs.kind.as_str());
            }
            payload["openAsks"] = json!(card.open_asks);
        }
        StoredThreadEventKind::PrUpdated => {
            if let Some(pr) = pull_request {
                payload["pullRequest"] = json!({
                    "repository": pr.repository,
                    "number": pr.number.get(),
                    "state": text_of(&pr.state),
                    "isDraft": pr.is_draft,
                });
            }
        }
    }
    payload
}

/// The events a card change carries relative to `previous` (`None`: a thread not seen before).
/// Returns (kind, detail, payload) triples; the caller stamps seq and time.
pub fn diff_card(
    previous: Option<&ThreadSnapshot>,
    card: &ThreadCard,
) -> Vec<(StoredThreadEventKind, String, Value)> {
    let empty = ThreadSnapshot::default();
    let previous = previous.unwrap_or(&empty);
    let mut events = Vec::new();
    if let Some(completed_at) = &card.latest_run_completed_at
        && previous.completed_at.as_ref() != Some(completed_at)
    {
        let kind = match card.latest_run_outcome {
            Some(LatestRunOutcome::Completed) => Some(StoredThreadEventKind::ThreadCompleted),
            Some(LatestRunOutcome::Failed) => Some(StoredThreadEventKind::ThreadFailed),
            _ => None,
        };
        if let Some(kind) = kind {
            events.push((
                kind,
                completed_at.clone(),
                safe_generic_payload(card, kind, None),
            ));
        }
    }
    let needs = snapshot(card).needs;
    if let (Some(now), Some(request)) = (&needs, &card.needs_you)
        && previous.needs.as_ref() != Some(now)
    {
        let kind = if request.kind == RequestKind::Approval {
            StoredThreadEventKind::ApprovalRequested
        } else {
            StoredThreadEventKind::ThreadNeedsInput
        };
        events.push((kind, now.clone(), safe_generic_payload(card, kind, None)));
    }
    for pr in card.pull_requests.iter().flatten() {
        let key = pr_key(pr);
        let state = pr_state(pr);
        if previous.pull_requests.get(&key) != Some(&state) {
            let kind = StoredThreadEventKind::PrUpdated;
            events.push((
                kind,
                format!("{key}|{state}"),
                safe_generic_payload(card, kind, Some(pr)),
            ));
        }
    }
    events
}

/// The threads a routine's own runs use: never a trigger for that routine.
fn own_thread(task: &TaskRecord, thread_id: &str) -> bool {
    task.bound_thread_id.as_deref() == Some(thread_id)
        || task
            .recent_runs
            .iter()
            .chain(task.last_run.iter())
            .any(|run| run.thread_id.as_deref() == Some(thread_id))
}

/// Whether `event` fires `task` (false for every non-`thread_event` routine).
pub fn thread_event_matches(task: &TaskRecord, event: &ThreadEventRecord) -> bool {
    let StoredSchedule::ThreadEvent { event_kind, filter } = &task.schedule else {
        return false;
    };
    *event_kind == event.kind
        && task.project_id == event.project_id
        && !own_thread(task, &event.thread_id)
        && filter
            .as_ref()
            .and_then(|f| f.payload.as_deref())
            .unwrap_or_default()
            .iter()
            .all(|predicate| payload_predicate_matches(predicate, &event.payload))
}

/// The JSON line a firing's prompt carries for `event`.
pub fn framed_event_line(event: &ThreadEventRecord) -> Value {
    json!({
        "seq": event.seq,
        "atMs": event.at_ms,
        "kind": event.kind.as_str(),
        "payload": event.payload,
    })
}

fn has_thread_routines(runner: &Runner) -> Result<bool, ScheduleError> {
    let store = runner.store().lock().unwrap_or_else(|p| p.into_inner());
    Ok(store
        .list_readable_tasks()?
        .iter()
        .any(|task| task.enabled && task.schedule.is_thread_event()))
}

/// Per-thread snapshots plus the event sequence; turns card updates into events.
pub struct ThreadEventWatcher {
    snapshots: HashMap<String, ThreadSnapshot>,
    seq: Arc<AtomicU64>,
}

impl Default for ThreadEventWatcher {
    fn default() -> Self {
        Self {
            snapshots: HashMap::new(),
            seq: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl ThreadEventWatcher {
    /// Forget every snapshot and take the current cards as the baseline (no events).
    pub fn seed(&mut self, cards: impl IntoIterator<Item = ThreadCard>) {
        self.snapshots.clear();
        for card in cards {
            if card.bot_id.is_some() {
                continue;
            }
            if self.snapshots.len() >= MAX_THREAD_SNAPSHOTS {
                break;
            }
            self.snapshots
                .insert(card.id.as_str().to_owned(), snapshot(&card));
        }
    }

    pub fn tracked(&self) -> usize {
        self.snapshots.len()
    }

    /// The events of one card change, stamped with `at_ms`; updates the snapshot.
    pub fn observe(&mut self, card: &ThreadCard, at_ms: i64) -> Vec<ThreadEventRecord> {
        if card.bot_id.is_some() {
            return Vec::new();
        }
        let id = card.id.as_str();
        let events = diff_card(self.snapshots.get(id), card);
        if self.snapshots.contains_key(id) || self.snapshots.len() < MAX_THREAD_SNAPSHOTS {
            self.snapshots.insert(id.to_owned(), snapshot(card));
        }
        let project_id = card_project(card);
        events
            .into_iter()
            .map(|(kind, detail, payload)| ThreadEventRecord {
                seq: self.seq.fetch_add(1, Ordering::Relaxed) + 1,
                at_ms,
                kind,
                thread_id: id.to_owned(),
                project_id: project_id.clone(),
                detail,
                payload,
            })
            .collect()
    }

    pub fn forget(&mut self, thread_id: &str) {
        self.snapshots.remove(thread_id);
    }
}

/// Whether the watcher holds a card subscription now, and how many it took so far (observable
/// state for callers and tests; the watcher is off while no `thread_event` routine is enabled).
#[derive(Debug, Default)]
pub struct ThreadWatchState {
    subscribed: AtomicBool,
    subscriptions: AtomicU64,
}

impl ThreadWatchState {
    pub fn is_subscribed(&self) -> bool {
        self.subscribed.load(Ordering::SeqCst)
    }

    pub fn subscriptions(&self) -> u64 {
        self.subscriptions.load(Ordering::SeqCst)
    }

    fn set(&self, subscribed: bool) {
        if subscribed {
            self.subscriptions.fetch_add(1, Ordering::SeqCst);
        }
        self.subscribed.store(subscribed, Ordering::SeqCst);
    }
}

/// A live subscription: the card receiver and the seeded watcher.
pub struct Subscription {
    rx: broadcast::Receiver<CardUpdate>,
    watcher: ThreadEventWatcher,
}

/// Subscribes to card changes and seeds the baseline (subscribe first, then read, so no change
/// between the two is missed; a change seen twice only refreshes the snapshot).
pub fn subscribe(host: &Host) -> Subscription {
    let rx = host.cards_tx().subscribe();
    let mut watcher = ThreadEventWatcher::default();
    watcher.seed(host.store().cards());
    Subscription { rx, watcher }
}

/// Subscribes now when a `thread_event` routine is enabled (so a caller that just created one
/// cannot race the first change), and spawns the watcher task feeding `tx`.
pub fn start_watcher(
    runner: &Runner,
    host: &Host,
    tx: mpsc::Sender<TriggerEvent>,
    recheck: Duration,
) -> Arc<ThreadWatchState> {
    let state = Arc::new(ThreadWatchState::default());
    let initial = has_thread_routines(runner)
        .unwrap_or(false)
        .then(|| subscribe(host));
    state.set(initial.is_some());
    let runner = runner.clone();
    let task_host = host.clone();
    let task_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        run_watcher(runner, task_host, tx, initial, recheck, &task_state).await;
        task_state.set(false);
    });
    host.track(&handle);
    state
}

async fn run_watcher(
    runner: Runner,
    host: Host,
    tx: mpsc::Sender<TriggerEvent>,
    mut subscription: Option<Subscription>,
    recheck: Duration,
    state: &ThreadWatchState,
) {
    let mut dropped: u64 = 0;
    while !host.is_shutting_down() {
        let Some(sub) = subscription.as_mut() else {
            tokio::time::sleep(recheck).await;
            if has_thread_routines(&runner).unwrap_or(false) {
                subscription = Some(subscribe(&host));
                state.set(true);
            }
            continue;
        };
        tokio::select! {
            update = sub.rx.recv() => match update {
                Ok(CardUpdate::Changed(card)) => {
                    for event in sub.watcher.observe(&card, runner.now_ms()) {
                        match tx.try_send(TriggerEvent::Thread(event)) {
                            Ok(()) => {}
                            Err(mpsc::error::TrySendError::Full(_)) => {
                                dropped += 1;
                                if dropped.is_power_of_two() {
                                    tracing::warn!(dropped, "thread event trigger: queue full, events dropped");
                                }
                            }
                            Err(mpsc::error::TrySendError::Closed(_)) => return,
                        }
                    }
                }
                Ok(CardUpdate::Removed { thread_id, .. }) => sub.watcher.forget(thread_id.as_str()),
                Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Missed changes are not replayed: re-baseline so nothing old fires late.
                    tracing::debug!("thread event trigger: card stream reset or lagged, re-seeding");
                    *sub = subscribe(&host);
                    state.set(true);
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            () = tokio::time::sleep(recheck) => {
                if !has_thread_routines(&runner).unwrap_or(true) {
                    subscription = None;
                    state.set(false);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "thread_event_trigger_tests.rs"]
mod tests;
