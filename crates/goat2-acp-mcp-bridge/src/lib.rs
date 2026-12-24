//! Stdio-to-HTTP MCP bridge spawned by the ACP driver for agents without HTTP MCP.
//! GOAT 2 (Dev) must bundle this binary next to goat2-host.
//! v1: packages/provider-acp/src/server/AcpSessionRuntime.ts:1475-1494 and mcpContext.ts.

/// Bounded NDJSON event spool writer for out-of-process `lazy-stdio` bridges; Unix only.
#[cfg(unix)]
pub mod event_spool;
/// Lazy start and idle reclaim for user-configured stdio MCP servers (PERF-P0-09); Unix only.
#[cfg(unix)]
pub mod lazy_stdio;
/// Tells GOAT when an agent holds GOAT's tools.
pub mod ready;

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fmt,
    future::{Future, Ready, ready},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{mpsc, watch},
    task::{AbortHandle, JoinSet},
};

const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum stdin payload accepted by `acp-mcp-call <path> -`.
pub const MAX_CALL_INPUT_BYTES: usize = MAX_MESSAGE_BYTES;
const MAX_SSE_EVENT_SIZE: usize = 8 * 1024 * 1024;
/// A plain JSON response body is bounded like an input line (v1 reads it whole,
/// mcpResponsePayloads.ts:50-58; GOAT 2 bounds it, final review finding 18).
const MAX_RESPONSE_BYTES: usize = MAX_MESSAGE_BYTES;
/// Default TCP/HTTP connect timeout for the bridge HTTP client.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Default per-request HTTP timeout: safely above the slowest legitimate MCP calls
/// (`thread.wait` max 60s, `screen.run` max ~62s [30s startup + 30s cell wall + 2s backstop],
/// `operation.wait` max 300s), while preventing a wedged host from stalling ACP indefinitely.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(330);
const CONNECT_TIMEOUT_ENV: &str = "GOAT_ACP_MCP_CONNECT_TIMEOUT_MS";
const REQUEST_TIMEOUT_ENV: &str = "GOAT_ACP_MCP_REQUEST_TIMEOUT_MS";
/// Matches `goat2_contracts::REQUEST_SECRET_DEFAULT_TIMEOUT_MS` (10 min) and
/// `REQUEST_SECRET_MAX_TIMEOUT_MS` (60 min) plus 30s bridge headroom so interactive
/// `handoff.create` / `request_secret` waits are never aborted early by the bridge.
const HANDOFF_WAIT_DEFAULT_MS: u64 = 10 * 60 * 1000;
const HANDOFF_WAIT_MAX_MS: u64 = 60 * 60 * 1000;
const HANDOFF_WAIT_HEADROOM_MS: u64 = 30 * 1000;
/// Requests and notifications in flight at once; one more request is refused at once, a
/// notification beyond it is dropped. Reading input never waits for a slot, so an agent reply
/// that an open request needs is always read (v1 AcpMcpStdioBridge.ts:496-556 forks each line
/// without a bound).
pub const MAX_CONCURRENT_REQUESTS: usize = 64;
/// Replies to the server's requests in flight at once, on top of [MAX_CONCURRENT_REQUESTS].
pub const MAX_CONCURRENT_REPLIES: usize = 64;
/// Open `subscriptions/listen` streams at once (MCP 2026-07-28; a thread's replies resource, lane
/// goat2_mcp_reply_delivery S2), counted apart from [MAX_CONCURRENT_REQUESTS]; one more is refused.
pub const MAX_CONCURRENT_LISTENS: usize = 16;
/// Messages waiting for stdout; a full queue makes the requests producing them wait.
pub const OUTPUT_QUEUE_CAPACITY: usize = 256;

/// v1 AcpMcpStdioBridge.ts:18-65.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Transport,
    Http,
    Protocol,
    Rpc,
}

/// v1 AcpMcpStdioBridge.ts:25-65, 259-285.
#[derive(Debug)]
pub struct BridgeError {
    pub kind: ErrorKind,
    pub message: String,
    pub status: Option<u16>,
    pub rpc_code: Option<i64>,
    pub rpc_message: Option<String>,
    pub rpc_may_have_started: bool,
    pub stage: Option<&'static str>,
}
impl BridgeError {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            status: None,
            rpc_code: None,
            rpc_message: None,
            rpc_may_have_started: false,
            stage: None,
        }
    }
}
impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for BridgeError {}

