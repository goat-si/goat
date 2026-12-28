//! The client side of a Streamable-HTTP MCP endpoint: one session, its answers as they arrive, and a new session when
//! the server ended the old one.

use super::{
    BridgeError, ErrorKind, HttpTimeouts, LISTEN_REQUEST_TIMEOUT, MAX_RESPONSE_BYTES,
    MAX_SSE_EVENT_SIZE, REQUEST_TIMEOUT_ENV, handoff_wait_timeout, is_subscriptions_listen,
    parse_env_ms,
    session_recovery::{self, RecoveryBreaker},
    tool_preflight::{self, ToolIndex},
    transport_error, unknown_outcome,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    future::{Future, Ready, ready},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    session: Option<String>,
    version: Option<String>,
    /// What the client sent in its `initialize`, for a session the server ended.
    init: Option<Value>,
}
/// Authenticated session relay. v1 AcpMcpStdioBridge.ts:126-207.
#[derive(Clone)]
pub struct HttpRelay {
    client: reqwest::Client,
    endpoint: String,
    authorization: String,
    request_timeout: Duration,
    explicit_request_timeout: bool,
    state: Arc<Mutex<State>>,
    /// Held while a new session is opened, so calls that lost the same one wait for it.
    recovery: Arc<tokio::sync::Mutex<RecoveryBreaker>>,
    /// The tools the endpoint listed. GOAT's own endpoint checks their arguments itself: it also takes older names that
    /// its schemas do not list, which a check here would refuse.
    tools: Arc<Mutex<ToolIndex>>,
}
impl HttpRelay {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn tools(&self) -> MutexGuard<'_, ToolIndex> {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn new(endpoint: impl Into<String>, authorization: impl Into<String>) -> Self {
        let timeouts = HttpTimeouts::from_env();
        let explicit = parse_env_ms(REQUEST_TIMEOUT_ENV).is_some();
        Self::build(endpoint, authorization, timeouts, explicit)
    }
    pub fn with_timeouts(
        endpoint: impl Into<String>,
        authorization: impl Into<String>,
        timeouts: HttpTimeouts,
    ) -> Self {
        Self::build(endpoint, authorization, timeouts, true)
    }
    pub(super) fn build(
        endpoint: impl Into<String>,
        authorization: impl Into<String>,
        timeouts: HttpTimeouts,
        explicit_request_timeout: bool,
    ) -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(timeouts.connect)
            // The bearer, session id and body go to this endpoint only: a 3xx is an HTTP error.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("build reqwest client");
        Self {
            client,
            endpoint: endpoint.into(),
            authorization: authorization.into(),
            request_timeout: timeouts.request,
            explicit_request_timeout,
            state: Arc::new(Mutex::new(State::default())),
            recovery: Arc::default(),
            tools: Arc::default(),
        }
    }
    pub(super) fn effective_request_timeout(&self, line: &str) -> Duration {
        if self.explicit_request_timeout {
            return self.request_timeout;
        }
        if is_subscriptions_listen(line) {
            return LISTEN_REQUEST_TIMEOUT;
        }
        match handoff_wait_timeout(line) {
            Some(extended) => extended.max(self.request_timeout),
            None => self.request_timeout,
        }
    }
    fn headers(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let (session, version) = {
            let state = self.state();
            (state.session.clone(), state.version.clone())
        };
        self.headers_of(request, session.as_deref(), version.as_deref())
    }
    fn headers_of(
        &self,
        mut request: reqwest::RequestBuilder,
        session: Option<&str>,
        version: Option<&str>,
    ) -> reqwest::RequestBuilder {
        request = request
            .header("accept", "application/json, text/event-stream")
            .header("authorization", &self.authorization);
        if let Some(id) = session {
            request = request.header("mcp-session-id", id);
        }
        if let Some(version) = version {
            request = request.header("mcp-protocol-version", version);
        }
        request
    }
    /// Sends one line in the current session, and returns that session with the answer.
    async fn post(
        &self,
        line: &str,
    ) -> Result<(reqwest::Response, Option<String>), reqwest::Error> {
        let (session, version) = {
            let state = self.state();
            (state.session.clone(), state.version.clone())
        };
        let request = self.client.post(&self.endpoint);
        let response = self
            .headers_of(request, session.as_deref(), version.as_deref())
            .timeout(self.effective_request_timeout(line))
            .header("content-type", "application/json")
            .body(line.to_owned())
            .send()
            .await?;
        Ok((response, session))
    }
    /// Opens a new session for the one the server ended, unless another call did, and sends line once more. None when
    /// there is no new session: the first answer stands.
    async fn repeat_in_new_session(
        &self,
        line: &str,
        ended: &str,
    ) -> Option<Result<(reqwest::Response, Option<String>), reqwest::Error>> {
        {
            let mut breaker = self.recovery.lock().await;
            if self.state().session.as_deref() == Some(ended) {
                if !breaker.admits(Instant::now()) {
                    note_recovery("session_recovery_paused");
                    return None;
                }
                let limit = session_recovery::HANDSHAKE_TIMEOUT.min(self.request_timeout);
                let opened = tokio::time::timeout(limit, self.open_session_again()).await;
                if !matches!(opened, Ok(Some(()))) {
                    breaker.failed(Instant::now());
                    note_recovery("session_recovery_failed");
                    return None;
                }
            }
        }
        let again = self.post(line).await;
        if let Ok((response, _)) = &again {
            let mut breaker = self.recovery.lock().await;
            if response.status().as_u16() == 404 {
                breaker.failed(Instant::now());
                note_recovery("session_recovery_failed");
            } else {
                breaker.succeeded();
                note_recovery("session_recovered");
            }
        }
        Some(again)
    }
    /// The handshake of a new session with what the client sent in its own.
    async fn open_session_again(&self) -> Option<()> {
        let (params, held) = {
            let state = self.state();
            (state.init.clone()?, state.version.clone())
        };
        let post = |message: Value, session: Option<&str>, version: Option<&str>| {
            self.headers_of(self.client.post(&self.endpoint), session, version)
                .header("content-type", "application/json")
                .body(message.to_string())
                .send()
        };
        let response = post(session_recovery::initialize_again(&params), None, None)
            .await
            .ok()
            .filter(|response| response.status().is_success())?;
        let session = session_header(&response);
        let mut answer = None;
        // The error ends the reading: the server may keep the stream open after the answer.
        let _ = self
            .read(response, false, |payload| {
                if payload["id"] != session_recovery::RECOVERY_ID {
                    return ready(Ok(()));
                }
                answer = Some(payload);
                ready(Err(BridgeError::new(ErrorKind::Protocol, "answered")))
            })
            .await;
        let version = session_recovery::same_version(&answer?, held.as_deref())?;
        post(
            session_recovery::initialized(),
            session.as_deref(),
            Some(&version),
        )
        .await
        .ok()
        .filter(|response| response.status().is_success())?;
        let mut state = self.state();
        state.session = session;
        state.version = Some(version);
        Some(())
    }
    /// Send a raw JSON line, delivering SSE events as they arrive.
    pub async fn send_raw<F: FnMut(Value)>(
        &self,
        line: &str,
        mut emit: F,
    ) -> Result<(), BridgeError> {
        self.send_raw_with(line, |value| -> Ready<Result<(), BridgeError>> {
            emit(value);
            ready(Ok(()))
        })
        .await
    }

    /// Send a JSON-RPC message and collect the response payloads, failing once they pass
    /// `max_bytes` in total (serialized), so a stream of many small SSE events cannot grow
    /// memory without bound. v1 `mcpOverAcpBridge.ts:150` collected the whole stream; GOAT 2 bounds
    /// it (final review 5 finding 1).
    pub async fn send_collect(
        &self,
        line: &str,
        max_bytes: usize,
    ) -> Result<Vec<Value>, BridgeError> {
        let mut payloads = Vec::new();
        let mut total = 0usize;
        self.send_raw_with(line, |payload| {
            total += payload.to_string().len();
            let over = total > max_bytes;
            if !over {
                match payload {
                    Value::Array(entries) => payloads.extend(entries),
                    other => payloads.push(other),
                }
            }
            ready(if over {
                Err(BridgeError::new(
                    ErrorKind::Protocol,
                    format!("GOAT MCP endpoint response exceeds {max_bytes} bytes."),
                ))
            } else {
                Ok(())
            })
        })
        .await?;
        Ok(payloads)
    }
    /// [Self::send_raw] waiting on `emit` for each payload, so a slow consumer slows the read.
    pub async fn send_raw_with<F, Fut>(&self, line: &str, emit: F) -> Result<(), BridgeError>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<(), BridgeError>>,
    {
        let mut message: Value = serde_json::from_str(line).unwrap_or(Value::Null);
        // The gateway checks calls and lists itself: it knows the schemas whole, and this bridge the short ones.
        let by_gateway = self.endpoint.contains(GATEWAY_PATH);
        let (stripped, changes) = {
            let tools = self.tools();
            let stripped = !by_gateway && tools.strip_internal(&mut message);
            (stripped, tools.changes_something(&message))
        };
        let line = if stripped {
            Cow::Owned(message.to_string())
        } else {
            Cow::Borrowed(line)
        };
        let failed = |e| transport_error(e, changes);
        let (mut response, mut session) = self.post(&line).await.map_err(failed)?;
        if response.status().as_u16() == 404
            && let Some(ended) = &session
            && session_recovery::may_repeat(&message)
            && let Some(again) = self.repeat_in_new_session(&line, ended).await
        {
            (response, session) = again.map_err(failed)?;
        }
        let method = message.get("method").and_then(Value::as_str);
        {
            let mut state = self.state();
            if let Some(id) = session_header(&response)
                // A late answer of an ended session does not bring it back.
                && state.session == session
            {
                state.session = Some(id);
            }
            if method == Some("initialize") && response.status().is_success() {
                state.init = message.get("params").cloned();
            }
        }
        let status = response.status();
        if !status.is_success() {
            let mut e = BridgeError::new(
                ErrorKind::Http,
                format!("GOAT MCP endpoint responded with HTTP {}.", status.as_u16()),
            );
            e.status = Some(status.as_u16());
            return Err(e);
        }
        if status.as_u16() == 202 || status.as_u16() == 204 {
            return Ok(());
        }
        let mut emit = emit;
        let first_page = message.pointer("/params/cursor").is_none_or(Value::is_null);
        let lists_tools = method == Some("tools/list");
        // The bridge does not take up an ended stream, so a call it leaves open stays without an answer.
        let mut unanswered = changes;
        self.read(response, changes, |mut payload| {
            self.observe(&payload);
            unanswered = unanswered && !answers(&payload, &message);
            if lists_tools && let Some(result) = payload.get_mut("result") {
                if by_gateway {
                    self.tools().note_page(result, first_page);
                } else {
                    for tool in tool_preflight::ingest_page(&mut self.tools(), result, first_page) {
                        eprintln!("acp-mcp-bridge: {}", tool.details());
                    }
                }
            }
            emit(payload)
        })
        .await?;
        if unanswered {
            return Err(unknown_outcome("The answer ended before the result"));
        }
        Ok(())
    }
    /// Hands each payload of an answer to `emit` as it arrives.
    async fn read<F, Fut>(
        &self,
        mut response: reqwest::Response,
        changes: bool,
        mut emit: F,
    ) -> Result<(), BridgeError>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<(), BridgeError>>,
    {
        let sse = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .eq_ignore_ascii_case("text/event-stream");
        let mut bytes = Vec::new();
        let mut data = Vec::<String>::new();
        let mut event_size = 0usize;
        let mut skip_lf = false;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| transport_error(e, changes))?
        {
            if !sse {
                if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    return Err(BridgeError::new(
                        ErrorKind::Transport,
                        "GOAT MCP endpoint response exceeds the maximum size",
                    ));
                }
                bytes.extend_from_slice(&chunk);
                continue;
            }
            for &byte in &chunk {
                if skip_lf {
                    skip_lf = false;
                    if byte == b'\n' {
                        continue;
                    }
                }
                if byte == b'\r' || byte == b'\n' {
                    if byte == b'\r' {
                        skip_lf = true;
                    }
                    let line = String::from_utf8_lossy(&bytes).into_owned();
                    bytes.clear();
                    if line.is_empty() {
                        let joined = data.join("\n");
                        data.clear();
                        event_size = 0;
                        if !joined.is_empty() {
                            let value = serde_json::from_str(&joined).map_err(|e| {
                                BridgeError::new(ErrorKind::Transport, e.to_string())
                            })?;
                            emit(value).await?;
                        }
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push(value.trim_start().to_owned());
                    }
                } else {
                    bytes.push(byte);
                    event_size += 1;
                    if event_size > MAX_SSE_EVENT_SIZE {
                        return Err(BridgeError::new(
                            ErrorKind::Transport,
                            "SSE event exceeds the maximum size",
                        ));
                    }
                }
            }
        }
        if !sse && !String::from_utf8_lossy(&bytes).trim().is_empty() {
            let value = serde_json::from_slice(&bytes)
                .map_err(|e| BridgeError::new(ErrorKind::Transport, e.to_string()))?;
            emit(value).await?;
        }
        Ok(())
    }
    fn observe(&self, value: &Value) {
        for entry in value
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(value))
        {
            if let Some(version) = entry
                .pointer("/result/protocolVersion")
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
            {
                self.state().version = Some(version.to_owned());
            }
        }
    }
    /// Best-effort DELETE of the session. v1 AcpMcpStdioBridge.ts:195-205.
    pub async fn terminate(&self) {
        if self.state().session.is_none() {
            return;
        }
        let _ = self
            .headers(self.client.delete(&self.endpoint))
            .timeout(self.request_timeout)
            .send()
            .await;
    }
    /// DELETE the session and report the outcome (v1 mcpOverAcpBridge.ts:189-221): a transport
    /// failure or a status other than 2xx/404 is an error, so the caller can keep the session and
    /// retry. Without a session there is nothing to end.
    pub async fn terminate_checked(&self) -> Result<(), BridgeError> {
        if self.state().session.is_none() {
            return Ok(());
        }
        let response = self
            .headers(self.client.delete(&self.endpoint))
            .timeout(self.request_timeout)
            .send()
            .await
            .map_err(|e| transport_error(e, false))?;
        let status = response.status();
        if status.is_success() || status.as_u16() == 404 {
            return Ok(());
        }
        let mut error = BridgeError::new(
            ErrorKind::Http,
            format!(
                "GOAT MCP endpoint rejected disconnect with HTTP {}.",
                status.as_u16()
            ),
        );
        error.status = Some(status.as_u16());
        Err(error)
    }
}
/// Path of the host's gateway to other MCP servers.
const GATEWAY_PATH: &str = "/mcp/gateway/";

fn session_header(response: &reqwest::Response) -> Option<String> {
    let id = response.headers().get("mcp-session-id")?;
    id.to_str().ok().map(str::to_owned)
}

/// Whether payload answers a request in message.
fn answers(payload: &Value, message: &Value) -> bool {
    let items = |value: &Value| match value {
        Value::Array(items) => items.clone(),
        item => vec![item.clone()],
    };
    let asked = items(message);
    items(payload).iter().any(|answer| {
        answer.get("method").is_none()
            && answer
                .get("id")
                .is_some_and(|id| asked.iter().any(|m| m.get("id") == Some(id)))
    })
}

/// One line on stderr, which the engine keeps with the session's log.
fn note_recovery(state: &str) {
    eprintln!("acp-mcp-bridge: {}", json!({"event": state, "status": 404}));
}
