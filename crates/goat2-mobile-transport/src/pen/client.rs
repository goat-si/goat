//! Async mobile Pen 2 WebSocket client (`PenClientSocket`):
//!
//! Layers (matching Go `pen/mobile` + `apps/mobile/modules/goat-pen/go/socket.go`):
//! 1. Outer WebSocket transport to relay (`wss://.../v1/client/<nodeId>?channel=control`, using an
//!    explicit `ring`-backed `rustls::ClientConfig` with WebPKI roots) or direct listener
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
use crate::pen::noise::{
    InitiatorHandshake, KIND_SESSION, NoiseError, NoiseSession, PqMode, SessionPayload,
};
use crate::pen::pathrace::{
    CandidateKind, DirectAddrCache, RaceCandidate, RelayWinnerCache, direct_head_start,
    direct_ws_url, fallback_head_start, is_node_refusal_code, plan_candidates, primary_head_start,
    validate_direct_socket_addr, validate_magicdns_answer,
};
use crate::pen::stream::{MAX_STREAM_DATA, PenStreamState, StreamRecord};
use crate::pen::wire::{
    ChannelTag, DIAL_RACE_TIMEOUT, HANDSHAKE_TIMEOUT, INBOUND_SILENCE_WATCHDOG, MAX_RELAY_MESSAGE,
    PING_INTERVAL, POST_CONFIRM_RECV_QUEUE_BYTES, PRE_CONFIRM_RECV_QUEUE_BYTES, RelayAckTracker,
    allowed_relays, close_code, effective_relay_close_code, fallback_relays_for, is_control_stream,
    websocket_url,
};
use futures_util::{SinkExt, StreamExt};
use rustls::RootCertStore;
use rustls::crypto::ring::default_provider as ring_crypto_provider;
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{Mutex, Notify, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode as WsCloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame as WsCloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream, client_async_with_config};

pub const MAX_WS_FRAME_BYTES: usize = MAX_DECODED_BYTES; // 8 MiB
pub const MAX_OUTBOUND_QUEUE_FRAMES: usize = 64;
pub const MAX_OUTBOUND_QUEUE_BYTES: usize = 8 * 1024 * 1024;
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

    fn process(
        &self,
        socket_id: &str,
        mode: ZstdGrantMode,
        payload: &[u8],
    ) -> InboundBinaryOutcome;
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

/// Build an explicit `ring`-backed `rustls::ClientConfig` with WebPKI root certificates
/// (never relying on an implicit process-global default provider).
pub fn build_rustls_client_config() -> Result<Arc<rustls::ClientConfig>, PenClientError> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(ring_crypto_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| PenClientError::Transport(format!("rustls versions: {e}")))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

// ---- Outer relay/direct WebSocket link ----

pub struct OuterLink {
    rx: mpsc::Receiver<Result<Vec<u8>, PenClientError>>,
    tx: mpsc::Sender<OuterWrite>,
    queue_cap: Arc<AtomicUsize>,
    queued_bytes: Arc<AtomicUsize>,
    is_direct: bool,
}

enum OuterWrite {
    Binary {
        data: Vec<u8>,
        ack: Option<oneshot::Sender<Result<(), PenClientError>>>,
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
    }

