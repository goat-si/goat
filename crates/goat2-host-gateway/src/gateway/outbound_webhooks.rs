//! Outbound webhooks (backlog B-07): the host posts signed JSON callbacks to subscriber URLs when
//! a run completes or fails, an approval is requested, a routine fires or a board raises an alert.
//!
//! Layout:
//! - this file: the event kinds, the [OutboundEvent] envelope and its payload builders (pure,
//!   value-bounded and redacted), the in-process [OutboundEventBus], HMAC signing and the retry
//!   backoff schedule;
//! - [net_guard]: SSRF checks on every target URL, every resolved address and every redirect;
//! - [store]: the hardened `0o600` SQLite subscription table and delivery log (attempts, status
//!   codes, latencies, retry counts, value-free error summaries), with the target URL and signing
//!   secret kept in the host secret store and never in SQLite;
//! - [dispatcher]: the worker that fans events out to subscriptions, delivers them and schedules
//!   retries durably.
//!
//! Secrets never leave the secret store except to sign a request: list and read responses carry
//! only the URL's origin, errors are value-free codes, and `Debug` output redacts secret material.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering};

use goat2_contracts::{
    BoardEvent, BoardEventKind, BoardPrincipal, LogEvent, LogLine, RequestKind, RequestOpened,
    RunFinished, RunOutcome, ThreadCard, ThreadId, WebhookSignatureEncoding,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::webhooks::{WebhookSecret, compute_webhook_signature};

pub mod dispatcher;
mod http;
pub mod net_guard;
mod slot;
pub mod store;
mod thread_events;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

pub use dispatcher::{
    CreateSubscription, CreatedSubscription, DispatcherConfig, OutboundWebhookDispatcher,
    OutboundWebhookError,
};
pub use http::router;
pub use net_guard::{NetGuard, NetGuardError, PinnedTarget};
pub use slot::{OUTBOUND_WEBHOOKS_DB, OutboundWebhooks};
pub use store::{
    AttemptOutcome, AttemptRecord, DeliveryRecord, DeliveryStatus, NextStep, OutboundWebhookStore,
    SubscriptionRecord, SubscriptionSecrets,
};
pub use thread_events::{PR_WATCH_INPUT_PREFIX, thread_events_for_line};

/// Header carrying the event type (for example `run.completed`).
pub const EVENT_HEADER: &str = "x-goat-event";
/// Header carrying the event id; identical across retries and subscriptions (receiver dedupe key).
pub const EVENT_ID_HEADER: &str = "x-goat-event-id";
/// Header carrying the delivery id (one per event and subscription), identical across retries.
pub const DELIVERY_HEADER: &str = "x-goat-delivery";
/// Header carrying the 1-based attempt number.
pub const ATTEMPT_HEADER: &str = "x-goat-attempt";
/// Header carrying the Unix time in seconds that the signature covers.
pub const TIMESTAMP_HEADER: &str = "x-goat-timestamp";
/// Header carrying `v1=<hex HMAC-SHA256 of "{timestamp}.{body}">`.
pub const SIGNATURE_HEADER: &str = "x-goat-signature";
/// Prefix of the signature header value.
pub const SIGNATURE_PREFIX: &str = "v1=";
/// User agent of every outbound webhook request.
pub const USER_AGENT: &str = "GOAT2-Webhooks/1";

/// Retries after the first attempt before a delivery is marked failed for good.
pub const MAX_RETRIES: u32 = 5;
/// The first attempt plus [MAX_RETRIES].
pub const MAX_ATTEMPTS: u32 = MAX_RETRIES + 1;
/// Delay before the first retry; each later retry doubles it.
pub const BACKOFF_BASE_MS: u64 = 30_000;
/// Upper bound of one backoff delay before jitter.
pub const BACKOFF_CAP_MS: u64 = 15 * 60_000;
/// Jitter adds at most this share of the delay (bounded, never negative).
pub const BACKOFF_JITTER_PERCENT: u64 = 20;
/// Upper bound for a receiver's `Retry-After` hint.
pub const RETRY_AFTER_CAP_MS: u64 = 60 * 60_000;

/// Longest free text (summary, reason, title) copied into a payload, in characters.
pub const MAX_TEXT_CHARS: usize = 500;
/// Smallest accepted signing secret, in bytes.
pub const MIN_SECRET_BYTES: usize = 16;
/// Largest accepted signing secret, in bytes.
pub const MAX_SECRET_BYTES: usize = 256;
/// Events the bus holds for the dispatcher before it drops new ones.
pub const BUS_CAPACITY: usize = 1024;

/// The host events a subscription can receive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum OutboundEventKind {
    /// A run finished with outcome `completed`.
    #[serde(rename = "run.completed")]
    RunCompleted,
    /// A run finished with outcome `failed`.
    #[serde(rename = "run.failed")]
    RunFailed,
    /// A run opened an approval request.
    #[serde(rename = "approval.requested")]
    ApprovalRequested,
    /// A scheduled routine fired and was dispatched.
    #[serde(rename = "routine.fired")]
    RoutineFired,
    /// A board post escalated: an emergency, a blocked report or an urgent post.
    #[serde(rename = "board.alert")]
    BoardAlert,
    /// A thread's turn finished with outcome `completed`.
    #[serde(rename = "thread.completed")]
    ThreadCompleted,
    /// A thread needs a person: any open request except a usage limit.
    #[serde(rename = "thread.needs_input")]
    ThreadNeedsInput,
    /// A thread's turn finished with outcome `failed`.
    #[serde(rename = "thread.failed")]
    ThreadFailed,
    /// A pull request watch relayed an update into a thread.
    #[serde(rename = "pr.updated")]
    PrUpdated,
}

