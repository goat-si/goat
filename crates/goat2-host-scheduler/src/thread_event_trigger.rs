//! B-15 (owner/GOAT2GOAT addendum): opt-in `thread_event` routines. A routine whose schedule is
//! [StoredSchedule::ThreadEvent] fires when a thread in its own project completes, fails, waits for
//! input or approval, or has a linked pull request appear or change.
//!
//! Off by default: the watcher subscribes to the host's card broadcast only while at least one
//! enabled `thread_event` routine exists, and drops the subscription when none is left (one persistent
//! recheck interval, so steady card traffic cannot keep it alive). Card changes (`Changed` and the
//! overlay `Refreshed` that carries pull requests) are diffed against a per-thread snapshot and become
//! [ThreadEventRecord]s on the same consumer as MCP events ([crate::mcp_event_trigger]): dedup,
//! in-flight skip, last-firing check, cooldown, hourly cap and bounded dispatch apply unchanged.
//!
//! Every event carries when it happened (the run's completion time, a pull request's update time,
//! or the time it was seen). A routine fires only for events at or after its own last update
//! (creation, enabling, edit or firing), so history never fires it. When the watcher subscribes, or
//! re-subscribes after a lagged or reset stream, it replays the events stamped after that point, so
//! a change between creating a routine and the subscription is not lost.
//!
//! Safety:
//! - **safe_generic payload.** Filters and prompts see only ids, kinds, status, run outcome, the
//!   kind of request waiting, and a linked pull request's repository, number, state and draft flag.
//!   Never the title, answer excerpt, needs-you summary, run reason, URLs, branches or messages.
//! - **Scope.** Only threads of the routine's own project, never bot threads, never the threads
//!   the routine's own firings ran in (persisted per task), so a routine cannot loop on itself.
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

/// Threads whose snapshot the watcher keeps at once (beyond it, new threads are not tracked).
pub const MAX_THREAD_SNAPSHOTS: usize = 20_000;
/// Thread events queued for the consumer; beyond it new events are dropped and logged.
pub const THREAD_EVENT_QUEUE: usize = 256;
/// How often the watcher checks whether any `thread_event` routine is enabled.
pub const SUBSCRIPTION_RECHECK: Duration = Duration::from_secs(5);

/// One detected thread lifecycle event with its safe_generic payload.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadEventRecord {
    pub seq: u64,
    /// When the event happened (from the card when it says so, else when it was seen).
    pub at_ms: i64,
    pub kind: StoredThreadEventKind,
    pub thread_id: String,
    pub project_id: String,
    /// What makes this event distinct from an earlier one of the same kind on the thread (the
    /// run's completion time, the request kind, time and count, or the pull request's state).
    pub detail: String,
    pub payload: Value,
}

/// What the watcher remembers about a thread between card changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ThreadSnapshot {
    completed_at: Option<String>,
    needs_kind: Option<String>,
    open_asks: u32,
    /// Pull request states seen so far; a card without pull requests (the raw store card) never
    /// erases them.
    pull_requests: HashMap<String, String>,
}

/// One detected change of a card: kind, dedup detail, when it happened (if the card says), payload.
pub type CardEvent = (StoredThreadEventKind, String, Option<i64>, Value);

fn text_of<T: serde::Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

fn parse_ms(at: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(at?)
        .ok()
        .map(|t| t.timestamp_millis())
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

fn pr_changed_at(pr: &goat2_contracts::ThreadCardPullRequest) -> Option<i64> {
    [&pr.updated_at, &pr.merged_at, &pr.closed_at]
        .into_iter()
        .filter_map(|at| parse_ms(at.as_deref()))
        .max()
}

/// The event kind a waiting request maps to; none for kinds this host does not know.
pub fn request_event_kind(kind: &RequestKind) -> Option<StoredThreadEventKind> {
    match kind {
        RequestKind::Approval => Some(StoredThreadEventKind::ApprovalRequested),
        RequestKind::Unknown(_) => None,
        _ => Some(StoredThreadEventKind::ThreadNeedsInput),
    }
}

/// The snapshot after `card`, starting from `previous` (pull request states accumulate).
pub fn advance(previous: &ThreadSnapshot, card: &ThreadCard) -> ThreadSnapshot {
    let mut pull_requests = previous.pull_requests.clone();
    for pr in card.pull_requests.iter().flatten() {
        pull_requests.insert(pr_key(pr), pr_state(pr));
    }
    ThreadSnapshot {
        completed_at: card.latest_run_completed_at.clone(),
        needs_kind: card
            .needs_you
            .as_ref()
            .map(|needs| needs.kind.as_str().to_owned()),
        open_asks: card.open_asks,
        pull_requests,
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
pub fn diff_card(previous: Option<&ThreadSnapshot>, card: &ThreadCard) -> Vec<CardEvent> {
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
                parse_ms(Some(completed_at)),
                safe_generic_payload(card, kind, None),
            ));
        }
    }
    if let Some(needs) = &card.needs_you
        && let Some(kind) = request_event_kind(&needs.kind)
        && (previous.needs_kind.as_deref() != Some(needs.kind.as_str())
            || card.open_asks > previous.open_asks)
    {
        events.push((
            kind,
            format!(
                "{}|{}|{}",
                needs.kind.as_str(),
                card.needs_you_at.as_deref().unwrap_or(""),
                card.open_asks
            ),
            None,
            safe_generic_payload(card, kind, None),
        ));
    }
    for pr in card.pull_requests.iter().flatten() {
        let key = pr_key(pr);
        let state = pr_state(pr);
        let known = previous.pull_requests.get(&key);
        if known == Some(&state) {
            continue;
        }
        // A pull request seen for the first time (the overlay arrives after the raw card) fires
        // only by its own timestamp, so linking an old one is not a new event.
        let at = pr_changed_at(pr);
        if known.is_none() && at.is_none() {
            continue;
        }
        let kind = StoredThreadEventKind::PrUpdated;
        events.push((
            kind,
            format!("{key}|{state}"),
            at,
            safe_generic_payload(card, kind, Some(pr)),
        ));
    }
    events
}

