//! JSON-RPC over the child's stdio: a writer task, a reader task, pending calls keyed by id, and
//! a channel of inbound notifications and server requests.
//!
//! Request deadlines and liveness are ported from GOAT v1 (`apps/server/src/orchestration-v2/
//! Adapters/CodexRequestDeadline.ts:10-55` and `packages/provider-core/src/server/
//! finiteProviderRequest.ts:7-120` at goat origin/dev 0916b5cc):
//! - per-method deadlines (see [deadline_for]); a call past its deadline fails with
//!   [CallError::Deadline], but its slot is kept so a late answer still arrives as
//!   [Inbound::LateResponse] (at most [MAX_LATE_SLOTS] kept slots);
//! - `initialize` past its deadline retires the connection at once;
//! - any other deadline with no frame heard since the call was sent starts a `config/read`
//!   probe; if neither the probe nor any frame answers within the liveness window, the
//!   connection is retired ([Inbound::Retired]); the owner then ends the process.
//!
//! P0-01.8 (GOAT 1 #3973): a request that carries GOAT memory goes out through a [SendGate]
//! ([Connection::request_value_gated]). The writer task acquires the permit right before it
//! writes that frame, holds it across the write and its flush only, and drops it before it
//! takes the next frame (never across a reply). A refused frame is never written: its call
//! ends with [CallError::SendRefused].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use goat2_engine_api::SendGate;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot, watch};

use crate::protocol::server::{
    Notification, ParsedRequest, ServerRequest, parse_notification, parse_server_request,
};
use crate::protocol::{
    INTERNAL_ERROR, Incoming, RpcError, RpcId, error_frame, notification_frame, parse_incoming,
    request_frame, response_frame,
};
use crate::realtime::{RealtimeNotification, items::Transcripts};

/// Direction of a frame seen by a [Tap].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// GOAT -> Codex.
    Outbound,
    /// Codex -> GOAT.
    Inbound,
}

/// Sees every frame in both directions (the recorder uses it).
pub type Tap = Arc<dyn Fn(Direction, &Value) + Send + Sync>;

/// Something read from Codex that is not a timely reply to one of GOAT's calls.
#[derive(Debug, Clone, PartialEq)]
pub enum Inbound {
    Notification(Notification),
    Request {
        id: RpcId,
        request: ServerRequest,
    },
    /// The answer to a call that already failed with [CallError::Deadline].
    LateResponse {
        id: RpcId,
        method: String,
        result: Result<Value, RpcError>,
    },
    /// The connection gave up on a silent server (v1 "retired"); treat as process exit.
    Retired {
        method: String,
    },
    /// Codex's stdout ended (the process exited or closed it). Nothing more follows.
    Closed,
    Diagnostic(String),
}

/// Why a call has no usable answer.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CallError {
    /// Codex answered with an error.
    #[error("codex refused: {0}")]
    Rpc(RpcError),
    /// The connection closed or was retired before an answer.
    #[error("connection closed before an answer")]
    Closed,
    /// No answer within the method's deadline; a late answer may still arrive.
    #[error("no answer to {method} within its deadline")]
    Deadline { method: String },
    /// Codex answered success with a body GOAT cannot read.
    #[error("answer could not be decoded: {0}")]
    Decode(String),
    /// The call's [SendGate] refused its write: nothing was written to Codex.
    #[error("the send gate refused this request; nothing was sent")]
    SendRefused,
}

/// v1 `CodexRequestDeadline.ts:24-46`.
pub fn deadline_for(method: &str) -> Option<Duration> {
    match method {
        "initialize" | "turn/start" => Some(Duration::from_secs(60)),
        // The session's first look at the account's limits (src/usage.rs): short, it only fills
        // the composer ring before the first turn.
        "account/rateLimits/read" => Some(Duration::from_secs(10)),
        "thread/start" | "thread/resume" | "thread/fork" => Some(Duration::from_secs(90)),
        "config/read"
        | "thread/read"
        | "thread/items/read"
        | "thread/metadata/list"
        | "turn/steer"
        | "turn/interrupt"
        | "thread/unsubscribe"
        | "thread/goal/set"
        | "thread/goal/clear"
        | "thread/memoryMode/set"
        | "thread/delete"
        | "thread/settings/update"
        | "thread/compact/start"
        | "thread/realtime/start"
        | "thread/realtime/stop"
        | "thread/realtime/listVoices"
        | "thread/realtime/appendText"
        | "thread/realtime/appendSpeech" => Some(Duration::from_secs(30)),
        _ => None,
    }
}

