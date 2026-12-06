//! Authenticated inbound webhook ingress gateway.
//!
//! Enforces strict fail-closed verification ordering on every inbound delivery so unauthenticated
//! callers can neither probe endpoint hold state, exhaust an endpoint's authenticated rate limit,
//! nor DoS validly signed deliveries from a shared IP pool:
//! 1. Endpoint lookup
//! 2. Maximum payload byte limit and `delivery_id` bounds (independent of `held`)
//! 3. Signature header presence, prefix, and encoding validation (HTTP 401; 429 on unauth IP flood)
//! 4. Replay-window timestamp validation for timestamped schemes (`Standard`, `Slack`; skipped for `GitHub`)
//! 5. Constant-time HMAC-SHA256 verification (BEFORE `held` and BEFORE authenticated rate limiting;
//!    unauthenticated failures update the per-source-IP failure window without ever blocking valid
//!    signed deliveries from the same IP)
//! 6. Post-HMAC hold rejection (`RejectedHold`, without poisoning replay cache or rate budget)
//! 7. Post-HMAC bounded replay deduplication cache (persisted to `0o600` SQLite when configured;
//!    72-hour minimum retention for timestamp-less `GitHub` webhooks)
//! 8. Post-HMAC per-endpoint authenticated sliding 60-second rate limit

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use goat2_contracts::{
    WebhookIngressConfig, WebhookIngressDecision, WebhookIngressVerdict, WebhookSignatureEncoding,
};
use goat2_secret_redaction::redact_text;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::share_links::ClockFn;
use super::store::{GatewayStore, PendingWebhook};
use crate::secrets::approval_values::ApprovalValues;

type HmacSha256 = Hmac<Sha256>;

/// Minimum permitted replay window in seconds.
pub const MIN_REPLAY_WINDOW_SECS: u32 = 10;
/// Maximum permitted replay window in seconds (1 hour).
pub const MAX_REPLAY_WINDOW_SECS: u32 = 3600;
/// Maximum permitted configured payload byte cap (10 MiB).
pub const MAX_PAYLOAD_BYTES_CAP: u32 = 10_485_760;
/// Maximum permitted configured rate limit per minute.
pub const MAX_RATE_LIMIT_PER_MINUTE: u32 = 10_000;
/// Maximum permitted future timestamp skew in seconds.
pub const MAX_FUTURE_SKEW_SECS: i64 = 60;
/// Persisted replay-key retention window for timestamp-less GitHub webhooks (72 hours).
pub const GITHUB_REPLAY_RETENTION_SECS: u64 = 72 * 3600;
/// Maximum replay cache entries retained per registered webhook endpoint.
pub const MAX_REPLAY_ENTRIES: usize = 8192;
/// Maximum byte length for an inbound webhook `delivery_id` (printable ASCII only).
pub const MAX_DELIVERY_ID_LEN: usize = 128;
/// Default per-source-IP unauthenticated failure cap per 60-second window.
pub const DEFAULT_UNAUTH_IP_RATE_LIMIT_PER_MINUTE: u32 = 120;
/// Maximum distinct unauthenticated source IPs tracked simultaneously.
const MAX_TRACKED_UNAUTH_IPS: usize = 4096;

const RATE_LIMIT_WINDOW_MS: u64 = 60_000;
const HMAC_SHA256_TAG_LEN: usize = 32;

fn system_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Redacted wrapper around a raw webhook HMAC signing secret.
#[derive(Clone)]
pub struct WebhookSecret(Vec<u8>);

impl Drop for WebhookSecret {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            // Volatile writes keep the wipe observable to the compiler.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}

impl WebhookSecret {
    /// Construct a signing secret, rejecting empty byte slices fail-closed.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self, WebhookGatewayError> {
        let secret = Self(bytes.into());
        if secret.0.is_empty() {
            return Err(WebhookGatewayError::EmptySecret);
        }
        Ok(secret)
    }

    /// Borrow the raw signing secret bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Debug for WebhookSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebhookSecret(<redacted>)")
    }
}

/// Value-free error returned by webhook ingress gateway registration, lookup, and persistence calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebhookGatewayError {
    #[error("webhook signing secret must not be empty")]
    EmptySecret,
    #[error("invalid webhook endpoint configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("unknown webhook endpoint")]
    UnknownEndpoint,
    #[error("failed to persist webhook gateway state ({0})")]
    Storage(&'static str),
}

/// Authentication scheme used to verify inbound webhook signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WebhookAuthScheme {
    /// Configurable standard scheme: HMAC-SHA256 over `"{timestamp}.{raw_body}"` (when
    /// `timestamp_in_signed_payload` is `true`) or `{raw_body}` (when `false`), enforcing a
    /// strict Unix-seconds timestamp header within the configured replay window.
    #[default]
    Standard,
    /// GitHub webhook scheme: `X-Hub-Signature-256: sha256=<hex>` HMAC-SHA256 over raw body.
    /// Does not require a timestamp header; uses `X-GitHub-Delivery` for replay deduplication
    /// when `InboundWebhookRequest::delivery_id` is omitted, and retains persisted replay keys for
    /// at least [`GITHUB_REPLAY_RETENTION_SECS`] (72 hours) because GitHub deliveries carry no
    /// signed timestamp.
    GitHub,
    /// Slack webhook scheme: `X-Slack-Signature: v0=<hex>` and `X-Slack-Request-Timestamp`
    /// (strict Unix seconds within replay window), HMAC-SHA256 over `"v0:{timestamp}:{raw_body}"`.
    Slack,
}

impl WebhookAuthScheme {
    const fn domain_byte(self) -> u8 {
        match self {
            Self::Standard => 0,
            Self::GitHub => 1,
            Self::Slack => 2,
        }
    }
}