/// Connect and per-request timeouts for [HttpRelay].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpTimeouts {
    pub connect: Duration,
    pub request: Duration,
}

impl Default for HttpTimeouts {
    fn default() -> Self {
        Self {
            connect: DEFAULT_CONNECT_TIMEOUT,
            request: DEFAULT_REQUEST_TIMEOUT,
        }
    }
}

impl HttpTimeouts {
    /// Read optional millisecond overrides (`GOAT_ACP_MCP_CONNECT_TIMEOUT_MS`,
    /// `GOAT_ACP_MCP_REQUEST_TIMEOUT_MS`), falling back to safe defaults when unset or invalid.
    pub fn from_env() -> Self {
        let mut timeouts = Self::default();
        if let Some(ms) = parse_env_ms(CONNECT_TIMEOUT_ENV) {
            timeouts.connect = Duration::from_millis(ms);
        }
        if let Some(ms) = parse_env_ms(REQUEST_TIMEOUT_ENV) {
            timeouts.request = Duration::from_millis(ms);
        }
        timeouts
    }
}

fn parse_env_ms(var: &str) -> Option<u64> {
    std::env::var(var)
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0)
}

fn transport_error(e: reqwest::Error) -> BridgeError {
    let message = if e.is_timeout() {
        format!("request timed out: {e}")
    } else {
        e.to_string()
    };
    BridgeError::new(ErrorKind::Transport, message)
}

fn handoff_wait_timeout(line: &str) -> Option<Duration> {
    let parsed: Value = serde_json::from_str(line).ok()?;
    let entries = parsed
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(&parsed));
    let mut max_ms: Option<u64> = None;
    for entry in entries {
        if entry.get("method").and_then(Value::as_str) != Some("tools/call") {
            continue;
        }
        let Some(params) = entry.get("params") else {
            continue;
        };
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            continue;
        };
        let arguments = params.get("arguments");
        let handoff_args = if matches!(
            name,
            "handoff.create" | "request_secret" | "goat_handoff_create"
        ) {
            arguments
        } else if matches!(name, "goat_call" | "surface.call" | "goat_surface_call")
            && arguments
                .and_then(|a| a.get("path"))
                .and_then(Value::as_str)
                .is_some_and(|p| {
                    matches!(
                        p,
                        "handoff.create" | "request_secret" | "goat_handoff_create"
                    )
                })
        {
            arguments.and_then(|a| a.get("args"))
        } else {
            continue;
        };
        if handoff_args
            .and_then(|a| a.get("wait"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            continue;
        }
        let wait_ms = handoff_args
            .and_then(|a| a.get("timeoutMs"))
            .and_then(Value::as_u64)
            .unwrap_or(HANDOFF_WAIT_DEFAULT_MS)
            .min(HANDOFF_WAIT_MAX_MS)
            .saturating_add(HANDOFF_WAIT_HEADROOM_MS);
        max_ms = Some(max_ms.map_or(wait_ms, |prev| prev.max(wait_ms)));
    }
    max_ms.map(Duration::from_millis)
}

/// Bound on an MCP 2026-07-28 `subscriptions/listen` request: its response stream carries
/// notifications (a thread's replies resource, lane goat2_mcp_reply_delivery S2) for as long as the
/// client listens, so it does not take the per-request timeout; the stream still ends when this
/// bridge exits or after a day.
pub const LISTEN_REQUEST_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether a stdin line is a `subscriptions/listen` request.
fn is_subscriptions_listen(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .ok()
        .is_some_and(|v| v.get("method").and_then(Value::as_str) == Some("subscriptions/listen"))
}

