//! The relay's multiplexed client tunnel (contract "Multiplexed tunnel (v2)", Go `pen/internal/relay/tunnel.go`).
//!
//! One WebSocket per relay, node and channel (`GET /v2/tunnel/<nodeId>`) carries every client session opened there, so
//! a session after the first costs an OPEN frame instead of a socket upgrade. A relay whose switch is off answers the
//! upgrade with 404; the dial then takes a `/v1/client/<nodeId>` socket of its own ([RelayConn::Socket]).
//!
//! Support is learned without slowing a dial: while a relay is not known to offer tunnels, [Tunnels::dial] takes a
//! socket and starts one background probe (a tunnel whose `ping` must be answered with `pong`). A relay that refuses
//! the upgrade (404, or any 4xx other than 401, 403 and 429) or upgrades without answering the ping is probed again
//! after [TunnelConfig::unsupported_for]; a relay that could not be reached, after [TunnelConfig::retry_after_failure].
//!
//! A tunnel that received nothing for [TunnelConfig::stale_after], or whose last inbound message lies across a device
//! sleep (wall time ahead of monotonic time by more than [TunnelConfig::sleep_gap]), takes no new session: the next
//! dial opens a fresh tunnel and the old one ends with its last session. [Tunnels::retire] does the same for every
//! tunnel (network path change, return from background).
//!
//! Every session's receive queue starts at 1 MiB (contract "Receive queue"); the caller raises it with
//! [RelayConn::set_queue_limit] once its handshake confirmed. A message that does not fit closes that session with 4408.
//! Phone dials never send a relay entitlement, so none is attached here.

use super::{Cancel, ClockReading, SvcClock, SystemSvcClock, lock};
use crate::pen::wire::{
    CHANNEL_CONTROL, CHANNEL_PARAM, DIAL_RACE_TIMEOUT, FRAME_CLOSE, FRAME_DATA, HEADER_LEN,
    INBOUND_SILENCE_WATCHDOG, MAX_RELAY_MESSAGE, MuxFrame, PING_INTERVAL,
    PRE_CONFIRM_RECV_QUEUE_BYTES, RelayAckTracker, TUNNEL_IDLE_CLOSE, close_code,
    effective_relay_close_code, relay_key, websocket_url,
};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::{Connector, MaybeTlsStream, WebSocketStream};

/// Largest payload of one session message (a Noise record, or one write of [RelayIo]).
pub const MAX_SESSION_MESSAGE: usize = MAX_RELAY_MESSAGE - HEADER_LEN;

/// Timing of the tunnel client (Go parity defaults).
#[derive(Debug, Clone)]
pub struct TunnelConfig {
    /// How long a tunnel without sessions stays open (Go `TunnelIdleClose`).
    pub idle_close: Duration,
    /// How long a relay that refused a tunnel is not probed again (Go `TunnelUnsupportedFor`).
    pub unsupported_for: Duration,
    /// Bound of a probe: the upgrade and its pong.
    pub probe_timeout: Duration,
    /// Bound of a shared tunnel's upgrade and of a v1 socket's upgrade.
    pub upgrade_timeout: Duration,
    /// Bound of one write; a stalled write fails every session of the socket with 4408.
    pub write_timeout: Duration,
    /// A tunnel silent this long takes no new session (Go `tunnelStaleAfter`).
    pub stale_after: Duration,
    /// Wall-minus-monotonic gap that marks a device sleep (Go `tunnelSleepGap`).
    pub sleep_gap: Duration,
    /// When a probe failed without a refusal (unreachable, node offline), the next probe waits this long.
    pub retry_after_failure: Duration,
    /// Text `ping` interval on every socket.
    pub ping_interval: Duration,
    /// A socket that receives nothing for this long ends with 4408.
    pub inbound_silence: Duration,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            idle_close: TUNNEL_IDLE_CLOSE,
            unsupported_for: Duration::from_secs(3600),
            probe_timeout: DIAL_RACE_TIMEOUT,
            upgrade_timeout: DIAL_RACE_TIMEOUT,
            write_timeout: Duration::from_secs(10),
            stale_after: PING_INTERVAL + Duration::from_secs(15),
            sleep_gap: Duration::from_secs(2),
            retry_after_failure: PING_INTERVAL,
            ping_interval: PING_INTERVAL,
            inbound_silence: INBOUND_SILENCE_WATCHDOG,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TunnelError {
    /// The relay is not known to offer a tunnel (the caller takes a v1 socket).
    #[error("tunnel: the relay offers no multiplexed tunnel")]
    Unsupported,
    /// The session ended with this close code (the node's, the relay's, or 1006 when the socket dropped).
    #[error("tunnel: session closed ({0})")]
    Closed(u16),
    #[error("tunnel: canceled")]
    Canceled,
    #[error("tunnel: message exceeds {MAX_SESSION_MESSAGE} bytes")]
    MessageTooLarge,
    #[error("tunnel: {0}")]
    Transport(String),
}

impl TunnelError {
    pub fn close_code(&self) -> Option<u16> {
        match self {
            Self::Closed(code) => Some(*code),
            _ => None,
        }
    }
}

/// What a probe learned about a relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeOutcome {
    /// The relay upgraded and answered `ping` with `pong`: later dials open tunnel sessions.
    Supported,
    /// The relay refused the upgrade (404 while its switch is off) or did not answer the ping.
    Unsupported,
    /// The relay offers tunnels but the node has no uplink there (closed 4404).
    Offline,
    /// The relay could not be reached, or refused for a transient reason (401, 403, 429).
    Unreachable,
}

