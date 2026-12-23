//! Async mobile Pen 2 WebSocket client (`PenClientSocket`):
//!
//! Layers (matching the Go phone client and its `socket.go` bridge, deleted in mobile Pen L3-B):
//! 1. Outer WebSocket transport to relay (`wss://.../v1/client/<nodeId>?channel=control`, using
//!    Apple system trust or rustls with WebPKI roots) or direct listener
//!    (`ws://<validated_ip:port>/v1/client/<nodeId>`, no proxies/redirects/credentials), with
//!    30s `ping`/`pong` keepalive, 60s inbound silence watchdog, 64 KiB cumulative `a:<bytes>`
//!    acknowledgements, and 1 MiB -> 16 MiB receive-queue caps (`4408` overflow).
//! 2. `PathRace` across direct candidates and relays (`100ms`/`150ms`/`250ms` head starts,
//!    `RelayWinnerCache`, closing losers `1000` before `Confirm()`, retrying relay-only on direct
//!    confirm failure).
//! 3. Noise IK handshake (`kind=0x01`, `PQMode::Prefer` ML-KEM-768 + `rekey:65536`, `refusal:1`)
//!    with authenticated explained-refusal detection (`unlisted` / `unregistered`).
//! 4. Inner Pen encrypted stream (`DATA`/`FIN`/`CREDIT` with 512 KiB window and 64 KiB credits)
//!    bridged to an `AsyncRead + AsyncWrite` `DuplexStream`.
//! 5. Inner HTTP/1.1 WebSocket upgrade (`GET <path> HTTP/1.1`, `Host: <nodeId>`) over the encrypted
//!    Pen stream, natively supporting BOTH UTF-8 text and binary frames (SchemaBinary `GSB1` + S2
//!    ACKs, Speech PCM16, and a Stage 1-aligned `InboundBinaryProcessor` hook for `client_ws.zstd/1`
//!    `Z1` frames — fail-closed `1003` on unnegotiated binary).

use crate::capability::{
    CODEC_SCHEMA_BINARY_V1, Capabilities, FLOW_CREDIT_WINDOW_V1, accept_grant,
};
use crate::flow::AckTracker as S2AckTracker;
use crate::frame::{
    DecodeLimits, Frame as SbFrame, FrameKind as SbFrameKind, MAX_DECODED_BYTES, StreamId,
    decode as decode_sb, encode as encode_sb,
};
use crate::pen::identity::PenIdentity;
use crate::pen::magicnames::{MAX_NODE_NAMES, magic_names};
use crate::pen::noise::{
    InitiatorHandshake, NoiseError, NoiseSession, PqMode, SessionPayload, pair_code, pair_sas,
};
use crate::pen::pathrace::{
    CandidateKind, DirectAddrCache, RaceCandidate, RelayWinnerCache, direct_head_start,
    direct_ws_url, fallback_head_start, is_node_refusal_code, path_generation, plan_candidates,
    primary_head_start, validate_direct_socket_addr, validate_magicdns_answer,
};
use crate::pen::session::{PenSession, SessionSpec};
use crate::pen::stream::{MAX_STREAM_DATA, PenStreamState, StreamRecord};
use crate::pen::wire::{
    ChannelTag, DIAL_RACE_TIMEOUT, HANDSHAKE_TIMEOUT, INBOUND_SILENCE_WATCHDOG, MAX_RELAY_MESSAGE,
    PING_INTERVAL, POST_CONFIRM_RECV_QUEUE_BYTES, PRE_CONFIRM_RECV_QUEUE_BYTES, RelayAckTracker,
    allowed_relays, close_code, effective_relay_close_code, fallback_relays_for, websocket_url,
};
use crate::svc::Cancel;
use crate::svc::tunnel_v2::{
    RelayConn, RelayQueueLimit, RelayRecv, TunnelError, Tunnels, WriteGate,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{Mutex, Notify, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode as WsCloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame as WsCloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, client_async_with_config};

pub const MAX_WS_FRAME_BYTES: usize = MAX_DECODED_BYTES; // 8 MiB
/// Strictly bounded outbound frame ceiling per Pen socket. Sized for mobile 20+ machine hub bursts
/// (`subscribe_*` + `mark_read` + S2 ACKs + pings) while remaining bounded alongside
/// [`MAX_OUTBOUND_QUEUE_BYTES`].
pub const MAX_OUTBOUND_QUEUE_FRAMES: usize = 512;
const INITIAL_OUTBOUND_QUEUE_CAPACITY: usize = 64;
pub const MAX_OUTBOUND_QUEUE_BYTES: usize = 8 * 1024 * 1024;
/// Bound for one outer WebSocket write (`dial_outer_ws`), matching `TunnelConfig::default().write_timeout`.
/// Strictly shorter than [`DEFAULT_WRITE_TIMEOUT`] so a wedged outer socket trips `4408` before the
/// inner outbound queue wedges behind it.
pub const OUTER_WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
pub const CLOSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(250);

pub const CLIENT_WS_ZSTD_CAP: &str = "client_ws.zstd/1";
pub const CLIENT_WS_ZSTD_DICT_PREFIX: &str = "dict:";
pub const CLIENT_WS_ZSTD_DICT_CAP: &str = "dict:09b78446ef28d6cc";
pub const Z1_MAGIC: [u8; 2] = *b"Z1";

/// Negotiated `client_ws.zstd/1` mode per socket (aligned with Stage 1 `zstd_bridge::ClientWsZstdMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ZstdGrantMode {
    #[default]
    Off,
    Raw,
    Dict,
}

/// Outcome returned by an [`InboundBinaryProcessor`] (aligned with Stage 1's locked
/// `goat2_client_ffi::zstd_bridge::decode_z1(&[u8], mode) -> Result<String, BridgeError>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundBinaryOutcome {
    DecodedText(String),
    PassThroughBinary(Vec<u8>),
    Reject { close_code: u16, reason: String },
}

/// Pluggable binary/Z1 processor hook. Once Stage 1 merges `zstd_bridge.rs`, a 5-line adapter
/// implements this trait over `decode_z1(&[u8], mode)` with zero changes to `PenClientSocket`.
pub trait InboundBinaryProcessor: Send + Sync {
    /// Whether this processor can decode `client_ws.zstd/1` (`Z1`) frames.
    fn supports_zstd(&self) -> bool {
        false
    }

    fn process(&self, socket_id: &str, mode: ZstdGrantMode, payload: &[u8])
    -> InboundBinaryOutcome;
}

/// Default processor when no Z1 decoder is installed: refuses Z1 (never advertised) and passes
/// through speech/explicitly-allowed raw binary frames.
#[derive(Debug, Default)]
pub struct PassThroughBinaryProcessor;

impl InboundBinaryProcessor for PassThroughBinaryProcessor {
    fn supports_zstd(&self) -> bool {
        false
    }

    fn process(
        &self,
        _socket_id: &str,
        _mode: ZstdGrantMode,
        payload: &[u8],
    ) -> InboundBinaryOutcome {
        InboundBinaryOutcome::PassThroughBinary(payload.to_vec())
    }
}

/// Winning path kind of a Pen connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinningPathKind {
    Direct,
    Relay,
}

/// Dial configuration for opening one mobile Pen WebSocket session.
#[derive(Clone)]
pub struct PenDialOptions {
    pub channel: ChannelTag,
    pub node_id: String,
    pub remote_noise_pub: [u8; 32],
    pub relays: Vec<String>,
    pub direct: Vec<String>,
    pub service: String,
    pub ws_path: String,
    pub pq_mode: PqMode,
    pub offer_rekey: bool,
    pub ask_refusal: bool,
    pub timeout: Duration,
    /// Only enabled by loopback/interop tests (`127.0.0.1` / `::1`). Production keeps this `false`.
    pub allow_loopback_direct: bool,
    /// When true (production default), filters `relays` against `channel`'s compiled allowlist
    /// (`pen/internal/relays/{release,dev}.txt`) and appends compiled fallback relays.
    pub enforce_relay_allowlist: bool,
    /// Optional explicit fallback relays (tests); when `enforce_relay_allowlist` is true, compiled
    /// channel fallback relays are computed automatically via `fallback_relays_for`.
    pub fallback_relays: Vec<String>,
}

#[derive(Debug, Clone, Error)]
pub enum PenClientError {
    #[error("pen client: canceled")]
    Canceled,
    #[error("pen client: timeout (4408)")]
    Timeout,
    #[error("pen client: refused ({code}): {reason}")]
    Refused {
        code: u16,
        reason: String,
        authenticated_reason: Option<String>,
    },
    #[error("pen client: relay auth refused (4403): {0}")]
    RelayAuth(String),
    #[error("pen client: over cap (4430)")]
    OverCap,
    #[error("pen client: node offline (4404)")]
    Offline,
    #[error("pen client: no direct path answered")]
    DirectFailed,
    #[error("pen client: backpressure: outbound queue full")]
    Backpressure,
    #[error("pen client: message exceeds 8 MiB")]
    MessageTooLarge,
    #[error("pen client: socket closed (code {code}): {reason}")]
    Closed { code: u16, reason: String },
    #[error("pen client: {0}")]
    Transport(String),
}

impl PenClientError {
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Timeout => Some(close_code::TIMEOUT),
            Self::Refused { code, .. } => Some(*code),
            Self::RelayAuth(_) => Some(close_code::RELAY_AUTH),
            Self::OverCap => Some(close_code::OVER_CAP),
            Self::Offline => Some(close_code::OFFLINE),
            Self::Closed { code, .. } => Some(*code),
            _ => None,
        }
    }
}

/// Go's words for a 4429 (the deleted Go phone client's `explain`): the app reads "(4429)" as busy (`penPaths.ts`).
pub const BUSY_MESSAGE: &str = "the node is busy (4429): a relay or node cap, such as this phone's session slots, is full; try again";

/// The error of a relay session that ended with the (effective) close code `code`. A relay's close reason text is
/// never kept: an untrusted relay must not spoof an authenticated refusal (Go `pen/internal/relay/socket.go:164-174`).
fn relay_close_error(code: u16) -> PenClientError {
    match code {
        close_code::RELAY_AUTH => PenClientError::RelayAuth("relay auth refused".into()),
        close_code::OVER_CAP => PenClientError::OverCap,
        close_code::OFFLINE => PenClientError::Offline,
        close_code::NOT_ADMITTED | close_code::CRYPTO => PenClientError::Refused {
            code,
            reason: format!("closed {code}"),
            authenticated_reason: None,
        },
        close_code::CAPS => PenClientError::Closed {
            code,
            reason: BUSY_MESSAGE.into(),
        },
        other => PenClientError::Closed {
            code: other,
            reason: format!("closed {other}"),
        },
    }
}

/// A relay session's error from `svc::tunnel_v2` as the race reads one from its own socket.
fn relay_conn_error(e: &TunnelError) -> PenClientError {
    match e {
        TunnelError::Closed(code) => relay_close_error(*code),
        TunnelError::Canceled => PenClientError::Canceled,
        TunnelError::MessageTooLarge => PenClientError::Closed {
            code: close_code::MESSAGE_TOO_BIG,
            reason: "relay message too large".into(),
        },
        TunnelError::Unsupported => PenClientError::Transport("relay offers no tunnel".into()),
        TunnelError::Transport(t) => PenClientError::Transport(t.clone()),
    }
}

// Use the platform trust store and hostname validation on Apple. This keeps
// ring assembly out of the dead-strippable static library linked by the app.
#[cfg(target_vendor = "apple")]
fn apple_tls_builder() -> native_tls::TlsConnectorBuilder {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    builder
}

#[cfg(target_vendor = "apple")]
fn relay_connector() -> Result<Connector, PenClientError> {
    apple_tls_builder()
        .build()
        .map(Connector::NativeTls)
        .map_err(|e| PenClientError::Transport(format!("Apple TLS: {e}")))
}

#[cfg(not(target_vendor = "apple"))]
fn relay_connector() -> Result<Connector, PenClientError> {
    let build = || {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        rustls_config(roots)
    };
    #[cfg(target_os = "android")]
    let config = {
        static TLS: std::sync::OnceLock<Result<Arc<rustls::ClientConfig>, PenClientError>> =
            std::sync::OnceLock::new();
        TLS.get_or_init(build).clone()?
    };
    #[cfg(not(target_os = "android"))]
    let config = build()?;
    Ok(Connector::Rustls(config))
}

