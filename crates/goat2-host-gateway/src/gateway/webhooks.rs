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
use base64::engine::general_purpose::{
    STANDARD as BASE64_STANDARD, STANDARD_NO_PAD as BASE64_STANDARD_NO_PAD,
    URL_SAFE_NO_PAD as BASE64_URL_SAFE_NO_PAD,
};
use goat2_contracts::{
    WebhookIngressConfig, WebhookIngressDecision, WebhookIngressVerdict, WebhookSignatureEncoding,
};
use goat2_secret_redaction::live::{LiveSecretGroup, register_live_secret_variants};
use goat2_secret_redaction::redact_text;
use hmac::Mac;
use sha2::{Digest, Sha256};

use super::share_links::ClockFn;
use super::store::{GatewayStore, PendingWebhook};
use crate::secrets::approval_values::{ApprovalValueRegistration, ApprovalValues};

mod registration;
mod signing;
mod url_secret;
mod verify;

#[cfg(test)]
mod tests;

pub use registration::{RegistrationScheme, parse_registration};
pub use signing::{
    REDACTED_WEBHOOK_CREDENTIAL, compute_github_signature, compute_slack_signature,
    compute_webhook_signature, is_webhook_credential_name, scrub_webhook_headers,
    scrub_webhook_query,
};
pub use url_secret::WebhookUrlSecret;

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

/// Shorter secrets are not registered for redaction: every text of the process passes it, and a short word
/// would be cut out of unrelated text.
const MIN_REGISTERED_SECRET_BYTES: usize = 16;

/// Redacted wrapper around a raw webhook HMAC signing secret. While a copy is in memory, every redaction call in
/// the process removes the value, raw, JSON-escaped, URL-encoded or as base64 (the form of a `whsec_` secret).
#[derive(Clone)]
pub struct WebhookSecret {
    bytes: Vec<u8>,
    _live: Arc<Vec<LiveSecretGroup>>,
}

impl Drop for WebhookSecret {
    fn drop(&mut self) {
        for byte in &mut self.bytes {
            // Volatile writes keep the wipe observable to the compiler.
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}

fn register_for_redaction(bytes: &[u8]) -> Vec<LiveSecretGroup> {
    if bytes.len() < MIN_REGISTERED_SECRET_BYTES {
        return Vec::new();
    }
    register_credential(bytes)
}

/// Registers a credential for as long as the result lives: raw, JSON-escaped, URL-encoded, as base64, and as the
/// part it becomes inside a longer text that was encoded as base64.
pub fn register_credential(bytes: &[u8]) -> Vec<LiveSecretGroup> {
    let mut forms = vec![BASE64_STANDARD.encode(bytes)];
    // Three input bytes make four characters, so where the longer text puts it decides between three forms. The
    // characters at the edges also hold bits of the neighbours and are left out.
    for (shift, shared) in [(0, 0), (1, 2), (2, 3)] {
        let mut padded = vec![0u8; shift];
        padded.extend_from_slice(bytes);
        for alphabet in [&BASE64_STANDARD_NO_PAD, &BASE64_URL_SAFE_NO_PAD] {
            let mut encoded = alphabet.encode(&padded);
            let end = encoded.len() - usize::from(!padded.len().is_multiple_of(3));
            forms.extend(encoded.get(shared..end).map(str::to_owned));
            zeroize::Zeroize::zeroize(&mut encoded);
        }
        zeroize::Zeroize::zeroize(&mut padded);
    }
    let live = (std::str::from_utf8(bytes).ok().into_iter())
        .chain(forms.iter().map(String::as_str))
        .filter_map(register_live_secret_variants)
        .collect();
    zeroize::Zeroize::zeroize(&mut forms);
    live
}

impl WebhookSecret {
    /// Construct a signing secret, rejecting empty byte slices fail-closed.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self, WebhookGatewayError> {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return Err(WebhookGatewayError::EmptySecret);
        }
        let _live = Arc::new(register_for_redaction(&bytes));
        Ok(Self { bytes, _live })
    }