/// Registered webhook endpoint pairing wire-safe metadata with its redacted signing secret.
#[derive(Debug, Clone)]
pub struct WebhookEndpoint {
    pub config: WebhookIngressConfig,
    pub secret: WebhookSecret,
    /// When `true` (default for `Standard`, always `true` for `Slack`), HMAC binds the replay
    /// timestamp cryptographically. When `false` under `Standard`, HMAC signs `{raw_body}`
    /// directly while still enforcing the replay-window timestamp header check. Ignored for
    /// `GitHub` (which always signs `{raw_body}` without a timestamp header).
    pub timestamp_in_signed_payload: bool,
    /// Signature verification scheme (`Standard`, `GitHub`, or `Slack`).
    pub scheme: WebhookAuthScheme,
}

impl WebhookEndpoint {
    /// Create a webhook endpoint using the configurable `Standard` timestamp-bound HMAC scheme.
    pub fn new(config: WebhookIngressConfig, secret: WebhookSecret) -> Self {
        Self {
            config,
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Standard,
        }
    }

    /// Create a GitHub webhook endpoint (`X-Hub-Signature-256: sha256=<hex>` over raw body).
    pub fn github(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "X-Hub-Signature-256".to_owned(),
                timestamp_header: "X-GitHub-Delivery".to_owned(),
                signature_prefix: Some("sha256=".to_owned()),
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::GitHub,
        }
    }

    /// Create a Slack webhook endpoint (`X-Slack-Signature: v0=<hex>` + `X-Slack-Request-Timestamp`,
    /// HMAC-SHA256 over `"v0:{ts}:{raw_body}"`).
    pub fn slack(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "X-Slack-Signature".to_owned(),
                timestamp_header: "X-Slack-Request-Timestamp".to_owned(),
                signature_prefix: Some("v0=".to_owned()),
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
            },
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Slack,
        }
    }

    /// Configure the verification scheme for this endpoint.
    pub fn with_scheme(mut self, scheme: WebhookAuthScheme) -> Self {
        self.scheme = scheme;
        match scheme {
            WebhookAuthScheme::GitHub => self.timestamp_in_signed_payload = false,
            WebhookAuthScheme::Slack => self.timestamp_in_signed_payload = true,
            WebhookAuthScheme::Standard => {}
        }
        self
    }

    /// Configure whether the timestamp header value is prepended (`"{timestamp}.{body}"`) to the
    /// HMAC input (applies to `WebhookAuthScheme::Standard`).
    pub fn with_timestamp_in_signed_payload(mut self, enabled: bool) -> Self {
        self.timestamp_in_signed_payload = enabled;
        self
    }
}

/// Inbound HTTP webhook delivery to be verified by [WebhookIngressGateway].
///
/// `Debug` is redacted so raw header values (signatures, tokens) and request bodies are never logged.
#[derive(Clone)]
pub struct InboundWebhookRequest {
    pub webhook_id: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub delivery_id: Option<String>,
    /// Optional caller source IP used exclusively to rate-limit repeated unauthenticated failures
    /// (never consumes the endpoint's authenticated `rate_limit_per_minute` budget and never
    /// blocks validly signed deliveries from a shared IP pool).
    pub source_ip: Option<String>,
}

impl InboundWebhookRequest {
    /// Construct an inbound webhook request with no delivery ID or source IP attached yet.
    pub fn new(
        webhook_id: impl Into<String>,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> Self {
        Self {
            webhook_id: webhook_id.into(),
            headers,
            body,
            delivery_id: None,
            source_ip: None,
        }
    }

    /// Attach an optional delivery identifier.
    pub fn with_delivery_id(mut self, delivery_id: Option<String>) -> Self {
        self.delivery_id = delivery_id;
        self
    }

    /// Attach a caller source IP for tracking repeated unauthenticated failures.
    pub fn with_source_ip(mut self, source_ip: impl Into<String>) -> Self {
        self.source_ip = Some(source_ip.into());
        self
    }
}

impl fmt::Debug for InboundWebhookRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header_names: Vec<&str> = self.headers.keys().map(String::as_str).collect();
        f.debug_struct("InboundWebhookRequest")
            .field("webhook_id", &self.webhook_id)
            .field("header_names", &header_names)
            .field("body_len", &self.body.len())
            .field("has_delivery_id", &self.delivery_id.is_some())
            .field("has_source_ip", &self.source_ip.is_some())
            .finish()
    }
}

struct EndpointState {
    endpoint: WebhookEndpoint,
    rate_window: VecDeque<u64>,
    replay_cache: HashMap<String, u64>,
    replay_order: BTreeSet<(u64, String)>,
    max_replay_entries: usize,
}

impl EndpointState {
    fn new(endpoint: WebhookEndpoint) -> Self {
        Self {
            endpoint,
            rate_window: VecDeque::new(),
            replay_cache: HashMap::new(),
            replay_order: BTreeSet::new(),
            max_replay_entries: MAX_REPLAY_ENTRIES,
        }
    }

    fn prune_replay_cache(&mut self, now_ms: u64) {
        while let Some((expires_at_ms, _)) = self.replay_order.first() {
            if *expires_at_ms > now_ms {
                break;
            }
            let Some((expired_at, key)) = self.replay_order.pop_first() else {
                break;
            };
            if self.replay_cache.get(&key).copied() == Some(expired_at) {
                self.replay_cache.remove(&key);
            }
        }
    }

    fn earliest_live_replay_expiry_ms(&self) -> Option<u64> {
        self.replay_order.first().map(|(exp, _)| *exp)
    }

    fn has_replay_capacity(&self, needed: usize) -> bool {
        self.replay_cache.len().saturating_add(needed) <= self.max_replay_entries
    }

    fn record_replay_key(&mut self, key: String, expires_at_ms: u64) {
        if let Some(previous) = self.replay_cache.insert(key.clone(), expires_at_ms) {
            self.replay_order.remove(&(previous, key.clone()));
        }
        self.replay_order.insert((expires_at_ms, key));
    }
}

struct GatewayState {
    endpoints: HashMap<String, EndpointState>,
    unauth_ip_windows: HashMap<String, VecDeque<u64>>,
    unauth_ip_limit_per_minute: u32,
}

impl Default for GatewayState {
    fn default() -> Self {
        Self {
            endpoints: HashMap::new(),
            unauth_ip_windows: HashMap::new(),
            unauth_ip_limit_per_minute: DEFAULT_UNAUTH_IP_RATE_LIMIT_PER_MINUTE,
        }
    }
}

