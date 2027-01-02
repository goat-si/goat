//! Where to export to, from the opt-in environment variables or [`OtlpExportConfig`].

use std::collections::BTreeMap;
use std::fmt;

use goat2_host_kit::primitives::hex_nibble;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName, HeaderValue};

use crate::otlp_config::{
    OtlpConfigError, OtlpExportConfig, OtlpProtocol, OtlpSignals, parse_resource_attributes_csv,
    validate_endpoint_url,
};

/// The collector's base URL, for example `http://127.0.0.1:4318`. `/v1/traces` and `/v1/metrics` are added to it.
pub const ENDPOINT_ENV: &str = "GOAT2_OTLP_ENDPOINT";
/// Request headers as `name=value,name=value`, values percent-encoded.
pub const HEADERS_ENV: &str = "GOAT2_OTLP_HEADERS";
/// Optional wire protocol override (`http/json`).
pub const PROTOCOL_ENV: &str = "GOAT2_OTLP_PROTOCOL";
/// Optional comma-separated signal allowlist (`traces`, `metrics`).
pub const SIGNALS_ENV: &str = "GOAT2_OTLP_SIGNALS";
/// Optional comma-separated `key=value` custom resource attributes.
pub const RESOURCE_ATTRIBUTES_ENV: &str = "GOAT2_OTLP_RESOURCE_ATTRIBUTES";

/// Why the variables cannot be used. Says which one, never its value: both can hold a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Endpoint,
    PlainHttp,
    Headers,
    ExportControls,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Endpoint => write!(
                f,
                "{ENDPOINT_ENV} is not an http or https address without user name, password, query and fragment"
            ),
            Self::PlainHttp => write!(
                f,
                "{ENDPOINT_ENV} uses http for another machine; use https, or a collector on this machine"
            ),
            Self::Headers => write!(
                f,
                "{HEADERS_ENV} is not a list of name=value pairs a request can carry"
            ),
            Self::ExportControls => write!(
                f,
                "{ENDPOINT_ENV} optional export controls ({PROTOCOL_ENV}, {SIGNALS_ENV}, or {RESOURCE_ATTRIBUTES_ENV}) are invalid"
            ),
        }
    }
}

/// A checked collector address with its headers, signal toggles, and resource attributes.
#[derive(Clone)]
pub struct Config {
    base: String,
    pub(super) headers: HeaderMap,
    /// The collector runs on this machine, so no proxy is asked.
    pub(super) loopback: bool,
    pub(super) signals: OtlpSignals,
    pub(super) resource_attributes: BTreeMap<String, String>,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("loopback", &self.loopback)
            .field("headers", &self.headers.len())
            .field("signals", &self.signals)
            .field("resource_attributes", &self.resource_attributes.len())
            .finish_non_exhaustive()
    }
}

impl Config {
    /// None when no endpoint is given: export is off.
    pub fn parse(
        endpoint: Option<&str>,
        headers: Option<&str>,
    ) -> Result<Option<Self>, ConfigError> {
        let Some(endpoint) = endpoint.map(str::trim).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let (base, loopback) = validate_endpoint_url(endpoint).map_err(map_endpoint_error)?;
        Ok(Some(Self {
            base,
            headers: parse_headers(headers.unwrap_or_default()).ok_or(ConfigError::Headers)?,
            loopback,
            signals: OtlpSignals::traces_and_metrics(),
            resource_attributes: BTreeMap::new(),
        }))
    }

    /// Build a runtime worker config from a strictly-opt-in [`OtlpExportConfig`].
    /// Returns `Ok(None)` when `cfg.enabled` is `false`.
    pub fn from_export_config(
        cfg: &OtlpExportConfig,
        headers: Option<&str>,
    ) -> Result<Option<Self>, OtlpConfigError> {
        let Some(validated) = cfg.resolve()? else {
            return Ok(None);
        };
        if !validated.protocol.is_supported_by_host_worker() {
            return Err(OtlpConfigError::UnsupportedProtocol(validated.protocol));
        }
        if validated.signals.logs || !validated.signals.any_worker_signal_enabled() {
            return Err(OtlpConfigError::UnsupportedSignal("logs"));
        }
        let parsed_headers =
            parse_headers(headers.unwrap_or_default()).ok_or(OtlpConfigError::InvalidHeaders)?;
        Ok(Some(Self {
            base: validated.endpoint_url,
            headers: parsed_headers,
            loopback: validated.loopback,
            signals: validated.signals,
            resource_attributes: validated.resource_attributes,
        }))
    }

