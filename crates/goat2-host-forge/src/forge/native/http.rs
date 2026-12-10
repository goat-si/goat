//! The one HTTP client native forge providers use. It holds the transport rules by construction:
//!
//! 1. Redirects are never followed: a 3xx answer (other than a conditional 304) is an error, so a
//!    credential header never travels to a `Location` the provider chose.
//!    A read built with [ForgeRequest::manual_redirects] gets the 3xx back as a response instead;
//!    the client still never follows it, and a caller that does builds a new request itself.
//! 2. A mutation (`POST`, `PUT`, `PATCH`, `DELETE`) is sent at most once. A transport failure after
//!    the connection opened, a timeout, an unreadable answer, or any answer other than 2xx or 4xx
//!    (a redirect, a 5xx) is [ForgeHttpError::UnknownOutcome]; only a failure to connect (nothing
//!    was sent) is a plain [ForgeHttpError::Transport]. reqwest's own retry policy is turned off.
//! 3. `GET`/`HEAD` may retry a bounded number of times ([MAX_READ_RETRIES]) on transport failures
//!    and 500/502/503/504, and a conditional `GET` reuses its ETag: a `304 Not Modified` answer is
//!    served from the cache, keyed by the whole credential identity, the URL and the request's
//!    headers. A mutation under a credential drops that credential's cached reads, and a read that
//!    overlapped such a mutation neither publishes nor serves a cached body.
//! 4. With a [QuotaGuard] every attempt is admitted against the provider's quota: a 10% reserve
//!    for interactive requests and a canary that fails closed when the quota cannot be read.
//! 5. Secrets never reach `Debug`, `Display` or tracing: tokens live in [zeroize::Zeroizing]
//!    buffers, header values are marked sensitive, errors carry no strings, and request `Debug`
//!    shows no query, header value or body. Every request URL must stay on the client's origin.
//! 6. A request under a [DispatchFence] (its own, [ForgeRequest::fence], or the dispatch's ambient
//!    one, [fenced]) passes it right before every attempt and again inside the connector, once
//!    DNS, connect, proxy and TLS are done and before the request is written (`http/fence.rs`
//!    holds the exact remaining window). A fenced mutation always opens its own connection, so no
//!    pooled connection freed during that wait can carry it unchecked; a fenced read may reuse a
//!    pooled connection (a connection freed while it waited for a new one can carry it without the
//!    connector check) and so passes the fence again once answered, and its answer is dropped and
//!    never cached when the fence no longer holds. A refused fence is [ForgeHttpError::Fenced]:
//!    nothing was written, never an unknown outcome.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine as _;
use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use zeroize::Zeroizing;

use crate::forge::credentials::CredentialIdentity;
use crate::forge::{DispatchFence, ForgeError};
use crate::secrets::SecretValue;

mod conditional;
mod fence;
mod quota;

use conditional::{CachedRead, ConditionalCache};
pub use fence::fenced;
pub use quota::{
    DEFAULT_UNVERIFIED_COOLDOWN_MS, QuotaGuard, QuotaHeaders, QuotaPermit, QuotaPriority,
    QuotaSnapshot, ResetKind, reserve_floor,
};

/// The most extra attempts a read may make, whatever the configuration asks for.
pub const MAX_READ_RETRIES: u8 = 3;

/// Headers a caller may never set by hand: credentials go through [ForgeAuth] only.
const RESERVED_HEADERS: [&str; 6] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "private-token",
    "host",
    "if-none-match",
];

#[derive(Clone, Debug)]
pub struct ForgeHttpConfig {
    /// Whole-attempt deadline: connect, send and read the answer.
    pub timeout: Duration,
    pub connect_timeout: Duration,
    /// Extra attempts for a read, clamped to [MAX_READ_RETRIES]. Mutations never retry.
    pub read_retries: u8,
    /// Wait before retry `n` is `n * retry_backoff`.
    pub retry_backoff: Duration,
    pub max_body_bytes: usize,
    pub user_agent: String,
    /// ETag cache bounds, per client.
    pub conditional_entries: usize,
    pub conditional_bytes: usize,
    /// Use the system proxy settings (`HTTPS_PROXY` and friends).
    pub system_proxy: bool,
}