/// Counters of real socket upgrades and tunnel sessions (for tests and diagnostics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TunnelStats {
    /// `/v2/tunnel` WebSocket upgrades that succeeded.
    pub tunnel_upgrades: u64,
    /// `/v1/client` WebSocket upgrades that succeeded.
    pub socket_upgrades: u64,
    /// Sessions opened on tunnels (OPEN frames sent).
    pub tunnel_sessions: u64,
}

/// The phone's set of tunnels. Clones share it.
#[derive(Clone)]
pub struct Tunnels {
    inner: Arc<TunnelsInner>,
}

impl std::fmt::Debug for Tunnels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tunnels")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

struct TunnelsInner {
    cfg: TunnelConfig,
    clock: Arc<dyn SvcClock>,
    state: Mutex<TunnelsState>,
    tunnel_upgrades: AtomicU64,
    socket_upgrades: AtomicU64,
    tunnel_sessions: AtomicU64,
}

#[derive(Default)]
struct TunnelsState {
    /// By tunnel socket URL.
    socks: HashMap<String, Arc<TunnelSock>>,
    /// By relay key.
    relays: HashMap<String, Support>,
}

#[derive(Default)]
struct Support {
    supported: bool,
    probing: bool,
    /// Monotonic time before which no probe starts.
    retry_after: Option<Duration>,
}

impl Default for Tunnels {
    fn default() -> Self {
        Self::new(TunnelConfig::default(), Arc::new(SystemSvcClock::new()))
    }
}

impl Tunnels {
    pub fn new(cfg: TunnelConfig, clock: Arc<dyn SvcClock>) -> Self {
        Self {
            inner: Arc::new(TunnelsInner {
                cfg,
                clock,
                state: Mutex::new(TunnelsState::default()),
                tunnel_upgrades: AtomicU64::new(0),
                socket_upgrades: AtomicU64::new(0),
                tunnel_sessions: AtomicU64::new(0),
            }),
        }
    }

    pub fn stats(&self) -> TunnelStats {
        TunnelStats {
            tunnel_upgrades: self.inner.tunnel_upgrades.load(Ordering::Relaxed),
            socket_upgrades: self.inner.socket_upgrades.load(Ordering::Relaxed),
            tunnel_sessions: self.inner.tunnel_sessions.load(Ordering::Relaxed),
        }
    }

    /// Whether a probe found that `relay_url` offers tunnels.
    pub fn supported(&self, relay_url: &str) -> bool {
        lock(&self.inner.state)
            .relays
            .get(&relay_key(relay_url))
            .is_some_and(|s| s.supported)
    }

    /// Tunnels open right now (connecting included).
    pub fn open_tunnels(&self) -> usize {
        lock(&self.inner.state).socks.len()
    }

    /// Stops every open tunnel from taking new sessions; each ends once its sessions have. Call it when the network
    /// path changed or the app returned from the background: a socket on the old path may be dead without knowing it.
    pub fn retire(&self) {
        let socks: Vec<_> = lock(&self.inner.state)
            .socks
            .drain()
            .map(|(_, s)| s)
            .collect();
        for s in socks {
            s.retire();
        }
    }

