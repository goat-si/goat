//! Authenticated JSON over HTTP to one OpenCode server (owned loopback or external).
//!
//! What the TS SDK clients did for the helper (`@opencode-ai/sdk@1.15.13` `createOpencodeClient`,
//! `@opencode/client@2.0.28` `OpenCode.make`): a base URL, HTTP Basic auth as user `opencode`,
//! default headers (`x-opencode-directory` and the like, set by the caller), JSON bodies, and an
//! error for every non-2xx answer that keeps the status for classification (401/403 = rejected
//! authentication). Never follows redirects (the helper used `redirect: "error"` / `"manual"`),
//! never uses a system proxy (Node's `fetch` does not), and bounds every body it reads.
//!
//! Errors print a fixed text with the status at most: a body can quote the prompt or a path, so
//! it stays in [HttpError::Status::body] for callers to classify and is never `Display`ed.

use std::time::Duration;

use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use url::Url;

use super::sse::SseStream;

/// The most bytes one ordinary response body may hold (session histories can be large).
pub(crate) const DEFAULT_MAX_BODY_BYTES: usize = 64 * 1024 * 1024;

/// Why a request failed. Neither `Display` nor `Debug` includes a body, header, password or URL
/// query: `Debug` prints a status body only as its JSON kind.
#[derive(Clone, thiserror::Error)]
pub(crate) enum HttpError {
    #[error("The OpenCode server URL is not a valid http:// or https:// URL.")]
    InvalidUrl,
    #[error("Couldn't reach the OpenCode server.")]
    Connect,
    /// The connection failed after the request may have reached the server (reset, closed before
    /// the answer): unlike [HttpError::Connect], the server may have acted on it.
    #[error("The connection to the OpenCode server was interrupted.")]
    Interrupted,
    #[error("The OpenCode server did not answer in time.")]
    Timeout,
    #[error("The OpenCode server answered HTTP {status}.")]
    Status {
        status: u16,
        /// The answer's JSON body (`Value::Null` when empty or not JSON). Never printed.
        body: Value,
    },
    #[error("The OpenCode server answer was too large.")]
    TooLarge,
    #[error("The OpenCode server answer could not be read.")]
    Decode,
    #[error("The OpenCode server redirected the request.")]
    Redirect,
    /// A password would be sent as cleartext `http://` to a server on another machine.
    #[error(
        "The OpenCode server password is only sent over https://, or over http:// to this machine (127.0.0.1, [::1] or localhost)."
    )]
    InsecureCredentials,
}

impl HttpError {
    fn kind(&self) -> &'static str {
        match self {
            Self::InvalidUrl => "InvalidUrl",
            Self::Connect => "Connect",
            Self::Interrupted => "Interrupted",
            Self::Timeout => "Timeout",
            Self::Status { .. } => "Status",
            Self::TooLarge => "TooLarge",
            Self::Decode => "Decode",
            Self::Redirect => "Redirect",
            Self::InsecureCredentials => "InsecureCredentials",
        }
    }

    /// The HTTP status of a non-2xx answer.
    pub(crate) fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// 401 or 403: the server rejected GOAT's credentials.
    pub(crate) fn is_auth(&self) -> bool {
        matches!(self.status(), Some(401 | 403))
    }

    fn from_reqwest(error: &reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_redirect() {
            Self::Redirect
        } else if error.is_decode() || error.is_body() {
            Self::Decode
        } else if error.is_connect() {
            Self::Connect
        } else {
            Self::Interrupted
        }
    }
}

impl std::fmt::Debug for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status { status, body } => {
                let body = match body {
                    Value::Null => "null",
                    Value::Bool(_) => "bool",
                    Value::Number(_) => "number",
                    Value::String(_) => "string",
                    Value::Array(_) => "array",
                    Value::Object(_) => "object",
                };
                f.debug_struct("Status")
                    .field("status", status)
                    .field("body", &body)
                    .finish()
            }
            other => f.write_str(other.kind()),
        }
    }
}

/// A configured server URL as diagnostics may show it: its origin only (scheme, host, port), never
/// userinfo, path or query, which can carry credentials; `<invalid url>` when it does not parse.
pub(crate) fn safe_origin(url: &str) -> String {
    match Url::parse(url.trim()) {
        Ok(parsed) if parsed.host_str().is_some() => parsed.origin().ascii_serialization(),
        _ => "<invalid url>".to_owned(),
    }
}

/// HTTP `Authorization` value for OpenCode's Basic auth (user `opencode`).
pub(crate) fn basic_auth_header(password: &str) -> String {
    format!("Basic {}", basic_auth_token(password))
}

