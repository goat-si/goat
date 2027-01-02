//! The client side of a Streamable-HTTP MCP endpoint: one session, its answers as they arrive, and a new session when
//! the server ended the old one.

use super::{
    BridgeError, ErrorKind, HttpTimeouts, LISTEN_REQUEST_TIMEOUT, MAX_RESPONSE_BYTES,
    MAX_SSE_EVENT_SIZE, REQUEST_TIMEOUT_ENV,
    endpoint_url::Checks,
    failed_answer, handoff_wait_timeout, is_subscriptions_listen, parse_env_ms,
    session_recovery::{self, RecoveryBreaker},
    tool_preflight::{self, Refusal, ToolIndex},
    transport_error, unknown_outcome,
};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashSet, VecDeque},
    future::{Future, Ready, ready},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// Maximum cancelled JSON-RPC request IDs retained to prevent replaying cancelled in-flight
/// tool calls after bridge session reconnect.
const MAX_CANCELLED_IDS: usize = 4_096;

#[derive(Default)]
struct State {
    session: Option<String>,
    version: Option<String>,
    /// What the client sent in its `initialize`, for a session the server ended.
    init: Option<Value>,
    /// The client ends the session, so none is opened in its place.
    closed: bool,
    /// Canonical JSON-encoded IDs of requests cancelled via `notifications/cancelled`.
    cancelled_set: HashSet<String>,
    cancelled_order: VecDeque<String>,
}
/// Authenticated session relay. v1 AcpMcpStdioBridge.ts:126-207.
#[derive(Clone)]
pub struct HttpRelay {
    client: reqwest::Client,
    endpoint: String,
    authorization: String,
    connect_timeout: Duration,
    request_timeout: Duration,
    explicit_request_timeout: bool,
    state: Arc<Mutex<State>>,
    /// Held while a new session is opened, so calls that lost the same one wait for it.
    recovery: Arc<tokio::sync::Mutex<RecoveryBreaker>>,
    /// The tools the endpoint listed.
    tools: Arc<Mutex<ToolIndex>>,
    checks: Checks,
}
impl HttpRelay {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn tools(&self) -> MutexGuard<'_, ToolIndex> {
        self.tools.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Record a `notifications/cancelled` request ID (preserving numeric vs string JSON typing)
    /// so cancelled in-flight tool calls are NEVER replayed after bridge reconnect.
    pub fn record_cancelled_request_id(&self, id: &Value) {
        if id.is_null() {
            return;
        }
        let key = id.to_string();
        let mut state = self.state();
        if state.cancelled_set.insert(key.clone()) {
            state.cancelled_order.push_back(key);
            while state.cancelled_order.len() > MAX_CANCELLED_IDS {
                if let Some(oldest) = state.cancelled_order.pop_front() {
                    state.cancelled_set.remove(&oldest);
                }
            }
        }
    }
    /// True when `id` was previously recorded from `notifications/cancelled`.
    pub fn is_request_cancelled(&self, id: &Value) -> bool {
        !id.is_null() && self.state().cancelled_set.contains(&id.to_string())
    }
    fn record_cancelled_in_message(&self, message: &Value) {
        for item in items(message) {
            if item.get("id").is_none()
                && item.get("method").and_then(Value::as_str) == Some("notifications/cancelled")
                && let Some(req_id) = item.pointer("/params/requestId")
            {
                self.record_cancelled_request_id(req_id);
            }
        }
    }
    /// Filter out any cancelled request IDs before replaying on a newly recovered session.
    /// Returns `None` when every repeatable request in `message` was cancelled.
    fn filter_replay_line(&self, message: &Value, line: &str) -> Option<String> {
        let state = self.state();
        if state.cancelled_set.is_empty() {
            return Some(line.to_owned());
        }
        match message {
            Value::Array(entries) => {
                let kept: Vec<Value> = entries
                    .iter()
                    .filter(|entry| {
                        entry
                            .get("id")
                            .filter(|id| !id.is_null())
                            .is_none_or(|id| !state.cancelled_set.contains(&id.to_string()))
                    })
                    .cloned()
                    .collect();
                let filtered = Value::Array(kept);
                session_recovery::may_repeat(&filtered).then(|| filtered.to_string())
            }
            single => {
                if single
                    .get("id")
                    .filter(|id| !id.is_null())
                    .is_some_and(|id| state.cancelled_set.contains(&id.to_string()))
                {
                    None
                } else {
                    Some(line.to_owned())
                }
            }
        }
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
        let endpoint = endpoint.into();
        Self {
            client,
            checks: Checks::of(&endpoint),
            endpoint,
            authorization: authorization.into(),
            connect_timeout: timeouts.connect,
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
    async fn post(&self, line: &str) -> Result<(reqwest::Response, Option<String>), BridgeError> {
        if crate::endpoint_url::has_unresolved_secret_placeholder(&self.endpoint)
            || crate::endpoint_url::has_unresolved_secret_placeholder(&self.authorization)
        {
            return Err(BridgeError::new(
                ErrorKind::Protocol,
                "Refusing to dial MCP endpoint with an unresolved secret placeholder.",
            ));
        }
        let (session, version) = {
            let state = self.state();
            (state.session.clone(), state.version.clone())
        };
        let builder = self
            .headers_of(
                self.client.post(&self.endpoint),
                session.as_deref(),
                version.as_deref(),
            )
            .header("content-type", "application/json")
            .body(line.to_owned());
        let response = if is_subscriptions_listen(line) {
            tokio::time::timeout(self.connect_timeout, builder.send())
                .await
                .map_err(|_| {
                    BridgeError::new(
                        ErrorKind::Transport,
                        "Timed out opening SSE stream to GOAT MCP endpoint.",
                    )
                })?
                .map_err(|e| transport_error(e, false))?
        } else {
            builder
                .timeout(self.effective_request_timeout(line))
                .send()
                .await
                .map_err(|e| transport_error(e, false))?
        };
        Ok((response, session))
    }
    /// Opens a new session for the one the server ended, unless another call did, and sends line once more. None when
    /// there is no new session or every request in `message` was cancelled: the first answer stands or cancellation wins.
    async fn repeat_in_new_session(
        &self,
        message: &Value,
        line: &str,
        ended: &str,
    ) -> Option<Result<(reqwest::Response, Option<String>), BridgeError>> {
        self.filter_replay_line(message, line)?;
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
        if self.state().closed {
            return None;
        }
        // Re-check after session recovery in case `notifications/cancelled` arrived while
        // the recovery handshake was in flight.
        let replay_line = self.filter_replay_line(message, line)?;
        let again = self.post(&replay_line).await;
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
        {
            let mut state = self.state();
            if !state.closed {
                state.session = session;
                state.version = Some(version);
                return Some(());
            }
        }
        // The client ended its session meanwhile, so nobody would end this one.
        if session.is_some() {
            let request = self.client.delete(&self.endpoint);
            let request = self.headers_of(request, session.as_deref(), Some(&version));
            let _ = request.send().await;
        }
        None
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
    /// [Self::send_raw] waiting on emit for each payload, so a slow consumer slows the read. A request gets one answer:
    /// the server's, or the error returned here. In a batch the requests without an answer get theirs through emit.
    pub async fn send_raw_with<F, Fut>(&self, line: &str, mut emit: F) -> Result<(), BridgeError>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<(), BridgeError>>,
    {
        let mut message: Value = serde_json::from_str(line).map_err(|err| {
            BridgeError::new(
                ErrorKind::Protocol,
                format!("GOAT MCP bridge refused malformed JSON payload: {err}"),
            )
        })?;
        let mut open = requests_in(&message);
        if let Err(err) = crate::tool_arg_repair::reject_duplicate_keys_in_json(line) {
            if open.is_empty() {
                return Err(BridgeError::new(ErrorKind::Protocol, err.to_string()));
            }
            for id in open {
                emit(err.answer(id)).await?;
            }
            return Ok(());
        }
        self.record_cancelled_in_message(&message);
        let has_tool_call = items(&message)
            .iter()
            .any(|item| item.get("method").and_then(Value::as_str) == Some("tools/call"));
        let mut modified = false;
        let sanitize_result = {
            let tools = self.tools();
            if self.checks != Checks::Gateway {
                let res = tools.sanitize_tool_call(&mut message);
                let stripped = tools.strip_internal(&mut message);
                res.map(|reports| (reports, stripped))
            } else {
                tools
                    .sanitize_stringified_tool_calls(&mut message)
                    .map(|reports| (reports, false))
            }
        };
        match sanitize_result {
            Ok((reports, stripped_internal)) => {
                if stripped_internal || !reports.is_empty() {
                    modified = true;
                }
                for report in &reports {
                    for event in report.telemetry_events() {
                        eprintln!("acp-mcp-bridge: {event}");
                    }
                }
            }
            Err(err) => {
                if open.is_empty() {
                    return Err(BridgeError::new(ErrorKind::Protocol, err.to_string()));
                }
                for id in open {
                    emit(err.answer(id)).await?;
                }
                return Ok(());
            }
        }
        if let Some(refusal) = self.refusal(&message) {
            if open.is_empty() {
                return Err(BridgeError::new(ErrorKind::Protocol, refusal.message()));
            }
            for id in open {
                emit(refusal.answer(id)).await?;
            }
            return Ok(());
        }
        let changes = self.tools().changes_something(&message);
        // Canonically re-serialize any modified or tools/call payload so upstream never sees raw
        // uninspected bytes.
        let line = if modified || has_tool_call {
            Cow::Owned(message.to_string())
        } else {
            Cow::Borrowed(line)
        };
        let expects_answers = !open.is_empty();
        let end = self
            .exchange(&message, &line, changes, &mut open, &mut emit)
            .await;
        let failure = match end {
            Err(End::Consumer(e)) => return Err(e),
            // Everything was answered before the stream broke.
            Err(End::Source(_)) if expects_answers && open.is_empty() => return Ok(()),
            Err(End::Source(e)) => e,
            // StreamableHTTP POST text/event-stream terminated without a resumption token ID
            // before answering the request: fail immediately without retrying or resuming.
            Ok(outcome) if !open.is_empty() && outcome.sse && !outcome.saw_sse_event_id => {
                if changes {
                    unknown_outcome(
                        "StreamableHTTP text/event-stream terminated without a resumption token ID before answering the request",
                    )
                } else {
                    BridgeError::new(
                        ErrorKind::Transport,
                        "StreamableHTTP text/event-stream terminated without a resumption token ID before answering the request.",
                    )
                }
            }
            // The bridge does not take up an ended stream, so any request left open gets an error
            // instead of hanging the caller (unknown_outcome when the call may have changed state).
            Ok(_) if !open.is_empty() => {
                if changes {
                    unknown_outcome("The answer ended before the result")
                } else {
                    BridgeError::new(
                        ErrorKind::Transport,
                        "GOAT MCP endpoint ended the response before answering the request.",
                    )
                }
            }
            Ok(_) => return Ok(()),
        };
        if !message.is_array() {
            return Err(failure);
        }
        for id in open {
            emit(failed_answer(id, &failure)).await?;
        }
        Ok(())
    }
    /// Why message does not leave.
    fn refusal(&self, message: &Value) -> Option<Refusal> {
        if self.checks == Checks::Gateway {
            return None;
        }
        let tools = self.tools();
        items(message)
            .iter()
            .filter_map(|item| tools.check(item).err())
            .find(|refusal| {
                self.checks == Checks::Bridge || matches!(refusal, Refusal::Quarantined { .. })
            })
    }
    /// Sends message and hands its answers to emit. What is left in open got none.
    async fn exchange<F, Fut>(
        &self,
        message: &Value,
        line: &str,
        changes: bool,
        open: &mut Vec<Value>,
        emit: &mut F,
    ) -> Result<ReadOutcome, End>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<(), BridgeError>>,
    {
        let map_err = |e: BridgeError| {
            let mapped = if changes && e.kind == ErrorKind::Transport && !e.message.contains("SSE")
            {
                unknown_outcome(&e.message)
            } else {
                e
            };
            End::Source(mapped)
        };
        let (mut response, mut session) = self.post(line).await.map_err(map_err)?;
        if response.status().as_u16() == 404
            && let Some(ended) = &session
            && session_recovery::may_repeat(message)
        {
            if let Some(again) = self.repeat_in_new_session(message, line, ended).await {
                // Drop any batch entries that were cancelled and filtered out of the replay so
                // they are not falsely reported as `unknown_outcome`.
                open.retain(|id| !self.is_request_cancelled(id));
                (response, session) = again.map_err(map_err)?;
            } else if open.iter().all(|id| self.is_request_cancelled(id)) && !open.is_empty() {
                return Err(End::Source(BridgeError::new(
                    ErrorKind::Protocol,
                    "GOAT MCP request was cancelled and not replayed after session reconnect.",
                )));
            }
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
                state.closed = false;
                state.cancelled_set.clear();
                state.cancelled_order.clear();
            }
        }
        let status = response.status();
        if !status.is_success() {
            let mut e = BridgeError::new(
                ErrorKind::Http,
                format!("GOAT MCP endpoint responded with HTTP {}.", status.as_u16()),
            );
            e.status = Some(status.as_u16());
            return Err(End::Source(e));
        }
        if status.as_u16() == 202 || status.as_u16() == 204 {
            return Ok(ReadOutcome::default());
        }
        let first_page = message.pointer("/params/cursor").is_none_or(Value::is_null);
        let lists_tools = method == Some("tools/list");
        let read = self.read(response, changes, |mut payload| {
            self.observe(&payload);
            for item in items(&payload) {
                if item.get("method").is_none() {
                    open.retain(|id| item.get("id") != Some(id));
                }
            }
            if lists_tools && let Some(result) = payload.get_mut("result") {
                if self.checks == Checks::Gateway {
                    self.tools().note_page(result, first_page);
                } else {
                    for tool in tool_preflight::ingest_page(&mut self.tools(), result, first_page) {
                        eprintln!("acp-mcp-bridge: {}", tool.details());
                    }
                }
            }
            emit(payload)
        });
        read.await.map_err(|end| match end {
            // The server took the call: whatever is wrong with its answer, the call may have run.
            End::Source(e) if changes && e.kind != ErrorKind::UnknownOutcome => {
                End::Source(unknown_outcome(&e.message))
            }
            end => end,
        })
    }
    /// Hands each payload of an answer to `emit` as it arrives.
    async fn read<F, Fut>(
        &self,
        mut response: reqwest::Response,
        changes: bool,
        mut emit: F,
    ) -> Result<ReadOutcome, End>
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
        let mut saw_sse_event_id = false;
        let mut bytes = Vec::new();
        let mut data = Vec::<String>::new();
        let mut event_size = 0usize;
        let mut skip_lf = false;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| End::Source(transport_error(e, changes)))?
        {
            if !sse {
                if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
                    return Err(End::Source(BridgeError::new(
                        ErrorKind::Transport,
                        "GOAT MCP endpoint response exceeds the maximum size",
                    )));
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
                                End::Source(BridgeError::new(ErrorKind::Transport, e.to_string()))
                            })?;
                            emit(value).await.map_err(End::Consumer)?;
                        }
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push(value.trim_start().to_owned());
                    } else if let Some(raw_id) = line.strip_prefix("id:") {
                        let token = raw_id.strip_prefix(' ').unwrap_or(raw_id);
                        if !token.is_empty() && !token.contains('\0') {
                            saw_sse_event_id = true;
                        }
                    }
                } else {
                    bytes.push(byte);
                    event_size += 1;
                    if event_size > MAX_SSE_EVENT_SIZE {
                        return Err(End::Source(BridgeError::new(
                            ErrorKind::Transport,
                            "SSE event exceeds the maximum size",
                        )));
                    }
                }
            }
        }
        if sse {
            if !bytes.is_empty() {
                let line = String::from_utf8_lossy(&bytes);
                if let Some(value) = line.strip_prefix("data:") {
                    data.push(value.trim_start().to_owned());
                } else if let Some(raw_id) = line.strip_prefix("id:") {
                    let token = raw_id.strip_prefix(' ').unwrap_or(raw_id);
                    if !token.is_empty() && !token.contains('\0') {
                        saw_sse_event_id = true;
                    }
                }
            }
            if !data.is_empty() {
                let joined = data.join("\n");
                if !joined.is_empty() {
                    let value = serde_json::from_str(&joined).map_err(|e| {
                        End::Source(BridgeError::new(ErrorKind::Transport, e.to_string()))
                    })?;
                    emit(value).await.map_err(End::Consumer)?;
                }
            }
        } else if !String::from_utf8_lossy(&bytes).trim().is_empty() {
            let value = serde_json::from_slice(&bytes)
                .map_err(|e| End::Source(BridgeError::new(ErrorKind::Transport, e.to_string())))?;
            emit(value).await.map_err(End::Consumer)?;
        }
        Ok(ReadOutcome {
            sse,
            saw_sse_event_id,
        })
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
        self.state().closed = true;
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
        let mut closing = Closing::start(self);
        if self.state().session.is_none() {
            closing.ended = true;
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
            closing.ended = true;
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
fn session_header(response: &reqwest::Response) -> Option<String> {
    let id = response.headers().get("mcp-session-id")?;
    id.to_str().ok().map(str::to_owned)
}

/// Framing summary returned by [`HttpRelay::read`].
#[derive(Debug, Default, Clone, Copy)]
struct ReadOutcome {
    sse: bool,
    saw_sse_event_id: bool,
}

/// Why an exchange ended early.
enum End {
    /// The endpoint, or the way to it.
    Source(BridgeError),
    /// Whoever takes the answers.
    Consumer(BridgeError),
}

/// The messages of a body.
fn items(message: &Value) -> &[Value] {
    match message {
        Value::Array(items) => items,
        item => std::slice::from_ref(item),
    }
}

/// The ids of the requests in message.
fn requests_in(message: &Value) -> Vec<Value> {
    items(message)
        .iter()
        .filter(|item| item.get("method").is_some())
        .filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned())
        .collect()
}

