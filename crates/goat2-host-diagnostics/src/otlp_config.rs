//! Optional, strictly-opt-in OTLP telemetry export configuration and validation.
//!
//! Export remains OFF by default (`OtlpExportConfig::default().enabled == false` and all signals
//! disabled). Callers must explicitly enable export, select at least one signal, and supply a
//! validated endpoint URL (HTTPS or loopback HTTP, no embedded credentials, query, fragment, or
//! link-local/unspecified/cloud-metadata hosts).

use std::collections::BTreeMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use goat2_host_kit::primitives::is_loopback_host;
use reqwest::Url;
use serde::{Deserialize, Serialize};

/// Maximum custom resource attributes permitted on an OTLP export configuration.
pub const MAX_RESOURCE_ATTRIBUTES: usize = 32;
/// Maximum byte length of a resource attribute key.
pub const MAX_ATTRIBUTE_KEY_LEN: usize = 64;
/// Maximum byte length of a resource attribute value.
pub const MAX_ATTRIBUTE_VALUE_LEN: usize = 128;
/// Maximum byte length of a configured OTLP endpoint URL.
pub const MAX_ENDPOINT_URL_LEN: usize = 512;

const RESERVED_RESOURCE_KEYS: [&str; 4] = [
    "service.name",
    "service.version",
    "service.instance.id",
    "os.type",
];

const SENSITIVE_KEY_TOKENS: [&str; 14] = [
    "secret",
    "token",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "authorization",
    "cookie",
    "credential",
    "private_key",
    "privatekey",
    "bearer",
    "access_key",
    "session",
];

const BLOCKED_METADATA_HOSTS: [&str; 5] = [
    "metadata.google.internal",
    "metadata.goog",
    "metadata.azure.internal",
    "instance-data",
    "instance-data.ec2.internal",
];

/// Wire transport protocol for OTLP export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OtlpProtocol {
    #[default]
    #[serde(rename = "http/json")]
    HttpJson,
    #[serde(rename = "http/protobuf")]
    HttpProtobuf,
    #[serde(rename = "grpc")]
    Grpc,
}

impl OtlpProtocol {
    /// Whether the built-in lightweight host exporter supports this protocol directly.
    pub fn is_supported_by_host_worker(self) -> bool {
        matches!(self, Self::HttpJson)
    }

    /// Parse a wire protocol string (`http/json`, `http/protobuf`, `grpc`).
    pub fn parse_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "http/json" => Some(Self::HttpJson),
            "http/protobuf" => Some(Self::HttpProtobuf),
            "grpc" => Some(Self::Grpc),
            _ => None,
        }
    }
}

/// Individual telemetry signal toggles; all signals default to OFF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OtlpSignals {
    pub traces: bool,
    pub metrics: bool,
    pub logs: bool,
}

impl OtlpSignals {
    pub fn any_enabled(self) -> bool {
        self.traces || self.metrics || self.logs
    }

    pub fn any_worker_signal_enabled(self) -> bool {
        self.traces || self.metrics
    }

    pub fn traces_and_metrics() -> Self {
        Self {
            traces: true,
            metrics: true,
            logs: false,
        }
    }

    /// Parse a comma-separated list of signal names (`traces`, `metrics`, `logs`).
    pub fn parse_csv(raw: &str) -> Option<Self> {
        let mut signals = Self::default();
        let mut count = 0usize;
        for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            count += 1;
            match token.to_ascii_lowercase().as_str() {
                "traces" => signals.traces = true,
                "metrics" => signals.metrics = true,
                "logs" => signals.logs = true,
                _ => return None,
            }
        }
        (count > 0).then_some(signals)
    }
}

/// Strictly-opt-in OTLP telemetry export configuration.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OtlpExportConfig {
    /// Master opt-in switch; strictly `false` by default.
    pub enabled: bool,
    /// Collector base endpoint URL (e.g. `https://otel.example.com` or `http://127.0.0.1:4318`).
    pub endpoint_url: Option<String>,
    /// OTLP wire protocol (`http/json`, `http/protobuf`, or `grpc`).
    pub protocol: OtlpProtocol,
    /// Per-signal opt-in flags (all `false` by default).
    pub signals: OtlpSignals,
    /// Optional non-sensitive OTLP resource attributes (e.g. `deployment.environment`).
    pub resource_attributes: BTreeMap<String, String>,
}

