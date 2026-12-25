//! MSP wire: JSON-RPC 2.0 dialect over [crate::jsonl::Connection], command ids, retries and server requests.
//!
//! Framing (MSP 1.4 msp-wire "Framing and caps", `@muse-code/sdk` 1.4.6 `connection.js`): one JSON-RPC 2.0
//! object per LF-terminated line, CR before LF tolerated, empty lines ignored. Client request ids are strings
//! minted here (`g<n>`); server-initiated requests (`approval/request`, `userInput/request`) carry positive
//! integer ids and get a presentation receipt `{}` (the decision travels as `approval/decide` /
//! `userInput/answer`), any other server request `methodNotFound`. Every MSP error carries `error.data.kind`;
//! callers branch on the kind and never show the message. A frame the SDK would report as a protocol error
//! (not JSON, not an object, not JSON-RPC 2.0, a response for no pending request, a malformed response) reaches
//! the session as [MspInbound::ProtocolError]; the helper fails its session on those (engine-helper
//! muse/index.ts `onProtocolError`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_engine_api::SendGate;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::ChildStdin;
use tokio::sync::mpsc;

use crate::inline_image::{Recovery, SizeError, stated_limit, too_large};
use crate::jsonl::{
    CANCELLED_BEFORE_WRITE, CallError, Connection, Dialect, Inbound, RemoteError, WriteCancel,
};

/// The kind a response that breaks the JSON-RPC response rules completes its call with.
const PROTOCOL_KIND: &str = "protocolError";

/// Server requests that get a presentation receipt (`{}`); the decision is a separate command.
const RECEIPT_REQUESTS: [&str; 2] = ["approval/request", "userInput/request"];

/// Error kinds that admitted nothing and may be retried with the same command id (connection.js
/// `command`: overloaded -32001, backpressured -32031).
const RETRYABLE_NOTHING_ADMITTED: [&str; 2] = ["overloaded", "backpressured"];

/// Error kinds that refuse a command before anything was admitted (engine-helper muse/index.ts startTurn
/// and steer: the input never reached the session).
const ADMISSION_REFUSALS: [&str; 4] = [
    "commandRejected",
    "invalidParams",
    "inputTooLarge",
    "backpressured",
];

/// The correlation key of a request id: strings and integers never compare equal (connection.js
/// `requestKey`).
fn id_key(id: &Value) -> Option<String> {
    match id {
        Value::String(text) => Some(format!("s:{text}")),
        Value::Number(number) => number
            .as_i64()
            .map(|n| format!("n:{n}"))
            .or_else(|| number.as_u64().map(|n| format!("n:{n}"))),
        _ => None,
    }
}

fn protocol_violation(message: &str) -> RemoteError {
    RemoteError {
        code: Some(PROTOCOL_KIND.to_string()),
        message: message.to_string(),
    }
}

/// MSP responses for [Connection]: `{jsonrpc:"2.0", id, result}` or `{jsonrpc:"2.0", id, error:{code,
/// message, data:{kind}}}`. Malformed lines are forwarded to the session as protocol errors.
pub(crate) struct MspDialect {
    /// Every line that is not a response, in read order: records with a method or without the JSON-RPC
    /// 2.0 version, and dropped (malformed) lines. The reader calls the dialect for each line before it
    /// hands anything on, so this one channel keeps the host's frame order.
    ordered: mpsc::UnboundedSender<Ordered>,
}

/// One line the dialect saw that completes no call.
enum Ordered {
    Record(Value),
    Malformed(&'static str),
}

impl Dialect for MspDialect {
    fn response(&self, record: &Value) -> Option<(String, Result<Value, RemoteError>)> {
        let frame = record.as_object()?;
        if frame.contains_key("method")
            || frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        {
            let _ = self.ordered.send(Ordered::Record(record.clone()));
            return None;
        }
        let key = id_key(frame.get("id")?)?;
        let answer = match (frame.get("result"), frame.get("error")) {
            (Some(Value::Object(result)), None) => Ok(Value::Object(result.clone())),
            (Some(_), None) => Err(protocol_violation("response result must be an object")),
            (None, Some(error)) => Err(remote_error(error)),
            // connection.js `#response`: the caller is rejected and the connection reports a protocol error.
            _ => {
                let _ = self.ordered.send(Ordered::Malformed(
                    "response must carry exactly one of result or error",
                ));
                Err(protocol_violation(
                    "response must carry exactly one of result or error",
                ))
            }
        };
        Some((key, answer))
    }