impl GatewayState {
    /// Record an unauthenticated failure for `ip` and return `Some(retry_after_secs)` when `ip`
    /// has exceeded `unauth_ip_limit_per_minute` within the sliding 60-second window.
    fn record_unauth_ip_failure_and_check_limit(&mut self, ip: &str, now_ms: u64) -> Option<u32> {
        let limit = self.unauth_ip_limit_per_minute as usize;
        if limit == 0 {
            return None;
        }
        if !self.unauth_ip_windows.contains_key(ip)
            && self.unauth_ip_windows.len() >= MAX_TRACKED_UNAUTH_IPS
        {
            self.unauth_ip_windows.retain(|_, window| {
                prune_sliding_window(window, now_ms);
                !window.is_empty()
            });
            if self.unauth_ip_windows.len() >= MAX_TRACKED_UNAUTH_IPS
                && let Some(oldest_ip) = self
                    .unauth_ip_windows
                    .iter()
                    .min_by_key(|(_, w)| w.back().copied().unwrap_or(0))
                    .map(|(k, _)| k.clone())
            {
                self.unauth_ip_windows.remove(&oldest_ip);
            }
        }
        let window = self.unauth_ip_windows.entry(ip.to_owned()).or_default();
        prune_sliding_window(window, now_ms);
        if window.len() >= limit {
            let oldest_ms = window.front().copied().unwrap_or(now_ms);
            let remaining_ms = oldest_ms
                .saturating_add(RATE_LIMIT_WINDOW_MS)
                .saturating_sub(now_ms);
            return Some(remaining_ms.div_ceil(1000).clamp(1, u64::from(u32::MAX)) as u32);
        }
        window.push_back(now_ms);
        None
    }
}

/// Thread-safe inbound webhook verification gateway.
pub struct WebhookIngressGateway {
    state: Mutex<GatewayState>,
    endpoint_locks: [Mutex<()>; 64],
    clock: ClockFn,
    hmac_evaluations: AtomicU64,
    approval_values: Arc<ApprovalValues>,
    store: Option<Arc<GatewayStore>>,
}