impl OutboundEventKind {
    /// Every kind, in wire order.
    pub const ALL: [Self; 9] = [
        Self::RunCompleted,
        Self::RunFailed,
        Self::ApprovalRequested,
        Self::RoutineFired,
        Self::BoardAlert,
        Self::ThreadCompleted,
        Self::ThreadNeedsInput,
        Self::ThreadFailed,
        Self::PrUpdated,
    ];

    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RunCompleted => "run.completed",
            Self::RunFailed => "run.failed",
            Self::ApprovalRequested => "approval.requested",
            Self::RoutineFired => "routine.fired",
            Self::BoardAlert => "board.alert",
            Self::ThreadCompleted => "thread.completed",
            Self::ThreadNeedsInput => "thread.needs_input",
            Self::ThreadFailed => "thread.failed",
            Self::PrUpdated => "pr.updated",
        }
    }

    /// This kind's bit in an [OutboundEventBus] subscription mask.
    pub const fn bit(self) -> u16 {
        1 << (self as u16)
    }

    /// Parses a wire name.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }
}

/// What a subscription's payloads carry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PayloadMode {
    /// Every field, free text redacted and clamped.
    #[default]
    Full,
    /// Generic event metadata only: ids, kinds and states; no titles, summaries, reasons or text.
    SafeGeneric,
}

impl PayloadMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::SafeGeneric => "safe_generic",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        [Self::Full, Self::SafeGeneric]
            .into_iter()
            .find(|mode| mode.as_str() == value)
    }
}

/// One event on its way to subscribers. The id is derived from the event's identity, so the same
/// fact published twice (a replayed log line) fans out once.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboundEvent {
    pub id: String,
    pub kind: OutboundEventKind,
    pub occurred_at_ms: u64,
    pub data: Value,
}

impl OutboundEvent {
    /// An event whose id is derived from `kind` and the identity parts.
    pub fn new(
        kind: OutboundEventKind,
        identity: &[&str],
        occurred_at_ms: u64,
        data: Value,
    ) -> Self {
        let mut hash = Sha256::new();
        hash.update(kind.as_str().as_bytes());
        for part in identity {
            hash.update([0u8]);
            hash.update(part.as_bytes());
        }
        let digest = hash.finalize();
        let mut id = String::with_capacity(36);
        id.push_str("evt_");
        for byte in &digest[..16] {
            id.push_str(&format!("{byte:02x}"));
        }
        Self {
            id,
            kind,
            occurred_at_ms,
            data,
        }
    }