#[cfg(not(target_vendor = "apple"))]
fn rustls_config(
    roots: rustls::RootCertStore,
) -> Result<Arc<rustls::ClientConfig>, PenClientError> {
    #[allow(deprecated)]
    // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| PenClientError::Transport(format!("rustls versions: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

// ---- Outer relay/direct WebSocket link ----

// relayserver.go room.onText resets the 90s idle deadline only for text
// "ping". Even a busy binary stream must ping. Align all links on one
// monotonic grid and skip missed ticks after a suspended phone wakes.
fn outer_ping_interval(anchor: tokio::time::Instant) -> tokio::time::Interval {
    let elapsed = tokio::time::Instant::now().saturating_duration_since(anchor);
    let periods = elapsed.as_secs() / PING_INTERVAL.as_secs() + 1;
    let next = anchor + Duration::from_secs(periods * PING_INTERVAL.as_secs());
    let mut tick = tokio::time::interval_at(next, PING_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick
}

pub struct OuterLink {
    // A link is the sole owner of both halves, including during handshake and race cancellation.
    _workers: JoinSet<()>,
    rx: LinkRx,
    tx: mpsc::Sender<OuterWrite>,
    queue_cap: Arc<AtomicUsize>,
    queued_bytes: Arc<AtomicUsize>,
    /// Close code recorded by the outer writer when a write stalls/fails (`0` while healthy).
    writer_close_code: Arc<AtomicU16>,
    /// A relay session's own receive queue (tunnel_v2): its limit is the link's one budget.
    relay_limit: Option<RelayQueueLimit>,
    /// While the dial that owns this link runs: whether it still wants its handshake records written (its cancel flag
    /// and deadline, read by the socket writer right before a flushed write).
    dial_gate: Option<WriteGate>,
    is_direct: bool,
}

enum LinkRx {
    /// Messages a socket of this module's reader queued (bounded by `queue_cap`).
    Ws(mpsc::Receiver<Result<Vec<u8>, PenClientError>>),
    /// The receiving side of a relay session from `svc::tunnel_v2` (bounded by its own queue).
    Relay(RelayRecv),
}

type FlushAck = oneshot::Sender<Result<(), PenClientError>>;

/// The socket writer's gate for a relay leg's flushed record: true while the dial still waits for its answer.
fn ack_gate(ack: &Arc<std::sync::Mutex<Option<FlushAck>>>) -> WriteGate {
    let waiting = Arc::clone(ack);
    Arc::new(move || {
        waiting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|a| !a.is_closed())
    })
}

enum OuterWrite {
    Binary {
        data: Vec<u8>,
        ack: Option<oneshot::Sender<Result<(), PenClientError>>>,
        /// For a flushed record: the dial's gate, asked right before the write (false drops the record).
        gate: Option<WriteGate>,
    },
    Close(u16),
}

impl OuterLink {
    pub fn is_direct(&self) -> bool {
        self.is_direct
    }

    fn raise_queue_cap(&self) {
        self.queue_cap
            .store(POST_CONFIRM_RECV_QUEUE_BYTES, Ordering::Release);
        if let Some(limit) = &self.relay_limit {
            limit.set(POST_CONFIRM_RECV_QUEUE_BYTES);
        }
    }

    /// A relay session from `svc::tunnel_v2` (a tunnel session or a v1 socket of its own) as the race's link. Reads come
    /// straight from the session's queue (1 MiB until [Self::raise_queue_cap], then 16 MiB; an overflow ends that session
    /// 4408); one writer task owns the session for sends and the close, so reading and writing never wait on each other.
    /// A flushed send returns once the session message was written to the relay socket. Dropping the link closes the
    /// session (1000).
    pub(crate) fn from_relay_conn(conn: RelayConn) -> OuterLink {
        let (conn, recv) = conn.split();
        let relay_limit = recv.queue_limit();
        let (tx, mut out_rx) = mpsc::channel::<OuterWrite>(128);
        let writer_close_code = Arc::new(AtomicU16::new(0));
        let writer_close_code_w = Arc::clone(&writer_close_code);
        let mut workers = JoinSet::new();
        workers.spawn(async move {
            while let Some(cmd) = out_rx.recv().await {
                match cmd {
                    OuterWrite::Binary { data, ack, gate } => {
                        if ack.as_ref().is_some_and(|a| a.is_closed())
                            || gate.as_ref().is_some_and(|g| !g())
                        {
                            continue;
                        }
                        let (sent, ack) = match ack {
                            Some(ack) => {
                                // The socket writer asks right before the write whether the dial still waits for
                                // it: a dial dropped (cancelled, timed out, its owner retired) while this record
                                // queued behind other sessions' writes sends nothing.
                                let ack = Arc::new(std::sync::Mutex::new(Some(ack)));
                                let waiting = ack_gate(&ack);
                                let both: WriteGate = match gate {
                                    Some(dial) => Arc::new(move || waiting() && dial()),
                                    None => waiting,
                                };
                                let sent = conn.send_flushed(data, Some(both)).await;
                                let ack = ack.lock().unwrap_or_else(|e| e.into_inner()).take();
                                (sent, ack)
                            }
                            None => (conn.send(data).await, None),
                        };
                        let sent = sent.map_err(|e| relay_conn_error(&e));
                        if let Err(ref err) = sent {
                            let code = err.close_code().unwrap_or(close_code::ABNORMAL);
                            let _ = writer_close_code_w.compare_exchange(
                                0,
                                code,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            );
                        }
                        let failed = sent.is_err();
                        if let Some(ack) = ack {
                            let _ = ack.send(sent);
                        }
                        if failed {
                            // Dropping the session closes it; its reader sees the end.
                            return;
                        }
                    }
                    OuterWrite::Close(code) => {
                        // The link's close is bounded by its caller; the writer stays until the close is written.
                        conn.close_flushed(code, CLOSE_HANDSHAKE_TIMEOUT).await;
                        return;
                    }
                }
            }
        });
        OuterLink {
            _workers: workers,
            rx: LinkRx::Relay(recv),
            tx,
            queue_cap: Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES)),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            writer_close_code,
            relay_limit: Some(relay_limit),
            dial_gate: None,
            is_direct: false,
        }
    }

    fn closed_send_error(&self, reason: &str) -> PenClientError {
        match self.writer_close_code.load(Ordering::Acquire) {
            close_code::TIMEOUT => PenClientError::Timeout,
            code if code != 0 => PenClientError::Closed {
                code,
                reason: reason.into(),
            },
            _ => PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: reason.into(),
            },
        }
    }

    async fn send_binary(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        self.tx
            .send(OuterWrite::Binary {
                data,
                ack: None,
                gate: None,
            })
            .await
            .map_err(|_| self.closed_send_error("outer link closed"))
    }

    /// Sends one binary record and awaits the actual outer WebSocket write/flush completion
    /// (`pen/internal/relay/socket.go:576-586`), so PathRace confirmation only succeeds after the
    /// network write completes.
    pub(crate) async fn send_binary_flushed(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(OuterWrite::Binary {
                data,
                ack: Some(ack_tx),
                gate: self.dial_gate.clone(),
            })
            .await
            .map_err(|_| self.closed_send_error("outer link closed"))?;
        ack_rx
            .await
            .map_err(|_| self.closed_send_error("outer link writer ended"))?
    }

    pub(crate) async fn recv_binary(&mut self) -> Result<Vec<u8>, PenClientError> {
        let rx = match &mut self.rx {
            LinkRx::Ws(rx) => rx,
            LinkRx::Relay(recv) => return recv.recv().await.map_err(|e| relay_conn_error(&e)),
        };
        match rx.recv().await {
            Some(Ok(bytes)) => {
                self.queued_bytes.fetch_sub(bytes.len(), Ordering::AcqRel);
                Ok(bytes)
            }
            Some(Err(err)) => Err(err),
            None => Err(PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link ended".into(),
            }),
        }
    }

    pub(crate) async fn close(&self, code: u16) {
        let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
            let _ = self.tx.send(OuterWrite::Close(code)).await;
            self.tx.closed().await;
        })
        .await;
    }
}

#[derive(Default)]
struct OuterCtrlState {
    pong_text: bool,
    ack_text: Option<String>,
    ws_pong: Option<tokio_tungstenite::tungstenite::Bytes>,
}

struct OuterCtrl {
    state: std::sync::Mutex<OuterCtrlState>,
    notify: Notify,
}

async fn send_outer_ws_frame<S>(
    sink: &mut S,
    msg: WsMessage,
    write_timeout: Duration,
) -> Result<(), PenClientError>
where
    S: futures_util::Sink<WsMessage, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    match tokio::time::timeout(write_timeout, sink.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(PenClientError::Transport(format!(
            "outer ws write failed: {e}"
        ))),
        Err(_) => Err(PenClientError::Timeout),
    }
}

async fn wait_outer_writer_err(rx: &mut watch::Receiver<Option<PenClientError>>) -> PenClientError {
    loop {
        if let Some(err) = rx.borrow_and_update().clone() {
            return err;
        }
        if rx.changed().await.is_err() {
            return PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link writer ended".into(),
            };
        }
    }
}

async fn dial_outer_ws(
    url: &str,
    is_direct: bool,
    connector: Connector,
) -> Result<OuterLink, PenClientError> {
    dial_outer_ws_with_write_timeout(url, is_direct, connector, OUTER_WRITE_TIMEOUT).await
}

async fn dial_outer_ws_with_write_timeout(
    url: &str,
    is_direct: bool,
    connector: Connector,
    write_timeout: Duration,
) -> Result<OuterLink, PenClientError> {
    let req = url
        .into_client_request()
        .map_err(|e| PenClientError::Transport(format!("invalid ws url: {e}")))?;

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_RELAY_MESSAGE);
    ws_cfg.max_frame_size = Some(MAX_RELAY_MESSAGE);

    let ws: WebSocketStream<MaybeTlsStream<TcpStream>> = if url.starts_with("wss://") {
        let (stream, _resp) = tokio_tungstenite::connect_async_tls_with_config(
            req,
            Some(ws_cfg),
            false,
            Some(connector),
        )
        .await
        .map_err(|e| PenClientError::Transport(format!("wss connect failed: {e}")))?;
        stream
    } else {
        // Direct or plain loopback ws:// — direct TCP connect, no redirects, no proxy env vars, no credentials.
        let parsed = url::Url::parse(url)
            .map_err(|e| PenClientError::Transport(format!("url parse: {e}")))?;
        let port = parsed.port().unwrap_or(80);
        // A direct candidate is already validated. Never send it through name resolution.
        let tcp = match parsed.host() {
            Some(url::Host::Ipv4(ip)) => TcpStream::connect(SocketAddr::new(ip.into(), port)).await,
            Some(url::Host::Ipv6(ip)) => TcpStream::connect(SocketAddr::new(ip.into(), port)).await,
            Some(url::Host::Domain(host)) if !is_direct => TcpStream::connect((host, port)).await,
            _ => return Err(PenClientError::Transport("missing literal address".into())),
        }
        .map_err(|e| PenClientError::Transport(format!("tcp connect failed: {e}")))?;
        let _ = tcp.set_nodelay(true);
        let (stream, _resp) =
            client_async_with_config(req, MaybeTlsStream::Plain(tcp), Some(ws_cfg))
                .await
                .map_err(|e| PenClientError::Transport(format!("ws handshake failed: {e}")))?;
        stream
    };

    let (mut sink, mut stream) = ws.split();
    let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(256);
    let (out_tx, mut out_rx) = mpsc::channel::<OuterWrite>(128);
    let ctrl = Arc::new(OuterCtrl {
        state: std::sync::Mutex::new(OuterCtrlState::default()),
        notify: Notify::new(),
    });
    let ctrl_w = Arc::clone(&ctrl);
    let (writer_err_tx, mut writer_err_rx) = watch::channel::<Option<PenClientError>>(None);
    let (reader_close_tx, mut reader_close_rx) = watch::channel::<Option<u16>>(None);

    let queue_cap = Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES));
    let queued_bytes = Arc::new(AtomicUsize::new(0));
    let writer_close_code = Arc::new(AtomicU16::new(0));
    let queue_cap_r = Arc::clone(&queue_cap);
    let queued_bytes_r = Arc::clone(&queued_bytes);
    let writer_close_code_w = Arc::clone(&writer_close_code);
    let mut workers = JoinSet::new();

    // Writer task: serializes coalesced control frames (`ping` / `pong` / `a:<bytes>`), binary
    // frames, and close frames, bounding every socket write by `write_timeout` so a stalled/wedged
    // peer trips `4408` and tears down the reader immediately instead of wedging outbound queues.
    workers.spawn(async move {
        static GRID: std::sync::OnceLock<tokio::time::Instant> = std::sync::OnceLock::new();
        let mut ping_tick = outer_ping_interval(*GRID.get_or_init(tokio::time::Instant::now));
        let record_fail = |err: PenClientError| {
            let code = err.close_code().unwrap_or(close_code::ABNORMAL);
            let _ =
                writer_close_code_w.compare_exchange(0, code, Ordering::AcqRel, Ordering::Acquire);
            let _ = writer_err_tx.send(Some(err));
        };
        loop {
            tokio::select! {
                biased;
                changed = reader_close_rx.changed() => {
                    let close_opt = match changed {
                        Ok(()) => *reader_close_rx.borrow_and_update(),
                        Err(_) => *reader_close_rx.borrow(),
                    };
                    if let Some(code) = close_opt {
                        let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
                            let _ = sink.send(WsMessage::Close(Some(WsCloseFrame {
                                code: WsCloseCode::from(code),
                                reason: "".into(),
                            }))).await;
                            let _ = sink.close().await;
                        }).await;
                    }
                    break;
                }
                () = ctrl_w.notify.notified() => {
                    let st = std::mem::take(
                        &mut *ctrl_w.state.lock().unwrap_or_else(|e| e.into_inner()),
                    );
                    let mut frames = Vec::with_capacity(3);
                    if st.pong_text {
                        frames.push(WsMessage::Text("pong".into()));
                    }
                    if let Some(ack_text) = st.ack_text {
                        frames.push(WsMessage::Text(ack_text.into()));
                    }
                    if let Some(p) = st.ws_pong {
                        frames.push(WsMessage::Pong(p));
                    }
                    for msg in frames {
                        if let Err(err) = send_outer_ws_frame(&mut sink, msg, write_timeout).await {
                            record_fail(err);
                            return;
                        }
                    }
                }
                _ = ping_tick.tick() => {
                    if let Err(err) = send_outer_ws_frame(
                        &mut sink,
                        WsMessage::Text("ping".into()),
                        write_timeout,
                    ).await {
                        record_fail(err);
                        return;
                    }
                }
                cmd = out_rx.recv() => {
                    match cmd {
                        Some(OuterWrite::Binary { data, ack, gate }) => {
                            // A flushed write whose dial stopped (cancelled, past its deadline, or abandoned while this
                            // record waited its turn) never leaves.
                            if ack.as_ref().is_some_and(|a| a.is_closed())
                                || gate.as_ref().is_some_and(|g| !g())
                            {
                                continue;
                            }
                            match send_outer_ws_frame(
                                &mut sink,
                                WsMessage::Binary(data.into()),
                                write_timeout,
                            ).await {
                                Ok(()) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Ok(()));
                                    }
                                }
                                Err(err) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Err(err.clone()));
                                    }
                                    record_fail(err);
                                    return;
                                }
                            }
                        }
                        Some(OuterWrite::Close(code)) => {
                            let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
                                let _ = sink.send(WsMessage::Close(Some(WsCloseFrame {
                                    code: WsCloseCode::from(code),
                                    reason: "".into(),
                                }))).await;
                                let _ = sink.close().await;
                            }).await;
                            break;
                        }
                        None => break,
                    }
                }
            }
        }
    });

    // Reader task: enforces 60s inbound silence watchdog, handles `ping`/`pong`, emits coalesced
    // cumulative `a:<bytes>` every 64 KiB, enforces 1 MiB -> 16 MiB receive queue cap (`4408`
    // overflow), and exits immediately if the writer trips a write timeout or transport error.
    workers.spawn(async move {
        let mut acks = RelayAckTracker::default();
        loop {
            let next_msg = tokio::select! {
                biased;
                err = wait_outer_writer_err(&mut writer_err_rx) => {
                    let _ = in_tx.send(Err(err)).await;
                    break;
                }
                msg = tokio::time::timeout(INBOUND_SILENCE_WATCHDOG, stream.next()) => msg,
            };
            let item = match next_msg {
                Ok(Some(res)) => res,
                Ok(None) => {
                    let _ = in_tx
                        .send(Err(PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "socket EOF".into(),
                        }))
                        .await;
                    break;
                }
                Err(_) => {
                    let _ = reader_close_tx.send(Some(close_code::TIMEOUT));
                    let _ = in_tx.send(Err(PenClientError::Timeout)).await;
                    break;
                }
            };

            match item {
                Ok(WsMessage::Binary(bytes)) => {
                    let len = bytes.len();
                    if len > MAX_RELAY_MESSAGE {
                        let _ = reader_close_tx.send(Some(close_code::MESSAGE_TOO_BIG));
                        let _ = in_tx
                            .send(Err(PenClientError::Closed {
                                code: close_code::MESSAGE_TOO_BIG,
                                reason: "relay message > 1 MiB".into(),
                            }))
                            .await;
                        break;
                    }
                    if let Some(ack_text) = acks.on_binary_received(len as u64) {
                        ctrl.state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .ack_text = Some(ack_text);
                        ctrl.notify.notify_one();
                    }
                    let cap = queue_cap_r.load(Ordering::Acquire);
                    let prev = queued_bytes_r.fetch_add(len, Ordering::AcqRel);
                    if prev.saturating_add(len) > cap {
                        queued_bytes_r.fetch_sub(len, Ordering::AcqRel);
                        let _ = reader_close_tx.send(Some(close_code::TIMEOUT));
                        let _ = in_tx.send(Err(PenClientError::Timeout)).await;
                        break;
                    }
                    if in_tx.send(Ok(bytes.to_vec())).await.is_err() {
                        queued_bytes_r.fetch_sub(len, Ordering::AcqRel);
                        break;
                    }
                }
                Ok(WsMessage::Text(txt)) => {
                    if txt == "ping" {
                        ctrl.state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .pong_text = true;
                        ctrl.notify.notify_one();
                    }
                    // `pong` and `a:<n>` are control messages and reset the inbound watchdog.
                }
                Ok(WsMessage::Ping(p)) => {
                    ctrl.state.lock().unwrap_or_else(|e| e.into_inner()).ws_pong = Some(p);
                    ctrl.notify.notify_one();
                }
                Ok(WsMessage::Pong(_)) => {}
                Ok(WsMessage::Close(frame)) => {
                    let (raw_code, reason) = match frame {
                        Some(f) => (u16::from(f.code), f.reason.to_string()),
                        None => (close_code::ABNORMAL, String::new()),
                    };
                    let err = if is_direct {
                        // Direct close codes are unauthenticated; suppress node refusal semantics.
                        PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "direct closed".into(),
                        }
                    } else {
                        relay_close_error(effective_relay_close_code(raw_code, &reason))
                    };
                    let _ = in_tx.send(Err(err)).await;
                    break;
                }
                Ok(WsMessage::Frame(_)) => {}
                Err(e) => {
                    let _ = in_tx
                        .send(Err(PenClientError::Transport(format!(
                            "ws read error: {e}"
                        ))))
                        .await;
                    break;
                }
            }
        }
    });

    Ok(OuterLink {
        _workers: workers,
        rx: LinkRx::Ws(in_rx),
        tx: out_tx,
        queue_cap,
        queued_bytes,
        writer_close_code,
        relay_limit: None,
        dial_gate: None,
        is_direct,
    })
}