impl Default for ForgeHttpConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(10),
            read_retries: 2,
            retry_backoff: Duration::from_millis(500),
            max_body_bytes: 32 * 1024 * 1024,
            user_agent: "GOAT2".to_owned(),
            conditional_entries: 512,
            conditional_bytes: 16 * 1024 * 1024,
            system_proxy: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForgeMethod {
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
}

impl ForgeMethod {
    /// Reads may retry; everything else is a mutation sent at most once.
    pub fn is_read(self) -> bool {
        matches!(self, Self::Get | Self::Head)
    }

    fn as_reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Head => reqwest::Method::HEAD,
            Self::Post => reqwest::Method::POST,
            Self::Put => reqwest::Method::PUT,
            Self::Patch => reqwest::Method::PATCH,
            Self::Delete => reqwest::Method::DELETE,
        }
    }
}

/// Fixed, string-free failures: nothing here can carry a token, URL or body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ForgeHttpError {
    #[error("forge request refused: its URL leaves the client's origin")]
    CrossOrigin,
    #[error("invalid forge request")]
    InvalidRequest,
    #[error("forge answered with a redirect ({status}); redirects are never followed")]
    Redirected { status: u16 },
    #[error("forge authentication required")]
    Unauthorized,
    #[error("forge access forbidden")]
    Forbidden,
    #[error("forge resource not found")]
    NotFound,
    #[error("forge rate limit reached")]
    RateLimited { retry_at: Option<u64> },
    #[error("forge quota is being checked; retry shortly")]
    QuotaPending,
    #[error("forge quota could not be verified")]
    QuotaUnverified,
    #[error("forge request timed out")]
    Timeout,
    #[error("forge transport failed")]
    Transport,
    #[error("forge write outcome is unknown")]
    UnknownOutcome,
    #[error("forge answered HTTP {status}")]
    Status { status: u16 },
    #[error("forge answer is too large")]
    BodyTooLarge,
    #[error("forge answer could not be decoded")]
    Decode,
    /// The dispatch fence refused the request before it was written (the credential was rotated,
    /// revoked or the call invalidated): nothing left. Carries the fence's own error.
    #[error("forge request refused: its credential changed before it was sent")]
    Fenced(ForgeError),
}

impl From<ForgeHttpError> for ForgeError {
    fn from(error: ForgeHttpError) -> Self {
        match error {
            ForgeHttpError::CrossOrigin
            | ForgeHttpError::InvalidRequest
            | ForgeHttpError::Redirected { .. }
            | ForgeHttpError::Transport
            // The helper's `result_unknown` reaches the host as Transport too (helper/receive.rs);
            // a mutation caller treats any failure after dispatch as an unknown outcome.
            | ForgeHttpError::UnknownOutcome
            | ForgeHttpError::Decode
            | ForgeHttpError::Status { .. } => ForgeError::Transport,
            ForgeHttpError::Unauthorized => ForgeError::Unauthenticated,
            ForgeHttpError::Forbidden => ForgeError::Forbidden,
            ForgeHttpError::NotFound => ForgeError::NotFound,
            ForgeHttpError::RateLimited { retry_at } => ForgeError::RateLimited { retry_at },
            ForgeHttpError::QuotaPending => ForgeError::Busy,
            ForgeHttpError::QuotaUnverified => ForgeError::RateLimited { retry_at: None },
            ForgeHttpError::Timeout => ForgeError::Timeout,
            ForgeHttpError::BodyTooLarge => ForgeError::PayloadTooLarge,
            ForgeHttpError::Fenced(error) => error,
        }
    }
}

/// A credential header. The value is built in a zeroizing buffer and never printed.
pub struct ForgeAuth {
    name: HeaderName,
    value: Zeroizing<String>,
}