    async fn send_binary(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        self.tx
            .send(OuterWrite::Binary { data, ack: None })
            .await
            .map_err(|_| PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link closed".into(),
            })
    }

    /// Sends one binary record and awaits the actual outer WebSocket write/flush completion
    /// (`pen/internal/relay/socket.go:576-586`), so PathRace confirmation only succeeds after the
    /// network write completes.
    async fn send_binary_flushed(&self, data: Vec<u8>) -> Result<(), PenClientError> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.tx
            .send(OuterWrite::Binary {
                data,
                ack: Some(ack_tx),
            })
            .await
            .map_err(|_| PenClientError::Closed {
                code: close_code::ABNORMAL,
                reason: "outer link closed".into(),
            })?;
        ack_rx.await.map_err(|_| PenClientError::Closed {
            code: close_code::ABNORMAL,
            reason: "outer link writer ended".into(),
        })?
    }

    async fn recv_binary(&mut self) -> Result<Vec<u8>, PenClientError> {
        match self.rx.recv().await {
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

    async fn close(&self, code: u16) {
        let _ = self.tx.send(OuterWrite::Close(code)).await;
    }
}

async fn dial_outer_ws(
    url: &str,
    is_direct: bool,
    tls_config: Arc<rustls::ClientConfig>,
) -> Result<OuterLink, PenClientError> {
    let req = url
        .into_client_request()
        .map_err(|e| PenClientError::Transport(format!("invalid ws url: {e}")))?;

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_RELAY_MESSAGE);
    ws_cfg.max_frame_size = Some(MAX_RELAY_MESSAGE);

    let ws: WebSocketStream<MaybeTlsStream<TcpStream>> = if url.starts_with("wss://") {
        let connector = Connector::Rustls(tls_config);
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
        let host = parsed
            .host_str()
            .ok_or_else(|| PenClientError::Transport("missing host".into()))?;
        let port = parsed.port().unwrap_or(80);
        let tcp = TcpStream::connect((host, port))
            .await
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
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<WsMessage>(32);

    let queue_cap = Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES));
    let queued_bytes = Arc::new(AtomicUsize::new(0));
    let queue_cap_r = Arc::clone(&queue_cap);
    let queued_bytes_r = Arc::clone(&queued_bytes);
    let out_tx_r = out_tx.clone();

    // Writer task: serializes binary frames, text control (`ping` / `a:<bytes>`), and close frames.
    tokio::spawn(async move {
        let mut ping_tick = tokio::time::interval(PING_INTERVAL);
        ping_tick.tick().await;
        loop {
            tokio::select! {
                _ = ping_tick.tick() => {
                    if sink.send(WsMessage::Text("ping".into())).await.is_err() {
                        break;
                    }
                }
                ctrl = ctrl_rx.recv() => {
                    match ctrl {
                        Some(msg) => {
                            if sink.send(msg).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
                cmd = out_rx.recv() => {
                    match cmd {
                        Some(OuterWrite::Binary { data, ack }) => {
                            let res = sink.send(WsMessage::Binary(data.into())).await;
                            match res {
                                Ok(()) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Ok(()));
                                    }
                                }
                                Err(e) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Err(PenClientError::Transport(format!(
                                            "outer ws write failed: {e}"
                                        ))));
                                    }
                                    break;
                                }
                            }
                        }
                        Some(OuterWrite::Close(code)) => {
                            let _ = sink.send(WsMessage::Close(Some(WsCloseFrame {
                                code: WsCloseCode::from(code),
                                reason: "".into(),
                            }))).await;
                            let _ = sink.close().await;
                            break;
                        }
                        None => break,
                    }
                }
            }
        }
    });

    // Reader task: enforces 60s inbound silence watchdog, handles `ping`/`pong`, emits cumulative
    // `a:<bytes>` every 64 KiB, enforces 1 MiB -> 16 MiB receive queue cap (`4408` overflow).
    tokio::spawn(async move {
        let mut acks = RelayAckTracker::default();
        loop {
            let next_msg = tokio::time::timeout(INBOUND_SILENCE_WATCHDOG, stream.next()).await;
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
                    let _ = out_tx_r.send(OuterWrite::Close(close_code::TIMEOUT)).await;
                    let _ = in_tx.send(Err(PenClientError::Timeout)).await;
                    break;
                }
            };

            match item {
                Ok(WsMessage::Binary(bytes)) => {
                    let len = bytes.len();
                    if len > MAX_RELAY_MESSAGE {
                        let _ = out_tx_r
                            .send(OuterWrite::Close(close_code::MESSAGE_TOO_BIG))
                            .await;
                        let _ = in_tx
                            .send(Err(PenClientError::Closed {
                                code: close_code::MESSAGE_TOO_BIG,
                                reason: "relay message > 1 MiB".into(),
                            }))
                            .await;
                        break;
                    }
                    if let Some(ack_text) = acks.on_binary_received(len as u64) {
                        let _ = ctrl_tx.try_send(WsMessage::Text(ack_text.into()));
                    }
                    let cap = queue_cap_r.load(Ordering::Acquire);
                    let prev = queued_bytes_r.fetch_add(len, Ordering::AcqRel);
                    if prev.saturating_add(len) > cap {
                        queued_bytes_r.fetch_sub(len, Ordering::AcqRel);
                        let _ = out_tx_r.send(OuterWrite::Close(close_code::TIMEOUT)).await;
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
                        let _ = ctrl_tx.try_send(WsMessage::Text("pong".into()));
                    }
                    // `pong` and `a:<n>` are control messages and reset the inbound watchdog.
                }
                Ok(WsMessage::Ping(p)) => {
                    let _ = ctrl_tx.try_send(WsMessage::Pong(p));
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
                        let eff = effective_relay_close_code(raw_code, &reason);
                        // Match Go `pen/internal/relay/socket.go:164-174`: discard untrusted relay
                        // close reason strings so an untrusted relay can never spoof authenticated
                        // refusal markers (e.g. `ERR_PEN_UNLISTED:`).
                        match eff {
                            close_code::RELAY_AUTH => {
                                PenClientError::RelayAuth("relay auth refused".into())
                            }
                            close_code::OVER_CAP => PenClientError::OverCap,
                            close_code::OFFLINE => PenClientError::Offline,
                            close_code::NOT_ADMITTED | close_code::CRYPTO => {
                                PenClientError::Refused {
                                    code: eff,
                                    reason: format!("closed {eff}"),
                                    authenticated_reason: None,
                                }
                            }
                            other => PenClientError::Closed {
                                code: other,
                                reason: format!("closed {other}"),
                            },
                        }
                    };
                    let _ = in_tx.send(Err(err)).await;
                    break;
                }
                Ok(WsMessage::Frame(_)) => {}
                Err(e) => {
                    let _ = in_tx
                        .send(Err(PenClientError::Transport(format!("ws read error: {e}"))))
                        .await;
                    break;
                }
            }
        }
    });

    Ok(OuterLink {
        rx: in_rx,
        tx: out_tx,
        queue_cap,
        queued_bytes,
        is_direct,
    })
}