/// The URL a failback probe opens: the relay's client socket for `node_id` on the control channel
/// (Go `relay.Racer.Dial` under `relay.WithControl`).
pub fn failback_probe_url(relay: &str, node_id: &str) -> Result<String, PenClientError> {
    let mut url = websocket_url(relay, &format!("/v1/client/{node_id}"))
        .map_err(|e| PenClientError::Transport(e.to_string()))?;
    url.push_str("?channel=control");
    Ok(url)
}

/// Ask `relay` whether it carries `node_id` right now (the deleted Go phone client's `ProbeRelay`): one client socket, a text
/// `ping`, and `Ok` once the relay answers `pong` (the node's uplink is up there). A relay where the node has no
/// uplink closes 4404 before any `pong` ([`PenClientError::Offline`]). The socket is closed 1000 before any
/// handshake message, so the node only sees a race loser's OPEN and CLOSE and no phone slot is taken. No relay
/// entitlement is sent (as for every phone dial). The whole probe is bounded by `timeout`.
pub async fn probe_relay(
    relay: &str,
    node_id: &str,
    timeout: Duration,
) -> Result<(), PenClientError> {
    let url = failback_probe_url(relay, node_id)?;
    let probe = async {
        let req = url
            .as_str()
            .into_client_request()
            .map_err(|e| PenClientError::Transport(format!("invalid ws url: {e}")))?;
        let mut ws_cfg = WebSocketConfig::default();
        ws_cfg.max_message_size = Some(MAX_RELAY_MESSAGE);
        ws_cfg.max_frame_size = Some(MAX_RELAY_MESSAGE);
        let mut ws: WebSocketStream<MaybeTlsStream<TcpStream>> = if url.starts_with("wss://") {
            tokio_tungstenite::connect_async_tls_with_config(
                req,
                Some(ws_cfg),
                false,
                Some(relay_connector()?),
            )
            .await
            .map_err(|e| PenClientError::Transport(format!("wss connect failed: {e}")))?
            .0
        } else {
            let parsed = url::Url::parse(&url)
                .map_err(|e| PenClientError::Transport(format!("url parse: {e}")))?;
            let port = parsed.port().unwrap_or(80);
            let tcp = match parsed.host() {
                Some(url::Host::Ipv4(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Ipv6(ip)) => {
                    TcpStream::connect(SocketAddr::new(ip.into(), port)).await
                }
                Some(url::Host::Domain(host)) => TcpStream::connect((host, port)).await,
                None => return Err(PenClientError::Transport("missing relay host".into())),
            }
            .map_err(|e| PenClientError::Transport(format!("tcp connect failed: {e}")))?;
            let _ = tcp.set_nodelay(true);
            client_async_with_config(req, MaybeTlsStream::Plain(tcp), Some(ws_cfg))
                .await
                .map_err(|e| PenClientError::Transport(format!("ws handshake failed: {e}")))?
                .0
        };
        let answer = async {
            ws.send(WsMessage::Text("ping".into()))
                .await
                .map_err(|e| PenClientError::Transport(format!("probe write failed: {e}")))?;
            loop {
                match ws.next().await {
                    Some(Ok(WsMessage::Text(t))) if t.as_str() == "pong" => return Ok(()),
                    Some(Ok(WsMessage::Close(frame))) => {
                        let (raw, reason) = frame
                            .map(|f| (u16::from(f.code), f.reason.to_string()))
                            .unwrap_or((close_code::ABNORMAL, String::new()));
                        // As for a dial, the relay's close reason text is never trusted.
                        return Err(match effective_relay_close_code(raw, &reason) {
                            close_code::OFFLINE => PenClientError::Offline,
                            close_code::RELAY_AUTH => {
                                PenClientError::RelayAuth("relay auth refused".into())
                            }
                            code => PenClientError::Closed {
                                code,
                                reason: format!("closed {code}"),
                            },
                        });
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        return Err(PenClientError::Transport(format!("probe read failed: {e}")));
                    }
                    None => {
                        return Err(PenClientError::Closed {
                            code: close_code::ABNORMAL,
                            reason: "socket EOF".into(),
                        });
                    }
                }
            }
        }
        .await;
        let _ = tokio::time::timeout(
            CLOSE_HANDSHAKE_TIMEOUT,
            ws.close(Some(WsCloseFrame {
                code: WsCloseCode::from(close_code::NORMAL),
                reason: "".into(),
            })),
        )
        .await;
        answer
    };
    tokio::time::timeout(timeout, probe)
        .await
        .map_err(|_| PenClientError::Timeout)?
}

async fn run_initiator_handshake(
    mut link: OuterLink,
    opts: &PenDialOptions,
    identity: &PenIdentity,
    hs: &HandshakeParams,
) -> Result<
    (OuterLink, crate::pen::noise::PendingInitiatorSession),
    (OuterLink, PenClientError, bool),
> {
    let (hs, msg1) = match InitiatorHandshake::start(
        opts.channel,
        hs.kind,
        &opts.node_id,
        opts.remote_noise_pub,
        identity,
        hs.psk.as_deref().copied(),
        &hs.payload,
        opts.pq_mode,
        opts.offer_rekey,
    ) {
        Ok(pair) => pair,
        Err(e) => {
            return Err((
                link,
                PenClientError::Refused {
                    code: e.close_code(),
                    reason: e.to_string(),
                    authenticated_reason: None,
                },
                false,
            ));
        }
    };

    if let Err(e) = link.send_binary(msg1).await {
        return Err((link, e, false));
    }

    let msg2 = match tokio::time::timeout(HANDSHAKE_TIMEOUT, link.recv_binary()).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(e)) => return Err((link, e, false)),
        Err(_) => return Err((link, PenClientError::Timeout, false)),
    };

    match hs.read_message2(&msg2) {
        Ok(pending) => Ok((link, pending)),
        Err(NoiseError::ExplainedRefusal { reason }) => Err((
            link,
            PenClientError::Refused {
                code: close_code::NOT_ADMITTED,
                reason: format!("node refused: {reason}"),
                authenticated_reason: Some(reason),
            },
            false,
        )),
        Err(NoiseError::BadMessage2 | NoiseError::PqRequired) => Err((
            link,
            PenClientError::Refused {
                code: close_code::CRYPTO,
                reason: "message 2 did not verify".into(),
                authenticated_reason: None,
            },
            true,
        )),
        Err(e) => Err((
            link,
            PenClientError::Refused {
                code: e.close_code(),
                reason: e.to_string(),
                authenticated_reason: None,
            },
            false,
        )),
    }
}

/// The handshake one race runs on every path (from a [`SessionSpec`]).
#[derive(Clone)]
struct HandshakeParams {
    kind: u8,
    psk: Option<zeroize::Zeroizing<[u8; 32]>>,
    payload: SessionPayload,
}

/// A confirmed phone session: the outer link, the Noise session, the winning path, the relay that carried
/// it (the relay base URL exactly as the dial was given it: from `opts.relays`, the cached relays or a
/// fallback; `None` on a direct path) and the direct endpoints the race tried (bare `ip:port`).
pub struct PenDialed {
    pub link: OuterLink,
    pub session: NoiseSession,
    pub path: WinningPathKind,
    pub relay: Option<String>,
    /// The node's primary relay for this dial: the first relay of the list the race used (the relays the node
    /// told the phone first, then the saved ones, allowlist-filtered when enforced). Failback probes it.
    pub primary: Option<String>,
    pub raced: Vec<String>,
    /// The network path generation ([path_generation]) the dial started under: a caller that learns from the race (the
    /// hint store) learns nothing when the path changed since.
    pub generation: u64,
}

impl PenDialed {
    /// The six-digit code both ends show for this session (`pair_code(pair_sas(h))`): the pairing code of a
    /// service pairing and the admission code of an account phone admission.
    pub fn pair_code(&self) -> String {
        pair_code(&pair_sas(&self.session.handshake_hash))
    }
}

/// Dial one session of the closed set ([`PenSession`]) to `opts.node_id`: race the direct candidates and
/// relays (`PathRace`) and return the confirmed session with its path and the relay that carried it.
/// `opts.service` and `opts.ask_refusal` are not read: the session names what it calls.
pub async fn dial_session(
    opts: &PenDialOptions,
    session: &PenSession,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<PenDialed, PenClientError> {
    dial_session_over(
        opts,
        session,
        identity,
        winners,
        cached,
        cancel,
        canceled_flag,
        DialLegs::default(),
    )
    .await
}

/// How a dial's relay legs run and what its socket writers check before a handshake record leaves.
#[derive(Default, Clone)]
pub struct DialLegs<'a> {
    /// Relay legs ride these tunnels where a relay offers them (contract "Multiplexed tunnel (v2)").
    pub tunnels: Option<&'a Tunnels>,
    /// An owned reading of the dial's cancel flag (true while it runs), asked right before each handshake record is
    /// written, on every leg's socket writer (Go `pathrace.go:480-501` checks the dial's context before it writes).
    /// The dial's deadline is checked there too.
    pub live: Option<WriteGate>,
}

/// [dial_session] whose relay legs ride `tunnels` when given (contract "Multiplexed tunnel (v2)", Go
/// `relay.WithTunnels`): a session on the relay's tunnel where it is known to offer one, else a `/v1/client` socket of
/// its own while a background probe learns (a relay answering 404 gets sockets for an hour). Without `tunnels` every
/// relay leg opens its own socket: the pairing, the account room, the account admission and the direct-address
/// refresh dial that way.
#[allow(
    clippy::too_many_arguments,
    reason = "dial_session's inputs plus the tunnels its relay legs may ride"
)]
pub async fn dial_session_over(
    opts: &PenDialOptions,
    session: &PenSession,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    legs: DialLegs<'_>,
) -> Result<PenDialed, PenClientError> {
    let spec = session
        .spec(opts.channel, &opts.node_id, &opts.remote_noise_pub)
        .map_err(|e| PenClientError::Refused {
            code: e.close_code(),
            reason: e.to_string(),
            authenticated_reason: None,
        })?;
    // A service pairing holds a phone slot of its own: the node's idle HTTP sessions of this key give theirs back first
    // (Go `go/pairing.go:43`), within the dial's deadline and cancellation.
    let pairing = matches!(session, PenSession::ServicePair { .. });
    // One absolute deadline, taken before the slot wait and discovery: bounded_dial ends the dial there and the socket
    // writers' gate refuses a handshake record from then on.
    let deadline = tokio::time::Instant::now() + opts.timeout.min(DIAL_RACE_TIMEOUT);
    bounded_dial(deadline, cancel, canceled_flag, async {
        if pairing {
            crate::svc::http_pool::close_idle_everywhere(&identity.noise_pub_b64(), &opts.node_id)
                .await;
        }
        dial_session_inner(
            opts,
            identity,
            winners,
            cached,
            canceled_flag,
            spec,
            legs,
            deadline,
        )
        .await
    })
    .await
}

/// Race direct candidates and relays (`PathRace`) for the listed service `opts.service` and return the
/// confirmed `NoiseSession`, `OuterLink`, and winning `WinningPathKind`.
pub async fn dial_pen_session(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind), PenClientError> {
    dial_pen_session_cached(opts, identity, winners, direct_cache, cancel, canceled_flag)
        .await
        .map(|d| (d.link, d.session, d.path))
}

/// [`dial_pen_session`] that also returns the relay that carried the session ([`PenDialed`]).
pub async fn dial_pen_session_cached(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<PenDialed, PenClientError> {
    dial_pen_session_cached_over(
        opts,
        identity,
        winners,
        direct_cache,
        cancel,
        canceled_flag,
        DialLegs::default(),
    )
    .await
}

/// [dial_pen_session_cached] whose relay legs ride `tunnels` when given ([dial_session_over]).
pub async fn dial_pen_session_cached_over(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    legs: DialLegs<'_>,
) -> Result<PenDialed, PenClientError> {
    let started = Instant::now();
    let cached = direct_cache
        .map(|c| {
            let (direct, relays) = c.hints(&opts.node_id, opts.remote_noise_pub);
            CachedHints { direct, relays }
        })
        .unwrap_or_default();
    let dialed = dial_session_over(
        opts,
        &listed_session(opts),
        identity,
        winners,
        &cached,
        cancel,
        canceled_flag,
        legs,
    )
    .await?;
    // A race from before a path change says nothing about the direct paths of the new one (checked under the cache's
    // lock).
    if let (WinningPathKind::Relay, Some(cache)) = (dialed.path, direct_cache) {
        let urls: Vec<String> = dialed
            .raced
            .iter()
            .filter_map(|a| a.parse::<SocketAddr>().ok())
            .map(|a| direct_ws_url(a, &opts.node_id))
            .collect();
        cache.drop_raced(
            &opts.node_id,
            opts.remote_noise_pub,
            started,
            &urls,
            dialed.generation,
        );
    }
    Ok(dialed)
}

/// The listed session `opts` names (`opts.service`, `opts.ask_refusal`).
pub fn listed_session(opts: &PenDialOptions) -> PenSession {
    PenSession::Listed {
        service: opts.service.clone(),
        ask_refusal: opts.ask_refusal,
    }
}

/// The hints a phone-side cache holds for one node (the deleted Go phone client's `DirectAddrCache`): direct
/// candidates (bare `ip:port` or MagicDNS names) and the relays the node itself told the phone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CachedHints {
    pub direct: Vec<String>,
    pub relays: Vec<String>,
}

/// `dial_pen_session` with the cached hints given by the caller (a cache another transport owns),
/// also returning the direct endpoints the race tried, as bare `ip:port`.
pub async fn dial_pen_session_with_hints(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind, Vec<String>), PenClientError> {
    dial_session(
        opts,
        &listed_session(opts),
        identity,
        winners,
        cached,
        cancel,
        canceled_flag,
    )
    .await
    .map(|d| (d.link, d.session, d.path, d.raced))
}