/// The base64 token of [basic_auth_header], for host-output redaction next to the raw password.
pub(crate) fn basic_auth_token(password: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"))
}

/// One request. Build with [Request::get] / [Request::post] and the builder methods. `Debug` prints
/// the method, path and the names of query parameters and headers, never their values or the body.
#[derive(Clone)]
pub(crate) struct Request {
    method: reqwest::Method,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Option<Value>,
    timeout: Option<Duration>,
    max_bytes: usize,
    stop_at_unauthorized: bool,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let query: Vec<&str> = self.query.iter().map(|(name, _)| name.as_str()).collect();
        let headers: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("query", &query)
            .field("headers", &headers)
            .field("body", &self.body.is_some())
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

impl Request {
    pub(crate) fn new(method: reqwest::Method, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            query: Vec::new(),
            headers: Vec::new(),
            body: None,
            timeout: None,
            max_bytes: DEFAULT_MAX_BODY_BYTES,
            stop_at_unauthorized: false,
        }
    }
    pub(crate) fn get(path: impl Into<String>) -> Self {
        Self::new(reqwest::Method::GET, path)
    }
    pub(crate) fn post(path: impl Into<String>) -> Self {
        Self::new(reqwest::Method::POST, path)
    }
    pub(crate) fn patch(path: impl Into<String>) -> Self {
        Self::new(reqwest::Method::PATCH, path)
    }
    pub(crate) fn put(path: impl Into<String>) -> Self {
        Self::new(reqwest::Method::PUT, path)
    }
    pub(crate) fn delete(path: impl Into<String>) -> Self {
        Self::new(reqwest::Method::DELETE, path)
    }
    pub(crate) fn query(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.query.push((name.into(), value.into()));
        self
    }
    #[cfg(test)]
    pub(crate) fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
    pub(crate) fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
    pub(crate) fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
    /// Read the status before the body, so even an oversized 401 stays an authentication failure.
    pub(crate) fn stop_at_unauthorized(mut self) -> Self {
        self.stop_at_unauthorized = true;
        self
    }
    pub(crate) fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }
}

/// A complete answer of any status.
#[derive(Clone)]
pub(crate) struct Reply {
    pub status: u16,
    /// The media type only, lower-cased (`application/json`), without parameters.
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reply")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Reply {
    /// The body as JSON; an empty body is `Value::Null`.
    pub(crate) fn json(&self) -> Result<Value, HttpError> {
        if self.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&self.body).map_err(|_| HttpError::Decode)
    }

    pub(crate) fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Strictly this machine: `127.0.0.1`, `[::1]` or `localhost` (other loopback spellings and
/// names that merely resolve to loopback count as remote).
fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST,
        Some(url::Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST,
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

/// A client bound to one server: base URL, credentials and default headers.
#[derive(Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
    base: Url,
    headers: HeaderMap,
}

impl std::fmt::Debug for Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Http")
            .field("base", &self.base.origin().ascii_serialization())
            .finish_non_exhaustive()
    }
}

impl Http {
    /// A client for `base_url` (http or https), with Basic auth when `password` is non-empty.
    /// A password goes in cleartext `http://` only to this machine; another host needs https.
    pub(crate) fn new(base_url: &str, password: Option<&str>) -> Result<Self, HttpError> {
        let base = Url::parse(base_url.trim()).map_err(|_| HttpError::InvalidUrl)?;
        if !matches!(base.scheme(), "http" | "https") || base.host_str().is_none() {
            return Err(HttpError::InvalidUrl);
        }
        let password = password.filter(|p| !p.is_empty());
        if password.is_some() && base.scheme() == "http" && !is_loopback_host(&base) {
            return Err(HttpError::InsecureCredentials);
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| HttpError::Connect)?;
        let mut headers = HeaderMap::new();
        if let Some(password) = password {
            let mut value = HeaderValue::from_str(&basic_auth_header(password))
                .map_err(|_| HttpError::InvalidUrl)?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        Ok(Self {
            client,
            base,
            headers,
        })
    }

    /// The same client with one more default header (e.g. `x-opencode-directory`). A name or value
    /// that is not a valid header is refused.
    pub(crate) fn with_header(mut self, name: &str, value: &str) -> Result<Self, HttpError> {
        let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| HttpError::InvalidUrl)?;
        let value = HeaderValue::from_str(value).map_err(|_| HttpError::InvalidUrl)?;
        self.headers.insert(name, value);
        Ok(self)
    }