    /// A session to `node_id` through `relay_url`: a tunnel session where the relay is known to offer tunnels, a
    /// `/v1/client` socket otherwise (starting a background probe when one is due). `cancel` abandons the dial; a
    /// tunnel upgrade shared with other dials goes on for them.
    pub async fn dial(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<RelayConn, TunnelError> {
        match self.open(relay_url, node_id, control, cancel).await {
            Ok(s) => Ok(RelayConn::Tunnel(s)),
            Err(TunnelError::Unsupported) => self
                .socket(relay_url, node_id, control, cancel)
                .await
                .map(RelayConn::Socket),
            Err(e) => Err(e),
        }
    }

    /// Probes `relay_url` now (the same probe [Self::dial] starts in the background) and records the outcome.
    pub async fn probe(&self, relay_url: &str, node_id: &str, control: bool) -> ProbeOutcome {
        let Ok(url) = tunnel_url(relay_url, node_id, control) else {
            return ProbeOutcome::Unreachable;
        };
        lock(&self.inner.state)
            .relays
            .entry(relay_key(relay_url))
            .or_default()
            .probing = true;
        probe(&self.inner, url, relay_url.to_owned()).await
    }

    /// A new session on a tunnel at `relay_url`, or [TunnelError::Unsupported] when the relay is not known to offer
    /// one (a probe may start).
    pub async fn open(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<TunnelStream, TunnelError> {
        let url = tunnel_url(relay_url, node_id, control)
            .map_err(|e| TunnelError::Transport(e.to_string()))?;
        let rkey = relay_key(relay_url);
        let inner = &self.inner;
        for _ in 0..3 {
            let sock = {
                let mut st = lock(&inner.state);
                let now = inner.clock.now().mono;
                let support = st.relays.entry(rkey.clone()).or_default();
                if !support.supported {
                    if !support.probing && support.retry_after.is_none_or(|t| now >= t) {
                        support.probing = true;
                        let (inner2, url2, relay2) =
                            (Arc::clone(inner), url.clone(), relay_url.to_owned());
                        tokio::spawn(async move {
                            probe(&inner2, url2, relay2).await;
                        });
                    }
                    return Err(TunnelError::Unsupported);
                }
                match st.socks.get(&url) {
                    Some(s) => Arc::clone(s),
                    None => {
                        let s = TunnelSock::new(inner, url.clone(), relay_url.to_owned());
                        st.socks.insert(url.clone(), Arc::clone(&s));
                        let s2 = Arc::clone(&s);
                        let timeout = inner.cfg.upgrade_timeout;
                        // The upgrade serves every dial that waits on it, not only this one: it is not cancelled with
                        // this dial and has a bound of its own.
                        tokio::spawn(async move {
                            if connect(&s2, false, timeout).await.is_ok() {
                                s2.arm_idle_if_empty();
                            }
                        });
                        s
                    }
                }
            };
            sock.wait_ready(cancel).await?;
            if let Some(stream) = sock.open_stream().await {
                return Ok(stream);
            }
            // The tunnel ended or went stale between lookup and open: take or make another.
            sock.forget_in_map();
        }
        Err(TunnelError::Unsupported)
    }

    /// A `/v1/client/<nodeId>` socket of its own.
    pub async fn socket(
        &self,
        relay_url: &str,
        node_id: &str,
        control: bool,
        cancel: &Cancel,
    ) -> Result<ClientSocket, TunnelError> {
        let mut url = websocket_url(relay_url, &format!("/v1/client/{node_id}"))
            .map_err(|e| TunnelError::Transport(e.to_string()))?;
        if control {
            url.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
        }
        let cfg = &self.inner.cfg;
        let ws = tokio::select! {
            biased;
            _ = cancel.canceled() => return Err(TunnelError::Canceled),
            r = tokio::time::timeout(cfg.upgrade_timeout, upgrade(&url, MAX_RELAY_MESSAGE)) => match r {
                Err(_) => return Err(TunnelError::Closed(close_code::TIMEOUT)),
                Ok(Err(e)) => return Err(e.into_error()),
                Ok(Ok(ws)) => ws,
            },
        };
        self.inner.socket_upgrades.fetch_add(1, Ordering::Relaxed);
        Ok(ClientSocket::start(ws, cfg))
    }
}

fn tunnel_url(
    relay_url: &str,
    node_id: &str,
    control: bool,
) -> Result<String, crate::pen::wire::WireError> {
    let mut url = websocket_url(relay_url, &format!("/v2/tunnel/{node_id}"))?;
    if control {
        url.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
    }
    Ok(url)
}

async fn probe(inner: &Arc<TunnelsInner>, url: String, relay_url: String) -> ProbeOutcome {
    let rkey = relay_key(&relay_url);
    enum Next {
        Wait(Arc<TunnelSock>),
        Probe(Arc<TunnelSock>),
    }
    let next = {
        let mut st = lock(&inner.state);
        match st.socks.get(&url) {
            // A tunnel is already up or coming up here: it proves support once it is ready.
            Some(existing) => Next::Wait(Arc::clone(existing)),
            None => {
                let s = TunnelSock::new(inner, url.clone(), relay_url);
                st.socks.insert(url, Arc::clone(&s));
                Next::Probe(s)
            }
        }
    };
    let sock = match next {
        Next::Probe(s) => s,
        Next::Wait(existing) => {
            let ok = existing.wait_ready(&Cancel::new()).await.is_ok();
            lock(&inner.state).relays.entry(rkey).or_default().probing = false;
            return if ok {
                ProbeOutcome::Supported
            } else {
                ProbeOutcome::Unreachable
            };
        }
    };
    let outcome = connect(&sock, true, inner.cfg.probe_timeout).await;
    let mut st = lock(&inner.state);
    let now = inner.clock.now().mono;
    let support = st.relays.entry(rkey).or_default();
    support.probing = false;
    let result = match outcome {
        Ok(()) => {
            support.supported = true;
            support.retry_after = None;
            ProbeOutcome::Supported
        }
        Err(ProbeFail::Refused) => ProbeOutcome::Unsupported,
        Err(fail) => {
            if support.retry_after.is_none_or(|t| now >= t) {
                support.retry_after = Some(now + inner.cfg.retry_after_failure);
            }
            if fail == ProbeFail::Offline {
                ProbeOutcome::Offline
            } else {
                ProbeOutcome::Unreachable
            }
        }
    };
    drop(st);
    if result == ProbeOutcome::Supported {
        sock.arm_idle_if_empty();
    }
    result
}

fn mark_unsupported(inner: &TunnelsInner, relay_url: &str) {
    let now = inner.clock.now().mono;
    let mut st = lock(&inner.state);
    let support = st.relays.entry(relay_key(relay_url)).or_default();
    support.supported = false;
    support.retry_after = Some(now + inner.cfg.unsupported_for);
}

// ---- WebSocket plumbing shared by tunnels and v1 sockets ----

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

enum UpgradeError {
    Status(u16),
    Other(String),
}

impl UpgradeError {
    fn into_error(self) -> TunnelError {
        match self {
            Self::Status(s) => TunnelError::Transport(format!("relay answered HTTP {s}")),
            Self::Other(e) => TunnelError::Transport(e),
        }
    }
}

#[cfg(target_vendor = "apple")]
fn tls_connector() -> Result<Connector, String> {
    let mut builder = native_tls::TlsConnector::builder();
    builder.min_protocol_version(Some(native_tls::Protocol::Tlsv12));
    builder
        .build()
        .map(Connector::NativeTls)
        .map_err(|e| format!("Apple TLS: {e}"))
}

#[cfg(not(target_vendor = "apple"))]
fn tls_connector() -> Result<Connector, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("rustls versions: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Connector::Rustls(Arc::new(config)))
}

async fn upgrade(url: &str, max_message: usize) -> Result<Ws, UpgradeError> {
    let req = url
        .into_client_request()
        .map_err(|e| UpgradeError::Other(format!("invalid ws url: {e}")))?;
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(max_message);
    cfg.max_frame_size = Some(max_message);
    let connector = if url.starts_with("wss://") {
        Some(tls_connector().map_err(UpgradeError::Other)?)
    } else {
        Some(Connector::Plain)
    };
    match tokio_tungstenite::connect_async_tls_with_config(req, Some(cfg), true, connector).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
            Err(UpgradeError::Status(resp.status().as_u16()))
        }
        Err(e) => Err(UpgradeError::Other(format!("ws upgrade failed: {e}"))),
    }
}

