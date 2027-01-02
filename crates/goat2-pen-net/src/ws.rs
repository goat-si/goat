//! The WebSocket plumbing every relay socket of this crate shares: the environment (clock, TLS, jitter), the dial,
//! read ends and close codes, the shared writer, acks and the relay's refusal mapping.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/socket.go` (dialWS*, acker, statusCode, relayRefusal,
//! printableReason, canSendEntitlementToWS).

use crate::clock::{Cancel, Jitter, SharedClock, random_jitter, system_clock, timeout};
use crate::conn::{CloseError, LinkError, close_code};
use crate::limits::{ACK_EVERY, MAX_CLOSE_REASON};
use crate::proxy::{ProxyConfig, dial_tcp_via_route};
use crate::tls::TlsFailureLogLimiter;
pub use crate::tls::default_tls;
use futures_util::future::BoxFuture;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_proto::wire::format_ack;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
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

/// What every socket of this crate shares: the clock, the TLS settings, optional proxy routing and the jitter source.
#[derive(Clone)]
pub struct NetEnv {
    /// The clock every timer runs on.
    pub clock: SharedClock,
    /// The TLS client settings of `wss` sockets (Go `relay.TLSConfig`, the system roots when unset).
    pub tls: Arc<rustls::ClientConfig>,
    /// The backoff jitter.
    pub jitter: Jitter,
    /// Optional outbound proxy configuration for relay/tunnel/uplink dials (never used for `dial_direct`).
    pub proxy: Option<Arc<ProxyConfig>>,
    /// Per-key rate limiter for structured TLS handshake failure logs.
    pub tls_log_limiter: Arc<TlsFailureLogLimiter>,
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
    /// The system clock, webpki roots (TLS 1.2+ on ring), system proxy/PAC resolution, and process jitter.
    pub fn system() -> Self {
        let clock = system_clock();
        Self {
            tls_log_limiter: Arc::new(TlsFailureLogLimiter::new(
                clock.clone(),
                crate::tls::DEFAULT_TLS_LOG_WINDOW,
                crate::tls::DEFAULT_TLS_LOG_MAX_KEYS,
            )),
            clock,
            tls: default_tls(),
            jitter: random_jitter(),
            proxy: Some(crate::proxy::shared_system_proxy()),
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

    /// This environment with outbound proxy routing for relay/tunnel/uplink dials.
    pub fn with_proxy(mut self, proxy: Arc<ProxyConfig>) -> Self {
        self.proxy = Some(proxy);
        self
    }

    /// Disables outbound proxy routing on this environment.
    pub fn without_proxy(mut self) -> Self {
        self.proxy = None;
        self
    }

    /// This environment with a custom TLS handshake failure log rate limiter.
    pub fn with_tls_log_limiter(mut self, limiter: Arc<TlsFailureLogLimiter>) -> Self {
        self.tls_log_limiter = limiter;
        self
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

/// Dials a WebSocket: TCP (or `dial`, or `env.proxy` when `allow_proxy` is true), TLS 1.2+ for `wss`,
/// the upgrade with `headers`, no compression, no redirect, and a read limit of `read_limit` bytes per message.
pub(crate) async fn dial_ws(
    env: &NetEnv,
    ws_url: &str,
    headers: &[(String, String)],
    dial: Option<&DialFn>,
    allow_proxy: bool,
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
        Some(d) => d(addr.clone())
            .await
            .map_err(|e| DialError::Io(e.to_string()))?,
        None if allow_proxy && env.proxy.is_some() => {
            let proxy_cfg = env
                .proxy
                .as_ref()
                .ok_or_else(|| DialError::Io("missing proxy config".into()))?;
            let routes = proxy_cfg.resolve_routes(ws_url).await;
            let mut last_err = None;
            let mut connected = None;
            for route in &routes {
                match dial_tcp_via_route(
                    &host,
                    port,
                    route,
                    &proxy_cfg.tls,
                    &proxy_cfg.tls_log_limiter,
                    proxy_cfg.connect_timeout,
                )
                .await
                {
                    Ok(stream) => {
                        connected = Some(stream);
                        break;
                    }
                    Err(err) => last_err = Some(err),
                }
            }
            match connected {
                Some(stream) => stream,
                None => {
                    let msg = last_err
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| "no proxy route available".into());
                    return Err(DialError::Io(msg));
                }
            }
        }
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
            .map_err(|e| {
                let kind = env.tls_log_limiter.log_io_failure(&addr, &e);
                DialError::Io(format!("tls ({kind}): {e}"))
            })?;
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
    // The handshake keeps only the body bytes that came with the headers; the stream comes back after a refusal so the
    // rest of the body can be read (Go reads up to 256 bytes of it, socket.go:100-106).
    let slot = Arc::new(std::sync::Mutex::new(None));
    let io: BoxIo = Box::new(ReturnIo {
        inner: Some(io),
        slot: slot.clone(),
    });
    match tokio_tungstenite::client_async_with_config(req, io, Some(cfg)).await {
        Ok((ws, _)) => Ok(ws),
        Err(WsError::Http(resp)) => {
            let status = resp.status().as_u16();
            let headers = resp.headers();
            let chunked = headers
                .get(tokio_tungstenite::tungstenite::http::header::TRANSFER_ENCODING)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
            let length = headers
                .get(tokio_tungstenite::tungstenite::http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()?.trim().parse::<usize>().ok());
            let framing = if chunked {
                Framing::Chunked
            } else if let Some(n) = length {
                Framing::Length(n)
            } else {
                Framing::UntilClose
            };
            // 1xx, 204 and 304 answers and an empty length carry no body: nothing is read for them.
            let bodyless =
                (100..200).contains(&status) || status == 204 || status == 304 || length == Some(0);
            let mut raw = resp.body().clone().unwrap_or_default();
            let returned = slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if !bodyless && let Some(mut io) = returned {
                // coder/websocket reads the refusal body under its own 3 s bound (dial.go:149-161).
                let _ = timeout(
                    &*env.clock,
                    REFUSAL_BODY_WAIT,
                    read_refusal_body(&mut io, &mut raw, framing),
                )
                .await;
            }
            if has_not_live_member(&framing.decode(&raw).0) {
                return Err(DialError::NotLiveMember { status });
            }
            Err(DialError::Http { status })
        }
        Err(e) => Err(DialError::Io(e.to_string())),
    }
}

/// How much of a refused upgrade's body is read (Go `io.LimitReader(resp.Body, 256)`).
const REFUSAL_BODY: usize = 256;

/// How long the rest of a refused upgrade's body may take (coder/websocket@v1.8.14 `dial.go:149-161`).
pub(crate) const REFUSAL_BODY_WAIT: Duration = Duration::from_secs(3);

/// How a refused upgrade's body is framed.
#[derive(Debug, Clone, Copy)]
enum Framing {
    Length(usize),
    Chunked,
    UntilClose,
}

impl Framing {
    /// The decoded body so far (at most [`REFUSAL_BODY`] bytes) and whether all of what is wanted is in.
    fn decode(self, raw: &[u8]) -> (Vec<u8>, bool) {
        match self {
            Self::Length(n) => {
                let want = n.min(REFUSAL_BODY);
                (raw[..raw.len().min(want)].to_vec(), raw.len() >= want)
            }
            Self::UntilClose => (
                raw[..raw.len().min(REFUSAL_BODY)].to_vec(),
                raw.len() >= REFUSAL_BODY,
            ),
            Self::Chunked => dechunk(raw),
        }
    }
}

/// Decodes a chunked body as far as `raw` goes: the data and whether the last chunk (or 256 bytes) is in.
fn dechunk(raw: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        if out.len() >= REFUSAL_BODY {
            out.truncate(REFUSAL_BODY);
            return (out, true);
        }
        let Some(eol) = raw[at..].windows(2).position(|w| w == b"\r\n") else {
            return (out, false);
        };
        let line = String::from_utf8_lossy(&raw[at..at + eol]);
        let size_text = line.split(';').next().unwrap_or_default().trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else {
            return (out, true);
        };
        if size == 0 {
            return (out, true);
        }
        let start = at + eol + 2;
        let end = start.saturating_add(size);
        if raw.len() < end {
            out.extend_from_slice(&raw[start..]);
            out.truncate(REFUSAL_BODY);
            return (out, false);
        }
        out.extend_from_slice(&raw[start..end]);
        at = end + 2;
        if raw.len() < at {
            return (out, false);
        }
    }
}

fn has_not_live_member(body: &[u8]) -> bool {
    let head = &body[..body.len().min(REFUSAL_BODY)];
    head.to_ascii_lowercase()
        .windows(15)
        .any(|w| w == b"not-live-member")
}

/// Reads a refused upgrade's body until its framing says it is in, 256 decoded bytes, the marker, or the end of the
/// stream; the raw bytes read are capped at 8 KiB of chunk framing.
async fn read_refusal_body(io: &mut BoxIo, raw: &mut Vec<u8>, framing: Framing) {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 1024];
    loop {
        let (body, complete) = framing.decode(raw);
        if complete || has_not_live_member(&body) || raw.len() >= 8 << 10 {
            return;
        }
        match io.read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    }
}

/// A stream that hands its inner stream back to `slot` when the handshake drops it.
struct ReturnIo {
    inner: Option<BoxIo>,
    slot: Arc<std::sync::Mutex<Option<BoxIo>>>,
}

impl Drop for ReturnIo {
    fn drop(&mut self) {
        if let Some(io) = self.inner.take() {
            *self
                .slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(io);
        }
    }
}

impl AsyncRead for ReturnIo {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.inner.as_mut() {
            Some(io) => std::pin::Pin::new(io).poll_read(cx, buf),
            None => std::task::Poll::Ready(Ok(())),
        }
    }
}

