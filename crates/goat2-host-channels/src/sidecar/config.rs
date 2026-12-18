//! Configuration and strict loopback / secret validation for external bot sidecar slots.

use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use goat2_contracts::sidecar::SidecarBackpressurePolicy;
use url::{Host, Url};

use crate::http_guard::constant_time_eq;

use super::SidecarError;

pub const DEFAULT_EVENTS_PATH: &str = "/events";
pub const DEFAULT_HEALTH_PATH: &str = "/health";
pub const DEFAULT_OUTBOUND_PATH: &str = "/messages";
pub const DEFAULT_SHUTDOWN_PATH: &str = "/shutdown";

pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
pub const DEFAULT_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
pub const DEFAULT_RECONNECT_BASE_DELAY: Duration = Duration::from_millis(250);
pub const DEFAULT_RECONNECT_MAX_DELAY: Duration = Duration::from_secs(15);

pub const DEFAULT_INBOUND_QUEUE_CAPACITY: usize = 256;
pub const MIN_INBOUND_QUEUE_CAPACITY: usize = 1;
pub const MAX_INBOUND_QUEUE_CAPACITY: usize = 4_096;

pub const DEFAULT_MAX_CONCURRENT_OUTBOUND: usize = 8;
pub const MIN_CONCURRENT_OUTBOUND: usize = 1;
pub const MAX_CONCURRENT_OUTBOUND: usize = 64;

pub const DEFAULT_MAX_SSE_LINE_BYTES: usize = 64 * 1024;
pub const MIN_SSE_LINE_BYTES: usize = 64;
pub const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;

pub const DEFAULT_MAX_SSE_EVENT_BYTES: usize = 256 * 1024;
pub const MIN_SSE_EVENT_BYTES: usize = 128;
pub const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

pub const DEFAULT_MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
pub const MIN_HTTP_HEADER_BYTES: usize = 256;
pub const MAX_HTTP_HEADER_BYTES: usize = 128 * 1024;

pub const DEFAULT_MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
pub const MIN_HTTP_BODY_BYTES: usize = 128;
pub const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024;

pub const MAX_BEARER_TOKEN_BYTES: usize = 4_096;
pub const MAX_SLOT_ID_LEN: usize = 64;
pub const MAX_DISPLAY_NAME_LEN: usize = 128;
pub const MAX_PATH_LEN: usize = 512;

/// Bearer token wrapper that redacts its contents in `Debug` and `Display`.
#[derive(Clone)]
pub struct SidecarSecret {
    value: String,
}

impl SidecarSecret {
    /// Validates and wraps a bearer token.
    ///
    /// Tokens must be non-empty printable ASCII without whitespace or control characters
    /// so they cannot inject HTTP headers or line breaks.
    pub fn new(token: impl Into<String>) -> Result<Self, SidecarError> {
        let value = token.into();
        if value.is_empty() {
            return Err(SidecarError::InvalidConfig(
                "bearer_token must not be empty".into(),
            ));
        }
        if value.len() > MAX_BEARER_TOKEN_BYTES {
            return Err(SidecarError::InvalidConfig(format!(
                "bearer_token exceeds maximum length of {MAX_BEARER_TOKEN_BYTES} bytes"
            )));
        }
        if !value.bytes().all(|b| (0x21..=0x7E).contains(&b)) {
            return Err(SidecarError::InvalidConfig(
                "bearer_token must contain only printable ASCII characters without whitespace or control bytes".into(),
            ));
        }
        Ok(Self { value })
    }

    pub(crate) fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for SidecarSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SidecarSecret([REDACTED])")
    }
}

impl fmt::Display for SidecarSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl PartialEq for SidecarSecret {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(self.value.as_bytes(), other.value.as_bytes())
    }
}

impl Eq for SidecarSecret {}

/// Backpressure policy for delivering parsed SSE events into a slot's bounded inbound queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarBackpressure {
    /// Immediately drop the incoming event when the inbound queue is full.
    DropNewest,
    /// Wait up to the given duration for queue space (cancelling immediately on shutdown),
    /// then drop the event and increment `events_dropped` if still full.
    BlockWithTimeout(Duration),
}

impl SidecarBackpressure {
    /// Maps the runtime policy to the wire contract enum.
    pub fn contract_policy(&self) -> SidecarBackpressurePolicy {
        match self {
            Self::DropNewest => SidecarBackpressurePolicy::DropNewest,
            Self::BlockWithTimeout(_) => SidecarBackpressurePolicy::BlockWithTimeout,
        }
    }
}

/// Validated loopback-only HTTP base endpoint (`http://127.0.0.1`, `http://[::1]`, or `http://localhost`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedLoopbackEndpoint {
    connect_host: String,
    host_header: String,
    port: u16,
    base_path: String,
    sanitized_base_url: String,
}