// One deadline covers discovery, both races and the actual confirmation write.
// Register before reading the flag so notify_waiters cannot fall between them.
async fn bounded_dial<T>(
    deadline: tokio::time::Instant,
    cancel: &Notify,
    flag: &AtomicBool,
    work: impl Future<Output = Result<T, PenClientError>>,
) -> Result<T, PenClientError> {
    let canceled = cancel.notified();
    if flag.load(Ordering::Acquire) {
        return Err(PenClientError::Canceled);
    }
    tokio::select! {
        biased;
        _ = canceled => Err(PenClientError::Canceled),
        _ = tokio::time::sleep_until(deadline) => Err(PenClientError::Timeout),
        result = work => result,
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the dial's inputs plus the deadline its caller's bound shares with the socket writers"
)]
async fn dial_session_inner(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    canceled_flag: &AtomicBool,
    spec: SessionSpec,
    legs: DialLegs<'_>,
    deadline: tokio::time::Instant,
) -> Result<PenDialed, PenClientError> {
    const MAX_DIRECT_CANDIDATES: usize = 16;
    // Taken before the first await: a race that ends after a path change records nothing about it.
    let generation = path_generation();
    let mut direct_urls = Vec::new();
    let mut raced: Vec<String> = Vec::new();
    let mut names: Vec<(String, u16)> = Vec::new();
    let push_direct = |urls: &mut Vec<String>, raced: &mut Vec<String>, addr: SocketAddr| {
        let url = direct_ws_url(addr, &opts.node_id);
        if urls.len() < MAX_DIRECT_CANDIDATES && !urls.contains(&url) {
            urls.push(url);
            raced.push(addr.to_string());
        }
    };
    for raw in opts.direct.iter().chain(&cached.direct) {
        if let Some(addr) = validate_direct_socket_addr(raw, opts.allow_loopback_direct) {
            push_direct(&mut direct_urls, &mut raced, addr);
        } else if names.len() < MAX_NODE_NAMES
            && let Some(hint) = parse_magicdns_hint(raw)
            && !names.contains(&hint)
        {
            names.push(hint);
        }
    }
    // MagicDNS names join as the checked literals the process cache holds (Go `dialCandidates`): a dial waits for a
    // lookup only when its node has no literal and no relay of its own; otherwise a missing name is looked up in the
    // background for the next dial.
    if !names.is_empty() && direct_urls.len() < MAX_DIRECT_CANDIDATES {
        let wait = direct_urls.is_empty() && cached.relays.is_empty() && opts.relays.is_empty();
        for addr in magic_names().candidates(&names, wait).await {
            push_direct(&mut direct_urls, &mut raced, addr);
        }
    }
    let is_ctrl = spec.control;
    let hs = HandshakeParams {
        kind: spec.kind,
        psk: spec.psk,
        payload: spec.payload,
    };
    let build_relay_ws = |base: &str| -> Option<String> {
        let mut ws = websocket_url(base, &format!("/v1/client/{}", opts.node_id)).ok()?;
        if is_ctrl {
            ws.push_str("?channel=control");
        }
        Some(ws)
    };
    // The relays the node told this phone race first, then the saved ones, each origin once, even
    // when nothing was saved (Go's DirectAddrCache.DialRelays); fallback relays are then computed
    // from that merged list, as Go's fallbackFor is.
    let merged: Vec<String> = cached.relays.iter().chain(&opts.relays).cloned().collect();
    let effective_relays: Vec<String> = if opts.enforce_relay_allowlist {
        allowed_relays(opts.channel, &merged)
    } else {
        let mut out: Vec<String> = Vec::new();
        for r in merged {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    };
    let effective_fallbacks: Vec<String> = if opts.enforce_relay_allowlist {
        fallback_relays_for(opts.channel, &direct_urls, &effective_relays)
    } else {
        opts.fallback_relays.clone()
    };
    // Each relay candidate's WebSocket URL maps back to the relay it came from, so the session keeps the
    // real identity of the relay that carried it (failback compares it with the node's primary relay).
    let mut relay_of: HashMap<String, String> = HashMap::new();
    let mut ws_for = |bases: &[String]| -> Vec<String> {
        bases
            .iter()
            .filter_map(|base| {
                let ws = build_relay_ws(base)?;
                relay_of.entry(ws.clone()).or_insert_with(|| base.clone());
                Some(ws)
            })
            .collect()
    };
    let relay_urls: Vec<String> = ws_for(&effective_relays);
    let fallback_urls: Vec<String> = ws_for(&effective_fallbacks);
    // The primary is the first relay the race can dial (a relay whose URL does not build is dropped from it).
    let primary = relay_urls.first().and_then(|u| relay_of.get(u).cloned());

    let candidates = plan_candidates(&direct_urls, &relay_urls, &fallback_urls);
    if candidates.is_empty() {
        return Err(PenClientError::Transport("relay: no relays".into()));
    }

    // The dial's gate for its socket writers: its own cancel reading and its deadline (the one bounded_dial ends it at).
    let live = legs.live.clone();
    let dial_gate: WriteGate = Arc::new(move || {
        tokio::time::Instant::now() < deadline && live.as_ref().is_none_or(|g| g())
    });
    let legs = RelayLegs {
        dial_gate,
        tunnels: legs.tunnels.cloned(),
        base: Arc::new(relay_of.clone()),
        control: is_ctrl,
        generation,
    };
    let first_attempt = run_race_once(
        candidates,
        opts,
        identity,
        winners,
        &hs,
        canceled_flag,
        &legs,
    )
    .await;

    let result = match first_attempt {
        Ok(res) => Ok(res),
        Err(RaceInternalError::DirectConfirmFailed) if !relay_urls.is_empty() => {
            // Direct winner failed during Confirm(): retry relay-only.
            let relay_only = plan_candidates(&[], &relay_urls, &fallback_urls);
            run_race_once(
                relay_only,
                opts,
                identity,
                winners,
                &hs,
                canceled_flag,
                &legs,
            )
            .await
            .map_err(RaceInternalError::into_client_error)
        }
        Err(other) => Err(other.into_client_error()),
    };
    result.map(|(link, session, path, url)| PenDialed {
        link,
        session,
        path,
        relay: match path {
            WinningPathKind::Relay => relay_of.get(&url).cloned(),
            WinningPathKind::Direct => None,
        },
        primary,
        raced,
        generation,
    })
}

/// Ask the paired node over a separate authenticated kind-1 control session.
/// Reuse the opening session's race history. Only the caller holding the
/// pre-dial epoch can publish its result.
pub async fn refresh_direct_addrs(
    cache: &DirectAddrCache,
    epoch: (u64, u64),
    opts: &PenDialOptions,
    identity: &PenIdentity,
    path: WinningPathKind,
    winners: &RelayWinnerCache,
    generation: u64,
) {
    let node = &opts.node_id;
    let key = opts.remote_noise_pub;
    // `generation` is the one the dial this refresh follows started under: a refresh after a path change asks nothing,
    // and an answer fetched across one is dropped (both checked under the cache's lock).
    if !cache.begin_refresh(
        node,
        key,
        epoch,
        path == WinningPathKind::Direct,
        generation,
    ) {
        return;
    }
    let (direct, relays) = cache.hints(node, key);
    if let Some((direct, offered)) =
        fetch_direct_answer(opts, identity, &CachedHints { direct, relays }, winners).await
    {
        cache.store_if_current(
            node,
            key,
            epoch,
            direct,
            allowed_relays(opts.channel, &offered),
            generation,
        );
    }
}

/// Ask the paired node for its direct candidates over a separate authenticated kind-1 control
/// session (contract "Direct addresses"), bounded at 10 s. Returns the dialable candidates (bare
/// `ip:port`) and the relays it offered (unfiltered), or `None` when it did not answer.
pub async fn fetch_direct_answer(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    cached: &CachedHints,
    winners: &RelayWinnerCache,
) -> Option<(Vec<String>, Vec<String>)> {
    let fetch = async {
        let spec = PenSession::Addrs
            .spec(opts.channel, &opts.node_id, &opts.remote_noise_pub)
            .ok()?;
        let readonly_winners = winners.snapshot();
        let PenDialed {
            mut link,
            mut session,
            ..
        } = dial_session_inner(
            opts,
            identity,
            &readonly_winners,
            cached,
            &AtomicBool::new(false),
            spec,
            // The direct-address refresh keeps v1 sockets (its own short control session).
            DialLegs::default(),
            tokio::time::Instant::now() + opts.timeout.min(DIAL_RACE_TIMEOUT),
        )
        .await
        .ok()?;
        let ct = link.recv_binary().await.ok()?;
        let record = session.recv.decrypt_record(&ct).ok()?;
        link.close(close_code::NORMAL).await;
        decode_address_answer(&record, opts.allow_loopback_direct)
    };
    tokio::time::timeout(Duration::from_secs(10), fetch)
        .await
        .ok()
        .flatten()
}

// pen/internal/directaddrs.DecodeWithRelays. A malformed optional relay
// member must not discard a valid address list.
fn decode_address_answer(
    record: &[u8],
    allow_loopback: bool,
) -> Option<(Vec<String>, Vec<String>)> {
    #[derive(serde::Deserialize)]
    struct Answer {
        v: u8,
        addrs: Vec<String>,
        #[serde(default)]
        relays: serde_json::Value,
    }
    let line = record.strip_suffix(b"\n")?;
    if record.len() > 1024 || line.contains(&b'\n') {
        return None;
    }
    let answer: Answer = serde_json::from_slice(line).ok()?;
    if answer.v != 1 || answer.addrs.len() > 16 {
        return None;
    }
    let mut direct = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw in answer.addrs {
        let addr = raw.parse::<SocketAddr>().ok()?;
        if addr.port() == 0
            || addr.to_string() != raw
            || raw.contains('%')
            || matches!(addr.ip(), IpAddr::V6(v) if v.to_ipv4_mapped().is_some())
            || !seen.insert(addr)
        {
            return None;
        }
        if validate_direct_socket_addr(&raw, allow_loopback).is_some() {
            direct.push(raw);
        }
    }
    Some((
        direct,
        serde_json::from_value(answer.relays).unwrap_or_default(),
    ))
}

enum RaceInternalError {
    Client(PenClientError),
    DirectConfirmFailed,
}

/// How one race's relay legs dial: through `tunnels` (with the relay base of each leg's URL) or a socket each.
struct RelayLegs {
    /// Asked by every leg's socket writer right before a handshake record is written.
    dial_gate: WriteGate,
    tunnels: Option<Tunnels>,
    /// Relay base URL of each relay leg's `/v1/client` URL.
    base: Arc<HashMap<String, String>>,
    control: bool,
    /// The network path generation the dial started under.
    generation: u64,
}

/// One relay leg over `tunnels`: a tunnel session or a socket of its own, as the race's link.
async fn dial_relay_leg(
    tunnels: &Tunnels,
    base: &str,
    node_id: &str,
    control: bool,
) -> Result<OuterLink, PenClientError> {
    // Dropping this future (the race decided or ended) abandons the dial; a shared tunnel upgrade goes on for others.
    let cancel = Cancel::new();
    tunnels
        .dial(base, node_id, control, &cancel)
        .await
        .map(OuterLink::from_relay_conn)
        .map_err(|e| relay_conn_error(&e))
}

impl RaceInternalError {
    fn into_client_error(self) -> PenClientError {
        match self {
            Self::Client(e) => e,
            Self::DirectConfirmFailed => PenClientError::DirectFailed,
        }
    }
}

async fn run_race_once(
    candidates: Vec<RaceCandidate>,
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    hs: &HandshakeParams,
    canceled_flag: &AtomicBool,
    legs: &RelayLegs,
) -> Result<(OuterLink, NoiseSession, WinningPathKind, String), RaceInternalError> {
    let tls_config = relay_connector().map_err(RaceInternalError::Client)?;
    let has_direct = candidates.iter().any(|c| c.kind == CandidateKind::Direct);
    let direct_count = candidates
        .iter()
        .filter(|c| c.kind == CandidateKind::Direct)
        .count();
    let relay_count = candidates
        .iter()
        .filter(|c| {
            matches!(
                c.kind,
                CandidateKind::PrimaryRelay | CandidateKind::SecondaryRelay
            )
        })
        .count();
    let head_start = if has_direct && !winners.relay_won_last(&opts.node_id) {
        direct_head_start()
    } else {
        Duration::ZERO
    };

    let decided = Arc::new(AtomicBool::new(false));
    let decided_notify = Arc::new(Notify::new());
    let direct_failed_count = Arc::new(AtomicUsize::new(0));
    let direct_all_failed = Arc::new(Notify::new());
    let primary_failed = Arc::new(Notify::new());
    let relays_failed_count = Arc::new(AtomicUsize::new(0));
    let relays_all_failed = Arc::new(Notify::new());

    enum RaceMsg {
        Winner {
            is_direct: bool,
            url: String,
            link: OuterLink,
            pending: Box<crate::pen::noise::PendingInitiatorSession>,
        },
        Refusal(PenClientError),
        Failed {
            is_direct: bool,
            /// The leg failed during the handshake (its link was up), not while connecting.
            handshake: bool,
            err: PenClientError,
        },
    }

    let (res_tx, mut res_rx) = mpsc::channel::<RaceMsg>(candidates.len().max(1));
    let total = candidates.len();

    // Dropping the race cancels stagger timers, connects and partially completed handshakes.
    let mut candidates_in_flight = JoinSet::new();
    for cand in candidates {
        let tx = res_tx.clone();
        let tls = tls_config.clone();
        let opts_c = opts.clone();
        let hs = hs.clone();
        let id_bytes = (*identity.sign_seed(), *identity.noise_priv());
        let decided_c = Arc::clone(&decided);
        let decided_n = Arc::clone(&decided_notify);
        let df_cnt = Arc::clone(&direct_failed_count);
        let df_n = Arc::clone(&direct_all_failed);
        let pf_n = Arc::clone(&primary_failed);
        let rf_cnt = Arc::clone(&relays_failed_count);
        let rf_n = Arc::clone(&relays_all_failed);
        let tunnels = legs.tunnels.clone();
        let base = legs.base.get(&cand.url).cloned();
        let control = legs.control;
        let dial_gate = Arc::clone(&legs.dial_gate);

        candidates_in_flight.spawn(async move {
            let is_direct = cand.kind == CandidateKind::Direct;
            // Stagger start according to PathRace head starts.
            match cand.kind {
                CandidateKind::Direct => {}
                CandidateKind::PrimaryRelay => {
                    if !head_start.is_zero() {
                        tokio::select! {
                            _ = tokio::time::sleep(head_start) => {}
                            _ = df_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                }
                CandidateKind::SecondaryRelay => {
                    if !head_start.is_zero() {
                        tokio::select! {
                            _ = tokio::time::sleep(head_start) => {}
                            _ = df_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                    if !decided_c.load(Ordering::Acquire) {
                        tokio::select! {
                            _ = tokio::time::sleep(primary_head_start()) => {}
                            _ = pf_n.notified() => {}
                            _ = decided_n.notified() => {}
                        }
                    }
                }
                CandidateKind::Fallback => {
                    let wait = head_start + fallback_head_start();
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = rf_n.notified() => {}
                        _ = decided_n.notified() => {}
                    }
                }
            }

            if decided_c.load(Ordering::Acquire) {
                let _ = tx
                    .send(RaceMsg::Failed {
                        is_direct,
                        handshake: false,
                        err: PenClientError::Canceled,
                    })
                    .await;
                return;
            }

            let mark_failed = |kind: CandidateKind| match kind {
                CandidateKind::Direct => {
                    if df_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= direct_count {
                        df_n.notify_waiters();
                    }
                }
                CandidateKind::PrimaryRelay => {
                    pf_n.notify_waiters();
                    if rf_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= relay_count {
                        rf_n.notify_waiters();
                    }
                }
                CandidateKind::SecondaryRelay => {
                    if rf_cnt.fetch_add(1, Ordering::AcqRel) + 1 >= relay_count {
                        rf_n.notify_waiters();
                    }
                }
                CandidateKind::Fallback => {}
            };

            let connect = async {
                match (&tunnels, base.as_deref()) {
                    (Some(t), Some(base)) if !is_direct => {
                        dial_relay_leg(t, base, &opts_c.node_id, control).await
                    }
                    _ => dial_outer_ws(&cand.url, is_direct, tls).await,
                }
            };
            let mut link = match tokio::time::timeout(DIAL_RACE_TIMEOUT, connect).await {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    mark_failed(cand.kind);
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: e,
                        })
                        .await;
                    return;
                }
                Err(_) => {
                    mark_failed(cand.kind);
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: PenClientError::Timeout,
                        })
                        .await;
                    return;
                }
            };

            link.dial_gate = Some(Arc::clone(&dial_gate));
            if decided_c.load(Ordering::Acquire) {
                link.close(close_code::NORMAL).await;
                let _ = tx
                    .send(RaceMsg::Failed {
                        is_direct,
                        handshake: false,
                        err: PenClientError::Canceled,
                    })
                    .await;
                return;
            }

            let local_id = match PenIdentity::from_seeds(id_bytes.0, id_bytes.1) {
                Ok(id) => id,
                Err(e) => {
                    link.close(close_code::NORMAL).await;
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            handshake: false,
                            err: PenClientError::Transport(e.to_string()),
                        })
                        .await;
                    return;
                }
            };

            match run_initiator_handshake(link, &opts_c, &local_id, &hs).await {
                Ok((link, pending)) => {
                    if !decided_c.swap(true, Ordering::AcqRel) {
                        decided_n.notify_waiters();
                        let _ = tx
                            .send(RaceMsg::Winner {
                                is_direct,
                                url: cand.url.clone(),
                                link,
                                pending: Box::new(pending),
                            })
                            .await;
                    } else {
                        // Lost the race before confirmation: close 1000 unconfirmed.
                        link.close(close_code::NORMAL).await;
                        let _ = tx
                            .send(RaceMsg::Failed {
                                is_direct,
                                handshake: false,
                                err: PenClientError::Canceled,
                            })
                            .await;
                    }
                }
                Err((link, err, is_bad_msg2)) => {
                    link.close(close_code::NORMAL).await;
                    let is_explained = matches!(
                        &err,
                        PenClientError::Refused {
                            authenticated_reason: Some(_),
                            ..
                        }
                    );
                    let is_relay_node_refusal = !is_direct
                        && err
                            .close_code()
                            .is_some_and(|c| is_node_refusal_code(c, is_bad_msg2));
                    if is_explained || is_relay_node_refusal {
                        if !decided_c.swap(true, Ordering::AcqRel) {
                            decided_n.notify_waiters();
                            let _ = tx.send(RaceMsg::Refusal(err)).await;
                        } else {
                            let _ = tx
                                .send(RaceMsg::Failed {
                                    is_direct,
                                    handshake: false,
                                    err: PenClientError::Canceled,
                                })
                                .await;
                        }
                    } else {
                        mark_failed(cand.kind);
                        let _ = tx
                            .send(RaceMsg::Failed {
                                is_direct,
                                handshake: true,
                                err,
                            })
                            .await;
                    }
                }
            }
        });
    }
    drop(res_tx);

    // Go's precedence when every path failed (`pathrace.go:515-533`): the first relay error from a handshake that is not
    // the node being offline (a 4429 or a 4430 there is the node's or relay's answer), then 4404, then the last one.
    let mut handshake_err: Option<PenClientError> = None;
    let mut offline_err: Option<PenClientError> = None;
    let mut last_relay_err: Option<PenClientError> = None;
    let mut seen = 0usize;

    while seen < total {
        if canceled_flag.load(Ordering::Acquire) {
            decided.store(true, Ordering::Release);
            decided_notify.notify_waiters();
            return Err(RaceInternalError::Client(PenClientError::Canceled));
        }
        let Some(msg) = res_rx.recv().await else {
            break;
        };
        seen += 1;
        match msg {
            RaceMsg::Winner {
                is_direct,
                url,
                link,
                pending,
            } => {
                if canceled_flag.load(Ordering::Acquire) {
                    link.close(close_code::NORMAL).await;
                    return Err(RaceInternalError::Client(PenClientError::Canceled));
                }
                let (records, session) = pending.confirm().map_err(|e| {
                    RaceInternalError::Client(PenClientError::Refused {
                        code: e.close_code(),
                        reason: e.to_string(),
                        authenticated_reason: None,
                    })
                })?;
                for rec in records {
                    // A hybrid confirmation is several records: none of them leaves once the dial is cancelled.
                    if canceled_flag.load(Ordering::Acquire) {
                        link.close(close_code::NORMAL).await;
                        return Err(RaceInternalError::Client(PenClientError::Canceled));
                    }
                    if let Err(e) = link.send_binary_flushed(rec).await {
                        link.close(close_code::NORMAL).await;
                        return Err(if is_direct {
                            RaceInternalError::DirectConfirmFailed
                        } else {
                            RaceInternalError::Client(e)
                        });
                    }
                }
                if canceled_flag.load(Ordering::Acquire) {
                    // Canceled after confirm went on wire: close 1000 without recording winner.
                    link.close(close_code::NORMAL).await;
                    return Err(RaceInternalError::Client(PenClientError::Canceled));
                }
                link.raise_queue_cap();
                // A race that ended after a network path change says nothing about the new path (Go records no path
                // from the previous network, `pathrace.go:497-505`).
                if has_direct {
                    winners.note_winner_at(&opts.node_id, !is_direct, legs.generation);
                }
                let path_kind = if is_direct {
                    WinningPathKind::Direct
                } else {
                    WinningPathKind::Relay
                };
                return Ok((link, session, path_kind, url));
            }
            RaceMsg::Refusal(err) => {
                return Err(RaceInternalError::Client(err));
            }
            RaceMsg::Failed {
                is_direct,
                handshake,
                err,
            } => {
                if is_direct {
                    continue;
                }
                if matches!(err, PenClientError::Offline) {
                    offline_err = Some(err.clone());
                } else if handshake && handshake_err.is_none() {
                    handshake_err = Some(err.clone());
                }
                last_relay_err = Some(err);
            }
        }
    }

    if let Some(e) = handshake_err.or(offline_err).or(last_relay_err) {
        return Err(RaceInternalError::Client(e));
    }
    Err(RaceInternalError::Client(PenClientError::DirectFailed))
}