    /// The JSON body posted to [PayloadMode::Full] subscribers.
    pub fn body(&self) -> Vec<u8> {
        self.envelope(PayloadMode::Full, &self.data)
    }

    /// The JSON body posted to [PayloadMode::SafeGeneric] subscribers: see
    /// [thread_events::generic_data].
    pub fn generic_body(&self) -> Vec<u8> {
        self.envelope(
            PayloadMode::SafeGeneric,
            &thread_events::generic_data(&self.data),
        )
    }

    fn envelope(&self, payload: PayloadMode, data: &Value) -> Vec<u8> {
        let envelope = json!({
            "id": self.id,
            "type": self.kind.as_str(),
            "createdAtMs": self.occurred_at_ms,
            "payload": payload.as_str(),
            "data": data,
        });
        serde_json::to_vec(&envelope).unwrap_or_default()
    }
}

/// Text copied into a payload: redacted by the host's redactor and the generic secret patterns,
/// then clamped to [MAX_TEXT_CHARS].
pub fn bounded_text(text: &str, redact: &dyn Fn(&str) -> String) -> String {
    let redacted = goat2_secret_redaction::redact_text(&redact(text));
    let mut out: String = redacted.chars().take(MAX_TEXT_CHARS).collect();
    if redacted.chars().count() > MAX_TEXT_CHARS {
        out.push('…');
    }
    out
}

fn card_context(card: &ThreadCard) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    map.insert(
        "threadKind".into(),
        serde_json::to_value(&card.kind).unwrap_or(Value::Null),
    );
    if let Some(bot) = &card.bot_id {
        map.insert("botId".into(), Value::String(bot.as_str().to_owned()));
    }
    if let Some(parent) = &card.parent {
        map.insert(
            "parentThreadId".into(),
            Value::String(parent.thread_id.as_str().to_owned()),
        );
    }
    map
}