/// The receive queue of one session: unbounded in messages, bounded in bytes by a limit the caller may raise.
struct Inbox {
    tx: mpsc::UnboundedSender<Result<Vec<u8>, TunnelError>>,
    queued: Arc<AtomicUsize>,
    limit: Arc<AtomicUsize>,
}

struct InboxRx {
    rx: mpsc::UnboundedReceiver<Result<Vec<u8>, TunnelError>>,
    queued: Arc<AtomicUsize>,
    limit: Arc<AtomicUsize>,
}

fn inbox() -> (Inbox, InboxRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let limit = Arc::new(AtomicUsize::new(PRE_CONFIRM_RECV_QUEUE_BYTES));
    (
        Inbox {
            tx,
            queued: Arc::clone(&queued),
            limit: Arc::clone(&limit),
        },
        InboxRx { rx, queued, limit },
    )
}

impl Inbox {
    /// Queues one message; false when it does not fit (the session must end 4408).
    fn push(&self, msg: Vec<u8>) -> bool {
        let len = msg.len();
        let limit = self.limit.load(Ordering::Acquire);
        let prev = self.queued.fetch_add(len, Ordering::AcqRel);
        if prev.saturating_add(len) > limit {
            self.queued.fetch_sub(len, Ordering::AcqRel);
            return false;
        }
        if self.tx.send(Ok(msg)).is_err() {
            self.queued.fetch_sub(len, Ordering::AcqRel);
        }
        true
    }

    fn end(&self, err: TunnelError) {
        let _ = self.tx.send(Err(err));
    }
}

impl InboxRx {
    async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        match self.rx.recv().await {
            Some(Ok(m)) => {
                self.queued.fetch_sub(m.len(), Ordering::AcqRel);
                Ok(m)
            }
            Some(Err(e)) => {
                // Keep reporting the end to later calls.
                self.rx.close();
                Err(e)
            }
            None => Err(TunnelError::Closed(close_code::ABNORMAL)),
        }
    }
}

/// A running WebSocket: one writer task (binary data in order, text control first, a ping every interval, each write
/// bounded) and one reader task. Cancelling `stop` ends both.
struct Link {
    data_tx: mpsc::Sender<Message>,
    ctrl_tx: mpsc::UnboundedSender<Message>,
    stop: Cancel,
}

enum LinkEvent {
    Binary(Vec<u8>),
    Pong,
    /// The socket ended: the relay's close code (mapped), 1006 for a drop, 4408 for silence or a stalled write.
    End(u16),
}

