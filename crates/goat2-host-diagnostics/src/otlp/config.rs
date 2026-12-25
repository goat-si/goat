//! Where to export to, from the two environment variables.

use std::fmt;
use std::net::IpAddr;

use reqwest::Url;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName, HeaderValue};

/// The collector's base URL, for example `http://127.0.0.1:4318`. `/v1/traces` and `/v1/metrics` are added to it.
pub const ENDPOINT_ENV: &str = "GOAT2_OTLP_ENDPOINT";
/// Request headers as `name=value,name=value`, values percent-encoded.
pub const HEADERS_ENV: &str = "GOAT2_OTLP_HEADERS";

/// Why the variables cannot be used. Says which one, never its value: both can hold a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigError {
    Endpoint,
    PlainHttp,
    Headers,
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
        }
    }
}

/// A checked collector address with its headers.
#[derive(Clone)]
pub struct Config {
    base: String,
    pub(super) headers: HeaderMap,
    /// The collector runs on this machine, so no proxy is asked.
    pub(super) loopback: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("loopback", &self.loopback)
            .field("headers", &self.headers.len())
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
        let url = Url::parse(endpoint).map_err(|_| ConfigError::Endpoint)?;
        let plain = match url.scheme() {
            "https" => false,
            "http" => true,
            _ => return Err(ConfigError::Endpoint),
        };
        let extra = !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some();
        let host = url.host_str().filter(|host| !host.is_empty() && !extra);
        let loopback = is_loopback(host.ok_or(ConfigError::Endpoint)?);
        if plain && !loopback {
            return Err(ConfigError::PlainHttp);
        }
        Ok(Some(Self {
            base: url.as_str().trim_end_matches('/').to_owned(),
            headers: parse_headers(headers.unwrap_or_default()).ok_or(ConfigError::Headers)?,
            loopback,
        }))
    }

    pub(super) fn url(&self, signal: &str) -> String {
        format!("{}/v1/{signal}", self.base)
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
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
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            u8::try_from(digit()? * 16 + digit()?).ok()?
        } else {
            byte
        });
    }
    Some(decoded)
}

/// Reads both variables and takes them out of this process's environment, so nothing the host starts inherits the
/// collector's credentials. Call once in `main`, after service.env is applied and before any thread starts.
pub fn take_env() -> Result<Option<Config>, ConfigError> {
    let read = |name| std::env::var_os(name).map(std::ffi::OsString::into_string);
    let (endpoint, headers) = (read(ENDPOINT_ENV), read(HEADERS_ENV));
    // SAFETY: the caller has not started any threads.
    unsafe {
        std::env::remove_var(ENDPOINT_ENV);
        std::env::remove_var(HEADERS_ENV);
    }
    let endpoint = endpoint.transpose().map_err(|_| ConfigError::Endpoint)?;
    let headers = headers.transpose().map_err(|_| ConfigError::Headers)?;
    Config::parse(endpoint.as_deref(), headers.as_deref())
}