impl fmt::Debug for WebhookIngressGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookIngressGateway")
            .field("hmac_evaluations", &self.hmac_evaluations())
            .field("has_store", &self.store.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for WebhookIngressGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl WebhookIngressGateway {
    /// Create a webhook ingress gateway using the system wall clock.
    pub fn new() -> Self {
        Self::with_clock(Arc::new(system_clock_ms))
    }

    /// Create a webhook ingress gateway with a custom deterministic clock.
    pub fn with_clock(clock: ClockFn) -> Self {
        Self {
            state: Mutex::new(GatewayState::default()),
            endpoint_locks: std::array::from_fn(|_| Mutex::new(())),
            clock,
            hmac_evaluations: AtomicU64::new(0),
            approval_values: Arc::new(ApprovalValues::default()),
            store: None,
        }
    }

    /// Open a SQLite-backed webhook ingress gateway using the system wall clock.
    pub fn open_sqlite(path: impl AsRef<Path>) -> Result<Self, WebhookGatewayError> {
        Self::open_sqlite_with_clock(path, Arc::new(system_clock_ms))
    }

    /// Open a SQLite-backed webhook ingress gateway with a custom deterministic clock.
    pub fn open_sqlite_with_clock(
        path: impl AsRef<Path>,
        clock: ClockFn,
    ) -> Result<Self, WebhookGatewayError> {
        let store = Arc::new(
            GatewayStore::open(path).map_err(|err| WebhookGatewayError::Storage(err.kind()))?,
        );
        Self::with_store(clock, store)
    }

    /// Create a webhook ingress gateway backed by an existing shared [GatewayStore], reloading
    /// persisted endpoints and live replay nonces immediately.
    pub fn with_store(
        clock: ClockFn,
        store: Arc<GatewayStore>,
    ) -> Result<Self, WebhookGatewayError> {
        let now_ms = clock();
        let endpoints = store
            .load_webhook_endpoints()
            .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        let nonces = store
            .load_live_replay_nonces(now_ms)
            .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;

        let mut state = GatewayState::default();
        for endpoint in endpoints {
            validate_endpoint(&endpoint)?;
            let id = endpoint.config.webhook_id.clone();
            state.endpoints.insert(id, EndpointState::new(endpoint));
        }
        for (webhook_id, key, expires_at_ms) in nonces {
            if let Some(entry) = state.endpoints.get_mut(&webhook_id)
                && expires_at_ms > now_ms
            {
                entry.record_replay_key(key, expires_at_ms);
            }
        }

        Ok(Self {
            state: Mutex::new(state),
            endpoint_locks: std::array::from_fn(|_| Mutex::new(())),
            clock,
            hmac_evaluations: AtomicU64::new(0),
            approval_values: Arc::new(ApprovalValues::default()),
            store: Some(store),
        })
    }

    /// Configure the per-source-IP unauthenticated failure cap per 60-second window.
    pub fn with_unauth_ip_rate_limit(self, limit_per_minute: u32) -> Self {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.unauth_ip_limit_per_minute = limit_per_minute;
        drop(state);
        self
    }

    /// Attach a shared dynamic [ApprovalValues] registry so runtime secret canaries are scrubbed
    /// from any gateway decisions or rendered gateway diagnostics.
    pub fn with_approval_values(mut self, approval_values: Arc<ApprovalValues>) -> Self {
        self.approval_values = approval_values;
        self
    }

    /// Map a verification verdict to the canonical HTTP response status code.
    pub const fn http_status_for_verdict(verdict: WebhookIngressVerdict) -> u16 {
        match verdict {
            WebhookIngressVerdict::Accepted => 200,
            WebhookIngressVerdict::RejectedMissingSignature
            | WebhookIngressVerdict::RejectedInvalidSignature => 401,
            WebhookIngressVerdict::RejectedTimestampOutOfWindow => 400,
            WebhookIngressVerdict::RejectedReplay => 409,
            WebhookIngressVerdict::RejectedPayloadTooLarge => 413,
            WebhookIngressVerdict::RejectedRateLimited => 429,
            WebhookIngressVerdict::RejectedHold => 503,
        }
    }

    /// Redact free-form gateway text against live `ApprovalValues`, static redaction rules, and
    /// any registered UTF-8 webhook signing secrets.
    ///
    /// Releases `self.state` before acquiring `self.approval_values.publication()` so the two
    /// locks are never held simultaneously.
    pub fn redact_text(&self, input: &str) -> String {
        let secrets: Vec<String> = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state
                .endpoints
                .values()
                .filter_map(|entry| {
                    std::str::from_utf8(entry.endpoint.secret.as_bytes())
                        .ok()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        };
        let _publication = self.approval_values.publication();
        let mut out = self.approval_values.redact(input);
        for secret_str in &secrets {
            if out.contains(secret_str.as_str()) {
                out = out.replace(secret_str.as_str(), "[REDACTED]");
            }
        }
        let static_redacted = redact_text(&out);
        self.approval_values.redact(&static_redacted)
    }

    /// Total number of deliveries that reached constant-time HMAC verification.
    pub fn hmac_evaluations(&self) -> u64 {
        self.hmac_evaluations.load(Ordering::Relaxed)
    }

    /// Register or update an inbound webhook endpoint after validating all configuration bounds.
    ///
    /// Re-registering an existing `webhook_id` updates its configuration and secret while
    /// preserving its active rate-limit window and replay cache so recent deliveries cannot be
    /// replayed across updates.
    pub fn register_endpoint(&self, endpoint: WebhookEndpoint) -> Result<(), WebhookGatewayError> {
        validate_endpoint(&endpoint)?;
        let webhook_id = endpoint.config.webhook_id.clone();
        let _endpoint_guard = self.endpoint_guard(&webhook_id);
        if let Some(store) = &self.store {
            store
                .upsert_webhook_endpoint(&endpoint)
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = state.endpoints.get_mut(&webhook_id) {
            existing.endpoint = endpoint;
        } else {
            state
                .endpoints
                .insert(webhook_id, EndpointState::new(endpoint));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_max_replay_entries_for_test(&self, webhook_id: &str, max_entries: usize) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(entry) = state.endpoints.get_mut(webhook_id) {
            entry.max_replay_entries = max_entries;
        }
    }

    /// Toggle the post-HMAC hold flag on a registered webhook endpoint.
    pub fn set_held(
        &self,
        webhook_id: &str,
        held: bool,
    ) -> Result<WebhookIngressConfig, WebhookGatewayError> {
        let _endpoint_guard = self.endpoint_guard(webhook_id);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.endpoints.contains_key(webhook_id) {
            return Err(WebhookGatewayError::UnknownEndpoint);
        }
        drop(state);
        if let Some(store) = &self.store {
            store
                .update_webhook_held(webhook_id, held)
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = state
            .endpoints
            .get_mut(webhook_id)
            .expect("endpoint presence checked above");
        entry.endpoint.config.held = held;
        Ok(entry.endpoint.config.clone())
    }

    /// Remove a registered webhook endpoint. Persists deletion to SQLite first when configured so
    /// in-memory state never diverges on storage failure. Returns `Ok(true)` if one existed.
    pub fn remove_endpoint(&self, webhook_id: &str) -> Result<bool, WebhookGatewayError> {
        let _endpoint_guard = self.endpoint_guard(webhook_id);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.endpoints.contains_key(webhook_id) {
            return Ok(false);
        }
        drop(state);
        if let Some(store) = &self.store {
            store
                .delete_webhook_endpoint(webhook_id)
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        }
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        Ok(state.endpoints.remove(webhook_id).is_some())
    }

    fn endpoint_guard(&self, webhook_id: &str) -> std::sync::MutexGuard<'_, ()> {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        webhook_id.hash(&mut hash);
        self.endpoint_locks[hash.finish() as usize % self.endpoint_locks.len()]
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    /// Fetch wire-safe metadata for a registered webhook endpoint (never exposes secrets).
    pub fn get_config(&self, webhook_id: &str) -> Option<WebhookIngressConfig> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .endpoints
            .get(webhook_id)
            .map(|entry| entry.endpoint.config.clone())
    }

    /// Fetch the configured authentication scheme for a registered webhook endpoint.
    pub fn get_scheme(&self, webhook_id: &str) -> Option<WebhookAuthScheme> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .endpoints
            .get(webhook_id)
            .map(|entry| entry.endpoint.scheme)
    }

    fn scrub_delivery_id(&self, delivery_id: Option<String>) -> Option<String> {
        let id = delivery_id?;
        let _publication = self.approval_values.publication();
        let dynamic = self.approval_values.redact(&id);
        let static_redacted = redact_text(&dynamic);
        Some(self.approval_values.redact(&static_redacted))
    }

    /// Verify one inbound webhook delivery following the strict fail-closed pipeline:
    /// HMAC verification always precedes `held` and per-endpoint authenticated rate limiting,
    /// and per-source-IP unauthenticated failure tracking never blocks validly signed deliveries.
    pub fn verify_delivery(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        let _endpoint_guard = self.endpoint_guard(&req.webhook_id);
        let mut decision = self.verify_delivery_locked(req)?;
        // Scrub echoed `delivery_id` AFTER releasing `self.state` so `self.state` and
        // `self.approval_values` locks are never held simultaneously.
        decision.delivery_id = self.scrub_delivery_id(decision.delivery_id);
        Ok(decision)
    }

    fn verify_delivery_locked(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        let now_ms = (self.clock)();
        let source_ip = req
            .source_ip
            .as_deref()
            .map(str::trim)
            .filter(|ip| !ip.is_empty());

        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // 1. Endpoint lookup.
        if !state.endpoints.contains_key(&req.webhook_id) {
            return Err(WebhookGatewayError::UnknownEndpoint);
        }

        let scheme = state.endpoints[&req.webhook_id].endpoint.scheme;

        // Resolve delivery_id (for GitHub, fall back to X-GitHub-Delivery when delivery_id is None).
        let parsed_delivery_id = resolve_delivery_id(req, scheme);
        let delivery_id_for_echo = match &parsed_delivery_id {
            DeliveryIdParse::Valid(id) => id.clone(),
            DeliveryIdParse::Invalid => None,
        };

        // 2. Hard payload & delivery_id bounds (before HMAC, independent of `held`).
        let max_payload_bytes = state.endpoints[&req.webhook_id]
            .endpoint
            .config
            .max_payload_bytes as usize;
        if req.body.len() > max_payload_bytes {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedPayloadTooLarge,
                &req.webhook_id,
                delivery_id_for_echo,
                now_ms,
                None,
                "webhook payload exceeds configured size limit",
            ));
        }
        let delivery_id_raw = match parsed_delivery_id {
            DeliveryIdParse::Valid(id) => id,
            DeliveryIdParse::Invalid => {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedPayloadTooLarge,
                    &req.webhook_id,
                    None,
                    now_ms,
                    None,
                    "webhook delivery_id exceeds maximum length or contains disallowed characters",
                ));
            }
        };

        // 3. Signature header presence, prefix, and 32-byte encoding validation (BEFORE `held`,
        //    BEFORE authenticated rate limit, BEFORE timestamp checks, and BEFORE consulting
        //    `unauth_ip_windows` so validly signed traffic from a shared IP pool is never DoSed).
        let (sig_header, sig_prefix, sig_encoding, ts_header, replay_window_secs, ts_in_signed) = {
            let ep = &state.endpoints[&req.webhook_id].endpoint;
            (
                ep.config.signature_header.clone(),
                ep.config.signature_prefix.clone(),
                ep.config.encoding,
                ep.config.timestamp_header.clone(),
                ep.config.replay_window_secs,
                ep.timestamp_in_signed_payload,
            )
        };

        let sig_raw = match lookup_header_ci(&req.headers, &sig_header) {
            HeaderLookup::Missing => {
                return Ok(unauth_rejection(
                    &mut state,
                    source_ip,
                    &req.webhook_id,
                    delivery_id_raw,
                    now_ms,
                    WebhookIngressVerdict::RejectedMissingSignature,
                    "webhook signature header is missing",
                ));
            }
            HeaderLookup::Duplicate => {
                return Ok(unauth_rejection(
                    &mut state,
                    source_ip,
                    &req.webhook_id,
                    delivery_id_raw,
                    now_ms,
                    WebhookIngressVerdict::RejectedInvalidSignature,
                    "webhook signature header is ambiguous",
                ));
            }
            HeaderLookup::Single("") => {
                return Ok(unauth_rejection(
                    &mut state,
                    source_ip,
                    &req.webhook_id,
                    delivery_id_raw,
                    now_ms,
                    WebhookIngressVerdict::RejectedMissingSignature,
                    "webhook signature header is empty",
                ));
            }
            HeaderLookup::Single(value) => value,
        };

        let encoded_sig = match sig_prefix.as_deref() {
            Some(prefix) => match sig_raw.strip_prefix(prefix) {
                Some(rest) => rest,
                None => {
                    return Ok(unauth_rejection(
                        &mut state,
                        source_ip,
                        &req.webhook_id,
                        delivery_id_raw,
                        now_ms,
                        WebhookIngressVerdict::RejectedInvalidSignature,
                        "webhook signature prefix mismatch",
                    ));
                }
            },
            None => sig_raw,
        };

        let Some(decoded_sig) = decode_signature_32(encoded_sig, sig_encoding) else {
            return Ok(unauth_rejection(
                &mut state,
                source_ip,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                WebhookIngressVerdict::RejectedInvalidSignature,
                "webhook signature encoding or length is invalid",
            ));
        };

        // 4. Replay-window timestamp validation for timestamped schemes (`Standard`, `Slack`).
        //    GitHub does not carry a timestamp header and skips this check.
        //    Runs BEFORE `held` and BEFORE authenticated rate limit so responses never leak `held`.
        let timestamp_raw: Option<&str> = match scheme {
            WebhookAuthScheme::GitHub => None,
            WebhookAuthScheme::Standard | WebhookAuthScheme::Slack => {
                let raw = match lookup_header_ci(&req.headers, &ts_header) {
                    HeaderLookup::Single(value) => value,
                    HeaderLookup::Missing | HeaderLookup::Duplicate => {
                        return Ok(unauth_rejection(
                            &mut state,
                            source_ip,
                            &req.webhook_id,
                            delivery_id_raw,
                            now_ms,
                            WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                            "webhook timestamp header missing or ambiguous",
                        ));
                    }
                };
                let Some(ts_secs) = parse_strict_unix_seconds(raw) else {
                    return Ok(unauth_rejection(
                        &mut state,
                        source_ip,
                        &req.webhook_id,
                        delivery_id_raw,
                        now_ms,
                        WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                        "webhook timestamp header is malformed",
                    ));
                };
                let now_secs = (now_ms / 1000) as i64;
                let replay_window = i64::from(replay_window_secs);
                if ts_secs < now_secs.saturating_sub(replay_window)
                    || ts_secs > now_secs.saturating_add(MAX_FUTURE_SKEW_SECS)
                {
                    return Ok(unauth_rejection(
                        &mut state,
                        source_ip,
                        &req.webhook_id,
                        delivery_id_raw,
                        now_ms,
                        WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                        "webhook timestamp is outside the accepted replay window",
                    ));
                }
                Some(raw)
            }
        };

        // 5. Constant-time HMAC-SHA256 verification (BEFORE `held`, BEFORE endpoint rate limit,
        //    and BEFORE consulting `unauth_ip_windows`).
        self.hmac_evaluations.fetch_add(1, Ordering::Relaxed);
        let hmac_ok = {
            let secret = &state.endpoints[&req.webhook_id].endpoint.secret;
            verify_hmac(
                scheme,
                ts_in_signed,
                secret,
                timestamp_raw,
                &req.body,
                &decoded_sig,
            )
        };
        if !hmac_ok {
            return Ok(unauth_rejection(
                &mut state,
                source_ip,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                WebhookIngressVerdict::RejectedInvalidSignature,
                "webhook signature verification failed",
            ));
        }

        // === Authenticated caller proven below this line ===
        let entry = state
            .endpoints
            .get_mut(&req.webhook_id)
            .expect("endpoint presence checked above");

        // 6. Post-HMAC Hold Rejection (never leaks hold state to unauthenticated callers, and
        //    never consumes authenticated rate budget or poisons the replay cache).
        if entry.endpoint.config.held {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedHold,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook endpoint is currently held",
            ));
        }

        // 7. Post-HMAC replay deduplication cache (ONLY after HMAC succeeds and endpoint is active).
        //    Always key replay on the cryptographically signed material (plus `delivery_id` as an
        //    additional key when present) so changing or stripping an unsigned `delivery_id` or
        //    unsigned timestamp header can never bypass replay protection or poison future IDs.
        entry.prune_replay_cache(now_ms);
        let signed_ts = match scheme {
            WebhookAuthScheme::Slack => timestamp_raw,
            WebhookAuthScheme::Standard if ts_in_signed => timestamp_raw,
            WebhookAuthScheme::Standard | WebhookAuthScheme::GitHub => None,
        };
        let signed_key = signed_replay_key(scheme, signed_ts, &decoded_sig, &req.body);
        if entry.replay_cache.contains_key(&signed_key) {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
            ));
        }
        let delivery_key = delivery_id_raw.as_deref().map(|id| format!("id:{id}"));
        if let Some(key) = &delivery_key
            && entry.replay_cache.contains_key(key)
        {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
            ));
        }

        // 8. Post-HMAC per-endpoint authenticated sliding 60-second rate limit.
        prune_sliding_window(&mut entry.rate_window, now_ms);
        if entry.rate_window.len() >= entry.endpoint.config.rate_limit_per_minute as usize {
            let oldest_ms = entry.rate_window.front().copied().unwrap_or(now_ms);
            let remaining_ms = oldest_ms
                .saturating_add(RATE_LIMIT_WINDOW_MS)
                .saturating_sub(now_ms);
            let retry_secs = remaining_ms.div_ceil(1000).clamp(1, u64::from(u32::MAX)) as u32;
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedRateLimited,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                Some(retry_secs),
                "webhook rate limit exceeded",
            ));
        }

        // Fail closed rather than silently evicting live unexpired replay entries when full.
        let needed_entries = if delivery_key.is_some() { 2 } else { 1 };
        if !entry.has_replay_capacity(needed_entries) {
            let earliest_exp = entry.earliest_live_replay_expiry_ms().unwrap_or(now_ms);
            let retry_secs = earliest_exp
                .saturating_sub(now_ms)
                .div_ceil(1000)
                .clamp(1, u64::from(u32::MAX)) as u32;
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedRateLimited,
                &req.webhook_id,
                delivery_id_raw,
                now_ms,
                Some(retry_secs),
                "webhook replay cache capacity reached",
            ));
        }

        // Retain replay keys for `replay_window_secs + MAX_FUTURE_SKEW_SECS + 1` so a delivery
        // carrying a future-skewed timestamp can never outlive its replay entry while still
        // passing the timestamp window check. Entries are ordered by expiry, not insertion time.
        // Because `GitHub` webhooks carry no signed timestamp, retain persisted replay keys for
        // at least `GITHUB_REPLAY_RETENTION_SECS` (72 hours).
        let base_retention_secs = u64::from(entry.endpoint.config.replay_window_secs)
            .saturating_add(MAX_FUTURE_SKEW_SECS as u64)
            .saturating_add(1);
        let retention_secs = match scheme {
            WebhookAuthScheme::GitHub => GITHUB_REPLAY_RETENTION_SECS.max(base_retention_secs),
            WebhookAuthScheme::Standard | WebhookAuthScheme::Slack => base_retention_secs,
        };
        let expires_at_ms = now_ms.saturating_add(retention_secs.saturating_mul(1000));

        let mut keys_to_persist = Vec::with_capacity(needed_entries);
        keys_to_persist.push(signed_key.clone());
        if let Some(key) = &delivery_key {
            keys_to_persist.push(key.clone());
        }
        drop(state);
        if let Some(store) = &self.store {
            let mut digest = Sha256::new();
            digest.update((req.webhook_id.len() as u64).to_be_bytes());
            digest.update(req.webhook_id.as_bytes());
            digest.update(signed_key.as_bytes());
            digest.update(expires_at_ms.to_be_bytes());
            let raw_path = match lookup_header_ci(&req.headers, "x-goat-internal-path") {
                HeaderLookup::Single(value) => value.to_owned(),
                HeaderLookup::Missing | HeaderLookup::Duplicate => String::new(),
            };
            let raw_query = match lookup_header_ci(&req.headers, "x-goat-internal-query") {
                HeaderLookup::Single(value) => value,
                HeaderLookup::Missing | HeaderLookup::Duplicate => "",
            };
            let delivery = PendingWebhook {
                delivery_id: format!("whdel-{:x}", digest.finalize()),
                webhook_id: req.webhook_id.clone(),
                body: req.body.clone(),
                headers: scrub_webhook_headers(&req.headers, Some(&sig_header)),
                path: raw_path,
                query: scrub_webhook_query(raw_query),
                received_at_ms: now_ms,
            };
            if !store
                .enqueue_webhook(&delivery, &keys_to_persist, expires_at_ms, now_ms)
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?
            {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedReplay,
                    &req.webhook_id,
                    delivery_id_raw,
                    now_ms,
                    None,
                    "webhook delivery was already accepted within replay window",
                ));
            }
        }

        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = state
            .endpoints
            .get_mut(&req.webhook_id)
            .expect("endpoint serialized");
        entry.rate_window.push_back(now_ms);
        entry.record_replay_key(signed_key, expires_at_ms);
        if let Some(key) = delivery_key {
            entry.record_replay_key(key, expires_at_ms);
        }

        Ok(build_decision(
            WebhookIngressVerdict::Accepted,
            &req.webhook_id,
            delivery_id_raw,
            now_ms,
            None,
            "webhook delivery verified",
        ))
    }
}