    /// Borrow the raw signing secret bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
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
    #[error("webhook endpoint has no stored secret")]
    MissingSecret,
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
    /// HMAC-SHA256 over the raw body using the configured header, prefix, and encoding.
    BodyHmac,
    /// Standard Webhooks (Svix compatible) timestamped HMAC over `"{id}.{timestamp}.{body}"`.
    StandardWebhooks,
    /// A shared secret supplied by the internal route, a Bearer header, or `X-Webhook-Secret`.
    BearerOrPathSecret,
}

impl WebhookAuthScheme {
    const fn domain_byte(self) -> u8 {
        match self {
            Self::Standard => 0,
            Self::GitHub => 1,
            Self::Slack => 2,
            Self::BodyHmac => 3,
            Self::StandardWebhooks => 4,
            Self::BearerOrPathSecret => 5,
        }
    }
}

/// Wire-safe endpoint fields accepted by [`WebhookIngressGateway::sync_endpoint`].
#[derive(Debug, Clone)]
pub struct WebhookEndpointSpec {
    pub config: WebhookIngressConfig,
    pub scheme: WebhookAuthScheme,
    pub timestamp_in_signed_payload: bool,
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
    /// The secret path segment every sender must use, when the endpoint declares one ([Self::with_url_secret]).
    pub url_secret: Option<WebhookUrlSecret>,
}

impl WebhookEndpoint {
    /// Create a webhook endpoint using the configurable `Standard` timestamp-bound HMAC scheme.
    pub fn new(config: WebhookIngressConfig, secret: WebhookSecret) -> Self {
        Self {
            config,
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Standard,
            url_secret: None,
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
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::GitHub,
            url_secret: None,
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
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::Slack,
            url_secret: None,
        }
    }

