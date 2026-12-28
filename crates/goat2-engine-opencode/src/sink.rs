//! The production [Sink]: the helper event vocabulary turned into [EngineEvent]s for the host.
//!
//! Ported from `crates/goat2-engine-sdk/src/helper/translator.rs` (the driver side of the helper
//! protocol), so the native driver reports exactly what the helper driver did:
//! - items get `threadId`, `runId` (null), a per-session `ordinal` and `providerThreadId` (the
//!   engine ref) and must validate as a [TurnItem]; one that does not is dropped with a log line;
//! - an Error item of failure class usage-limit is followed by [EngineEvent::UsageLimited];
//! - every event passes the helper's stateful redactor (session secrets, runtime credentials
//!   registered with [Sink::add_secrets], chunk-boundary holdback for streamed deltas);
//! - with an inbox engine (OpenCode 2) accepted steers that were never settled are reported
//!   cancelled right before [EngineEvent::Exited], so the host requeues them;
//! - [EngineEvent::Exited] goes out once; nothing follows it.
//!
//! Every method takes one lock around redaction and the send, so events keep their order across
//! the tasks a backend runs.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::{
    ContentStreamKind, EngineItemLocator, InputId, ItemId, ProviderFailureClass, ProviderGoal,
    ProviderInstanceId, RequestKind, ThreadId, ThreadTokenUsageSnapshot, TurnItem, TurnItemBody,
    TurnItemStatus,
};
use goat2_engine_api::{EngineEvent, SteerStatus, TurnOutcome};
use goat2_engine_sdk::event_redaction::{EngineEventRedactor, EngineRedaction};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::seam::{LogLevel, Sink};

/// Log lines kept for diagnostics (the helper driver's `LOG_TAIL_LINES`).
const LOG_TAIL_LINES: usize = 200;
/// The reason of a steer cancelled because the session died before it was read.
pub(crate) const UNREAD_STEER_REASON: &str = "the OpenCode session ended before the steer was read";

/// Accepted steers per turn and the inputs the backend already settled (the helper driver's
/// `SteerLedger`). Kept only for engines that take unread steers back on their next start.
#[derive(Default)]
struct SteerLedger {
    accepted: HashMap<String, Vec<(u64, Vec<InputId>)>>,
    next_token: u64,
    settled: HashMap<String, HashSet<InputId>>,
}

struct State {
    redaction: EngineRedaction,
    extra_secrets: Vec<String>,
    redactor: EngineEventRedactor,
    steers: Option<SteerLedger>,
    /// The live rows by item id, until their item completes.
    started: HashMap<String, Started>,
    exited: bool,
}

/// One live row: the place it holds in the thread and what a reader last saw of it.
struct Started {
    turn_id: String,
    ordinal: u32,
    /// The item without its `updatedAt`.
    shown: Value,
}

/// The sink one native session reports through.
pub(crate) struct EventSink {
    tx: mpsc::UnboundedSender<EngineEvent>,
    thread_id: ThreadId,
    engine_ref: Mutex<String>,
    ordinal: AtomicU32,
    state: Mutex<State>,
    logs: Mutex<VecDeque<String>>,
    clock: Box<dyn Fn() -> String + Send + Sync>,
}

impl std::fmt::Debug for EventSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventSink")
            .field("thread_id", &self.thread_id)
            .finish_non_exhaustive()
    }
}

/// ISO-8601 UTC with milliseconds, as JavaScript's `Date.prototype.toISOString`.
pub(crate) fn iso_now() -> String {
    format!("{:.3}", jiff::Timestamp::now())
}

/// Milliseconds since the epoch as [iso_now] writes a time; None outside its range.
pub(crate) fn iso_from_ms(ms: i64) -> Option<String> {
    let time = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(format!("{time:.3}"))
}

impl EventSink {
    /// A sink for one session; events go to the returned receiver.
    pub(crate) fn new(
        thread_id: ThreadId,
        redaction: EngineRedaction,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<EngineEvent>) {
        Self::with_clock(thread_id, redaction, iso_now)
    }