impl AsyncWrite for ReturnIo {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.inner.as_mut() {
            Some(io) => std::pin::Pin::new(io).poll_write(cx, buf),
            None => std::task::Poll::Ready(Ok(0)),
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.inner.as_mut() {
            Some(io) => std::pin::Pin::new(io).poll_flush(cx),
            None => std::task::Poll::Ready(Ok(())),
        }
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.inner.as_mut() {
            Some(io) => std::pin::Pin::new(io).poll_shutdown(cx),
            None => std::task::Poll::Ready(Ok(())),
        }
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

    /// Flushes what the WebSocket layer queued (the answer to a peer's close frame), until the close handshake wait
    /// passes or `life` ends: a socket being cut never waits on it.
    pub(crate) async fn flush(&self, clock: &SharedClock, life: &Cancel) {
        let flush = timeout(&**clock, WS_CLOSE_HANDSHAKE_WAIT, async {
            if let Some(s) = self.sink.lock().await.as_mut() {
                let _ = s.flush().await;
            }
        });
        tokio::select! {
            _ = flush => {}
            () = life.cancelled() => {}
        }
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

    /// Counts n bytes and returns the ack text at once.
    pub fn add_now(&mut self, n: usize) -> String {
        self.total += n as u64;
        self.last = self.total;
        format_ack(self.total)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that answers with `chunks`, one per read, then ends, or with `hold` never answers again; it takes every
    /// write.
    struct Scripted(std::collections::VecDeque<Vec<u8>>, bool);

    impl AsyncRead for Scripted {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            match self.0.pop_front() {
                Some(c) => {
                    buf.put_slice(&c);
                    std::task::Poll::Ready(Ok(()))
                }
                None if self.1 => std::task::Poll::Pending,
                None => std::task::Poll::Ready(Ok(())),
            }
        }
    }

    impl AsyncWrite for Scripted {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    async fn refuse_on(
        env: NetEnv,
        chunks: Vec<&'static [u8]>,
        hold: bool,
    ) -> Result<Ws, DialError> {
        let chunks: std::collections::VecDeque<Vec<u8>> =
            chunks.into_iter().map(<[u8]>::to_vec).collect();
        let dial: DialFn = Arc::new(move |_| {
            let io: BoxIo = Box::new(Scripted(chunks.clone(), hold));
            Box::pin(async move { Ok(io) })
        });
        dial_ws(
            &env,
            "ws://relay.test/v1/node/n",
            &[],
            Some(&dial),
            false,
            1024,
        )
        .await
    }

    async fn refuse(chunks: Vec<&'static [u8]>) -> Result<Ws, DialError> {
        refuse_on(NetEnv::system(), chunks, false).await
    }

    #[tokio::test]
    async fn a_refusal_whose_body_comes_after_its_headers_is_still_not_live_member() {
        let head: &'static [u8] = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 16\r\n\r\n";
        // Headers in one read, the body in the next: the handshake has already returned when the body arrives.
        assert_eq!(
            refuse(vec![head, b"not-live-member\n"]).await.err(),
            Some(DialError::NotLiveMember { status: 403 })
        );
        assert_eq!(
            refuse(vec![
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 16\r\n\r\nnot-live-member\n"
            ])
            .await
            .err(),
            Some(DialError::NotLiveMember { status: 403 })
        );
        assert_eq!(
            refuse(vec![head, b"entitlement bad\n"]).await.err(),
            Some(DialError::Http { status: 403 })
        );
        // A chunked body is decoded: the marker split over two chunks and two reads is found.
        let chunked: &'static [u8] =
            b"HTTP/1.1 403 Forbidden\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert_eq!(
            refuse(vec![
                chunked,
                b"4\r\nnot-\r\n",
                b"b\r\nlive-member\r\n0\r\n\r\n"
            ])
            .await
            .err(),
            Some(DialError::NotLiveMember { status: 403 })
        );
        assert_eq!(
            refuse(vec![chunked, b"5\r\nnope\n\r\n0\r\n\r\n"])
                .await
                .err(),
            Some(DialError::Http { status: 403 })
        );
    }

    #[tokio::test]
    async fn a_bodyless_refusal_reads_nothing_and_a_silent_body_is_bounded_by_3_s() {
        let clock = crate::clock::ManualClock::new();
        let env = NetEnv::system().with_clock(clock.clone());
        // A 204 on a connection that stays open: no read is waited for.
        let r = refuse_on(env.clone(), vec![b"HTTP/1.1 204 No Content\r\n\r\n"], true).await;
        assert_eq!(r.err(), Some(DialError::Http { status: 204 }));
        // A 403 whose body never comes: the read ends after REFUSAL_BODY_WAIT on the clock.
        let task = tokio::spawn(refuse_on(
            env,
            vec![b"HTTP/1.1 403 Forbidden\r\nContent-Length: 16\r\n\r\n"],
            true,
        ));
        clock.wait_for_sleepers(1).await;
        assert_eq!(clock.next_sleep(), Some(REFUSAL_BODY_WAIT));
        clock.advance(REFUSAL_BODY_WAIT);
        assert_eq!(
            task.await.expect("join").err(),
            Some(DialError::Http { status: 403 })
        );
    }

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