    fn malformed(&self, reason: &'static str) {
        let _ = self.ordered.send(Ordered::Malformed(reason));
    }
}

/// connection.js `#response`: an error object needs an integer code, a string message and a
/// `data.kind` string; anything else is a protocol violation for that request.
fn remote_error(error: &Value) -> RemoteError {
    let code_ok = error.get("code").and_then(Value::as_i64).is_some();
    let message = error.get("message").and_then(Value::as_str);
    let kind = error
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("kind"))
        .and_then(Value::as_str);
    match (code_ok, message, kind) {
        (true, Some(message), Some(kind)) => RemoteError {
            // A nested status describes the upstream request, not whether
            // this command was admitted. Preserve the protocol's verdict.
            code: Some(kind.to_string()),
            message: if ADMISSION_REFUSALS.contains(&kind)
                && (error["code"] == 413
                    || error["data"]["status"] == 413
                    || error["data"]["statusCode"] == 413)
            {
                // Only the limit it states is kept of the provider's text.
                match stated_limit(message) {
                    Some(limit) => format!("HTTP 413, limit {limit} bytes"),
                    None => "HTTP 413".to_owned(),
                }
            } else {
                message.to_string()
            },
        },
        (true, Some(_), None) => protocol_violation("MSP error response has no data.kind"),
        _ => protocol_violation("error response has an invalid error object"),
    }
}

/// How server-initiated requests are answered. Every server request is also handed on as
/// [MspInbound::ServerRequest], after its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServerRequests {
    /// A session: `approval/request` and `userInput/request` get the receipt `{}` (index.ts
    /// `onServerRequest`), anything else `methodNotFound`.
    Receipt,
    /// The probe registers no handler: the SDK answers every server request `methodNotFound`.
    MethodNotFound,
    /// Text generation refuses every server request with an internal error (textGeneration.ts
    /// `onServerRequest` throws).
    Refuse,
}

/// What the session reads from `muse serve`, in order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MspInbound {
    /// A server notification (`emittedAtMs` and other envelope members are dropped; `params` is `{}` when
    /// absent).
    Notification { method: String, params: Value },
    /// A server request (already answered by the wire per [ServerRequests]).
    ServerRequest { method: String },
    /// A frame the SDK reports through `onProtocolError`; the helper fails the session on it.
    ProtocolError(String),
    /// The host's output ended. Nothing follows.
    Closed(String),
}

/// Why an MSP call failed. The remote message is kept for logs and the auth heuristic only; it is
/// never shown to the person (engine-helper failures.ts).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MspError {
    Size(SizeError),
    Remote {
        kind: String,
        message: String,
    },
    Timeout,
    Transport(String),
    /// P0-01.8: the send gate refused the record; nothing was written.
    SendRefused,
    /// The gated record was never written.
    NotSent(String),
    /// The command's cancel ([CommandOptions::cancel]) won before anything was written.
    Cancelled,
    Protocol(String),
}

impl MspError {
    fn from_call(error: CallError) -> Self {
        match error {
            CallError::Remote(remote) if remote.code.as_deref() == Some(PROTOCOL_KIND) => {
                Self::Protocol(remote.message)
            }
            CallError::Remote(remote) => Self::Remote {
                kind: remote.code.unwrap_or_else(|| "unknown".to_string()),
                message: remote.message,
            },
            CallError::Timeout(_) => Self::Timeout,
            CallError::Transport(reason) => Self::Transport(reason),
            CallError::SendRefused => Self::SendRefused,
            CallError::NotSent(reason) if reason == CANCELLED_BEFORE_WRITE => Self::Cancelled,
            CallError::NotSent(reason) => Self::NotSent(reason),
        }
    }