/// Maximum single stdout JSON-RPC line accepted from Codex (matching `goat2-engine-sdk`'s
/// `MAX_RECORD_BYTES`: tool output read bound plus 16 MiB envelope). Oversized lines are discarded
/// without OOM so the live connection stays up.
pub const MAX_RECORD_BYTES: usize =
    goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES + 16 * 1024 * 1024;
const READER_BUF_CAPACITY: usize = 64 * 1024;

/// LF-delimited bounded stdout reader using `fill_buf()` + lossy UTF-8 decoding.
/// Oversized lines are discarded without buffering past `max_line_bytes`, and invalid UTF-8 bytes
/// are replaced with U+FFFD so a single bad byte never closes the live connection.
async fn read_bounded_lines<R, F, D>(
    stdout: R,
    max_line_bytes: usize,
    mut on_line: F,
    mut on_oversized: D,
) -> std::io::Result<()>
where
    R: AsyncRead + Unpin,
    F: FnMut(&str),
    D: FnMut(usize),
{
    let mut reader = BufReader::with_capacity(READER_BUF_CAPACITY, stdout);
    let mut line: Vec<u8> = Vec::new();
    let mut dropping = false;
    let mut dropped_bytes: usize = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if dropping {
                on_oversized(dropped_bytes);
            } else if !line.is_empty() {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let text = String::from_utf8_lossy(&line);
                on_line(&text);
            }
            return Ok(());
        }
        let (chunk, newline) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (&available[..at], true),
            None => (available, false),
        };
        if dropping {
            dropped_bytes = dropped_bytes.saturating_add(chunk.len());
        } else if line.len().saturating_add(chunk.len()) > max_line_bytes {
            dropped_bytes = line.len().saturating_add(chunk.len());
            line.clear();
            line.shrink_to(0);
            dropping = true;
        } else {
            line.extend_from_slice(chunk);
        }
        let consumed = chunk.len() + usize::from(newline);
        reader.consume(consumed);
        if !newline {
            continue;
        }
        if dropping {
            on_oversized(dropped_bytes);
            dropping = false;
            dropped_bytes = 0;
        } else {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let text = String::from_utf8_lossy(&line);
            on_line(&text);
            line.clear();
            if line.capacity() > READER_BUF_CAPACITY {
                line.shrink_to(READER_BUF_CAPACITY);
            }
        }
    }
}

/// v1 `finiteProviderRequest.ts`: at most 1024 abandoned calls keep waiting for a late answer.
pub const MAX_LATE_SLOTS: usize = 1024;
/// v1 `CodexRequestDeadline.ts:16`.
pub const LIVENESS_WINDOW: Duration = Duration::from_secs(60);

/// Deadline and liveness settings (tests shorten them).
#[derive(Clone)]
pub struct TransportConfig {
    pub deadline_for: DeadlineFn,
    pub liveness_window: Duration,
}

/// Per-method deadline lookup.
pub type DeadlineFn = Arc<dyn Fn(&str) -> Option<Duration> + Send + Sync>;

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            deadline_for: Arc::new(deadline_for),
            liveness_window: LIVENESS_WINDOW,
        }
    }
}

enum Slot {
    Waiting(oneshot::Sender<Result<Value, CallError>>),
    Late { method: String },
}

struct Shared {
    pending: Mutex<HashMap<RpcId, Slot>>,
    late_slots: AtomicUsize,
    closed: watch::Sender<bool>,
    heard: watch::Sender<u64>,
    probing: AtomicBool,
    retired: AtomicBool,
    inbound: mpsc::UnboundedSender<Inbound>,
    realtime: OnceLock<RealtimeIngress>,
}

// Only the dedicated voice connection opts in. Bound the reader's backlog as
// well as the bridge queue, without blocking JSON-RPC replies or approvals.
const MAX_REALTIME_PENDING: usize = 128;

struct RealtimeIngress {
    thread_id: String,
    pending: AtomicUsize,
    failed: AtomicBool,
}