// ---- Bridge encrypted NoiseSession + Pen Stream -> AsyncRead/AsyncWrite DuplexStream ----

/// The consumer owns the splice lifetime even when the sender is stuck waiting
/// for flow credit and cannot detect EOF by reading the duplex stream.
pub struct PenIo {
    io: DuplexStream,
    _owner: oneshot::Sender<()>,
}

impl AsyncRead for PenIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}
impl AsyncWrite for PenIo {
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

/// Splice a confirmed `NoiseSession` over `OuterLink` into a bidirectional `DuplexStream` speaking
/// Pen's `DATA`/`FIN`/`CREDIT` inner stream protocol.
pub fn splice_pen_stream(
    mut link: OuterLink,
    session: NoiseSession,
) -> (PenIo, oneshot::Receiver<Option<u16>>) {
    let (owner, abandoned) = oneshot::channel();
    let (client_io, mut bridge_io) = tokio::io::duplex(256 * 1024);
    let (close_code_tx, close_code_rx) = oneshot::channel::<Option<u16>>();

    tokio::spawn(async move {
        let (mut bridge_rd, mut bridge_wr) = tokio::io::split(&mut bridge_io);
        let state = Arc::new(Mutex::new(PenStreamState::default()));
        let window_notify = Arc::new(Notify::new());
        let (send_rec_tx, mut send_rec_rx) = mpsc::channel::<Vec<u8>>(128);
        // Coalesced, non-blocking outbound CREDIT path so `reader_task` never deadlocks behind
        // stalled outbound DATA and peer flow-control credits jump ahead of queued DATA records.
        let pending_credit = Arc::new(AtomicUsize::new(0));
        let credit_notify = Arc::new(Notify::new());
        let mut send_cipher = session.send;
        let mut recv_cipher = session.recv;

        // Task 1: encrypt & write outbound stream records onto OuterLink (prioritizing CREDIT).
        let link_tx = link.tx.clone();
        let link_writer_code = Arc::clone(&link.writer_close_code);
        let pending_credit_enc = Arc::clone(&pending_credit);
        let credit_notify_enc = Arc::clone(&credit_notify);
        let encrypt_task = async move {
            let take_credit_ciphertext = |pending: &AtomicUsize,
                                          cipher: &mut crate::pen::noise::CipherState|
             -> Result<Option<Vec<u8>>, u16> {
                let n = pending.swap(0, Ordering::AcqRel);
                if n == 0 {
                    return Ok(None);
                }
                let credit = u32::try_from(n).unwrap_or(u32::MAX);
                if n > credit as usize {
                    pending.fetch_add(n - credit as usize, Ordering::AcqRel);
                }
                let pt = StreamRecord::Credit(credit)
                    .encode()
                    .map_err(|e| e.close_code())?;
                let ct = cipher.encrypt_record(&pt).map_err(|_| close_code::CRYPTO)?;
                Ok(Some(ct))
            };
            let closed_code = |slot: &AtomicU16| {
                let c = slot.load(Ordering::Acquire);
                if c != 0 { c } else { close_code::ABNORMAL }
            };

            loop {
                while let Some(ct) =
                    match take_credit_ciphertext(&pending_credit_enc, &mut send_cipher) {
                        Ok(v) => v,
                        Err(code) => return Some(code),
                    }
                {
                    if link_tx
                        .send(OuterWrite::Binary {
                            data: ct,
                            ack: None,
                            gate: None,
                        })
                        .await
                        .is_err()
                    {
                        return Some(closed_code(&link_writer_code));
                    }
                }

                let notified = credit_notify_enc.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if pending_credit_enc.load(Ordering::Acquire) > 0 {
                    continue;
                }

                let pt = tokio::select! {
                    biased;
                    () = &mut notified => continue,
                    rec = send_rec_rx.recv() => match rec {
                        Some(pt) => pt,
                        None => break,
                    },
                };

                let ct = match send_cipher.encrypt_record(&pt) {
                    Ok(ct) => ct,
                    Err(_) => return Some(close_code::CRYPTO),
                };
                if link_tx
                    .send(OuterWrite::Binary {
                        data: ct,
                        ack: None,
                        gate: None,
                    })
                    .await
                    .is_err()
                {
                    return Some(closed_code(&link_writer_code));
                }
            }

            while let Some(ct) = match take_credit_ciphertext(&pending_credit_enc, &mut send_cipher)
            {
                Ok(v) => v,
                Err(code) => return Some(code),
            } {
                if link_tx
                    .send(OuterWrite::Binary {
                        data: ct,
                        ack: None,
                        gate: None,
                    })
                    .await
                    .is_err()
                {
                    return Some(closed_code(&link_writer_code));
                }
            }
            None
        };

        // Task 2: read from inner WebSocket (`bridge_rd`), chunk into <= 65518B DATA respecting 512 KiB window.
        let st_send = Arc::clone(&state);
        let wn_send = Arc::clone(&window_notify);
        let rec_tx_send = send_rec_tx.clone();
        let sender_task = async move {
            let mut buf = vec![0u8; MAX_STREAM_DATA];
            loop {
                let n = match bridge_rd.read(&mut buf).await {
                    Ok(0) => {
                        let _ = st_send.lock().await.on_send_fin();
                        if let Ok(rec) = StreamRecord::Fin.encode() {
                            let _ = rec_tx_send.send(rec).await;
                        }
                        return None;
                    }
                    Ok(n) => n,
                    Err(_) => return Some(close_code::OFFLINE),
                };
                let mut offset = 0usize;
                while offset < n {
                    let take = loop {
                        let avail = st_send.lock().await.available_send_window();
                        if avail > 0 {
                            let chunk_len = (n - offset).min(avail).min(MAX_STREAM_DATA);
                            if let Err(e) = st_send.lock().await.on_send_data(chunk_len) {
                                return Some(e.close_code());
                            }
                            break chunk_len;
                        }
                        wn_send.notified().await;
                    };
                    let rec = match StreamRecord::Data(buf[offset..offset + take].to_vec()).encode()
                    {
                        Ok(r) => r,
                        Err(e) => return Some(e.close_code()),
                    };
                    if rec_tx_send.send(rec).await.is_err() {
                        return Some(close_code::ABNORMAL);
                    }
                    offset += take;
                }
            }
        };

        // Task 3: read ciphertext from OuterLink, decrypt, apply PenStreamState, write to `bridge_wr`, send CREDITs.
        let st_recv = Arc::clone(&state);
        let wn_recv = Arc::clone(&window_notify);
        let pending_credit_recv = Arc::clone(&pending_credit);
        let credit_notify_recv = Arc::clone(&credit_notify);
        let link_reader = &mut link;
        let reader_task = async move {
            loop {
                let ct = match link_reader.recv_binary().await {
                    Ok(ct) => ct,
                    Err(e) => return e.close_code(),
                };
                let pt = match recv_cipher.decrypt_record(&ct) {
                    Ok(pt) => pt,
                    Err(_) => {
                        return Some(close_code::CRYPTO);
                    }
                };
                let outcome = match st_recv.lock().await.on_recv_record(&pt) {
                    Ok(o) => o,
                    Err(e) => {
                        let c = e.close_code();

                        return Some(c);
                    }
                };
                wn_recv.notify_one();
                if let Some(data) = outcome.data {
                    let len = data.len();
                    if bridge_wr.write_all(&data).await.is_err() {
                        return Some(close_code::NORMAL);
                    }
                    if let Some(credit) = st_recv.lock().await.on_consumed(len) {
                        pending_credit_recv.fetch_add(credit as usize, Ordering::AcqRel);
                        credit_notify_recv.notify_one();
                    }
                }
                if let Some(final_credit) = outcome.credit_to_send {
                    pending_credit_recv.fetch_add(final_credit as usize, Ordering::AcqRel);
                    credit_notify_recv.notify_one();
                }
                if outcome.peer_fin {
                    let _ = bridge_wr.shutdown().await;
                    if outcome.clean_close {
                        return Some(close_code::NORMAL);
                    }
                }
            }
        };

        let code = {
            let pump = async move {
                let code = tokio::select! {
                    c = reader_task => c,
                    c = sender_task => c,
                };
                drop(send_rec_tx);
                code
            };
            tokio::pin!(pump, encrypt_task);
            // Drain FIN and any already accepted inner close before closing the outer
            // writer. Never wait indefinitely for the peer to return stream credit.
            let run = async {
                tokio::select! {
                    c = &mut pump => {
                        if c.is_none() || c == Some(close_code::NORMAL) {
                            let _ = tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, &mut encrypt_task).await;
                        }
                        c
                    },
                    c = &mut encrypt_task => c,
                }
            };
            tokio::pin!(run);
            tokio::select! {
                c = &mut run => c,
                _ = abandoned => tokio::time::timeout(CLOSE_HANDSHAKE_TIMEOUT, &mut run)
                    .await.unwrap_or(Some(close_code::NORMAL)),
            }
        };
        link.close(code.unwrap_or(close_code::NORMAL)).await;
        let _ = close_code_tx.send(code);
    });

