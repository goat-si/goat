//! The CDP transport: one multiplexed browser connection carrying flattened target sessions, over a
//! WebSocket (`ws://127.0.0.1:<port>/devtools/browser/...`) or the DevTools pipe (the browser's
//! fds 3 and 4, NUL-delimited frames).
//!
//! Calls are matched to answers by id; everything without an id is an event and goes, in order, to
//! the single [CdpEvents] receiver the port's event loop owns. When the reader ends (browser exit,
//! socket close, an invalid frame) every pending call fails with [CdpError::Closed] and
//! [CdpConnection::is_closed] turns true. No frame content is ever logged.

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

/// Largest frame accepted from the browser (a full-page screenshot or PDF in base64 fits).
pub(crate) const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// One event from the browser or one of its flattened sessions.
#[derive(Clone)]
pub(crate) struct CdpEvent {
    pub(crate) session_id: Option<String>,
    pub(crate) method: String,
    pub(crate) params: Value,
}

impl std::fmt::Debug for CdpEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Event params carry page URLs and content: only the method is printed.
        f.debug_struct("CdpEvent")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// The in-order event stream of one connection.
pub(crate) type CdpEvents = mpsc::UnboundedReceiver<CdpEvent>;

/// Why a call failed. Display never includes browser-provided text (it may quote a URL).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum CdpError {
    #[error("the browser connection is closed")]
    Closed,
    #[error("the browser did not answer in time")]
    Timeout,
    #[error("the browser refused the call (code {code})")]
    Protocol { code: i64, message: String },
    #[error("the browser connection could not be opened")]
    Connect,
}

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, CdpError>>>>>;

/// A live browser connection. Dropping it stops its reader and writer tasks.
pub(crate) struct CdpConnection {
    next_id: AtomicU64,
    pending: Pending,
    out: mpsc::UnboundedSender<String>,
    closed: watch::Receiver<bool>,
    tasks: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for CdpConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CdpConnection")
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl Drop for CdpConnection {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

struct Wiring {
    pending: Pending,
    events: mpsc::UnboundedSender<CdpEvent>,
    closed: watch::Sender<bool>,
}

impl Wiring {
    /// Routes one inbound frame; false when the frame is not valid CDP (the connection ends).
    fn dispatch(&self, frame: &str) -> bool {
        let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(frame) else {
            return false;
        };
        if let Some(id) = map.get("id").and_then(Value::as_u64) {
            let result = match map.remove("error") {
                Some(error) => Err(CdpError::Protocol {
                    code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                }),
                None => Ok(map.remove("result").unwrap_or_else(|| json!({}))),
            };
            let waiter = self
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            if let Some(waiter) = waiter {
                let _ = waiter.send(result);
            }
            return true;
        }
        let Some(method) = map.get("method").and_then(Value::as_str).map(str::to_owned) else {
            return false;
        };
        let event = CdpEvent {
            session_id: map
                .get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            method,
            params: map.remove("params").unwrap_or_else(|| json!({})),
        };
        let _ = self.events.send(event);
        true
    }

    fn close(&self) {
        let _ = self.closed.send(true);
        let waiters: Vec<_> = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain()
            .map(|(_, waiter)| waiter)
            .collect();
        for waiter in waiters {
            let _ = waiter.send(Err(CdpError::Closed));
        }
    }
}

impl CdpConnection {
    fn wire() -> (Wiring, mpsc::UnboundedReceiver<String>, CdpEvents, Self) {
        let pending: Pending = Arc::default();
        let (out, out_rx) = mpsc::unbounded_channel();
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (closed_tx, closed_rx) = watch::channel(false);
        let wiring = Wiring {
            pending: pending.clone(),
            events: events_tx,
            closed: closed_tx,
        };
        let connection = Self {
            next_id: AtomicU64::new(1),
            pending,
            out,
            closed: closed_rx,
            tasks: Vec::new(),
        };
        (wiring, out_rx, events_rx, connection)
    }

    /// Connects to a browser WebSocket endpoint; only `ws://` on a loopback address is accepted.
    pub(crate) async fn connect_ws(
        url: &str,
        deadline: Instant,
    ) -> Result<(Self, CdpEvents), CdpError> {
        let parsed = url::Url::parse(url).map_err(|_| CdpError::Connect)?;
        let loopback = match parsed.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        if parsed.scheme() != "ws" || !loopback {
            return Err(CdpError::Connect);
        }
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_FRAME_BYTES))
            .max_frame_size(Some(MAX_FRAME_BYTES));
        let connect =
            tokio_tungstenite::connect_async_with_config(parsed.as_str(), Some(config), false);
        match tokio::time::timeout_at(deadline, connect).await {
            Ok(Ok((ws, _))) => Ok(Self::over_ws(ws)),
            Ok(Err(_)) => Err(CdpError::Connect),
            Err(_) => Err(CdpError::Timeout),
        }
    }