/// The events of a seeded card that happened at or after `since_ms` (by the card's own
/// timestamps): what a new or recovering subscription must not lose.
pub fn seed_events(card: &ThreadCard, since_ms: i64) -> Vec<CardEvent> {
    diff_card(None, card)
        .into_iter()
        .filter(|(kind, _, at, _)| match kind {
            StoredThreadEventKind::ThreadNeedsInput | StoredThreadEventKind::ApprovalRequested => {
                parse_ms(card.needs_you_at.as_deref()).is_some_and(|at| at >= since_ms)
            }
            _ => at.is_some_and(|at| at >= since_ms),
        })
        .collect()
}

/// Whether `event` fires `task`, as far as the routine itself says (false for every
/// non-`thread_event` routine). The consumer also checks the persisted thread ownership.
pub fn thread_event_matches(task: &TaskRecord, event: &ThreadEventRecord) -> bool {
    let StoredSchedule::ThreadEvent { event_kind, filter } = &task.schedule else {
        return false;
    };
    *event_kind == event.kind
        && task.project_id == event.project_id
        && event.at_ms >= task.updated_at_ms
        && task.bound_thread_id.as_deref() != Some(event.thread_id.as_str())
        && !task
            .recent_runs
            .iter()
            .chain(task.last_run.iter())
            .any(|run| run.thread_id.as_deref() == Some(event.thread_id.as_str()))
        && filter
            .as_ref()
            .and_then(|f| f.payload.as_deref())
            .unwrap_or_default()
            .iter()
            .all(|predicate| payload_predicate_matches(predicate, &event.payload))
}

