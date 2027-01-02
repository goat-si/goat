//! The headers a person configured for an MCP server, as far as they go with the broker's own OAuth requests.
//!
//! Some servers sit behind a proxy that wants a tenant or a user agent on every request, the metadata and token
//! requests included. Those headers go to the origin of the configured server and to no other: an authorization server
//! elsewhere is somebody else. Whatever could be a credential, or belongs to HTTP itself, never goes along.

use goat2_contracts::{McpSecretSource, McpServerConfig, is_forbidden_mcp_http_header};
use goat2_host_gateway::mcp_servers::{McpSecretKind, StoredMcpSecret};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use url::{Origin, Url};

use super::McpOAuthBroker;

const MAX_VALUE_BYTES: usize = 4096;
const MAX_HEADERS: usize = 32;

/// OAuth-broker-specific headers that authenticate or that the broker sets itself (in addition to
/// the canonical forbidden MCP HTTP header denylist in `goat2_contracts::is_forbidden_mcp_http_header`).
const OAUTH_RESERVED: [&str; 13] = [
    "accept",
    "accept-encoding",
    "authorization",
    "content-encoding",
    "content-type",
    "cookie",
    "cookie2",
    "expect",
    "forwarded",
    "http2-settings",
    "origin",
    "referer",
    "set-cookie",
];
const OAUTH_RESERVED_PREFIXES: [&str; 2] = ["mcp-", "sec-"];

/// The configured headers fit for OAuth requests, and the one origin that gets them.
#[derive(Default)]
pub(super) struct ServerHeaders {
    origin: Option<Origin>,
    headers: HeaderMap,
    has_forbidden: bool,
    has_unresolved_placeholder: bool,
}

impl ServerHeaders {
    fn new(server_url: &str, configured: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut headers = HeaderMap::new();
        let mut has_forbidden = false;
        let mut has_unresolved_placeholder = false;
        for (name, value) in configured {
            if is_forbidden_mcp_http_header(&name) {
                has_forbidden = true;
                continue;
            }
            if goat2_contracts::contains_unresolved_secret_placeholder(&value) {
                has_unresolved_placeholder = true;
                continue;
            }
            if headers.len() >= MAX_HEADERS {
                continue;
            }
            if let Some((name, value)) = harmless(&name, &value) {
                headers.insert(name, value);
            }
        }
        Self {
            origin: Url::parse(server_url).ok().map(|url| url.origin()),
            headers,
            has_forbidden,
            has_unresolved_placeholder,
        }
    }

    /// True when the server configuration includes any header from the canonical forbidden
    /// MCP HTTP header denylist. OAuth fetches fail closed before dialing.
    pub(super) fn has_forbidden_header(&self) -> bool {
        self.has_forbidden
    }

    /// True when any configured header for this server still contains an unresolved `${...}`
    /// secret placeholder. OAuth fetches fail closed before dialing.
    pub(super) fn has_unresolved_placeholder(&self) -> bool {
        self.has_unresolved_placeholder
    }

    /// What a request to target carries: everything at the server's own scheme, host and port, else nothing.
    pub(super) fn for_target(&self, target: &Url) -> HeaderMap {
        if self.has_forbidden || self.has_unresolved_placeholder {
            return HeaderMap::new();
        }
        if self.origin.as_ref() == Some(&target.origin()) {
            self.headers.clone()
        } else {
            HeaderMap::new()
        }
    }
}

fn may_go_along(name: &str) -> bool {
    if is_forbidden_mcp_http_header(name) {
        return false;
    }
    let name = name.to_ascii_lowercase();
    !OAUTH_RESERVED.contains(&name.as_str())
        && !OAUTH_RESERVED_PREFIXES.iter().any(|p| name.starts_with(p))
        && !goat2_secret_redaction::is_secret_name(&name)
}

/// The header when it may go along. What is left out is named in the log and its value is not.
fn harmless(name: &str, value: &str) -> Option<(HeaderName, HeaderValue)> {
    if !may_go_along(name) {
        return None;
    }
    if goat2_contracts::contains_unresolved_secret_placeholder(value) {
        tracing::warn!(
            header = %super::refusal_text::plain(name, 64),
            "a configured MCP header contains an unresolved secret placeholder; it is left out of OAuth requests"
        );
        return None;
    }
    let plain =
        value.len() <= MAX_VALUE_BYTES && goat2_secret_redaction::redact_text(value) == value;
    let header = HeaderName::from_bytes(name.as_bytes())
        .ok()
        .zip(HeaderValue::from_str(value).ok())
        .filter(|_| plain);
    if header.is_none() {
        tracing::warn!(
            header = %super::refusal_text::plain(name, 64),
            "a configured MCP header is too long, invalid or looks like a secret; it is left out of OAuth requests"
        );
    }
    header
}

impl McpOAuthBroker {
    /// Returns `true` when any stored HTTP header value configured for `server` still contains an
    /// unresolved `${...}` secret placeholder.
    pub(super) fn has_unresolved_header_placeholder(&self, server: &str) -> bool {
        let settings = self.settings.get();
        let (Some(McpServerConfig::Http { headers, .. }), Some(store)) =
            (settings.mcp_servers.get(server), &self.header_values)
        else {
            return false;
        };
        headers.keys().any(|name| {
            matches!(
                store.read_secret(server, McpSecretKind::Header, name),
                Ok(Some(StoredMcpSecret::Value { value }))
                    if goat2_contracts::contains_unresolved_secret_placeholder(&value)
            )
        })
    }

