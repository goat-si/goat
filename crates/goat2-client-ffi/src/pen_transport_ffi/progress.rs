//! What arrives on one Pen socket, and whether the host compresses it.
//!
//! Bytes are counted below the WebSocket, so a single large frame on a slow connection shows as progress while it is still
//! arriving. A caller that waits for an answer can then tell a slow connection from a dead one.

use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use goat2_mobile_transport::liveness::{LinkSnapshot, LinkStats, LinkWork};
use goat2_mobile_transport::pen::client::{MAX_WS_FRAME_BYTES, PenClientError, ZstdGrantMode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{WebSocketStream, client_async_with_config};

use super::PenTransportManager;
use super::lifecycle::wait_watch_true;
use super::link_health::HostPings;
use super::manager::{SocketSlot, guard_ffi};

/// What arrived on an open socket so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PenInboundProgress {
    /// The `generation` the socket was opened with. Another one means another socket took the id, and its counts start at
    /// zero.
    pub generation: u64,
    /// Bytes read from the connection, as compressed by the host and including those of a frame that is not complete yet.
    pub bytes: u64,
    /// Complete text and binary frames.
    pub frames: u64,
    /// Milliseconds since the last byte, or since the socket was requested when none came.
    pub idle_ms: u64,
}

/// Whether the host sends compressed frames (`client_ws.zstd/1`). Offering it is not enough: a host can refuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenCompression {
    NotOffered,
    /// Offered, and the host has not answered.
    Offered,
    Declined,
    Granted,
    /// Granted with the dictionary both sides ship, which is what a current host does.
    GrantedWithDictionary,
}

#[derive(Debug)]
pub(super) struct InboundProgress {
    started: Instant,
    bytes: AtomicU64,
    frames: AtomicU64,
    /// Milliseconds after `started`.
    last_byte_ms: AtomicU64,
    /// The relay or direct link below the socket.
    link: OnceLock<Arc<LinkStats>>,
    host: Mutex<HostPings>,
}

impl Default for InboundProgress {
    fn default() -> Self {
        InboundProgress {
            started: Instant::now(),
            bytes: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            last_byte_ms: AtomicU64::new(0),
            link: OnceLock::new(),
            host: Mutex::default(),
        }
    }
}

impl InboundProgress {
    /// The dial is over: the socket runs on this link.
    pub(super) fn opened(&self, link: Option<Arc<LinkStats>>) {
        if let Some(link) = link {
            let _ = self.link.set(link);
        }
        self.host().opened(self.now_ms());
    }

    pub(super) fn work(&self) -> Option<&LinkWork> {
        self.link.get().map(|l| l.work())
    }

    pub(super) fn link(&self) -> Option<LinkSnapshot> {
        self.link.get().map(|l| l.snapshot())
    }

    pub(super) fn host(&self) -> MutexGuard<'_, HostPings> {
        self.host.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn received(&self, bytes: usize) {
        if bytes > 0 {
            self.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
            self.last_byte_ms.store(self.now_ms(), Ordering::Relaxed);
        }
    }

    pub(super) fn frame_completed(&self) {
        self.frames.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn snapshot(&self, generation: u64) -> PenInboundProgress {
        PenInboundProgress {
            generation,
            bytes: self.bytes.load(Ordering::Relaxed),
            frames: self.frames.load(Ordering::Relaxed),
            idle_ms: self
                .now_ms()
                .saturating_sub(self.last_byte_ms.load(Ordering::Relaxed)),
        }
    }
}

/// A stream that counts what is read from it.
pub(super) struct CountingIo<S> {
    io: S,
    progress: Arc<InboundProgress>,
}

impl<S> CountingIo<S> {
    pub(super) fn new(io: S, progress: Arc<InboundProgress>) -> Self {
        CountingIo { io, progress }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for CountingIo<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let read = Pin::new(&mut self.io).poll_read(cx, buf);
        self.progress
            .received(buf.filled().len().saturating_sub(before));
        read
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for CountingIo<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// `upgrade_inner_websocket_with_cancel` (goat2-mobile-transport) over a counted stream. That function takes only the bare
/// Pen stream, so the request, the frame limits and the errors are repeated here and have to stay the same.
pub(super) async fn upgrade_counted<S>(
    io: S,
    slot: &SocketSlot,
    node_id: &str,
    ws_path: &str,
    timeout: Duration,
) -> Result<WebSocketStream<CountingIo<S>>, PenClientError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    if !ws_path.starts_with('/') || ws_path.starts_with("//") {
        return Err(PenClientError::Transport("invalid websocket path".into()));
    }
    let request = format!("ws://{node_id}{ws_path}")
        .into_client_request()
        .map_err(|e| PenClientError::Transport(format!("inner ws request: {e}")))?;
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_WS_FRAME_BYTES);
    config.max_frame_size = Some(MAX_WS_FRAME_BYTES);
    let io = CountingIo::new(io, Arc::clone(&slot.inbound));
    let mut cancel = slot.cancel_rx.clone();
    tokio::select! {
        biased;
        () = wait_watch_true(&mut cancel) => Err(PenClientError::Canceled),
        () = tokio::time::sleep(timeout) => Err(PenClientError::Timeout),
        upgraded = client_async_with_config(request, io, Some(config)) => match upgraded {
            Ok((ws, _response)) => Ok(ws),
            Err(e) => Err(PenClientError::Transport(format!("inner ws upgrade: {e}"))),
        },
    }
}

#[uniffi::export]
impl PenTransportManager {
    /// Whether the host agreed to compress what it sends on an open socket. `nil` when no socket with this id is open.
    pub fn compression(&self, socket_id: String) -> Option<PenCompression> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            let negotiation = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
            let offer = slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            Ok(match negotiation.zstd_mode() {
                ZstdGrantMode::Dict => PenCompression::GrantedWithDictionary,
                ZstdGrantMode::Raw => PenCompression::Granted,
                ZstdGrantMode::Off if !offer.has_offered_zstd() => PenCompression::NotOffered,
                ZstdGrantMode::Off if offer.is_settled() => PenCompression::Declined,
                ZstdGrantMode::Off => PenCompression::Offered,
            })
        })
        .ok()
    }
}

/// Not called by an app today, so not exported.
impl PenTransportManager {
    /// What arrived on an open socket. `nil` when no socket with this id is open.
    pub fn inbound_progress(&self, socket_id: String) -> Option<PenInboundProgress> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            Ok(slot.inbound.snapshot(slot.generation))
        })
        .ok()
    }
}