    /// Create an endpoint that authenticates an HMAC-SHA256 signature over the raw body.
    pub fn body_hmac(
        webhook_id: impl Into<String>,
        secret: WebhookSecret,
        header: String,
        prefix: Option<String>,
        encoding: WebhookSignatureEncoding,
    ) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: header,
                timestamp_header: "x-webhook-timestamp".to_owned(),
                signature_prefix: prefix,
                encoding,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::BodyHmac,
            url_secret: None,
        }
    }

    /// Create a Standard Webhooks endpoint. Use [`decode_standard_webhooks_secret`] for `whsec_`
    /// encoded secrets.
    pub fn standard_webhooks(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "webhook-signature".to_owned(),
                timestamp_header: "webhook-timestamp".to_owned(),
                signature_prefix: None,
                encoding: WebhookSignatureEncoding::Base64,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: true,
            scheme: WebhookAuthScheme::StandardWebhooks,
            url_secret: None,
        }
    }

    /// Create an endpoint authenticated by a path, Bearer, or `X-Webhook-Secret` shared secret.
    pub fn bearer_or_path_secret(webhook_id: impl Into<String>, secret: WebhookSecret) -> Self {
        Self {
            config: WebhookIngressConfig {
                webhook_id: webhook_id.into(),
                signature_header: "authorization".to_owned(),
                timestamp_header: "x-webhook-timestamp".to_owned(),
                signature_prefix: None,
                encoding: WebhookSignatureEncoding::Hex,
                replay_window_secs: 300,
                max_payload_bytes: 1_048_576,
                rate_limit_per_minute: 60,
                held: false,
                url_secret_required: false,
            },
            secret,
            timestamp_in_signed_payload: false,
            scheme: WebhookAuthScheme::BearerOrPathSecret,
            url_secret: None,
        }
    }

    /// Declare (or with None drop) the secret path segment of this endpoint.
    pub fn with_url_secret(mut self, url_secret: Option<WebhookUrlSecret>) -> Self {
        self.config.url_secret_required = url_secret.is_some();
        self.url_secret = url_secret;
        self
    }

    /// Configure the verification scheme for this endpoint.
    pub fn with_scheme(mut self, scheme: WebhookAuthScheme) -> Self {
        self.scheme = scheme;
        match scheme {
            WebhookAuthScheme::GitHub => self.timestamp_in_signed_payload = false,
            WebhookAuthScheme::Slack => self.timestamp_in_signed_payload = true,
            WebhookAuthScheme::Standard => {}
            WebhookAuthScheme::BodyHmac | WebhookAuthScheme::BearerOrPathSecret => {
                self.timestamp_in_signed_payload = false;
            }
            WebhookAuthScheme::StandardWebhooks => self.timestamp_in_signed_payload = true,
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

/// Decode a Standard Webhooks base64 secret, accepting the conventional `whsec_` prefix.
pub fn decode_standard_webhooks_secret(raw: &str) -> Result<WebhookSecret, WebhookGatewayError> {
    const INVALID: &str = "standard webhooks secret must be base64, optionally prefixed whsec_";
    let encoded = raw.trim().strip_prefix("whsec_").unwrap_or(raw.trim());
    let decoded = BASE64_STANDARD
        .decode(encoded)
        .map_err(|_| WebhookGatewayError::InvalidConfig(INVALID))?;
    if decoded.is_empty() {
        return Err(WebhookGatewayError::InvalidConfig(INVALID));
    }
    WebhookSecret::new(decoded).map_err(|_| WebhookGatewayError::InvalidConfig(INVALID))
}

/// Compared (constant time) against a path secret sent to an unknown hook, so that answer takes
/// the same work as a wrong token.
pub const UNKNOWN_HOOK_TOKEN: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// Build the gateway request from an HTTP ingress (`/v1/hooks/{id}` or `/v1/hooks/{id}/{secret}`).
/// `headers` yields each name with its value (`None`: not visible ASCII). `None` (HTTP 400) when
/// a value is unreadable, a name repeats, or the sender set an `x-goat-internal-*` header. The
/// stored path is always `/v1/hooks/{id}` (never the URL token, GOAT 1 parity); the path secret
/// reaches verification only as `x-goat-internal-path-secret`, which storage drops.
pub fn inbound_request<'a>(
    id: String,
    path_secret: Option<String>,
    headers: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    query: Option<&str>,
    body: Vec<u8>,
) -> Option<InboundWebhookRequest> {
    let mut values = BTreeMap::new();
    for (name, value) in headers {
        if name.starts_with("x-goat-internal-") {
            return None;
        }
        if values.insert(name.to_owned(), value?.to_owned()).is_some() {
            return None;
        }
    }
    values.insert("x-goat-internal-path".into(), format!("/v1/hooks/{id}"));
    if let Some(secret) = path_secret {
        values.insert("x-goat-internal-path-secret".into(), secret);
    }
    values.insert(
        "x-goat-internal-query".into(),
        query.unwrap_or_default().to_owned(),
    );
    Some(InboundWebhookRequest::new(id, values, body))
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
    /// Refuse a path secret the endpoint does not declare (the relay edge). The host's own routes accept one on a
    /// signed endpoint, whose address may carry the routine's URL token.
    pub refuse_undeclared_url_secret: bool,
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
            refuse_undeclared_url_secret: false,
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
    /// Declared URL secrets registered with approval_values, by webhook id.
    url_secret_values: Mutex<HashMap<String, UrlSecretValue>>,
}

struct UrlSecretValue {
    secret: WebhookUrlSecret,
    _registration: Option<ApprovalValueRegistration>,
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
            url_secret_values: Mutex::default(),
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
            url_secret_values: Mutex::default(),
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
        self.url_secret_values = Mutex::default();
        let declared: Vec<_> = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .endpoints
                .iter()
                .map(|(id, entry)| (id.clone(), entry.endpoint.url_secret.clone()))
                .collect()
        };
        for (id, url_secret) in declared {
            self.publish_url_secret(&id, url_secret.as_ref());
        }
        self
    }

    /// Keep approval text free of the endpoint's current URL secret. Registering waits for publications under way, so
    /// it never runs under the state lock.
    fn publish_url_secret(&self, webhook_id: &str, url_secret: Option<&WebhookUrlSecret>) {
        let mut values = self
            .url_secret_values
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match url_secret {
            None => {
                values.remove(webhook_id);
            }
            Some(secret)
                if values
                    .get(webhook_id)
                    .is_some_and(|v| v.secret.matches(Some(secret.expose()))) => {}
            Some(secret) => {
                let value = UrlSecretValue {
                    secret: secret.clone(),
                    _registration: self.approval_values.register(secret.expose()),
                };
                values.insert(webhook_id.to_owned(), value);
            }
        }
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
        let webhook_id = endpoint.config.webhook_id.clone();
        let _endpoint_guard = self.endpoint_guard(&webhook_id);
        self.register_endpoint_guarded(endpoint)
    }

    fn register_endpoint_guarded(
        &self,
        endpoint: WebhookEndpoint,
    ) -> Result<(), WebhookGatewayError> {
        validate_endpoint(&endpoint)?;
        let webhook_id = endpoint.config.webhook_id.clone();
        if let Some(store) = &self.store {
            store
                .upsert_webhook_endpoint(&endpoint)
                .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        }
        self.publish_url_secret(&webhook_id, endpoint.url_secret.as_ref());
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

    /// Register or update an endpoint, optionally retaining its currently registered secret.
    pub fn sync_endpoint(
        &self,
        endpoint: WebhookEndpointSpec,
        secret: Option<WebhookSecret>,
    ) -> Result<(), WebhookGatewayError> {
        let webhook_id = endpoint.config.webhook_id.clone();
        let _endpoint_guard = self.endpoint_guard(&webhook_id);
        // The store is authoritative: an endpoint an Auto-Hub transfer activated (or another gateway over the same
        // store registered) keeps its secret without a restart, and a declared URL secret, which a routine save knows
        // nothing of, is kept too.
        if self.store.is_some() {
            self.refresh_endpoint_from_store_locked(&webhook_id)?;
        }
        let held = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.endpoints.get(&webhook_id).map(|entry| {
                (
                    entry.endpoint.secret.clone(),
                    entry.endpoint.url_secret.clone(),
                )
            })
        };
        let (held_secret, url_secret) = held.unzip();
        let secret = secret
            .or(held_secret)
            .ok_or(WebhookGatewayError::MissingSecret)?;
        // A URL-token endpoint's path segment is its own credential, so it can not declare a second one.
        let url_secret = url_secret
            .flatten()
            .filter(|_| endpoint.scheme != WebhookAuthScheme::BearerOrPathSecret);
        self.register_endpoint_guarded(
            WebhookEndpoint {
                config: endpoint.config,
                secret,
                timestamp_in_signed_payload: endpoint.timestamp_in_signed_payload,
                scheme: endpoint.scheme,
                url_secret: None,
            }
            .with_url_secret(url_secret),
        )
    }

    /// Return the registered endpoint IDs in deterministic order.
    pub fn endpoint_ids(&self) -> Vec<String> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut ids: Vec<String> = state.endpoints.keys().cloned().collect();
        ids.sort();
        ids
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
        let Some(entry) = state.endpoints.get_mut(webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };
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
        self.publish_url_secret(webhook_id, None);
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

    /// Re-read one endpoint (config, scheme, secret and live replay keys) from the shared store and make this
    /// gateway's in-memory view match it: `Ok(false)` and the endpoint dropped when the store no longer has it.
    /// The rate window and replay cache already held for the endpoint are kept, as [`Self::register_endpoint`]
    /// keeps them. Lets a second gateway over the same `gateway.sqlite` (the isolated webhook listener) and an
    /// endpoint written by an Auto-Hub transfer activation be served without a restart. Without a store this
    /// only reports whether the endpoint is registered.
    pub fn sync_endpoint_from_store(&self, webhook_id: &str) -> Result<bool, WebhookGatewayError> {
        let _endpoint_guard = self.endpoint_guard(webhook_id);
        self.sync_endpoint_from_store_locked(webhook_id)
    }

    pub(super) fn sync_endpoint_from_store_locked(
        &self,
        webhook_id: &str,
    ) -> Result<bool, WebhookGatewayError> {
        let Some(store) = &self.store else {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            return Ok(state.endpoints.contains_key(webhook_id));
        };
        let now_ms = (self.clock)();
        let loaded = store
            .load_webhook_endpoint(webhook_id)
            .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        self.publish_url_secret(
            webhook_id,
            loaded.as_ref().and_then(|e| e.url_secret.as_ref()),
        );
        let Some(endpoint) = loaded else {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.endpoints.remove(webhook_id);
            return Ok(false);
        };
        validate_endpoint(&endpoint)?;
        let nonces = store
            .load_live_replay_nonces_for(webhook_id, now_ms)
            .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = match state.endpoints.entry(webhook_id.to_owned()) {
            std::collections::hash_map::Entry::Occupied(slot) => {
                let entry = slot.into_mut();
                entry.endpoint = endpoint;
                entry
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(EndpointState::new(endpoint))
            }
        };
        for (key, expires_at_ms) in nonces {
            if expires_at_ms > now_ms {
                entry.record_replay_key(key, expires_at_ms);
            }
        }
        Ok(true)
    }

    /// With a store, make the cached endpoint match the stored one before it is used: an endpoint the store no
    /// longer has (retired by an Auto-Hub transfer, removed by another gateway) is dropped (`Ok(false)`), a stored
    /// one replaces the cached config, scheme and secret, and one not cached yet is loaded with its live replay
    /// keys. The rate window and replay cache already held are kept. Without a store this only reports whether
    /// the endpoint is registered. The caller holds the endpoint guard.
    pub(super) fn refresh_endpoint_from_store_locked(
        &self,
        webhook_id: &str,
    ) -> Result<bool, WebhookGatewayError> {
        let known = self
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .endpoints
            .contains_key(webhook_id);
        let Some(store) = &self.store else {
            return Ok(known);
        };
        if !known {
            return self.sync_endpoint_from_store_locked(webhook_id);
        }
        let loaded = store
            .load_webhook_endpoint(webhook_id)
            .map_err(|err| WebhookGatewayError::Storage(err.kind()))?;
        self.publish_url_secret(
            webhook_id,
            loaded.as_ref().and_then(|e| e.url_secret.as_ref()),
        );
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match loaded {
            None => {
                state.endpoints.remove(webhook_id);
                Ok(false)
            }
            Some(endpoint) => {
                validate_endpoint(&endpoint)?;
                match state.endpoints.get_mut(webhook_id) {
                    Some(entry) => entry.endpoint = endpoint,
                    None => {
                        state
                            .endpoints
                            .insert(webhook_id.to_owned(), EndpointState::new(endpoint));
                    }
                }
                Ok(true)
            }
        }
    }

    /// Re-read a store-backed endpoint before a lookup; a store that can not be read leaves the cache as it is
    /// (verification then fails closed on the same read).
    fn refresh_for_lookup(&self, webhook_id: &str) {
        if self.store.is_some() {
            let _endpoint_guard = self.endpoint_guard(webhook_id);
            let _ = self.refresh_endpoint_from_store_locked(webhook_id);
        }
    }

    /// Fetch wire-safe metadata for a registered webhook endpoint (never exposes secrets).
    pub fn get_config(&self, webhook_id: &str) -> Option<WebhookIngressConfig> {
        self.refresh_for_lookup(webhook_id);
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state
            .endpoints
            .get(webhook_id)
            .map(|entry| entry.endpoint.config.clone())
    }

    /// The signing secret of an endpoint, to take it out of what its own sender wrote.
    pub fn signing_secret(&self, webhook_id: &str) -> Option<WebhookSecret> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let entry = state.endpoints.get(webhook_id)?;
        Some(entry.endpoint.secret.clone())
    }

    /// Fetch the configured authentication scheme for a registered webhook endpoint.
    pub fn get_scheme(&self, webhook_id: &str) -> Option<WebhookAuthScheme> {
        self.refresh_for_lookup(webhook_id);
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

pub(crate) fn validate_endpoint(endpoint: &WebhookEndpoint) -> Result<(), WebhookGatewayError> {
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
    if cfg.url_secret_required != endpoint.url_secret.is_some() {
        return Err(WebhookGatewayError::InvalidConfig(
            "url_secret_required and a url secret must be set together",
        ));
    }
    if cfg.url_secret_required && endpoint.scheme == WebhookAuthScheme::BearerOrPathSecret {
        return Err(WebhookGatewayError::InvalidConfig(
            "an endpoint authenticated by its path secret takes no second url secret",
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
        WebhookAuthScheme::BodyHmac => {}
        WebhookAuthScheme::StandardWebhooks => {
            if cfg.encoding != WebhookSignatureEncoding::Base64 {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Standard Webhooks scheme requires base64 signature encoding",
                ));
            }
            if cfg.signature_prefix.is_some() {
                return Err(WebhookGatewayError::InvalidConfig(
                    "Standard Webhooks scheme requires no signature prefix",
                ));
            }
        }
        WebhookAuthScheme::BearerOrPathSecret => {}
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
