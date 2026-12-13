//! H-45 Single-Writer Typing Lease & Monotonic Input Ledger (`Part 8-3 §3.3(4)`).
//!
//! Enforces at most one active writer per terminal pane via server-issued opaque tokens,
//! strictly monotonic `lease_epoch: u64`, renewable bounded TTLs, audited takeovers,
//! strict contiguous `input_seq: u64` deduplication, and the non-retryable
//! [`WriteOutcome::OutcomeUnknown`] safety invariant.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use super::frame::{self, FrameWriteFate};

pub const DEFAULT_LEASE_TTL_MS: u64 = 30_000;
pub const MIN_LEASE_TTL_MS: u64 = 100;
pub const MAX_LEASE_TTL_MS: u64 = 300_000;
pub const MAX_CLIENT_ID_BYTES: usize = 128;
pub const MAX_TAKEOVER_REASON_BYTES: usize = 256;
pub const MAX_LEASE_AUDIT_ENTRIES: usize = 256;
pub const MAX_EPOCH_HISTORY: usize = 64;
pub const MAX_UNKNOWN_RECORDS: usize = 256;
/// Maximum payload bytes for one leased write so it always fits inside a single atomic frame.
pub const MAX_LEASED_INPUT_BYTES: usize = 1 << 20;

pub const REASON_NOT_LEASE_HOLDER: &str = "not_lease_holder";
pub const REASON_SEQ_GAP: &str = "seq_gap";
pub const REASON_INVALID_SEQ: &str = "invalid_seq";
pub const REASON_OUTCOME_UNKNOWN_FENCE: &str = "outcome_unknown_fence";
pub const REASON_INPUT_TOO_LARGE: &str = "input_too_large";

/// Monotonic millisecond clock used for typing-lease TTL expiry.
pub trait LeaseClock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Default monotonic clock backed by `tokio::time::Instant`.
#[derive(Debug)]
pub struct MonotonicLeaseClock {
    origin: tokio::time::Instant,
}

impl Default for MonotonicLeaseClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MonotonicLeaseClock {
    pub fn new() -> Self {
        Self {
            origin: tokio::time::Instant::now(),
        }
    }
}

impl LeaseClock for MonotonicLeaseClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Deterministic manual clock for unit and integration tests.
#[derive(Debug, Default)]
pub struct ManualLeaseClock {
    now: AtomicU64,
}

impl ManualLeaseClock {
    pub fn new(initial_ms: u64) -> Self {
        Self {
            now: AtomicU64::new(initial_ms),
        }
    }

    pub fn advance_ms(&self, delta: u64) -> u64 {
        let prev = self
            .now
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                Some(cur.saturating_add(delta))
            })
            .unwrap_or(u64::MAX);
        prev.saturating_add(delta)
    }

    pub fn set_ms(&self, value: u64) {
        self.now.store(value, Ordering::Release);
    }
}

impl LeaseClock for ManualLeaseClock {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::Acquire)
    }
}