impl ForgeAuth {
    /// `Authorization: Bearer <token>`.
    pub fn bearer(token: &SecretValue) -> Self {
        Self::prefixed(header::AUTHORIZATION, "Bearer ", token.expose())
    }

    /// `Authorization: token <token>` (GitHub's classic form).
    pub fn token(token: &SecretValue) -> Self {
        Self::prefixed(header::AUTHORIZATION, "token ", token.expose())
    }

    /// `Authorization: Basic base64(user:secret)`.
    pub fn basic(user: &str, secret: &SecretValue) -> Self {
        let mut raw = Zeroizing::new(String::with_capacity(
            user.len() + 1 + secret.expose().len(),
        ));
        raw.push_str(user);
        raw.push(':');
        raw.push_str(secret.expose());
        let mut value = Zeroizing::new(String::with_capacity(6 + raw.len().div_ceil(3) * 4));
        value.push_str("Basic ");
        base64::engine::general_purpose::STANDARD.encode_string(raw.as_bytes(), &mut value);
        Self {
            name: header::AUTHORIZATION,
            value,
        }
    }

    /// A provider-specific header carrying the bare token, such as GitLab's `PRIVATE-TOKEN`.
    pub fn header(name: &'static str, token: &SecretValue) -> Self {
        Self::prefixed(HeaderName::from_static(name), "", token.expose())
    }

    fn prefixed(name: HeaderName, prefix: &str, token: &str) -> Self {
        let mut value = Zeroizing::new(String::with_capacity(prefix.len() + token.len()));
        value.push_str(prefix);
        value.push_str(token);
        Self { name, value }
    }

    fn header_value(&self) -> Result<HeaderValue, ForgeHttpError> {
        let mut value =
            HeaderValue::from_str(&self.value).map_err(|_| ForgeHttpError::InvalidRequest)?;
        value.set_sensitive(true);
        Ok(value)
    }

    #[cfg(test)]
    pub(crate) fn header_value_for_test(&self) -> HeaderValue {
        self.header_value().expect("valid test token")
    }
}

impl std::fmt::Debug for ForgeAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeAuth")
            .field("header", &self.name.as_str())
            .field("value", &"<redacted>")
            .finish()
    }
}

/// One request. Builder mistakes are kept and returned by [ForgeHttpClient::send].
pub struct ForgeRequest {
    method: ForgeMethod,
    url: url::Url,
    auth: Option<ForgeAuth>,
    headers: Vec<(HeaderName, HeaderValue)>,
    body: Option<(Vec<u8>, &'static str)>,
    scope: Option<String>,
    conditional: bool,
    priority: QuotaPriority,
    invalid: bool,
    manual_redirects: bool,
    fence: Option<DispatchFence>,
}

impl ForgeRequest {
    pub fn new(method: ForgeMethod, url: url::Url) -> Self {
        Self {
            method,
            url,
            auth: None,
            headers: Vec::new(),
            body: None,
            scope: None,
            conditional: false,
            priority: QuotaPriority::Background,
            invalid: false,
            manual_redirects: false,
            fence: None,
        }
    }
    pub fn get(url: url::Url) -> Self {
        Self::new(ForgeMethod::Get, url)
    }
    pub fn head(url: url::Url) -> Self {
        Self::new(ForgeMethod::Head, url)
    }
    pub fn post(url: url::Url) -> Self {
        Self::new(ForgeMethod::Post, url)
    }
    pub fn put(url: url::Url) -> Self {
        Self::new(ForgeMethod::Put, url)
    }
    pub fn patch(url: url::Url) -> Self {
        Self::new(ForgeMethod::Patch, url)
    }
    pub fn delete(url: url::Url) -> Self {
        Self::new(ForgeMethod::Delete, url)
    }

    pub fn method(&self) -> ForgeMethod {
        self.method
    }

    pub fn auth(mut self, auth: ForgeAuth) -> Self {
        self.auth = Some(auth);
        self
    }

