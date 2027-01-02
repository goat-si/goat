//! Bounded, guarded HTTP calls for the OAuth broker: every call goes through [NetGuard::check],
//! is pinned to the checked address, never follows a redirect, and reads at most
//! [MAX_OAUTH_RESPONSE_BYTES]. Errors are fixed values; no response body or URL query reaches a log
//! or an error string.

use std::time::Duration;

use reqwest::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use serde_json::Value;

use super::net_guard::{EndpointPolicy, GuardRefusal, NetGuard};
use super::server_headers::ServerHeaders;

/// Longest one request takes, the lookup of the name and the whole answer included.
pub const REQUEST_TIME: Duration = Duration::from_secs(20);
/// Largest metadata or token response read (256 KiB).
pub const MAX_OAUTH_RESPONSE_BYTES: usize = 256 * 1024;
/// Largest RFC 7591 Dynamic Client Registration response read (1 MiB).
pub const MAX_DCR_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchError {
    Guard(GuardRefusal),
    ForbiddenHeader,
    Network,
    TooLarge,
}

pub struct Fetched {
    pub status: u16,
    pub www_authenticate: Option<String>,
    pub retry_after: Option<Duration>,
    pub body: Vec<u8>,
}

impl Fetched {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice::<Value>(&self.body)
            .ok()
            .filter(Value::is_object)
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

pub enum Body<'a> {
    None,
    Json(&'a Value),
    Form(&'a [(&'a str, &'a str)]),
}

/// One guarded request with the default [MAX_OAUTH_RESPONSE_BYTES] cap.
pub(super) async fn send(
    guard: &NetGuard,
    policy: EndpointPolicy,
    method: reqwest::Method,
    url: &str,
    body: Body<'_>,
    basic: Option<(&str, &str)>,
    configured: &ServerHeaders,
) -> Result<Fetched, FetchError> {
    send_with_limit(
        guard,
        policy,
        method,
        url,
        body,
        basic,
        configured,
        MAX_OAUTH_RESPONSE_BYTES,
    )
    .await
}

/// One guarded request enforcing an explicit streaming byte cap `max_bytes`. configured goes along when the server's
/// own origin is called.
#[allow(clippy::too_many_arguments)] // -- low-level guarded HTTP fetch mirrors send() plus explicit streaming byte cap
pub(super) async fn send_with_limit(
    guard: &NetGuard,
    policy: EndpointPolicy,
    method: reqwest::Method,
    url: &str,
    body: Body<'_>,
    basic: Option<(&str, &str)>,
    configured: &ServerHeaders,
    max_bytes: usize,
) -> Result<Fetched, FetchError> {
    let sent = send_now(
        guard, policy, method, url, body, basic, configured, max_bytes,
    );
    tokio::time::timeout(REQUEST_TIME, sent)
        .await
        .unwrap_or(Err(FetchError::Network))
}

#[allow(clippy::too_many_arguments)] // -- the body of send_with_limit under its deadline
async fn send_now(
    guard: &NetGuard,
    policy: EndpointPolicy,
    method: reqwest::Method,
    url: &str,
    body: Body<'_>,
    basic: Option<(&str, &str)>,
    configured: &ServerHeaders,
    max_bytes: usize,
) -> Result<Fetched, FetchError> {
    if configured.has_forbidden_header() {
        return Err(FetchError::ForbiddenHeader);
    }
    if configured.has_unresolved_placeholder()
        || goat2_contracts::contains_unresolved_secret_placeholder(url)
    {
        return Err(FetchError::Guard(GuardRefusal::Shape));
    }
    let checked = guard.check(url, policy).await.map_err(FetchError::Guard)?;
    let client = guard.client_for(&checked).map_err(FetchError::Guard)?;
    let mut req = client
        .request(method, checked.url.clone())
        .headers(configured.for_target(&checked.url))
        .header(ACCEPT, "application/json, text/event-stream");
    req = match body {
        Body::None => req,
        Body::Json(v) => req
            .header(CONTENT_TYPE, "application/json")
            .body(v.to_string()),
        Body::Form(pairs) => {
            let encoded = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(pairs.iter())
                .finish();
            req.header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(encoded)
        }
    };
    if let Some((user, pass)) = basic {
        req = req.basic_auth(
            url::form_urlencoded::byte_serialize(user.as_bytes()).collect::<String>(),
            Some(url::form_urlencoded::byte_serialize(pass.as_bytes()).collect::<String>()),
        );
    }
    let mut resp = req.send().await.map_err(|err| {
        let _ = goat2_host_kit::outbound::observe_reqwest_error(&checked.url, &err, None);
        FetchError::Network
    })?;
    let status = resp.status().as_u16();
    let www_authenticate = resp
        .headers()
        .get(WWW_AUTHENTICATE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let retry_after = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(
            goat2_host_ports::connectors::token_flight::IssuerBackoffTable::parse_retry_after_now,
        );
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| FetchError::Network)? {
        if body.len() + chunk.len() > max_bytes {
            return Err(FetchError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Fetched {
        status,
        www_authenticate,
        retry_after,
        body,
    })
}

/// GET a JSON object; None for any non-2xx answer or non-object body.
pub(super) async fn get_json(
    guard: &NetGuard,
    policy: EndpointPolicy,
    url: &str,
    configured: &ServerHeaders,
) -> Result<Option<Value>, FetchError> {
    let resp = send(
        guard,
        policy,
        reqwest::Method::GET,
        url,
        Body::None,
        None,
        configured,
    )
    .await?;
    Ok(if resp.ok() { resp.json() } else { None })
}

/// Reads one auth-param (`name="value"` or `name=token`) from a `WWW-Authenticate` value.
pub fn auth_param(header: &str, name: &str) -> Option<String> {
    let lower = header.to_ascii_lowercase();
    let needle = format!("{}=", name.to_ascii_lowercase());
    let mut search = 0;
    while let Some(found) = lower[search..].find(&needle) {
        let at = search + found;
        let boundary = at == 0 || matches!(lower.as_bytes()[at - 1], b' ' | b',' | b'\t');
        let start = at + needle.len();
        if boundary {
            let rest = &header[start..];
            return Some(if let Some(quoted) = rest.strip_prefix('"') {
                let end = quoted.find('"')?;
                quoted[..end].to_owned()
            } else {
                rest.split([',', ' ']).next().unwrap_or("").to_owned()
            })
            .filter(|v| !v.is_empty());
        }
        search = start;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::auth_param;

    #[test]
    fn reads_resource_metadata_and_scope_params() {
        let h = r#"Bearer error="invalid_token", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource", scope="read write""#;
        assert_eq!(
            auth_param(h, "resource_metadata").as_deref(),
            Some("https://mcp.example.com/.well-known/oauth-protected-resource")
        );
        assert_eq!(auth_param(h, "scope").as_deref(), Some("read write"));
        assert_eq!(
            auth_param("Bearer x_resource_metadata=bad", "resource_metadata"),
            None
        );
        assert_eq!(
            auth_param("Bearer realm=goat", "realm").as_deref(),
            Some("goat")
        );
    }
}
