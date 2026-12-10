//! The Bitbucket Cloud transport of v1 `BitbucketApi.request` (`packages/v1/source-control-bitbucket/src/server/BitbucketApi.ts`)
//! on `ForgeHttpClient`: the admitted credential only (Bearer access token, or Basic email:API token),
//! URLs on the configured API origin only, a pause per credential after a 429, and bodies cut at a
//! byte bound the way v1 cuts them (the text up to the bound, marked truncated).
//!
//! Like v1, a GET follows up to three redirects to the API origin (a renamed repository): the read
//! asks `ForgeHttpClient` for the 3xx ([ForgeRequest::manual_redirects]) and sends each hop itself,
//! fenced and with the credential derived again. One difference: v1 re-sent a write answered 307 or
//! 308; the native client never sends a mutation twice, so such a write is an unknown outcome.

use super::super::super::{ForgeAuth, ForgeHttpError, ForgeMethod, ForgeRequest, http::now_ms};
use super::super::v1_wire::{Admitted, HttpPool};
use super::rate::{RateLimits, retry_at_from_header};
use crate::forge::credentials::SecretKind;
use crate::secrets::SecretValue;

/// Bitbucket Cloud's API; Server and Data Center speak another API.
pub(super) const DEFAULT_API_BASE_URL: &str = "https://api.bitbucket.org/2.0";
pub(super) const DEFAULT_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// v1 `BitbucketApi.ts` `MAX_REDIRECTS`: same-origin hops a GET follows.
const MAX_REDIRECTS: usize = 3;

/// v1 `BitbucketApiError` and `BitbucketPullRequestApiError` kinds the provider tells apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ApiError {
    /// `BitbucketResponseError`: a non-2xx answer.
    Status { status: u16, retry_at: Option<u64> },
    /// `SourceControlRateLimitPausedError`.
    Paused { retry_at: u64 },
    /// Anything else: request, untrusted URL, decode or read failures.
    Failed,
    /// The dispatch fence refused the request before it left ([Admitted::before_send]).
    Fenced(crate::forge::ForgeError),
}

impl ApiError {
    /// v1 `bitbucketProviderFailure` followed by the adapter's `execute` mapping.
    pub(super) fn forge(self) -> crate::forge::ForgeError {
        use crate::forge::ForgeError;
        match self {
            Self::Fenced(error) => error,
            Self::Status { status: 401, .. } => ForgeError::Unavailable,
            Self::Paused { retry_at } => ForgeError::RateLimited {
                retry_at: Some(retry_at),
            },
            Self::Status {
                status: 429,
                retry_at,
            } => ForgeError::RateLimited { retry_at },
            Self::Status { status: 404, .. } => ForgeError::NotFound,
            _ => ForgeError::Transport,
        }
    }

    /// v1 `recoverRead`: a 429 or a pause still reaches the caller.
    pub(super) fn recoverable(self) -> bool {
        !matches!(
            self,
            Self::Paused { .. } | Self::Status { status: 429, .. } | Self::Fenced(_)
        )
    }
}

pub(super) type ApiResult<T> = Result<T, ApiError>;

/// A 2xx body as text, cut at the request's byte bound.
pub(super) struct Response {
    pub body: String,
    pub truncated: bool,
}

/// The admitted credential bound to the API origin (`bitbucket.ts` `bound`).
pub(super) struct Bound<'a> {
    pub credential: &'a Admitted,
    pub api_origin: String,
    pub field: SecretKind,
}