pub fn default_lease_clock() -> Arc<dyn LeaseClock> {
    Arc::new(MonotonicLeaseClock::new())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcquireTypingLease {
    pub client_id: String,
    pub ttl_ms: u64,
    /// The current lease token: required to renew, so a client id alone never proves holding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseLease {
    pub client_id: String,
    pub lease_epoch: u64,
    pub lease_token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoverLease {
    pub client_id: String,
    pub ttl_ms: u64,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
}

/// Returned exclusively to the acquiring/taking-over client; `lease_token` is never broadcast.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingLeaseGrant {
    pub holder_client_id: String,
    pub lease_epoch: u64,
    pub lease_token: String,
    pub ttl_ms: u64,
    pub expires_at_ms: u64,
}

/// Public snapshot safe to broadcast or attach to subscriptions (intentionally omits `lease_token`).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypingLeaseSnapshot {
    pub holder_client_id: Option<String>,
    pub lease_epoch: u64,
    pub ttl_ms: u64,
    pub remaining_ttl_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaseChangeReason {
    Acquired,
    Released,
    Expired,
    TakenOver,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseTakeoverAudit {
    pub previous_holder: Option<String>,
    pub new_holder: String,
    pub previous_epoch: u64,
    pub new_epoch: u64,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseHolderChanged {
    pub holder_client_id: Option<String>,
    pub previous_holder: Option<String>,
    pub lease_epoch: u64,
    pub ttl_ms: u64,
    pub reason: LeaseChangeReason,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub takeover_audit: Option<Box<LeaseTakeoverAudit>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseAcquireResult {
    Granted {
        grant: TypingLeaseGrant,
        event: LeaseHolderChanged,
    },
    Renewed(TypingLeaseGrant),
    HeldByOther {
        holder_client_id: String,
        lease_epoch: u64,
        remaining_ttl_ms: u64,
    },
    InvalidRequest(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseReleaseResult {
    Released(LeaseHolderChanged),
    NotHolder {
        holder_client_id: Option<String>,
        current_epoch: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseTakeoverResult {
    TakenOver {
        grant: TypingLeaseGrant,
        audit: Box<LeaseTakeoverAudit>,
        event: Box<LeaseHolderChanged>,
    },
    InvalidRequest(String),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaneInput {
    pub client_id: String,
    pub lease_epoch: u64,
    pub lease_token: String,
    pub input_seq: u64,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputAck {
    pub epoch: u64,
    pub acked_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputRejected {
    pub reason: String,
    pub holder: Option<String>,
    pub current_epoch: u64,
    pub input_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WriteOutcome {
    Acked {
        ack: InputAck,
        deduplicated: bool,
    },
    Rejected(InputRejected),
    OutcomeUnknown {
        input_seq: u64,
        /// Always `false`: terminal input may have executed and must never be auto-retried.
        retryable: bool,
    },
}

impl WriteOutcome {
    pub fn outcome_unknown(input_seq: u64) -> Self {
        Self::OutcomeUnknown {
            input_seq,
            retryable: false,
        }
    }

    pub fn is_retryable(&self) -> bool {
        match self {
            Self::OutcomeUnknown { .. } => false,
            Self::Acked { .. } | Self::Rejected(_) => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareWrite {
    Proceed,
    Immediate(WriteOutcome),
}

#[derive(Debug, Clone)]
struct ActiveLease {
    client_id: String,
    lease_token: String,
    ttl_ms: u64,
    expires_at_ms: u64,
}

#[derive(Debug, Clone)]
struct EpochLedger {
    epoch: u64,
    last_acked_seq: u64,
    unknown_seq: Option<u64>,
    /// `(client_id, lease_token)` of the epoch's holder: a retry must prove it to read the ledger.
    owner: Option<(String, String)>,
}

impl EpochLedger {
    fn new(epoch: u64) -> Self {
        Self {
            epoch,
            last_acked_seq: 0,
            unknown_seq: None,
            owner: None,
        }
    }

    fn owned(epoch: u64, client_id: &str, lease_token: &str) -> Self {
        Self {
            owner: Some((client_id.to_string(), lease_token.to_string())),
            ..Self::new(epoch)
        }
    }

    fn is_owned_by(&self, input: &PaneInput) -> bool {
        self.epoch == input.lease_epoch
            && self.owner.as_ref().is_some_and(|(client_id, token)| {
                *client_id == input.client_id
                    && ct_eq(token.as_bytes(), input.lease_token.as_bytes())
            })
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_control_or_bidi(c: char) -> bool {
    c <= '\u{001F}'
        || c == '\u{007F}'
        || ('\u{0080}'..='\u{009F}').contains(&c)
        || matches!(
            c,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

fn validate_client_id(client_id: &str) -> Result<(), String> {
    if client_id.is_empty() || client_id.trim().is_empty() {
        return Err("client_id must not be empty".into());
    }
    if client_id.len() > MAX_CLIENT_ID_BYTES {
        return Err(format!(
            "client_id exceeds {MAX_CLIENT_ID_BYTES} byte limit"
        ));
    }
    if client_id.chars().any(is_control_or_bidi) {
        return Err("client_id contains disallowed control or bidi characters".into());
    }
    Ok(())
}

fn sanitize_bounded(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for c in raw.chars() {
        if is_control_or_bidi(c) {
            continue;
        }
        let len = c.len_utf8();
        if out.len().saturating_add(len) > max_bytes {
            break;
        }
        out.push(c);
    }
    out
}

fn clamp_ttl_ms(ttl_ms: u64) -> u64 {
    if ttl_ms == 0 {
        DEFAULT_LEASE_TTL_MS
    } else {
        ttl_ms.clamp(MIN_LEASE_TTL_MS, MAX_LEASE_TTL_MS)
    }
}

/// Per-pane single-writer typing lease and monotonic input ledger state.
#[derive(Debug)]
pub struct PaneLeaseState {
    initial_epoch: u64,
    lease_epoch: u64,
    active: Option<ActiveLease>,
    current_ledger: EpochLedger,
    epoch_history: VecDeque<EpochLedger>,
    /// Every epoch from here up is retained (archived, current, or known to have had no input);
    /// the fate of inputs below it is no longer known.
    history_floor_epoch: u64,
    /// Dedicated bounded ring of `(lease_epoch, input_seq)` entries whose outcome is unknown so
    /// normal lease churn never evicts an `OutcomeUnknown` record.
    unknown_records: VecDeque<(u64, u64)>,
    unknown_overflow_below_epoch: Option<u64>,
    /// Currently dispatched write awaiting writer-side [`FrameWriteFate`] completion so a cancelled
    /// caller retrying before `spawn_writer` finishes cannot double-execute the same `(epoch, seq)`.
    in_flight: Option<(u64, u64)>,
    audits: VecDeque<LeaseTakeoverAudit>,
}

impl PaneLeaseState {
    pub fn new(initial_epoch: u64) -> Self {
        Self {
            initial_epoch,
            lease_epoch: initial_epoch,
            active: None,
            current_ledger: EpochLedger::new(initial_epoch),
            epoch_history: VecDeque::new(),
            history_floor_epoch: initial_epoch,
            unknown_records: VecDeque::new(),
            unknown_overflow_below_epoch: None,
            in_flight: None,
            audits: VecDeque::new(),
        }
    }

    fn next_epoch(&mut self) -> u64 {
        self.lease_epoch = self.lease_epoch.saturating_add(1);
        self.lease_epoch
    }

    fn archive_current_ledger(&mut self) {
        let in_flight_here = self
            .in_flight
            .is_some_and(|(epoch, _)| epoch == self.current_ledger.epoch);
        if self.current_ledger.last_acked_seq > 0
            || self.current_ledger.unknown_seq.is_some()
            || in_flight_here
        {
            if self.epoch_history.len() >= MAX_EPOCH_HISTORY
                && let Some(evicted) = self.epoch_history.pop_front()
            {
                self.history_floor_epoch = self
                    .history_floor_epoch
                    .max(evicted.epoch.saturating_add(1));
            }
            self.epoch_history.push_back(self.current_ledger.clone());
        }
    }

    fn record_unknown(&mut self, epoch: u64, input_seq: u64) {
        if self.current_ledger.epoch == epoch && self.current_ledger.unknown_seq.is_none() {
            self.current_ledger.unknown_seq = Some(input_seq);
        } else if let Some(entry) = self.epoch_history.iter_mut().find(|e| e.epoch == epoch)
            && entry.unknown_seq.is_none()
        {
            entry.unknown_seq = Some(input_seq);
        }
        if !self.unknown_records.contains(&(epoch, input_seq)) {
            if self.unknown_records.len() >= MAX_UNKNOWN_RECORDS
                && let Some((evicted_epoch, _)) = self.unknown_records.pop_front()
            {
                let floor = evicted_epoch.saturating_add(1);
                self.unknown_overflow_below_epoch = Some(
                    self.unknown_overflow_below_epoch
                        .map_or(floor, |prev| prev.max(floor)),
                );
            }
            self.unknown_records.push_back((epoch, input_seq));
        }
    }

    fn is_recorded_unknown(&self, epoch: u64, input_seq: u64) -> bool {
        if self.unknown_records.contains(&(epoch, input_seq)) {
            return true;
        }
        if let Some(limit) = self.unknown_overflow_below_epoch
            && epoch >= self.initial_epoch
            && epoch < limit
        {
            return true;
        }
        false
    }

    /// Expires the current holder if `now_ms >= expires_at_ms`, returning a `LeaseHolderChanged`
    /// notification when an active holder transitioned to expired.
    pub fn expire_if_needed(&mut self, now_ms: u64) -> Option<LeaseHolderChanged> {
        let expired = self
            .active
            .as_ref()
            .is_some_and(|lease| now_ms >= lease.expires_at_ms);
        if !expired {
            return None;
        }
        let prev = self.active.take();
        Some(LeaseHolderChanged {
            holder_client_id: None,
            previous_holder: prev.map(|p| p.client_id),
            lease_epoch: self.lease_epoch,
            ttl_ms: 0,
            reason: LeaseChangeReason::Expired,
            takeover_audit: None,
        })
    }

    pub fn snapshot(&mut self, now_ms: u64) -> TypingLeaseSnapshot {
        let _ = self.expire_if_needed(now_ms);
        match &self.active {
            Some(lease) => TypingLeaseSnapshot {
                holder_client_id: Some(lease.client_id.clone()),
                lease_epoch: self.lease_epoch,
                ttl_ms: lease.ttl_ms,
                remaining_ttl_ms: lease.expires_at_ms.saturating_sub(now_ms),
            },
            None => TypingLeaseSnapshot {
                holder_client_id: None,
                lease_epoch: self.lease_epoch,
                ttl_ms: 0,
                remaining_ttl_ms: 0,
            },
        }
    }

    pub fn active_holder(&mut self, now_ms: u64) -> Option<String> {
        let _ = self.expire_if_needed(now_ms);
        self.active.as_ref().map(|a| a.client_id.clone())
    }

    pub fn acquire(&mut self, req: AcquireTypingLease, now_ms: u64) -> LeaseAcquireResult {
        if let Err(msg) = validate_client_id(&req.client_id) {
            return LeaseAcquireResult::InvalidRequest(msg);
        }
        let ttl_ms = clamp_ttl_ms(req.ttl_ms);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let expired_prev = self
            .expire_if_needed(now_ms)
            .and_then(|ev| ev.previous_holder);

        if let Some(active) = self.active.as_mut() {
            // Renewing needs the token: the holder's client id is public, the token never is.
            let proves_holder = active.client_id == req.client_id
                && req
                    .lease_token
                    .as_deref()
                    .is_some_and(|token| ct_eq(active.lease_token.as_bytes(), token.as_bytes()));
            if proves_holder {
                active.ttl_ms = ttl_ms;
                active.expires_at_ms = expires_at_ms;
                return LeaseAcquireResult::Renewed(TypingLeaseGrant {
                    holder_client_id: active.client_id.clone(),
                    lease_epoch: self.lease_epoch,
                    lease_token: active.lease_token.clone(),
                    ttl_ms,
                    expires_at_ms,
                });
            }
            return LeaseAcquireResult::HeldByOther {
                holder_client_id: active.client_id.clone(),
                lease_epoch: self.lease_epoch,
                remaining_ttl_ms: active.expires_at_ms.saturating_sub(now_ms),
            };
        }

        self.archive_current_ledger();
        let new_epoch = self.next_epoch();
        let token = uuid::Uuid::new_v4().to_string();
        self.current_ledger = EpochLedger::owned(new_epoch, &req.client_id, &token);
        self.active = Some(ActiveLease {
            client_id: req.client_id.clone(),
            lease_token: token.clone(),
            ttl_ms,
            expires_at_ms,
        });
        let grant = TypingLeaseGrant {
            holder_client_id: req.client_id.clone(),
            lease_epoch: new_epoch,
            lease_token: token,
            ttl_ms,
            expires_at_ms,
        };
        let event = LeaseHolderChanged {
            holder_client_id: Some(req.client_id),
            previous_holder: expired_prev,
            lease_epoch: new_epoch,
            ttl_ms,
            reason: LeaseChangeReason::Acquired,
            takeover_audit: None,
        };
        LeaseAcquireResult::Granted { grant, event }
    }

    pub fn release(&mut self, req: ReleaseLease, now_ms: u64) -> LeaseReleaseResult {
        let _ = self.expire_if_needed(now_ms);
        let matches_active = self.active.as_ref().is_some_and(|active| {
            active.client_id == req.client_id
                && self.lease_epoch == req.lease_epoch
                && ct_eq(active.lease_token.as_bytes(), req.lease_token.as_bytes())
        });
        if !matches_active {
            return LeaseReleaseResult::NotHolder {
                holder_client_id: self.active.as_ref().map(|a| a.client_id.clone()),
                current_epoch: self.lease_epoch,
            };
        }
        let prev = self.active.take();
        LeaseReleaseResult::Released(LeaseHolderChanged {
            holder_client_id: None,
            previous_holder: prev.map(|p| p.client_id),
            lease_epoch: self.lease_epoch,
            ttl_ms: 0,
            reason: LeaseChangeReason::Released,
            takeover_audit: None,
        })
    }

    pub fn takeover(&mut self, req: TakeoverLease, now_ms: u64) -> LeaseTakeoverResult {
        if let Err(msg) = validate_client_id(&req.client_id) {
            return LeaseTakeoverResult::InvalidRequest(msg);
        }
        let reason = sanitize_bounded(&req.reason, MAX_TAKEOVER_REASON_BYTES);
        if reason.trim().is_empty() {
            return LeaseTakeoverResult::InvalidRequest(
                "takeover reason must be non-empty after sanitization".into(),
            );
        }
        let actor = req
            .actor
            .as_deref()
            .map(|a| sanitize_bounded(a, MAX_CLIENT_ID_BYTES))
            .filter(|a| !a.trim().is_empty());

        let ttl_ms = clamp_ttl_ms(req.ttl_ms);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let _ = self.expire_if_needed(now_ms);
        let previous_holder = self.active.take().map(|a| a.client_id);
        let previous_epoch = self.lease_epoch;

        self.archive_current_ledger();
        let new_epoch = self.next_epoch();
        let token = uuid::Uuid::new_v4().to_string();
        self.current_ledger = EpochLedger::owned(new_epoch, &req.client_id, &token);
        self.active = Some(ActiveLease {
            client_id: req.client_id.clone(),
            lease_token: token.clone(),
            ttl_ms,
            expires_at_ms,
        });

        let audit = LeaseTakeoverAudit {
            previous_holder: previous_holder.clone(),
            new_holder: req.client_id.clone(),
            previous_epoch,
            new_epoch,
            reason: reason.clone(),
            actor: actor.clone(),
            timestamp_ms: now_ms,
        };
        if self.audits.len() >= MAX_LEASE_AUDIT_ENTRIES {
            self.audits.pop_front();
        }
        self.audits.push_back(audit.clone());
        tracing::info!(
            previous_holder = previous_holder.as_deref().unwrap_or("none"),
            new_holder = %req.client_id,
            previous_epoch,
            new_epoch,
            actor = actor.as_deref().unwrap_or("unspecified"),
            reason = %reason,
            "terminal typing lease taken over"
        );

        let grant = TypingLeaseGrant {
            holder_client_id: req.client_id.clone(),
            lease_epoch: new_epoch,
            lease_token: token,
            ttl_ms,
            expires_at_ms,
        };
        let event = LeaseHolderChanged {
            holder_client_id: Some(req.client_id),
            previous_holder,
            lease_epoch: new_epoch,
            ttl_ms,
            reason: LeaseChangeReason::TakenOver,
            takeover_audit: Some(Box::new(audit.clone())),
        };
        LeaseTakeoverResult::TakenOver {
            grant,
            audit: Box::new(audit),
            event: Box::new(event),
        }
    }

    pub fn is_holder_valid(
        &mut self,
        client_id: &str,
        lease_epoch: u64,
        lease_token: &str,
        now_ms: u64,
    ) -> bool {
        let _ = self.expire_if_needed(now_ms);
        self.active.as_ref().is_some_and(|active| {
            active.client_id == client_id
                && self.lease_epoch == lease_epoch
                && ct_eq(active.lease_token.as_bytes(), lease_token.as_bytes())
        })
    }

    /// Evaluates a leased write in strict A-Gate check order:
    /// 1. Ledger unknown check (including prior epochs) -> `OutcomeUnknown { retryable: false }`
    /// 2. A retry under the caller's own epoch (proven by its token, current or superseded) is
    ///    answered from that epoch's ledger: in flight -> `OutcomeUnknown`, written -> dedup ack
    /// 3. Lease holder + epoch + token check -> `InputRejected { reason: "not_lease_holder", holder }`,
    ///    or `OutcomeUnknown` for an epoch older than the retained history
    /// 4. Unknown fence on current epoch -> `OutcomeUnknown` (same seq) or `InputRejected { reason: "outcome_unknown_fence" }` (later seqs)
    /// 5. Sequence validation (`seq == 0`), idempotent duplicate (`seq <= last_acked_seq`), strict contiguity (`seq_gap`), single-frame size limit.
    pub fn prepare_write(&mut self, input: &PaneInput, now_ms: u64) -> PrepareWrite {
        if self.is_recorded_unknown(input.lease_epoch, input.input_seq) {
            return PrepareWrite::Immediate(WriteOutcome::outcome_unknown(input.input_seq));
        }

        let own_ledger = std::iter::once(&self.current_ledger)
            .chain(self.epoch_history.iter())
            .find(|ledger| ledger.is_owned_by(input));
        if let Some(ledger) = own_ledger {
            if self.in_flight == Some((input.lease_epoch, input.input_seq)) {
                return PrepareWrite::Immediate(WriteOutcome::outcome_unknown(input.input_seq));
            }
            if input.input_seq != 0 && input.input_seq <= ledger.last_acked_seq {
                return PrepareWrite::Immediate(WriteOutcome::Acked {
                    ack: InputAck {
                        epoch: input.lease_epoch,
                        acked_seq: ledger.last_acked_seq,
                    },
                    deduplicated: true,
                });
            }
        }

        let _ = self.expire_if_needed(now_ms);
        let holder_ok = self.active.as_ref().is_some_and(|active| {
            active.client_id == input.client_id
                && self.lease_epoch == input.lease_epoch
                && ct_eq(active.lease_token.as_bytes(), input.lease_token.as_bytes())
        });
        if !holder_ok {
            if (self.initial_epoch..self.history_floor_epoch).contains(&input.lease_epoch) {
                // The epoch's ledger is gone: this input may have been written, so fail closed.
                return PrepareWrite::Immediate(WriteOutcome::outcome_unknown(input.input_seq));
            }
            return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                reason: REASON_NOT_LEASE_HOLDER.into(),
                holder: self.active.as_ref().map(|a| a.client_id.clone()),
                current_epoch: self.lease_epoch,
                input_seq: input.input_seq,
            }));
        }

        let holder_name = self.active.as_ref().map(|a| a.client_id.clone());

        if let Some((flight_epoch, flight_seq)) = self.in_flight {
            if flight_epoch == input.lease_epoch && flight_seq == input.input_seq {
                return PrepareWrite::Immediate(WriteOutcome::outcome_unknown(input.input_seq));
            }
            return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                reason: REASON_OUTCOME_UNKNOWN_FENCE.into(),
                holder: holder_name,
                current_epoch: self.lease_epoch,
                input_seq: input.input_seq,
            }));
        }

        if let Some(unknown_seq) = self.current_ledger.unknown_seq {
            if input.input_seq == unknown_seq {
                return PrepareWrite::Immediate(WriteOutcome::outcome_unknown(input.input_seq));
            }
            if input.input_seq > unknown_seq {
                return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                    reason: REASON_OUTCOME_UNKNOWN_FENCE.into(),
                    holder: holder_name,
                    current_epoch: self.lease_epoch,
                    input_seq: input.input_seq,
                }));
            }
        }

        if input.input_seq == 0 {
            return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                reason: REASON_INVALID_SEQ.into(),
                holder: holder_name,
                current_epoch: self.lease_epoch,
                input_seq: input.input_seq,
            }));
        }

        if input.input_seq <= self.current_ledger.last_acked_seq {
            return PrepareWrite::Immediate(WriteOutcome::Acked {
                ack: InputAck {
                    epoch: input.lease_epoch,
                    acked_seq: self.current_ledger.last_acked_seq,
                },
                deduplicated: true,
            });
        }

        if input.input_seq > self.current_ledger.last_acked_seq.saturating_add(1) {
            return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                reason: REASON_SEQ_GAP.into(),
                holder: holder_name,
                current_epoch: self.lease_epoch,
                input_seq: input.input_seq,
            }));
        }

        if input.bytes.len() > MAX_LEASED_INPUT_BYTES {
            return PrepareWrite::Immediate(WriteOutcome::Rejected(InputRejected {
                reason: REASON_INPUT_TOO_LARGE.into(),
                holder: holder_name,
                current_epoch: self.lease_epoch,
                input_seq: input.input_seq,
            }));
        }

        self.in_flight = Some((input.lease_epoch, input.input_seq));
        PrepareWrite::Proceed
    }

    /// Commits the writer-side [`FrameWriteFate`] into the monotonic ledger. Invoked inside the
    /// writer's [`frame::WriteFateGuard`] callback so fate is recorded even if the caller future
    /// was cancelled mid-flight.
    pub fn complete_write(
        &mut self,
        epoch: u64,
        input_seq: u64,
        fate: FrameWriteFate,
        now_ms: u64,
    ) -> WriteOutcome {
        if self.in_flight == Some((epoch, input_seq)) {
            self.in_flight = None;
        }
        match fate {
            FrameWriteFate::Written => {
                if self.current_ledger.epoch == epoch {
                    self.current_ledger.last_acked_seq =
                        self.current_ledger.last_acked_seq.max(input_seq);
                } else if let Some(entry) = self.epoch_history.iter_mut().find(|e| e.epoch == epoch)
                {
                    entry.last_acked_seq = entry.last_acked_seq.max(input_seq);
                }
                WriteOutcome::Acked {
                    ack: InputAck {
                        epoch,
                        acked_seq: input_seq,
                    },
                    deduplicated: false,
                }
            }
            FrameWriteFate::OutcomeUnknown => {
                self.record_unknown(epoch, input_seq);
                WriteOutcome::outcome_unknown(input_seq)
            }
            FrameWriteFate::NotWrittenRejected => WriteOutcome::Rejected(InputRejected {
                reason: REASON_NOT_LEASE_HOLDER.into(),
                holder: self.active_holder(now_ms),
                current_epoch: self.lease_epoch,
                input_seq,
            }),
            FrameWriteFate::NotWrittenClosed => WriteOutcome::Rejected(InputRejected {
                reason: "transport_closed".into(),
                holder: self.active_holder(now_ms),
                current_epoch: self.lease_epoch,
                input_seq,
            }),
            FrameWriteFate::NotWrittenBrainDeadline => WriteOutcome::Rejected(InputRejected {
                reason: "brain_deadline".into(),
                holder: self.active_holder(now_ms),
                current_epoch: self.lease_epoch,
                input_seq,
            }),
        }
    }

    pub fn takeover_audits(&self) -> Vec<LeaseTakeoverAudit> {
        self.audits.iter().cloned().collect()
    }
}

/// Client-side framed transport sender that enforces the non-retryable `OutcomeUnknown` invariant
/// when a transport disconnects after sending `PaneInput` and before receiving `InputAck`.
pub struct PaneInputTransportClient<R, W> {
    read: R,
    write: W,
    unknown_set: HashSet<(u64, u64)>,
    unknown_order: VecDeque<(u64, u64)>,
    /// Epochs below this lost a record to the bounded ring: all their inputs stay unknown.
    unknown_below_epoch: u64,
}

impl<R, W> PaneInputTransportClient<R, W>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    pub fn new(read: R, write: W) -> Self {
        Self {
            read,
            write,
            unknown_set: HashSet::new(),
            unknown_order: VecDeque::new(),
            unknown_below_epoch: 0,
        }
    }

    fn mark_unknown(&mut self, lease_epoch: u64, input_seq: u64) {
        let key = (lease_epoch, input_seq);
        if self.unknown_set.insert(key) {
            if self.unknown_order.len() >= MAX_UNKNOWN_RECORDS
                && let Some(old) = self.unknown_order.pop_front()
            {
                self.unknown_set.remove(&old);
                self.unknown_below_epoch = self.unknown_below_epoch.max(old.0.saturating_add(1));
            }
            self.unknown_order.push_back(key);
        }
    }

    pub fn is_unknown(&self, lease_epoch: u64, input_seq: u64) -> bool {
        lease_epoch < self.unknown_below_epoch
            || self.unknown_set.contains(&(lease_epoch, input_seq))
    }

    /// Sends one `PaneInput` frame and waits for `InputAck` or `InputRejected`.
    /// Never auto-retries: if the transport disconnects after dispatch begins and before an
    /// `InputAck` is received, records and returns `WriteOutcome::OutcomeUnknown { input_seq, retryable: false }`.
    pub async fn send_pane_input(&mut self, input: &PaneInput) -> WriteOutcome {
        if self.is_unknown(input.lease_epoch, input.input_seq) {
            return WriteOutcome::outcome_unknown(input.input_seq);
        }
        let Ok(payload) = serde_json::to_vec(input) else {
            return WriteOutcome::Rejected(InputRejected {
                reason: "encode_failed".into(),
                holder: None,
                current_epoch: input.lease_epoch,
                input_seq: input.input_seq,
            });
        };
        if payload.len() > frame::MAX_PAYLOAD {
            return WriteOutcome::Rejected(InputRejected {
                reason: REASON_INPUT_TOO_LARGE.into(),
                holder: None,
                current_epoch: input.lease_epoch,
                input_seq: input.input_seq,
            });
        }
        let encoded = frame::encode(1, frame::PANE_INPUT, &payload);
        if self.write.write_all(&encoded).await.is_err() || self.write.flush().await.is_err() {
            self.mark_unknown(input.lease_epoch, input.input_seq);
            return WriteOutcome::outcome_unknown(input.input_seq);
        }

        match frame::read_frame(&mut self.read).await {
            Ok(Some(reply)) if reply.kind == frame::INPUT_ACK => {
                match serde_json::from_slice::<InputAck>(&reply.payload) {
                    Ok(ack)
                        if ack.epoch == input.lease_epoch && ack.acked_seq >= input.input_seq =>
                    {
                        WriteOutcome::Acked {
                            ack,
                            deduplicated: false,
                        }
                    }
                    _ => {
                        self.mark_unknown(input.lease_epoch, input.input_seq);
                        WriteOutcome::outcome_unknown(input.input_seq)
                    }
                }
            }
            Ok(Some(reply)) if reply.kind == frame::INPUT_REJECTED => {
                match serde_json::from_slice::<InputRejected>(&reply.payload) {
                    Ok(rej) => WriteOutcome::Rejected(rej),
                    Err(_) => {
                        self.mark_unknown(input.lease_epoch, input.input_seq);
                        WriteOutcome::outcome_unknown(input.input_seq)
                    }
                }
            }
            // Transport disconnected (EOF), errored, or returned an unexpected frame after
            // PaneInput was already sent and before InputAck arrived -> non-retryable OutcomeUnknown.
            Ok(None) | Ok(Some(_)) | Err(_) => {
                self.mark_unknown(input.lease_epoch, input.input_seq);
                WriteOutcome::outcome_unknown(input.input_seq)
            }
        }
    }
}