fn unauth_rejection(
    state: &mut GatewayState,
    source_ip: Option<&str>,
    webhook_id: &str,
    delivery_id: Option<String>,
    now_ms: u64,
    verdict: WebhookIngressVerdict,
    reason: &'static str,
) -> WebhookIngressDecision {
    if let Some(ip) = source_ip
        && let Some(retry_secs) = state.record_unauth_ip_failure_and_check_limit(ip, now_ms)
    {
        return build_decision(
            WebhookIngressVerdict::RejectedRateLimited,
            webhook_id,
            delivery_id,
            now_ms,
            Some(retry_secs),
            "unauthenticated source rate limit exceeded",
        );
    }
    build_decision(verdict, webhook_id, delivery_id, now_ms, None, reason)
}

/// Pure helper to compute an HMAC-SHA256 webhook signature header value for the `Standard` scheme.
///
/// When `timestamp` is `Some(ts)`, signs `"{ts}.{body}"`; when `None`, signs `{body}` directly.
pub fn compute_webhook_signature(
    secret: &WebhookSecret,
    timestamp: Option<&str>,
    body: &[u8],
    encoding: WebhookSignatureEncoding,
    prefix: Option<&str>,
) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    if let Some(ts) = timestamp {
        mac.update(ts.as_bytes());
        mac.update(b".");
    }
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    let encoded = match encoding {
        WebhookSignatureEncoding::Hex => encode_hex_lower(&tag),
        WebhookSignatureEncoding::Base64 => BASE64_STANDARD.encode(tag),
    };
    match prefix {
        Some(p) => format!("{p}{encoded}"),
        None => encoded,
    }
}