impl Link {
    /// Starts the tasks. `on_event` runs on the reader task; returning false ends the socket.
    fn start(
        ws: Ws,
        cfg: &TunnelConfig,
        mut on_event: impl FnMut(LinkEvent) -> bool + Send + 'static,
    ) -> Link {
        let (mut sink, mut stream) = ws.split();
        let (data_tx, mut data_rx) = mpsc::channel::<Message>(64);
        let (ctrl_tx, mut ctrl_rx) = mpsc::unbounded_channel::<Message>();
        let stop = Cancel::new();
        let (ping_every, write_timeout, silence) =
            (cfg.ping_interval, cfg.write_timeout, cfg.inbound_silence);
        // The writer reports a stalled or failed write to the reader's handler through this slot.
        let write_fail: Arc<OnceLock<u16>> = Arc::new(OnceLock::new());
        let wf = Arc::clone(&write_fail);
        let stop_w = stop.clone();
        tokio::spawn(async move {
            let mut ping =
                tokio::time::interval_at(tokio::time::Instant::now() + ping_every, ping_every);
            ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let msg = tokio::select! {
                    biased;
                    _ = stop_w.canceled() => break,
                    m = ctrl_rx.recv() => match m { Some(m) => m, None => break },
                    _ = ping.tick() => Message::Text("ping".into()),
                    m = data_rx.recv() => match m { Some(m) => m, None => break },
                };
                let closing = matches!(msg, Message::Close(_));
                match tokio::time::timeout(write_timeout, sink.send(msg)).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => {
                        let _ = wf.set(close_code::ABNORMAL);
                        break;
                    }
                    Err(_) => {
                        let _ = wf.set(close_code::TIMEOUT);
                        break;
                    }
                }
                if closing {
                    let _ = tokio::time::timeout(Duration::from_secs(1), sink.close()).await;
                    break;
                }
            }
            // Whatever ended the writer ends the socket.
            stop_w.cancel();
        });
        let stop_r = stop.clone();
        let ctrl_r = ctrl_tx.clone();
        tokio::spawn(async move {
            let mut acks = RelayAckTracker::default();
            let code = loop {
                let next = tokio::select! {
                    biased;
                    _ = stop_r.canceled() => break *write_fail.get().unwrap_or(&close_code::NORMAL),
                    n = tokio::time::timeout(silence, stream.next()) => n,
                };
                let item = match next {
                    Err(_) => break close_code::TIMEOUT,
                    Ok(None) => break close_code::ABNORMAL,
                    Ok(Some(Err(_))) => break close_code::ABNORMAL,
                    Ok(Some(Ok(item))) => item,
                };
                match item {
                    Message::Binary(b) => {
                        if let Some(ack) = acks.on_binary_received(b.len() as u64) {
                            let _ = ctrl_r.send(Message::Text(ack.into()));
                        }
                        if !on_event(LinkEvent::Binary(b.to_vec())) {
                            break close_code::RELAY_PROTOCOL;
                        }
                    }
                    Message::Text(t) => match t.as_str() {
                        "ping" => {
                            let _ = ctrl_r.send(Message::Text("pong".into()));
                            on_event(LinkEvent::Pong);
                        }
                        // `pong` and acknowledgements only prove the socket is alive.
                        _ => {
                            on_event(LinkEvent::Pong);
                        }
                    },
                    Message::Ping(p) => {
                        let _ = ctrl_r.send(Message::Pong(p));
                    }
                    Message::Pong(_) | Message::Frame(_) => {}
                    Message::Close(frame) => {
                        break match frame {
                            Some(f) => effective_relay_close_code(u16::from(f.code), &f.reason),
                            None => close_code::ABNORMAL,
                        };
                    }
                }
            };
            on_event(LinkEvent::End(code));
            stop_r.cancel();
        });
        Link {
            data_tx,
            ctrl_tx,
            stop,
        }
    }

    fn close(&self, code: u16) {
        let _ = self.ctrl_tx.send(Message::Close(Some(CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        })));
        // A peer that answers nothing (a path that died in the background) never holds the socket open.
        let stop = self.stop.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                tokio::time::sleep(Duration::from_secs(2)).await;
                stop.cancel();
            });
        } else {
            stop.cancel();
        }
    }
}

// ---- Tunnel sockets ----

struct TunnelSock {
    tunnels: Weak<TunnelsInner>,
    clock: Arc<dyn SvcClock>,
    cfg: TunnelConfig,
    key: String,
    relay_url: String,
    link: OnceLock<Link>,
    ready: watch::Sender<Option<Result<(), TunnelError>>>,
    pong: Notify,
    state: Mutex<SockState>,
}

struct SockState {
    streams: HashMap<u32, Inbox>,
    next_sid: u32,
    ended: bool,
    retired: bool,
    end_code: u16,
    last_recv: ClockReading,
    idle_gen: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeFail {
    Refused,
    Offline,
    Unreachable,
}

impl TunnelSock {
    fn new(inner: &Arc<TunnelsInner>, key: String, relay_url: String) -> Arc<Self> {
        let (ready, _) = watch::channel(None);
        Arc::new(Self {
            tunnels: Arc::downgrade(inner),
            clock: Arc::clone(&inner.clock),
            cfg: inner.cfg.clone(),
            key,
            relay_url,
            link: OnceLock::new(),
            ready,
            pong: Notify::new(),
            state: Mutex::new(SockState {
                streams: HashMap::new(),
                next_sid: 0,
                ended: false,
                retired: false,
                end_code: close_code::ABNORMAL,
                last_recv: inner.clock.now(),
                idle_gen: 0,
            }),
        })
    }

    async fn wait_ready(&self, cancel: &Cancel) -> Result<(), TunnelError> {
        let mut rx = self.ready.subscribe();
        tokio::select! {
            biased;
            _ = cancel.canceled() => Err(TunnelError::Canceled),
            r = rx.wait_for(Option::is_some) => match r {
                Ok(v) => v.clone().unwrap_or(Err(TunnelError::Unsupported)),
                Err(_) => Err(TunnelError::Unsupported),
            },
        }
    }

    fn forget_in_map(self: &Arc<Self>) {
        if let Some(t) = self.tunnels.upgrade() {
            let mut st = lock(&t.state);
            if st
                .socks
                .get(&self.key)
                .is_some_and(|s| Arc::ptr_eq(s, self))
            {
                st.socks.remove(&self.key);
            }
        }
    }

    fn set_ready(self: &Arc<Self>, r: Result<(), TunnelError>) {
        if r.is_err() {
            self.forget_in_map();
        }
        self.ready.send_replace(Some(r));
    }

    fn retire(self: &Arc<Self>) {
        lock(&self.state).retired = true;
        if matches!(*self.ready.borrow(), Some(Ok(()))) {
            self.end_if_retired_and_empty();
        }
        // Still connecting: `connect` ends it once the socket is up (retired was marked first).
    }