async fn run_initiator_handshake(
    mut link: OuterLink,
    opts: &PenDialOptions,
    identity: &PenIdentity,
) -> Result<(OuterLink, crate::pen::noise::PendingInitiatorSession), (OuterLink, PenClientError, bool)>
{
    let payload = SessionPayload::service(&opts.service, opts.ask_refusal);
    let (hs, msg1) = match InitiatorHandshake::start(
        opts.channel,
        KIND_SESSION,
        &opts.node_id,
        opts.remote_noise_pub,
        identity,
        None,
        &payload,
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

/// Race direct candidates and relays (`PathRace`) and return the confirmed `NoiseSession`,
/// `OuterLink`, and winning `WinningPathKind`.
pub async fn dial_pen_session(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    direct_cache: Option<&DirectAddrCache>,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind), PenClientError> {
    const MAX_DIRECT_CANDIDATES: usize = 16;
    let mut direct_urls = Vec::new();
    let mut magic_names: Vec<(String, u16)> = Vec::new();
    let push_direct = |urls: &mut Vec<String>, url: String| {
        if urls.len() < MAX_DIRECT_CANDIDATES && !urls.contains(&url) {
            urls.push(url);
        }
    };
    for raw in &opts.direct {
        if let Some(addr) = validate_direct_socket_addr(raw, opts.allow_loopback_direct) {
            push_direct(&mut direct_urls, direct_ws_url(addr, &opts.node_id));
        } else if let Some((host, port)) = parse_magicdns_hint(raw) {
            magic_names.push((host, port));
        }
    }
    if let Some(cache) = direct_cache {
        for raw in cache.get(&opts.node_id, opts.remote_noise_pub) {
            if let Some(addr) = validate_direct_socket_addr(&raw, opts.allow_loopback_direct) {
                push_direct(&mut direct_urls, direct_ws_url(addr, &opts.node_id));
            } else if let Some((host, port)) = parse_magicdns_hint(&raw) {
                magic_names.push((host, port));
            }
        }
    }
    // Resolve MagicDNS `<name>.ts.net:<port>` hints exclusively via Quad100 (`100.100.100.100:53`)
    // and validate every returned IP against Tailscale CGNAT/ULA prefixes (`validate_magicdns_answer`).
    for (host, port) in magic_names {
        if direct_urls.len() >= MAX_DIRECT_CANDIDATES {
            break;
        }
        let quad100 = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 100, 100, 100)), 53);
        if let Some(ips) = resolve_magicdns_quad100(&host, quad100, MAGICDNS_LOOKUP_TIMEOUT).await {
            for ip in ips {
                let sock = SocketAddr::new(ip, port);
                if validate_direct_socket_addr(&sock.to_string(), false).is_some() {
                    push_direct(&mut direct_urls, direct_ws_url(sock, &opts.node_id));
                }
            }
        }
    }
    let is_ctrl = is_control_stream("service", &opts.service);
    let build_relay_ws = |base: &str| -> Option<String> {
        let mut ws = websocket_url(base, &format!("/v1/client/{}", opts.node_id)).ok()?;
        if is_ctrl {
            ws.push_str("?channel=control");
        }
        Some(ws)
    };
    let effective_relays: Vec<String> = if opts.enforce_relay_allowlist {
        allowed_relays(opts.channel, &opts.relays)
    } else {
        opts.relays.clone()
    };
    let effective_fallbacks: Vec<String> = if opts.enforce_relay_allowlist {
        fallback_relays_for(opts.channel, &direct_urls, &effective_relays)
    } else {
        opts.fallback_relays.clone()
    };
    let relay_urls: Vec<String> = effective_relays
        .iter()
        .filter_map(|r| build_relay_ws(r))
        .collect();
    let fallback_urls: Vec<String> = effective_fallbacks
        .iter()
        .filter_map(|r| build_relay_ws(r))
        .collect();

    let candidates = plan_candidates(&direct_urls, &relay_urls, &fallback_urls);
    if candidates.is_empty() {
        return Err(PenClientError::Transport("relay: no relays".into()));
    }

    let first_attempt = run_race_once(
        candidates.clone(),
        opts,
        identity,
        winners,
        cancel,
        canceled_flag,
    )
    .await;

    match first_attempt {
        Ok(res) => Ok(res),
        Err(RaceInternalError::DirectConfirmFailed) if !relay_urls.is_empty() => {
            // Direct winner failed during Confirm(): retry relay-only.
            let relay_only = plan_candidates(&[], &relay_urls, &fallback_urls);
            run_race_once(relay_only, opts, identity, winners, cancel, canceled_flag)
                .await
                .map_err(RaceInternalError::into_client_error)
        }
        Err(other) => Err(other.into_client_error()),
    }
}