impl fmt::Debug for OtlpExportConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OtlpExportConfig")
            .field("enabled", &self.enabled)
            .field(
                "endpoint_url",
                &self.endpoint_url.as_ref().map(|_| "<redacted>"),
            )
            .field("protocol", &self.protocol)
            .field("signals", &self.signals)
            .field("resource_attributes_len", &self.resource_attributes.len())
            .finish()
    }
}

/// Validated, active OTLP export configuration produced only when explicitly enabled.
#[derive(Clone, PartialEq, Eq)]
pub struct ValidatedOtlpExport {
    pub endpoint_url: String,
    pub loopback: bool,
    pub protocol: OtlpProtocol,
    pub signals: OtlpSignals,
    pub resource_attributes: BTreeMap<String, String>,
}

impl fmt::Debug for ValidatedOtlpExport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedOtlpExport")
            .field("endpoint_url", &"<redacted>")
            .field("loopback", &self.loopback)
            .field("protocol", &self.protocol)
            .field("signals", &self.signals)
            .field("resource_attributes_len", &self.resource_attributes.len())
            .finish()
    }
}

impl ValidatedOtlpExport {
    pub fn signal_url(&self, signal: &str) -> String {
        format!("{}/v1/{signal}", self.endpoint_url)
    }
}

/// Validation errors for OTLP export configuration.
/// Messages never echo raw endpoint URLs, credentials, or attribute values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OtlpConfigError {
    MissingEndpoint,
    NoSignalsEnabled,
    InvalidEndpointUrl(&'static str),
    InsecurePlainHttp,
    BlockedHost,
    TooManyResourceAttributes,
    InvalidResourceAttributeKey(&'static str),
    ReservedResourceAttributeKey,
    SensitiveResourceAttributeKey,
    InvalidResourceAttributeValue(&'static str),
    UnsupportedProtocol(OtlpProtocol),
    UnsupportedSignal(&'static str),
    InvalidHeaders,
}

impl fmt::Display for OtlpConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingEndpoint => {
                write!(f, "OTLP export is enabled but endpoint_url is missing")
            }
            Self::NoSignalsEnabled => {
                write!(
                    f,
                    "OTLP export is enabled but no telemetry signals are enabled"
                )
            }
            Self::InvalidEndpointUrl(detail) => write!(f, "OTLP endpoint_url is invalid: {detail}"),
            Self::InsecurePlainHttp => write!(
                f,
                "OTLP endpoint_url uses plain http for a non-loopback host; use https or loopback"
            ),
            Self::BlockedHost => write!(
                f,
                "OTLP endpoint_url targets a blocked link-local, metadata, or unspecified host"
            ),
            Self::TooManyResourceAttributes => {
                write!(f, "OTLP resource_attributes exceeds maximum count")
            }
            Self::InvalidResourceAttributeKey(detail) => {
                write!(f, "OTLP resource attribute key is invalid: {detail}")
            }
            Self::ReservedResourceAttributeKey => {
                write!(f, "OTLP resource attribute key is reserved by the host")
            }
            Self::SensitiveResourceAttributeKey => write!(
                f,
                "OTLP resource attribute key appears to carry a secret or credential"
            ),
            Self::InvalidResourceAttributeValue(detail) => {
                write!(f, "OTLP resource attribute value is invalid: {detail}")
            }
            Self::UnsupportedProtocol(protocol) => write!(
                f,
                "OTLP protocol {protocol:?} is not supported by the built-in OTLP/HTTP JSON worker"
            ),
            Self::UnsupportedSignal(signal) => write!(
                f,
                "OTLP signal '{signal}' is not supported by the built-in OTLP/HTTP JSON worker"
            ),
            Self::InvalidHeaders => write!(f, "OTLP request headers are invalid"),
        }
    }
}

impl std::error::Error for OtlpConfigError {}

