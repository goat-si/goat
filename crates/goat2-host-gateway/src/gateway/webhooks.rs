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

mod signing;
mod verify;

pub use signing::{
    REDACTED_WEBHOOK_CREDENTIAL, compute_github_signature, compute_slack_signature,
    compute_webhook_signature, is_webhook_credential_name, scrub_webhook_headers,
    scrub_webhook_query,
};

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

fn prune_sliding_window(window: &mut VecDeque<u64>, now_ms: u64) {
    while let Some(&oldest_ms) = window.front() {
        if now_ms.saturating_sub(oldest_ms) >= RATE_LIMIT_WINDOW_MS {
            window.pop_front();
        } else {
            break;
        }
    }
}
