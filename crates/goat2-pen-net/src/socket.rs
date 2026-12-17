//! The client socket (`/v1/client`) and the dial race over relays, plus the WebSocket plumbing every relay socket of
//! this crate shares.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/socket.go`.

use crate::clock::{Cancel, Jitter, SharedClock, random_jitter, system_clock, timeout};
use crate::conn::{BoxConn, CloseError, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    ACK_EVERY, CLOSED_WITH_WAIT, DIAL_RACE_TIMEOUT, MAX_CLOSE_REASON, PING_INTERVAL,
    RELAY_READ_LIMIT, SILENCE_FACTOR,
};
use crate::tunnels::{TunnelOpen, Tunnels};
use futures_util::future::BoxFuture;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_proto::wire::{CHANNEL_CONTROL, CHANNEL_PARAM, format_ack, websocket_url};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

/// coder/websocket's own wait for each half of a close handshake (`github.com/coder/websocket@v1.8.14/close.go:185,199`),
/// which Go's `Close` calls inherit: the close frame's write, then the peer's answer.
pub(crate) const WS_CLOSE_HANDSHAKE_WAIT: Duration = Duration::from_secs(5);

/// A byte stream a WebSocket runs on.
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Io for T {}

/// A boxed [`Io`].
pub type BoxIo = Box<dyn Io>;

/// A TCP dialer that replaces the system one: it gets `host:port` from the URL as is and never resolves it through the
/// system resolver itself (Go `DialDirectVia`, a MagicDNS name pinned by `magicdns`; tests).
pub type DialFn = Arc<dyn Fn(String) -> BoxFuture<'static, std::io::Result<BoxIo>> + Send + Sync>;

/// A log sink.
pub type Logf = Arc<dyn Fn(&str) + Send + Sync>;

/// One stage of a race: the event, the relay URL and the time since the race started (Go `relay.Trace`).
pub type Trace = Arc<dyn Fn(&str, &str, Duration) + Send + Sync>;

pub(crate) type Ws = WebSocketStream<BoxIo>;
pub(crate) type WsRead = SplitStream<Ws>;

/// What every socket of this crate shares: the clock, the TLS settings and the jitter source.
#[derive(Clone)]
pub struct NetEnv {
    /// The clock every timer runs on.
    pub clock: SharedClock,
    /// The TLS client settings of `wss` sockets (Go `relay.TLSConfig`, the system roots when unset).
    pub tls: Arc<rustls::ClientConfig>,
    /// The backoff jitter.
    pub jitter: Jitter,
}

impl std::fmt::Debug for NetEnv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NetEnv").finish_non_exhaustive()
    }
}

impl Default for NetEnv {
    fn default() -> Self {
        Self::system()
    }
}

impl NetEnv {
    /// The system clock, the webpki roots (TLS 1.2 and 1.3 on ring) and the process random source.
    pub fn system() -> Self {
        Self {
            clock: system_clock(),
            tls: default_tls(),
            jitter: random_jitter(),
        }
    }

    /// This environment on another clock.
    pub fn with_clock(mut self, clock: SharedClock) -> Self {
        self.clock = clock;
        self
    }

    /// This environment with other TLS settings (a private CA in tests).
    pub fn with_tls(mut self, tls: Arc<rustls::ClientConfig>) -> Self {
        self.tls = tls;
        self
    }

    /// This environment with another jitter source.
    pub fn with_jitter(mut self, jitter: Jitter) -> Self {
        self.jitter = jitter;
        self
    }
}

/// The default TLS client settings: webpki roots, ring, TLS 1.2 and 1.3 (Go's `crypto/tls` minimum is 1.2).
pub fn default_tls() -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    .map(|b| b.with_root_certificates(roots).with_no_client_auth());
    match cfg {
        Ok(cfg) => Arc::new(cfg),
        // The ring provider supports both versions; this arm only keeps the function total.
        Err(_) => Arc::new(
            rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map(|b| {
                b.with_root_certificates(rustls::RootCertStore::empty())
                    .with_no_client_auth()
            })
            .unwrap_or_else(|e| panic!("ring TLS defaults: {e}")),
        ),
    }
}

