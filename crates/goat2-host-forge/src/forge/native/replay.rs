// discipline-allow: test-bloat-ratio fixture token rejection tests cover shared goat2-secret-redaction routing
//! Contract replay harness for native forge providers (tests only).
//!
//! A fixture (`tests/fixtures/forge-contract/<provider>/<name>.json`) records one helper RPC the
//! native backend replaces: the RPC's method and params, the answer `HelperBackend` gave the host
//! (`rpc.result`, or `rpc.error` as a [forge_error_code]), and every HTTP exchange the helper made
//! upstream, in order. [run_contract] serves those exchanges from a loopback [ReplayServer], runs the
//! native call against it and requires:
//!
//! - each request to match its recorded method, path and query, listed headers, absent headers
//!   and body, with no request missing and none extra;
//! - the native answer to equal the helper's recorded answer, as JSON;
//! - the token to appear nowhere in the answer.
//!
//! Fixtures hold no real secret: `{{token}}` stands for the test token and `{{origin}}` for the
//! server's origin (`http://127.0.0.1:<port>`). [ContractFixture::parse] refuses text that looks like
//! a live GitHub, GitLab or Bitbucket token.
//!
//! Recording a fixture: run the helper RPC against the real provider once with a scratch account,
//! capture the upstream exchanges (method, path, the headers the contract depends on, bodies) and the
//! helper's JSON answer, then replace the token and origin with the placeholders.

use std::{
    collections::BTreeMap,
    future::Future,
    sync::{Arc, LazyLock, Mutex},
};

use serde::Deserialize;
use serde_json::Value;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

use crate::forge::ForgeError;
use crate::secrets::SecretValue;

const MAX_HEAD_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
/// Status the server answers when a request does not match the next recorded exchange.
pub(crate) const MISMATCH_STATUS: u16 = 599;

/// One recorded upstream exchange.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Exchange {
    pub request: ExpectedRequest,
    pub response: RecordedResponse,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ExpectedRequest {
    pub method: String,
    /// Path and query exactly as sent.
    pub path: String,
    /// Headers that must be present with exactly this value (names case-insensitive).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Headers that must not be sent.
    #[serde(default)]
    pub absent_headers: Vec<String>,
    /// The body as JSON (compared as values).
    #[serde(default)]
    pub json: Option<Value>,
    /// The body as exact text.
    #[serde(default)]
    pub body: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecordedResponse {
    pub status: u16,
    /// `[name, value]` pairs, in order; a name may repeat.
    #[serde(default)]
    pub headers: Vec<[String; 2]>,
    #[serde(default)]
    pub json: Option<Value>,
    #[serde(default)]
    pub body: Option<String>,
    /// A binary body (an archive), base64; sent as is, without placeholders.
    #[serde(default)]
    pub body_base64: Option<String>,
    /// `close`: drop the connection after reading the request (a transport failure after send).
    /// `stall`: never answer (a timeout).
    #[serde(default)]
    pub action: Option<ResponseAction>,
    /// Tests only: the answer waits for one permit (to interleave requests deterministically).
    #[serde(skip)]
    pub gate: Option<Arc<tokio::sync::Semaphore>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ResponseAction {
    Close,
    Stall,
}

impl Exchange {
    pub fn new(method: &str, path: &str, status: u16) -> Self {
        Self {
            request: ExpectedRequest {
                method: method.to_owned(),
                path: path.to_owned(),
                headers: BTreeMap::new(),
                absent_headers: Vec::new(),
                json: None,
                body: None,
            },
            response: RecordedResponse {
                status,
                headers: Vec::new(),
                json: None,
                body: None,
                body_base64: None,
                action: None,
                gate: None,
            },
        }
    }
    pub fn expect_header(mut self, name: &str, value: &str) -> Self {
        self.request
            .headers
            .insert(name.to_owned(), value.to_owned());
        self
    }
    pub fn expect_absent(mut self, name: &str) -> Self {
        self.request.absent_headers.push(name.to_owned());
        self
    }
    pub fn expect_json(mut self, json: Value) -> Self {
        self.request.json = Some(json);
        self
    }
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.response
            .headers
            .push([name.to_owned(), value.to_owned()]);
        self
    }
    pub fn json(mut self, json: Value) -> Self {
        self.response.json = Some(json);
        self
    }
    pub fn body_text(mut self, body: &str) -> Self {
        self.response.body = Some(body.to_owned());
        self
    }
    pub fn action(mut self, action: ResponseAction) -> Self {
        self.response.action = Some(action);
        self
    }
    pub fn gate(mut self, gate: Arc<tokio::sync::Semaphore>) -> Self {
        self.response.gate = Some(gate);
        self
    }
}

/// A request as the server received it, byte for byte.
#[derive(Clone, Debug)]
pub(crate) struct ReceivedRequest {
    pub method: String,
    pub target: String,
    /// Lowercase names, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub raw: Vec<u8>,
}

impl ReceivedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Default)]
struct ServerState {
    exchanges: Vec<Exchange>,
    next: usize,
    received: Vec<ReceivedRequest>,
    mismatches: Vec<String>,
}