#[derive(Default)]
struct State {
    session: Option<String>,
    version: Option<String>,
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
}
impl HttpRelay {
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
    fn build(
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
        }
    }
    fn effective_request_timeout(&self, line: &str) -> Duration {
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
    fn headers(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let state = self.state.lock().unwrap();
        request = request
            .header("accept", "application/json, text/event-stream")
            .header("authorization", &self.authorization);
        if let Some(id) = &state.session {
            request = request.header("mcp-session-id", id);
        }
        if let Some(version) = &state.version {
            request = request.header("mcp-protocol-version", version);
        }
        request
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
    pub async fn send_raw_with<F, Fut>(&self, line: &str, mut emit: F) -> Result<(), BridgeError>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<(), BridgeError>>,
    {
        let req = self
            .headers(self.client.post(&self.endpoint))
            .timeout(self.effective_request_timeout(line))
            .header("content-type", "application/json")
            .body(line.to_owned());
        let mut response = req.send().await.map_err(transport_error)?;
        if let Some(id) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
        {
            self.state.lock().unwrap().session = Some(id.to_owned());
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
        while let Some(chunk) = response.chunk().await.map_err(transport_error)? {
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
                            self.observe(&value);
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
            self.observe(&value);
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
                self.state.lock().unwrap().version = Some(version.to_owned());
            }
        }
    }
    /// Best-effort DELETE of the session. v1 AcpMcpStdioBridge.ts:195-205.
    pub async fn terminate(&self) {
        if self.state.lock().unwrap().session.is_none() {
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
        if self.state.lock().unwrap().session.is_none() {
            return Ok(());
        }
        let response = self
            .headers(self.client.delete(&self.endpoint))
            .timeout(self.request_timeout)
            .send()
            .await
            .map_err(transport_error)?;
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
/// Extract the matching result. v1 AcpMcpStdioBridge.ts:259-285.
pub fn request_result(
    responses: &[Value],
    id: &Value,
    describe: &str,
) -> Result<Value, BridgeError> {
    let found = responses.iter().find(|v| v.get("id") == Some(id));
    if let Some(value) = found
        && value.get("error").is_none()
    {
        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
    }
    let error = found.and_then(|v| v.get("error"));
    let mut e = BridgeError::new(
        if found.is_some() {
            ErrorKind::Rpc
        } else {
            ErrorKind::Protocol
        },
        match error {
            Some(v) => format!("{describe} failed: {v}"),
            None => format!("{describe} failed."),
        },
    );
    e.rpc_code = error.and_then(|v| v.get("code")).and_then(Value::as_i64);
    e.rpc_message = error
        .and_then(|v| v.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    e.rpc_may_have_started = error
        .and_then(|v| v.pointer("/data/mayHaveStarted"))
        .and_then(Value::as_bool)
        == Some(true);
    Err(e)
}

fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

/// The bridge's work in flight: forwarded requests and notifications, and forwarded replies.
#[derive(Default)]
struct InFlight {
    requests: JoinSet<()>,
    replies: JoinSet<()>,
    /// Open MCP 2026-07-28 `subscriptions/listen` streams, apart from [Self::requests]: they last
    /// as long as the client listens, so they must not hold the request slots.
    listens: JoinSet<()>,
    /// Each open listen by its JSON-RPC id, so the client's `notifications/cancelled` closes it.
    listen_ids: HashMap<String, AbortHandle>,
}
impl InFlight {
    /// Drop finished work so its slot is free again (v1 AcpMcpStdioBridge.ts:500-510 removes a
    /// fiber when it ends, not at end of input; final review finding 18).
    fn reap(&mut self) {
        while self.requests.try_join_next().is_some() {}
        while self.replies.try_join_next().is_some() {}
        while self.listens.try_join_next().is_some() {}
        self.listen_ids.retain(|_, handle| !handle.is_finished());
    }
    /// End of input: finish forwarded requests and replies; open listens never end by themselves,
    /// so they are closed (their HTTP streams drop) instead of waited for.
    async fn drain(&mut self) {
        self.listens.abort_all();
        self.listen_ids.clear();
        while self.requests.join_next().await.is_some() {}
        while self.replies.join_next().await.is_some() {}
        while self.listens.join_next().await.is_some() {}
    }
}

/// Stdio bridge, preserving input lines and allowing server responses through the handshake barrier.
/// v1 AcpMcpStdioBridge.ts:419-563; AcpMcpLineReader.ts:1-42.
pub async fn run_stdio_bridge<R, W>(
    endpoint: impl Into<String>,
    authorization: impl Into<String>,
    reader: R,
    writer: W,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    run_stdio_bridge_reporting(endpoint, authorization, reader, writer, None).await
}

/// [run_stdio_bridge] that also reports, through `ready`, whether the agent holds GOAT's tools.
pub async fn run_stdio_bridge_reporting<R, W>(
    endpoint: impl Into<String>,
    authorization: impl Into<String>,
    reader: R,
    mut writer: W,
    ready: Option<ready::ToolsReady>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let ready = ready.map(Arc::new);
    let reports = ready.clone();
    let relay = HttpRelay::new(endpoint, authorization);
    let (output, mut rx) = mpsc::channel::<Value>(OUTPUT_QUEUE_CAPACITY);
    let writer_task = tokio::spawn(async move {
        while let Some(value) = rx.recv().await {
            let tool_list = reports.is_some() && ready::is_tool_list(&value);
            let mut line = value.to_string();
            line.push('\n');
            if let Err(e) = writer.write_all(line.as_bytes()).await {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e);
            }
            if let Err(e) = writer.flush().await {
                if e.kind() == io::ErrorKind::BrokenPipe {
                    return Ok(());
                }
                return Err(e);
            }
            if tool_list && let Some(ready) = &reports {
                ready.delivered();
            }
        }
        Ok(())
    });
    let mut reader = BufReader::new(reader);
    let mut buffer = Vec::new();
    let mut oversized = false;
    let mut tasks = InFlight::default();
    let (initial, _) = watch::channel(true);
    let mut barrier = initial.subscribe();
    while let Ok(chunk) = reader.fill_buf().await {
        if chunk.is_empty() {
            if let Some(ready) = &ready {
                ready.closed();
            }
            if !buffer.is_empty() || oversized {
                dispatch(
                    &mut tasks,
                    &relay,
                    &output,
                    &mut barrier,
                    &buffer,
                    oversized,
                )
                .await;
            }
            break;
        }
        let end = chunk.iter().position(|&b| b == b'\n');
        let n = end.unwrap_or(chunk.len());
        if n > MAX_MESSAGE_BYTES.saturating_sub(buffer.len()) {
            oversized = true;
        }
        if !oversized {
            buffer.extend_from_slice(&chunk[..n]);
        }
        let consumed = n + usize::from(end.is_some());
        reader.consume(consumed);
        if end.is_some() {
            dispatch(
                &mut tasks,
                &relay,
                &output,
                &mut barrier,
                &buffer,
                oversized,
            )
            .await;
            buffer.clear();
            oversized = false;
        }
    }
    // Also when reading stdin failed.
    if let Some(ready) = &ready {
        ready.closed();
    }
    tasks.drain().await;
    drop(output);
    match writer_task.await {
        Ok(result) => result,
        Err(e) => Err(io::Error::other(e)),
    }
}
async fn dispatch(
    tasks: &mut InFlight,
    relay: &HttpRelay,
    output: &mpsc::Sender<Value>,
    barrier: &mut watch::Receiver<bool>,
    bytes: &[u8],
    oversized: bool,
) {
    if oversized {
        let _ = output
            .send(error(Value::Null, -32600, "Message too large"))
            .await;
        return;
    }
    let line = String::from_utf8_lossy(bytes)
        .trim_end_matches('\r')
        .to_string();
    if line.trim().is_empty() {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(&line) else {
        let _ = output.send(error(Value::Null, -32700, "Parse error")).await;
        return;
    };
    if !value.is_object() && !value.is_array() {
        return;
    }
    let id = value.get("id").cloned();
    let response = id.is_some() && (value.get("result").is_some() || value.get("error").is_some());
    let method = value.get("method").and_then(Value::as_str);
    // The client cancels a listen: close its HTTP stream here (a forwarded notification would be
    // a separate stateless request and leave the stream open), whatever the request bound.
    if id.is_none()
        && method == Some("notifications/cancelled")
        && let Some(handle) = value
            .pointer("/params/requestId")
            .and_then(|request| tasks.listen_ids.remove(&request.to_string()))
    {
        handle.abort();
        return;
    }
    let listen = !response && id.is_some() && method == Some("subscriptions/listen");
    let listen_key = id.as_ref().map(Value::to_string);
    let handshake = matches!(
        value.get("method").and_then(Value::as_str),
        Some("initialize" | "notifications/initialized")
    );
    tasks.reap();
    let full = if response {
        tasks.replies.len() >= MAX_CONCURRENT_REPLIES
    } else if listen {
        tasks.listens.len() >= MAX_CONCURRENT_LISTENS
    } else {
        tasks.requests.len() >= MAX_CONCURRENT_REQUESTS
    };
    if full {
        match id {
            Some(id) if !response => {
                let _ = output
                    .send(error(
                        id,
                        -32603,
                        "GOAT MCP bridge is busy: too many requests are in flight.",
                    ))
                    .await;
            }
            _ => eprintln!("acp-mcp-bridge: too many messages in flight; one was dropped."),
        }
        return;
    }
    let mut prior = barrier.clone();
    let finish = if handshake {
        let (tx, rx) = watch::channel(false);
        *barrier = rx;
        Some(tx)
    } else {
        None
    };
    let relay = relay.clone();
    let output = output.clone();
    let work = async move {
        if !response {
            while !*prior.borrow_and_update() {
                if prior.changed().await.is_err() {
                    break;
                }
            }
        }
        let result = relay
            .send_raw_with(&line, |payload| {
                let output = output.clone();
                async move {
                    let entries = match payload {
                        Value::Array(entries) => entries,
                        other => vec![other],
                    };
                    for entry in entries {
                        let _ = output.send(entry).await;
                    }
                    Ok(())
                }
            })
            .await;
        if let (Err(e), Some(id)) = (result, id) {
            let message = if e.kind == ErrorKind::Http {
                e.message
            } else {
                format!("GOAT MCP bridge request failed: {e}")
            };
            let _ = output.send(error(id, -32603, &message)).await;
        }
        if let Some(tx) = finish {
            let _ = tx.send(true);
        }
    };
    if response {
        tasks.replies.spawn(work);
    } else if listen {
        let handle = tasks.listens.spawn(work);
        if let Some(key) = listen_key {
            tasks.listen_ids.insert(key, handle);
        }
    } else {
        tasks.requests.spawn(work);
    }
}

/// Scrub the Authorization header value and its bearer token from error output so stderr never
/// prints credentials.
pub fn sanitize_error_message(message: &str, authorization: &str) -> String {
    let auth = authorization.trim();
    if auth.is_empty() || message.is_empty() {
        return message.to_owned();
    }
    let mut needles = vec![auth];
    if let Some(rest) = auth
        .get(..7)
        .filter(|prefix| prefix.eq_ignore_ascii_case("bearer "))
        .and_then(|_| auth.get(7..))
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        needles.push(rest);
    }
    needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    needles.dedup();
    let mut sanitized = message.to_owned();
    for needle in needles {
        sanitized = sanitized.replace(needle, "[redacted]");
    }
    sanitized
}

/// Build the MCP `tools/call` params for one `acp-mcp-call <path> [args]` invocation.
///
/// `goat_describe`, `goat_call`, and `goat_screen_run` (and their surface-path spellings) are
/// called directly because GOAT's MCP server refuses meta-hops inside `goat_call`; every other
/// capability path or tool name is dispatched through `goat_call { path, args }`.
pub fn acp_mcp_call_tool_params(path: &str, args: Value) -> Value {
    match path {
        "goat_describe" | "surface.describe" | "goat_surface_describe" => json!({
            "name": "goat_describe",
            "arguments": args,
        }),
        "goat_call" | "surface.call" | "goat_surface_call" => json!({
            "name": "goat_call",
            "arguments": args,
        }),
        "goat_screen_run" | "screen.run" => json!({
            "name": "goat_screen_run",
            "arguments": args,
        }),
        _ => json!({
            "name": "goat_call",
            "arguments": {
                "path": path,
                "args": args,
            },
        }),
    }
}

/// Extract printable output text and the MCP `isError` flag from a `tools/call` result.
pub fn extract_call_output(result: &Value) -> (String, bool) {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if let Some(entries) = result.get("content").and_then(Value::as_array) {
        let texts: Vec<&str> = entries
            .iter()
            .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|entry| entry.get("text").and_then(Value::as_str))
            .collect();
        if !texts.is_empty() {
            return (texts.join("\n"), is_error);
        }
    }
    if let Some(structured) = result.get("structuredContent").filter(|v| !v.is_null()) {
        return (structured.to_string(), is_error);
    }
    (result.to_string(), is_error)
}

/// Execute a single GOAT MCP capability call over HTTP JSON-RPC (`initialize` ->
/// `notifications/initialized` -> `tools/call` -> best-effort session DELETE).
pub async fn run_acp_mcp_call(
    endpoint: impl Into<String>,
    authorization: impl Into<String>,
    path: &str,
    args: Value,
) -> Result<String, BridgeError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(BridgeError::new(
            ErrorKind::Protocol,
            "acp-mcp-call requires a non-empty tool path.",
        ));
    }
    if !args.is_object() {
        return Err(BridgeError::new(
            ErrorKind::Protocol,
            "acp-mcp-call arguments must be a JSON object.",
        ));
    }
    let relay = HttpRelay::new(endpoint, authorization);
    let init_request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {
                "name": "goat2-acp-mcp-bridge",
                "version": env!("CARGO_PKG_VERSION"),
            },
        },
    })
    .to_string();
    let init_responses = relay
        .send_collect(&init_request, MAX_RESPONSE_BYTES)
        .await?;
    let init_check = request_result(&init_responses, &json!(1), "initialize");
    if let Err(err) = init_check {
        relay.terminate().await;
        return Err(err);
    }

    let initialized_note = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
    })
    .to_string();
    if let Err(err) = relay
        .send_collect(&initialized_note, MAX_RESPONSE_BYTES)
        .await
    {
        relay.terminate().await;
        return Err(err);
    }

    let call_request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": acp_mcp_call_tool_params(path, args),
    })
    .to_string();
    let call_responses = relay.send_collect(&call_request, MAX_RESPONSE_BYTES).await;
    relay.terminate().await;
    let call_responses = call_responses?;
    let result = request_result(&call_responses, &json!(2), "tools/call")?;
    let (output, is_error) = extract_call_output(&result);
    if is_error {
        let message = if output.trim().is_empty() {
            "GOAT MCP tool returned an error.".to_owned()
        } else {
            output
        };
        return Err(BridgeError::new(ErrorKind::Rpc, message));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    #[test]
    fn default_timeouts_exceed_slowest_legitimate_mcp_calls() {
        let defaults = HttpTimeouts::default();
        assert_eq!(defaults.connect, Duration::from_secs(10));
        // Must stay safely above thread.wait (60s), screen.run (~62s), and operation.wait (300s).
        assert!(defaults.request > Duration::from_secs(300));
    }

    #[test]
    fn handoff_create_extends_request_timeout_without_aborting_interactive_waits() {
        let relay = HttpRelay::build(
            "http://127.0.0.1:1",
            "Bearer t",
            HttpTimeouts::default(),
            false,
        );
        let normal = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"thread.wait","args":{"threadId":"t1","timeoutMs":60000}}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&normal),
            DEFAULT_REQUEST_TIMEOUT
        );

        // Default handoff.create (wait omitted) gets 10 min + 30s headroom = 630s.
        let handoff_default = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"handoff.create","args":{"label":"API key","reason":"needed","clientRequestId":"k1"}}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&handoff_default),
            Duration::from_secs(630)
        );

        // Direct request_secret with explicit timeoutMs gets timeoutMs + 30s (clamped to 3600s + 30s).
        let handoff_custom = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"request_secret","arguments":{"label":"API key","reason":"needed","clientRequestId":"k2","timeoutMs":1_800_000}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&handoff_custom),
            Duration::from_secs(1830)
        );
        let handoff_clamped = json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"goat_handoff_create","arguments":{"timeoutMs":9_999_999}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&handoff_clamped),
            Duration::from_secs(3630)
        );

        // Non-blocking handoff (wait: false) keeps the standard 330s timeout.
        let handoff_nowait = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"goat_call","arguments":{"path":"handoff.create","args":{"wait":false}}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&handoff_nowait),
            DEFAULT_REQUEST_TIMEOUT
        );

        // An MCP 2026-07-28 subscriptions/listen stream lives as long as the client listens.
        let listen = json!({"jsonrpc":"2.0","id":6,"method":"subscriptions/listen","params":{"notifications":{"resourceSubscriptions":["goat://threads/t1/replies"]}}}).to_string();
        assert_eq!(
            relay.effective_request_timeout(&listen),
            LISTEN_REQUEST_TIMEOUT
        );

        // Explicit caller/env timeout override always wins (for deterministic tests / ops).
        let overridden = HttpRelay::with_timeouts(
            "http://127.0.0.1:1",
            "Bearer t",
            HttpTimeouts {
                connect: Duration::from_secs(5),
                request: Duration::from_millis(250),
            },
        );
        assert_eq!(
            overridden.effective_request_timeout(&handoff_default),
            Duration::from_millis(250)
        );
    }

    #[tokio::test]
    async fn relay_times_out_when_sse_body_stalls_after_headers() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
            );
            let _ = stream.flush();
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        });

        let relay = HttpRelay::with_timeouts(
            endpoint,
            "Bearer token",
            HttpTimeouts {
                connect: Duration::from_millis(200),
                request: Duration::from_millis(200),
            },
        );
        let err = relay
            .send_raw(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#, |_| {})
            .await
            .expect_err("stalled SSE body must time out");
        let _ = release_tx.send(());
        server.join().unwrap();
        assert_eq!(err.kind, ErrorKind::Transport);
        assert!(
            err.message.to_lowercase().contains("timed out"),
            "unexpected error: {}",
            err.message
        );
    }
}