    pub fn signals(&self) -> OtlpSignals {
        self.signals
    }

    pub fn resource_attributes(&self) -> &BTreeMap<String, String> {
        &self.resource_attributes
    }

    pub(super) fn url(&self, signal: &str) -> String {
        format!("{}/v1/{signal}", self.base)
    }
}

fn map_endpoint_error(err: OtlpConfigError) -> ConfigError {
    match err {
        OtlpConfigError::InsecurePlainHttp => ConfigError::PlainHttp,
        OtlpConfigError::InvalidHeaders => ConfigError::Headers,
        OtlpConfigError::UnsupportedProtocol(_)
        | OtlpConfigError::UnsupportedSignal(_)
        | OtlpConfigError::NoSignalsEnabled
        | OtlpConfigError::TooManyResourceAttributes
        | OtlpConfigError::InvalidResourceAttributeKey(_)
        | OtlpConfigError::ReservedResourceAttributeKey
        | OtlpConfigError::SensitiveResourceAttributeKey
        | OtlpConfigError::InvalidResourceAttributeValue(_) => ConfigError::ExportControls,
        OtlpConfigError::MissingEndpoint
        | OtlpConfigError::InvalidEndpointUrl(_)
        | OtlpConfigError::BlockedHost => ConfigError::Endpoint,
    }
}

fn parse_headers(text: &str) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for pair in text
        .split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
    {
        let (name, value) = pair.split_once('=')?;
        let name = HeaderName::from_bytes(name.trim().as_bytes()).ok()?;
        if [CONTENT_TYPE, CONTENT_LENGTH, HOST].contains(&name) {
            return None;
        }
        let mut value = HeaderValue::from_bytes(&percent_decoded(value.trim())?).ok()?;
        value.set_sensitive(true);
        headers.append(name, value);
    }
    Some(headers)
}

fn percent_decoded(text: &str) -> Option<Vec<u8>> {
    let mut bytes = text.bytes();
    let mut decoded = Vec::with_capacity(text.len());
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'%' {
            (hex_nibble(bytes.next()?)? << 4) | hex_nibble(bytes.next()?)?
        } else {
            byte
        });
    }
    Some(decoded)
}

/// Reads the opt-in OTLP variables and takes them out of this process's environment, so nothing the
/// host starts inherits the collector's credentials. Call once in `main`, after service.env is
/// applied and before any thread starts.
pub fn take_env() -> Result<Option<Config>, ConfigError> {
    let read = |name| std::env::var_os(name).map(std::ffi::OsString::into_string);
    let (endpoint, headers, protocol, signals, resource_attrs) = (
        read(ENDPOINT_ENV),
        read(HEADERS_ENV),
        read(PROTOCOL_ENV),
        read(SIGNALS_ENV),
        read(RESOURCE_ATTRIBUTES_ENV),
    );
    // SAFETY: the caller has not started any threads.
    unsafe {
        std::env::remove_var(ENDPOINT_ENV);
        std::env::remove_var(HEADERS_ENV);
        std::env::remove_var(PROTOCOL_ENV);
        std::env::remove_var(SIGNALS_ENV);
        std::env::remove_var(RESOURCE_ATTRIBUTES_ENV);
    }
    let endpoint = endpoint.transpose().map_err(|_| ConfigError::Endpoint)?;
    let headers = headers.transpose().map_err(|_| ConfigError::Headers)?;
    let protocol = protocol
        .transpose()
        .map_err(|_| ConfigError::ExportControls)?;
    let signals = signals
        .transpose()
        .map_err(|_| ConfigError::ExportControls)?;
    let resource_attrs = resource_attrs
        .transpose()
        .map_err(|_| ConfigError::ExportControls)?;

    let Some(endpoint_value) = endpoint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let protocol = match protocol.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => OtlpProtocol::parse_name(raw).ok_or(ConfigError::ExportControls)?,
        None => OtlpProtocol::HttpJson,
    };
    let signals = match signals.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => OtlpSignals::parse_csv(raw).ok_or(ConfigError::ExportControls)?,
        None => OtlpSignals::traces_and_metrics(),
    };
    let resource_attributes = match resource_attrs
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => parse_resource_attributes_csv(raw).map_err(map_endpoint_error)?,
        None => BTreeMap::new(),
    };
    let export_cfg = OtlpExportConfig {
        enabled: true,
        endpoint_url: Some(endpoint_value.to_owned()),
        protocol,
        signals,
        resource_attributes,
    };
    Config::from_export_config(&export_cfg, headers.as_deref()).map_err(map_endpoint_error)
}