    /// `path` appended to the base URL's own path (a server mounted under a prefix keeps it).
    pub(crate) fn url(&self, path: &str, query: &[(String, String)]) -> Url {
        let mut url = self.base.clone();
        let joined = format!(
            "{}/{}",
            self.base.path().trim_end_matches('/'),
            path.trim_start_matches('/')
        );
        url.set_path(&joined);
        url.set_query(None);
        url.set_fragment(None);
        if !query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (name, value) in query {
                pairs.append_pair(name, value);
            }
        }
        url
    }

    fn builder(
        &self,
        request: &Request,
        accept: &str,
    ) -> Result<reqwest::RequestBuilder, HttpError> {
        let url = self.url(&request.path, &request.query);
        let mut builder = self
            .client
            .request(request.method.clone(), url)
            .headers(self.headers.clone())
            .header(reqwest::header::ACCEPT, accept);
        for (name, value) in &request.headers {
            let name =
                HeaderName::from_bytes(name.as_bytes()).map_err(|_| HttpError::InvalidUrl)?;
            let value = HeaderValue::from_str(value).map_err(|_| HttpError::InvalidUrl)?;
            builder = builder.header(name, value);
        }
        if let Some(body) = &request.body {
            builder = builder.json(body);
        }
        if let Some(timeout) = request.timeout {
            builder = builder.timeout(timeout);
        }
        Ok(builder)
    }

    /// Send `request` and read the whole answer, whatever its status.
    pub(crate) async fn send(&self, request: Request) -> Result<Reply, HttpError> {
        let max_bytes = request.max_bytes;
        let stop_at_unauthorized = request.stop_at_unauthorized;
        let builder = self.builder(&request, "application/json")?;
        let mut response = builder
            .send()
            .await
            .map_err(|error| HttpError::from_reqwest(&error))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(HttpError::Redirect);
        }
        let content_type = media_type(response.headers());
        if stop_at_unauthorized && status == 401 {
            return Ok(Reply {
                status,
                content_type,
                body: Vec::new(),
            });
        }
        if response
            .content_length()
            .is_some_and(|length| length > max_bytes as u64)
        {
            return Err(HttpError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| HttpError::from_reqwest(&error))?
        {
            if body.len() + chunk.len() > max_bytes {
                return Err(HttpError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Reply {
            status,
            content_type,
            body,
        })
    }

    /// Send `request`; a 2xx answer's JSON body (`Value::Null` when empty), else [HttpError::Status].
    pub(crate) async fn call(&self, request: Request) -> Result<Value, HttpError> {
        let reply = self.send(request).await?;
        if reply.is_success() {
            reply.json()
        } else {
            Err(HttpError::Status {
                status: reply.status,
                body: reply.json().unwrap_or(Value::Null),
            })
        }
    }

    /// Open a server-sent event stream (no overall timeout; `request`'s timeout bounds only the
    /// wait for the response head). A non-2xx answer is [HttpError::Status]. The stream keeps the
    /// answer's status and media type ([SseStream::status], [SseStream::content_type]); use
    /// [Http::sse_strict] where only `200 text/event-stream` may open it (OpenCode 2).
    pub(crate) async fn sse(&self, request: Request) -> Result<SseStream, HttpError> {
        let head_timeout = request.timeout;
        let mut request = request;
        request.timeout = None;
        let builder = self.builder(&request, "text/event-stream")?;
        let pending = builder.send();
        let response = match head_timeout {
            Some(timeout) => tokio::time::timeout(timeout, pending)
                .await
                .map_err(|_| HttpError::Timeout)?,
            None => pending.await,
        }
        .map_err(|error| HttpError::from_reqwest(&error))?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            return Err(HttpError::Redirect);
        }
        if !(200..300).contains(&status) {
            return Err(HttpError::Status {
                status,
                body: Value::Null,
            });
        }
        let content_type = media_type(response.headers());
        Ok(SseStream::new(response, status, content_type))
    }

    /// [Http::sse] that also refuses any answer but `200` with media type `text/event-stream`
    /// (the OpenCode 2 runtime's subscription rule, opencode2/runtime.ts `wrappedFetch`): such an
    /// answer is [HttpError::Status] with the status it had.
    pub(crate) async fn sse_strict(&self, request: Request) -> Result<SseStream, HttpError> {
        let stream = self.sse(request).await?;
        if stream.status() == 200 && stream.content_type() == Some("text/event-stream") {
            Ok(stream)
        } else {
            Err(HttpError::Status {
                status: stream.status(),
                body: Value::Null,
            })
        }
    }
}