    /// A plain header. Credential, cookie, host and conditional headers are refused here.
    pub fn header(mut self, name: &str, value: &str) -> Self {
        let lower = name.to_ascii_lowercase();
        match (
            HeaderName::from_bytes(lower.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            (Ok(name), Ok(value)) if !RESERVED_HEADERS.contains(&lower.as_str()) => {
                self.headers.push((name, value));
            }
            _ => self.invalid = true,
        }
        self
    }

    pub fn json<T: serde::Serialize>(mut self, value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(bytes) => self.body = Some((bytes, "application/json")),
            Err(_) => self.invalid = true,
        }
        self
    }

    pub fn body(mut self, bytes: Vec<u8>, content_type: &'static str) -> Self {
        self.body = Some((bytes, content_type));
        self
    }

    /// The credential this request runs under. Required for quota accounting and ETag reuse. The
    /// key covers the whole identity (provider, origin, account, secret, configured generation and
    /// secret kind), so two accounts that share a secret never share cached reads.
    pub fn credential(mut self, identity: &CredentialIdentity) -> Self {
        self.scope = Some(identity.watch_scope_key());
        self
    }

    #[cfg(test)]
    pub(crate) fn credential_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Reuse this GET's last ETag for the same credential scope and serve `304` from the cache.
    pub fn conditional(mut self) -> Self {
        self.conditional = true;
        self
    }

    /// The person is waiting on this request: it may spend the 10% quota reserve.
    pub fn interactive(mut self) -> Self {
        self.priority = QuotaPriority::Interactive;
        self
    }

    /// A read answers a 3xx as a response (with its `Location`) instead of
    /// [ForgeHttpError::Redirected]. Never applies to a mutation.
    pub fn manual_redirects(mut self) -> Self {
        self.manual_redirects = true;
        self
    }

    /// Send under `fence` (rule 6) even outside a fenced dispatch, e.g. from a spawned task.
    pub fn fence(mut self, fence: DispatchFence) -> Self {
        self.fence = Some(fence);
        self
    }
}

impl std::fmt::Debug for ForgeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeRequest")
            .field("method", &self.method)
            .field("origin", &self.url.origin().ascii_serialization())
            .field("path", &self.url.path())
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("auth", &self.auth.as_ref().map(|auth| auth.name.as_str()))
            .field(
                "body_bytes",
                &self.body.as_ref().map(|(body, _)| body.len()),
            )
            .field("conditional", &self.conditional)
            .field("priority", &self.priority)
            .field("fenced", &self.fence.is_some())
            .finish_non_exhaustive()
    }
}

/// A final answer: any 2xx or 4xx, a read's last 5xx, or a cached body for a `304`.
pub struct ForgeResponse {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
    from_cache: bool,
    attempts: u8,
}

impl ForgeResponse {
    pub fn status(&self) -> u16 {
        self.status
    }
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn into_body(self) -> Vec<u8> {
        self.body
    }
    /// True when a `304 Not Modified` answer was served from the ETag cache.
    pub fn from_cache(&self) -> bool {
        self.from_cache
    }
    /// How many attempts this answer took (1 unless a read retried).
    pub fn attempts(&self) -> u8 {
        self.attempts
    }
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, ForgeHttpError> {
        serde_json::from_slice(&self.body).map_err(|_| ForgeHttpError::Decode)
    }

    /// Map a non-2xx answer to its error. Callers that need a 4xx body read it before this.
    pub fn error_for_status(self) -> Result<Self, ForgeHttpError> {
        self.error_for_status_at(now_ms())
    }

    pub(crate) fn error_for_status_at(self, now_ms: u64) -> Result<Self, ForgeHttpError> {
        let rate_limited = || ForgeHttpError::RateLimited {
            retry_at: retry_at(&self.headers, now_ms),
        };
        match self.status {
            200..=299 => Ok(self),
            401 => Err(ForgeHttpError::Unauthorized),
            403 if exhausted(&self.headers) => Err(rate_limited()),
            403 => Err(ForgeHttpError::Forbidden),
            404 => Err(ForgeHttpError::NotFound),
            429 => Err(rate_limited()),
            status => Err(ForgeHttpError::Status { status }),
        }
    }
}