/// Why a WebSocket dial failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DialError {
    /// A hosted relay refused this node: not a live member (Go `relay.ErrNotLiveMember`).
    #[error("relay: not-live-member")]
    NotLiveMember {
        /// The HTTP status.
        status: u16,
    },
    /// The upgrade was answered with another HTTP status.
    #[error("relay: upgrade refused with HTTP {status}")]
    Http {
        /// The HTTP status.
        status: u16,
    },
    /// The URL is not a relay URL.
    #[error("relay: {0}")]
    Url(String),
    /// The connection or the TLS or WebSocket handshake failed.
    #[error("relay: {0}")]
    Io(String),
}

impl DialError {
    /// The HTTP status of a refused upgrade, 0 otherwise.
    pub fn status(&self) -> u16 {
        match self {
            Self::NotLiveMember { status } | Self::Http { status } => *status,
            _ => 0,
        }
    }
}

impl From<DialError> for LinkError {
    fn from(e: DialError) -> Self {
        LinkError::Failed(e.to_string())
    }
}

/// Dials a WebSocket: TCP (or `dial`), TLS for `wss`, the upgrade with `headers`, no compression, no redirect, no
/// proxy, and a read limit of `read_limit` bytes per message.
pub(crate) async fn dial_ws(
    env: &NetEnv,
    ws_url: &str,
    headers: &[(String, String)],
    dial: Option<&DialFn>,
    read_limit: usize,
) -> Result<Ws, DialError> {
    let u = url::Url::parse(ws_url).map_err(|e| DialError::Url(e.to_string()))?;
    let tls = match u.scheme() {
        "wss" => true,
        "ws" => false,
        s => return Err(DialError::Url(format!("scheme {s:?}"))),
    };
    let host = u
        .host_str()
        .ok_or_else(|| DialError::Url("no host".into()))?
        .to_owned();
    let port = u
        .port_or_known_default()
        .unwrap_or(if tls { 443 } else { 80 });
    let addr = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let io: BoxIo = match dial {
        Some(d) => d(addr).await.map_err(|e| DialError::Io(e.to_string()))?,
        None => {
            let connect_host = host
                .trim_start_matches('[')
                .trim_end_matches(']')
                .to_owned();
            let tcp = tokio::net::TcpStream::connect((connect_host.as_str(), port))
                .await
                .map_err(|e| DialError::Io(e.to_string()))?;
            let _ = tcp.set_nodelay(true);
            Box::new(tcp)
        }
    };
    let io: BoxIo = if tls {
        let name_host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let name = rustls::pki_types::ServerName::try_from(name_host)
            .map_err(|e| DialError::Url(e.to_string()))?;
        let stream = tokio_rustls::TlsConnector::from(env.tls.clone())
            .connect(name, io)
            .await
            .map_err(|e| DialError::Io(format!("tls: {e}")))?;
        Box::new(stream)
    } else {
        io
    };
    let mut req = ws_url
        .into_client_request()
        .map_err(|e| DialError::Url(e.to_string()))?;
    for (k, v) in headers {
        let name = tokio_tungstenite::tungstenite::http::HeaderName::try_from(k.as_str())
            .map_err(|e| DialError::Url(e.to_string()))?;
        let value = HeaderValue::try_from(v.as_str()).map_err(|e| DialError::Url(e.to_string()))?;
        req.headers_mut().insert(name, value);
    }
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(read_limit))
        .max_frame_size(Some(read_limit));
    match tokio_tungstenite::client_async_with_config(req, io, Some(cfg)).await {
        Ok((ws, _)) => Ok(ws),
        Err(WsError::Http(resp)) => {
            let status = resp.status().as_u16();
            let body = resp.body().as_deref().unwrap_or_default();
            let head = &body[..body.len().min(256)];
            if head
                .to_ascii_lowercase()
                .windows(15)
                .any(|w| w == b"not-live-member")
            {
                return Err(DialError::NotLiveMember { status });
            }
            Err(DialError::Http { status })
        }
        Err(e) => Err(DialError::Io(e.to_string())),
    }
}

/// How a socket's reader ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ReadEnd {
    /// The peer closed with a code (and reason).
    Close(u16, String),
    /// The socket dropped, was cut, or the reader was cancelled.
    Dropped,
    /// A message past the read limit (the reader answers 1009).
    TooBig,
}

impl ReadEnd {
    /// Go `statusCode`: the peer's close code, 1006 otherwise.
    pub(crate) fn code(&self) -> u16 {
        match self {
            Self::Close(c, _) => *c,
            _ => close_code::ABNORMAL,
        }
    }
}