impl Bound<'_> {
    /// Both helpers' rate-limit scope: the full admitted identity and its value.
    pub(super) fn rate_key(&self) -> String {
        use sha2::{Digest, Sha256};
        let identity = self.credential.identity();
        let configured = identity
            .configured()
            .map(|(id, generation)| (id.as_str().to_owned(), generation));
        let material = serde_json::json!([
            identity.provider(),
            identity.origin(),
            identity.account(),
            identity.source_fingerprint(),
            configured,
            identity.secret_kind(),
            self.api_origin,
        ]);
        let mut hash = Sha256::new();
        hash.update(material.to_string().as_bytes());
        hash.update([0]);
        hash.update(self.credential.value().expose().as_bytes());
        format!("{:x}", hash.finalize())
    }

    fn header_safe(value: &str) -> bool {
        !value.is_empty() && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
    }

    /// v1 `currentCredential` + `withAuth`.
    pub(super) fn auth(&self) -> Option<ForgeAuth> {
        let value: &SecretValue = self.credential.value();
        match self.field {
            SecretKind::AccessToken => {
                Self::header_safe(value.expose()).then(|| ForgeAuth::bearer(value))
            }
            SecretKind::ApiToken => {
                let email = self.credential.account().unwrap_or("");
                (Self::header_safe(email) && Self::header_safe(value.expose()))
                    .then(|| ForgeAuth::basic(email, value))
            }
        }
    }
}

pub(super) struct Api {
    pub http: HttpPool,
    pub base_url: String,
    pub limits: RateLimits,
}

pub(super) fn origin_of(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.origin().ascii_serialization())
}

/// v1 `collectUint8StreamText`: the first `max` bytes as (lossy) UTF-8.
fn collect(body: Vec<u8>, max: usize) -> Response {
    let truncated = body.len() > max;
    let kept = if truncated { &body[..max] } else { &body[..] };
    Response {
        body: String::from_utf8_lossy(kept).into_owned(),
        truncated,
    }
}

impl Api {
    pub(super) fn api_origin(&self) -> Option<String> {
        origin_of(&self.base_url)
    }

    /// `trustedUrl`: a path below the API base, or an absolute URL on the API origin.
    fn trusted_url(&self, value: &str) -> Option<url::Url> {
        let url = if value.starts_with("http://") || value.starts_with("https://") {
            url::Url::parse(value).ok()?
        } else {
            if !value.starts_with('/') || value.starts_with("//") {
                return None;
            }
            url::Url::parse(&format!("{}{value}", self.base_url.trim_end_matches('/'))).ok()?
        };
        (url.username().is_empty()
            && url.password().is_none()
            && Some(url.origin().ascii_serialization()) == self.api_origin())
        .then_some(url)
    }

    /// One request through the shared pause, as v1 `request` did.
    pub(super) async fn request(
        &self,
        bound: &Bound<'_>,
        method: ForgeMethod,
        url: &str,
        body: Option<String>,
        max_bytes: usize,
    ) -> ApiResult<Response> {
        let base_ok = url::Url::parse(&self.base_url).ok().is_some_and(|base| {
            base.username().is_empty()
                && base.password().is_none()
                && matches!(base.scheme(), "http" | "https")
                && base.origin().ascii_serialization() == bound.api_origin
        });
        let auth = bound.auth().filter(|_| base_ok).ok_or(ApiError::Failed)?;
        let key = bound.rate_key();
        let now = now_ms();
        let lease = self
            .limits
            .check(&key, method != ForgeMethod::Get, now)
            .map_err(|retry_at| ApiError::Paused { retry_at })?;
        let outcome = self
            .send(&bound.api_origin, auth, method, url, body, max_bytes, bound)
            .await;
        match &outcome {
            Ok(_) => self.limits.record_success(&key, lease, now_ms()),
            Err(ApiError::Status {
                status: 429,
                retry_at,
            }) => {
                self.limits
                    .record_rate_limit(&key, lease, *retry_at, now_ms());
            }
            Err(_) => {}
        }
        outcome
    }

