//! The inner WebSocket over a Pen stream: the bounded outbound frame queue (512 frames and 8 MiB),
//! the HTTP/1.1 upgrade and bounded message writes.

use crate::pen::wire::close_code;
use futures_util::SinkExt;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use super::{
    INITIAL_OUTBOUND_QUEUE_CAPACITY, MAX_OUTBOUND_QUEUE_BYTES, MAX_OUTBOUND_QUEUE_FRAMES,
    MAX_WS_FRAME_BYTES, PenClientError, PenIo, bounded_dial,
};

// ---- Bounded aggregate byte FIFO outbound queue (512 frames AND 8 MiB aggregate) ----

#[derive(Debug)]
pub enum OutboundWsFrame {
    Text(String),
    Binary(Vec<u8>),
    Close { code: u16, reason: String },
}

impl OutboundWsFrame {
    fn byte_len(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Binary(b) => b.len(),
            Self::Close { reason, .. } => reason.len(),
        }
    }
}

/// Strictly bounded FIFO queue enforcing BOTH `MAX_OUTBOUND_QUEUE_FRAMES` (512) AND
/// `MAX_OUTBOUND_QUEUE_BYTES` (8 MiB aggregate) with zero unbounded memory growth.
pub struct BoundedOutboundQueue {
    inner: std::sync::Mutex<OutboundQueueInner>,
    notify: Notify,
}

pub(super) struct OutboundQueueInner {
    frames: VecDeque<OutboundWsFrame>,
    queued_bytes: usize,
    pending_close: Option<(u16, String)>,
    closed: bool,
}

impl BoundedOutboundQueue {
    pub fn new() -> Self {
        Self {
            inner: std::sync::Mutex::new(OutboundQueueInner {
                frames: VecDeque::with_capacity(INITIAL_OUTBOUND_QUEUE_CAPACITY),
                queued_bytes: 0,
                pending_close: None,
                closed: false,
            }),
            notify: Notify::new(),
        }
    }

    pub fn try_push(&self, frame: OutboundWsFrame) -> Result<(), PenClientError> {
        let len = frame.byte_len();
        if len > MAX_WS_FRAME_BYTES {
            return Err(PenClientError::MessageTooLarge);
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.closed {
            return Err(PenClientError::Closed {
                code: close_code::NORMAL,
                reason: "socket closed".into(),
            });
        }
        if let OutboundWsFrame::Close { code, reason } = frame {
            // Keep Close in a dedicated terminal slot so data frames strictly obey 512 frames / 8 MiB
            // while close always delivers cleanly.
            let bounded_reason = if reason.len() > 123 {
                reason[..reason.floor_char_boundary(123)].to_owned()
            } else {
                reason
            };
            if code != close_code::NORMAL {
                guard.frames.clear();
                guard.queued_bytes = 0;
            }
            guard.pending_close = Some((code, bounded_reason));
            guard.closed = true;
            drop(guard);
            self.notify.notify_one();
            return Ok(());
        }
        if guard.frames.len() >= MAX_OUTBOUND_QUEUE_FRAMES
            || guard.queued_bytes.saturating_add(len) > MAX_OUTBOUND_QUEUE_BYTES
        {
            return Err(PenClientError::Backpressure);
        }
        guard.queued_bytes = guard.queued_bytes.saturating_add(len);
        guard.frames.push_back(frame);
        drop(guard);
        self.notify.notify_one();
        Ok(())
    }

    pub async fn pop(&self) -> Option<OutboundWsFrame> {
        loop {
            // Register and enable BEFORE acquiring the lock so `close_now()` (`notify_waiters()`)
            // can never race between releasing the mutex and awaiting the notification.
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(frame) = guard.frames.pop_front() {
                    guard.queued_bytes = guard.queued_bytes.saturating_sub(frame.byte_len());
                    return Some(frame);
                }
                if let Some((code, reason)) = guard.pending_close.take() {
                    return Some(OutboundWsFrame::Close { code, reason });
                }
                if guard.closed {
                    return None;
                }
            }
            notified.await;
        }
    }

    pub fn queued_bytes(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .queued_bytes
    }

    pub fn queued_frames(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .frames
            .len()
    }

    pub fn close_now(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.closed = true;
        drop(guard);
        self.notify.notify_waiters();
    }
}

/// Open an inner HTTP/1.1 WebSocket over a Pen `DuplexStream` (`ws://<nodeId><path>`).
pub async fn upgrade_inner_websocket(
    io: PenIo,
    node_id: &str,
    ws_path: &str,
) -> Result<WebSocketStream<PenIo>, PenClientError> {
    if !ws_path.starts_with('/') || ws_path.starts_with("//") {
        return Err(PenClientError::Transport("invalid websocket path".into()));
    }
    let url = format!("ws://{node_id}{ws_path}");
    let req = url
        .into_client_request()
        .map_err(|e| PenClientError::Transport(format!("inner ws request: {e}")))?;
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(MAX_WS_FRAME_BYTES);
    cfg.max_frame_size = Some(MAX_WS_FRAME_BYTES);
    let (ws, _resp) = client_async_with_config(req, io, Some(cfg))
        .await
        .map_err(|e| PenClientError::Transport(format!("inner ws upgrade: {e}")))?;
    Ok(ws)
}

/// Bounded and cancellable inner HTTP/1.1 WebSocket upgrade (as the deleted Go bridge's `socket.go` did).
pub async fn upgrade_inner_websocket_with_cancel(
    io: PenIo,
    node_id: &str,
    ws_path: &str,
    timeout: Duration,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<WebSocketStream<PenIo>, PenClientError> {
    bounded_dial(
        tokio::time::Instant::now() + timeout,
        cancel,
        canceled_flag,
        upgrade_inner_websocket(io, node_id, ws_path),
    )
    .await
}

/// Write one WebSocket message with `DEFAULT_WRITE_TIMEOUT` deadline (15s).
pub async fn send_inner_ws_message<S>(
    sink: &mut S,
    msg: WsMessage,
    write_timeout: Duration,
) -> Result<(), PenClientError>
where
    S: futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    let started = Instant::now();
    match tokio::time::timeout(write_timeout, sink.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(PenClientError::Transport(format!("ws write error: {e}"))),
        Err(_) => Err(PenClientError::Transport(format!(
            "ws write timed out after {}ms",
            started.elapsed().as_millis()
        ))),
    }
}