    /// [EventSink::new] with its own clock (tests pin [Sink::now]).
    pub(crate) fn with_clock(
        thread_id: ThreadId,
        redaction: EngineRedaction,
        clock: impl Fn() -> String + Send + Sync + 'static,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<EngineEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let redactor = EngineEventRedactor::new(Arc::new(redaction.clone()));
        let sink = Self {
            tx,
            thread_id,
            engine_ref: Mutex::new(String::new()),
            ordinal: AtomicU32::new(0),
            state: Mutex::new(State {
                redaction,
                extra_secrets: Vec::new(),
                redactor,
                steers: None,
                started: HashMap::new(),
                exited: false,
            }),
            logs: Mutex::new(VecDeque::new()),
            clock: Box::new(clock),
        };
        (Arc::new(sink), rx)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        // Every holder only edits plain maps and sends on a channel: nothing is torn by a panic.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The engine's own session id, written into every later item as `providerThreadId`.
    pub(crate) fn set_engine_ref(&self, engine_ref: &str) {
        *self
            .engine_ref
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = engine_ref.to_owned();
    }

    /// Keep a steer ledger: the engine takes unread steers back when it restarts.
    pub(crate) fn track_unread_steers(&self) {
        let mut state = self.state();
        if state.steers.is_none() {
            state.steers = Some(SteerLedger::default());
        }
    }

    /// Record a steer before it is sent (so an exit right behind its answer still sees it);
    /// returns a token to [EventSink::forget_steer] it when the engine refused it.
    pub(crate) fn record_steer(&self, turn_id: &str, input_ids: Vec<InputId>) -> Option<u64> {
        let mut state = self.state();
        let ledger = state.steers.as_mut()?;
        ledger.next_token += 1;
        let token = ledger.next_token;
        ledger
            .accepted
            .entry(turn_id.to_owned())
            .or_default()
            .push((token, input_ids));
        Some(token)
    }

    /// Drop a recorded steer the engine refused (it never reached the engine).
    pub(crate) fn forget_steer(&self, turn_id: &str, token: u64) {
        let mut state = self.state();
        if let Some(groups) = state
            .steers
            .as_mut()
            .and_then(|ledger| ledger.accepted.get_mut(turn_id))
        {
            groups.retain(|(id, _)| *id != token);
        }
    }

    /// Whether [EngineEvent::Exited] went out.
    pub(crate) fn has_exited(&self) -> bool {
        self.state().exited
    }

    /// The recent log lines (scrubbed), oldest first.
    #[cfg(test)]
    pub(crate) fn recent_logs(&self) -> Vec<String> {
        self.logs
            .lock()
            .map(|logs| logs.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Scrub session secrets from a text the core shows (errors, reasons).
    pub(crate) fn scrub(&self, text: &str) -> String {
        self.state().redactor.scrub_text(text)
    }

    fn remember(&self, line: String) {
        let line = self.scrub(&line);
        if let Ok(mut logs) = self.logs.lock() {
            if logs.len() == LOG_TAIL_LINES {
                logs.pop_front();
            }
            logs.push_back(line);
        }
    }

    /// Redact, observe and send one event (and the usage-limit event an Error item implies).
    fn emit(&self, event: EngineEvent) {
        let mut state = self.state();
        if state.exited {
            return;
        }
        if matches!(event, EngineEvent::Exited { .. }) {
            state.exited = true;
            state.started.clear();
            Self::cancel_unread(&mut state, &self.tx);
        }
        for scrubbed in state.redactor.apply(event) {
            Self::observe(&mut state, &scrubbed);
            let limited = usage_limited(&scrubbed);
            let _ = self.tx.send(scrubbed);
            if let Some(limited) = limited {
                let _ = self.tx.send(limited);
            }
        }
    }

    /// Track settlement so an exit can report unread steers (translator.rs `observe`).
    fn observe(state: &mut State, event: &EngineEvent) {
        let Some(ledger) = state.steers.as_mut() else {
            return;
        };
        match event {
            EngineEvent::SteerUpdated {
                turn_id, input_ids, ..
            } => {
                ledger
                    .settled
                    .entry(turn_id.clone())
                    .or_default()
                    .extend(input_ids.iter().cloned());
            }
            EngineEvent::TurnFinished { turn_id, .. } => {
                ledger.accepted.remove(turn_id);
                ledger.settled.remove(turn_id);
            }
            _ => {}
        }
    }

    /// Before Exited: every accepted steer never settled is reported cancelled (translator.rs
    /// `cancel_unread`).
    fn cancel_unread(state: &mut State, tx: &mpsc::UnboundedSender<EngineEvent>) {
        let Some(ledger) = state.steers.as_mut() else {
            return;
        };
        let accepted = std::mem::take(&mut ledger.accepted);
        let mut cancelled = Vec::new();
        for (turn_id, groups) in accepted {
            let settled = ledger.settled.remove(&turn_id).unwrap_or_default();
            for (_, group) in groups {
                let input_ids: Vec<InputId> = group
                    .into_iter()
                    .filter(|id| !settled.contains(id))
                    .collect();
                if !input_ids.is_empty() {
                    cancelled.push(EngineEvent::SteerUpdated {
                        turn_id: turn_id.clone(),
                        input_ids,
                        status: SteerStatus::Cancelled {
                            reason: UNREAD_STEER_REASON.into(),
                        },
                    });
                }
            }
        }
        ledger.settled.clear();
        for event in cancelled {
            for scrubbed in state.redactor.apply(event) {
                let _ = tx.send(scrubbed);
            }
        }
    }

    /// Fill `threadId`, `runId`, `ordinal`, `providerThreadId` and validate (translator.rs `item`).
    /// `ordinal`: the one its live row holds; None takes the next.
    fn item(&self, raw: Value, ordinal: Option<u32>) -> Result<TurnItem, String> {
        let Value::Object(mut map) = raw else {
            return Err("item is not an object".into());
        };
        let ordinal = ordinal.unwrap_or_else(|| self.ordinal.fetch_add(1, Ordering::Relaxed));
        let engine_ref = self
            .engine_ref
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        map.insert("threadId".into(), json!(self.thread_id));
        map.insert("runId".into(), Value::Null);
        map.insert("ordinal".into(), json!(ordinal));
        map.insert("providerThreadId".into(), json!(engine_ref));
        serde_json::from_value(Value::Object(map)).map_err(|error| format!("invalid item: {error}"))
    }

    fn optional_item(&self, raw: Option<Value>, what: &str) -> Result<Option<Box<TurnItem>>, ()> {
        match raw.filter(|item| !item.is_null()) {
            None => Ok(None),
            Some(raw) => match self.item(raw, None) {
                Ok(item) => Ok(Some(Box::new(item))),
                Err(problem) => {
                    self.remember(format!("dropped {what}: {problem}"));
                    Err(())
                }
            },
        }
    }
}

/// The usage-limit event an Error item of class usage-limit implies (translator.rs).
fn usage_limited(event: &EngineEvent) -> Option<EngineEvent> {
    let EngineEvent::ItemCompleted { turn_id, item, .. } = event else {
        return None;
    };
    match &item.body {
        TurnItemBody::Error { failure, .. }
            if failure.class == ProviderFailureClass::UsageLimit =>
        {
            Some(EngineEvent::UsageLimited {
                turn_id: Some(turn_id.clone()),
                message: failure.message.clone(),
                reset_at: failure
                    .reset_at
                    .as_ref()
                    .and_then(Option::as_deref)
                    .and_then(crate::common::failures::parse_explicit_reset_at),
            })
        }
        _ => None,
    }
}

impl Sink for EventSink {
    fn text_delta(&self, turn_id: &str, item_id: &str, text: &str) {
        self.emit(EngineEvent::TextDelta {
            turn_id: turn_id.to_owned(),
            item_id: ItemId::from(item_id),
            text: text.to_owned(),
        });
    }

    fn content_delta(&self, turn_id: &str, item_id: &str, kind: ContentStreamKind, text: &str) {
        self.emit(EngineEvent::ContentDelta {
            turn_id: turn_id.to_owned(),
            item_id: ItemId::from(item_id),
            stream_kind: kind,
            text: text.to_owned(),
        });
    }

    fn item_started(&self, turn_id: &str, item: Value) {
        let Some(id) = item.get("id").and_then(Value::as_str).map(str::to_owned) else {
            self.remember("dropped event: a started item without an id".into());
            return;
        };
        let mut shown = item.clone();
        if let Some(fields) = shown.as_object_mut() {
            fields.remove("updatedAt");
        }
        let ordinal = {
            let state = self.state();
            match state.started.get(&id) {
                Some(row) if row.shown == shown => return,
                row => row.map(|row| row.ordinal),
            }
        };
        let item = match self.item(item, ordinal) {
            Ok(item) => item,
            Err(problem) => {
                self.remember(format!("dropped event: {problem}"));
                return;
            }
        };
        let row = Started {
            turn_id: turn_id.to_owned(),
            ordinal: item.ordinal,
            shown,
        };
        self.state().started.insert(id, row);
        self.emit(EngineEvent::ItemStarted {
            turn_id: turn_id.to_owned(),
            item: Box::new(item),
        });
    }

    fn item_completed(&self, turn_id: &str, item: Value, locator: Option<(String, String)>) {
        let row = item
            .get("id")
            .and_then(Value::as_str)
            .and_then(|id| self.state().started.remove(id));
        match self.item(item, row.map(|row| row.ordinal)) {
            Ok(item) => self.emit(EngineEvent::ItemCompleted {
                turn_id: turn_id.to_owned(),
                item: Box::new(item),
                locator: locator.map(|(turn_id, item_id)| EngineItemLocator { turn_id, item_id }),
            }),
            Err(problem) => self.remember(format!("dropped event: {problem}")),
        }
    }

    fn request_opened(
        &self,
        turn_id: &str,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        let Ok(item) = self.optional_item(item, "request") else {
            return;
        };
        self.emit(EngineEvent::RequestOpened {
            turn_id: turn_id.to_owned(),
            key: key.to_owned(),
            item_id: item_id.map(ItemId::from),
            kind,
            summary: summary.to_owned(),
            item,
        });
    }

    fn request_closed(&self, key: &str) {
        self.emit(EngineEvent::RequestClosed {
            key: key.to_owned(),
        });
    }

    fn session_request_opened(
        &self,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        let Ok(item) = self.optional_item(item, "session request") else {
            return;
        };
        self.emit(EngineEvent::SessionRequestOpened {
            key: key.to_owned(),
            item_id: item_id.map(ItemId::from),
            kind,
            summary: summary.to_owned(),
            item,
        });
    }

    fn continuation_requested(&self, key: &str, text: &str) {
        self.emit(EngineEvent::ContinuationRequested {
            key: key.to_owned(),
            text: text.to_owned(),
            trigger: None,
        });
    }

    fn continuation_withdrawn(&self, key: &str) {
        self.emit(EngineEvent::ContinuationWithdrawn {
            key: key.to_owned(),
        });
    }

    fn auth_required(
        &self,
        turn_id: Option<&str>,
        url: Option<&str>,
        message: &str,
        key: Option<&str>,
    ) {
        self.emit(EngineEvent::AuthRequired {
            key: key.map(str::to_owned),
            turn_id: turn_id.map(str::to_owned),
            url: url.map(str::to_owned),
            message: message.to_owned(),
        });
    }

    fn usage_limited(&self, turn_id: Option<&str>, message: &str, reset_at: Option<&str>) {
        self.emit(EngineEvent::UsageLimited {
            turn_id: turn_id.map(str::to_owned),
            message: message.to_owned(),
            reset_at: reset_at.and_then(crate::common::failures::parse_explicit_reset_at),
        });
    }

    fn provider_retry(
        &self,
        turn_id: &str,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
    ) {
        self.emit(EngineEvent::ProviderRetry {
            turn_id: turn_id.to_owned(),
            failure,
            retry,
        });
    }

    fn account_signal(&self, signal: goat2_engine_api::AccountSignal) {
        self.emit(EngineEvent::AccountSignal { signal });
    }

    fn token_usage(&self, turn_id: Option<&str>, usage: ThreadTokenUsageSnapshot) {
        self.emit(EngineEvent::TokenUsage {
            turn_id: turn_id.map(str::to_owned),
            usage,
        });
    }

    fn subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: &str,
        status: TurnItemStatus,
        title: Option<&str>,
        progress: Option<&str>,
    ) {
        self.emit(EngineEvent::SubagentUpdate {
            turn_id: turn_id.map(str::to_owned),
            subagent_id: subagent_id.to_owned(),
            status,
            title: title.map(str::to_owned),
            progress: progress.map(str::to_owned),
            detail: None,
        });
    }

    fn goal_updated(&self, goal: Option<ProviderGoal>) {
        self.emit(EngineEvent::GoalUpdated { goal });
    }

    fn turn_finished(&self, turn_id: &str, outcome: TurnOutcome) {
        // A background subagent's item still comes after its turn; every other row ends with it.
        self.state()
            .started
            .retain(|_, row| row.turn_id != turn_id || row.shown["type"] == "subagent");
        self.emit(EngineEvent::TurnFinished {
            turn_id: turn_id.to_owned(),
            outcome,
        });
    }

    fn steer_updated(&self, turn_id: &str, input_ids: Vec<InputId>, status: SteerStatus) {
        self.emit(EngineEvent::SteerUpdated {
            turn_id: turn_id.to_owned(),
            input_ids,
            status,
        });
    }

    fn exited(&self, reason: &str) {
        self.emit(EngineEvent::Exited {
            reason: reason.to_owned(),
        });
    }

    fn log(&self, level: LogLevel, message: &str) {
        let level = match level {
            LogLevel::Debug => "debug",
            LogLevel::Warn => "warn",
        };
        let line = format!("{level}: {message}");
        self.remember(line);
    }

    fn add_secrets(&self, secrets: &[String]) {
        let mut state = self.state();
        let fresh: Vec<String> = secrets
            .iter()
            .filter(|secret| !secret.is_empty() && !state.extra_secrets.contains(secret))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return;
        }
        state.extra_secrets.extend(fresh);
        let redaction = state
            .redaction
            .clone()
            .with_extra_secrets(state.extra_secrets.iter().map(String::as_str));
        state.redactor = EngineEventRedactor::new(Arc::new(redaction));
    }

    fn now(&self) -> String {
        (self.clock)()
    }
}

/// [ProviderInstanceId] of a session (the instance target's, else the engine config's).
pub(crate) fn instance_of(spec: &goat2_engine_api::SessionSpec) -> ProviderInstanceId {
    spec.instance
        .as_ref()
        .map(|target| target.instance_id.clone())
        .unwrap_or_else(|| spec.engine.provider_instance_id.clone())
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod tests;