/// One message from a socket's reader, or how the reader ended. Ping and pong control frames are answered by the
/// WebSocket layer and reported as `Ok(None)`.
pub(crate) async fn read_message(read: &mut WsRead) -> Result<Option<Message>, ReadEnd> {
    match read_message_pongs(read).await {
        Ok(Some(Message::Pong(_))) => Ok(None),
        other => other,
    }
}

/// [`read_message`] that also reports the pongs of this side's own pings (the direct listener's keepalive).
pub(crate) async fn read_message_pongs(read: &mut WsRead) -> Result<Option<Message>, ReadEnd> {
    match read.next().await {
        Some(Ok(Message::Close(frame))) => Err(match frame {
            Some(f) => ReadEnd::Close(u16::from(f.code), f.reason.as_str().to_owned()),
            None => ReadEnd::Close(1005, String::new()),
        }),
        Some(Ok(m @ (Message::Text(_) | Message::Binary(_) | Message::Pong(_)))) => Ok(Some(m)),
        Some(Ok(_)) => Ok(None),
        Some(Err(WsError::Capacity(_))) => Err(ReadEnd::TooBig),
        Some(Err(_)) | None => Err(ReadEnd::Dropped),
    }
}

/// A socket's write half, shared by its senders; `None` once the socket was cut.
pub(crate) struct WsWriter {
    sink: tokio::sync::Mutex<Option<SplitSink<Ws, Message>>>,
}

impl WsWriter {
    pub(crate) fn new(sink: SplitSink<Ws, Message>) -> Arc<Self> {
        Arc::new(Self {
            sink: tokio::sync::Mutex::new(Some(sink)),
        })
    }

    /// Sends one message; fails when the socket is gone or `cancel` ends first.
    pub(crate) async fn send(&self, m: Message, cancel: &Cancel) -> Result<(), ()> {
        let write = async {
            let mut g = self.sink.lock().await;
            match g.as_mut() {
                Some(s) => s.send(m).await.map_err(|_| ()),
                None => Err(()),
            }
        };
        tokio::select! {
            r = write => r,
            () = cancel.cancelled() => Err(()),
        }
    }

    /// Sends a close frame with `code` (and an empty reason), bounded by `wait` on `clock`.
    pub(crate) async fn close_frame(&self, code: u16, clock: &SharedClock, wait: Duration) {
        let frame = CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        };
        let _ = timeout(&**clock, wait, async {
            let mut g = self.sink.lock().await;
            if let Some(s) = g.as_mut() {
                let _ = s.send(Message::Close(Some(frame))).await;
            }
        })
        .await;
    }

    /// Flushes what the WebSocket layer queued (the answer to a peer's close frame).
    pub(crate) async fn flush(&self, clock: &SharedClock) {
        let _ = timeout(&**clock, WS_CLOSE_HANDSHAKE_WAIT, async {
            if let Some(s) = self.sink.lock().await.as_mut() {
                let _ = s.flush().await;
            }
        })
        .await;
    }

    /// Drops the write half: with the reader gone too, the connection closes (Go `CloseNow`).
    pub(crate) async fn cut(&self) {
        self.sink.lock().await.take();
    }

    /// Drops the write half without waiting when a write holds it (the write's own end drops it then).
    pub(crate) fn try_cut(&self) {
        if let Ok(mut g) = self.sink.try_lock() {
            g.take();
        }
    }
}

/// Counts received relay bytes on arrival and acks every [`ACK_EVERY`] bytes (Go `relay.acker`).
#[derive(Debug, Default, Clone, Copy)]
pub struct Acker {
    total: u64,
    last: u64,
}

impl Acker {
    /// An acker that already counted `total` bytes (an uplink's challenge).
    pub fn starting_at(total: u64) -> Self {
        Self { total, last: 0 }
    }

    /// Counts `n` bytes and returns the ack text when one is due.
    pub fn add(&mut self, n: usize) -> Option<String> {
        self.total += n as u64;
        if self.total - self.last >= ACK_EVERY {
            self.last = self.total;
            return Some(format_ack(self.total));
        }
        None
    }

    /// Every byte counted.
    pub fn total(&self) -> u64 {
        self.total
    }
}

