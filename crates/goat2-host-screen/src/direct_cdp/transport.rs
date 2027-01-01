//! The CDP transport: one multiplexed browser connection carrying flattened target sessions over a
//! loopback WebSocket (`ws://127.0.0.1:<port>/devtools/browser/...`).
//!
//! Calls are matched to answers by id; everything without an id is an event and goes, in order, to
//! the single [CdpEvents] receiver the port's event loop owns. When the reader ends (browser exit,
//! socket close, an invalid frame) every pending call fails with [CdpError::Closed] and
//! [CdpConnection::is_closed] turns true. No frame content is ever logged.

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

#[path = "transport_native.rs"]
mod native;
pub use native::NativeMessagingCdpTransport;

tokio::task_local! {
    /// Set by a transport whose [CdpTransport::says_when_queued] holds, in the poll that hands the command over.
    pub(crate) static QUEUED: Cell<bool>;
    /// The main-frame `loaderId` of the admitted page, when an admitted op calls the browser (`None` if not yet seen).
    pub(crate) static ADMITTED_LOADER: Option<String>;
}

/// Target address for a CDP command.
/// - Headless Chromium addresses tabs by `session_id` on one browser WS.
/// - Chrome MV3 addresses tabs by `external_tab_id` + optional child `session_id` (Chrome 125+ flat sessions).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CdpTarget {
    /// Extension numeric tab id when using the Chrome MV3 backend; `None` for headless browser-root WS.
    pub external_tab_id: Option<i64>,
    /// Flattened CDP session id (main page session in headless; child OOPIF/worker session in MV3).
    pub session_id: Option<String>,
}

impl CdpTarget {
    pub fn browser() -> Self {
        Self {
            external_tab_id: None,
            session_id: None,
        }
    }

    pub fn session(session_id: impl Into<String>) -> Self {
        Self {
            external_tab_id: None,
            session_id: Some(session_id.into()),
        }
    }

    pub fn chrome_tab(external_tab_id: i64, session_id: Option<String>) -> Self {
        Self {
            external_tab_id: Some(external_tab_id),
            session_id,
        }
    }
}

/// Reason a tab's CDP transport detached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportDetachReason {
    CanceledByUser,
    ReplacedWithDevtools,
    TargetClosed,
    TransportLost,
}

/// Unified inbound event stream emitted by either headless WebSocket CDP or Chrome MV3 bridge.
#[derive(Debug, Clone)]
pub enum TransportEvent {
    Cdp {
        target: CdpTarget,
        method: String,
        params: Value,
    },
    Detached {
        external_tab_id: Option<i64>,
        session_id: Option<String>,
        reason: TransportDetachReason,
    },
    HumanYield {
        external_tab_id: i64,
        reason: String,
    },
    HumanResume {
        external_tab_id: i64,
    },
    DownloadObserved {
        external_tab_id: Option<i64>,
        download_id: String,
        filename: String,
        state: String,
        mime: Option<String>,
        total_bytes: Option<u64>,
    },
    TabUpdated {
        external_tab_id: i64,
        url: Option<String>,
        title: Option<String>,
        status: Option<String>,
        discarded: bool,
        /// None when the browser did not say.
        minimized: Option<bool>,
    },
    TabRemoved {
        external_tab_id: i64,
    },
    /// This many events never arrived. The control, detach, dialog and tab states among them follow
    /// as ordinary events; everything else known about the pages is stale.
    EventsLost {
        missed: u64,
    },
}

/// Abstract CDP command transport shared between headless Chromium and Chrome MV3 extension.
#[async_trait]
pub trait CdpTransport: Send + Sync {
    /// Sends one CDP command to the root browser or a specific tab/child session.
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError>;

    fn is_closed(&self) -> bool;

    async fn close(&self);

    /// Whether a call may wait for room before it hands its command over, and then says so through [QUEUED]. Any other
    /// transport hands it over in the first poll.
    fn says_when_queued(&self) -> bool {
        false
    }

    /// Resolves once every event received before now was handled. None when the transport cannot tell.
    fn mark_events(&self) -> Option<oneshot::Receiver<()>> {
        None
    }

    /// The event loop reached the mark `id`.
    fn events_marked(&self, _id: u64) {}
}

/// Event the transport puts into its own queue for [CdpTransport::mark_events].
pub(crate) const EVENTS_MARK: &str = "Goat.eventsMark";

/// Type alias naming the headless WebSocket implementation of [`CdpTransport`].
pub type WsCdpTransport = CdpConnection;

/// Largest frame accepted from the browser (a full-page screenshot or PDF in base64 fits).
pub(crate) const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// One event from the browser or one of its flattened sessions.
#[derive(Clone)]
pub(crate) struct CdpEvent {
    pub(crate) session_id: Option<String>,
    pub(crate) method: String,
    pub(crate) params: Value,
}