    /// The configured headers of server that go with its OAuth requests. A value from a password manager is a secret.
    pub(super) fn server_headers(&self, server: &str) -> ServerHeaders {
        let settings = self.settings.get();
        let Some(McpServerConfig::Http { url, headers, .. }) = settings.mcp_servers.get(server)
        else {
            return ServerHeaders::default();
        };
        if headers
            .keys()
            .any(|name| is_forbidden_mcp_http_header(name))
        {
            return ServerHeaders {
                origin: Url::parse(url).ok().map(|u| u.origin()),
                headers: HeaderMap::new(),
                has_forbidden: true,
                has_unresolved_placeholder: false,
            };
        }
        let Some(store) = &self.header_values else {
            return ServerHeaders::default();
        };
        let mut has_unresolved_placeholder = false;
        let mut configured = Vec::new();
        for (name, slot) in headers {
            if slot.source != McpSecretSource::Stored {
                continue;
            }
            if let Ok(Some(StoredMcpSecret::Value { value })) =
                store.read_secret(server, McpSecretKind::Header, name)
            {
                if goat2_contracts::contains_unresolved_secret_placeholder(&value) {
                    has_unresolved_placeholder = true;
                } else if may_go_along(name) {
                    configured.push((name.clone(), value));
                }
            }
        }
        let mut built = ServerHeaders::new(url, configured);
        if has_unresolved_placeholder {
            built.has_unresolved_placeholder = true;
            built.headers.clear();
        }
        built
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(name: &str, value: &str) -> usize {
        let configured = [(name.to_owned(), value.to_owned())];
        ServerHeaders::new("https://mcp.example/mcp", configured)
            .headers
            .len()
    }

    #[test]
    fn credentials_framing_and_what_the_broker_sets_stay_behind() {
        for name in [
            "Authorization",
            "PROXY-Authorization",
            "Cookie",
            "Host",
            "content-length",
            "Transfer-Encoding",
            "Connection",
            "TE",
            "Upgrade",
            "Keep-Alive",
            "Trailer",
            "Accept",
            "Mcp-Session-Id",
            "X-Api-Key",
            "X-Auth-Token",
            "X-Client-Secret",
            "bad name",
        ] {
            assert_eq!(names(name, "v"), 0, "{name}");
        }
        for name in ["User-Agent", "X-Tenant", "x-region"] {
            assert_eq!(names(name, "v"), 1, "{name}");
        }
        for value in [
            "a\r\nHost: evil".to_owned(),
            "v".repeat(MAX_VALUE_BYTES + 1),
            format!("ghp_{}", "a1B2".repeat(9)),
        ] {
            assert_eq!(names("X-Tenant", &value), 0);
        }
    }

    #[test]
    fn only_the_same_scheme_host_and_port_gets_them() {
        let configured = [("X-Tenant".to_owned(), "blue".to_owned())];
        let headers = ServerHeaders::new("https://mcp.example/mcp", configured);
        for (target, sent) in [
            ("https://mcp.example/token", true),
            ("https://MCP.example:443/other", true),
            ("http://mcp.example/token", false),
            ("https://mcp.example:8443/token", false),
            ("https://auth.mcp.example/token", false),
            ("https://mcp.example.evil/token", false),
        ] {
            let found = headers.for_target(&target.parse().unwrap());
            assert_eq!(!found.is_empty(), sent, "{target}");
        }
        let none = ServerHeaders::default();
        assert!(
            none.for_target(&"https://mcp.example/".parse().unwrap())
                .is_empty()
        );
    }

    #[tokio::test]
    async fn forbidden_headers_fail_closed_before_dialing_with_zero_outbound_traffic() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/oauth/token", listener.local_addr().unwrap());
        let hits = std::sync::Arc::new(AtomicUsize::new(0));
        let hits_bg = hits.clone();
        let srv = tokio::spawn(async move {
            while listener.accept().await.is_ok() {
                hits_bg.fetch_add(1, Ordering::SeqCst);
            }
        });
        let guard = super::super::net_guard::NetGuard::system();
        let policy = super::super::net_guard::EndpointPolicy::for_server_class(
            super::super::net_guard::IpClass::Loopback,
        );
        for f in "Host content-length Transfer-Encoding Connection Keep-Alive TE Trailer Upgrade Proxy-Authorization Mcp-Session-Id Mcp-Protocol-Version".split(' ') {
            let h = ServerHeaders::new(&url, [(f.to_owned(), "bad".to_owned())]);
            assert!(h.has_forbidden_header() && h.for_target(&url.parse().unwrap()).is_empty());
            let err = super::super::fetch::send(&guard, policy, reqwest::Method::GET, &url, super::super::fetch::Body::None, None, &h).await.err();
            assert_eq!(err, Some(super::super::fetch::FetchError::ForbiddenHeader), "{f}");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
        srv.abort();
    }
}