/// Marks the relay as closed. A session that could not be ended stays usable.
struct Closing<'a> {
    relay: &'a HttpRelay,
    ended: bool,
}

impl<'a> Closing<'a> {
    fn start(relay: &'a HttpRelay) -> Self {
        relay.state().closed = true;
        Self {
            relay,
            ended: false,
        }
    }
}

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        if !self.ended {
            self.relay.state().closed = false;
        }
    }
}

/// One line on stderr, which the engine keeps with the session's log.
fn note_recovery(state: &str) {
    eprintln!("acp-mcp-bridge: {}", json!({"event": state, "status": 404}));
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;

    fn http_reply(stream: &mut TcpStream, status: &str, headers: &str, body: &str) {
        let len = body.len();
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {len}\r\nConnection: close\r\n\r\n{body}"
        );
        let _ = stream.flush();
    }

    fn test_relay(endpoint: String) -> HttpRelay {
        let timeouts = HttpTimeouts {
            connect: Duration::from_secs(2),
            request: Duration::from_secs(5),
        };
        HttpRelay::with_timeouts(endpoint, "Bearer token", timeouts)
    }

    #[tokio::test]
    async fn cancelled_request_id_is_never_replayed_after_404_session_reconnect() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_seen = Arc::clone(&calls);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut seq = 0usize;
            for _ in 0..6 {
                let Ok((mut s, _)) = listener.accept() else {
                    break;
                };
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 4096];
                let Ok(n) = s.read(&mut buf) else { break };
                if n == 0 {
                    continue;
                }
                let raw = String::from_utf8_lossy(&buf[..n]);
                let body = raw.split("\r\n\r\n").nth(1).unwrap_or("");
                let msg: Value = serde_json::from_str(body.trim()).unwrap_or(Value::Null);
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                match msg.get("method").and_then(Value::as_str).unwrap_or("") {
                    "initialize" => {
                        seq += 1;
                        let r = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18"}}).to_string();
                        http_reply(
                            &mut s,
                            "200 OK",
                            &format!(
                                "Content-Type: application/json\r\nMcp-Session-Id: s{seq}\r\n"
                            ),
                            &r,
                        );
                    }
                    "tools/call" => {
                        calls_seen.fetch_add(1, Ordering::SeqCst);
                        if raw.to_ascii_lowercase().contains("mcp-session-id: s1") {
                            http_reply(&mut s, "404 Not Found", "", "");
                        } else {
                            let r =
                                json!({"jsonrpc":"2.0","id":id,"result":{"ok":true}}).to_string();
                            http_reply(&mut s, "200 OK", "Content-Type: application/json\r\n", &r);
                            break;
                        }
                    }
                    _ => http_reply(&mut s, "202 Accepted", "", ""),
                }
            }
        });
        let relay = test_relay(endpoint);
        let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
        relay.send_raw(init, |_| {}).await.expect("init");
        relay.record_cancelled_request_id(&json!(7));
        assert!(relay.is_request_cancelled(&json!(7)) && !relay.is_request_cancelled(&json!("7")));
        let c1 = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"write_file"}}"#;
        let err = relay.send_raw(c1, |_| {}).await.expect_err("cancelled");
        assert_eq!(
            (err.kind, calls.load(Ordering::SeqCst)),
            (ErrorKind::Protocol, 1)
        );
        let mut out = Vec::new();
        let c2 =
            r#"{"jsonrpc":"2.0","id":"7","method":"tools/call","params":{"name":"read_file"}}"#;
        relay
            .send_raw(c2, |v| out.push(v))
            .await
            .expect("string id replays");
        assert_eq!(out[0]["id"], json!("7"));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn streamable_http_post_sse_terminating_without_resumption_token_fails_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            let body = "data: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\n";
            http_reply(
                &mut s,
                "200 OK",
                "Content-Type: text/event-stream\r\n",
                body,
            );
        });
        let relay = test_relay(endpoint);
        let req = r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"deploy"}}"#;
        let err = relay.send_raw(req, |_| {}).await.expect_err("sse fail");
        server.join().unwrap();
        assert_eq!(err.kind, ErrorKind::UnknownOutcome);
        assert!(err.rpc_may_have_started && err.message.contains("resumption token"));
    }
}