/// Pure helper to compute a GitHub `X-Hub-Signature-256` header value (`sha256=<hex>` over raw body).
pub fn compute_github_signature(secret: &WebhookSecret, body: &[u8]) -> String {
    compute_webhook_signature(
        secret,
        None,
        body,
        WebhookSignatureEncoding::Hex,
        Some("sha256="),
    )
}

/// Pure helper to compute a Slack `X-Slack-Signature` header value (`v0=<hex>` over `"v0:{ts}:{body}"`).
pub fn compute_slack_signature(secret: &WebhookSecret, timestamp: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(b"v0:");
    mac.update(timestamp.as_bytes());
    mac.update(b":");
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    format!("v0={}", encode_hex_lower(&tag))
}

fn verify_hmac(
    scheme: WebhookAuthScheme,
    timestamp_in_signed_payload: bool,
    secret: &WebhookSecret,
    timestamp_raw: Option<&str>,
    body: &[u8],
    decoded_sig: &[u8; HMAC_SHA256_TAG_LEN],
) -> bool {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key size");
    match scheme {
        WebhookAuthScheme::Standard => {
            if timestamp_in_signed_payload {
                if let Some(ts) = timestamp_raw {
                    mac.update(ts.as_bytes());
                    mac.update(b".");
                }
                mac.update(body);
            } else {
                mac.update(body);
            }
        }
        WebhookAuthScheme::GitHub => {
            mac.update(body);
        }
        WebhookAuthScheme::Slack => {
            let Some(ts) = timestamp_raw else {
                return false;
            };
            mac.update(b"v0:");
            mac.update(ts.as_bytes());
            mac.update(b":");
            mac.update(body);
        }
    }
    mac.verify_slice(decoded_sig).is_ok()
}