    /// Runs the connection over an open WebSocket.
    pub(crate) fn over_ws<S>(ws: tokio_tungstenite::WebSocketStream<S>) -> (Self, CdpEvents)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (wiring, mut out_rx, events, mut connection) = Self::wire();
        let (mut sink, mut stream) = ws.split();
        let writer = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                if sink.send(Message::Text(frame.into())).await.is_err() {
                    return;
                }
            }
            let _ = sink.close().await;
        });
        let reader = tokio::spawn(async move {
            while let Some(message) = stream.next().await {
                let ok = match message {
                    Ok(Message::Text(text)) => wiring.dispatch(text.as_str()),
                    Ok(Message::Binary(bytes)) => {
                        std::str::from_utf8(&bytes).is_ok_and(|text| wiring.dispatch(text))
                    }
                    Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_)) => true,
                    Ok(Message::Close(_)) | Err(_) => false,
                };
                if !ok {
                    break;
                }
            }
            wiring.close();
        });
        connection.tasks = vec![writer, reader];
        (connection, events)
    }

    /// Runs the connection over the DevTools pipe: `write` feeds the browser's fd 3 and `read`
    /// drains its fd 4.
    pub(crate) fn over_pipe<R, W>(read: R, write: W) -> (Self, CdpEvents)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (wiring, mut out_rx, events, mut connection) = Self::wire();
        let writer = tokio::spawn(async move {
            let mut write = write;
            while let Some(frame) = out_rx.recv().await {
                let mut bytes = frame.into_bytes();
                bytes.push(0);
                if write.write_all(&bytes).await.is_err() || write.flush().await.is_err() {
                    return;
                }
            }
        });
        let reader = tokio::spawn(async move {
            let mut read = read;
            let mut buffer: Vec<u8> = Vec::with_capacity(64 * 1024);
            let mut chunk = vec![0u8; 64 * 1024];
            'frames: loop {
                let n = match read.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let mut index = buffer.len();
                buffer.extend_from_slice(&chunk[..n]);
                let mut start = 0;
                while let Some(offset) = buffer[index..].iter().position(|b| *b == 0) {
                    let end = index + offset;
                    let ok = std::str::from_utf8(&buffer[start..end])
                        .is_ok_and(|text| wiring.dispatch(text));
                    if !ok {
                        break 'frames;
                    }
                    start = end + 1;
                    index = start;
                }
                buffer.drain(..start);
                if buffer.len() > MAX_FRAME_BYTES {
                    break;
                }
            }
            wiring.close();
        });
        connection.tasks = vec![writer, reader];
        (connection, events)
    }

    /// Whether the browser side has gone away.
    pub(crate) fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Resolves once the connection is closed.
    pub(crate) async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|c| *c).await;
    }

    /// Sends one call (to the browser, or to a flattened session) and waits for its answer.
    pub(crate) async fn call(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        if self.is_closed() {
            return Err(CdpError::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut frame = json!({"id": id, "method": method, "params": params});
        if let Some(session_id) = session_id {
            frame["sessionId"] = Value::String(session_id.to_owned());
        }
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, tx);
        // Closed between the check above and the insert: the reader already drained pending.
        if self.is_closed() || self.out.send(frame.to_string()).is_err() {
            self.forget(id);
            return Err(CdpError::Closed);
        }
        match tokio::time::timeout_at(deadline, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CdpError::Closed),
            Err(_) => {
                self.forget(id);
                Err(CdpError::Timeout)
            }
        }
    }

    fn forget(&self, id: u64) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;