impl CdpEvent {
    /// Page-made text in a console or exception event is cut here, before the event waits anywhere.
    pub(crate) fn new(session_id: Option<String>, method: String, mut params: Value) -> Self {
        super::event_caps::cap_console_event(&method, &mut params);
        Self {
            session_id,
            method,
            params,
        }
    }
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
pub enum CdpError {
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
pub struct CdpConnection {
    next_id: AtomicU64,
    pending: Pending,
    out: mpsc::UnboundedSender<String>,
    /// Weak, so the event stream still ends with its reader.
    events: mpsc::WeakUnboundedSender<CdpEvent>,
    marks: Mutex<HashMap<u64, oneshot::Sender<()>>>,
    closed_tx: watch::Sender<bool>,
    closed: watch::Receiver<bool>,
    ws_guard: super::stability::WsInstanceGuard,
    ws_id: u64,
    tasks: Mutex<Vec<JoinHandle<()>>>,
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
        if let Ok(tasks) = self.tasks.lock() {
            for task in tasks.iter() {
                task.abort();
            }
        }
    }
}

struct Wiring {
    pending: Pending,
    events: mpsc::UnboundedSender<CdpEvent>,
    closed: watch::Sender<bool>,
    ws_guard: super::stability::WsInstanceGuard,
    ws_id: u64,
}

impl Wiring {
    fn is_current(&self) -> bool {
        self.ws_guard.is_current(self.ws_id)
    }

    /// Routes one inbound frame; false when the frame is not valid CDP (the connection ends).
    fn dispatch(&self, frame: &str) -> bool {
        if !self.is_current() {
            return false;
        }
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
        let session_id = map.get("sessionId").and_then(Value::as_str);
        let session_id = session_id.map(str::to_owned);
        let params = map.remove("params").unwrap_or_else(|| json!({}));
        let _ = self.events.send(CdpEvent::new(session_id, method, params));
        true
    }

    fn close(&self) {
        if !self.is_current() {
            return;
        }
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
    fn wire(
        ws_guard: super::stability::WsInstanceGuard,
    ) -> (Wiring, mpsc::UnboundedReceiver<String>, CdpEvents, Self) {
        let pending: Pending = Arc::default();
        let (out, out_rx) = mpsc::unbounded_channel();
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let (closed_tx, closed_rx) = watch::channel(false);
        let ws_id = ws_guard.activate_new();
        let weak_events = events_tx.downgrade();
        let wiring = Wiring {
            pending: pending.clone(),
            events: events_tx,
            closed: closed_tx.clone(),
            ws_guard: ws_guard.clone(),
            ws_id,
        };
        let connection = Self {
            next_id: AtomicU64::new(1),
            pending,
            out,
            events: weak_events,
            marks: Mutex::default(),
            closed_tx,
            closed: closed_rx,
            ws_guard,
            ws_id,
            tasks: Mutex::new(Vec::new()),
        };
        (wiring, out_rx, events_rx, connection)
    }

    /// Connects to a browser WebSocket endpoint; only `ws://` on a loopback address is accepted.
    #[cfg(test)]
    pub(crate) async fn connect_ws(
        url: &str,
        deadline: Instant,
    ) -> Result<(Self, CdpEvents), CdpError> {
        Self::connect_ws_guarded(url, deadline, super::stability::WsInstanceGuard::new()).await
    }

    /// Connects to a loopback browser WebSocket endpoint bound to a shared [`WsInstanceGuard`] so
    /// reconnecting or closing supersedes older sockets (`current_ws != event_ws`).
    pub(crate) async fn connect_ws_guarded(
        url: &str,
        deadline: Instant,
        ws_guard: super::stability::WsInstanceGuard,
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
            Ok(Ok((ws, _))) => Ok(Self::over_ws_guarded(ws, ws_guard)),
            Ok(Err(_)) => Err(CdpError::Connect),
            Err(_) => Err(CdpError::Timeout),
        }
    }

    /// Runs the connection over an open WebSocket using a shared [`WsInstanceGuard`].
    pub(crate) fn over_ws_guarded<S>(
        ws: tokio_tungstenite::WebSocketStream<S>,
        ws_guard: super::stability::WsInstanceGuard,
    ) -> (Self, CdpEvents)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let (wiring, mut out_rx, events, connection) = Self::wire(ws_guard);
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
        if let Ok(mut guard) = connection.tasks.lock() {
            *guard = vec![writer, reader];
        }
        (connection, events)
    }

    /// Runs the connection over the pipes of --remote-debugging-pipe, where a zero byte ends each message.
    #[cfg(unix)]
    pub(crate) fn over_pipe_guarded(
        from: impl AsyncRead + Unpin + Send + 'static,
        mut to: impl AsyncWrite + Unpin + Send + 'static,
        ws_guard: super::stability::WsInstanceGuard,
    ) -> (Self, CdpEvents) {
        use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
        let (wiring, mut out_rx, events, connection) = Self::wire(ws_guard);
        let writer = tokio::spawn(async move {
            while let Some(frame) = out_rx.recv().await {
                let mut bytes = frame.into_bytes();
                bytes.push(0);
                if to.write_all(&bytes).await.is_err() || to.flush().await.is_err() {
                    return;
                }
            }
        });
        let reader = tokio::spawn(async move {
            let mut from = tokio::io::BufReader::new(from);
            let mut frame = Vec::new();
            loop {
                frame.clear();
                let most = MAX_FRAME_BYTES as u64 + 1;
                let read = (&mut from).take(most).read_until(0, &mut frame).await;
                // Without its end a message is cut off or too long.
                if read.is_err() || frame.pop() != Some(0) {
                    break;
                }
                if !std::str::from_utf8(&frame).is_ok_and(|text| wiring.dispatch(text)) {
                    break;
                }
            }
            wiring.close();
        });
        if let Ok(mut guard) = connection.tasks.lock() {
            *guard = vec![writer, reader];
        }
        (connection, events)
    }

