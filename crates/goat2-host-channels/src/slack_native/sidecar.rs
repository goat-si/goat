//! One Slack Socket Mode connection's state (`SlackSocketSidecar` of
//! `apps/engine-helper/src/slack/socketBridge.ts`): the monotonic lease fence with its TTL
//! watchdog, the status the host reads, revocation and shutdown, the bounded envelope/event dedup
//! of the ACK gate (`SlackAckHandoffGate` of `handoff.ts`), and the lease-fenced Web API context.
//! The socket itself (connect, ACK, reconnect) is in [super::socket].

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Number, Value, json};
use tokio::sync::{Notify, watch};

use super::error::SlackError;
use super::rate_limit::RateLimiter;
use super::redact::redact_slack_tokens;
use super::routing::RoutingConfig;
use super::token::SecretToken;
use super::web_api::{ApiCtx, SlackHttp};

/// How long an inbound message waits for the host's commit before it is left un-ACKed. Slack
/// redelivers an envelope it has not seen ACKed within 3 s, so this is also the longest wait a
/// connection accepts: a longer configured handoff timeout is cut to it.
pub const DEFAULT_ACK_TIMEOUT: Duration = Duration::from_millis(2_500);
const DEFAULT_MAX_ENVELOPE_DEDUP: usize = 1_000;

/// Where a connection's events and inbound messages go (the transport implements it).
#[async_trait]
pub trait SidecarHooks: Send + Sync {
    /// A status, lease, revocation, agent or error event for the host.
    fn emit(&self, event: Value);
    /// Hands one inbound message to the host; `Ok` once the host committed it.
    async fn hand_off(&self, envelope: Value) -> Result<(), String>;
}

/// Socket Mode reconnect backoff (`SlackReconnectPolicy`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReconnectPolicy {
    pub initial_ms: u64,
    pub max_ms: u64,
    pub multiplier: f64,
    pub jitter_ratio: f64,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_ms: 1_000,
            max_ms: 30_000,
            multiplier: 2.0,
            jitter_ratio: 0.2,
        }
    }
}

impl ReconnectPolicy {
    /// `computeBackoffDelayMs`.
    pub fn delay_ms(&self, attempt: u32) -> u64 {
        let exponent = attempt.saturating_sub(1).min(64) as i32;
        let base =
            (self.initial_ms as f64 * self.multiplier.powi(exponent)).min(self.max_ms as f64);
        if self.jitter_ratio <= 0.0 {
            return base.round().max(0.0) as u64;
        }
        let factor = rand::random::<f64>() * 2.0 - 1.0;
        (base + base * self.jitter_ratio * factor).round().max(0.0) as u64
    }
}

/// What `slack/start` configures for one connection.
pub struct SidecarOptions {
    pub connection_id: String,
    pub app_token: Arc<SecretToken>,
    pub bot_token: Arc<SecretToken>,
    pub routing: RoutingConfig,
    pub tracked: HashSet<String>,
    pub lease_seq: u64,
    pub lease_expires_at_ms: Option<u64>,
    pub emit_agent_events: bool,
    pub ack_timeout: Duration,
    pub reconnect: ReconnectPolicy,
}

/// `SlackSidecarState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    LeaseLost,
    Stopped,
    Error,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::LeaseLost => "lease_lost",
            Self::Stopped => "stopped",
            Self::Error => "error",
        }
    }
}

/// An insertion-ordered set that forgets its oldest entries past a bound.
#[derive(Debug, Default)]
pub(super) struct BoundedSet {
    order: VecDeque<String>,
    items: HashSet<String>,
}

impl BoundedSet {
    /// Records `id`; true when it was already there.
    pub(super) fn record(&mut self, id: &str, max: usize) -> bool {
        if self.items.contains(id) {
            return true;
        }
        self.items.insert(id.to_owned());
        self.order.push_back(id.to_owned());
        while self.order.len() > max {
            if let Some(oldest) = self.order.pop_front() {
                self.items.remove(&oldest);
            }
        }
        false
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.items.contains(id)
    }
}

/// The socket a connection is reading now (an ACK goes out only on the socket that is current).
pub(super) struct ActiveSocket {
    pub(super) generation: u64,
}