impl OtlpExportConfig {
    /// Returns whether telemetry export is explicitly enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Resolve and validate this configuration.
    ///
    /// Returns `Ok(None)` whenever `enabled == false` (strictly off by default, even if an
    /// endpoint URL is configured). When `enabled == true`, validates the endpoint URL,
    /// signal toggles, and resource attributes before returning `Ok(Some(...))`.
    pub fn resolve(&self) -> Result<Option<ValidatedOtlpExport>, OtlpConfigError> {
        if !self.enabled {
            return Ok(None);
        }
        let raw_endpoint = self
            .endpoint_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(OtlpConfigError::MissingEndpoint)?;
        if !self.signals.any_enabled() {
            return Err(OtlpConfigError::NoSignalsEnabled);
        }
        let (endpoint_url, loopback) = validate_endpoint_url(raw_endpoint)?;
        let resource_attributes = validate_resource_attributes(&self.resource_attributes)?;
        Ok(Some(ValidatedOtlpExport {
            endpoint_url,
            loopback,
            protocol: self.protocol,
            signals: self.signals,
            resource_attributes,
        }))
    }
}

/// Validate an OTLP collector endpoint URL and return `(normalized_base_url, is_loopback)`.
pub fn validate_endpoint_url(raw: &str) -> Result<(String, bool), OtlpConfigError> {
    if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "must not contain control characters",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(OtlpConfigError::MissingEndpoint);
    }
    if trimmed.len() > MAX_ENDPOINT_URL_LEN {
        return Err(OtlpConfigError::InvalidEndpointUrl("exceeds 512 bytes"));
    }
    if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "must not contain whitespace",
        ));
    }
    if has_raw_path_traversal(trimmed) {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "path traversal segments are forbidden",
        ));
    }
    let parsed = Url::parse(trimmed)
        .map_err(|_| OtlpConfigError::InvalidEndpointUrl("must be a valid http or https URL"))?;
    let plain_http = match parsed.scheme() {
        "https" => false,
        "http" => true,
        _ => {
            return Err(OtlpConfigError::InvalidEndpointUrl(
                "scheme must be https or loopback http",
            ));
        }
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "embedded credentials are forbidden",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "query string and fragment are forbidden",
        ));
    }
    if parsed.path().split('/').any(|seg| seg == "..") {
        return Err(OtlpConfigError::InvalidEndpointUrl(
            "path traversal segments are forbidden",
        ));
    }
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or(OtlpConfigError::InvalidEndpointUrl("host is required"))?;
    if is_blocked_host(host) {
        return Err(OtlpConfigError::BlockedHost);
    }
    let loopback = is_loopback_host(host);
    if plain_http && !loopback {
        return Err(OtlpConfigError::InsecurePlainHttp);
    }
    Ok((parsed.as_str().trim_end_matches('/').to_owned(), loopback))
}

fn has_raw_path_traversal(raw_url: &str) -> bool {
    let Some((_, after_scheme)) = raw_url.split_once("://") else {
        return false;
    };
    let Some((_, raw_path)) = after_scheme.split_once('/') else {
        return false;
    };
    let path_only = raw_path.split(['?', '#']).next().unwrap_or_default();
    let lower = path_only.to_ascii_lowercase();
    if lower.contains('\\')
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains("%25")
    {
        return true;
    }
    lower
        .split('/')
        .any(|seg| matches!(seg, ".." | "%2e%2e" | ".%2e" | "%2e."))
}

fn is_blocked_host(host: &str) -> bool {
    let bare = host.trim_matches(['[', ']']);
    let host_lower = bare.trim_end_matches('.').to_ascii_lowercase();
    if BLOCKED_METADATA_HOSTS.contains(&host_lower.as_str()) {
        return true;
    }
    let Ok(ip) = bare.parse::<IpAddr>() else {
        return false;
    };
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip == Ipv4Addr::new(100, 100, 100, 200)
        || ip == Ipv4Addr::new(168, 63, 129, 16)
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_blocked_v4(mapped);
    }
    let segs = ip.segments();
    // AWS IPv6 IMDS (`fd00:ec2::254`).
    if ip == Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254) {
        return true;
    }
    // Well-known NAT64 prefix (`64:ff9b::/96`) embeds IPv4 in the final 32 bits.
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2..6] == [0, 0, 0, 0] {
        let embedded = Ipv4Addr::from(((segs[6] as u32) << 16) | (segs[7] as u32));
        if is_blocked_v4(embedded) {
            return true;
        }
    }
    // 6to4 (`2002::/16`) embeds IPv4 in segments 1 and 2.
    if segs[0] == 0x2002 {
        let embedded = Ipv4Addr::from(((segs[1] as u32) << 16) | (segs[2] as u32));
        if is_blocked_v4(embedded) {
            return true;
        }
    }
    ip.is_unspecified() || ip.is_unicast_link_local() || ip.is_multicast()
}