fn prune_sliding_window(window: &mut VecDeque<u64>, now_ms: u64) {
    while let Some(&oldest_ms) = window.front() {
        if now_ms.saturating_sub(oldest_ms) >= RATE_LIMIT_WINDOW_MS {
            window.pop_front();
        } else {
            break;
        }
    }
}

fn resolve_delivery_id(req: &InboundWebhookRequest, scheme: WebhookAuthScheme) -> DeliveryIdParse {
    if req.delivery_id.is_some() {
        return parse_delivery_id(req.delivery_id.as_deref());
    }
    if scheme == WebhookAuthScheme::GitHub {
        return match lookup_header_ci(&req.headers, "X-GitHub-Delivery") {
            HeaderLookup::Missing => DeliveryIdParse::Valid(None),
            HeaderLookup::Duplicate => DeliveryIdParse::Invalid,
            HeaderLookup::Single(val) => parse_delivery_id(Some(val)),
        };
    }
    DeliveryIdParse::Valid(None)
}

fn validate_endpoint(endpoint: &WebhookEndpoint) -> Result<(), WebhookGatewayError> {
    if endpoint.secret.as_bytes().is_empty() {
        return Err(WebhookGatewayError::EmptySecret);
    }
    let cfg = &endpoint.config;
    if cfg.webhook_id.trim().is_empty() || cfg.webhook_id.trim() != cfg.webhook_id {
        return Err(WebhookGatewayError::InvalidConfig(
            "webhook_id must be a non-empty trimmed identifier",
        ));
    }
    if cfg.signature_header.trim().is_empty() || cfg.signature_header.trim() != cfg.signature_header
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "signature_header must be a non-empty trimmed header name",
        ));
    }
    if cfg.timestamp_header.trim().is_empty() || cfg.timestamp_header.trim() != cfg.timestamp_header
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "timestamp_header must be a non-empty trimmed header name",
        ));
    }
    if let Some(prefix) = &cfg.signature_prefix
        && prefix.is_empty()
    {
        return Err(WebhookGatewayError::InvalidConfig(
            "signature_prefix must not be empty when set",
        ));
    }
    match endpoint.scheme {
        WebhookAuthScheme::Standard => {}
        WebhookAuthScheme::GitHub => {
            if cfg.encoding != WebhookSignatureEncoding::Hex {
                return Err(WebhookGatewayError::InvalidConfig(
                    "GitHub webhook scheme requires hex signature encoding",
                ));
            }
            if cfg.signature_prefix.as_deref() != Some("sha256=") {
                return Err(WebhookGatewayError::InvalidConfig(
                    "GitHub webhook scheme requires signature_prefix 'sha256='",
                ));
            }
        }
        WebhookAuthScheme::Slack => {
            if cfg.encoding != WebhookSignatureEncoding::Hex {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Slack webhook scheme requires hex signature encoding",
                ));
            }
            if cfg.signature_prefix.as_deref() != Some("v0=") {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Slack webhook scheme requires signature_prefix 'v0='",
                ));
            }
        }
    }
    if !(MIN_REPLAY_WINDOW_SECS..=MAX_REPLAY_WINDOW_SECS).contains(&cfg.replay_window_secs) {
        return Err(WebhookGatewayError::InvalidConfig(
            "replay_window_secs must be between 10 and 3600",
        ));
    }
    if !(1..=MAX_PAYLOAD_BYTES_CAP).contains(&cfg.max_payload_bytes) {
        return Err(WebhookGatewayError::InvalidConfig(
            "max_payload_bytes must be between 1 and 10485760",
        ));
    }
    if !(1..=MAX_RATE_LIMIT_PER_MINUTE).contains(&cfg.rate_limit_per_minute) {
        return Err(WebhookGatewayError::InvalidConfig(
            "rate_limit_per_minute must be between 1 and 10000",
        ));
    }
    Ok(())
}