impl ValidatedLoopbackEndpoint {
    /// Parses and validates a loopback-only HTTP base URL.
    pub fn parse(raw: &str) -> Result<Self, SidecarError> {
        if raw.bytes().any(|b| b.is_ascii_control()) {
            return Err(SidecarError::InvalidConfig(
                "base_url must not contain control characters".into(),
            ));
        }
        let parsed = Url::parse(raw)
            .map_err(|_| SidecarError::InvalidConfig("base_url is not a valid URL".into()))?;

        if parsed.scheme() != "http" {
            return Err(SidecarError::NonLoopbackEndpoint(
                "only the http:// scheme is allowed for loopback sidecar endpoints".into(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(SidecarError::InvalidConfig(
                "base_url must not embed credentials".into(),
            ));
        }
        if parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(SidecarError::InvalidConfig(
                "base_url must not contain a query string or fragment".into(),
            ));
        }

        let (connect_host, host_display) = match parsed.host() {
            Some(Host::Ipv4(ip)) if ip == Ipv4Addr::LOCALHOST => {
                ("127.0.0.1".to_owned(), "127.0.0.1".to_owned())
            }
            Some(Host::Ipv6(ip)) if ip == Ipv6Addr::LOCALHOST => {
                ("::1".to_owned(), "[::1]".to_owned())
            }
            Some(Host::Domain(domain)) if domain.eq_ignore_ascii_case("localhost") => {
                ("localhost".to_owned(), "localhost".to_owned())
            }
            _ => {
                return Err(SidecarError::NonLoopbackEndpoint(
                    "host must be 127.0.0.1, ::1, or localhost".into(),
                ));
            }
        };

        let port = parsed.port_or_known_default().unwrap_or(80);
        if port == 0 {
            return Err(SidecarError::InvalidConfig(
                "base_url port must be non-zero".into(),
            ));
        }

        let raw_path = parsed.path();
        let base_path = if raw_path.is_empty() || raw_path == "/" {
            String::new()
        } else {
            validate_request_path("base_url path", raw_path)?;
            raw_path.trim_end_matches('/').to_owned()
        };

        let host_header = if parsed.port().is_some() {
            format!("{host_display}:{port}")
        } else {
            host_display.clone()
        };
        let sanitized_base_url = format!("http://{host_header}{base_path}");

        Ok(Self {
            connect_host,
            host_header,
            port,
            base_path,
            sanitized_base_url,
        })
    }

    pub fn connect_host(&self) -> &str {
        &self.connect_host
    }

    pub fn host_header(&self) -> &str {
        &self.host_header
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn sanitized_base_url(&self) -> &str {
        &self.sanitized_base_url
    }

    pub fn join_path(&self, endpoint_path: &str) -> String {
        if self.base_path.is_empty() {
            endpoint_path.to_owned()
        } else {
            format!("{}{}", self.base_path, endpoint_path)
        }
    }
}

/// Configuration for one pluggable loopback HTTP+SSE external bot sidecar slot.
#[derive(Debug, Clone)]
pub struct SidecarSlotConfig {
    pub slot_id: String,
    pub display_name: String,
    pub base_url: String,
    pub bearer_token: SidecarSecret,
    pub events_path: String,
    pub health_path: String,
    pub outbound_path: String,
    pub shutdown_path: String,
    pub heartbeat_interval: Duration,
    pub heartbeat_timeout: Duration,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub reconnect_base_delay: Duration,
    pub reconnect_max_delay: Duration,
    pub inbound_queue_capacity: usize,
    pub max_concurrent_outbound: usize,
    pub backpressure_policy: SidecarBackpressure,
    pub max_sse_line_bytes: usize,
    pub max_sse_event_bytes: usize,
    pub max_http_header_bytes: usize,
    pub max_http_body_bytes: usize,
    /// On a dropped event (a full queue) end the stream task instead of reading on: everything
    /// still queued then precedes the gap, and the owner of the queue starts a fresh stream.
    pub stop_stream_on_drop: bool,
}

impl SidecarSlotConfig {
    /// Creates a new configuration with safe defaults for all paths, timeouts, and limits.
    pub fn new(
        slot_id: impl Into<String>,
        display_name: impl Into<String>,
        base_url: impl Into<String>,
        bearer_token: SidecarSecret,
    ) -> Self {
        Self {
            slot_id: slot_id.into(),
            display_name: display_name.into(),
            base_url: base_url.into(),
            bearer_token,
            events_path: DEFAULT_EVENTS_PATH.to_owned(),
            health_path: DEFAULT_HEALTH_PATH.to_owned(),
            outbound_path: DEFAULT_OUTBOUND_PATH.to_owned(),
            shutdown_path: DEFAULT_SHUTDOWN_PATH.to_owned(),
            heartbeat_interval: DEFAULT_HEARTBEAT_INTERVAL,
            heartbeat_timeout: DEFAULT_HEARTBEAT_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            shutdown_timeout: DEFAULT_SHUTDOWN_TIMEOUT,
            reconnect_base_delay: DEFAULT_RECONNECT_BASE_DELAY,
            reconnect_max_delay: DEFAULT_RECONNECT_MAX_DELAY,
            inbound_queue_capacity: DEFAULT_INBOUND_QUEUE_CAPACITY,
            max_concurrent_outbound: DEFAULT_MAX_CONCURRENT_OUTBOUND,
            backpressure_policy: SidecarBackpressure::DropNewest,
            max_sse_line_bytes: DEFAULT_MAX_SSE_LINE_BYTES,
            max_sse_event_bytes: DEFAULT_MAX_SSE_EVENT_BYTES,
            max_http_header_bytes: DEFAULT_MAX_HTTP_HEADER_BYTES,
            max_http_body_bytes: DEFAULT_MAX_HTTP_BODY_BYTES,
            stop_stream_on_drop: false,
        }
    }

    /// Validates every field and returns an immutable validated configuration.
    pub fn validate(&self) -> Result<ValidatedSidecarConfig, SidecarError> {
        validate_slot_id(&self.slot_id)?;
        validate_display_name(&self.display_name)?;
        let endpoint = ValidatedLoopbackEndpoint::parse(&self.base_url)?;
        validate_request_path("events_path", &self.events_path)?;
        validate_request_path("health_path", &self.health_path)?;
        validate_request_path("outbound_path", &self.outbound_path)?;
        validate_request_path("shutdown_path", &self.shutdown_path)?;

        validate_nonzero_duration("heartbeat_interval", self.heartbeat_interval)?;
        validate_nonzero_duration("heartbeat_timeout", self.heartbeat_timeout)?;
        validate_nonzero_duration("request_timeout", self.request_timeout)?;
        validate_nonzero_duration("connect_timeout", self.connect_timeout)?;
        validate_nonzero_duration("shutdown_timeout", self.shutdown_timeout)?;
        validate_nonzero_duration("reconnect_base_delay", self.reconnect_base_delay)?;
        validate_nonzero_duration("reconnect_max_delay", self.reconnect_max_delay)?;

        if self.reconnect_base_delay > self.reconnect_max_delay {
            return Err(SidecarError::InvalidConfig(
                "reconnect_base_delay must be <= reconnect_max_delay".into(),
            ));
        }

        if let SidecarBackpressure::BlockWithTimeout(dur) = self.backpressure_policy {
            validate_nonzero_duration("backpressure_policy timeout", dur)?;
        }

        validate_usize_range(
            "inbound_queue_capacity",
            self.inbound_queue_capacity,
            MIN_INBOUND_QUEUE_CAPACITY,
            MAX_INBOUND_QUEUE_CAPACITY,
        )?;
        validate_usize_range(
            "max_concurrent_outbound",
            self.max_concurrent_outbound,
            MIN_CONCURRENT_OUTBOUND,
            MAX_CONCURRENT_OUTBOUND,
        )?;
        validate_usize_range(
            "max_sse_line_bytes",
            self.max_sse_line_bytes,
            MIN_SSE_LINE_BYTES,
            MAX_SSE_LINE_BYTES,
        )?;
        validate_usize_range(
            "max_sse_event_bytes",
            self.max_sse_event_bytes,
            MIN_SSE_EVENT_BYTES,
            MAX_SSE_EVENT_BYTES,
        )?;
        validate_usize_range(
            "max_http_header_bytes",
            self.max_http_header_bytes,
            MIN_HTTP_HEADER_BYTES,
            MAX_HTTP_HEADER_BYTES,
        )?;
        validate_usize_range(
            "max_http_body_bytes",
            self.max_http_body_bytes,
            MIN_HTTP_BODY_BYTES,
            MAX_HTTP_BODY_BYTES,
        )?;

        Ok(ValidatedSidecarConfig {
            slot_id: self.slot_id.clone(),
            display_name: self.display_name.clone(),
            endpoint,
            bearer_token: self.bearer_token.clone(),
            events_path: self.events_path.clone(),
            health_path: self.health_path.clone(),
            outbound_path: self.outbound_path.clone(),
            shutdown_path: self.shutdown_path.clone(),
            heartbeat_interval: self.heartbeat_interval,
            heartbeat_timeout: self.heartbeat_timeout,
            request_timeout: self.request_timeout,
            connect_timeout: self.connect_timeout,
            shutdown_timeout: self.shutdown_timeout,
            reconnect_base_delay: self.reconnect_base_delay,
            reconnect_max_delay: self.reconnect_max_delay,
            inbound_queue_capacity: self.inbound_queue_capacity,
            max_concurrent_outbound: self.max_concurrent_outbound,
            backpressure_policy: self.backpressure_policy,
            max_sse_line_bytes: self.max_sse_line_bytes,
            max_sse_event_bytes: self.max_sse_event_bytes,
            max_http_header_bytes: self.max_http_header_bytes,
            max_http_body_bytes: self.max_http_body_bytes,
            stop_stream_on_drop: self.stop_stream_on_drop,
        })
    }
}

/// Immutable, validated sidecar slot configuration ready for runtime execution.
#[derive(Debug, Clone)]
pub struct ValidatedSidecarConfig {
    pub slot_id: String,
    pub display_name: String,
    pub endpoint: ValidatedLoopbackEndpoint,
    pub bearer_token: SidecarSecret,
    pub events_path: String,
    pub health_path: String,
    pub outbound_path: String,
    pub shutdown_path: String,
    pub heartbeat_interval: Duration,
    pub heartbeat_timeout: Duration,
    pub request_timeout: Duration,
    pub connect_timeout: Duration,
    pub shutdown_timeout: Duration,
    pub reconnect_base_delay: Duration,
    pub reconnect_max_delay: Duration,
    pub inbound_queue_capacity: usize,
    pub max_concurrent_outbound: usize,
    pub backpressure_policy: SidecarBackpressure,
    pub max_sse_line_bytes: usize,
    pub max_sse_event_bytes: usize,
    pub max_http_header_bytes: usize,
    pub max_http_body_bytes: usize,
    /// On a dropped event (a full queue) end the stream task instead of reading on: everything
    /// still queued then precedes the gap, and the owner of the queue starts a fresh stream.
    pub stop_stream_on_drop: bool,
}

fn validate_slot_id(slot_id: &str) -> Result<(), SidecarError> {
    let bytes = slot_id.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_SLOT_ID_LEN {
        return Err(SidecarError::InvalidConfig(format!(
            "slot_id must be 1..={MAX_SLOT_ID_LEN} ASCII characters"
        )));
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(SidecarError::InvalidConfig(
            "slot_id must start with an ASCII letter or digit".into(),
        ));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(SidecarError::InvalidConfig(
            "slot_id may only contain ASCII letters, digits, '-', '_', or '.'".into(),
        ));
    }
    Ok(())
}

fn validate_display_name(name: &str) -> Result<(), SidecarError> {
    let char_len = name.chars().count();
    if char_len == 0 || char_len > MAX_DISPLAY_NAME_LEN || name.trim() != name {
        return Err(SidecarError::InvalidConfig(format!(
            "display_name must be 1..={MAX_DISPLAY_NAME_LEN} trimmed characters"
        )));
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(SidecarError::InvalidConfig(
            "display_name must not contain control or line-separator characters".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_request_path(field: &str, path: &str) -> Result<(), SidecarError> {
    if !path.starts_with('/') {
        return Err(SidecarError::InvalidConfig(format!(
            "{field} must start with '/'"
        )));
    }
    if path.len() > MAX_PATH_LEN {
        return Err(SidecarError::InvalidConfig(format!(
            "{field} exceeds maximum length of {MAX_PATH_LEN} bytes"
        )));
    }
    if !path
        .bytes()
        .all(|b| (0x21..=0x7E).contains(&b) && b != b'#')
    {
        return Err(SidecarError::InvalidConfig(format!(
            "{field} must contain only printable ASCII characters without whitespace, control bytes, or '#'"
        )));
    }
    Ok(())
}

pub(crate) fn validate_header_value_safe(value: &str) -> bool {
    !value.is_empty() && value.len() <= 1024 && value.bytes().all(|b| (0x20..=0x7E).contains(&b))
}

fn validate_nonzero_duration(field: &str, duration: Duration) -> Result<(), SidecarError> {
    if duration.is_zero() {
        return Err(SidecarError::InvalidConfig(format!(
            "{field} must be greater than zero"
        )));
    }
    Ok(())
}

fn validate_usize_range(
    field: &str,
    value: usize,
    min: usize,
    max: usize,
) -> Result<(), SidecarError> {
    if !(min..=max).contains(&value) {
        return Err(SidecarError::InvalidConfig(format!(
            "{field} must be between {min} and {max} (got {value})"
        )));
    }
    Ok(())
}