/// A loopback HTTP/1.1 server that answers recorded exchanges in order, one per connection.
pub(crate) struct ReplayServer {
    origin: String,
    token: String,
    state: Arc<Mutex<ServerState>>,
    arrivals: tokio::sync::watch::Receiver<usize>,
    task: tokio::task::JoinHandle<()>,
}

impl ReplayServer {
    pub async fn start(exchanges: Vec<Exchange>, token: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind replay server");
        let origin = format!("http://{}", listener.local_addr().expect("replay address"));
        let state = Arc::new(Mutex::new(ServerState {
            exchanges,
            ..ServerState::default()
        }));
        let (arrived, arrivals) = tokio::sync::watch::channel(0usize);
        let arrived = Arc::new(arrived);
        let task = {
            let state = state.clone();
            let origin = origin.clone();
            let token = token.to_owned();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let state = state.clone();
                    let origin = origin.clone();
                    let token = token.clone();
                    let arrived = arrived.clone();
                    tokio::spawn(
                        async move { serve(stream, &state, &arrived, &origin, &token).await },
                    );
                }
            })
        };
        Self {
            origin,
            token: token.to_owned(),
            state,
            arrivals,
            task,
        }
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    /// The requests received so far.
    pub fn received(&self) -> Vec<ReceivedRequest> {
        self.lock().received.clone()
    }

    /// Wait until `count` requests have arrived.
    pub async fn arrived(&self, count: usize) {
        let mut arrivals = self.arrivals.clone();
        arrivals
            .wait_for(|seen| *seen >= count)
            .await
            .expect("replay server is running");
    }

    /// Every exchange was used, nothing extra arrived and nothing mismatched.
    pub fn finish(&self) -> Result<(), String> {
        let state = self.lock();
        let mut problems = state.mismatches.clone();
        if state.next < state.exchanges.len() {
            problems.push(format!(
                "{} recorded exchange(s) never requested, first: {} {}",
                state.exchanges.len() - state.next,
                state.exchanges[state.next].request.method,
                state.exchanges[state.next].request.path
            ));
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(redact(&problems.join("; "), &self.token))
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Drop for ReplayServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(
    mut stream: TcpStream,
    state: &Mutex<ServerState>,
    arrived: &tokio::sync::watch::Sender<usize>,
    origin: &str,
    token: &str,
) {
    let Some(received) = read_request(&mut stream).await else {
        return;
    };
    let lock = || {
        state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let exchange = {
        let mut state = lock();
        state.received.push(received.clone());
        arrived.send_replace(state.received.len());
        let index = state.next;
        match state.exchanges.get(index).cloned() {
            None => {
                state.mismatches.push(format!(
                    "unexpected request {} {}",
                    received.method, received.target
                ));
                None
            }
            Some(exchange) => {
                state.next += 1;
                match compare(&exchange.request, &received, origin, token) {
                    Ok(()) => Some(exchange),
                    Err(problem) => {
                        state
                            .mismatches
                            .push(format!("exchange {index}: {problem}"));
                        None
                    }
                }
            }
        }
    };
    let Some(exchange) = exchange else {
        let _ = write_response(&mut stream, MISMATCH_STATUS, &[], b"replay mismatch").await;
        return;
    };
    match exchange.response.action {
        Some(ResponseAction::Close) => return,
        Some(ResponseAction::Stall) => std::future::pending::<()>().await,
        None => {}
    }
    if let Some(gate) = &exchange.response.gate {
        let _permit = gate.acquire().await;
    }
    let response = &exchange.response;
    let mut headers: Vec<(String, String)> = response
        .headers
        .iter()
        .map(|[name, value]| (name.clone(), fill(value, origin, token)))
        .collect();
    let body = match (&response.json, &response.body) {
        (Some(json), _) => {
            headers.push(("content-type".into(), "application/json".into()));
            serde_json::to_vec(&fill_json(json, origin, token)).expect("fixture json")
        }
        (None, Some(body)) => fill(body, origin, token).into_bytes(),
        (None, None) => match &response.body_base64 {
            Some(encoded) => {
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .expect("fixture bodyBase64")
            }
            None => Vec::new(),
        },
    };
    let _ = write_response(&mut stream, response.status, &headers, &body).await;
}

async fn read_request(stream: &mut TcpStream) -> Option<ReceivedRequest> {
    let mut raw = Vec::new();
    let mut buffer = [0u8; 8192];
    let head_end = loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if raw.len() > MAX_HEAD_BYTES {
            return None;
        }
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&buffer[..read]);
    };
    let head = std::str::from_utf8(&raw[..head_end]).ok()?.to_owned();
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let method = start.next()?.to_owned();
    let target = start.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    if length > MAX_BODY_BYTES {
        return None;
    }
    while raw.len() < head_end + length {
        let read = stream.read(&mut buffer).await.ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&buffer[..read]);
    }
    Some(ReceivedRequest {
        method,
        target,
        headers,
        body: raw[head_end..head_end + length].to_vec(),
        raw,
    })
}