/// `run.completed` / `run.failed` for a finished run; other outcomes send nothing.
pub fn run_finished_event(
    thread_id: &ThreadId,
    card: &ThreadCard,
    done: &RunFinished,
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> Option<OutboundEvent> {
    let kind = match done.outcome {
        RunOutcome::Completed => OutboundEventKind::RunCompleted,
        RunOutcome::Failed => OutboundEventKind::RunFailed,
        _ => return None,
    };
    let mut data = card_context(card);
    data.insert("threadId".into(), thread_id.as_str().into());
    data.insert("runId".into(), done.run_id.as_str().into());
    data.insert(
        "outcome".into(),
        serde_json::to_value(&done.outcome).unwrap_or(Value::Null),
    );
    data.insert("title".into(), bounded_text(&card.title, redact).into());
    if kind == OutboundEventKind::RunFailed
        && let Some(reason) = &done.reason
    {
        data.insert("reason".into(), bounded_text(reason, redact).into());
    }
    Some(OutboundEvent::new(
        kind,
        &[thread_id.as_str(), done.run_id.as_str()],
        occurred_at_ms,
        Value::Object(data),
    ))
}

/// `approval.requested` for an opened approval request; other request kinds send nothing.
pub fn approval_requested_event(
    thread_id: &ThreadId,
    card: &ThreadCard,
    opened: &RequestOpened,
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> Option<OutboundEvent> {
    if opened.kind != RequestKind::Approval {
        return None;
    }
    let mut data = card_context(card);
    data.insert("threadId".into(), thread_id.as_str().into());
    data.insert("requestId".into(), opened.request_id.as_str().into());
    if let Some(run) = &opened.run_id {
        data.insert("runId".into(), run.as_str().into());
    }
    data.insert(
        "summary".into(),
        bounded_text(&opened.summary, redact).into(),
    );
    Some(OutboundEvent::new(
        OutboundEventKind::ApprovalRequested,
        &[thread_id.as_str(), opened.request_id.as_str()],
        occurred_at_ms,
        Value::Object(data),
    ))
}

/// The outbound events in a batch of published log lines of one thread.
pub fn events_for_log_lines(
    thread_id: &ThreadId,
    card: &ThreadCard,
    lines: &[LogLine],
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> Vec<OutboundEvent> {
    let mut events = Vec::new();
    for line in lines {
        events.extend(match &line.event {
            LogEvent::RunFinished(done) => {
                run_finished_event(thread_id, card, done, occurred_at_ms, redact)
            }
            LogEvent::RequestOpened(opened) => {
                approval_requested_event(thread_id, card, opened, occurred_at_ms, redact)
            }
            _ => None,
        });
        events.extend(thread_events_for_line(
            thread_id,
            card,
            line,
            occurred_at_ms,
            redact,
        ));
    }
    events
}

/// The facts of one routine firing that reached its thread.
#[derive(Debug, Clone, Copy)]
pub struct RoutineFiring<'a> {
    pub task_id: &'a str,
    pub task_name: &'a str,
    pub firing_id: &'a str,
    pub thread_id: &'a str,
    pub run_id: Option<&'a str>,
    pub dispatch_status: &'a str,
    /// What fired it: `schedule`, `manual` or `webhook`.
    pub trigger: &'a str,
}

/// `routine.fired` for a dispatched routine firing.
pub fn routine_fired_event(
    firing: RoutineFiring<'_>,
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> OutboundEvent {
    let mut data = serde_json::Map::new();
    data.insert("routineId".into(), firing.task_id.into());
    data.insert(
        "routineName".into(),
        bounded_text(firing.task_name, redact).into(),
    );
    data.insert("firingId".into(), firing.firing_id.into());
    data.insert("threadId".into(), firing.thread_id.into());
    if let Some(run) = firing.run_id {
        data.insert("runId".into(), run.into());
    }
    data.insert("dispatchStatus".into(), firing.dispatch_status.into());
    data.insert("trigger".into(), firing.trigger.into());
    OutboundEvent::new(
        OutboundEventKind::RoutineFired,
        &[firing.task_id, firing.firing_id],
        occurred_at_ms,
        Value::Object(data),
    )
}

/// Whether a board post is an alert: an emergency, a blocked report or a post typed urgent.
pub fn is_board_alert(event: &BoardEvent) -> bool {
    event.kind == BoardEventKind::Emergency || event.kind == BoardEventKind::Blocked || event.urgent
}

/// `board.alert` for an escalating board post; other posts send nothing.
pub fn board_alert_event(
    event: &BoardEvent,
    occurred_at_ms: u64,
    redact: &dyn Fn(&str) -> String,
) -> Option<OutboundEvent> {
    if !is_board_alert(event) {
        return None;
    }
    let author = match &event.author {
        BoardPrincipal::Person => json!({"kind": "person"}),
        BoardPrincipal::Member { member_id } => {
            json!({"kind": "member", "memberId": member_id.as_str()})
        }
        BoardPrincipal::System => json!({"kind": "system"}),
    };
    let data = json!({
        "boardId": event.board_id.as_str(),
        "eventId": event.event_id.as_str(),
        "seq": event.seq,
        "kind": event.kind,
        "urgent": event.urgent,
        "author": author,
        "text": bounded_text(&event.text, redact),
    });
    Some(OutboundEvent::new(
        OutboundEventKind::BoardAlert,
        &[event.board_id.as_str(), event.event_id.as_str()],
        occurred_at_ms,
        data,
    ))
}

/// The host's outbound event bus: publishers hand events over without blocking, the dispatcher
/// persists and delivers them. While no subscription is enabled [Self::is_active] is false, so
/// publishers skip building payloads. A full queue drops the newest event and counts it.
#[derive(Clone)]
pub struct OutboundEventBus {
    tx: mpsc::Sender<OutboundEvent>,
    /// [OutboundEventKind::bit]s of the kinds an enabled subscription lists.
    subscribed: Arc<AtomicU16>,
    dropped: Arc<AtomicU64>,
}

impl std::fmt::Debug for OutboundEventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutboundEventBus")
            .field("active", &self.is_active())
            .field("dropped", &self.dropped_count())
            .finish()
    }
}

impl OutboundEventBus {
    /// A bus and the receiving end the dispatcher drains.
    pub fn channel(capacity: usize) -> (Self, mpsc::Receiver<OutboundEvent>) {
        let (tx, rx) = mpsc::channel(capacity.max(1));
        (
            Self {
                tx,
                subscribed: Arc::new(AtomicU16::new(0)),
                dropped: Arc::new(AtomicU64::new(0)),
            },
            rx,
        )
    }

    /// Whether any enabled subscription exists.
    pub fn is_active(&self) -> bool {
        self.subscribed.load(Ordering::Acquire) != 0
    }

    /// Whether an enabled subscription lists `kind` (kinds are off unless subscribed).
    pub fn wants(&self, kind: OutboundEventKind) -> bool {
        self.subscribed.load(Ordering::Acquire) & kind.bit() != 0
    }

    /// Every kind on (true) or off (false).
    pub(crate) fn set_active(&self, active: bool) {
        self.set_subscribed(if active { u16::MAX } else { 0 });
    }

    pub(crate) fn set_subscribed(&self, mask: u16) {
        self.subscribed.store(mask, Ordering::Release);
    }

    /// Hands an event to the dispatcher; false when no enabled subscription lists its kind, or
    /// the bus is full or closed.
    pub fn publish(&self, event: OutboundEvent) -> bool {
        if !self.wants(event.kind) {
            return false;
        }
        match self.tx.try_send(event) {
            Ok(()) => true,
            Err(_) => {
                let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
                if dropped.is_power_of_two() {
                    tracing::warn!(
                        dropped,
                        "outbound webhook bus full or closed; event dropped"
                    );
                }
                false
            }
        }
    }

    /// Events dropped because the queue was full or closed.
    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// The signature header value for `body` sent at `timestamp_secs`:
/// `v1=<hex HMAC-SHA256(secret, "{timestamp}.{body}")>`. A GOAT inbound webhook with the
/// Standard scheme (timestamp header `x-goat-timestamp`, prefix `v1=`, hex) verifies it.
pub fn sign_payload(secret: &WebhookSecret, timestamp_secs: u64, body: &[u8]) -> String {
    compute_webhook_signature(
        secret,
        Some(&timestamp_secs.to_string()),
        body,
        WebhookSignatureEncoding::Hex,
        Some(SIGNATURE_PREFIX),
    )
}

/// Receiver-side check of [sign_payload] in constant time, refusing timestamps further than
/// `tolerance_secs` from `now_secs`.
pub fn verify_signature(
    secret: &WebhookSecret,
    timestamp_secs: u64,
    body: &[u8],
    header: &str,
    now_secs: u64,
    tolerance_secs: u64,
) -> bool {
    if timestamp_secs.abs_diff(now_secs) > tolerance_secs {
        return false;
    }
    let expected = sign_payload(secret, timestamp_secs, body);
    let (a, b) = (expected.as_bytes(), header.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Delay before retry number `retry` (1-based): [BACKOFF_BASE_MS] doubled per retry, capped at
/// [BACKOFF_CAP_MS], plus jitter of at most [BACKOFF_JITTER_PERCENT] percent. `jitter_unit` is
/// clamped to `[0, 1]`.
pub fn retry_delay_ms(retry: u32, jitter_unit: f64) -> u64 {
    let exponent = retry.saturating_sub(1).min(20);
    let base = BACKOFF_BASE_MS
        .saturating_mul(1u64 << exponent)
        .min(BACKOFF_CAP_MS);
    let unit = if jitter_unit.is_finite() {
        jitter_unit.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let max_jitter = base / 100 * BACKOFF_JITTER_PERCENT;
    base + (max_jitter as f64 * unit) as u64
}

/// Whether an HTTP status is worth retrying: timeouts, throttling and server errors.
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429) || (500..=599).contains(&status)
}