    /// The MSP error kind, for remote errors.
    pub(crate) fn kind(&self) -> Option<&str> {
        match self {
            Self::Remote { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// Muse refused the command before admitting anything (index.ts startTurn / steer `refused`).
    pub(crate) fn is_admission_refusal(&self) -> bool {
        self.kind()
            .is_some_and(|kind| ADMISSION_REFUSALS.contains(&kind))
    }

    fn is_retryable_nothing_admitted(&self) -> bool {
        self.kind()
            .is_some_and(|kind| RETRYABLE_NOTHING_ADMITTED.contains(&kind))
    }

    /// The helper's sign-in heuristic on the error text (index.ts: /auth|login|sign.?in|unauthor/i).
    pub(crate) fn looks_like_auth(&self) -> bool {
        looks_like_auth(&self.text())
    }

    fn text(&self) -> String {
        match self {
            Self::Size(error) => error.to_string(),
            Self::Remote { message, .. } => message.clone(),
            Self::Timeout => "Muse operation timed out".to_string(),
            Self::Transport(reason) | Self::NotSent(reason) | Self::Protocol(reason) => {
                reason.clone()
            }
            Self::SendRefused => goat2_engine_api::SEND_REFUSED_MEMORY_WITHDRAWN.to_string(),
            Self::Cancelled => CANCELLED_BEFORE_WRITE.to_string(),
        }
    }
}

impl std::fmt::Display for MspError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Remote { kind, .. } => write!(f, "Muse answered {kind}"),
            other => f.write_str(&other.text()),
        }
    }
}

/// `/auth|login|sign.?in|unauthor/i` (engine-helper muse/index.ts and textGeneration.ts).
pub(crate) fn looks_like_auth(text: &str) -> bool {
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let at = |index: usize, word: &str| {
        let word: Vec<char> = word.chars().collect();
        lower.get(index..index + word.len()) == Some(word.as_slice())
    };
    (0..lower.len()).any(|index| {
        at(index, "auth")
            || at(index, "login")
            || at(index, "unauthor")
            || (at(index, "sign") && (at(index + 4, "in") || at(index + 5, "in")))
    })
}

/// A fresh UUIDv7 command id (MSP: "The idempotency handle (UUIDv7)"); the turn id of a fresh
/// `turn/start` derives from it.
pub(crate) fn mint_command_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// connection.js `defaultRetryDelay`: full jitter under min(2000, 50 * 2^(attempt-1)) ms.
fn retry_delay(attempt: u32) -> Duration {
    let ceiling = 2_000u64.min(50u64 << attempt.saturating_sub(1).min(16));
    let random = uuid::Uuid::new_v4().as_u64_pair().0;
    Duration::from_millis(random % (ceiling + 1))
}

/// How [MspClient::command] sends one command.
#[derive(Clone)]
pub(crate) struct CommandOptions {
    /// Reuse this id (a turn whose id must be known before the ack); minted when None.
    pub(crate) command_id: Option<String>,
    /// Attempts on `overloaded` / `backpressured`; the helper uses 3 for `turn/start` only.
    pub(crate) max_attempts: u32,
    /// The whole command's deadline, retries included (index.ts `deadline(..., 30_000)`).
    pub(crate) timeout: Duration,
    /// P0-01.8: a record that carries GOAT memory is written only under a permit of this gate.
    pub(crate) gate: Option<Arc<dyn SendGate>>,
    /// Abandons the command while nothing of it was written yet (a retry pause included) when cancelled
    /// ([MspError::Cancelled]); after a write began it no longer matters.
    pub(crate) cancel: Option<Arc<WriteCancel>>,
}

impl CommandOptions {
    /// One attempt, no gate, a fresh command id.
    pub(crate) fn once(timeout: Duration) -> Self {
        Self {
            command_id: None,
            max_attempts: 1,
            timeout,
            gate: None,
            cancel: None,
        }
    }
}

/// One MSP connection to a `muse serve` child.
#[derive(Clone)]
pub(crate) struct MspClient {
    connection: Arc<Connection>,
    next_id: Arc<AtomicU64>,
}

impl MspClient {
    /// Start reading `stdout`: responses complete their calls, everything else goes to the returned
    /// receiver as [MspInbound] (server requests are answered here).
    pub(crate) fn start(
        stdin: ChildStdin,
        stdout: crate::process::StartupOutput,
        requests: ServerRequests,
    ) -> (Self, mpsc::UnboundedReceiver<MspInbound>) {
        Self::start_io(stdin, stdout, requests)
    }

    /// [Self::start] over any byte streams (tests).
    pub(crate) fn start_io<W, R>(
        stdin: W,
        stdout: R,
        requests: ServerRequests,
    ) -> (Self, mpsc::UnboundedReceiver<MspInbound>)
    where
        W: AsyncWrite + Unpin + Send + 'static,
        R: AsyncRead + Unpin + Send + 'static,
    {
        let (ordered_tx, ordered_rx) = mpsc::unbounded_channel();
        let (connection, inbound) = Connection::start_io(
            stdin,
            stdout,
            MspDialect {
                ordered: ordered_tx,
            },
        );
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(pump(
            Arc::clone(&connection),
            inbound,
            ordered_rx,
            tx,
            requests,
        ));
        (
            Self {
                connection,
                next_id: Arc::new(AtomicU64::new(1)),
            },
            rx,
        )
    }