impl std::fmt::Debug for ForgeResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeResponse")
            .field("status", &self.status)
            .field("body_bytes", &self.body.len())
            .field("from_cache", &self.from_cache)
            .field("attempts", &self.attempts)
            .finish_non_exhaustive()
    }
}

/// A 403 is a rate limit when the provider says so: `Retry-After` or an exhausted remaining count.
fn exhausted(headers: &HeaderMap) -> bool {
    headers.contains_key(header::RETRY_AFTER)
        || ["x-ratelimit-remaining", "ratelimit-remaining"]
            .iter()
            .any(|name| headers.get(*name).and_then(|v| v.to_str().ok()) == Some("0"))
}

pub(crate) fn retry_after_value(value: &str, now_ms: u64) -> Option<u64> {
    let value = value.trim();
    let ceiling = now_ms.saturating_add(300_000);
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = value.bytes().fold(0u64, |n, byte| {
            n.saturating_mul(10).saturating_add(u64::from(byte - b'0'))
        });
        return Some(
            now_ms
                .saturating_add(seconds.saturating_mul(1000))
                .min(ceiling),
        );
    }
    let at = chrono::DateTime::parse_from_rfc2822(value)
        .ok()?
        .timestamp_millis();
    Some(u64::try_from(at).unwrap_or(0).clamp(now_ms, ceiling))
}

/// When to retry, in epoch milliseconds: `Retry-After` seconds or date, else a reset header.
fn retry_at(headers: &HeaderMap, now_ms: u64) -> Option<u64> {
    let seconds = |name: &str| -> Option<u64> {
        headers.get(name)?.to_str().ok()?.trim().parse::<u64>().ok()
    };
    if let Some(after) = headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| retry_after_value(v, now_ms))
    {
        return Some(after);
    }
    ["x-ratelimit-reset", "ratelimit-reset"]
        .iter()
        .find_map(|name| seconds(name))
        .map(|reset| reset.saturating_mul(1000))
        .filter(|at| *at > now_ms)
        .map(|at| at.min(now_ms.saturating_add(300_000)))
}

#[cfg(test)]
mod retry_after_tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn retry_after_date_and_all_delays_are_bounded() {
        let now = 1_000;
        let mut headers = HeaderMap::new();
        for (name, value, expected) in [
            ("retry-after", "Thu, 01 Jan 1970 00:02:01 GMT", 121_000),
            ("retry-after", "Thu, 01 Jan 1970 00:00:00 GMT", now),
            ("retry-after", "99999", now + 300_000),
            (
                "retry-after",
                "Thu, 01 Jan 2099 00:00:00 GMT",
                now + 300_000,
            ),
            ("x-ratelimit-reset", "99999", now + 300_000),
        ] {
            headers.clear();
            headers.insert(name, HeaderValue::from_str(value).unwrap());
            assert_eq!(retry_at(&headers, now), Some(expected), "{name}: {value}");
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The cache key of a conditional read: its URL and every plain request header (they can select
/// the representation, such as `Accept`). The credential scope is a separate part of the key.
fn conditional_key(request: &ForgeRequest) -> String {
    let mut headers: Vec<(&str, &[u8])> = request
        .headers
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_bytes()))
        .collect();
    headers.sort();
    let mut key = request.url.as_str().to_owned();
    for (name, value) in headers {
        key.push('\n');
        key.push_str(name);
        key.push(':');
        key.push_str(&String::from_utf8_lossy(value));
    }
    key
}

/// Drops a credential's cached reads again when its mutation finishes, however it finishes. A
/// mutation sent without a credential scope drops every cached read.
struct InvalidateOnDrop<'a> {
    etags: &'a Mutex<ConditionalCache>,
    scope: Option<&'a str>,
}