/// A relay's close reason kept for messages: printable ASCII only, at most 123 bytes, "refused" when nothing is left
/// (Go `printableReason`).
pub fn printable_reason(s: &str) -> String {
    let out: String = s
        .bytes()
        .filter(|c| (0x20..0x7f).contains(c))
        .take(MAX_CLOSE_REASON)
        .map(char::from)
        .collect();
    if out.is_empty() {
        "refused".into()
    } else {
        out
    }
}

/// Maps a client or tunnel socket's end to its close (Go `relayRefusal`): a 4401 that carries a reason is the relay
/// refusing the socket itself, reported as 4403 so a race goes on and a joiner never reads it as a member's refusal.
pub(crate) fn relay_refusal(end: &ReadEnd) -> CloseError {
    match end {
        ReadEnd::Close(code, reason) if *code == close_code::NOT_ADMITTED && !reason.is_empty() => {
            CloseError {
                code: close_code::RELAY_AUTH,
                reason: Some(printable_reason(reason)),
            }
        }
        other => CloseError::new(other.code()),
    }
}

/// Whether `ws_url` may receive a Bearer entitlement: `wss` anywhere, `ws` on loopback only.
pub fn can_send_entitlement(ws_url: &str) -> bool {
    let Ok(u) = url::Url::parse(ws_url) else {
        return false;
    };
    match u.scheme() {
        "wss" => u.host_str().is_some_and(|h| !h.is_empty()),
        "ws" => match u.host() {
            Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
            Some(url::Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// How a session is dialed (Go's context values `WithControl`, `WithEntitlement`, `WithTunnels`, `WithTrace`).
#[derive(Clone, Default)]
pub struct DialOptions {
    /// Declares a control session (`?channel=control`, contract "Relay metering").
    pub control: bool,
    /// A relay entitlement JWT sent as `Authorization: Bearer` on relay and tunnel upgrades, never on direct dials.
    pub entitlement: Option<String>,
    /// Shared v2 tunnels (the phone sets them, the node does not).
    pub tunnels: Option<Arc<Tunnels>>,
    /// Sees each stage of a race.
    pub trace: Option<Trace>,
}

impl std::fmt::Debug for DialOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialOptions")
            .field("control", &self.control)
            .field("entitlement", &self.entitlement.as_ref().map(|_| "<set>"))
            .field("tunnels", &self.tunnels.is_some())
            .finish_non_exhaustive()
    }
}

impl DialOptions {
    /// The trimmed entitlement, if any.
    pub fn entitlement(&self) -> Option<&str> {
        self.entitlement
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }
}

/// Stamps events with the time since it was made (Go `relay.Tracer`).
pub(crate) struct Tracer {
    trace: Option<Trace>,
    start: Instant,
    clock: SharedClock,
}

impl Tracer {
    pub(crate) fn new(trace: Option<Trace>, clock: &SharedClock) -> Arc<Self> {
        Arc::new(Self {
            trace,
            start: clock.now(),
            clock: clock.clone(),
        })
    }

    pub(crate) fn emit(&self, event: &str, relay: &str) {
        if let Some(t) = &self.trace {
            t(
                event,
                relay,
                self.clock.now().saturating_duration_since(self.start),
            );
        }
    }
}

/// How a relay socket ended, for a trace (Go `ClosedEvent`).
pub fn closed_event(err: &LinkError) -> String {
    match err.code() {
        0 => "failed".into(),
        c => format!("closed {c}"),
    }
}

/// Dials a client session to `node_id` through `relay_url`: on a shared tunnel when `opts` carries [`Tunnels`] and
/// the relay offers one, otherwise on a client socket of its own (Go `relay.Dial`).
pub async fn dial(
    env: &NetEnv,
    relay_url: &str,
    node_id: &str,
    opts: &DialOptions,
) -> Result<BoxConn, LinkError> {
    if let Some(t) = &opts.tunnels {
        match t.open(relay_url, node_id, opts).await {
            TunnelOpen::Conn(c) => return Ok(c),
            TunnelOpen::Failed(e) => return Err(e),
            TunnelOpen::Unsupported => {}
        }
    }
    Ok(dial_socket(env, relay_url, node_id, opts, Target::Relay, true).await?)
}

/// Dials a member's direct listener: as [`dial`], but the address comes from a member's record, so no entitlement,
/// no redirect, no proxy and no tunnel (Go `relay.DialDirect`).
pub async fn dial_direct(
    env: &NetEnv,
    listener_url: &str,
    node_id: &str,
) -> Result<BoxConn, LinkError> {
    Ok(dial_socket(
        env,
        listener_url,
        node_id,
        &DialOptions::default(),
        Target::Direct(None),
        true,
    )
    .await?)
}

/// [`dial_direct`] through `dial` (Go `relay.DialDirectVia`).
pub async fn dial_direct_via(
    env: &NetEnv,
    listener_url: &str,
    node_id: &str,
    dial: DialFn,
) -> Result<BoxConn, LinkError> {
    Ok(dial_socket(
        env,
        listener_url,
        node_id,
        &DialOptions::default(),
        Target::Direct(Some(dial)),
        true,
    )
    .await?)
}

pub(crate) enum Target {
    Relay,
    Direct(Option<DialFn>),
}

pub(crate) async fn dial_socket(
    env: &NetEnv,
    relay_url: &str,
    node_id: &str,
    opts: &DialOptions,
    target: Target,
    arm_watchdog: bool,
) -> Result<Arc<ClientConn>, DialError> {
    let mut u = websocket_url(relay_url, &format!("/v1/client/{node_id}"))
        .map_err(|e| DialError::Url(e.to_string()))?;
    if opts.control {
        u.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
    }
    let mut headers = Vec::new();
    let dial_fn = match &target {
        Target::Relay => {
            if can_send_entitlement(&u)
                && let Some(tok) = opts.entitlement()
            {
                headers.push(("Authorization".to_owned(), format!("Bearer {tok}")));
            }
            None
        }
        Target::Direct(d) => d.as_ref(),
    };
    let ws = dial_ws(env, &u, &headers, dial_fn, RELAY_READ_LIMIT).await?;
    let label = match target {
        Target::Relay => relay_url.to_owned(),
        Target::Direct(_) => crate::direct::DIRECT_LABEL.to_owned(),
    };
    Ok(ClientConn::start(
        env,
        ws,
        label,
        arm_watchdog.then_some(PING_INTERVAL),
        PING_INTERVAL,
    ))
}

/// A client socket: one relay session (Go `relay.clientConn`).
pub struct ClientConn {
    env: NetEnv,
    label: String,
    writer: Arc<WsWriter>,
    inbox: Inbox,
    /// Ends the socket's reader, pinger and watchdog (Go `c.ctx`).
    life: Cancel,
    /// Ends when the reader has ended (Go `c.done`).
    done: Cancel,
    /// Ends on the first "pong" (Go `c.pong`).
    pong: Cancel,
    heard: Mutex<Instant>,
    watchdog: Mutex<Option<Cancel>>,
    closed: AtomicBool,
}

impl std::fmt::Debug for ClientConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConn")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl ClientConn {
    fn start(
        env: &NetEnv,
        ws: Ws,
        label: String,
        watchdog: Option<Duration>,
        ping_every: Duration,
    ) -> Arc<Self> {
        let (sink, read) = ws.split();
        let c = Arc::new(Self {
            env: env.clone(),
            label,
            writer: WsWriter::new(sink),
            inbox: Inbox::new(),
            life: Cancel::new(),
            done: Cancel::new(),
            pong: Cancel::new(),
            heard: Mutex::new(env.clock.now()),
            watchdog: Mutex::new(None),
            closed: AtomicBool::new(false),
        });
        if let Some(every) = watchdog {
            c.start_watchdog(every);
        }
        tokio::spawn(Self::read_loop(c.clone(), read));
        tokio::spawn(pinger(
            env.clock.clone(),
            c.writer.clone(),
            c.life.clone(),
            ping_every,
        ));
        c
    }

    /// Arms the inbound-activity watchdog (twice `every`); any inbound message resets it.
    pub(crate) fn start_watchdog(self: &Arc<Self>, every: Duration) {
        let every = if every.is_zero() {
            PING_INTERVAL
        } else {
            every
        };
        let mut slot = self
            .watchdog
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_some() || self.life.is_cancelled() {
            return;
        }
        let stop = self.life.child();
        *slot = Some(stop.clone());
        *self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
        let me = Arc::downgrade(self);
        let clock = self.env.clock.clone();
        tokio::spawn(async move {
            loop {
                let Some(c) = me.upgrade() else { return };
                let due = *c
                    .heard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    + every * SILENCE_FACTOR;
                let now = clock.now();
                if now >= due {
                    // Silent for two intervals: the path died without a close.
                    c.life.cancel();
                    return;
                }
                drop(c);
                let sleep = clock.sleep(due - now);
                tokio::select! {
                    () = sleep => {}
                    () = stop.cancelled() => return,
                }
            }
        });
    }

    fn heard(&self) {
        *self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
    }

    async fn read_loop(self: Arc<Self>, mut read: WsRead) {
        let mut ack = Acker::default();
        loop {
            let m = tokio::select! {
                m = read_message(&mut read) => m,
                () = self.life.cancelled() => Err(ReadEnd::Dropped),
            };
            let m = match m {
                Ok(Some(m)) => m,
                // Control frames are not messages: Go's reader never returns them, so they are not life.
                Ok(None) => continue,
                Err(end) => {
                    if end == ReadEnd::TooBig {
                        self.writer
                            .close_frame(
                                close_code::MESSAGE_TOO_BIG,
                                &self.env.clock,
                                WS_CLOSE_HANDSHAKE_WAIT,
                            )
                            .await;
                    }
                    if matches!(end, ReadEnd::Close(..)) {
                        self.writer.flush(&self.env.clock).await;
                    }
                    self.inbox.fail(LinkError::Closed(relay_refusal(&end)));
                    break;
                }
            };
            self.heard();
            match m {
                Message::Text(t) if t.as_str() == "pong" => self.pong.cancel(),
                Message::Binary(p) => {
                    if let Some(a) = ack.add(p.len())
                        && self
                            .writer
                            .send(Message::text(a), &self.life)
                            .await
                            .is_err()
                    {
                        self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                        break;
                    }
                    if !self.inbox.push(p.to_vec()) {
                        let me = self.clone();
                        tokio::spawn(async move { me.close_with(close_code::TIMEOUT).await });
                        self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(w) = self
            .watchdog
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            w.cancel();
        }
        self.life.cancel();
        drop(read);
        self.writer.try_cut();
        self.done.cancel();
    }

    /// The close a failed write ran into: the code the reader received, or 1006 when none arrives within 1 s.
    async fn closed_with(&self) -> LinkError {
        let _ = timeout(&*self.env.clock, CLOSED_WITH_WAIT, self.done.cancelled()).await;
        match self.inbox.terminal() {
            Some(e @ LinkError::Closed(_)) => e,
            _ => LinkError::closed(close_code::ABNORMAL),
        }
    }

    /// Writes "ping" (the race's liveness check).
    pub(crate) async fn ping(&self) -> Result<(), ()> {
        self.writer.send(Message::text("ping"), &self.life).await
    }

    pub(crate) fn pong(&self) -> &Cancel {
        &self.pong
    }

    pub(crate) fn done(&self) -> &Cancel {
        &self.done
    }

    pub(crate) fn terminal(&self) -> Option<LinkError> {
        self.inbox.terminal()
    }

    async fn close_with(&self, code: u16) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inbox.drop_all(LinkError::LocalClosed);
        self.writer
            .close_frame(code, &self.env.clock, WS_CLOSE_HANDSHAKE_WAIT)
            .await;
        let _ = timeout(
            &*self.env.clock,
            WS_CLOSE_HANDSHAKE_WAIT,
            self.done.cancelled(),
        )
        .await;
        self.life.cancel();
        self.done.cancelled().await;
        self.writer.cut().await;
    }
}

/// Pings every `every` until `life` ends (Go `pinger`: the first ping after one interval).
async fn pinger(clock: SharedClock, writer: Arc<WsWriter>, life: Cancel, every: Duration) {
    loop {
        let tick = clock.sleep(every);
        tokio::select! {
            () = tick => {}
            () = life.cancelled() => return,
        }
        if writer.send(Message::text("ping"), &life).await.is_err() {
            return;
        }
    }
}

impl Link for ClientConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            if self
                .writer
                .send(Message::binary(p.to_vec()), &self.life)
                .await
                .is_err()
            {
                return Err(self.closed_with().await);
            }
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(self.close_with(code))
    }
}

impl Conn for ClientConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(self.label.clone())
    }
}

