//! GOAT's own requests to a provider: https to its fixed hosts, over a connection pinned to checked addresses, without a
//! proxy or a redirect. A provider's program (`devin`, `grok`, `codex`, `agy`) opens its own connections and is not covered.

use std::net::SocketAddr;
use std::time::Duration;

use goat2_contracts::CloudAgentProviderIdKnown;
use goat2_host_kit::channel_ssrf::validate_resolved_addrs;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use tokio::time::Instant;
use url::Url;

use super::urls::{UrlRefusal, api_url};
use crate::drivers::DriverError;

/// The largest JSON answer a driver reads.
const MAX_JSON: usize = 4 * 1024 * 1024;
/// How much of a refusal is read. The dispatcher shortens it after redaction, so a credential is never cut in half first.
const MAX_ERROR_TEXT: usize = 64 * 1024;

/// An address on the provider's list, and the public addresses its host has now. Connect only to these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedTarget {
    pub url: Url,
    pub host: String,
    pub addrs: Vec<SocketAddr>,
}

fn pinned(url: Url, addrs: Vec<SocketAddr>) -> Result<PinnedTarget, UrlRefusal> {
    // One address that is not public refuses the name: a resolver that mixes them is not to be trusted.
    validate_resolved_addrs(&addrs).map_err(|_| UrlRefusal::Address)?;
    let host = url.host_str().ok_or(UrlRefusal::Host)?.to_owned();
    Ok(PinnedTarget { url, host, addrs })
}

/// Checks an address and resolves its host once. A driver that opens its own connection (WebSocket, gRPC) starts here too.
pub async fn pin(
    provider: CloudAgentProviderIdKnown,
    raw: &str,
) -> Result<PinnedTarget, UrlRefusal> {
    let url = api_url(provider, raw)?;
    let host = url.host_str().ok_or(UrlRefusal::Host)?.to_owned();
    let addrs = tokio::net::lookup_host((host.as_str(), 443))
        .await
        .map_err(|_| UrlRefusal::Address)?
        .collect();
    pinned(url, addrs)
}

/// Connects to the checked addresses only, directly, and follows no redirect.
fn client(target: &PinnedTarget) -> reqwest::ClientBuilder {
    goat2_host_kit::outbound::hardened_client_builder_for(&target.url, None)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&target.host, &target.addrs)
}

/// HTTP for one driver call. Every request ends at the call's deadline.
#[derive(Debug, Clone)]
pub struct CloudHttp {
    provider: CloudAgentProviderIdKnown,
    deadline: Instant,
}

impl CloudHttp {
    pub(crate) fn new(provider: CloudAgentProviderIdKnown, deadline: Instant) -> Self {
        Self { provider, deadline }
    }

    pub async fn request(&self, method: Method, raw: &str) -> Result<RequestBuilder, DriverError> {
        let target = pin(self.provider, raw).await.map_err(|why| {
            tracing::warn!(?why, "a cloud provider address was refused");
            DriverError::Refused("The provider's address could not be used.".into())
        })?;
        let client = (client(&target).https_only(true).build())
            .map_err(|_| DriverError::Refused("The connection could not be set up.".into()))?;
        let left = self.deadline.saturating_duration_since(Instant::now());
        Ok(client.request(method, target.url).timeout(left))
    }

    /// Sends a request. Everything but a 2xx answer is an error, a redirect included.
    pub async fn send(&self, request: RequestBuilder) -> Result<CloudResponse, DriverError> {
        self.try_send(request).await.map_err(|failed| failed.error)
    }

    /// [Self::send] for a driver that has to know the status of a refusal.
    pub async fn try_send(&self, request: RequestBuilder) -> Result<CloudResponse, Failure> {
        let response = request.send().await.map_err(|error| {
            if let Some(url) = error.url() {
                let _ = goat2_host_kit::outbound::observe_reqwest_error(url, &error, None);
            }
            let error = if error.is_connect() || error.is_builder() {
                DriverError::Refused("The provider could not be reached.".into())
            } else {
                DriverError::Unconfirmed("The provider did not answer in time.".into())
            };
            Failure {
                status: None,
                error,
            }
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(CloudResponse(response));
        }
        let retry_after = retry_after(response.headers());
        let mut answer = CloudResponse(response);
        let body = answer.read(MAX_ERROR_TEXT).await.unwrap_or_default();
        Err(Failure {
            status: Some(status.as_u16()),
            error: failure(status, retry_after, &String::from_utf8_lossy(&body)),
        })
    }
}

/// Why a request brought nothing. No status: no answer came, and the error says whether the request can have arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub status: Option<u16>,
    pub error: DriverError,
}

/// A 2xx answer, read whole or chunk by chunk.
pub struct CloudResponse(Response);

impl CloudResponse {
    /// The next part of a stream. None at its end.
    pub async fn chunk(&mut self) -> Result<Option<Vec<u8>>, DriverError> {
        let chunk = self.0.chunk().await;
        chunk
            .map(|part| part.map(|bytes| bytes.to_vec()))
            .map_err(|_| DriverError::Unconfirmed("The provider's answer was cut off.".into()))
    }

