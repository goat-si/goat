use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{self, HeaderName, HeaderValue};
use zeroize::Zeroizing;

use crate::forge::credentials::CredentialIdentity;
use crate::forge::{DispatchFence, ForgeError};
use crate::secrets::SecretValue;

use super::quota::QuotaPriority;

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

    pub(super) fn as_reqwest(self) -> reqwest::Method {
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
    /// A pre-write refusal carries the fence's error. No request was sent.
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
    pub(super) name: HeaderName,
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

    pub(super) fn header_value(&self) -> Result<HeaderValue, ForgeHttpError> {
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

/// One request. Builder mistakes are kept and returned by [super::ForgeHttpClient::send].
pub struct ForgeRequest {
    pub(super) method: ForgeMethod,
    pub(super) url: url::Url,
    pub(super) auth: Option<ForgeAuth>,
    pub(super) headers: Vec<(HeaderName, HeaderValue)>,
    pub(super) body: Option<(Vec<u8>, &'static str)>,
    pub(super) scope: Option<String>,
    pub(super) conditional: bool,
    pub(super) priority: QuotaPriority,
    pub(super) invalid: bool,
    pub(super) manual_redirects: bool,
    pub(super) fence: Option<DispatchFence>,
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

    /// Quota and ETag keys include provider, origin, account, secret, configured generation and
    /// secret kind. Accounts sharing a secret still have separate caches.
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

    /// Return read redirects with `Location` instead of failing. Mutations are unaffected.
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