/// Called once every socket of a race is resolved, with the relays whose sockets connected and were closed with 1000.
pub type Settled = Arc<dyn Fn(Vec<String>) + Send + Sync>;

/// One dialer's race options; the default uses Go's defaults (Go `relay.Racer`).
#[derive(Clone, Default)]
pub struct Racer {
    /// The bound of the whole race ([`DIAL_RACE_TIMEOUT`] when `None`).
    pub timeout: Option<Duration>,
    /// Sees the closed losers once the race is resolved.
    pub settled: Option<Settled>,
    /// Sees each stage; when `None` the options' trace does.
    pub trace: Option<Trace>,
}

/// A race that lost to another relay (Go `errLost`).
const ERR_LOST: &str = "relay: another relay answered first";

struct RaceResult {
    conn: Option<Arc<ClientConn>>,
    url: String,
    err: Option<LinkError>,
}

/// Cancels a token when dropped unless disarmed.
struct CancelOnDrop(Option<Cancel>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.cancel();
        }
    }
}

impl Racer {
    /// Opens one client socket per relay in parallel, sends ping on each and keeps the first that answers pong; every
    /// other socket that connects is closed with 1000 before any other byte. A relay where the node is offline closes
    /// 4404 before any pong, so it never wins. Losers finish their dial within the race's bound (Go `Racer.Dial`).
    pub async fn dial(
        &self,
        env: &NetEnv,
        relays: &[String],
        node_id: &str,
        opts: &DialOptions,
    ) -> Result<(BoxConn, String), LinkError> {
        if relays.is_empty() {
            return Err(LinkError::Failed("relay: no relays".into()));
        }
        let bound = self
            .timeout
            .filter(|d| !d.is_zero())
            .unwrap_or(DIAL_RACE_TIMEOUT);
        let tracer = Tracer::new(
            self.trace.clone().or_else(|| opts.trace.clone()),
            &env.clock,
        );
        let race = Cancel::new();
        let mut guard = CancelOnDrop(Some(race.clone()));
        {
            let race = race.clone();
            let clock = env.clock.clone();
            tokio::spawn(async move {
                let s = clock.sleep(bound);
                tokio::select! {
                    () = s => race.cancel(),
                    () = race.cancelled() => {}
                }
            });
        }
        let decided = Cancel::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<RaceResult>(relays.len());
        let socket_opts = DialOptions {
            control: opts.control,
            entitlement: opts.entitlement.clone(),
            tunnels: None,
            trace: None,
        };
        for u in relays {
            let (env, u, node_id, tx, race, decided, tracer, socket_opts) = (
                env.clone(),
                u.clone(),
                node_id.to_owned(),
                tx.clone(),
                race.clone(),
                decided.clone(),
                tracer.clone(),
                socket_opts.clone(),
            );
            tokio::spawn(async move {
                // The race pings each socket itself, so it dials sockets of its own (never a tunnel session); the
                // watchdog starts only on the winner.
                let dialed = tokio::select! {
                    r = dial_socket(&env, &u, &node_id, &socket_opts, Target::Relay, false) => r,
                    () = race.cancelled() => Err(DialError::Io("dial cancelled".into())),
                };
                let c = match dialed {
                    Ok(c) => c,
                    Err(e) => {
                        tracer.emit(
                            if race.is_cancelled() {
                                "cancelled"
                            } else {
                                "failed"
                            },
                            &u,
                        );
                        let _ = tx
                            .send(RaceResult {
                                conn: None,
                                url: u,
                                err: Some(e.into()),
                            })
                            .await;
                        return;
                    }
                };
                tracer.emit("ws", &u);
                if c.ping().await.is_err() {
                    // A relay with no uplink for the node may close 4404 before the ping goes out.
                    let err = c.closed_with().await;
                    tracer.emit(&closed_event(&err), &u);
                    let _ = tx
                        .send(RaceResult {
                            conn: Some(c),
                            url: u,
                            err: Some(err),
                        })
                        .await;
                    return;
                }
                let res = tokio::select! {
                    () = c.pong().cancelled() => {
                        tracer.emit("pong", &u);
                        RaceResult { conn: Some(c), url: u, err: None }
                    }
                    () = c.done().cancelled() => {
                        let err = match c.terminal() {
                            Some(e @ LinkError::Closed(_)) => e,
                            _ => LinkError::closed(close_code::ABNORMAL),
                        };
                        tracer.emit(&closed_event(&err), &u);
                        RaceResult { conn: None, url: u, err: Some(err) }
                    }
                    () = decided.cancelled() => RaceResult { conn: Some(c), url: u, err: Some(LinkError::Failed(ERR_LOST.into())) },
                    () = race.cancelled() => RaceResult { conn: Some(c), url: u, err: Some(LinkError::Failed("race timed out".into())) },
                };
                let _ = tx.send(res).await;
            });
        }
        drop(tx);
        let mut errs = Vec::new();
        let mut closed = Vec::new();
        for i in 0..relays.len() {
            let Some(r) = rx.recv().await else { break };
            if r.err.is_none()
                && let Some(c) = r.conn
            {
                tracer.emit("winner", &r.url);
                decided.cancel();
                c.start_watchdog(PING_INTERVAL);
                guard.0 = None;
                let left = relays.len() - i - 1;
                let (settled, tracer) = (self.settled.clone(), tracer.clone());
                tokio::spawn(async move {
                    for _ in 0..left {
                        if let Some(r) = rx.recv().await
                            && let Some(c) = r.conn
                        {
                            c.close_with(close_code::NORMAL).await;
                            tracer.emit("loser closed", &r.url);
                            closed.push(r.url);
                        }
                    }
                    race.cancel();
                    if let Some(s) = settled {
                        s(closed);
                    }
                });
                return Ok((c as BoxConn, r.url));
            }
            if let Some(c) = r.conn {
                c.close_with(close_code::NORMAL).await;
                closed.push(r.url.clone());
            }
            errs.push(
                r.err
                    .unwrap_or_else(|| LinkError::Failed("relay: no answer".into())),
            );
        }
        race.cancel();
        if let Some(s) = &self.settled {
            s(closed);
        }
        if let Some(off) = errs.iter().find(|e| e.code() == close_code::OFFLINE) {
            return Err(off.clone());
        }
        Err(errs
            .pop()
            .unwrap_or_else(|| LinkError::Failed("relay: no relays".into())))
    }
}