enum RaceInternalError {
    Client(PenClientError),
    DirectConfirmFailed,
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
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<(OuterLink, NoiseSession, WinningPathKind), RaceInternalError> {
    let tls_config = build_rustls_client_config().map_err(RaceInternalError::Client)?;
    let has_direct = candidates.iter().any(|c| c.kind == CandidateKind::Direct);
    let direct_count = candidates
        .iter()
        .filter(|c| c.kind == CandidateKind::Direct)
        .count();
    let relay_count = candidates
        .iter()
        .filter(|c| matches!(c.kind, CandidateKind::PrimaryRelay | CandidateKind::SecondaryRelay))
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
            link: OuterLink,
            pending: Box<crate::pen::noise::PendingInitiatorSession>,
        },
        Refusal(PenClientError),
        Failed {
            is_direct: bool,
            err: PenClientError,
        },
    }

    let (res_tx, mut res_rx) = mpsc::channel::<RaceMsg>(candidates.len().max(1));
    let total = candidates.len();

    for cand in candidates {
        let tx = res_tx.clone();
        let tls = Arc::clone(&tls_config);
        let opts_c = opts.clone();
        let id_bytes = (*identity.sign_seed(), *identity.noise_priv());
        let decided_c = Arc::clone(&decided);
        let decided_n = Arc::clone(&decided_notify);
        let df_cnt = Arc::clone(&direct_failed_count);
        let df_n = Arc::clone(&direct_all_failed);
        let pf_n = Arc::clone(&primary_failed);
        let rf_cnt = Arc::clone(&relays_failed_count);
        let rf_n = Arc::clone(&relays_all_failed);

        tokio::spawn(async move {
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
                        err: PenClientError::Canceled,
                    })
                    .await;
                return;
            }

            let mark_failed = |kind: CandidateKind| {
                match kind {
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
                }
            };

            let link = match tokio::time::timeout(
                DIAL_RACE_TIMEOUT,
                dial_outer_ws(&cand.url, is_direct, tls),
            )
            .await
            {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => {
                    mark_failed(cand.kind);
                    let _ = tx.send(RaceMsg::Failed { is_direct, err: e }).await;
                    return;
                }
                Err(_) => {
                    mark_failed(cand.kind);
                    let _ = tx
                        .send(RaceMsg::Failed {
                            is_direct,
                            err: PenClientError::Timeout,
                        })
                        .await;
                    return;
                }
            };

            if decided_c.load(Ordering::Acquire) {
                link.close(close_code::NORMAL).await;
                let _ = tx
                    .send(RaceMsg::Failed {
                        is_direct,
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
                            err: PenClientError::Transport(e.to_string()),
                        })
                        .await;
                    return;
                }
            };

            match run_initiator_handshake(link, &opts_c, &local_id).await {
                Ok((link, pending)) => {
                    if !decided_c.swap(true, Ordering::AcqRel) {
                        decided_n.notify_waiters();
                        let _ = tx
                            .send(RaceMsg::Winner {
                                is_direct,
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
                                    err: PenClientError::Canceled,
                                })
                                .await;
                        }
                    } else {
                        mark_failed(cand.kind);
                        let _ = tx.send(RaceMsg::Failed { is_direct, err }).await;
                    }
                }
            }
        });
    }
    drop(res_tx);

    let deadline = tokio::time::sleep(opts.timeout.min(DIAL_RACE_TIMEOUT));
    tokio::pin!(deadline);

    let mut offline_err: Option<PenClientError> = None;
    let mut last_relay_err: Option<PenClientError> = None;
    let mut seen = 0usize;

    while seen < total {
        if canceled_flag.load(Ordering::Acquire) {
            decided.store(true, Ordering::Release);
            decided_notify.notify_waiters();
            return Err(RaceInternalError::Client(PenClientError::Canceled));
        }
        let msg = tokio::select! {
            _ = cancel.notified() => {
                decided.store(true, Ordering::Release);
                decided_notify.notify_waiters();
                return Err(RaceInternalError::Client(PenClientError::Canceled));
            }
            _ = &mut deadline => {
                decided.store(true, Ordering::Release);
                decided_notify.notify_waiters();
                return Err(RaceInternalError::Client(PenClientError::Timeout));
            }
            m = res_rx.recv() => match m {
                Some(m) => m,
                None => break,
            }
        };
        seen += 1;
        match msg {
            RaceMsg::Winner {
                is_direct,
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
                if has_direct {
                    winners.note_winner(&opts.node_id, !is_direct);
                }
                let path_kind = if is_direct {
                    WinningPathKind::Direct
                } else {
                    WinningPathKind::Relay
                };
                return Ok((link, session, path_kind));
            }
            RaceMsg::Refusal(err) => {
                return Err(RaceInternalError::Client(err));
            }
            RaceMsg::Failed { is_direct, err } => {
                if is_direct {
                    continue;
                }
                if matches!(err, PenClientError::Offline) {
                    offline_err = Some(err);
                } else {
                    last_relay_err = Some(err);
                }
            }
        }
    }

    if let Some(e) = offline_err {
        return Err(RaceInternalError::Client(e));
    }
    if let Some(e) = last_relay_err {
        return Err(RaceInternalError::Client(e));
    }
    Err(RaceInternalError::Client(PenClientError::DirectFailed))
}