    fn end_if_retired_and_empty(self: &Arc<Self>) {
        let end_now = {
            let st = lock(&self.state);
            st.retired && !st.ended && st.streams.is_empty()
        };
        if end_now {
            self.end(close_code::NORMAL);
        }
    }

    /// Fails every session with `code` and takes the tunnel out of the map; the socket's close runs behind it.
    fn end(self: &Arc<Self>, code: u16) {
        self.fail(code);
        if let Some(link) = self.link.get() {
            link.close(code);
        }
    }

    fn fail(self: &Arc<Self>, code: u16) {
        let streams = {
            let mut st = lock(&self.state);
            if !st.ended {
                st.end_code = code;
            }
            st.ended = true;
            st.idle_gen += 1;
            std::mem::take(&mut st.streams)
        };
        let end_code = lock(&self.state).end_code;
        for (_, inbox) in streams {
            inbox.end(TunnelError::Closed(end_code));
        }
        self.forget_in_map();
    }

    fn on_event(self: &Arc<Self>, ev: LinkEvent) -> bool {
        if !matches!(ev, LinkEvent::End(_)) {
            lock(&self.state).last_recv = self.clock.now();
        }
        match ev {
            LinkEvent::Pong => {
                self.pong.notify_one();
                true
            }
            LinkEvent::End(code) => {
                self.fail(code);
                false
            }
            LinkEvent::Binary(bytes) => {
                let frame = match MuxFrame::decode(&bytes) {
                    Ok(f) if f.frame_type == FRAME_DATA || f.frame_type == FRAME_CLOSE => f,
                    // The relay never sends OPEN or a reserved type to a client: a protocol error ends the tunnel.
                    _ => {
                        self.end(close_code::RELAY_PROTOCOL);
                        return false;
                    }
                };
                if frame.frame_type == FRAME_CLOSE {
                    let inbox = lock(&self.state).streams.remove(&frame.sid);
                    if let Some(inbox) = inbox {
                        inbox.end(TunnelError::Closed(
                            frame.close_code().unwrap_or(close_code::NORMAL),
                        ));
                        self.arm_idle_if_empty();
                    }
                    return true;
                }
                let overflow = {
                    let mut st = lock(&self.state);
                    match st.streams.get(&frame.sid) {
                        // A frame for a session this side already closed.
                        None => false,
                        Some(inbox) => {
                            if inbox.push(frame.payload) {
                                false
                            } else {
                                if let Some(inbox) = st.streams.remove(&frame.sid) {
                                    inbox.end(TunnelError::Closed(close_code::TIMEOUT));
                                }
                                true
                            }
                        }
                    }
                };
                if overflow {
                    if let Some(link) = self.link.get() {
                        let _ = link.ctrl_tx.send(Message::Binary(
                            MuxFrame::close(frame.sid, close_code::TIMEOUT)
                                .encode()
                                .into(),
                        ));
                    }
                    self.arm_idle_if_empty();
                }
                true
            }
        }
    }

    /// Admits one session: a fresh SID and its OPEN frame. None when the tunnel ended, was retired or went stale.
    async fn open_stream(self: &Arc<Self>) -> Option<TunnelStream> {
        let link = self.link.get()?;
        let (sid, rx) = {
            let mut st = lock(&self.state);
            let now = self.clock.now();
            if st.ended
                || st.retired
                || now.stale(st.last_recv, self.cfg.stale_after, self.cfg.sleep_gap)
            {
                st.retired = true;
                drop(st);
                self.end_if_retired_and_empty();
                return None;
            }
            loop {
                st.next_sid = st.next_sid.wrapping_add(1);
                if st.next_sid != 0 && !st.streams.contains_key(&st.next_sid) {
                    break;
                }
            }
            let sid = st.next_sid;
            let (tx, rx) = inbox();
            st.streams.insert(sid, tx);
            st.idle_gen += 1;
            (sid, rx)
        };
        let stream = TunnelStream {
            sock: Arc::clone(self),
            sid,
            rx,
            closed: false,
        };
        if link
            .data_tx
            .send(Message::Binary(MuxFrame::open(sid).encode().into()))
            .await
            .is_err()
        {
            return None;
        }
        if let Some(t) = self.tunnels.upgrade() {
            t.tunnel_sessions.fetch_add(1, Ordering::Relaxed);
        }
        Some(stream)
    }

    fn forget(self: &Arc<Self>, sid: u32) {
        lock(&self.state).streams.remove(&sid);
        self.arm_idle_if_empty();
    }

    /// Starts the idle close of a tunnel without sessions (a retired one ends at once).
    fn arm_idle_if_empty(self: &Arc<Self>) {
        let generation = {
            let mut st = lock(&self.state);
            if !st.streams.is_empty() || st.ended {
                return;
            }
            if st.retired {
                drop(st);
                self.end(close_code::NORMAL);
                return;
            }
            st.idle_gen += 1;
            st.idle_gen
        };
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.end(close_code::NORMAL);
            return;
        };
        let me = Arc::clone(self);
        rt.spawn(async move {
            tokio::time::sleep(me.cfg.idle_close).await;
            let quiet = {
                let mut st = lock(&me.state);
                let quiet = st.idle_gen == generation && st.streams.is_empty() && !st.ended;
                if quiet {
                    st.retired = true;
                }
                quiet
            };
            if quiet {
                me.end(close_code::NORMAL);
            }
        });
    }
}