    (
        PenIo {
            io: client_io,
            _owner: owner,
        },
        close_code_rx,
    )
}

// ---- Per-socket binary negotiation state (SchemaBinary GSB1 + Stage 1 Z1) ----

#[derive(Debug, Default)]
pub struct SocketNegotiationState {
    offered_req_id: Option<String>,
    offered_caps: Option<Capabilities>,
    offered_zstd: bool,
    offered_zstd_dict: bool,
    schema_binary_granted: bool,
    zstd_mode: ZstdGrantMode,
    s2_acks: S2AckTracker,
    /// The outstanding zstd offer set `offered_caps` (it also offered SchemaBinary).
    offer_set_caps: bool,
}

impl SocketNegotiationState {
    pub fn record_schema_binary_offer(&mut self, req_id: String) -> Result<String, PenClientError> {
        if req_id.is_empty() || req_id.len() > 128 {
            return Err(PenClientError::Transport(
                "offer reqId must be 1..=128 bytes".into(),
            ));
        }
        if self.schema_binary_granted || self.offered_req_id.is_some() {
            return Err(PenClientError::Transport(
                "schema-binary already offered".into(),
            ));
        }
        let offer = [CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1];
        let caps = Capabilities::from_tokens(offer)
            .map_err(|e| PenClientError::Transport(e.to_string()))?;
        self.offered_req_id = Some(req_id.clone());
        self.offered_caps = Some(caps);
        let frame = serde_json::json!({
            "type": "transport_negotiate",
            "reqId": req_id,
            "offer": offer,
        })
        .to_string();
        Ok(frame)
    }

    /// Record an offer including `client_ws.zstd/1` + pinned dict (only callable when a Z1
    /// `InboundBinaryProcessor` with `supports_zstd() == true` is installed).
    pub fn record_zstd_offer(
        &mut self,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<String, PenClientError> {
        if req_id.is_empty() || req_id.len() > 128 {
            return Err(PenClientError::Transport(
                "offer reqId must be 1..=128 bytes".into(),
            ));
        }
        if self.offered_req_id.is_some() {
            return Err(PenClientError::Transport(
                "transport already offered".into(),
            ));
        }
        let mut offer = Vec::new();
        self.offer_set_caps = include_schema_binary;
        if include_schema_binary {
            offer.push(CODEC_SCHEMA_BINARY_V1);
            offer.push(FLOW_CREDIT_WINDOW_V1);
            self.offered_caps = Some(
                Capabilities::from_tokens([CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1])
                    .map_err(|e| PenClientError::Transport(e.to_string()))?,
            );
        }
        offer.push(CLIENT_WS_ZSTD_CAP);
        offer.push(CLIENT_WS_ZSTD_DICT_CAP);
        self.offered_req_id = Some(req_id.clone());
        self.offered_zstd = true;
        self.offered_zstd_dict = true;
        let frame = serde_json::json!({
            "type": "transport_negotiate",
            "reqId": req_id,
            "offer": offer,
        })
        .to_string();
        Ok(frame)
    }

    /// Observe an inbound UTF-8 text frame synchronously BEFORE reading the next WebSocket frame.
    /// Applies any valid `transport_negotiated` grant matching `offered_req_id`.
    pub fn observe_text_grant(&mut self, text: &str) {
        let Some(ref req_id) = self.offered_req_id else {
            return;
        };
        if !text.contains("transport_negotiated") {
            return;
        }
        #[derive(serde::Deserialize)]
        struct Reply {
            #[serde(rename = "type")]
            msg_type: String,
            #[serde(rename = "reqId")]
            req_id: String,
            #[serde(default)]
            granted: Vec<String>,
            #[serde(default)]
            error: Option<String>,
            #[serde(default, rename = "dictMismatch")]
            dict_mismatch: bool,
        }
        let Ok(reply) = serde_json::from_str::<Reply>(text) else {
            return;
        };
        if reply.msg_type != "transport_negotiated" || reply.req_id != *req_id {
            return;
        }
        self.offered_req_id = None;
        if reply.error.is_some() {
            return;
        }
        // Reject any grant containing a token this socket did not offer (matches
        // `apps/mobile/src/connection/transportNegotiation.ts:124-136`).
        let mut offered_set = std::collections::HashSet::<&str>::new();
        if self.offered_caps.is_some() {
            offered_set.insert(CODEC_SCHEMA_BINARY_V1);
            offered_set.insert(FLOW_CREDIT_WINDOW_V1);
        }
        if self.offered_zstd {
            offered_set.insert(CLIENT_WS_ZSTD_CAP);
        }
        if self.offered_zstd_dict {
            offered_set.insert(CLIENT_WS_ZSTD_DICT_CAP);
        }
        if reply
            .granted
            .iter()
            .any(|t| !offered_set.contains(t.as_str()))
        {
            return;
        }
        // Validate BOTH SchemaBinary and Zstd subsets into local candidates first; only commit
        // once the entire grant is valid so a malformed combined grant never partially activates.
        let sb_tokens: Vec<&str> = reply
            .granted
            .iter()
            .map(String::as_str)
            .filter(|t| *t != CLIENT_WS_ZSTD_CAP && !t.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX))
            .collect();
        let next_sb_granted = if let Some(offer_caps) = self.offered_caps {
            let Ok(granted_caps) = Capabilities::from_tokens(sb_tokens.iter().copied()) else {
                return;
            };
            let Ok(accepted) = accept_grant(offer_caps, granted_caps) else {
                return;
            };
            accepted.binary_allowed()
        } else {
            if !sb_tokens.is_empty() {
                // Host granted SchemaBinary tokens we never offered -> refuse entire grant.
                return;
            }
            false
        };
        let granted_zstd = reply.granted.iter().any(|t| t == CLIENT_WS_ZSTD_CAP);
        let dict_tokens: Vec<&str> = reply
            .granted
            .iter()
            .map(String::as_str)
            .filter(|t| t.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX))
            .collect();
        if (granted_zstd || !dict_tokens.is_empty()) && !self.offered_zstd {
            return;
        }
        if !dict_tokens.is_empty() && !granted_zstd {
            return;
        }
        let next_zstd_mode = if !reply.dict_mismatch && granted_zstd {
            if dict_tokens.is_empty() {
                ZstdGrantMode::Raw
            } else if dict_tokens.len() == 1
                && dict_tokens[0] == CLIENT_WS_ZSTD_DICT_CAP
                && self.offered_zstd_dict
            {
                ZstdGrantMode::Dict
            } else {
                // Unrecognized or mismatched dictionary hash -> refuse combined grant atomically.
                return;
            }
        } else {
            ZstdGrantMode::Off
        };
        self.schema_binary_granted = next_sb_granted;
        self.zstd_mode = next_zstd_mode;
    }

    pub fn schema_binary_granted(&self) -> bool {
        self.schema_binary_granted
    }

    /// Takes back the outstanding offer `req_id` whose frame never left (its queue was full), so a later offer can go.
    pub fn withdraw_offer(&mut self, req_id: &str) {
        if self.offered_req_id.as_deref() == Some(req_id) {
            self.offered_req_id = None;
            self.offered_zstd = false;
            self.offered_zstd_dict = false;
            if std::mem::take(&mut self.offer_set_caps) {
                self.offered_caps = None;
            }
        }
    }

    pub fn zstd_mode(&self) -> ZstdGrantMode {
        self.zstd_mode
    }

    /// Decode an inbound binary frame under this socket's negotiated grants.
    /// Returns `(decoded_outcome, optional_s2_ack_bytes)`.
    pub fn decode_inbound_binary(
        &mut self,
        socket_id: &str,
        is_speech: bool,
        payload: &[u8],
        processor: &dyn InboundBinaryProcessor,
    ) -> (InboundBinaryOutcome, Option<Vec<u8>>) {
        if is_speech {
            return (
                InboundBinaryOutcome::PassThroughBinary(payload.to_vec()),
                None,
            );
        }
        // Z1 (`client_ws.zstd/1`): only accepted if BOTH processor supports it AND this socket was granted it!
        if payload.len() >= 2 && payload[0..2] == Z1_MAGIC {
            if self.zstd_mode == ZstdGrantMode::Off || !processor.supports_zstd() {
                return (
                    InboundBinaryOutcome::Reject {
                        close_code: close_code::UNSUPPORTED_DATA,
                        reason: "client_ws.zstd/1 was not negotiated on this socket".into(),
                    },
                    None,
                );
            }
            return (processor.process(socket_id, self.zstd_mode, payload), None);
        }
        // SchemaBinary (`GSB1`): only accepted if this socket was granted SchemaBinary.
        if self.schema_binary_granted {
            if payload.len() >= 4 && &payload[0..4] == b"GSB1" {
                match decode_sb(payload, DecodeLimits::new(false)) {
                    Ok(frame) => match frame.kind {
                        SbFrameKind::Ack => {
                            return (
                                InboundBinaryOutcome::Reject {
                                    close_code: 1002,
                                    reason: "unexpected S2 acknowledgement".into(),
                                },
                                None,
                            );
                        }
                        SbFrameKind::Data(text) => {
                            let mut ack = None;
                            if frame.stream == StreamId::VtDelta {
                                match self.s2_acks.on_frame(frame.seq, text.len()) {
                                    Ok(Some(through)) => {
                                        if let Ok(encoded) = encode_sb(
                                            &SbFrame::ack(StreamId::VtDelta, through),
                                            false,
                                        ) {
                                            ack = Some(encoded);
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        return (
                                            InboundBinaryOutcome::Reject {
                                                close_code: 1002,
                                                reason: e.to_string(),
                                            },
                                            None,
                                        );
                                    }
                                }
                            }
                            return (InboundBinaryOutcome::DecodedText(text), ack);
                        }
                    },
                    Err(e) => {
                        let code = match e {
                            crate::frame::FrameError::TooLarge(_) => close_code::MESSAGE_TOO_BIG,
                            crate::frame::FrameError::CompressionNotNegotiated => {
                                close_code::UNSUPPORTED_DATA
                            }
                            crate::frame::FrameError::NotUtf8
                            | crate::frame::FrameError::BadCompression => 1007,
                            _ => 1002,
                        };
                        return (
                            InboundBinaryOutcome::Reject {
                                close_code: code,
                                reason: e.to_string(),
                            },
                            None,
                        );
                    }
                }
            }
            return (
                InboundBinaryOutcome::Reject {
                    close_code: 1002,
                    reason: "unknown binary frame magic".into(),
                },
                None,
            );
        }
        if self.zstd_mode != ZstdGrantMode::Off {
            return (
                InboundBinaryOutcome::Reject {
                    close_code: 1002,
                    reason: "unknown binary frame magic".into(),
                },
                None,
            );
        }
        (
            InboundBinaryOutcome::Reject {
                close_code: close_code::UNSUPPORTED_DATA,
                reason: "binary frames need transport negotiation".into(),
            },
            None,
        )
    }

    pub fn encode_schema_binary_control(&self, text: String) -> Result<Vec<u8>, PenClientError> {
        if !self.schema_binary_granted {
            return Err(PenClientError::Closed {
                code: close_code::UNSUPPORTED_DATA,
                reason: "schema-binary not negotiated".into(),
            });
        }
        encode_sb(&SbFrame::data(StreamId::Control, 0, text), false)
            .map_err(|e| PenClientError::Transport(e.to_string()))
    }
}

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

struct OutboundQueueInner {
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

// ---- Quad100 MagicDNS resolver (ported from the deleted Go phone client's magicnames.go) ----

/// Parses a `<name>.<tailnet>.ts.net:<port>` MagicDNS hint into `(hostname, port)`.
pub fn parse_magicdns_hint(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    let (host, port_str) = trimmed.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if port == 0 || port.to_string() != port_str {
        return None;
    }
    let host_clean = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if !host_clean.ends_with(".ts.net")
        || host_clean.len() > 253
        || host_clean.split('.').count() < 4
    {
        return None;
    }
    if host_clean.split('.').any(|label| {
        label.is_empty()
            || label.starts_with('-')
            || label.ends_with('-')
            || label.len() > 63
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return None;
    }
    Some((host_clean, port))
}

fn build_dns_query(tx_id: u16, host: &str, qtype: u16) -> Option<Vec<u8>> {
    let mut pkt = Vec::with_capacity(64);
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes()); // standard recursive query
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0); // root label
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
    Some(pkt)
}

// Return the expanded wire name and advance past the encoded name only. Restrict
// compression pointers to earlier data and bound both traversal and expanded size.
fn dns_name(pkt: &[u8], off: &mut usize) -> Option<Vec<u8>> {
    let mut pos = *off;
    let mut end = None;
    let mut name = Vec::new();
    for _ in 0..=255 {
        let len = usize::from(*pkt.get(pos)?);
        if len & 0xc0 == 0xc0 {
            let target = ((len & 63) << 8) | usize::from(*pkt.get(pos + 1)?);
            if !(12..pos).contains(&target) {
                return None;
            }
            end.get_or_insert(pos + 2);
            pos = target;
            continue;
        }
        if len > 63 || name.len() + len + 1 > 255 {
            return None;
        }
        name.extend_from_slice(pkt.get(pos..pos + 1 + len)?);
        pos += 1 + len;
        if len == 0 {
            *off = end.unwrap_or(pos);
            return Some(name);
        }
    }
    None
}

fn dns_question_end(pkt: &[u8], query: &[u8]) -> Option<usize> {
    if pkt.len() < 12 || pkt[..2] != query[..2] || pkt[2] & 0xf8 != 0x80 || pkt[4..6] != [0, 1] {
        return None;
    }
    let mut off = 12;
    let name = dns_name(pkt, &mut off)?;
    let split = query.len() - 4;
    if !name.eq_ignore_ascii_case(&query[12..split]) || pkt.get(off..off + 4)? != &query[split..] {
        return None;
    }
    Some(off + 4)
}

#[derive(Debug, PartialEq, Eq)]
enum DnsAnswer {
    Addresses(Vec<IpAddr>),
    OutsideTailnet,
}

fn parse_dns_response_ips(pkt: &[u8], query: &[u8]) -> Option<DnsAnswer> {
    let mut off = dns_question_end(pkt, query)?;
    if pkt[2] & 2 != 0 || pkt[3] & 15 != 0 {
        return None;
    }
    let mut ips = Vec::new();
    let mut class_mismatch = false;
    let split = query.len() - 4;
    for _ in 0..u16::from_be_bytes([pkt[6], pkt[7]]) {
        let owner = dns_name(pkt, &mut off)?;
        let hdr = pkt.get(off..off + 10)?;
        off += 10;
        let len = usize::from(u16::from_be_bytes([hdr[8], hdr[9]]));
        let data = pkt.get(off..off + len)?;
        off += len;
        let ip = match u16::from_be_bytes([hdr[0], hdr[1]]) {
            1 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(data).ok()?)),
            28 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(data).ok()?)),
            _ => continue,
        };
        // Even an unrelated address poisons the whole result if outside the tailnet.
        if !crate::pen::pathrace::is_tailscale_ip(ip) {
            return Some(DnsAnswer::OutsideTailnet);
        }
        if hdr[2..4] != [0, 1] {
            class_mismatch = true;
            continue;
        }
        if owner.eq_ignore_ascii_case(&query[12..split]) && hdr[..2] == query[split..split + 2] {
            ips.push(ip);
        }
    }
    if class_mismatch {
        return None;
    }
    Some(DnsAnswer::Addresses(ips))
}