    /// Whether the browser side has gone away.
    pub(crate) fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    /// Resolves once the connection is closed.
    #[cfg(test)]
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
        self.call_fenced(session_id, method, params, deadline, None)
            .await
    }

    /// Sends one call with an optional per-tool-call cancellation fence.
    ///
    /// If `fence` is already cancelled (or trips while waiting), the command is dropped/forgotten
    /// cleanly with [`CdpError::Timeout`] while keeping the underlying WS socket alive.
    pub(crate) async fn call_fenced(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
        fence: Option<&super::stability::CallFence>,
    ) -> Result<Value, CdpError> {
        if fence.is_some_and(super::stability::CallFence::is_cancelled) {
            return Err(CdpError::Timeout);
        }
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
        struct PendingGuard<'a> {
            pending: &'a Pending,
            id: u64,
            armed: bool,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    self.pending
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&self.id);
                }
            }
        }
        let mut pending_guard = PendingGuard {
            pending: &self.pending,
            id,
            armed: true,
        };
        if let Some(f) = fence {
            f.track_id(id);
            if f.is_cancelled() {
                return Err(CdpError::Timeout);
            }
        }
        // Closed between the check above and the insert: the reader already drained pending.
        if self.is_closed() || self.out.send(frame.to_string()).is_err() {
            return Err(CdpError::Closed);
        }
        let waited = if let Some(f) = fence {
            let cancelled = f.notified();
            tokio::pin!(cancelled);
            cancelled.as_mut().enable();
            if f.is_cancelled() {
                self.forget_fenced(id, f);
                pending_guard.armed = false;
                return Err(CdpError::Timeout);
            }
            tokio::select! {
                res = tokio::time::timeout_at(deadline, rx) => res,
                () = &mut cancelled => {
                    self.forget_fenced(id, f);
                    pending_guard.armed = false;
                    return Err(CdpError::Timeout);
                }
            }
        } else {
            tokio::time::timeout_at(deadline, rx).await
        };
        pending_guard.armed = false;
        match waited {
            Ok(Ok(result)) => result.map(|value| redact_accessibility_answer(method, value)),
            Ok(Err(_)) => Err(CdpError::Closed),
            Err(_) => {
                // Per-call deadline timeout forgets ONLY this call id so sibling calls sharing
                // the same CallFence remain intact; `forget_fenced` runs only on fence cancel.
                if let Some(f) = fence
                    && f.is_cancelled()
                {
                    self.forget_fenced(id, f);
                } else {
                    self.forget(id);
                }
                Err(CdpError::Timeout)
            }
        }
    }

    fn forget_fenced(&self, id: u64, fence: &super::stability::CallFence) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.remove(&id);
        for tracked in fence.drain_tracked_ids() {
            pending.remove(&tracked);
        }
    }

    fn forget(&self, id: u64) {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }

    pub(crate) fn close_now(&self) {
        self.ws_guard.invalidate_if_current(self.ws_id);
        let _ = self.closed_tx.send(true);
        if let Ok(mut tasks) = self.tasks.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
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

#[async_trait]
impl CdpTransport for CdpConnection {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        CdpConnection::call(self, target.session_id.as_deref(), method, params, deadline).await
    }

    fn is_closed(&self) -> bool {
        CdpConnection::is_closed(self)
    }

    async fn close(&self) {
        self.close_now();
    }

    fn mark_events(&self) -> Option<oneshot::Receiver<()>> {
        let events = self.events.upgrade()?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (reached, wait) = oneshot::channel();
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        // A reader that stopped waiting leaves its mark behind.
        marks.retain(|_, reached| !reached.is_closed());
        marks.insert(id, reached);
        drop(marks);
        let mark = CdpEvent {
            session_id: None,
            method: EVENTS_MARK.to_owned(),
            params: json!({"id": id}),
        };
        events.send(mark).ok()?;
        Some(wait)
    }

    fn events_marked(&self, id: u64) {
        let mark = self
            .marks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
        if let Some(reached) = mark {
            let _ = reached.send(());
        }
    }
}

#[cfg(test)]
#[path = "transport_tests.rs"]
mod tests;

/// Part 4-2 2.7: every `Accessibility.*` answer leaves the transport with password bullets and
/// protected values masked, whichever caller asked (observe, OOPIF stitching, waits).
pub(super) fn redact_accessibility_answer(method: &str, mut value: Value) -> Value {
    if method.starts_with("Accessibility.") {
        super::redact::redact_ax_tree_passwords(&mut value);
    }
    value
}