/// Dials `sock`'s socket. `verify` (a probe) also requires the relay to answer `ping` with `pong`.
async fn connect(sock: &Arc<TunnelSock>, verify: bool, timeout: Duration) -> Result<(), ProbeFail> {
    let deadline = tokio::time::Instant::now() + timeout;
    let ws =
        match tokio::time::timeout_at(deadline, upgrade(&sock.key, MAX_RELAY_MESSAGE + 64)).await {
            Ok(Ok(ws)) => ws,
            Ok(Err(UpgradeError::Status(s)))
                if (400..500).contains(&s) && !matches!(s, 401 | 403 | 429) =>
            {
                // 404 while the relay's switch is off.
                if let Some(t) = sock.tunnels.upgrade() {
                    mark_unsupported(&t, &sock.relay_url);
                }
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Refused);
            }
            // Unreachable, or a transient refusal: a socket per session would not do better, but it decides.
            Ok(Err(_)) | Err(_) => {
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Unreachable);
            }
        };
    if let Some(t) = sock.tunnels.upgrade() {
        t.tunnel_upgrades.fetch_add(1, Ordering::Relaxed);
    }
    lock(&sock.state).last_recv = sock.clock.now();
    let me = Arc::clone(sock);
    let link = Link::start(ws, &sock.cfg, move |ev| me.on_event(ev));
    let stop = link.stop.clone();
    let ctrl = link.ctrl_tx.clone();
    let _ = sock.link.set(link);
    if verify {
        // The first tunnel at a relay proves the relay speaks the contract's tunnel: ping is answered with pong.
        let _ = ctrl.send(Message::Text("ping".into()));
        let pong = tokio::select! {
            _ = sock.pong.notified() => true,
            _ = stop.canceled() => false,
            _ = tokio::time::sleep_until(deadline) => {
                // Upgraded but no pong in time: not the contract's tunnel (or not usable).
                if let Some(t) = sock.tunnels.upgrade() {
                    mark_unsupported(&t, &sock.relay_url);
                }
                sock.end(close_code::NORMAL);
                sock.set_ready(Err(TunnelError::Unsupported));
                return Err(ProbeFail::Refused);
            }
        };
        if !pong {
            let code = lock(&sock.state).end_code;
            if code == close_code::OFFLINE {
                // A tunnel to an offline node closes 4404 at once: the contract's answer, and the session's.
                sock.set_ready(Err(TunnelError::Closed(code)));
                return Err(ProbeFail::Offline);
            }
            if let Some(t) = sock.tunnels.upgrade() {
                mark_unsupported(&t, &sock.relay_url);
            }
            sock.set_ready(Err(TunnelError::Unsupported));
            return Err(ProbeFail::Refused);
        }
    }
    sock.set_ready(Ok(()));
    // Retired while it connected (marked first): it ends here, or with its last session.
    sock.end_if_retired_and_empty();
    Ok(())
}

/// One client session on a tunnel. Dropping it closes the session (1000); the tunnel and its other sessions stay.
pub struct TunnelStream {
    sock: Arc<TunnelSock>,
    sid: u32,
    rx: InboxRx,
    closed: bool,
}

impl std::fmt::Debug for TunnelStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelStream")
            .field("sid", &self.sid)
            .finish()
    }
}

impl TunnelStream {
    pub fn sid(&self) -> u32 {
        self.sid
    }

    fn live(&self) -> bool {
        let st = lock(&self.sock.state);
        !st.ended && st.streams.contains_key(&self.sid)
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        if payload.len() > MAX_SESSION_MESSAGE {
            return Err(TunnelError::MessageTooLarge);
        }
        if self.closed {
            return Err(TunnelError::Closed(close_code::NORMAL));
        }
        if !self.live() {
            return Err(TunnelError::Closed(lock(&self.sock.state).end_code));
        }
        let link = self
            .sock
            .link
            .get()
            .ok_or(TunnelError::Closed(close_code::ABNORMAL))?;
        link.data_tx
            .send(Message::Binary(
                MuxFrame::data(self.sid, payload).encode().into(),
            ))
            .await
            .map_err(|_| TunnelError::Closed(lock(&self.sock.state).end_code))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.limit.store(bytes, Ordering::Release);
    }

    /// Ends this session only (CLOSE on the tunnel, after any data already sent).
    pub async fn close(mut self, code: u16) {
        self.closed = true;
        if self.live() {
            if let Some(link) = self.sock.link.get() {
                let _ = link
                    .data_tx
                    .send(Message::Binary(
                        MuxFrame::close(self.sid, code).encode().into(),
                    ))
                    .await;
            }
        }
        self.sock.forget(self.sid);
    }
}

impl Drop for TunnelStream {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        if self.live() {
            if let Some(link) = self.sock.link.get() {
                let _ = link.ctrl_tx.send(Message::Binary(
                    MuxFrame::close(self.sid, close_code::NORMAL)
                        .encode()
                        .into(),
                ));
            }
        }
        self.sock.forget(self.sid);
    }
}

/// A `/v1/client/<nodeId>` socket: one session. Dropping it closes the socket (1000).
pub struct ClientSocket {
    link: Link,
    rx: InboxRx,
    closed: bool,
}