// ---- Bridge encrypted NoiseSession + Pen Stream -> AsyncRead/AsyncWrite DuplexStream ----

/// Splice a confirmed `NoiseSession` over `OuterLink` into a bidirectional `DuplexStream` speaking
/// Pen's `DATA`/`FIN`/`CREDIT` inner stream protocol.
pub fn splice_pen_stream(
    mut link: OuterLink,
    session: NoiseSession,
) -> (DuplexStream, oneshot::Receiver<Option<u16>>) {
    let (client_io, mut bridge_io) = tokio::io::duplex(256 * 1024);
    let (close_code_tx, close_code_rx) = oneshot::channel::<Option<u16>>();

    tokio::spawn(async move {
        let (mut bridge_rd, mut bridge_wr) = tokio::io::split(&mut bridge_io);
        let state = Arc::new(Mutex::new(PenStreamState::default()));
        let window_notify = Arc::new(Notify::new());
        let (send_rec_tx, mut send_rec_rx) = mpsc::channel::<Vec<u8>>(64);
        let mut send_cipher = session.send;
        let mut recv_cipher = session.recv;

        // Task 1: encrypt & write outbound stream records onto OuterLink.
        let link_tx = link.tx.clone();
        let encrypt_task = tokio::spawn(async move {
            while let Some(pt) = send_rec_rx.recv().await {
                let ct = match send_cipher.encrypt_record(&pt) {
                    Ok(ct) => ct,
                    Err(_) => return Some(close_code::CRYPTO),
                };
                if link_tx
                    .send(OuterWrite::Binary {
                        data: ct,
                        ack: None,
                    })
                    .await
                    .is_err()
                {
                    return Some(close_code::ABNORMAL);
                }
            }
            None
        });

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
        let rec_tx_recv = send_rec_tx.clone();
        let reader_task = async move {
            loop {
                let ct = match link.recv_binary().await {
                    Ok(ct) => ct,
                    Err(e) => return e.close_code(),
                };
                let pt = match recv_cipher.decrypt_record(&ct) {
                    Ok(pt) => pt,
                    Err(_) => {
                        link.close(close_code::CRYPTO).await;
                        return Some(close_code::CRYPTO);
                    }
                };
                let outcome = match st_recv.lock().await.on_recv_record(&pt) {
                    Ok(o) => o,
                    Err(e) => {
                        let c = e.close_code();
                        link.close(c).await;
                        return Some(c);
                    }
                };
                wn_recv.notify_waiters();
                if let Some(data) = outcome.data {
                    let len = data.len();
                    if bridge_wr.write_all(&data).await.is_err() {
                        return Some(close_code::NORMAL);
                    }
                    if let Some(credit) = st_recv.lock().await.on_consumed(len)
                        && let Ok(rec) = StreamRecord::Credit(credit).encode()
                    {
                        let _ = rec_tx_recv.send(rec).await;
                    }
                }
                if let Some(final_credit) = outcome.credit_to_send
                    && let Ok(rec) = StreamRecord::Credit(final_credit).encode()
                {
                    let _ = rec_tx_recv.send(rec).await;
                }
                if outcome.peer_fin {
                    let _ = bridge_wr.shutdown().await;
                    if outcome.clean_close {
                        link.close(close_code::NORMAL).await;
                        return Some(close_code::NORMAL);
                    }
                }
            }
        };

        let code = tokio::select! {
            c = reader_task => c,
            c = sender_task => c,
        };
        drop(send_rec_tx);
        let _ = encrypt_task.await;
        let _ = close_code_tx.send(code);
    });

    (client_io, close_code_rx)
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
                                        if let Ok(encoded) =
                                            encode_sb(&SbFrame::ack(StreamId::VtDelta, through), false)
                                        {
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

// ---- Bounded aggregate byte FIFO outbound queue (64 frames AND 8 MiB aggregate) ----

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

/// Strictly bounded FIFO queue enforcing BOTH `MAX_OUTBOUND_QUEUE_FRAMES` (64) AND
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
                frames: VecDeque::with_capacity(MAX_OUTBOUND_QUEUE_FRAMES),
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
            // Keep Close in a dedicated terminal slot so data frames strictly obey 64 frames / 8 MiB
            // while close always delivers cleanly.
            let bounded_reason = if reason.len() > 123 {
                reason.chars().take(123).collect()
            } else {
                reason
            };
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
            self.notify.notified().await;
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
    io: DuplexStream,
    node_id: &str,
    ws_path: &str,
) -> Result<WebSocketStream<DuplexStream>, PenClientError> {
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

/// Bounded and cancellable inner HTTP/1.1 WebSocket upgrade (`apps/mobile/modules/goat-pen/go/socket.go:309-314`).
pub async fn upgrade_inner_websocket_with_cancel(
    io: DuplexStream,
    node_id: &str,
    ws_path: &str,
    timeout: Duration,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
) -> Result<WebSocketStream<DuplexStream>, PenClientError> {
    if canceled_flag.load(Ordering::Acquire) {
        return Err(PenClientError::Canceled);
    }
    let fut = upgrade_inner_websocket(io, node_id, ws_path);
    tokio::pin!(fut);
    tokio::select! {
        res = &mut fut => res,
        _ = tokio::time::sleep(timeout) => Err(PenClientError::Timeout),
        _ = cancel.notified() => Err(PenClientError::Canceled),
    }
}

// ---- Quad100 MagicDNS resolver (pen/mobile/magicnames.go) ----

const MAGICDNS_LOOKUP_TIMEOUT: Duration = Duration::from_millis(1_500);

/// Parses a `<name>.<tailnet>.ts.net:<port>` MagicDNS hint into `(hostname, port)`.
pub fn parse_magicdns_hint(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    let (host, port_str) = trimmed.rsplit_once(':')?;
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    let host_clean = host.trim_end_matches('.').to_ascii_lowercase();
    if !host_clean.ends_with(".ts.net") || host_clean.len() > 253 {
        return None;
    }
    if host_clean.split('.').any(|label| {
        label.is_empty()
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

fn skip_dns_name(pkt: &[u8], mut off: usize) -> Option<usize> {
    let mut jumps = 0usize;
    loop {
        let len = *pkt.get(off)?;
        if len == 0 {
            return Some(off + 1);
        }
        if (len & 0xC0) == 0xC0 {
            if off + 1 >= pkt.len() {
                return None;
            }
            return Some(off + 2);
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        off = off.checked_add(1 + usize::from(len))?;
        if off > pkt.len() || jumps > 64 {
            return None;
        }
        jumps += 1;
    }
}

/// Parses A (1) and AAAA (28) answer records from an RFC 1035 DNS UDP response packet.
pub fn parse_dns_response_ips(pkt: &[u8], expected_tx_id: u16) -> Option<Vec<IpAddr>> {
    if pkt.len() < 12 {
        return None;
    }
    let tx_id = u16::from_be_bytes([pkt[0], pkt[1]]);
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if tx_id != expected_tx_id || (flags & 0x8000) == 0 || (flags & 0x000F) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);
    let mut off = 12usize;
    for _ in 0..qdcount {
        off = skip_dns_name(pkt, off)?;
        off = off.checked_add(4)?; // QTYPE + QCLASS
        if off > pkt.len() {
            return None;
        }
    }
    let mut ips = Vec::new();
    for _ in 0..ancount {
        off = skip_dns_name(pkt, off)?;
        if off + 10 > pkt.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
        let rclass = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]);
        let rdlen = usize::from(u16::from_be_bytes([pkt[off + 8], pkt[off + 9]]));
        off += 10;
        if off + rdlen > pkt.len() {
            return None;
        }
        let rdata = &pkt[off..off + rdlen];
        off += rdlen;
        if rclass == 1 && rtype == 1 && rdlen == 4 {
            ips.push(IpAddr::V4(Ipv4Addr::new(
                rdata[0], rdata[1], rdata[2], rdata[3],
            )));
        } else if rclass == 1 && rtype == 28 && rdlen == 16 {
            let octets: [u8; 16] = rdata.try_into().ok()?;
            ips.push(IpAddr::V6(Ipv6Addr::from(octets)));
        }
    }
    Some(ips)
}

async fn query_dns_once(
    dns_server: SocketAddr,
    host: &str,
    qtype: u16,
    tx_id: u16,
    timeout: Duration,
) -> Option<Vec<IpAddr>> {
    let query = build_dns_query(tx_id, host, qtype)?;
    let bind_addr = if dns_server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(bind_addr).await.ok()?;
    sock.connect(dns_server).await.ok()?;
    sock.send(&query).await.ok()?;
    let mut buf = [0u8; 1500];
    let n = tokio::time::timeout(timeout, sock.recv(&mut buf))
        .await
        .ok()?
        .ok()?;
    parse_dns_response_ips(&buf[..n], tx_id)
}

/// Resolves a MagicDNS hostname exclusively against `dns_server` (`100.100.100.100:53` in
/// production) and validates EVERY returned IP with `validate_magicdns_answer`. If ANY IP falls
/// outside Tailscale `100.64.0.0/10` or `fd7a:115c:a1e0::/48`, the entire answer is rejected.
pub async fn resolve_magicdns_quad100(
    host: &str,
    dns_server: SocketAddr,
    timeout: Duration,
) -> Option<Vec<IpAddr>> {
    let mut all_ips = Vec::new();
    let (v4, v6) = tokio::join!(
        query_dns_once(dns_server, host, 1, 0x4750, timeout),
        query_dns_once(dns_server, host, 28, 0x4751, timeout),
    );
    if let Some(ips) = v4 {
        all_ips.extend(ips);
    }
    if let Some(ips) = v6 {
        all_ips.extend(ips);
    }
    validate_magicdns_answer(&all_ips)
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