/// Validate custom OTLP resource attributes, rejecting reserved keys, sensitive names, or secrets.
pub fn validate_resource_attributes(
    attributes: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, OtlpConfigError> {
    if attributes.len() > MAX_RESOURCE_ATTRIBUTES {
        return Err(OtlpConfigError::TooManyResourceAttributes);
    }
    let mut validated = BTreeMap::new();
    for (key, value) in attributes {
        validate_attribute_key(key)?;
        validate_attribute_value(value)?;
        validated.insert(key.clone(), value.clone());
    }
    Ok(validated)
}

/// Parse `key=value,key=value` custom resource attributes from an environment variable.
pub fn parse_resource_attributes_csv(
    raw: &str,
) -> Result<BTreeMap<String, String>, OtlpConfigError> {
    let mut attrs = BTreeMap::new();
    for pair in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (key, value) =
            pair.split_once('=')
                .ok_or(OtlpConfigError::InvalidResourceAttributeKey(
                    "expected key=value pairs",
                ))?;
        attrs.insert(key.trim().to_owned(), value.trim().to_owned());
    }
    validate_resource_attributes(&attrs)
}

fn validate_attribute_key(key: &str) -> Result<(), OtlpConfigError> {
    if key.is_empty() || key.len() > MAX_ATTRIBUTE_KEY_LEN {
        return Err(OtlpConfigError::InvalidResourceAttributeKey(
            "key must be 1..=64 bytes",
        ));
    }
    let bytes = key.as_bytes();
    if !bytes[0].is_ascii_lowercase() {
        return Err(OtlpConfigError::InvalidResourceAttributeKey(
            "key must start with a lowercase ASCII letter",
        ));
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(OtlpConfigError::InvalidResourceAttributeKey(
            "key may only contain lowercase ASCII letters, digits, '.', '_', or '-'",
        ));
    }
    if RESERVED_RESOURCE_KEYS.contains(&key) {
        return Err(OtlpConfigError::ReservedResourceAttributeKey);
    }
    let normalized: String = key
        .chars()
        .map(|c| if matches!(c, '.' | '-') { '_' } else { c })
        .collect();
    if SENSITIVE_KEY_TOKENS
        .iter()
        .any(|tok| normalized.contains(tok))
    {
        return Err(OtlpConfigError::SensitiveResourceAttributeKey);
    }
    Ok(())
}