impl RealtimeIngress {
    fn decode(
        &self,
        transcripts: &mut Transcripts,
        method: &str,
        params: Value,
        bytes: usize,
    ) -> Option<Notification> {
        if self.failed.load(Ordering::Relaxed)
            || params["threadId"].as_str() != Some(self.thread_id.as_str())
        {
            return None;
        }
        if bytes > goat2_contracts::LIVE_V2_SERVER_MAX_BYTES {
            return self.fail("realtime frame size overflow");
        }
        let event = match transcripts.decode(&self.thread_id, method, params) {
            Ok(event) => event?,
            Err(message) => return self.fail(message),
        };
        if self
            .pending
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                (n < MAX_REALTIME_PENDING).then_some(n + 1)
            })
            .is_err()
        {
            return self.fail("realtime reader queue overflow");
        }
        Some(Notification::Realtime(event))
    }

    // Exactly one terminal failure follows the counted events in FIFO order.
    fn fail(&self, message: &str) -> Option<Notification> {
        if self.failed.swap(true, Ordering::Relaxed) {
            return None;
        }
        Some(Notification::Realtime(RealtimeNotification::Error {
            thread_id: self.thread_id.clone(),
            message: message.into(),
        }))
    }
}

impl Shared {
    /// Close: under the pending lock, so no call can be inserted afterwards.
    fn close(&self) {
        if let Ok(mut pending) = self.pending.lock() {
            self.closed.send_replace(true);
            pending.clear();
            self.late_slots.store(0, Ordering::Relaxed);
        } else {
            self.closed.send_replace(true);
        }
    }

    fn retire(&self, method: &str) {
        if !self.retired.swap(true, Ordering::SeqCst) {
            self.close();
            let _ = self.inbound.send(Inbound::Retired {
                method: method.to_string(),
            });
        }
    }
}

/// A JSON-RPC connection to one Codex process.
#[derive(Clone)]
pub struct Connection {
    writer: mpsc::UnboundedSender<Out>,
    shared: Arc<Shared>,
    next_id: Arc<AtomicI64>,
    tap: Option<Tap>,
    config: TransportConfig,
}

/// What the writer task writes.
enum Out {
    Frame(Value),
    /// A request written only under a permit of its gate (P0-01.8). The tap sees it once
    /// permitted, so a refused frame is never recorded as sent.
    Gated {
        id: RpcId,
        frame: Value,
        gate: Arc<dyn SendGate>,
    },
    /// Close Codex's stdin (orderly shutdown).
    Close,
}

impl Connection {
    pub(crate) fn attach_realtime(&self, thread_id: &str) -> Result<(), CallError> {
        self.shared
            .realtime
            .set(RealtimeIngress {
                thread_id: thread_id.to_owned(),
                pending: AtomicUsize::new(0),
                failed: AtomicBool::new(false),
            })
            .map_err(|_| CallError::Decode("realtime already attached".into()))
    }

    /// Release a reader slot. Only the terminal failure travels outside the
    /// count, so provider errors can still be followed by a closing event.
    pub(crate) fn received_realtime(&self) -> bool {
        self.shared.realtime.get().is_some_and(|ingress| {
            ingress
                .pending
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                .is_err()
                && ingress.failed.load(Ordering::Relaxed)
        })
    }

    /// Start reader and writer tasks with v1 deadlines.
    pub fn start<W, R>(
        stdin: W,
        stdout: R,
        tap: Option<Tap>,
    ) -> (Self, mpsc::UnboundedReceiver<Inbound>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        Self::start_with(stdin, stdout, tap, TransportConfig::default())
    }

    pub fn start_with<W, R>(
        stdin: W,
        stdout: R,
        tap: Option<Tap>,
        config: TransportConfig,
    ) -> (Self, mpsc::UnboundedReceiver<Inbound>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        Self::start_with_max_line_bytes(stdin, stdout, tap, config, MAX_RECORD_BYTES)
    }