pub(super) struct State {
    pub(super) lease_seq: u64,
    pub(super) expires_at_ms: Option<u64>,
    pub(super) phase: Phase,
    pub(super) reconnect_attempt: u32,
    pub(super) approximate_connection_time: Option<Number>,
    pub(super) last_error: Option<String>,
    pub(super) last_connected_at: Option<String>,
    pub(super) disconnected_reason: Option<String>,
    pub(super) socket: Option<ActiveSocket>,
    pub(super) next_generation: u64,
    pub(super) routing: RoutingConfig,
    pub(super) tracked: HashSet<String>,
    pub(super) seen_envelopes: BoundedSet,
    pub(super) seen_events: BoundedSet,
    pub(super) in_flight: HashSet<String>,
}

/// One Socket Mode connection.
pub struct Sidecar {
    pub(super) connection_id: String,
    pub(super) lease_key: String,
    pub(super) http: Arc<SlackHttp>,
    pub(super) app_token: Arc<SecretToken>,
    pub(super) bot_token: Arc<SecretToken>,
    pub(super) limiter: Arc<RateLimiter>,
    pub(super) hooks: Arc<dyn SidecarHooks>,
    pub(super) emit_agent_events: bool,
    pub(super) ack_timeout: Duration,
    pub(super) reconnect: ReconnectPolicy,
    pub(super) max_dedup: usize,
    pub(super) state: Mutex<State>,
    granted_scopes: Mutex<Option<Vec<String>>>,
    user_cache: super::web_api::UserCache,
    /// `Some(reason)` once the connection stopped or lost its lease: every wait ends.
    pub(super) stopped: watch::Sender<Option<String>>,
    lease_changed: Notify,
}

/// Wall-clock epoch milliseconds (the host's lease times are epoch milliseconds).
pub(super) fn now_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