fn media_type(headers: &HeaderMap) -> Option<String> {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_auth_is_user_opencode() {
        assert_eq!(basic_auth_header("pw"), "Basic b3BlbmNvZGU6cHc=");
        assert_eq!(basic_auth_token("pw"), "b3BlbmNvZGU6cHc=");
    }

    #[test]
    fn only_http_and_https_urls_with_a_host() {
        assert!(Http::new("http://127.0.0.1:4096", None).is_ok());
        assert!(Http::new(" https://example.test/base/ ", Some("pw")).is_ok());
        for bad in ["ftp://x", "file:///tmp/x", "not a url", "http://"] {
            assert!(
                matches!(Http::new(bad, None), Err(HttpError::InvalidUrl)),
                "{bad}"
            );
        }
    }

    #[test]
    fn a_password_never_travels_over_cleartext_http_to_another_machine() {
        for remote in [
            "http://example.test:4096",
            "http://192.168.1.20:4096",
            "http://127.0.0.2:4096",
            "http://[::2]:4096",
            "http://localhost.example.test:4096",
            "http://0.0.0.0:4096",
        ] {
            assert!(
                matches!(
                    Http::new(remote, Some("pw")),
                    Err(HttpError::InsecureCredentials)
                ),
                "{remote}"
            );
            // Without a password nothing secret is sent, and https carries one safely.
            assert!(Http::new(remote, None).is_ok(), "{remote}");
            assert!(Http::new(remote, Some("")).is_ok(), "{remote}");
            let secure = remote.replacen("http://", "https://", 1);
            assert!(Http::new(&secure, Some("pw")).is_ok(), "{secure}");
        }
        for local in [
            "http://127.0.0.1:4096",
            "http://[::1]:4096/prefix/",
            "http://localhost:4096",
            "http://LOCALHOST:4096",
        ] {
            assert!(Http::new(local, Some("pw")).is_ok(), "{local}");
        }
        assert!(!HttpError::InsecureCredentials.to_string().contains("pw"));
    }

    #[test]
    fn paths_join_under_the_base_path_with_encoded_query() {
        let http = Http::new("http://127.0.0.1:1/prefix/", None).unwrap();
        let url = http.url("/session/a b", &[("directory".into(), "/tmp/x y".into())]);
        assert_eq!(
            url.as_str(),
            "http://127.0.0.1:1/prefix/session/a%20b?directory=%2Ftmp%2Fx+y"
        );
        let root = Http::new("http://127.0.0.1:1", None).unwrap();
        assert_eq!(root.url("event", &[]).as_str(), "http://127.0.0.1:1/event");
    }

    #[test]
    fn errors_never_print_bodies() {
        let error = HttpError::Status {
            status: 500,
            body: serde_json::json!({"secret": "prompt text"}),
        };
        assert_eq!(error.to_string(), "The OpenCode server answered HTTP 500.");
        let debug = format!("{error:?}");
        assert!(!debug.contains("prompt text"), "{debug}");
        assert_eq!(debug, r#"Status { status: 500, body: "object" }"#);
        assert!(!error.is_auth());
        assert!(
            HttpError::Status {
                status: 401,
                body: Value::Null
            }
            .is_auth()
        );
    }

    #[test]
    fn request_debug_prints_names_only() {
        let request = Request::post("/session/s1/message")
            .query("directory", "/home/someone/private")
            .header("authorization", "Bearer secret-token")
            .json(serde_json::json!({"text": "my prompt"}));
        let debug = format!("{request:?}");
        for hidden in ["someone", "secret-token", "my prompt"] {
            assert!(!debug.contains(hidden), "{debug}");
        }
        assert!(
            debug.contains("directory") && debug.contains("authorization"),
            "{debug}"
        );
    }

    #[test]
    fn safe_origin_drops_userinfo_path_and_query() {
        assert_eq!(
            safe_origin(" https://user:secret@example.test:8443/base?token=abc#x "),
            "https://example.test:8443"
        );
        assert_eq!(safe_origin("not a url"), "<invalid url>");
        let external = crate::seam::ExternalServer {
            url: "http://admin:pw-in-url@10.0.0.5:4096/?token=tok-in-query".into(),
            password: "the-password".into(),
        };
        let handle =
            super::super::server::ExternalHandle::new(external.url.clone(), "the-password");
        let printed = format!("{external:?} {handle:?}");
        for hidden in ["pw-in-url", "tok-in-query", "admin", "the-password"] {
            assert!(!printed.contains(hidden), "{printed}");
        }
        assert!(printed.contains("http://10.0.0.5:4096"), "{printed}");
    }

    #[test]
    fn debug_hides_credentials() {
        let http = Http::new("http://127.0.0.1:1/x?token=abc", Some("hunter2")).unwrap();
        let printed = format!("{http:?}");
        assert!(
            !printed.contains("hunter2") && !printed.contains("abc"),
            "{printed}"
        );
    }
}

#[cfg(test)]
#[path = "http_live_tests.rs"]
mod live_tests;