impl InvalidateOnDrop<'_> {
    fn invalidate(&self) {
        let mut cache = self
            .etags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match self.scope {
            Some(scope) => cache.invalidate_scope(scope),
            None => cache.invalidate_all(),
        }
    }
}

impl Drop for InvalidateOnDrop<'_> {
    fn drop(&mut self) {
        self.invalidate();
    }
}

/// A client bound to one origin (`scheme://host[:port]`). Cheap to clone; clones share the
/// connection pool, the ETag cache and the quota guard.
#[derive(Clone)]
pub struct ForgeHttpClient {
    origin: String,
    client: reqwest::Client,
    /// No idle pool: a fenced mutation opens its own connection, so the connector's fence check
    /// is the last wait before it is written (rule 6).
    unpooled: reqwest::Client,
    config: Arc<ForgeHttpConfig>,
    etags: Arc<Mutex<ConditionalCache>>,
    quota: Option<Arc<QuotaGuard>>,
}

impl std::fmt::Debug for ForgeHttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgeHttpClient")
            .field("origin", &self.origin)
            .field("quota", &self.quota.as_ref().map(|guard| guard.headers()))
            .finish_non_exhaustive()
    }
}

impl ForgeHttpClient {
    /// `origin` must be an `http`/`https` origin with no user, path, query or fragment.
    pub fn new(origin: &str, config: ForgeHttpConfig) -> Result<Self, ForgeHttpError> {
        Self::build(origin, config, |builder| builder)
    }