    #[allow(clippy::too_many_arguments)] // reason: one private call site, v1 request's own parameters.
    async fn send(
        &self,
        api_origin: &str,
        auth: ForgeAuth,
        method: ForgeMethod,
        url: &str,
        body: Option<String>,
        max_bytes: usize,
        bound: &Bound<'_>,
    ) -> ApiResult<Response> {
        let mut url = self.trusted_url(url).ok_or(ApiError::Failed)?;
        let client = self.http.client(api_origin).map_err(|_| ApiError::Failed)?;
        let mut redirects = 0;
        let mut first = Some(auth);
        loop {
            // The header value is zeroizing and not cloneable: each hop derives it again.
            let auth = match first.take() {
                Some(auth) => auth,
                None => bound.auth().ok_or(ApiError::Failed)?,
            };
            let mut request = ForgeRequest::new(method, url.clone())
                .auth(auth)
                .credential(bound.credential.identity())
                .header("accept", "*/*");
            if method == ForgeMethod::Get {
                // v1 `send` follows a GET's redirects itself, to the API origin only.
                request = request.manual_redirects();
            }
            if let Some(body) = &body {
                request = request.body(body.clone().into_bytes(), "application/json");
            }
            bound
                .credential
                .before_send(method)
                .map_err(ApiError::Fenced)?;
            // A redirected write is the client's UnknownOutcome (v1 re-sent a 307/308 write).
            let response = match client.send(request).await {
                Ok(response) => response,
                Err(ForgeHttpError::Fenced(error)) => {
                    bound.credential.not_sent(method);
                    return Err(ApiError::Fenced(error));
                }
                Err(_) => return Err(ApiError::Failed),
            };
            let status = response.status();
            if (200..300).contains(&status) {
                return Ok(collect(response.into_body(), max_bytes));
            }
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                // v1 refuses a Location off the API origin, or past MAX_REDIRECTS hops
                // (BitbucketUntrustedUrlError, which the adapter reports as transport).
                let next = response
                    .header("location")
                    .and_then(|location| url.join(location).ok())
                    .and_then(|next| self.trusted_url(next.as_str()));
                match next {
                    Some(next) if redirects < MAX_REDIRECTS => {
                        url = next;
                        redirects += 1;
                        continue;
                    }
                    _ => return Err(ApiError::Failed),
                }
            }
            let retry_at = retry_at_from_header(response.header("retry-after"), now_ms());
            return Err(ApiError::Status { status, retry_at });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_url_rejects_ambiguous_or_untrusted_inputs() {
        let api = Api {
            http: HttpPool::new(Default::default()),
            base_url: "https://api.bitbucket.org/2.0".into(),
            limits: RateLimits::default(),
        };
        for url in [
            "//evil.example/x",
            "x/y",
            "https://user:pw@api.bitbucket.org/2.0/x",
            "https://evil.example/x",
        ] {
            assert!(api.trusted_url(url).is_none(), "accepted {url}");
        }
        assert!(api.trusted_url("/repositories").is_some());
        assert!(
            api.trusted_url("https://api.bitbucket.org/2.0/repositories")
                .is_some()
        );
    }

    #[test]
    fn bodies_are_cut_like_v1() {
        let cut = collect(b"abcdef".to_vec(), 4);
        assert_eq!((cut.body.as_str(), cut.truncated), ("abcd", true));
        let whole = collect(b"abcd".to_vec(), 4);
        assert_eq!((whole.body.as_str(), whole.truncated), ("abcd", false));
    }

    #[test]
    fn provider_failures_map_like_the_helper() {
        use crate::forge::ForgeError;
        assert_eq!(
            ApiError::Status {
                status: 401,
                retry_at: None
            }
            .forge(),
            ForgeError::Unavailable
        );
        assert_eq!(
            ApiError::Status {
                status: 404,
                retry_at: None
            }
            .forge(),
            ForgeError::NotFound
        );
        assert_eq!(
            ApiError::Status {
                status: 403,
                retry_at: None
            }
            .forge(),
            ForgeError::Transport
        );
        assert_eq!(
            ApiError::Status {
                status: 429,
                retry_at: Some(9)
            }
            .forge(),
            ForgeError::RateLimited { retry_at: Some(9) }
        );
        assert_eq!(
            ApiError::Paused { retry_at: 5 }.forge(),
            ForgeError::RateLimited { retry_at: Some(5) }
        );
        assert!(!ApiError::Paused { retry_at: 5 }.recoverable());
        assert!(ApiError::Failed.recoverable());
    }
}