/// `new Date(now).toISOString()`.
pub(super) fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Sidecar {
    /// Builds the connection and arms its lease watchdog (a lease already past is revoked now).
    pub fn new(
        options: SidecarOptions,
        http: Arc<SlackHttp>,
        hooks: Arc<dyn SidecarHooks>,
    ) -> Arc<Self> {
        let sidecar = Arc::new(Self {
            lease_key: format!("slack.socket/{}", options.connection_id),
            connection_id: options.connection_id,
            http,
            app_token: options.app_token,
            bot_token: options.bot_token,
            limiter: Arc::new(RateLimiter::default()),
            hooks,
            emit_agent_events: options.emit_agent_events,
            ack_timeout: options
                .ack_timeout
                .clamp(Duration::from_millis(1), DEFAULT_ACK_TIMEOUT),
            reconnect: options.reconnect,
            max_dedup: DEFAULT_MAX_ENVELOPE_DEDUP,
            granted_scopes: Mutex::new(None),
            user_cache: Arc::new(Mutex::new(std::collections::HashMap::new())),
            state: Mutex::new(State {
                lease_seq: options.lease_seq,
                expires_at_ms: options.lease_expires_at_ms,
                phase: Phase::Idle,
                reconnect_attempt: 0,
                approximate_connection_time: None,
                last_error: None,
                last_connected_at: None,
                disconnected_reason: None,
                socket: None,
                next_generation: 1,
                routing: options.routing,
                tracked: options.tracked,
                seen_envelopes: BoundedSet::default(),
                seen_events: BoundedSet::default(),
                in_flight: HashSet::new(),
            }),
            stopped: watch::channel(None).0,
            lease_changed: Notify::new(),
        });
        if !sidecar.check_lease_expiry() {
            tokio::spawn(lease_watchdog(Arc::downgrade(&sidecar)));
        }
        sidecar
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }

    pub(super) fn emit(&self, event: Value) {
        self.hooks.emit(event);
    }

    pub(super) fn emit_status(&self) {
        let status = self.status();
        self.emit(json!({ "type": "status", "status": status }));
    }

    pub(super) fn emit_error(&self, code: &str, message: &str, retryable: bool) {
        self.emit(json!({
            "type": "error",
            "connectionId": self.connection_id,
            "code": code,
            "message": redact_slack_tokens(message),
            "retryable": retryable,
        }));
    }

    /// `getStatus`.
    pub fn status(&self) -> Value {
        let state = self.lock();
        let mut status = json!({
            "connectionId": self.connection_id,
            "leaseKey": self.lease_key,
            "leaseSeq": state.lease_seq,
            "state": state.phase.as_str(),
            "reconnectAttempt": state.reconnect_attempt,
        });
        if let Some(time) = &state.approximate_connection_time {
            status["approximateConnectionTime"] = Value::Number(time.clone());
        }
        if let Some(error) = &state.last_error {
            status["lastError"] = json!(error);
        }
        if let Some(at) = &state.last_connected_at {
            status["lastConnectedAt"] = json!(at);
        }
        if let Some(reason) = &state.disconnected_reason {
            status["disconnectedReason"] = json!(reason);
        }
        if let Some(scopes) = &*self
            .granted_scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
        {
            status["grantedScopes"] = json!(scopes);
        }
        status
    }

    pub fn lease_seq(&self) -> u64 {
        self.lock().lease_seq
    }

    pub(super) fn is_lease_active(&self) -> bool {
        !matches!(self.lock().phase, Phase::LeaseLost | Phase::Stopped)
    }

    /// Revokes the lease when its TTL passed; true when it did (`checkLeaseExpiry`).
    pub(super) fn check_lease_expiry(&self) -> bool {
        let expired = {
            let state = self.lock();
            !matches!(state.phase, Phase::LeaseLost | Phase::Stopped)
                && state.expires_at_ms.is_some_and(|at| now_ms() >= at)
        };
        if expired {
            self.revoke_lease("lease_expired");
        }
        expired
    }

    /// Lease active, unexpired and the connection not halted (`canContinueConnecting`).
    pub(super) fn can_continue(&self) -> bool {
        !self.check_lease_expiry() && {
            let phase = self.lock().phase;
            !matches!(phase, Phase::LeaseLost | Phase::Stopped | Phase::Error)
        }
    }

    pub(super) fn stop_reason(&self) -> Option<String> {
        self.stopped.borrow().clone()
    }

    fn halt(&self, reason: &str) {
        self.stopped.send_modify(|current| {
            if current.is_none() {
                *current = Some(reason.to_owned());
            }
        });
    }

    /// `updateLease`: a higher `lease_seq`, or the same one with a later expiry.
    pub fn update_lease(&self, lease_seq: u64, expires_at_ms: Option<u64>) -> bool {
        if self.check_lease_expiry() || !self.is_lease_active() {
            return false;
        }
        let (previous, lease) = {
            let mut state = self.lock();
            if lease_seq < state.lease_seq || expires_at_ms.is_some_and(|at| at <= now_ms()) {
                return false;
            }
            let advance = lease_seq > state.lease_seq;
            let renewal = lease_seq == state.lease_seq
                && expires_at_ms.is_some_and(|at| state.expires_at_ms.is_none_or(|cur| at > cur));
            if !advance && !renewal {
                return false;
            }
            let previous = state.lease_seq;
            state.lease_seq = lease_seq;
            state.expires_at_ms = expires_at_ms;
            (previous, self.fence_json(&state))
        };
        self.lease_changed.notify_one();
        self.emit(json!({ "type": "lease_updated", "previousSeq": previous, "lease": lease }));
        self.emit_status();
        true
    }

    fn fence_json(&self, state: &State) -> Value {
        let mut lease = json!({
            "connectionId": self.connection_id,
            "leaseKey": self.lease_key,
            "leaseSeq": state.lease_seq,
        });
        if let Some(at) = state.expires_at_ms {
            lease["expiresAtMs"] = json!(at);
        }
        lease
    }

    /// `revokeLease`: halts reconnects, ends handoffs and queued calls, closes the socket.
    pub fn revoke_lease(&self, reason: &str) -> bool {
        let safe = redact_slack_tokens(reason);
        let seq = {
            let mut state = self.lock();
            if state.phase == Phase::LeaseLost {
                return false;
            }
            state.phase = Phase::LeaseLost;
            state.disconnected_reason = Some(safe.clone());
            state.lease_seq
        };
        self.halt("lease_lost");
        self.limiter.abort_all(&format!("lease_lost:{safe}"));
        self.emit(json!({
            "type": "lease_lost",
            "connectionId": self.connection_id,
            "leaseKey": self.lease_key,
            "leaseSeq": seq,
            "reason": safe,
        }));
        self.emit_status();
        true
    }

    /// `shutdown`: closes the socket, ends timers, handoffs and queued calls. Idempotent.
    pub fn shutdown(&self, reason: &str) {
        let safe = redact_slack_tokens(reason);
        self.halt(&safe);
        self.limiter.abort_all(&safe);
        let changed = {
            let mut state = self.lock();
            if matches!(state.phase, Phase::LeaseLost | Phase::Stopped) {
                false
            } else {
                state.phase = Phase::Stopped;
                state.disconnected_reason = Some(safe);
                true
            }
        };
        if changed {
            self.emit_status();
        }
    }

    /// Fails unless `lease_seq` is the active, unexpired lease (`assertActiveLease`).
    pub fn assert_active_lease(&self, lease_seq: u64) -> Result<(), SlackError> {
        self.check_lease_expiry();
        let state = self.lock();
        match state.phase {
            Phase::LeaseLost => Err(SlackError::fence(&format!(
                "Slack lease {} lost; refusing outbound call",
                self.lease_key
            ))),
            Phase::Stopped => Err(SlackError::shutdown("Slack sidecar is stopped")),
            _ if lease_seq != state.lease_seq => Err(SlackError::fence(&format!(
                "Stale Slack lease sequence {lease_seq} (active={})",
                state.lease_seq
            ))),
            _ => Ok(()),
        }
    }

    /// `Some(reason)` once stopped or lease-lost: a failed request then reads as a shutdown.
    fn shutdown_probe(&self) -> Option<String> {
        let state = self.lock();
        matches!(state.phase, Phase::LeaseLost | Phase::Stopped).then(|| {
            state
                .disconnected_reason
                .clone()
                .unwrap_or_else(|| "shutdown".into())
        })
    }

    /// Web API calls for the host under `lease_seq` (`callWebApi`): every attempt goes through
    /// the rate limiter and re-checks the fence, so a stale or lost lease never reaches Slack.
    pub fn api_ctx(self: &Arc<Self>, lease_seq: u64) -> ApiCtx {
        let fenced = self.clone();
        let probed = self.clone();
        let mut ctx = ApiCtx::new(self.http.clone(), self.bot_token.clone());
        ctx.user_cache = self.user_cache.clone();
        let observer = Arc::downgrade(self);
        ctx.scope_observer = Some(Arc::new(move |scopes| {
            if let Some(sidecar) = observer.upgrade() {
                let changed = {
                    let mut current = sidecar
                        .granted_scopes
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    if current.as_ref() == Some(&scopes) {
                        false
                    } else {
                        *current = Some(scopes);
                        true
                    }
                };
                if changed {
                    sidecar.emit_status();
                }
            }
        }));
        ctx.limiter = Some(self.limiter.clone());
        ctx.fence = Some(Arc::new(move || fenced.assert_active_lease(lease_seq)));
        ctx.shutdown = Some(Arc::new(move || probed.shutdown_probe()));
        ctx
    }

    /// Adds conversation keys whose thread replies route to the host (`slack/track`).
    pub fn track(&self, keys: Vec<String>) -> usize {
        let mut state = self.lock();
        state.tracked.extend(keys);
        state.tracked.len()
    }

    pub(super) fn set_connecting(&self) {
        let changed = {
            let mut state = self.lock();
            if state.phase == Phase::Reconnecting {
                false
            } else {
                state.phase = Phase::Connecting;
                true
            }
        };
        if changed {
            self.emit_status();
        }
    }
}

/// Resolves once the connection stopped (a dropped sender also ends the wait: fail closed).
pub(super) async fn until_stopped(rx: &mut watch::Receiver<Option<String>>) {
    let _ = rx.wait_for(Option::is_some).await;
}

/// Revokes the lease when its TTL passes; re-armed whenever the lease changes.
async fn lease_watchdog(sidecar: std::sync::Weak<Sidecar>) {
    loop {
        let Some(this) = sidecar.upgrade() else {
            return;
        };
        let mut stopped = this.stopped.subscribe();
        let deadline = {
            let state = this.lock();
            if matches!(state.phase, Phase::LeaseLost | Phase::Stopped) {
                return;
            }
            state.expires_at_ms
        };
        let wait = deadline.map(|at| Duration::from_millis(at.saturating_sub(now_ms())));
        let changed = this.lease_changed.notified();
        let sleep = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending::<()>().await,
            }
        };
        let expired = tokio::select! {
            () = sleep => true,
            () = changed => false,
            () = until_stopped(&mut stopped) => return,
        };
        if expired && this.check_lease_expiry() {
            return;
        }
    }
}