async fn query_dns_once(server: SocketAddr, host: &str, qtype: u16) -> Option<DnsAnswer> {
    let mut id = [0; 2];
    crate::pen::identity::fill_random(&mut id).ok()?;
    let query = build_dns_query(u16::from_be_bytes(id), host, qtype)?;
    let bind_addr = if server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(bind_addr).await.ok()?;
    sock.connect(server).await.ok()?;
    sock.send(&query).await.ok()?;
    let mut buf = vec![0u8; 65535];
    let n = sock.recv(&mut buf).await.ok()?;
    buf.truncate(n);
    dns_question_end(&buf, &query)?;
    if buf[2] & 2 != 0 {
        // Retry only a matching truncated response, over TCP to the same Quad100 endpoint.
        let mut tcp = TcpStream::connect(server).await.ok()?;
        tcp.write_u16(u16::try_from(query.len()).ok()?).await.ok()?;
        tcp.write_all(&query).await.ok()?;
        let len = tcp.read_u16().await.ok()?;
        buf.resize(usize::from(len), 0);
        tcp.read_exact(&mut buf).await.ok()?;
    }
    parse_dns_response_ips(&buf, &query)
}

/// Resolves a MagicDNS hostname exclusively against `dns_server` (`100.100.100.100:53` in
/// production) and validates EVERY returned IP with `validate_magicdns_answer`. If ANY IP falls
/// outside Tailscale `100.64.0.0/10` or `fd7a:115c:a1e0::/48`, the entire answer is rejected.
pub async fn resolve_magicdns_quad100(
    host: &str,
    dns_server: SocketAddr,
    timeout: Duration,
) -> Option<Vec<IpAddr>> {
    // A missing family (including a silent resolver) cannot erase its sibling.
    // A concrete non-tailnet address still invalidates the entire answer.
    let deadline = tokio::time::Instant::now() + timeout;
    let query = |kind| tokio::time::timeout_at(deadline, query_dns_once(dns_server, host, kind));
    let (v4, v6) = tokio::join!(query(1), query(28));
    let mut ips = Vec::new();
    for answer in [v4, v6].into_iter().filter_map(|a| a.ok().flatten()) {
        match answer {
            DnsAnswer::Addresses(family) => ips.extend(family),
            DnsAnswer::OutsideTailnet => return None,
        }
    }
    validate_magicdns_answer(&ips)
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

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use tokio::net::TcpListener;

    // Exercise the production WSS dial with a one-use test certificate. The
    // positive case ensures the rejection cases are not just a broken server.
    #[tokio::test]
    async fn relay_tls_requires_trust_and_a_matching_host() {
        use tokio_rustls::{TlsAcceptor, rustls};
        for (name, trust, accept) in [
            ("127.0.0.1", true, true),
            ("127.0.0.1", false, false),
            ("wrong.invalid", true, false),
        ] {
            let keys =
                rcgen::generate_simple_self_signed(vec![name.to_owned()]).expect("certificate");
            let cert = keys.cert.der().clone();
            #[allow(deprecated)]
            // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let server = rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .expect("versions")
                .with_no_client_auth()
                .with_single_cert(
                    vec![cert.clone()],
                    rustls::pki_types::PrivatePkcs8KeyDer::from(keys.signing_key.serialize_der())
                        .into(),
                )
                .expect("server config");
            let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
            let url = format!(
                "wss://{}/v1/client/test",
                listener.local_addr().expect("addr")
            );
            let serve = async {
                let (socket, _) = listener.accept().await.expect("accept");
                if let Ok(tls) = TlsAcceptor::from(Arc::new(server)).accept(socket).await {
                    let _ = tokio_tungstenite::accept_async(tls).await;
                }
            };
            let connector = if !trust {
                relay_connector().expect("production TLS")
            } else {
                #[cfg(target_vendor = "apple")]
                {
                    let mut builder = apple_tls_builder();
                    builder.add_root_certificate(
                        native_tls::Certificate::from_der(cert.as_ref()).expect("test root"),
                    );
                    Connector::NativeTls(builder.build().expect("test TLS"))
                }
                #[cfg(not(target_vendor = "apple"))]
                {
                    let mut roots = rustls::RootCertStore::empty();
                    roots.add(cert).expect("test root");
                    Connector::Rustls(rustls_config(roots).expect("test TLS"))
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
                tokio::join!(dial_outer_ws(&url, false, connector), serve)
            })
            .await
            .expect("bounded loopback TLS");
            assert_eq!(
                result.is_ok(),
                accept,
                "name={name}, trusted={trust}, error={:?}",
                result.err()
            );
        }
    }

    async fn loopback_pair(bind: &str) -> (OuterLink, WebSocketStream<TcpStream>) {
        let listener = TcpListener::bind(bind).await.expect("loopback");
        let url = direct_ws_url(listener.local_addr().expect("listen address"), "node");
        let (link, peer) = tokio::join!(
            async {
                dial_outer_ws(&url, true, relay_connector().expect("tls"))
                    .await
                    .expect("direct ws")
            },
            async {
                tokio_tungstenite::accept_async(listener.accept().await.expect("accept").0)
                    .await
                    .expect("server ws")
            }
        );
        (link, peer)
    }

    #[tokio::test]
    async fn ipv6_direct_uses_a_literal_socket_address() {
        let (link, _) = loopback_pair("[::1]:0").await;
        assert!(link.is_direct());
    }

    #[tokio::test]
    async fn dropping_outer_link_stops_both_halves_even_when_peer_stays_alive() {
        let (link, mut peer) = loopback_pair("127.0.0.1:0").await;
        peer.send(WsMessage::Text("ping".into()))
            .await
            .expect("ping");
        assert_eq!(
            peer.next().await.expect("reply").expect("pong"),
            WsMessage::Text("pong".into())
        );
        drop(link);
        let next = tokio::time::timeout(Duration::from_secs(1), peer.next())
            .await
            .expect("orphan outer socket");
        assert!(matches!(
            next,
            None | Some(Err(_)) | Some(Ok(WsMessage::Close(_)))
        ));
    }

    #[tokio::test]
    async fn terminal_error_preempts_queued_data() {
        let q = BoundedOutboundQueue::new();
        q.try_push(OutboundWsFrame::Text("stale".into()))
            .expect("queue");
        q.try_push(OutboundWsFrame::Close {
            code: 1003,
            reason: "protocol".into(),
        })
        .expect("close");
        assert!(matches!(
            q.pop().await,
            Some(OutboundWsFrame::Close { code: 1003, .. })
        ));
        assert_eq!(q.queued_bytes(), 0);
        assert!(q.pop().await.is_none());
    }

    async fn dns_case(fault: &str) -> Option<Vec<IpAddr>> {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("udp");
        let addr = sock.local_addr().expect("dns");
        let serve = async {
            let mut packet = [0; 512];
            for _ in 0..2 {
                let (n, peer) = sock.recv_from(&mut packet).await.expect("query");
                let mut answer = packet[..n].to_vec();
                answer[2] = 0x81;
                if packet[n - 3] == 1 {
                    answer[7] = 1;
                    match fault {
                        "v6-only" => answer[3] = 2,
                        "question" => answer[13] = b'x',
                        "type" => answer[n - 3] = 28,
                        "class" => answer[n - 1] = 2,
                        "truncated" => answer[2] |= 2,
                        _ => {}
                    }
                    if fault == "owner" {
                        answer.extend_from_slice(b"\x05other\xc0\x0c");
                    } else {
                        answer.extend_from_slice(&[0xc0, 12]);
                    }
                    answer.extend_from_slice(&[0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 100, 64, 1, 9]);
                } else if fault == "family" {
                    answer[3] = 2;
                } else if fault == "silent" {
                    continue;
                } else if matches!(fault, "v6-only" | "outside") {
                    answer[7] = 1;
                    answer.extend_from_slice(&[0xc0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
                    let ip = if fault == "outside" {
                        Ipv6Addr::LOCALHOST
                    } else {
                        Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1)
                    };
                    answer.extend_from_slice(&ip.octets());
                }
                sock.send_to(&answer, peer).await.expect("answer");
            }
        };
        let (_, ips) = tokio::join!(
            serve,
            resolve_magicdns_quad100("mac.tail.ts.net", addr, Duration::from_secs(1))
        );
        ips
    }

    #[tokio::test]
    async fn dns_binds_question_owner_and_both_families() {
        for case in ["valid", "family", "silent"] {
            assert_eq!(
                dns_case(case).await,
                Some(vec![IpAddr::V4(Ipv4Addr::new(100, 64, 1, 9))]),
                "{case}"
            );
        }
        assert_eq!(
            dns_case("v6-only").await,
            Some(vec![IpAddr::V6(Ipv6Addr::new(
                0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 1
            ))])
        );
        let mut accepted = Vec::new();
        for case in ["question", "type", "class", "owner", "truncated", "outside"] {
            if dns_case(case).await.is_some() {
                accepted.push(case);
            }
        }
        assert!(accepted.is_empty(), "accepted {accepted:?}");
    }

    #[tokio::test]
    async fn truncated_udp_retries_the_same_question_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("tcp");
        let server = listener.local_addr().expect("local");
        let udp = UdpSocket::bind(server).await.expect("udp");
        let serve = async {
            let mut query = [0; 512];
            let (n, peer) = udp.recv_from(&mut query).await.expect("udp query");
            let mut truncated = query[..n].to_vec();
            truncated[2] = 0x83;
            udp.send_to(&truncated, peer)
                .await
                .expect("truncated response");
            let (mut conn, _) = listener.accept().await.expect("tcp fallback");
            assert_eq!(usize::from(conn.read_u16().await.expect("length")), n);
            let mut answer = vec![0; n];
            conn.read_exact(&mut answer).await.expect("tcp query");
            assert_eq!(answer, query[..n]);
            answer[2] = 0x81;
            answer[7] = 1;
            answer.extend_from_slice(&[0xc0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
            let ip = "fd7a:115c:a1e0::1".parse::<Ipv6Addr>().expect("v6");
            answer.extend_from_slice(&ip.octets());
            conn.write_u16(answer.len() as u16).await.expect("length");
            conn.write_all(&answer).await.expect("tcp answer");
            ip
        };
        let (ip, res) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(serve, query_dns_once(server, "node.tail.ts.net", 28))
        })
        .await
        .expect("TCP retry");
        assert_eq!(res, Some(DnsAnswer::Addresses(vec![IpAddr::V6(ip)])));
    }

    #[tokio::test(start_paused = true)]
    async fn staggered_links_ping_on_the_same_grid() {
        let anchor = tokio::time::Instant::now();
        let mut first = outer_ping_interval(anchor);
        tokio::time::advance(PING_INTERVAL / 3).await;
        let mut second = outer_ping_interval(anchor);
        for period in 1..=10 {
            let expected = anchor + PING_INTERVAL * period;
            assert_eq!(first.tick().await, expected);
            assert_eq!(second.tick().await, expected);
        }
    }

    #[test]
    fn a_relay_4429_reads_as_gos_busy_answer_and_keeps_no_relay_text() {
        let err = relay_close_error(close_code::CAPS);
        assert_eq!(err.close_code(), Some(close_code::CAPS));
        assert!(err.to_string().contains("the node is busy (4429)"), "{err}");
        let tunnel = relay_conn_error(&TunnelError::Closed(close_code::CAPS));
        assert_eq!(tunnel.to_string(), err.to_string());
        assert!(matches!(
            relay_conn_error(&TunnelError::Closed(close_code::OFFLINE)),
            PenClientError::Offline
        ));
    }

    /// A dial cancelled while its confirmation is still awaited (its receiver alive): the socket writer reads the dial's
    /// own gate and writes nothing (Go checks the dial's context right before the write).
    #[tokio::test]
    async fn a_relay_leg_writes_no_record_of_a_dial_whose_gate_closed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut seen) = mpsc::unbounded_channel::<Option<Vec<u8>>>();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            while let Some(Ok(m)) = ws.next().await {
                if let WsMessage::Binary(b) = m {
                    let _ = tx.send(Some(b.to_vec()));
                }
            }
            let _ = tx.send(None);
        });
        let conn = Tunnels::default()
            .socket(&format!("http://{addr}"), "n", false, &Cancel::new())
            .await
            .expect("socket");
        let mut link = OuterLink::from_relay_conn(RelayConn::Socket(conn));
        let canceled = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&canceled);
        link.dial_gate = Some(Arc::new(move || !flag.load(Ordering::Acquire)));
        assert!(
            link.send_binary_flushed(vec![1]).await.is_err(),
            "not written"
        );
        drop(link);
        assert_eq!(
            seen.recv().await.unwrap(),
            None,
            "the relay saw no record before the close"
        );
    }

    #[test]
    fn a_relay_legs_write_gate_closes_when_its_dial_stops_waiting() {
        let (tx, rx) = oneshot::channel::<Result<(), PenClientError>>();
        let ack = Arc::new(std::sync::Mutex::new(Some(tx)));
        let gate = ack_gate(&ack);
        assert!(gate(), "the dial waits");
        drop(rx);
        assert!(
            !gate(),
            "the dial was dropped: the socket writer must not write"
        );
        let (tx, _rx) = oneshot::channel::<Result<(), PenClientError>>();
        let ack = Arc::new(std::sync::Mutex::new(Some(tx)));
        let gate = ack_gate(&ack);
        ack.lock().unwrap().take();
        assert!(!gate(), "answered already");
    }

    #[test]
    fn a_withdrawn_zstd_offer_can_be_made_again() {
        let mut neg = SocketNegotiationState::default();
        neg.record_zstd_offer("a".into(), false).unwrap();
        assert!(
            neg.record_zstd_offer("b".into(), false).is_err(),
            "one offer at a time"
        );
        neg.withdraw_offer("other");
        assert!(
            neg.record_zstd_offer("b".into(), false).is_err(),
            "only its own id withdraws it"
        );
        neg.withdraw_offer("a");
        neg.record_zstd_offer("b".into(), false).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_confirmation_is_bounded_and_cancelable() {
        for cancel_now in [false, true] {
            let (tx, mut writes) = mpsc::channel(1);
            let link = OuterLink {
                _workers: JoinSet::new(),
                rx: LinkRx::Ws(mpsc::channel(1).1),
                tx,
                queue_cap: Arc::new(AtomicUsize::new(0)),
                queued_bytes: Arc::new(AtomicUsize::new(0)),
                writer_close_code: Arc::new(AtomicU16::new(0)),
                relay_limit: None,
                dial_gate: None,
                is_direct: true,
            };
            let cancel = Notify::new();
            let flag = AtomicBool::new(false);
            let mut write = None;
            let (result, ()) = tokio::join!(
                bounded_dial(
                    tokio::time::Instant::now() + Duration::from_secs(5),
                    &cancel,
                    &flag,
                    async move { link.send_binary_flushed(vec![1]).await }
                ),
                async {
                    write = writes.recv().await;
                    if cancel_now {
                        flag.store(true, Ordering::Release);
                        cancel.notify_waiters();
                    }
                }
            );
            assert!(matches!(
                write,
                Some(OuterWrite::Binary { ack: Some(_), .. })
            ));
            assert!(matches!(
                (cancel_now, result),
                (true, Err(PenClientError::Canceled)) | (false, Err(PenClientError::Timeout))
            ));
            assert!(writes.is_closed());
        }
    }

    #[test]
    fn address_record_is_atomic_and_bounded() {
        let good = b"{\"v\":1,\"addrs\":[\"10.0.0.1:98\"]}\n";
        assert_eq!(
            decode_address_answer(good, false).expect("answer").0,
            ["10.0.0.1:98"]
        );
        assert!(decode_address_answer(&good[..good.len() - 1], false).is_none());
        assert!(decode_address_answer(&[b'x'; 1025], false).is_none());
        for bad in [
            "10.0.0.1:98",
            "10.0.0.2:0",
            "[::ffff:10.0.0.2]:80",
            "not an address",
        ] {
            let s = format!("{{\"v\":1,\"addrs\":[\"10.0.0.1:98\",\"{bad}\"]}}\n");
            assert!(decode_address_answer(s.as_bytes(), false).is_none());
        }
    }

    #[tokio::test]
    async fn abandoned_upgrade_closes_a_peer_that_ignores_fin() {
        use crate::pen::noise::CipherState;
        let (link, mut peer) = loopback_pair("127.0.0.1:0").await;
        let session = NoiseSession {
            send: CipherState::new([1; 32], 0, 65536),
            recv: CipherState::new([2; 32], 0, 65536),
            handshake_hash: [0; 32],
            remote_static: [0; 32],
            kind: crate::pen::noise::KIND_SESSION,
            hybrid: false,
            rekey_interval: 65536,
        };
        let (io, _closed) = splice_pen_stream(link, session);
        let cancel = Notify::new();
        let flag = AtomicBool::new(false);
        let (res, ()) = tokio::join!(
            upgrade_inner_websocket_with_cancel(
                io,
                "node",
                "/ws",
                Duration::from_millis(100),
                &cancel,
                &flag
            ),
            async {
                tokio::time::timeout(Duration::from_secs(2), async {
                    while let Some(Ok(frame)) = peer.next().await {
                        if frame.is_close() {
                            return;
                        }
                        if frame.is_binary() {
                            let _ = peer.send(WsMessage::Text("ping".into())).await;
                        }
                    }
                })
                .await
                .expect("splice leaked after upgrade timeout");
            }
        );
        assert!(matches!(res, Err(PenClientError::Timeout)));
    }

    #[tokio::test]
    async fn outbound_queue_absorbs_20_host_burst_and_enforces_strict_bounds() {
        let q = BoundedOutboundQueue::new();
        // Realistic 20/21-machine hub burst: 8 subscribe_* + 120 mark_read + 64 S2 ACKs + 16 pings = 208 frames.
        for i in 0..8 {
            q.try_push(OutboundWsFrame::Text(format!(
                r#"{{"type":"subscribe","topic":"t{i}"}}"#
            )))
            .expect("subscribe burst must not hit backpressure");
        }
        for i in 0..120 {
            q.try_push(OutboundWsFrame::Text(format!(
                r#"{{"type":"rpc","method":"mark_read","threadId":"thr_{i}","seq":{i}}}"#
            )))
            .unwrap_or_else(|e| panic!("mark_read #{i} hit unexpected backpressure: {e}"));
        }
        for i in 0..64u8 {
            q.try_push(OutboundWsFrame::Binary(vec![b'G', b'S', b'B', b'1', i]))
                .unwrap_or_else(|e| panic!("s2 ack #{i} hit unexpected backpressure: {e}"));
        }
        for i in 0..16 {
            q.try_push(OutboundWsFrame::Text(format!(
                r#"{{"type":"ping","id":{i}}}"#
            )))
            .unwrap_or_else(|e| panic!("ping #{i} hit unexpected backpressure: {e}"));
        }
        assert_eq!(q.queued_frames(), 208);

        // Fill up to the exact frame ceiling and verify strict bounded enforcement (no unbounded growth).
        let remaining = MAX_OUTBOUND_QUEUE_FRAMES - 208;
        for i in 0..remaining {
            q.try_push(OutboundWsFrame::Text(format!("pad-{i}")))
                .expect("within frame cap");
        }
        assert_eq!(q.queued_frames(), MAX_OUTBOUND_QUEUE_FRAMES);
        assert!(matches!(
            q.try_push(OutboundWsFrame::Text("overflow".into())),
            Err(PenClientError::Backpressure)
        ));

        // Drain FIFO and verify accounting returns cleanly to zero.
        for _ in 0..MAX_OUTBOUND_QUEUE_FRAMES {
            assert!(q.pop().await.is_some());
        }
        assert_eq!(q.queued_frames(), 0);
        assert_eq!(q.queued_bytes(), 0);

        // Strict aggregate byte cap (8 MiB) must still reject once exceeded.
        let one_mib = vec![b'x'; 1024 * 1024];
        for _ in 0..8 {
            q.try_push(OutboundWsFrame::Binary(one_mib.clone()))
                .expect("within 8 MiB byte cap");
        }
        assert_eq!(q.queued_bytes(), MAX_OUTBOUND_QUEUE_BYTES);
        assert!(matches!(
            q.try_push(OutboundWsFrame::Text("a".into())),
            Err(PenClientError::Backpressure)
        ));
    }

    #[tokio::test]
    async fn splice_pen_stream_credit_does_not_deadlock_when_outbound_data_fills() {
        use crate::pen::noise::CipherState;

        let (in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(16);
        // Tiny outer tx (capacity 1) that is NOT drained yet -> stalls encrypt_task and fills send_rec_rx.
        let (out_tx, mut out_rx) = mpsc::channel::<OuterWrite>(1);
        let link = OuterLink {
            _workers: JoinSet::new(),
            rx: LinkRx::Ws(in_rx),
            tx: out_tx,
            queue_cap: Arc::new(AtomicUsize::new(POST_CONFIRM_RECV_QUEUE_BYTES)),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            writer_close_code: Arc::new(AtomicU16::new(0)),
            relay_limit: None,
            dial_gate: None,
            is_direct: true,
        };
        let session = NoiseSession {
            send: CipherState::new([11; 32], 0, 65536),
            recv: CipherState::new([22; 32], 0, 65536),
            handshake_hash: [0; 32],
            remote_static: [0; 32],
            kind: crate::pen::noise::KIND_SESSION,
            hybrid: false,
            rekey_interval: 65536,
        };
        let mut peer_send = CipherState::new([22; 32], 0, 65536);
        let mut peer_recv = CipherState::new([11; 32], 0, 65536);

        let (mut io, _close_rx) = splice_pen_stream(link, session);

        // Saturate encrypt_task + send_rec_rx with many small outbound writes while outer link is stalled.
        for _ in 0..200 {
            io.write_all(b"x").await.expect("write small frame");
            tokio::task::yield_now().await;
        }

        // Now deliver 64 KiB inbound DATA (triggers CREDIT_EVERY=64 KiB outbound CREDIT)
        // followed by a second DATA record. Even though outbound DATA is stalled, reader_task must
        // NOT block on the full outbound DATA channel and must deliver the second inbound record.
        let chunk1 = vec![b'A'; 32 * 1024];
        let chunk2 = vec![b'B'; 32 * 1024];
        let tail = b"after-credit".to_vec();
        for payload in [&chunk1, &chunk2, &tail] {
            let pt = StreamRecord::Data(payload.clone())
                .encode()
                .expect("encode");
            let ct = peer_send.encrypt_record(&pt).expect("encrypt");
            in_tx.send(Ok(ct)).await.expect("send inbound");
        }

        let mut got = vec![0u8; chunk1.len() + chunk2.len() + tail.len()];
        tokio::time::timeout(Duration::from_secs(2), io.read_exact(&mut got))
            .await
            .expect("reader_task deadlocked behind stalled outbound DATA")
            .expect("read inbound payload");
        assert_eq!(&got[chunk1.len() + chunk2.len()..], tail.as_slice());

        // Once the outer link resumes draining, CREDIT must be emitted promptly (not stuck behind all DATA).
        let mut saw_credit = false;
        for _ in 0..4 {
            let Some(OuterWrite::Binary { data, .. }) =
                tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
                    .await
                    .expect("outer write")
            else {
                break;
            };
            let pt = peer_recv.decrypt_record(&data).expect("decrypt");
            if let Ok(StreamRecord::Credit(n)) = StreamRecord::decode(&pt) {
                assert_eq!(n, 64 * 1024);
                saw_credit = true;
                break;
            }
        }
        assert!(
            saw_credit,
            "coalesced CREDIT should preempt queued outbound DATA once outer link drains"
        );
    }

    #[tokio::test]
    async fn wedged_outer_ws_sink_trips_write_timeout_and_closes_reader() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = direct_ws_url(listener.local_addr().expect("addr"), "node");
        let (accepted_tx, accepted_rx) = oneshot::channel::<WebSocketStream<TcpStream>>();
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.expect("accept");
            let ws = tokio_tungstenite::accept_async(tcp)
                .await
                .expect("server ws");
            // Intentionally keep the peer socket open without ever reading from it so TCP
            // backpressure wedges the client's outer WebSocket sink.
            let _ = accepted_tx.send(ws);
        });

        let mut link = dial_outer_ws_with_write_timeout(
            &url,
            true,
            relay_connector().expect("tls"),
            Duration::from_millis(120),
        )
        .await
        .expect("direct dial");
        let _held_peer = accepted_rx.await.expect("server accepted");

        // Flood 64 KiB records until the OS loopback TCP buffer saturates and the writer trips its
        // write timeout (far before the 60s inbound silence watchdog).
        let payload = vec![b'z'; 64 * 1024];
        let mut send_err = None;
        for _ in 0..512 {
            match tokio::time::timeout(Duration::from_secs(2), link.send_binary(payload.clone()))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    send_err = Some(e);
                    break;
                }
                Err(_) => break,
            }
        }
        // Reader MUST wake immediately with PenClientError::Timeout (4408) instead of hanging 60s.
        let recv_res = tokio::time::timeout(Duration::from_secs(3), link.recv_binary())
            .await
            .expect("reader hung behind wedged outer writer");
        assert!(
            matches!(recv_res, Err(PenClientError::Timeout)),
            "expected Timeout (4408), got {recv_res:?} (send_err={send_err:?})"
        );
        if let Some(err) = send_err {
            assert!(
                matches!(err, PenClientError::Timeout),
                "expected send_binary to surface Timeout after writer timeout, got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn wedged_inner_ws_sink_trips_write_timeout_and_releases_queue() {
        struct WedgedSink;
        impl futures_util::Sink<WsMessage> for WedgedSink {
            type Error = tokio_tungstenite::tungstenite::Error;
            fn poll_ready(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
            fn start_send(self: Pin<&mut Self>, _item: WsMessage) -> Result<(), Self::Error> {
                Ok(())
            }
            fn poll_flush(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
            fn poll_close(
                self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
            ) -> Poll<Result<(), Self::Error>> {
                Poll::Pending
            }
        }

        let q = Arc::new(BoundedOutboundQueue::new());
        q.try_push(OutboundWsFrame::Text(r#"{"type":"mark_read"}"#.into()))
            .expect("enqueue");
        let frame = q.pop().await.expect("popped frame");
        let OutboundWsFrame::Text(text) = frame else {
            panic!("expected text frame");
        };
        let mut sink = WedgedSink;
        let err = send_inner_ws_message(
            &mut sink,
            WsMessage::Text(text.into()),
            Duration::from_millis(50),
        )
        .await
        .expect_err("wedged sink must time out");
        assert!(err.to_string().contains("ws write timed out"), "{err}");

        // Verify close_now() cleanly wakes a concurrent pop() with zero lost wakeups.
        let q_wait = Arc::clone(&q);
        let waiter = tokio::spawn(async move { q_wait.pop().await });
        tokio::task::yield_now().await;
        q.close_now();
        let popped = tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("close_now must wake pop without lost wakeup")
            .expect("join");
        assert!(popped.is_none());
        assert!(matches!(
            q.try_push(OutboundWsFrame::Text("after-close".into())),
            Err(PenClientError::Closed { .. })
        ));
    }

    #[tokio::test]
    async fn splice_pen_stream_propagates_outer_writer_timeout_code_4408() {
        use crate::pen::noise::CipherState;

        // Keep `in_tx` alive (reader has not errored yet) while dropping `out_rx` after recording
        // `close_code::TIMEOUT` on `writer_close_code`, matching the race where `encrypt_task`
        // observes writer teardown ahead of `reader_task`.
        let (_in_tx, in_rx) = mpsc::channel::<Result<Vec<u8>, PenClientError>>(1);
        let (out_tx, out_rx) = mpsc::channel::<OuterWrite>(1);
        drop(out_rx);
        let link = OuterLink {
            _workers: JoinSet::new(),
            rx: LinkRx::Ws(in_rx),
            tx: out_tx,
            queue_cap: Arc::new(AtomicUsize::new(POST_CONFIRM_RECV_QUEUE_BYTES)),
            queued_bytes: Arc::new(AtomicUsize::new(0)),
            writer_close_code: Arc::new(AtomicU16::new(close_code::TIMEOUT)),
            relay_limit: None,
            dial_gate: None,
            is_direct: true,
        };
        let session = NoiseSession {
            send: CipherState::new([3; 32], 0, 65536),
            recv: CipherState::new([4; 32], 0, 65536),
            handshake_hash: [0; 32],
            remote_static: [0; 32],
            kind: crate::pen::noise::KIND_SESSION,
            hybrid: false,
            rekey_interval: 65536,
        };
        let (mut io, close_rx) = splice_pen_stream(link, session);
        io.write_all(b"trigger-encrypt").await.expect("write");
        let code = tokio::time::timeout(Duration::from_secs(2), close_rx)
            .await
            .expect("splice must exit promptly on outer writer timeout")
            .expect("close code channel");
        assert_eq!(code, Some(close_code::TIMEOUT));
    }

    #[test]
    fn granted_vt_frames_are_acknowledged_once_per_window() {
        let mut neg = SocketNegotiationState::default();
        neg.record_schema_binary_offer("req".into()).expect("offer");
        neg.observe_text_grant(
            r#"{"type":"transport_negotiated","reqId":"req","granted":["codec/schema-binary-v1","flow/credit-window-v1"]}"#,
        );
        assert!(neg.schema_binary_granted());
        let mut acks = Vec::new();
        for seq in 0..8 {
            let bytes =
                encode_sb(&SbFrame::data(StreamId::VtDelta, seq, "{}"), false).expect("frame");
            let (outcome, ack) =
                neg.decode_inbound_binary("s", false, &bytes, &PassThroughBinaryProcessor);
            assert!(matches!(outcome, InboundBinaryOutcome::DecodedText(text) if text == "{}"));
            if let Some(ack) = ack {
                acks.push(decode_sb(&ack, DecodeLimits::new(false)).expect("ack").seq);
            }
        }
        assert_eq!(acks, [3, 7]);
    }
}
