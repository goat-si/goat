//! Authenticated inbound webhook ingress gateway.
//!
//! Enforces strict fail-closed verification ordering on every inbound delivery:
//! 1. Endpoint lookup
//! 2. Pre-HMAC hold rejection (short-circuits before rate limiting, HMAC, or replay cache)
//! 3. Per-endpoint sliding 60-second rate limit
//! 4. Maximum payload byte limit
//! 5. Replay-window timestamp validation (strict Unix seconds, stale + future-skew bounds)
//! 6. Signature header presence, prefix, and encoding validation
//! 7. Constant-time HMAC-SHA256 verification
//! 8. Post-HMAC bounded replay deduplication cache

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use goat2_contracts::{
    WebhookIngressConfig, WebhookIngressDecision, WebhookIngressVerdict, WebhookSignatureEncoding,
};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use super::share_links::ClockFn;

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
/// Maximum replay cache entries retained per registered webhook endpoint.
pub const MAX_REPLAY_ENTRIES: usize = 8192;
/// Maximum byte length for an inbound webhook `delivery_id` (printable ASCII only).
pub const MAX_DELIVERY_ID_LEN: usize = 128;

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

impl WebhookSecret {
    /// Construct a signing secret, rejecting empty byte slices fail-closed.
    pub fn new(bytes: impl Into<Vec<u8>>) -> Result<Self, WebhookGatewayError> {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return Err(WebhookGatewayError::EmptySecret);
        }
        Ok(Self(bytes))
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

/// Value-free error returned by webhook ingress gateway registration and lookup calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebhookGatewayError {
    #[error("webhook signing secret must not be empty")]
    EmptySecret,
    #[error("invalid webhook endpoint configuration: {0}")]
    InvalidConfig(&'static str),
    #[error("unknown webhook endpoint")]
    UnknownEndpoint,
}

/// Registered webhook endpoint pairing wire-safe metadata with its redacted signing secret.
#[derive(Debug, Clone)]
pub struct WebhookEndpoint {
    pub config: WebhookIngressConfig,
    pub secret: WebhookSecret,
    /// When `true` (default, recommended), HMAC signs `"{timestamp}.{raw_body}"` to bind the
    /// replay timestamp cryptographically. When `false`, HMAC signs `{raw_body}` directly while
    /// still enforcing the replay-window timestamp header check; note that unsigned timestamps
    /// cannot prevent replay after the replay cache retention window elapses.
    pub timestamp_in_signed_payload: bool,
}

impl WebhookEndpoint {
    /// Create a webhook endpoint with timestamp-bound HMAC verification enabled by default.
    pub fn new(config: WebhookIngressConfig, secret: WebhookSecret) -> Self {
        Self {
            config,
            secret,
            timestamp_in_signed_payload: true,
        }
    }

    /// Configure whether the timestamp header value is prepended (`"{timestamp}.{body}"`) to the
    /// HMAC input.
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
}

impl fmt::Debug for InboundWebhookRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header_names: Vec<&str> = self.headers.keys().map(String::as_str).collect();
        f.debug_struct("InboundWebhookRequest")
            .field("webhook_id", &self.webhook_id)
            .field("header_names", &header_names)
            .field("body_len", &self.body.len())
            .field("has_delivery_id", &self.delivery_id.is_some())
            .finish()
    }
}

struct EndpointState {
    endpoint: WebhookEndpoint,
    rate_window: VecDeque<u64>,
    replay_cache: HashMap<String, u64>,
    replay_order: VecDeque<(u64, String)>,
    max_replay_entries: usize,
}

impl EndpointState {
    fn new(endpoint: WebhookEndpoint) -> Self {
        Self {
            endpoint,
            rate_window: VecDeque::new(),
            replay_cache: HashMap::new(),
            replay_order: VecDeque::new(),
            max_replay_entries: MAX_REPLAY_ENTRIES,
        }
    }

    fn prune_replay_cache(&mut self, now_ms: u64) {
        while let Some((expires_at_ms, _)) = self.replay_order.front() {
            if *expires_at_ms > now_ms {
                break;
            }
            let Some((expired_at, key)) = self.replay_order.pop_front() else {
                break;
            };
            if self.replay_cache.get(&key).copied() == Some(expired_at) {
                self.replay_cache.remove(&key);
            }
        }
    }

    fn earliest_live_replay_expiry_ms(&self) -> Option<u64> {
        self.replay_order.front().map(|(exp, _)| *exp)
    }

    fn has_replay_capacity(&self, needed: usize) -> bool {
        self.replay_cache.len().saturating_add(needed) <= self.max_replay_entries
    }