impl std::fmt::Debug for ClientSocket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientSocket").finish_non_exhaustive()
    }
}

impl ClientSocket {
    fn start(ws: Ws, cfg: &TunnelConfig) -> Self {
        let (tx, rx) = inbox();
        let ended = Arc::new(OnceLock::<u16>::new());
        let ctrl_slot: Arc<OnceLock<mpsc::UnboundedSender<Message>>> = Arc::new(OnceLock::new());
        let ctrl_for_reader = Arc::clone(&ctrl_slot);
        let link = Link::start(ws, cfg, move |ev| match ev {
            LinkEvent::Pong => true,
            LinkEvent::Binary(b) => {
                if ended.get().is_some() {
                    return false;
                }
                if tx.push(b) {
                    return true;
                }
                let _ = ended.set(close_code::TIMEOUT);
                tx.end(TunnelError::Closed(close_code::TIMEOUT));
                if let Some(ctrl) = ctrl_for_reader.get() {
                    let _ = ctrl.send(Message::Close(Some(CloseFrame {
                        code: CloseCode::from(close_code::TIMEOUT),
                        reason: "".into(),
                    })));
                }
                true
            }
            LinkEvent::End(code) => {
                if ended.set(code).is_ok() {
                    tx.end(TunnelError::Closed(code));
                }
                false
            }
        });
        let _ = ctrl_slot.set(link.ctrl_tx.clone());
        Self {
            link,
            rx,
            closed: false,
        }
    }

    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        if payload.len() > MAX_SESSION_MESSAGE {
            return Err(TunnelError::MessageTooLarge);
        }
        if self.closed || self.link.stop.is_canceled() {
            return Err(TunnelError::Closed(close_code::ABNORMAL));
        }
        self.link
            .data_tx
            .send(Message::Binary(payload.into()))
            .await
            .map_err(|_| TunnelError::Closed(close_code::ABNORMAL))
    }

    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        self.rx.recv().await
    }

    pub fn set_queue_limit(&self, bytes: usize) {
        self.rx.limit.store(bytes, Ordering::Release);
    }

    pub async fn close(mut self, code: u16) {
        self.closed = true;
        self.link.close(code);
    }
}

impl Drop for ClientSocket {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
            self.link.close(close_code::NORMAL);
        }
    }
}

/// One relay session: a tunnel session or a socket of its own.
#[derive(Debug)]
pub enum RelayConn {
    Tunnel(TunnelStream),
    Socket(ClientSocket),
}

impl RelayConn {
    pub fn is_tunnel(&self) -> bool {
        matches!(self, Self::Tunnel(_))
    }

    /// Sends one session message.
    pub async fn send(&self, payload: Vec<u8>) -> Result<(), TunnelError> {
        match self {
            Self::Tunnel(s) => s.send(payload).await,
            Self::Socket(s) => s.send(payload).await,
        }
    }

    /// The next session message, or the session's end.
    pub async fn recv(&mut self) -> Result<Vec<u8>, TunnelError> {
        match self {
            Self::Tunnel(s) => s.recv().await,
            Self::Socket(s) => s.recv().await,
        }
    }

    /// Raises (or lowers) the receive queue cap: 16 MiB once a handshake confirmed, except kind 0x04 sessions.
    pub fn set_queue_limit(&self, bytes: usize) {
        match self {
            Self::Tunnel(s) => s.set_queue_limit(bytes),
            Self::Socket(s) => s.set_queue_limit(bytes),
        }
    }

    pub async fn close(self, code: u16) {
        match self {
            Self::Tunnel(s) => s.close(code).await,
            Self::Socket(s) => s.close(code).await,
        }
    }
}

/// A relay session as a byte stream: every write becomes one session message (at most [MAX_SESSION_MESSAGE] bytes),
/// every message received is read in order. The session's end reads as EOF; dropping the stream closes the session
/// (1000). For carrying a protocol that frames itself (HTTP/1.1) straight over a relay session.
pub struct RelayIo {
    io: DuplexStream,
}

impl std::fmt::Debug for RelayIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayIo").finish_non_exhaustive()
    }
}

/// Bridges `conn` to a byte stream; the bridge task ends with the session or the stream.
pub fn relay_io(mut conn: RelayConn) -> RelayIo {
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let (mut rd, mut wr) = tokio::io::split(theirs);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            tokio::select! {
                n = rd.read(&mut buf) => match n {
                    Ok(0) | Err(_) => {
                        conn.close(close_code::NORMAL).await;
                        return;
                    }
                    Ok(n) => {
                        if conn.send(buf[..n].to_vec()).await.is_err() {
                            return;
                        }
                    }
                },
                m = conn.recv() => match m {
                    Ok(msg) => {
                        if wr.write_all(&msg).await.is_err() {
                            conn.close(close_code::NORMAL).await;
                            return;
                        }
                    }
                    Err(_) => {
                        let _ = wr.shutdown().await;
                        // Keep the stream readable until its owner drops it: its EOF is the session's end.
                        while matches!(rd.read(&mut buf).await, Ok(n) if n > 0) {}
                        return;
                    }
                },
            }
        }
    });
    RelayIo { io: ours }
}

impl AsyncRead for RelayIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl AsyncWrite for RelayIo {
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