    /// Tests: resolve names with `resolver` (e.g. one that waits) instead of the system resolver.
    #[cfg(test)]
    pub(crate) fn with_resolver<R: reqwest::dns::Resolve + 'static>(
        origin: &str,
        config: ForgeHttpConfig,
        resolver: Arc<R>,
    ) -> Result<Self, ForgeHttpError> {
        Self::build(origin, config, move |builder| {
            builder.dns_resolver(resolver.clone())
        })
    }

    fn build(
        origin: &str,
        config: ForgeHttpConfig,
        customize: impl Fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<Self, ForgeHttpError> {
        let parsed = url::Url::parse(origin).map_err(|_| ForgeHttpError::InvalidRequest)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none_or(str::is_empty)
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.path() != "/"
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        let client = |pooled: bool| {
            let mut builder = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .referer(false)
                .connect_timeout(config.connect_timeout)
                .timeout(config.timeout)
                .user_agent(config.user_agent.clone())
                .connector_layer(fence::FenceLayer);
            if !pooled {
                builder = builder.pool_max_idle_per_host(0);
            }
            if !config.system_proxy {
                builder = builder.no_proxy();
            }
            customize(builder)
                .build()
                .map_err(|_| ForgeHttpError::Transport)
        };
        Ok(Self {
            origin: parsed.origin().ascii_serialization(),
            client: client(true)?,
            unpooled: client(false)?,
            etags: Arc::new(Mutex::new(ConditionalCache::new(
                config.conditional_entries,
                config.conditional_bytes,
            ))),
            config: Arc::new(config),
            quota: None,
        })
    }

    /// Admit every attempt through `guard`. Requests then need a credential scope.
    pub fn with_quota(mut self, guard: Arc<QuotaGuard>) -> Self {
        self.quota = Some(guard);
        self
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn quota(&self) -> Option<&Arc<QuotaGuard>> {
        self.quota.as_ref()
    }

    /// A URL on this origin from an absolute path (with optional query). `//host` is refused.
    pub fn url(&self, path_and_query: &str) -> Result<url::Url, ForgeHttpError> {
        if !path_and_query.starts_with('/')
            || path_and_query.starts_with("//")
            || path_and_query.contains(['#', '\\'])
            || path_and_query.chars().any(char::is_control)
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        let url = url::Url::parse(&format!("{}{path_and_query}", self.origin))
            .map_err(|_| ForgeHttpError::InvalidRequest)?;
        self.check_url(&url)?;
        Ok(url)
    }

    fn check_url(&self, url: &url::Url) -> Result<(), ForgeHttpError> {
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return Err(ForgeHttpError::InvalidRequest);
        }
        if url.origin().ascii_serialization() != self.origin {
            return Err(ForgeHttpError::CrossOrigin);
        }
        Ok(())
    }

    /// Send under the rules in the module docs.
    pub async fn send(&self, request: ForgeRequest) -> Result<ForgeResponse, ForgeHttpError> {
        if request.invalid
            || (request.conditional
                && (request.method != ForgeMethod::Get || request.scope.is_none()))
            || (self.quota.is_some() && request.scope.is_none())
        {
            return Err(ForgeHttpError::InvalidRequest);
        }
        self.check_url(&request.url)?;
        let auth = request
            .auth
            .as_ref()
            .map(ForgeAuth::header_value)
            .transpose()?;
        let mutation = !request.method.is_read();
        let fence = request.fence.clone().or_else(fence::ambient);
        let transport = if fence.is_some() && mutation {
            &self.unpooled
        } else {
            &self.client
        };
        // A mutation makes every cached read of its credential suspect, before and after it runs.
        let _invalidate = mutation.then(|| {
            let guard = InvalidateOnDrop {
                etags: &self.etags,
                scope: request.scope.as_deref(),
            };
            guard.invalidate();
            guard
        });
        let cache_key = conditional_key(&request);
        let mut max_attempts = if mutation {
            1
        } else {
            1 + self.config.read_retries.min(MAX_READ_RETRIES)
        };
        let mut unconditional = false;
        let mut attempt = 0;
        while attempt < max_attempts {
            attempt += 1;
            let last = attempt == max_attempts;
            let permit = match (&self.quota, &request.scope) {
                (Some(guard), Some(scope)) => {
                    Some(guard.admit(scope, request.priority, now_ms())?)
                }
                _ => None,
            };
            let (cached, generation) = match (&request.scope, request.conditional) {
                (Some(scope), true) => {
                    let cache = self.etag_cache();
                    let cached = (!unconditional)
                        .then(|| cache.get(scope, &cache_key))
                        .flatten();
                    (cached, cache.generation(scope))
                }
                _ => (None, 0),
            };
            let mut builder = transport.request(request.method.as_reqwest(), request.url.clone());
            if let Some(value) = &auth
                && let Some(auth) = &request.auth
            {
                builder = builder.header(auth.name.clone(), value.clone());
            }
            for (name, value) in &request.headers {
                builder = builder.header(name.clone(), value.clone());
            }
            if let Some(cached) = &cached
                && let Ok(etag) = HeaderValue::from_str(&cached.etag)
            {
                builder = builder.header(header::IF_NONE_MATCH, etag);
            }
            if let Some((body, content_type)) = &request.body {
                builder = builder
                    .header(header::CONTENT_TYPE, *content_type)
                    .body(body.clone());
            }
            // The request is fully built: nothing awaits between this check and the send, and the
            // connector checks again once the connection is up.
            let sent = match &fence {
                Some(fence) => {
                    fence.run(|| ()).map_err(ForgeHttpError::Fenced)?;
                    fenced(fence.clone(), builder.send()).await
                }
                None => builder.send().await,
            };
            let response = match sent {
                Ok(response) => response,
                Err(error) => {
                    drop(permit);
                    // The connector dropped the new connection unused: nothing was written.
                    if let Some(kind) = fence::refused(&error) {
                        return Err(ForgeHttpError::Fenced(kind));
                    }
                    if !mutation
                        && let Some(fence) = &fence
                        && let Err(kind) = fence.run(|| ())
                    {
                        return Err(ForgeHttpError::Fenced(kind));
                    }
                    if mutation {
                        // Only a failed connect proves nothing was sent.
                        return Err(if error.is_connect() && !error.is_timeout() {
                            ForgeHttpError::Transport
                        } else {
                            ForgeHttpError::UnknownOutcome
                        });
                    }
                    if last {
                        return Err(if error.is_timeout() {
                            ForgeHttpError::Timeout
                        } else {
                            ForgeHttpError::Transport
                        });
                    }
                    self.backoff(attempt).await;
                    continue;
                }
            };
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            if let Some(permit) = permit {
                permit.observe(&headers, now_ms());
            }
            if mutation && !(200..300).contains(&status) && !(400..500).contains(&status) {
                // A redirect, a 5xx or anything else after the write left: it may have been applied.
                return Err(ForgeHttpError::UnknownOutcome);
            }
            if (300..400).contains(&status) && status != 304 && !request.manual_redirects {
                return Err(ForgeHttpError::Redirected { status });
            }
            let body = if request.method == ForgeMethod::Head {
                Ok(Vec::new())
            } else {
                read_body(response, self.config.max_body_bytes).await
            };
            let body = match body {
                Ok(body) => body,
                // The write was answered but the answer is unreadable: its outcome is unknown.
                Err(_) if mutation => return Err(ForgeHttpError::UnknownOutcome),
                Err(ForgeHttpError::BodyTooLarge) => return Err(ForgeHttpError::BodyTooLarge),
                Err(error) if last => return Err(error),
                Err(_) => {
                    self.backoff(attempt).await;
                    continue;
                }
            };
            // A read answered after its credential changed may have left on a pooled connection
            // the connector never saw: drop the answer, cache nothing (rule 6).
            if !mutation
                && let Some(fence) = &fence
                && let Err(kind) = fence.run(|| ())
            {
                return Err(ForgeHttpError::Fenced(kind));
            }
            if !mutation && matches!(status, 500 | 502 | 503 | 504) && !last {
                self.backoff(attempt).await;
                continue;
            }
            if status == 304 {
                let Some(cached) = cached else {
                    // A 304 to a request that carried no ETag is not a valid answer.
                    return Err(ForgeHttpError::Status { status });
                };
                let current = request
                    .scope
                    .as_ref()
                    .is_some_and(|scope| self.etag_cache().generation(scope) == generation);
                if !current {
                    // A write invalidated this credential's reads while the request was out: read
                    // again without the old ETag (once, beyond the retry budget).
                    if !unconditional {
                        unconditional = true;
                        max_attempts += 1;
                        continue;
                    }
                    return Err(ForgeHttpError::Status { status });
                }
                return Ok(ForgeResponse {
                    status: cached.status,
                    headers,
                    body: cached.body,
                    from_cache: true,
                    attempts: attempt,
                });
            }
            if request.conditional
                && let Some(scope) = &request.scope
            {
                let etag = headers
                    .get(header::ETAG)
                    .and_then(|value| value.to_str().ok());
                let mut cache = self.etag_cache();
                match etag {
                    Some(etag) if status == 200 => cache.put_if_current(
                        scope,
                        &cache_key,
                        generation,
                        CachedRead {
                            etag: etag.to_owned(),
                            status,
                            body: body.clone(),
                        },
                    ),
                    _ => cache.remove(scope, &cache_key),
                }
            }
            return Ok(ForgeResponse {
                status,
                headers,
                body,
                from_cache: false,
                attempts: attempt,
            });
        }
        Err(ForgeHttpError::Transport)
    }

    /// Cached ETag entries (tests and diagnostics).
    pub fn conditional_entries(&self) -> usize {
        self.etag_cache().len()
    }

    fn etag_cache(&self) -> std::sync::MutexGuard<'_, ConditionalCache> {
        self.etags
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn backoff(&self, attempt: u8) {
        let wait = self.config.retry_backoff.saturating_mul(u32::from(attempt));
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

async fn read_body(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ForgeHttpError> {
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(ForgeHttpError::BodyTooLarge);
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > max {
                    return Err(ForgeHttpError::BodyTooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(error) if error.is_timeout() => return Err(ForgeHttpError::Timeout),
            Err(_) => return Err(ForgeHttpError::Transport),
        }
    }
}