fn validate_attribute_value(value: &str) -> Result<(), OtlpConfigError> {
    if value.is_empty() || value.len() > MAX_ATTRIBUTE_VALUE_LEN {
        return Err(OtlpConfigError::InvalidResourceAttributeValue(
            "value must be 1..=128 bytes",
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(OtlpConfigError::InvalidResourceAttributeValue(
            "value must not contain control characters",
        ));
    }
    if goat2_secret_redaction::redact_text(value) != value {
        return Err(OtlpConfigError::InvalidResourceAttributeValue(
            "value appears to contain a secret",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_otlp_export_config_is_strictly_off() {
        let cfg = OtlpExportConfig::default();
        assert!(!cfg.is_enabled());
        assert_eq!(cfg.endpoint_url, None);
        assert_eq!(cfg.protocol, OtlpProtocol::HttpJson);
        assert!(!cfg.signals.any_enabled());
        assert!(cfg.resource_attributes.is_empty());
        assert_eq!(cfg.resolve().unwrap(), None);

        let with_endpoint = OtlpExportConfig {
            endpoint_url: Some("https://user:hunter2@otel.example.com".to_owned()),
            signals: OtlpSignals::traces_and_metrics(),
            ..Default::default()
        };
        assert_eq!(with_endpoint.resolve().unwrap(), None);
        assert!(!format!("{with_endpoint:?}").contains("hunter2"));

        let from_json: OtlpExportConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(from_json.resolve().unwrap(), None);
    }

    #[test]
    fn enabled_config_validates_endpoints_signals_and_attributes() {
        let missing_endpoint = OtlpExportConfig {
            enabled: true,
            signals: OtlpSignals::traces_and_metrics(),
            ..Default::default()
        };
        assert_eq!(
            missing_endpoint.resolve().unwrap_err(),
            OtlpConfigError::MissingEndpoint
        );

        let no_signals = OtlpExportConfig {
            enabled: true,
            endpoint_url: Some("https://otel.example.com".to_owned()),
            ..Default::default()
        };
        assert_eq!(
            no_signals.resolve().unwrap_err(),
            OtlpConfigError::NoSignalsEnabled
        );

        let mut attrs = BTreeMap::new();
        attrs.insert("deployment.environment".to_owned(), "staging".to_owned());
        let valid = OtlpExportConfig {
            enabled: true,
            endpoint_url: Some("https://otel.example.com/collector/".to_owned()),
            protocol: OtlpProtocol::HttpJson,
            signals: OtlpSignals {
                traces: true,
                metrics: false,
                logs: false,
            },
            resource_attributes: attrs,
        };
        let resolved = valid.resolve().unwrap().unwrap();
        assert_eq!(resolved.endpoint_url, "https://otel.example.com/collector");
        assert!(!resolved.loopback);
        assert_eq!(
            resolved.signal_url("traces"),
            "https://otel.example.com/collector/v1/traces"
        );
        assert_eq!(
            resolved.resource_attributes.get("deployment.environment"),
            Some(&"staging".to_owned())
        );
    }

    #[test]
    fn rejects_unsafe_endpoint_urls_and_sensitive_attributes() {
        for (url, expected) in [
            (
                "http://otel.example.com:4318",
                OtlpConfigError::InsecurePlainHttp,
            ),
            (
                "http://192.168.1.5:4318",
                OtlpConfigError::InsecurePlainHttp,
            ),
            (
                "https://169.254.169.254/latest",
                OtlpConfigError::BlockedHost,
            ),
            ("https://0.0.0.0:4318", OtlpConfigError::BlockedHost),
            (
                "https://100.100.100.200/latest",
                OtlpConfigError::BlockedHost,
            ),
            ("https://168.63.129.16/", OtlpConfigError::BlockedHost),
            ("https://[fd00:ec2::254]/", OtlpConfigError::BlockedHost),
            (
                "https://[64:ff9b::169.254.169.254]/",
                OtlpConfigError::BlockedHost,
            ),
            ("https://[2002:a9fe:a9fe::1]/", OtlpConfigError::BlockedHost),
            (
                "https://metadata.google.internal/",
                OtlpConfigError::BlockedHost,
            ),
            (
                "http://[::ffff:169.254.169.254]:4318",
                OtlpConfigError::BlockedHost,
            ),
            (
                "https://user:hunter2@otel.example.com",
                OtlpConfigError::InvalidEndpointUrl("embedded credentials are forbidden"),
            ),
            (
                "https://otel.example.com?token=hunter2",
                OtlpConfigError::InvalidEndpointUrl("query string and fragment are forbidden"),
            ),
            (
                "file:///etc/passwd",
                OtlpConfigError::InvalidEndpointUrl("scheme must be https or loopback http"),
            ),
            (
                "https://otel.example.com/a/../b",
                OtlpConfigError::InvalidEndpointUrl("path traversal segments are forbidden"),
            ),
            (
                "https://otel.example.com/a/..%2fb",
                OtlpConfigError::InvalidEndpointUrl("path traversal segments are forbidden"),
            ),
            (
                "https://otel.example.com/a/%252e%252e/b",
                OtlpConfigError::InvalidEndpointUrl("path traversal segments are forbidden"),
            ),
        ] {
            let err = validate_endpoint_url(url).unwrap_err();
            assert_eq!(err, expected, "url={url}");
            assert!(!err.to_string().contains("hunter2"));
        }

        let mut reserved = BTreeMap::new();
        reserved.insert("service.name".to_owned(), "spoofed".to_owned());
        assert_eq!(
            validate_resource_attributes(&reserved).unwrap_err(),
            OtlpConfigError::ReservedResourceAttributeKey
        );

        for bad_key in [
            "auth.api_key",
            "x-api-key",
            "private-key",
            "api.key",
            "bearer.header",
            "session.id",
        ] {
            let mut sensitive = BTreeMap::new();
            sensitive.insert(bad_key.to_owned(), "benign".to_owned());
            assert_eq!(
                validate_resource_attributes(&sensitive).unwrap_err(),
                OtlpConfigError::SensitiveResourceAttributeKey,
                "key={bad_key}"
            );
        }

        let mut secret_val = BTreeMap::new();
        secret_val.insert(
            "deployment.environment".to_owned(),
            "sk-proj-ABCDEFGHIJKLMNOP1234567890".to_owned(),
        );
        assert!(matches!(
            validate_resource_attributes(&secret_val),
            Err(OtlpConfigError::InvalidResourceAttributeValue(_))
        ));
    }

    #[tokio::test]
    async fn runtime_exporter_honors_opt_in_signals_and_resource_attributes() {
        use crate::otlp;
        use axum::{Router, body::to_bytes, extract::Request, http::StatusCode, routing::any};
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::layer::SubscriberExt as _;

        assert!(
            otlp::Config::from_export_config(&OtlpExportConfig::default(), None)
                .unwrap()
                .is_none()
        );
        assert!(
            otlp::Config::parse(Some("https://169.254.169.254/latest"), None).is_err(),
            "env parse path must also block metadata hosts"
        );

        let hits: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let hits_clone = hits.clone();
        let app = Router::new().route(
            "/{*path}",
            any(move |req: Request| {
                let hits = hits_clone.clone();
                async move {
                    let path = req.uri().path().to_owned();
                    let body = to_bytes(req.into_body(), usize::MAX).await.unwrap();
                    hits.lock()
                        .unwrap()
                        .push((path, String::from_utf8_lossy(&body).into_owned()));
                    StatusCode::OK
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let mut attrs = BTreeMap::new();
        attrs.insert("deployment.environment".to_owned(), "ci".to_owned());

        let grpc_cfg = OtlpExportConfig {
            enabled: true,
            endpoint_url: Some(address.clone()),
            protocol: OtlpProtocol::Grpc,
            signals: OtlpSignals::traces_and_metrics(),
            resource_attributes: attrs.clone(),
        };
        assert_eq!(
            otlp::Config::from_export_config(&grpc_cfg, None).unwrap_err(),
            OtlpConfigError::UnsupportedProtocol(OtlpProtocol::Grpc)
        );

        let logs_only = OtlpExportConfig {
            enabled: true,
            endpoint_url: Some(address.clone()),
            protocol: OtlpProtocol::HttpJson,
            signals: OtlpSignals {
                traces: false,
                metrics: false,
                logs: true,
            },
            resource_attributes: attrs.clone(),
        };
        assert_eq!(
            otlp::Config::from_export_config(&logs_only, None).unwrap_err(),
            OtlpConfigError::UnsupportedSignal("logs")
        );

        let traces_only = OtlpExportConfig {
            enabled: true,
            endpoint_url: Some(address),
            protocol: OtlpProtocol::HttpJson,
            signals: OtlpSignals {
                traces: true,
                metrics: false,
                logs: false,
            },
            resource_attributes: attrs,
        };
        let cfg = otlp::Config::from_export_config(&traces_only, None)
            .unwrap()
            .unwrap();
        let (layer, worker) = otlp::exporter(cfg);
        let running = worker.spawn().unwrap();
        {
            let _on = tracing::subscriber::set_default(
                tracing_subscriber::registry().with(layer.filtered()),
            );
            let _span = tracing::info_span!(target: "goat2_host::test", "opt_in_span").entered();
        }
        running.shutdown().await;
        let recorded = hits.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, "/v1/traces");
        assert!(recorded[0].1.contains("deployment.environment"));
        assert!(recorded[0].1.contains("\"ci\""));
    }
}