    fn start_with_max_line_bytes<W, R>(
        stdin: W,
        stdout: R,
        tap: Option<Tap>,
        config: TransportConfig,
        max_line_bytes: usize,
    ) -> (Self, mpsc::UnboundedReceiver<Inbound>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (writer, outbox) = mpsc::unbounded_channel::<Out>();
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            pending: Mutex::new(HashMap::new()),
            late_slots: AtomicUsize::new(0),
            closed: watch::channel(false).0,
            heard: watch::channel(0).0,
            probing: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            inbound: inbound_tx,
            realtime: OnceLock::new(),
        });

        let writer_shared = Arc::clone(&shared);
        let writer_tap = tap.clone();
        tokio::spawn(write_frames(stdin, outbox, writer_shared, writer_tap));

        let reader_shared = Arc::clone(&shared);
        let reader_writer = writer.clone();
        let reader_tap = tap.clone();
        tokio::spawn(async move {
            let shared = reader_shared;
            let mut transcripts = Transcripts::default();
            let result = read_bounded_lines(
                stdout,
                max_line_bytes,
                |line| {
                    if line.trim().is_empty() {
                        return;
                    }
                    if shared.retired.load(Ordering::SeqCst) {
                        return;
                    }
                    shared.heard.send_modify(|n| *n += 1);
                    if let Some(tap) = &reader_tap
                        && let Ok(value) = serde_json::from_str::<Value>(line)
                    {
                        tap(Direction::Inbound, &value);
                    }
                    match parse_incoming(line) {
                        Ok(Incoming::Response { id, result }) => resolve(&shared, id, Ok(result)),
                        Ok(Incoming::Error { id, error }) => resolve(&shared, id, Err(error)),
                        Ok(Incoming::Notification { method, params }) => {
                            let notification = if let Some(ingress) = shared.realtime.get()
                                && method.starts_with("thread/realtime/")
                            {
                                let Some(event) = ingress.decode(&mut transcripts, &method, params, line.len()) else {
                                    return;
                                };
                                event
                            } else {
                                parse_notification(&method, params)
                            };
                            let _ = shared.inbound.send(Inbound::Notification(notification));
                        }
                        Ok(Incoming::Request { id, method, params }) => {
                            match parse_server_request(&method, params) {
                                ParsedRequest::Known(request) => {
                                    let request = *request;
                                    let _ = shared.inbound.send(Inbound::Request { id, request });
                                }
                                ParsedRequest::Unknown => {
                                    let error = RpcError::method_not_found(&method);
                                    send_frame(
                                        &reader_writer,
                                        reader_tap.as_ref(),
                                        error_frame(&id, &error),
                                    );
                                    let _ = shared.inbound.send(Inbound::Diagnostic(format!(
                                        "answered unknown server request {method} with -32601"
                                    )));
                                }
                                ParsedRequest::Malformed(reason) => {
                                    let error = RpcError {
                                        code: INTERNAL_ERROR,
                                        message: format!("GOAT could not read {method}: {reason}"),
                                        data: None,
                                    };
                                    send_frame(
                                        &reader_writer,
                                        reader_tap.as_ref(),
                                        error_frame(&id, &error),
                                    );
                                    let _ = shared.inbound.send(Inbound::Diagnostic(format!(
                                        "malformed server request {method}: {reason}"
                                    )));
                                }
                            }
                        }
                        Err(error) => {
                            let _ = shared
                                .inbound
                                .send(Inbound::Diagnostic(format!("skipped a line: {error}")));
                        }
                    }
                },
                |dropped_bytes| {
                    if !shared.retired.load(Ordering::SeqCst) {
                        if let Some(ingress) = shared.realtime.get() {
                            if let Some(error) = ingress.fail("realtime frame size overflow") {
                                let _ = shared.inbound.send(Inbound::Notification(error));
                            }
                            return;
                        }
                        let _ = shared.inbound.send(Inbound::Diagnostic(format!(
                            "discarded oversized stdout line ({dropped_bytes} bytes > {max_line_bytes} byte limit)"
                        )));
                    }
                },
            )
            .await;
            if let Err(error) = result {
                let _ = shared
                    .inbound
                    .send(Inbound::Diagnostic(format!("stdout read failed: {error}")));
            }
            shared.close();
            let _ = shared.inbound.send(Inbound::Closed);
        });

        (
            Self {
                writer,
                shared,
                next_id: Arc::new(AtomicI64::new(1)),
                tap,
                config,
            },
            inbound_rx,
        )
    }

    /// Whether the reader has seen EOF or the connection was retired.
    pub fn is_closed(&self) -> bool {
        *self.shared.closed.borrow()
    }

    /// Close Codex's stdin after the frames already queued. Codex exits on EOF.
    pub fn close_input(&self) {
        let _ = self.writer.send(Out::Close);
    }

    /// Wait until the connection closes.
    pub async fn closed(&self) {
        let mut closed = self.shared.closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Send a request with the method's v1 deadline and wait for its answer.
    pub async fn request<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, CallError> {
        let value = self.request_value(method, params).await?;
        serde_json::from_value(value).map_err(|error| CallError::Decode(error.to_string()))
    }

    /// Like [Self::request] but returns the raw result.
    pub async fn request_value<P: Serialize>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<Value, CallError> {
        let deadline = (self.config.deadline_for)(method);
        self.call(method, params, deadline, None).await
    }

    /// [Self::request_value] for a request that carries GOAT memory: written only under a permit
    /// of `gate` (taken by the writer right before the write, P0-01.8). A refusal ends the call
    /// with [CallError::SendRefused] and nothing written. `None` is [Self::request_value].
    pub async fn request_value_gated<P: Serialize>(
        &self,
        method: &str,
        params: &P,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, CallError> {
        let deadline = (self.config.deadline_for)(method);
        self.call(method, params, deadline, gate).await
    }

    /// An optional discovery read with a bounded wait. A silent unsupported method is forgotten
    /// without probing or retiring an otherwise usable session.
    pub(crate) async fn optional_read<P: Serialize>(
        &self,
        method: &str,
        params: &P,
        limit: Duration,
    ) -> Result<Value, CallError> {
        self.request_without_probe(method, params, limit).await
    }

    /// Forget an unanswered request without retiring the session. A rejected
    /// pause must leave normal Stop and other controls available.
    pub(crate) async fn request_without_probe<P: Serialize>(
        &self,
        method: &str,
        params: &P,
        limit: Duration,
    ) -> Result<Value, CallError> {
        self.call_inner(method, params, Some(limit), false, None)
            .await
    }

    async fn call<P: Serialize>(
        &self,
        method: &str,
        params: &P,
        deadline: Option<Duration>,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, CallError> {
        self.call_inner(method, params, deadline, true, gate).await
    }

    async fn call_inner<P: Serialize>(
        &self,
        method: &str,
        params: &P,
        deadline: Option<Duration>,
        probe_on_timeout: bool,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<Value, CallError> {
        let params =
            serde_json::to_value(params).map_err(|error| CallError::Decode(error.to_string()))?;
        let id = RpcId::Int(self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, mut rx) = oneshot::channel();
        let sent_at = *self.shared.heard.borrow();
        {
            let mut pending = self.shared.pending.lock().map_err(|_| CallError::Closed)?;
            if self.is_closed() {
                return Err(CallError::Closed);
            }
            pending.insert(id.clone(), Slot::Waiting(tx));
        }
        let frame = request_frame(&id, method, params);
        let queued = match gate {
            Some(gate) => self
                .writer
                .send(Out::Gated {
                    id: id.clone(),
                    frame,
                    gate,
                })
                .is_ok(),
            None => send_frame(&self.writer, self.tap.as_ref(), frame),
        };
        if !queued {
            self.forget(&id);
            return Err(CallError::Closed);
        }
        let answer = match deadline {
            None => (&mut rx).await,
            Some(limit) => match tokio::time::timeout(limit, &mut rx).await {
                Ok(answer) => answer,
                Err(_) if !probe_on_timeout => {
                    if let Ok(answer) = rx.try_recv() {
                        return answer;
                    }
                    self.forget(&id);
                    return Err(CallError::Deadline {
                        method: method.to_owned(),
                    });
                }
                Err(_) => return self.past_deadline(&id, method, sent_at, rx),
            },
        };
        match answer {
            Ok(answer) => answer,
            Err(_) => Err(CallError::Closed),
        }
    }

    fn past_deadline(
        &self,
        id: &RpcId,
        method: &str,
        sent_at: u64,
        mut rx: oneshot::Receiver<Result<Value, CallError>>,
    ) -> Result<Value, CallError> {
        let retires_alone = method == "initialize";
        if let Ok(mut pending) = self.shared.pending.lock()
            && let Some(Slot::Waiting(_)) = pending.remove(id)
            && !retires_alone
            && self.shared.late_slots.load(Ordering::Relaxed) < MAX_LATE_SLOTS
        {
            self.shared.late_slots.fetch_add(1, Ordering::Relaxed);
            pending.insert(
                id.clone(),
                Slot::Late {
                    method: method.to_string(),
                },
            );
        }
        // The answer may have landed between the timeout and taking the lock.
        if let Ok(answer) = rx.try_recv() {
            return answer;
        }
        if retires_alone {
            self.shared.retire(method);
        } else if *self.shared.heard.borrow() == sent_at
            && !self.shared.probing.swap(true, Ordering::SeqCst)
        {
            self.start_probe(method.to_string());
        }
        Err(CallError::Deadline {
            method: method.to_string(),
        })
    }

    /// v1 liveness probe: `config/read`, or any frame, within the window; else retire.
    fn start_probe(&self, method: String) {
        let connection = self.clone();
        let window = self.config.liveness_window;
        tokio::spawn(async move {
            let mut heard = connection.shared.heard.subscribe();
            heard.mark_unchanged();
            let params = json!({ "cwd": null, "includeLayers": false });
            let probe = connection.call("config/read", &params, None, None);
            let alive = tokio::time::timeout(window, async {
                tokio::select! {
                    result = probe => !matches!(result, Err(CallError::Closed)),
                    changed = heard.changed() => changed.is_ok(),
                }
            })
            .await
            .unwrap_or(false);
            connection.shared.probing.store(false, Ordering::SeqCst);
            if !alive {
                connection.shared.retire(&method);
            }
        });
    }

    /// Send a notification.
    pub fn notify<P: Serialize>(&self, method: &str, params: &P) -> Result<(), CallError> {
        let params =
            serde_json::to_value(params).map_err(|error| CallError::Decode(error.to_string()))?;
        if send_frame(
            &self.writer,
            self.tap.as_ref(),
            notification_frame(method, params),
        ) {
            Ok(())
        } else {
            Err(CallError::Closed)
        }
    }

    /// Answer a server request.
    pub fn respond(&self, id: &RpcId, result: Value) -> Result<(), CallError> {
        if send_frame(&self.writer, self.tap.as_ref(), response_frame(id, result)) {
            Ok(())
        } else {
            Err(CallError::Closed)
        }
    }

    /// Answer a server request with an error.
    pub fn respond_error(&self, id: &RpcId, error: &RpcError) -> Result<(), CallError> {
        if send_frame(&self.writer, self.tap.as_ref(), error_frame(id, error)) {
            Ok(())
        } else {
            Err(CallError::Closed)
        }
    }

    fn forget(&self, id: &RpcId) {
        if let Ok(mut pending) = self.shared.pending.lock() {
            pending.remove(id);
        }
    }
}

fn send_frame(writer: &mpsc::UnboundedSender<Out>, tap: Option<&Tap>, frame: Value) -> bool {
    if let Some(tap) = tap {
        tap(Direction::Outbound, &frame);
    }
    writer.send(Out::Frame(frame)).is_ok()
}

/// A gated request waiting for its permit (P0-01.8).
struct GatedFrame {
    id: RpcId,
    frame: Value,
    gate: Arc<dyn SendGate>,
}

type Acquiring = std::pin::Pin<
    Box<
        dyn std::future::Future<
                Output = Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused>,
            > + Send,
    >,
>;

/// The writer task. Ungated frames are written in order as they come. Gated requests (P0-01.8)
/// wait for their permit one at a time, in their own order, without holding up the ungated
/// frames behind them (an interrupt or an approval answer never waits for a memory pause). Once
/// permitted, a gated request is written only if its caller still waits for it (a call that
/// reached its deadline while it waited already answered Unknown: writing it now would start a
/// turn nobody waits for), under the permit, which is dropped after the flush.
///
/// Order: an ungated frame queued after a gated request can now be written before it. That is
/// safe because no ungated frame targets a turn whose `turn/start` has not been answered yet: an
/// interrupt and an ordinary steer name the turn id, which comes only from that answer (or from
/// a `turn/started` notification Codex sends after it read the request), and approval answers
/// reply to server requests that a turn Codex already runs sent. Keep it so: a new ungated frame
/// that refers to a gated request's turn must wait for that request's answer.
///
/// Deadline race: the call's deadline can fire after [still_waiting] said yes and before
/// [write_line] finishes. The frame is then written, and the call has already answered
/// [CallError::Deadline] (Unknown), exactly as for any request written just before its deadline:
/// [Connection::past_deadline] turned the slot `Late`, so the answer arrives as
/// [Inbound::LateResponse], and the engine stops a `turn/start` it does not own
/// (`Actor::on_late_turn_start`, engine.rs, v1 CodexAdapterV2.ts:6611-6640). A late
/// adopting `turn/steer` gets no such stop (its input lands in a turn the engine does not own),
/// and with [MAX_LATE_SLOTS] kept slots already in use the answer is only a diagnostic. The permit
/// was held across that write, so a memory pause still waited for it.
async fn write_frames<W: AsyncWrite + Unpin>(
    mut stdin: W,
    mut outbox: mpsc::UnboundedReceiver<Out>,
    shared: Arc<Shared>,
    tap: Option<Tap>,
) {
    let mut gated: std::collections::VecDeque<GatedFrame> = std::collections::VecDeque::new();
    let mut acquiring: Option<Acquiring> = None;
    loop {
        if acquiring.is_none()
            && let Some(next) = gated.front()
        {
            let gate = Arc::clone(&next.gate);
            acquiring = Some(Box::pin(async move { gate.acquire().await }));
        }
        tokio::select! {
            biased;
            out = outbox.recv() => match out {
                Some(Out::Frame(frame)) => {
                    if !write_line(&mut stdin, &frame).await {
                        break;
                    }
                }
                Some(Out::Gated { id, frame, gate }) => {
                    gated.push_back(GatedFrame { id, frame, gate });
                }
                Some(Out::Close) | None => break,
            },
            permit = async {
                match acquiring.as_mut() {
                    Some(acquire) => acquire.await,
                    None => std::future::pending().await,
                }
            } => {
                acquiring = None;
                let Some(GatedFrame { id, frame, .. }) = gated.pop_front() else {
                    continue;
                };
                match permit {
                    Ok(permit) => {
                        if !still_waiting(&shared, &id) {
                            drop(permit);
                            abandon_late(&shared, id);
                            continue;
                        }
                        if let Some(tap) = &tap {
                            tap(Direction::Outbound, &frame);
                        }
                        let written = write_line(&mut stdin, &frame).await;
                        // Across the write and its flush only: the reply is awaited by the
                        // caller, never under the permit.
                        drop(permit);
                        if !written {
                            break;
                        }
                    }
                    Err(_) => refuse(&shared, id),
                }
            }
        }
    }
    // Closing (or stdin gone): gated requests still waiting are never written.
    drop(acquiring);
    for GatedFrame { id, .. } in gated {
        abandon(&shared, id);
    }
    let _ = stdin.shutdown().await;
}

/// Whether the caller of request `id` still waits for its answer (not past its deadline).
fn still_waiting(shared: &Shared, id: &RpcId) -> bool {
    shared
        .pending
        .lock()
        .is_ok_and(|pending| matches!(pending.get(id), Some(Slot::Waiting(_))))
}

/// A permitted gated request whose call already reached its deadline: never written; its kept
/// slot is released.
fn abandon_late(shared: &Shared, id: RpcId) {
    let slot = shared
        .pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&id));
    if let Some(Slot::Late { method }) = slot {
        shared.late_slots.fetch_sub(1, Ordering::Relaxed);
        let _ = shared.inbound.send(Inbound::Diagnostic(format!(
            "{method} reached its deadline while it waited for its send gate; it was not sent"
        )));
    }
}

/// A gated request still waiting when the connection closes: never written; its call ends
/// [CallError::Closed].
fn abandon(shared: &Shared, id: RpcId) {
    let slot = shared
        .pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&id));
    match slot {
        Some(Slot::Waiting(sender)) => {
            let _ = sender.send(Err(CallError::Closed));
        }
        Some(Slot::Late { .. }) => {
            shared.late_slots.fetch_sub(1, Ordering::Relaxed);
        }
        None => {}
    }
}