    fn record_replay_key(&mut self, key: String, expires_at_ms: u64) {
        self.replay_cache.insert(key.clone(), expires_at_ms);
        self.replay_order.push_back((expires_at_ms, key));
    }
}

#[derive(Default)]
struct GatewayState {
    endpoints: HashMap<String, EndpointState>,
}

/// Thread-safe inbound webhook verification gateway.
pub struct WebhookIngressGateway {
    state: Mutex<GatewayState>,
    clock: ClockFn,
    hmac_evaluations: AtomicU64,
}

impl fmt::Debug for WebhookIngressGateway {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookIngressGateway")
            .field("hmac_evaluations", &self.hmac_evaluations())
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
            clock,
            hmac_evaluations: AtomicU64::new(0),
        }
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
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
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

    /// Toggle the pre-HMAC hold flag on a registered webhook endpoint.
    pub fn set_held(
        &self,
        webhook_id: &str,
        held: bool,
    ) -> Result<WebhookIngressConfig, WebhookGatewayError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = state.endpoints.get_mut(webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };
        entry.endpoint.config.held = held;
        Ok(entry.endpoint.config.clone())
    }

    /// Remove a registered webhook endpoint. Returns `true` if one existed.
    pub fn remove_endpoint(&self, webhook_id: &str) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.endpoints.remove(webhook_id).is_some()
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

    /// Verify one inbound webhook delivery following the strict fail-closed pipeline.
    pub fn verify_delivery(
        &self,
        req: &InboundWebhookRequest,
    ) -> Result<WebhookIngressDecision, WebhookGatewayError> {
        let now_ms = (self.clock)();
        let parsed_delivery_id = parse_delivery_id(req.delivery_id.as_deref());
        let delivery_id_for_echo = match &parsed_delivery_id {
            DeliveryIdParse::Valid(id) => id.clone(),
            DeliveryIdParse::Invalid => None,
        };

        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // 1. Endpoint lookup.
        let Some(entry) = state.endpoints.get_mut(&req.webhook_id) else {
            return Err(WebhookGatewayError::UnknownEndpoint);
        };

        // 2. Pre-HMAC Hold Rejection FIRST (before rate limit, payload, timestamp, or HMAC).
        if entry.endpoint.config.held {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedHold,
                &req.webhook_id,
                delivery_id_for_echo,
                now_ms,
                None,
                "webhook endpoint is currently held",
            ));
        }

        // 3. Per-webhook sliding 60-second rate limiting (before HMAC).
        while let Some(&oldest_ms) = entry.rate_window.front() {
            if now_ms.saturating_sub(oldest_ms) >= RATE_LIMIT_WINDOW_MS {
                entry.rate_window.pop_front();
            } else {
                break;
            }
        }
        if entry.rate_window.len() >= entry.endpoint.config.rate_limit_per_minute as usize {
            let oldest_ms = entry.rate_window.front().copied().unwrap_or(now_ms);
            let remaining_ms = oldest_ms
                .saturating_add(RATE_LIMIT_WINDOW_MS)
                .saturating_sub(now_ms);
            let retry_secs = remaining_ms.div_ceil(1000).clamp(1, u64::from(u32::MAX)) as u32;
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedRateLimited,
                &req.webhook_id,
                delivery_id_for_echo,
                now_ms,
                Some(retry_secs),
                "webhook rate limit exceeded",
            ));
        }
        entry.rate_window.push_back(now_ms);

        // 4. Payload & delivery_id bounds checks (before HMAC).
        if req.body.len() > entry.endpoint.config.max_payload_bytes as usize {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedPayloadTooLarge,
                &req.webhook_id,
                delivery_id_for_echo,
                now_ms,
                None,
                "webhook payload exceeds configured size limit",
            ));
        }
        let delivery_id = match parsed_delivery_id {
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

        // 5. Replay-window timestamp check (strict Unix seconds, case-insensitive header lookup).
        let timestamp_raw =
            match lookup_header_ci(&req.headers, &entry.endpoint.config.timestamp_header) {
                HeaderLookup::Single(value) => value,
                HeaderLookup::Missing | HeaderLookup::Duplicate => {
                    return Ok(build_decision(
                        WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                        &req.webhook_id,
                        delivery_id,
                        now_ms,
                        None,
                        "webhook timestamp header missing or ambiguous",
                    ));
                }
            };
        let Some(ts_secs) = parse_strict_unix_seconds(timestamp_raw) else {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook timestamp header is malformed",
            ));
        };
        let now_secs = (now_ms / 1000) as i64;
        let replay_window = i64::from(entry.endpoint.config.replay_window_secs);
        if ts_secs < now_secs.saturating_sub(replay_window)
            || ts_secs > now_secs.saturating_add(MAX_FUTURE_SKEW_SECS)
        {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedTimestampOutOfWindow,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook timestamp is outside the accepted replay window",
            ));
        }

        // 6. Signature header presence & format validation.
        let sig_raw = match lookup_header_ci(&req.headers, &entry.endpoint.config.signature_header)
        {
            HeaderLookup::Missing => {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedMissingSignature,
                    &req.webhook_id,
                    delivery_id,
                    now_ms,
                    None,
                    "webhook signature header is missing",
                ));
            }
            HeaderLookup::Duplicate => {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedInvalidSignature,
                    &req.webhook_id,
                    delivery_id,
                    now_ms,
                    None,
                    "webhook signature header is ambiguous",
                ));
            }
            HeaderLookup::Single("") => {
                return Ok(build_decision(
                    WebhookIngressVerdict::RejectedMissingSignature,
                    &req.webhook_id,
                    delivery_id,
                    now_ms,
                    None,
                    "webhook signature header is empty",
                ));
            }
            HeaderLookup::Single(value) => value,
        };

        let encoded_sig = match entry.endpoint.config.signature_prefix.as_deref() {
            Some(prefix) => match sig_raw.strip_prefix(prefix) {
                Some(rest) => rest,
                None => {
                    return Ok(build_decision(
                        WebhookIngressVerdict::RejectedInvalidSignature,
                        &req.webhook_id,
                        delivery_id,
                        now_ms,
                        None,
                        "webhook signature prefix mismatch",
                    ));
                }
            },
            None => sig_raw,
        };

        let Some(decoded_sig) = decode_signature_32(encoded_sig, entry.endpoint.config.encoding)
        else {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedInvalidSignature,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook signature encoding or length is invalid",
            ));
        };

        // 7. Constant-time HMAC-SHA256 verification.
        self.hmac_evaluations.fetch_add(1, Ordering::Relaxed);
        let mut mac = HmacSha256::new_from_slice(entry.endpoint.secret.as_bytes())
            .expect("HMAC accepts any key size");
        if entry.endpoint.timestamp_in_signed_payload {
            mac.update(timestamp_raw.as_bytes());
            mac.update(b".");
            mac.update(&req.body);
        } else {
            mac.update(&req.body);
        }
        if mac.verify_slice(&decoded_sig).is_err() {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedInvalidSignature,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook signature verification failed",
            ));
        }

        // 8. Post-HMAC replay deduplication cache (ONLY after HMAC succeeds).
        // Always key replay on the cryptographically signed material (plus `delivery_id` as an
        // additional key when present) so changing or stripping an unsigned `delivery_id` or
        // unsigned timestamp header can never bypass replay protection or poison future IDs.
        entry.prune_replay_cache(now_ms);
        let signed_ts = entry
            .endpoint
            .timestamp_in_signed_payload
            .then_some(timestamp_raw);
        let signed_key = signed_replay_key(signed_ts, &decoded_sig, &req.body);
        if entry.replay_cache.contains_key(&signed_key) {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
            ));
        }
        let delivery_key = delivery_id.as_deref().map(|id| format!("id:{id}"));
        if let Some(key) = &delivery_key
            && entry.replay_cache.contains_key(key)
        {
            return Ok(build_decision(
                WebhookIngressVerdict::RejectedReplay,
                &req.webhook_id,
                delivery_id,
                now_ms,
                None,
                "webhook delivery was already accepted within replay window",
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
                delivery_id,
                now_ms,
                Some(retry_secs),
                "webhook replay cache capacity reached",
            ));
        }

        // Retain replay keys for `replay_window_secs + MAX_FUTURE_SKEW_SECS + 1` so a delivery
        // carrying a future-skewed timestamp can never outlive its replay entry while still
        // passing the timestamp window check, while keeping `replay_order` monotonic in `now_ms`.
        let retention_secs = u64::from(entry.endpoint.config.replay_window_secs)
            .saturating_add(MAX_FUTURE_SKEW_SECS as u64)
            .saturating_add(1);
        let expires_at_ms = now_ms.saturating_add(retention_secs.saturating_mul(1000));
        entry.record_replay_key(signed_key, expires_at_ms);
        if let Some(key) = delivery_key {
            entry.record_replay_key(key, expires_at_ms);
        }

        Ok(build_decision(
            WebhookIngressVerdict::Accepted,
            &req.webhook_id,
            delivery_id,
            now_ms,
            None,
            "webhook delivery verified",
        ))
    }
}

/// Pure helper to compute an HMAC-SHA256 webhook signature header value.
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
    signed_timestamp: Option<&str>,
    decoded_sig: &[u8; HMAC_SHA256_TAG_LEN],
    body: &[u8],
) -> String {
    let mut hasher = Sha256::new();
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

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