/// Whether one of `task_id`'s firings ran in the event's thread (persisted, all runs ever).
pub fn owned_by_task(runner: &Runner, task_id: &str, event: &TriggerEvent) -> bool {
    let TriggerEvent::Thread(event) = event else {
        return false;
    };
    let store = runner.store().lock().unwrap_or_else(|p| p.into_inner());
    // An unreadable ownership row fails closed: the routine is not fired.
    store
        .task_owns_thread(task_id, &event.thread_id)
        .unwrap_or(true)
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

/// The earliest last-update time among enabled `thread_event` routines; `None` when none exists.
fn thread_routines_since(runner: &Runner) -> Result<Option<i64>, ScheduleError> {
    let store = runner.store().lock().unwrap_or_else(|p| p.into_inner());
    Ok(store
        .list_readable_tasks()?
        .iter()
        .filter(|task| task.enabled && task.schedule.is_thread_event())
        .map(|task| task.updated_at_ms)
        .min())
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
    fn record(
        &self,
        card: &ThreadCard,
        events: Vec<CardEvent>,
        seen_at_ms: i64,
    ) -> Vec<ThreadEventRecord> {
        let project_id = card_project(card);
        events
            .into_iter()
            .map(|(kind, detail, at, payload)| ThreadEventRecord {
                seq: self.seq.fetch_add(1, Ordering::Relaxed) + 1,
                at_ms: at.unwrap_or(seen_at_ms),
                kind,
                thread_id: card.id.as_str().to_owned(),
                project_id: project_id.clone(),
                detail,
                payload,
            })
            .collect()
    }

    /// Forget every snapshot and take `cards` as the baseline. Returns the events stamped at or
    /// after `since_ms` (they happened while nobody watched and must still fire).
    pub fn seed(
        &mut self,
        cards: impl IntoIterator<Item = ThreadCard>,
        since_ms: i64,
        now_ms: i64,
    ) -> Vec<ThreadEventRecord> {
        self.snapshots.clear();
        let mut events = Vec::new();
        for card in cards {
            if card.bot_id.is_some() || self.snapshots.len() >= MAX_THREAD_SNAPSHOTS {
                continue;
            }
            events.extend(self.record(&card, seed_events(&card, since_ms), now_ms));
            self.snapshots.insert(
                card.id.as_str().to_owned(),
                advance(&ThreadSnapshot::default(), &card),
            );
        }
        events
    }

    pub fn tracked(&self) -> usize {
        self.snapshots.len()
    }

    /// The events of one card change seen at `now_ms`; updates the snapshot.
    pub fn observe(&mut self, card: &ThreadCard, now_ms: i64) -> Vec<ThreadEventRecord> {
        if card.bot_id.is_some() {
            return Vec::new();
        }
        let id = card.id.as_str();
        let known = self.snapshots.get(id);
        if known.is_none() && self.snapshots.len() >= MAX_THREAD_SNAPSHOTS {
            return Vec::new();
        }
        let events = diff_card(known, card);
        let next = advance(known.unwrap_or(&ThreadSnapshot::default()), card);
        self.snapshots.insert(id.to_owned(), next);
        self.record(card, events, now_ms)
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

/// Clears [ThreadWatchState] however the watcher task ends (including abort at shutdown).
struct Unsubscribed(Arc<ThreadWatchState>);

impl Drop for Unsubscribed {
    fn drop(&mut self) {
        self.0.subscribed.store(false, Ordering::SeqCst);
    }
}

/// A live subscription: the card receiver and the seeded watcher.
pub struct Subscription {
    rx: broadcast::Receiver<CardUpdate>,
    watcher: ThreadEventWatcher,
    /// The events the seed replayed, still to send.
    pending: Vec<ThreadEventRecord>,
}

/// Subscribes to card changes and seeds the baseline (subscribe first, then read, so no change
/// between the two is missed), replaying events stamped at or after `since_ms`.
pub fn subscribe(host: &Host, since_ms: i64, now_ms: i64) -> Subscription {
    let rx = host.cards_tx().subscribe();
    let mut watcher = ThreadEventWatcher::default();
    let pending = watcher.seed(host.store().cards(), since_ms, now_ms);
    Subscription {
        rx,
        watcher,
        pending,
    }
}

/// Subscribes now when a `thread_event` routine is enabled, and spawns the watcher task feeding
/// `tx`. Events of the routines' own lifetime that happened before the subscription replay.
pub fn start_watcher(
    runner: &Runner,
    host: &Host,
    tx: mpsc::Sender<TriggerEvent>,
    recheck: Duration,
) -> Arc<ThreadWatchState> {
    let state = Arc::new(ThreadWatchState::default());
    let initial = thread_routines_since(runner)
        .ok()
        .flatten()
        .map(|since| subscribe(host, since, runner.now_ms()));
    state.set(initial.is_some());
    let runner = runner.clone();
    let task_host = host.clone();
    let task_state = Arc::clone(&state);
    let handle = tokio::spawn(async move {
        let _reset = Unsubscribed(Arc::clone(&task_state));
        run_watcher(runner, task_host, tx, initial, recheck, &task_state).await;
    });
    host.track(&handle);
    state
}

/// Sends `events`; false once the consumer is gone.
fn send_all(
    tx: &mpsc::Sender<TriggerEvent>,
    events: Vec<ThreadEventRecord>,
    dropped: &mut u64,
) -> bool {
    for event in events {
        match tx.try_send(TriggerEvent::Thread(event)) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                *dropped += 1;
                if dropped.is_power_of_two() {
                    tracing::warn!(
                        dropped = *dropped,
                        "thread event trigger: queue full, events dropped"
                    );
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
        }
    }
    true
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
    // Last time a card change was processed: a lagged or reset stream replays from here.
    let mut watermark_ms = runner.now_ms();
    // One persistent interval: card traffic cannot postpone the recheck.
    let mut tick = tokio::time::interval(recheck);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    tick.tick().await;
    while !host.is_shutting_down() {
        if let Some(sub) = subscription.as_mut()
            && !send_all(&tx, std::mem::take(&mut sub.pending), &mut dropped)
        {
            return;
        }
        let Some(sub) = subscription.as_mut() else {
            tick.tick().await;
            if let Ok(Some(since)) = thread_routines_since(&runner) {
                subscription = Some(subscribe(&host, since, runner.now_ms()));
                watermark_ms = runner.now_ms();
                state.set(true);
            }
            continue;
        };
        tokio::select! {
            update = sub.rx.recv() => match update {
                Ok(CardUpdate::Changed(card) | CardUpdate::Refreshed(card)) => {
                    let now = runner.now_ms();
                    watermark_ms = now;
                    let events = sub.watcher.observe(&card, now);
                    if !send_all(&tx, events, &mut dropped) {
                        return;
                    }
                }
                Ok(CardUpdate::Removed { thread_id, .. }) => sub.watcher.forget(thread_id.as_str()),
                Ok(CardUpdate::Reset(_)) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Re-baseline and replay what happened since the last processed change.
                    tracing::debug!("thread event trigger: card stream reset or lagged, re-seeding");
                    let since = thread_routines_since(&runner)
                        .ok()
                        .flatten()
                        .map_or(watermark_ms, |since| since.max(watermark_ms));
                    *sub = subscribe(&host, since, runner.now_ms());
                    state.set(true);
                }
                Ok(_) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            _ = tick.tick() => {
                if matches!(thread_routines_since(&runner), Ok(None)) {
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