/// Write one frame as a line and flush it; false when Codex's stdin is gone.
async fn write_line<W: AsyncWrite + Unpin>(stdin: &mut W, frame: &Value) -> bool {
    let mut line = frame.to_string();
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
}

/// A gated request's gate refused it: nothing was written, so its call ends with
/// [CallError::SendRefused]. A call already past its deadline has its kept slot released.
fn refuse(shared: &Shared, id: RpcId) {
    let slot = shared
        .pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&id));
    match slot {
        Some(Slot::Waiting(sender)) => {
            let _ = sender.send(Err(CallError::SendRefused));
        }
        Some(Slot::Late { method }) => {
            shared.late_slots.fetch_sub(1, Ordering::Relaxed);
            let _ = shared.inbound.send(Inbound::Diagnostic(format!(
                "{method} past its deadline was refused by its send gate; nothing was sent"
            )));
        }
        None => {}
    }
}

fn resolve(shared: &Shared, id: RpcId, answer: Result<Value, RpcError>) {
    let slot = shared
        .pending
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&id));
    match slot {
        Some(Slot::Waiting(sender)) => {
            let _ = sender.send(answer.map_err(CallError::Rpc));
        }
        Some(Slot::Late { method }) => {
            shared.late_slots.fetch_sub(1, Ordering::Relaxed);
            let _ = shared.inbound.send(Inbound::LateResponse {
                id,
                method,
                result: answer,
            });
        }
        None => {
            let _ = shared.inbound.send(Inbound::Diagnostic(format!(
                "answer for id {id} that no call is waiting for"
            )));
        }
    }
}