    fn next_id(&self) -> String {
        format!("g{}", self.next_id.fetch_add(1, Ordering::Relaxed))
    }

    fn frame(id: &str, method: &str, params: Option<Value>) -> Value {
        let mut frame = Map::new();
        frame.insert("jsonrpc".into(), json!("2.0"));
        frame.insert("id".into(), json!(id));
        frame.insert("method".into(), json!(method));
        if let Some(params) = params {
            frame.insert("params".into(), params);
        }
        Value::Object(frame)
    }

    /// A plain request (no command id). `params` None omits the member (never `null`).
    pub(crate) async fn request(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, MspError> {
        let id = self.next_id();
        let frame = Self::frame(&id, method, params);
        self.connection
            .call_bounded(format!("s:{id}"), &frame, timeout)
            .await
            .map_err(MspError::from_call)
    }

    /// An idempotent command: `params` gains `commandId`; `overloaded` / `backpressured` are retried with
    /// the same id and payload up to `max_attempts` within the one deadline; an ack whose `commandId`
    /// differs is a protocol error (connection.js `command`).
    pub(crate) async fn command(
        &self,
        method: &str,
        mut params: Map<String, Value>,
        options: CommandOptions,
    ) -> Result<Value, MspError> {
        let command_id = options.command_id.clone().unwrap_or_else(mint_command_id);
        params.insert("commandId".into(), json!(command_id));
        let mut params = Value::Object(params);
        let mut recovery = Recovery::default();
        let deadline = tokio::time::Instant::now() + options.timeout;
        let attempts = options.max_attempts.max(1);
        let mut attempt = 1;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(MspError::Timeout);
            }
            let id = self.next_id();
            let mut frame = Self::frame(&id, method, Some(params));
            let key = format!("s:{id}");
            // A memory-gated record waits for its permit; anything else is bounded and never queues behind it.
            let cancel = options.cancel.as_deref();
            let answer = match &options.gate {
                Some(gate) => {
                    self.connection
                        .call_gated_until(key, &frame, Arc::clone(gate), remaining, cancel)
                        .await
                }
                None => {
                    self.connection
                        .call_bounded_until(key, &frame, remaining, cancel)
                        .await
                }
            }
            .map_err(MspError::from_call);
            params = frame["params"].take();
            match answer {
                Ok(ack) => {
                    if let Some(echo) = ack.get("commandId")
                        && echo.as_str() != Some(command_id.as_str())
                    {
                        return Err(MspError::Protocol(format!(
                            "{method} ack commandId did not echo the command"
                        )));
                    }
                    return Ok(ack);
                }
                Err(MspError::Remote { kind, message })
                    if matches!(method, "turn/start" | "turn/steer")
                        && ADMISSION_REFUSALS.contains(&kind.as_str())
                        && (kind == "inputTooLarge" || too_large(&message)) =>
                {
                    // This rejection admitted nothing. Keep the command identity and acquire
                    // a fresh permit on the next write. A local resize timeout is a decline.
                    params = tokio::time::timeout_at(deadline, recovery.shrink(params, &message))
                        .await
                        .map_err(|_| MspError::Size(SizeError::Processing))?
                        .map_err(MspError::Size)?;
                }
                Err(error) if error.is_retryable_nothing_admitted() && attempt < attempts => {
                    let wait = retry_delay(attempt)
                        .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
                    // The refused attempt admitted nothing: a cancel during the pause gives the command up.
                    match options.cancel.as_deref() {
                        Some(cancel) => tokio::select! {
                            () = tokio::time::sleep(wait) => {}
                            () = cancel.cancelled() => return Err(MspError::Cancelled),
                        },
                        None => tokio::time::sleep(wait).await,
                    }
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// A client notification (`initialized`): no id, no answer.
    pub(crate) async fn notify(&self, method: &str) -> Result<(), MspError> {
        self.connection
            .send(&json!({ "jsonrpc": "2.0", "method": method }))
            .await
            .map_err(MspError::from_call)
    }

    /// End the child's input (EOF): the MSP drain starts.
    pub(crate) async fn close_input(&self) {
        self.connection.close_input().await;
    }
}

fn dropped(reason: &str) -> MspInbound {
    MspInbound::ProtocolError(format!("inbound frame dropped: {reason}"))
}

/// Hands the dialect's ordered lines on as [MspInbound], answering server requests itself. From the
/// reader's own stream it takes only responses that matched no pending call (a protocol error) and the
/// end of output, after everything the dialect saw before it.
async fn pump(
    connection: Arc<Connection>,
    mut inbound: mpsc::UnboundedReceiver<Inbound>,
    mut ordered: mpsc::UnboundedReceiver<Ordered>,
    tx: mpsc::UnboundedSender<MspInbound>,
    requests: ServerRequests,
) {
    let handle = |line: Ordered| match line {
        Ordered::Record(record) => classify(&connection, record, requests),
        Ordered::Malformed(reason) => Some(dropped(reason)),
    };
    let mut ordered_open = true;
    loop {
        tokio::select! {
            biased;
            line = ordered.recv(), if ordered_open => match line {
                Some(line) => {
                    if let Some(event) = handle(line) {
                        let _ = tx.send(event);
                    }
                }
                None => ordered_open = false,
            },
            message = inbound.recv() => match message {
                Some(Inbound::Record(record)) => {
                    let unmatched_response = record.get("method").is_none()
                        && record.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
                    if unmatched_response
                        && let Some(event) = classify(&connection, record, requests)
                    {
                        let _ = tx.send(event);
                    }
                }
                Some(Inbound::Closed(reason)) => {
                    while let Ok(line) = ordered.try_recv() {
                        if let Some(event) = handle(line) {
                            let _ = tx.send(event);
                        }
                    }
                    let _ = tx.send(MspInbound::Closed(reason));
                    return;
                }
                None => {
                    let _ = tx.send(MspInbound::Closed("engine output ended".to_string()));
                    return;
                }
            },
        }
    }
}

/// One record that completed no call: a notification, a server request (answered here, nothing handed
/// on), or a protocol violation.
fn classify(
    connection: &Arc<Connection>,
    record: Value,
    requests: ServerRequests,
) -> Option<MspInbound> {
    let Value::Object(mut frame) = record else {
        return Some(MspInbound::ProtocolError(
            "inbound frame is not an object".to_string(),
        ));
    };
    if frame.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(MspInbound::ProtocolError(
            "inbound frame is not a JSON-RPC 2.0 object".to_string(),
        ));
    }
    let method = match frame.get("method") {
        Some(Value::String(method)) => Some(method.clone()),
        Some(_) => {
            return Some(MspInbound::ProtocolError(
                "inbound frame has a non-string method".to_string(),
            ));
        }
        None => None,
    };
    let id = frame.remove("id");
    match (method, id) {
        (Some(method), None) => Some(MspInbound::Notification {
            method,
            params: frame
                .remove("params")
                .filter(|params| !params.is_null())
                .unwrap_or_else(|| json!({})),
        }),
        (Some(method), Some(id)) => {
            if id.as_u64().is_none_or(|n| n == 0) {
                return Some(MspInbound::ProtocolError(
                    "server request id must be a positive integer".to_string(),
                ));
            }
            let receipt =
                requests == ServerRequests::Receipt && RECEIPT_REQUESTS.contains(&method.as_str());
            let reply = if receipt {
                json!({ "jsonrpc": "2.0", "id": id, "result": {} })
            } else if requests == ServerRequests::Refuse {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32603,
                        "message": "GOAT text generation cannot approve interactive requests.",
                        "data": { "kind": "internal" },
                    },
                })
            } else {
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": {
                        "code": -32601,
                        "message": format!("method not found: {method}"),
                        "data": { "kind": "methodNotFound", "retryable": false },
                    },
                })
            };
            let connection = Arc::clone(connection);
            // A reply must never hold up reading (a child that stops reading its stdin would).
            tokio::spawn(async move {
                let _ = connection.send(&reply).await;
            });
            Some(MspInbound::ServerRequest { method })
        }
        (None, Some(id)) if id_key(&id).is_some() => Some(MspInbound::ProtocolError(
            "response for unknown request id".to_string(),
        )),
        (None, _) => Some(MspInbound::ProtocolError(
            "response has no usable id".to_string(),
        )),
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