fn build_decision(
    verdict: WebhookIngressVerdict,
    webhook_id: &str,
    delivery_id: Option<String>,
    verified_at_ms: u64,
    retry_after_secs: Option<u32>,
    reason: &'static str,
) -> WebhookIngressDecision {
    WebhookIngressDecision {
        verdict,
        webhook_id: webhook_id.to_owned(),
        delivery_id,
        verified_at_ms,
        retry_after_secs,
        reason: reason.to_owned(),
    }
}

enum HeaderLookup<'a> {
    Missing,
    Single(&'a str),
    Duplicate,
}

fn lookup_header_ci<'a>(headers: &'a BTreeMap<String, String>, name: &str) -> HeaderLookup<'a> {
    let mut found: Option<&'a str> = None;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case(name) {
            if found.is_some() {
                return HeaderLookup::Duplicate;
            }
            found = Some(v.as_str());
        }
    }
    match found {
        Some(v) => HeaderLookup::Single(v),
        None => HeaderLookup::Missing,
    }
}

fn parse_strict_unix_seconds(raw: &str) -> Option<i64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<i64>().ok()
}

fn decode_signature_32(
    encoded: &str,
    encoding: WebhookSignatureEncoding,
) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    match encoding {
        WebhookSignatureEncoding::Hex => decode_hex_32(encoded),
        WebhookSignatureEncoding::Base64 => {
            let decoded = BASE64_STANDARD.decode(encoded).ok()?;
            decoded.try_into().ok()
        }
    }
}

fn decode_hex_32(raw: &str) -> Option<[u8; HMAC_SHA256_TAG_LEN]> {
    let bytes = raw.as_bytes();
    if bytes.len() != HMAC_SHA256_TAG_LEN * 2 {
        return None;
    }
    let mut out = [0u8; HMAC_SHA256_TAG_LEN];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

enum DeliveryIdParse {
    Valid(Option<String>),
    Invalid,
}

fn parse_delivery_id(raw: Option<&str>) -> DeliveryIdParse {
    let Some(value) = raw else {
        return DeliveryIdParse::Valid(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return DeliveryIdParse::Valid(None);
    }
    if trimmed.len() > MAX_DELIVERY_ID_LEN || !trimmed.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return DeliveryIdParse::Invalid;
    }
    DeliveryIdParse::Valid(Some(trimmed.to_owned()))
}

fn signed_replay_key(
    scheme: WebhookAuthScheme,
    signed_timestamp: Option<&str>,
    decoded_sig: &[u8; HMAC_SHA256_TAG_LEN],
    body: &[u8],
) -> String {
    let mut hasher = Sha256::new();
    hasher.update([scheme.domain_byte()]);
    match signed_timestamp {
        Some(ts) => {
            hasher.update([1u8]);
            hasher.update((ts.len() as u64).to_le_bytes());
            hasher.update(ts.as_bytes());
        }
        None => {
            hasher.update([0u8]);
        }
    }
    hasher.update(decoded_sig);
    hasher.update(body);
    let digest = hasher.finalize();
    format!("sha256:{}", encode_hex_lower(&digest))
}

/// Placeholder written for redacted webhook credential headers and query parameters.
pub const REDACTED_WEBHOOK_CREDENTIAL: &str = "[redacted]";

/// Return whether a webhook header or query parameter name may carry a credential or signature.
pub fn is_webhook_credential_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "authorization",
        "cookie",
        "token",
        "secret",
        "signature",
        "key",
        "password",
        "auth",
        "credential",
        "hmac",
        "jwt",
        "assertion",
        "x-goat-relay-",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Normalize webhook headers for durable storage or template rendering, stripping internal
/// `x-goat-internal-*` headers and redacting any credential or configured signature header values.
pub fn scrub_webhook_headers(
    headers: &BTreeMap<String, String>,
    signature_header: Option<&str>,
) -> BTreeMap<String, String> {
    let mut scrubbed = BTreeMap::new();
    for (key, value) in headers {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("x-goat-internal-") {
            continue;
        }
        let redacted = is_webhook_credential_name(&lower)
            || signature_header.is_some_and(|sig| lower.eq_ignore_ascii_case(sig));
        scrubbed.insert(
            lower,
            if redacted {
                REDACTED_WEBHOOK_CREDENTIAL.to_owned()
            } else {
                value.clone()
            },
        );
    }
    scrubbed
}

/// Redact credential query parameter values while preserving parameter names and non-secret values.
pub fn scrub_webhook_query(query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    query
        .split('&')
        .map(|part| {
            let Some((name, _)) = part.split_once('=') else {
                return part.to_owned();
            };
            let decoded = url::form_urlencoded::parse(name.as_bytes())
                .next()
                .map(|(k, _)| k.into_owned())
                .unwrap_or_else(|| name.to_owned());
            if is_webhook_credential_name(&decoded) || is_webhook_credential_name(name) {
                format!("{name}={REDACTED_WEBHOOK_CREDENTIAL}")
            } else {
                part.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