    /// At most max bytes. The rest is not read.
    async fn read(&mut self, max: usize) -> Result<Vec<u8>, DriverError> {
        let mut body = Vec::new();
        while body.len() < max {
            let Some(part) = self.chunk().await? else {
                break;
            };
            body.extend_from_slice(&part);
        }
        body.truncate(max);
        Ok(body)
    }

    pub async fn json<T: serde::de::DeserializeOwned>(mut self) -> Result<T, DriverError> {
        let body = self.read(MAX_JSON + 1).await?;
        if body.len() > MAX_JSON {
            return Err(DriverError::Unconfirmed(
                "The provider's answer is too large.".into(),
            ));
        }
        serde_json::from_slice(&body).map_err(|_| {
            DriverError::Unconfirmed("The provider's answer could not be read.".into())
        })
    }
}

/// What a status that is not 2xx means. A server error may have happened after the work was done.
fn failure(status: StatusCode, retry_after: Option<Duration>, body: &str) -> DriverError {
    let message = match body.trim() {
        "" => format!("The provider answered {}.", status.as_u16()),
        text => format!("The provider answered {}: {text}", status.as_u16()),
    };
    match status.as_u16() {
        401 | 403 => DriverError::AccessRefused(message),
        429 => DriverError::RateLimited {
            retry_after,
            message,
        },
        503 if retry_after.is_some() => DriverError::RateLimited {
            retry_after,
            message,
        },
        408 | 500.. => DriverError::Unconfirmed(message),
        _ => DriverError::Refused(message),
    }
}

/// `Retry-After` in seconds or as an HTTP date.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let at = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let left = at.signed_duration_since(chrono::Utc::now());
    Some(left.to_std().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addrs(list: &[&str]) -> Vec<SocketAddr> {
        list.iter()
            .map(|ip| SocketAddr::new(ip.parse().unwrap(), 443))
            .collect()
    }

    #[test]
    fn a_host_is_used_only_when_every_address_is_public() {
        let url = || Url::parse("https://api.devin.ai/v1").unwrap();
        assert!(pinned(url(), addrs(&["93.184.216.34", "2606:2800:220:1::1"])).is_ok());
        for bad in [
            &["93.184.216.34", "10.0.0.8"][..],
            &["127.0.0.1"],
            &["169.254.169.254"],
            &["100.100.1.1"],
            &["::1"],
            &["::ffff:10.0.0.8"],
            &["fd00::1"],
            &[],
        ] {
            assert_eq!(
                pinned(url(), addrs(bad)),
                Err(UrlRefusal::Address),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn statuses_say_whether_the_work_may_have_happened() {
        let of = |code: u16, after| failure(StatusCode::from_u16(code).unwrap(), after, "");
        let minute = Some(Duration::from_secs(60));
        for redirect in [301, 302, 307, 308] {
            assert!(matches!(of(redirect, None), DriverError::Refused(_)));
        }
        assert!(matches!(of(401, None), DriverError::AccessRefused(_)));
        assert!(matches!(of(403, None), DriverError::AccessRefused(_)));
        assert!(matches!(of(404, None), DriverError::Refused(_)));
        assert!(
            matches!(of(429, minute), DriverError::RateLimited { retry_after, .. } if retry_after == minute)
        );
        assert!(matches!(of(503, minute), DriverError::RateLimited { .. }));
        assert!(matches!(of(502, None), DriverError::Unconfirmed(_)));
        assert!(matches!(of(408, None), DriverError::Unconfirmed(_)));
    }

    /// The name resolves nowhere near this listener, so an answer proves the pinned address was used. The second address
    /// is the same listener: a followed redirect would come back as a 200.
    #[tokio::test]
    async fn a_request_goes_to_the_pinned_address_and_follows_no_redirect() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for answer in [
                "HTTP/1.1 302 Found\r\nlocation: /next\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0; 1024];
                let _ = stream.read(&mut request).await.unwrap();
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        let target = PinnedTarget {
            url: Url::parse(&format!("http://api.devin.invalid:{}/v1", addr.port())).unwrap(),
            host: "api.devin.invalid".into(),
            addrs: vec![addr],
        };
        let http = CloudHttp::new(
            CloudAgentProviderIdKnown::Devin,
            Instant::now() + Duration::from_secs(10),
        );
        let request = client(&target).build().unwrap().get(target.url);
        let refused = http.send(request).await.err();
        let expected = DriverError::Refused("The provider answered 302.".into());
        assert_eq!(refused, Some(expected));
        server.abort();
    }

    #[test]
    fn retry_after_is_seconds_or_a_date() {
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(RETRY_AFTER, value.parse().unwrap());
            retry_after(&headers)
        };
        assert_eq!(read("120"), Some(Duration::from_secs(120)));
        assert_eq!(read("Wed, 21 Oct 2015 07:28:00 GMT"), Some(Duration::ZERO));
        assert_eq!(read("soon"), None);
    }
}