/// Races `relays` with the default options (Go `relay.DialRace`).
pub async fn dial_race(
    env: &NetEnv,
    relays: &[String],
    node_id: &str,
) -> Result<(BoxConn, String), LinkError> {
    Racer::default()
        .dial(env, relays, node_id, &DialOptions::default())
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acks_count_every_byte_and_fire_every_64_kib() {
        let mut a = Acker::starting_at(32);
        assert_eq!(a.add(65_000), None);
        assert_eq!(a.add(504).as_deref(), Some("a:65536"));
        assert_eq!(a.add(65_535), None);
        assert_eq!(a.add(1).as_deref(), Some("a:131072"));
        assert_eq!(a.total(), 131_072);
    }

    #[test]
    fn a_4401_with_a_reason_is_the_relay_s_own_refusal_4403() {
        let refused = relay_refusal(&ReadEnd::Close(4401, "entitlement\u{7}expired".into()));
        assert_eq!(
            refused,
            CloseError {
                code: 4403,
                reason: Some("entitlementexpired".into())
            }
        );
        assert_eq!(
            relay_refusal(&ReadEnd::Close(4401, String::new())),
            CloseError::new(4401)
        );
        assert_eq!(
            relay_refusal(&ReadEnd::Close(4404, "offline".into())),
            CloseError::new(4404)
        );
        assert_eq!(relay_refusal(&ReadEnd::Dropped), CloseError::new(1006));
        assert_eq!(printable_reason("\u{1}\u{2}"), "refused");
        assert_eq!(printable_reason(&"x".repeat(300)).len(), 123);
    }

    #[test]
    fn entitlements_go_to_wss_and_loopback_ws_only() {
        assert!(can_send_entitlement("wss://relay.example/v1/client/n"));
        assert!(can_send_entitlement("ws://127.0.0.1:8080/v1/client/n"));
        assert!(can_send_entitlement("ws://[::1]:8080/v1/client/n"));
        assert!(can_send_entitlement("ws://LOCALHOST/v1/client/n"));
        assert!(!can_send_entitlement("ws://10.0.0.5/v1/client/n"));
        assert!(!can_send_entitlement("http://127.0.0.1/"));
    }
}