async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    headers: &[(String, String)],
    body: &[u8],
) -> std::io::Result<()> {
    let mut out = format!("HTTP/1.1 {status} Replay\r\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str(&format!(
        "content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    ));
    stream.write_all(out.as_bytes()).await?;
    stream.write_all(body).await?;
    stream.shutdown().await
}

fn compare(
    expected: &ExpectedRequest,
    received: &ReceivedRequest,
    origin: &str,
    token: &str,
) -> Result<(), String> {
    if expected.method != received.method {
        return Err(format!(
            "method {} != recorded {}",
            received.method, expected.method
        ));
    }
    let path = fill(&expected.path, origin, token);
    if path != received.target {
        return Err(format!("path {} != recorded {path}", received.target));
    }
    for (name, value) in &expected.headers {
        let value = fill(value, origin, token);
        match received.header(name) {
            Some(sent) if sent == value => {}
            Some(_) => return Err(format!("header {name} differs from the recording")),
            None => return Err(format!("header {name} missing")),
        }
    }
    for name in &expected.absent_headers {
        if received.header(name).is_some() {
            return Err(format!("header {name} must not be sent"));
        }
    }
    if let Some(json) = &expected.json {
        let sent: Value =
            serde_json::from_slice(&received.body).map_err(|_| "body is not JSON".to_owned())?;
        if sent != fill_json(json, origin, token) {
            return Err(format!("JSON body differs from the recording: {sent}"));
        }
    }
    if let Some(body) = &expected.body
        && received.body != fill(body, origin, token).as_bytes()
    {
        return Err("body differs from the recording".to_owned());
    }
    Ok(())
}

fn fill(text: &str, origin: &str, token: &str) -> String {
    text.replace("{{origin}}", origin)
        .replace("{{token}}", token)
}

fn fill_json(value: &Value, origin: &str, token: &str) -> Value {
    match value {
        Value::String(s) => Value::String(fill(s, origin, token)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| fill_json(v, origin, token)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), fill_json(v, origin, token)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn redact(text: &str, token: &str) -> String {
    let replaced = if token.is_empty() {
        text.to_owned()
    } else {
        text.replace(token, "{{token}}")
    };
    goat2_secret_redaction::redact_text(&replaced)
}

/// The helper RPC a fixture replaces and the answer the host got from `HelperBackend`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HelperRpc {
    pub method: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub result: Option<Value>,
    /// A [forge_error_code].
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ContractFixture {
    pub name: String,
    pub provider: String,
    pub rpc: HelperRpc,
    pub exchanges: Vec<Exchange>,
}

impl ContractFixture {
    /// Load `tests/fixtures/forge-contract/<relative>` from this crate.
    pub fn load(relative: &str) -> Self {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/forge-contract")
            .join(relative);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read fixture {}: {error}", path.display()));
        Self::parse(&text).unwrap_or_else(|error| panic!("fixture {}: {error}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        // Keep unanchored forge-token checks alongside `HighConfidenceOnly`: `parse` inspects raw
        // JSON text where escapes such as `\n`, `\t`, `\u001b[31m`, or `%3A` can sit immediately
        // before a token prefix and suppress boundary-anchored rules in `rules.json`.
        static EXTRA_LIVE_TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r"gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|ATBB[A-Za-z0-9]{20,}|(?i:bearer|token|basic) +[A-Za-z0-9+/=_-]{16,}",
            )
            .expect("valid replay live token regex")
        });
        if goat2_secret_redaction::find_first_secret_match(
            text,
            goat2_secret_redaction::SecretMatchScope::HighConfidenceOnly,
        )
        .is_some()
            || EXTRA_LIVE_TOKEN.is_match(text)
        {
            return Err("fixture holds what looks like a real token; use {{token}}".to_owned());
        }
        let fixture: Self = serde_json::from_str(text).map_err(|error| error.to_string())?;
        if fixture.rpc.result.is_some() == fixture.rpc.error.is_some() {
            return Err("rpc needs exactly one of result and error".to_owned());
        }
        Ok(fixture)
    }
}

/// What the native call under test gets.
pub(crate) struct ReplayTarget {
    pub origin: String,
    pub token: SecretValue,
    /// `rpc.params` with placeholders filled.
    pub params: Value,
}

/// Run `call` against the fixture's exchanges and compare its answer with the helper's.
pub(crate) async fn run_contract<F, Fut>(
    fixture: &ContractFixture,
    token: &str,
    call: F,
) -> Result<Vec<ReceivedRequest>, String>
where
    F: FnOnce(ReplayTarget) -> Fut,
    Fut: Future<Output = Result<Value, ForgeError>>,
{
    let server = ReplayServer::start(fixture.exchanges.clone(), token).await;
    let origin = server.origin().to_owned();
    let actual = call(ReplayTarget {
        origin: origin.clone(),
        token: SecretValue::new(token),
        params: fill_json(&fixture.rpc.params, &origin, token),
    })
    .await;
    let mut problems = Vec::new();
    if let Err(problem) = server.finish() {
        problems.push(problem);
    }
    match (&fixture.rpc.result, &fixture.rpc.error, actual) {
        (Some(expected), _, Ok(actual)) => {
            if !token.is_empty() && actual.to_string().contains(token) {
                problems.push("the answer contains the token".to_owned());
            }
            let expected = fill_json(expected, &origin, token);
            if actual != expected {
                problems.push(format!(
                    "answer differs from the helper's: native {} helper {}",
                    actual, expected
                ));
            }
        }
        (Some(_), _, Err(error)) => problems.push(format!(
            "native failed with {} where the helper answered",
            forge_error_code(&error)
        )),
        (None, Some(code), Ok(_)) => problems.push(format!(
            "native answered where the helper failed with {code}"
        )),
        (None, Some(code), Err(error)) => {
            if forge_error_code(&error) != code {
                problems.push(format!(
                    "native failed with {} where the helper failed with {code}",
                    forge_error_code(&error)
                ));
            }
        }
        (None, None, _) => problems.push("fixture has neither result nor error".to_owned()),
    }
    if problems.is_empty() {
        Ok(server.received())
    } else {
        let label = format!(
            "{} [{} {}]: ",
            fixture.name, fixture.provider, fixture.rpc.method
        );
        Err(redact(&(label + &problems.join("; ")), token))
    }
}

/// The host-side failure a fixture records, as the helper wire code it came from where there is one.
pub(crate) fn forge_error_code(error: &ForgeError) -> &'static str {
    match error {
        ForgeError::SurfaceClosed => "surface_closed",
        ForgeError::Invalidated => "invalidated",
        ForgeError::Unavailable => "unavailable",
        ForgeError::Unauthenticated => "unauthenticated",
        ForgeError::Forbidden => "forbidden",
        ForgeError::WritePrecondition => "write_precondition",
        ForgeError::BadRequest => "bad_request",
        ForgeError::NoRepository => "no_repository",
        ForgeError::NotFound => "not_found",
        ForgeError::Cancelled => "cancelled",
        ForgeError::Timeout => "timeout",
        ForgeError::PayloadTooLarge => "payload_too_large",
        ForgeError::OriginViewerUnavailable => "origin_viewer_unavailable",
        ForgeError::CheckoutUnsupported => "checkout_unsupported",
        ForgeError::Transport => "transport",
        ForgeError::PartialRerunUnknown { .. } => "result_unknown",
        ForgeError::Busy => "busy",
        ForgeError::RateLimited { .. } => "rate_limited",
        ForgeError::BackendFailed => "backend_failed",
    }
}

#[cfg(test)]
mod redaction_tests {
    use super::{ContractFixture, redact};

    #[test]
    fn parse_refuses_shared_secret_prefixes_and_bitbucket_tokens() {
        let fixture = |val: &str| {
            format!(
                r#"{{"name":"n","provider":"p","rpc":{{"method":"m","result":{{}}}},"exchanges":[{{"request":{{"method":"GET","path":"/","headers":{{"x-test":"{val}"}}}},"response":{{"status":200}}}}]}}"#
            )
        };
        for secret in [
            "sk-abcdefghijklmnop",
            "AKIAIOSFODNN7EXAMPLE",
            "xoxb-1234567890-abcdef",
            "ATBB0123456789abcdefghij",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            r"line\nghp_abcdefghijklmnopqrstuvwxyz0123456789",
            r"line\tgithub_pat_11ABCDEFGHIJKLMNOPQRSTUV",
            r"\u001b[31mglpat-abcdefghijklmnopqrstuvwx",
            "%3Aghs_abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            let err = ContractFixture::parse(&fixture(secret)).unwrap_err();
            assert!(err.contains("looks like a real token"), "{secret}: {err}");
        }
        assert!(ContractFixture::parse(&fixture("{{token}}")).is_ok());
    }

    #[test]
    fn redact_replaces_replay_token_and_shared_secrets() {
        let out = redact(
            "tok canary-secret and ghp_0123456789abcdefghij",
            "canary-secret",
        );
        assert!(out.contains("{{token}}"), "{out}");
        assert!(!out.contains("canary-secret"), "{out}");
        assert!(!out.contains("ghp_0123456789abcdefghij"), "{out}");
    }
}