#[cfg(test)]
mod optional_read_tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[tokio::test(start_paused = true)]
    async fn optional_goal_read_timeout_keeps_the_connection_usable() {
        let (client_write, server_read) = tokio::io::duplex(4096);
        let (mut server_write, client_read) = tokio::io::duplex(4096);
        let (connection, _inbound) = Connection::start(client_write, client_read, None);
        let mut server_read = BufReader::new(server_read);
        let read = {
            let connection = connection.clone();
            tokio::spawn(async move {
                connection
                    .optional_read("thread/goal/get", &json!({}), Duration::from_secs(10))
                    .await
            })
        };
        let mut line = String::new();
        server_read.read_line(&mut line).await.unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&line).unwrap()["method"],
            "thread/goal/get"
        );
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(matches!(
            read.await.unwrap(),
            Err(CallError::Deadline { .. })
        ));
        assert!(!connection.is_closed());
        let later = {
            let connection = connection.clone();
            tokio::spawn(async move { connection.request_value("test/later", &json!({})).await })
        };
        line.clear();
        server_read.read_line(&mut line).await.unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "test/later");
        server_write
            .write_all(
                format!("{}\n", json!({"id":request["id"], "result":{"ok":true}})).as_bytes(),
            )
            .await
            .unwrap();
        assert_eq!(later.await.unwrap().unwrap(), json!({"ok":true}));
        connection.close_input();
    }

    #[tokio::test]
    async fn non_utf8_byte_in_stdout_does_not_close_connection() {
        let (client_write, server_read) = tokio::io::duplex(4096);
        let (mut server_write, client_read) = tokio::io::duplex(4096);
        let (connection, mut inbound) = Connection::start(client_write, client_read, None);
        let mut server_read = BufReader::new(server_read);

        let call = {
            let connection = connection.clone();
            tokio::spawn(async move { connection.request_value("test/ping", &json!({})).await })
        };
        let mut req_line = String::new();
        server_read.read_line(&mut req_line).await.unwrap();
        let req: Value = serde_json::from_str(&req_line).unwrap();

        // Send a line with an invalid UTF-8 byte before the valid JSON-RPC response.
        server_write
            .write_all(b"{\"method\":\"noisy\",\"params\":{\"raw\":\"\xff\xfe\"}}\n")
            .await
            .unwrap();
        server_write
            .write_all(format!("{}\n", json!({"id": req["id"], "result": {"ok": true}})).as_bytes())
            .await
            .unwrap();
        server_write.flush().await.unwrap();

        let answer = call.await.unwrap();
        assert_eq!(
            answer,
            Ok(json!({"ok": true})),
            "invalid UTF-8 byte must not terminate the live Codex connection"
        );
        assert!(!connection.is_closed());
        connection.close_input();
        drop(server_write);
        while let Some(msg) = inbound.recv().await {
            if matches!(msg, Inbound::Closed) {
                break;
            }
        }
    }

    #[tokio::test]
    async fn oversized_stdout_line_is_discarded_and_subsequent_frame_is_processed() {
        let (client_write, server_read) = tokio::io::duplex(4096);
        let (mut server_write, client_read) = tokio::io::duplex(4096);
        let (connection, mut inbound) = Connection::start_with_max_line_bytes(
            client_write,
            client_read,
            None,
            TransportConfig::default(),
            128,
        );
        let mut server_read = BufReader::new(server_read);

        let call = {
            let connection = connection.clone();
            tokio::spawn(
                async move { connection.request_value("test/after-big", &json!({})).await },
            )
        };
        let mut req_line = String::new();
        server_read.read_line(&mut req_line).await.unwrap();
        let req: Value = serde_json::from_str(&req_line).unwrap();

        // Send a 512-byte oversized line (> 128-byte cap), followed by a valid response frame.
        let mut oversized = vec![b'a'; 512];
        oversized.push(b'\n');
        server_write.write_all(&oversized).await.unwrap();
        server_write
            .write_all(
                format!("{}\n", json!({"id": req["id"], "result": {"after": true}})).as_bytes(),
            )
            .await
            .unwrap();
        server_write.flush().await.unwrap();

        let answer = call.await.unwrap();
        assert_eq!(answer, Ok(json!({"after": true})));
        assert!(!connection.is_closed());

        let mut saw_oversized_diag = false;
        connection.close_input();
        drop(server_write);
        while let Some(msg) = inbound.recv().await {
            match msg {
                Inbound::Diagnostic(text) if text.contains("discarded oversized stdout line") => {
                    saw_oversized_diag = true;
                }
                Inbound::Closed => break,
                _ => {}
            }
        }
        assert!(
            saw_oversized_diag,
            "oversized line drop must emit an Inbound::Diagnostic warning"
        );
    }
}
