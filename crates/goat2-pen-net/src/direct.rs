//! The direct listener's mechanics and rate limits (`DirectServer`).
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/direct.go`.
//!
//! A node's direct listener serves the client path of a relay (`/v1/client/<nodeId>`) for this node only, each WebSocket
//! one session, so a client dials it as it dials a relay where the node is online. Sessions go to the accept queue like
//! an uplink's. The Noise layer authenticates: the listener admits sockets, never members.

use crate::clock::{Cancel, timeout};
use crate::conn::{BoxConn, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    DIRECT_CLOSE_WAIT, DIRECT_FIRST_MESSAGE, DIRECT_FIRST_MESSAGE_TIMEOUT,
    DIRECT_GLOBAL_HANDSHAKE_BURST, DIRECT_GLOBAL_HANDSHAKE_RATE, DIRECT_HANDSHAKE_BURST,
    DIRECT_HANDSHAKE_RATE, DIRECT_IDLE_TIMEOUT, DIRECT_MAX_BUCKETS, DIRECT_MAX_CONNS,
    DIRECT_MAX_PENDING, DIRECT_MAX_PENDING_PER_ADDR, DIRECT_MAX_PER_ADDR, DIRECT_MAX_SESSIONS,
    DIRECT_PENDING_TIMEOUT, DIRECT_PING_INTERVAL, DIRECT_PONG_TIMEOUT, DIRECT_WRITE_TIMEOUT,
    MAX_MESSAGE,
};
use crate::socket::{BoxIo, Logf, NetEnv, ReadEnd, Ws, WsWriter, read_message_pongs};
use crate::uplink::AcceptQueue;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use goat2_pen_proto::wire::parse_ack;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::{Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::Notify;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

/// The path label of a session that came in on the direct listener (where a relay session names its relay URL).
pub const DIRECT_LABEL: &str = "direct";

/// A token bucket refilling `rate` tokens per second up to `burst`.
#[derive(Debug, Clone, Copy)]
struct TokenBucket {
    tokens: f64,
    at: Instant,
}

impl TokenBucket {
    fn refill(&mut self, now: Instant, burst: f64, rate: f64) {
        let d = now.saturating_duration_since(self.at).as_secs_f64();
        if d > 0.0 {
            self.tokens = burst.min(self.tokens + d * rate);
        }
        self.at = now;
    }
}

/// A remote address's IP without its zone, IPv4 for a mapped address, or its /64 for IPv6 (Go `addrKey`).
pub fn addr_key(remote: SocketAddr) -> String {
    match remote.ip() {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = v6.segments();
                format!("{}/64", Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

/// A peer on a private network: loopback, RFC 1918 and fc00::/7 (Tailscale's ULA included), link-local, and
/// 100.64.0.0/10 (Tailscale's IPv4 range) (Go `relay.PrivatePeer`, which takes `ip:port`).
pub fn private_peer(remote: &str) -> bool {
    // Go's netip.ParseAddrPort takes a zone ("[fe80::1%en0]:1") and the check drops it.
    let unzoned = match (remote.find('%'), remote.find(']')) {
        (Some(p), Some(b)) if remote.starts_with('[') && p < b => {
            format!("{}{}", &remote[..p], &remote[b..])
        }
        _ => remote.to_owned(),
    };
    let Ok(addr) = unzoned.parse::<SocketAddr>() else {
        return false;
    };
    private_ip(addr.ip())
}

fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || (a == 169 && b == 254)
                || (a == 100 && (64..128).contains(&b))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return private_ip(IpAddr::V4(v4));
            }
            let s0 = v6.segments()[0];
            v6.is_loopback() || (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
        }
    }
}

/// The direct listener's options (Go `relay.DirectServer` fields).
#[derive(Clone)]
pub struct DirectOptions {
    /// This node's id.
    pub node_id: String,
    /// This node's Noise public key, base64url.
    pub noise_pub: String,
    /// Where answered and pending sessions go.
    pub accept: Arc<AcceptQueue>,
    /// Ends every socket and handoff (the daemon's run).
    pub life: Cancel,
    /// Logs refused sockets.
    pub logf: Option<Logf>,
    /// Closes, at accept and before any request is read, every connection from outside the private networks.
    pub private_peers_only: bool,
    /// Replaces [`DIRECT_PING_INTERVAL`] when above zero (tests).
    pub ping_interval: Duration,
    /// Replaces [`DIRECT_PONG_TIMEOUT`] when above zero (tests).
    pub pong_timeout: Duration,
}

/// A node's direct listener (Go `relay.DirectServer`).
pub struct DirectServer {
    opts: DirectOptions,
    env: NetEnv,
    st: Mutex<ServerState>,
    live_changed: Notify,
    conns: Arc<Mutex<ConnCounts>>,
}

#[derive(Default)]
struct ServerState {
    pending: usize,
    active: usize,
    live: usize,
    stopping: bool,
    pending_by_addr: HashMap<String, usize>,
    buckets: HashMap<String, TokenBucket>,
    global: Option<TokenBucket>,
}

#[derive(Default)]
struct ConnCounts {
    total: usize,
    per_addr: HashMap<String, usize>,
}

impl std::fmt::Debug for DirectServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectServer")
            .field("node", &self.opts.node_id)
            .finish_non_exhaustive()
    }
}

impl ServerState {
    fn unpend(&mut self, key: &str) {
        self.pending = self.pending.saturating_sub(1);
        if let Some(n) = self.pending_by_addr.get_mut(key) {
            *n -= 1;
            if *n == 0 {
                self.pending_by_addr.remove(key);
            }
        }
    }
}

impl DirectServer {
    /// A listener for `opts.node_id`.
    pub fn new(env: NetEnv, opts: DirectOptions) -> Arc<Self> {
        Arc::new(Self {
            opts,
            env,
            st: Mutex::new(ServerState::default()),
            live_changed: Notify::new(),
            conns: Arc::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ServerState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn logf(&self, line: &str) {
        if let Some(f) = &self.opts.logf {
            f(line);
        }
    }

    fn keepalive(&self) -> (Duration, Duration) {
        let every = if self.opts.ping_interval.is_zero() {
            DIRECT_PING_INTERVAL
        } else {
            self.opts.ping_interval
        };
        let wait = if self.opts.pong_timeout.is_zero() {
            DIRECT_PONG_TIMEOUT
        } else {
            self.opts.pong_timeout
        };
        (every, wait)
    }

    /// Takes one token from `key`'s bucket and the listener's; false (nothing taken) when either is empty.
    pub fn take_handshake(&self, key: &str) -> bool {
        let now = self.env.clock.now();
        let mut st = self.lock();
        let global = st.global.get_or_insert(TokenBucket {
            tokens: f64::from(DIRECT_GLOBAL_HANDSHAKE_BURST),
            at: now,
        });
        global.refill(
            now,
            f64::from(DIRECT_GLOBAL_HANDSHAKE_BURST),
            f64::from(DIRECT_GLOBAL_HANDSHAKE_RATE),
        );
        if !st.buckets.contains_key(key) {
            if st.buckets.len() >= DIRECT_MAX_BUCKETS && !Self::forget_full_bucket(&mut st, now) {
                return false;
            }
            st.buckets.insert(
                key.to_owned(),
                TokenBucket {
                    tokens: f64::from(DIRECT_HANDSHAKE_BURST),
                    at: now,
                },
            );
        }
        let global_tokens = st.global.map_or(0.0, |g| g.tokens);
        let Some(b) = st.buckets.get_mut(key) else {
            return false;
        };
        b.refill(
            now,
            f64::from(DIRECT_HANDSHAKE_BURST),
            f64::from(DIRECT_HANDSHAKE_RATE),
        );
        if b.tokens < 1.0 || global_tokens < 1.0 {
            return false;
        }
        b.tokens -= 1.0;
        if let Some(g) = st.global.as_mut() {
            g.tokens -= 1.0;
        }
        true
    }

    fn give_back_handshake(&self, key: &str) {
        let mut st = self.lock();
        if let Some(g) = st.global.as_mut() {
            g.tokens = f64::from(DIRECT_GLOBAL_HANDSHAKE_BURST).min(g.tokens + 1.0);
        }
        if let Some(b) = st.buckets.get_mut(key) {
            b.tokens = f64::from(DIRECT_HANDSHAKE_BURST).min(b.tokens + 1.0);
        }
    }

    fn forget_full_bucket(st: &mut ServerState, now: Instant) -> bool {
        let mut full = None;
        for (k, b) in &mut st.buckets {
            b.refill(
                now,
                f64::from(DIRECT_HANDSHAKE_BURST),
                f64::from(DIRECT_HANDSHAKE_RATE),
            );
            if b.tokens >= f64::from(DIRECT_HANDSHAKE_BURST) {
                full = Some(k.clone());
                break;
            }
        }
        full.is_some_and(|k| st.buckets.remove(&k).is_some())
    }

    /// Counts one upgrade as live until `leave`; false once the server is stopping.
    fn enter(&self) -> bool {
        let mut st = self.lock();
        if st.stopping || self.opts.life.is_cancelled() {
            return false;
        }
        st.live += 1;
        true
    }

    fn leave(&self) {
        let mut st = self.lock();
        st.live -= 1;
        if st.live == 0 {
            self.live_changed.notify_waiters();
        }
    }

    /// Runs `f` as one of the server's socket tasks; false (not run) once `wait` started, and for a new socket also
    /// once the server's life ended.
    fn go_live(self: &Arc<Self>, fresh: bool, f: BoxFuture<'static, ()>) -> bool {
        {
            let mut st = self.lock();
            if st.stopping || (fresh && self.opts.life.is_cancelled()) {
                return false;
            }
            st.live += 1;
        }
        let me = self.clone();
        tokio::spawn(async move {
            f.await;
            me.leave();
        });
        true
    }

    /// Stops taking sockets and returns once every socket's tasks have ended; call it after the server's life ended
    /// (each socket then closes within [`DIRECT_CLOSE_WAIT`]).
    pub async fn wait(&self) {
        loop {
            let n = self.live_changed.notified();
            {
                let mut st = self.lock();
                st.stopping = true;
                if st.live == 0 {
                    return;
                }
            }
            n.await;
        }
    }

    fn reserve(&self, key: &str) -> bool {
        let mut st = self.lock();
        if st.pending >= DIRECT_MAX_PENDING
            || st.pending_by_addr.get(key).copied().unwrap_or(0) >= DIRECT_MAX_PENDING_PER_ADDR
        {
            return false;
        }
        st.pending += 1;
        *st.pending_by_addr.entry(key.to_owned()).or_default() += 1;
        true
    }

    /// The pending and answered sockets.
    pub fn counts(&self) -> (usize, usize) {
        let st = self.lock();
        (st.pending, st.active)
    }

    /// The TCP connections held (tests).
    pub fn connections(&self) -> usize {
        self.conns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .total
    }

    /// Serves `listener` until the server's life ends: TCP caps from accept ([`DIRECT_MAX_CONNS`] in all,
    /// [`DIRECT_MAX_PER_ADDR`] per address, counted until the connection closes, upgraded sockets included), one
    /// bounded HTTP/1.1 request per connection, no keep-alive.
    pub async fn serve(self: &Arc<Self>, listener: tokio::net::TcpListener) {
        loop {
            let accepted = tokio::select! {
                a = listener.accept() => a,
                () = self.opts.life.cancelled() => return,
            };
            let Ok((tcp, remote)) = accepted else {
                continue;
            };
            if self.opts.private_peers_only && !private_ip(remote.ip()) {
                continue;
            }
            let key = addr_key(remote);
            {
                let mut c = self
                    .conns
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if c.total >= DIRECT_MAX_CONNS
                    || c.per_addr.get(&key).copied().unwrap_or(0) >= DIRECT_MAX_PER_ADDR
                {
                    continue;
                }
                c.total += 1;
                *c.per_addr.entry(key.clone()).or_default() += 1;
            }
            let _ = tcp.set_nodelay(true);
            let io = CountedTcp {
                inner: tcp,
                counts: self.conns.clone(),
                key: key.clone(),
            };
            let me = self.clone();
            tokio::spawn(async move { me.serve_conn(io, remote).await });
        }
    }

    async fn serve_conn(self: Arc<Self>, io: CountedTcp, remote: SocketAddr) {
        let me = self.clone();
        let svc = hyper::service::service_fn(move |req| {
            let me = me.clone();
            async move { Ok::<_, std::convert::Infallible>(me.handle(req, remote)) }
        });
        let conn = hyper::server::conn::http1::Builder::new()
            .keep_alive(false)
            .max_buf_size(8 << 10)
            .serve_connection(TokioIo::new(io), svc)
            .with_upgrades();
        // The request (headers and body) and its answer are bounded; an upgraded socket keeps its own timers.
        let _ = timeout(&*self.env.clock, DIRECT_PENDING_TIMEOUT, conn).await;
    }

    fn handle(
        self: &Arc<Self>,
        mut req: Request<Incoming>,
        remote: SocketAddr,
    ) -> Response<Full<Bytes>> {
        let path = req.uri().path().to_owned();
        if path == "/v1/node" {
            if req.method() != hyper::Method::GET {
                let mut r = text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
                r.headers_mut()
                    .insert(header::ALLOW, header::HeaderValue::from_static("GET"));
                return r;
            }
            // Go's json.Encoder on a map: keys sorted, then a newline.
            let body =
                serde_json::json!({"node": self.opts.node_id, "noisePub": self.opts.noise_pub})
                    .to_string()
                    + "\n";
            return json(body);
        }
        if path == "/healthz" {
            return json("{\"direct\":true,\"ok\":true}\n".to_owned());
        }
        if path != format!("/v1/client/{}", self.opts.node_id) {
            return text(StatusCode::NOT_FOUND, "404 page not found");
        }
        if req
            .headers()
            .get(header::UPGRADE)
            .is_none_or(|v| v.is_empty())
        {
            return text(StatusCode::UPGRADE_REQUIRED, "websocket only");
        }
        let key = addr_key(remote);
        if !self.take_handshake(&key) {
            self.logf(&format!(
                "direct: refused a socket from {key} (handshake rate)"
            ));
            return text(StatusCode::TOO_MANY_REQUESTS, "busy");
        }
        if !self.enter() {
            return text(StatusCode::SERVICE_UNAVAILABLE, "stopping");
        }
        if !self.reserve(&key) {
            self.leave();
            self.logf(&format!("direct: refused a socket from {key} (busy)"));
            return text(StatusCode::TOO_MANY_REQUESTS, "busy");
        }
        let accept_key = match ws_accept_key(&req) {
            Ok(k) => k,
            Err((status, why)) => {
                self.lock().unpend(&key);
                self.leave();
                let mut r = text(status, why);
                if status == StatusCode::BAD_REQUEST {
                    r.headers_mut().insert(
                        "Sec-WebSocket-Version",
                        header::HeaderValue::from_static("13"),
                    );
                }
                return r;
            }
        };
        let on_upgrade = hyper::upgrade::on(&mut req);
        let me = self.clone();
        tokio::spawn(async move {
            let upgraded = timeout(&*me.env.clock, DIRECT_PENDING_TIMEOUT, on_upgrade).await;
            match upgraded {
                Some(Ok(u)) => {
                    let io: BoxIo = Box::new(TokioIo::new(u));
                    let cfg = WebSocketConfig::default()
                        .max_message_size(Some(MAX_MESSAGE))
                        .max_frame_size(Some(MAX_MESSAGE));
                    let ws = WebSocketStream::from_raw_socket(io, Role::Server, Some(cfg)).await;
                    me.clone().upgraded(ws, key).await;
                }
                _ => me.lock().unpend(&key),
            }
            me.leave();
        });
        let mut r = Response::new(Full::new(Bytes::new()));
        *r.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        let h = r.headers_mut();
        h.insert(
            header::UPGRADE,
            header::HeaderValue::from_static("websocket"),
        );
        h.insert(
            header::CONNECTION,
            header::HeaderValue::from_static("Upgrade"),
        );
        if let Ok(v) = header::HeaderValue::from_str(&accept_key) {
            h.insert(header::SEC_WEBSOCKET_ACCEPT, v);
        }
        r
    }

    /// Registers an upgraded socket and hands it to the accept queue.
    async fn upgraded(self: Arc<Self>, ws: Ws, key: String) {
        let (sink, read) = ws.split();
        let life = self.opts.life.child();
        let c = Arc::new_cyclic(|this| DirectConn {
            this: this.clone(),
            s: Arc::downgrade(&self),
            env: self.env.clone(),
            writer: WsWriter::new(sink),
            key,
            inbox: Inbox::new(),
            life: life.clone(),
            done: Cancel::new(),
            timers: life.child(),
            state: AtomicU8::new(PENDING),
            got: Mutex::new(0),
            first_seen: Notify::new(),
            answered: Cancel::new(),
            last_heard: Mutex::new(self.env.clock.now()),
            pong: Notify::new(),
            close_once: AtomicBool::new(false),
            auth_once: AtomicBool::new(false),
        });
        let reader = c.clone();
        if !self.go_live(true, Box::pin(async move { reader.read_loop(read).await })) {
            // The node is stopping: this socket never starts.
            c.done.cancel();
            c.ended();
            return;
        }
        c.start_timers();
        let handoff = self.env.clock.sleep(DIRECT_PENDING_TIMEOUT);
        let conn: BoxConn = c.clone();
        tokio::select! {
            ok = self.opts.accept.put(conn) => if !ok { c.close_now(close_code::OFFLINE); },
            () = c.done.cancelled() => {}
            () = c.life.cancelled() => {}
            () = handoff => c.close_now(close_code::TIMEOUT),
        }
    }
}

fn text(status: StatusCode, msg: &str) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(format!("{msg}\n"))));
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r.headers_mut().insert(
        "X-Content-Type-Options",
        header::HeaderValue::from_static("nosniff"),
    );
    r
}

fn json(body: String) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(body)));
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json"),
    );
    r
}

/// Checks a client's upgrade request as coder/websocket's `Accept` does and returns its `Sec-WebSocket-Accept`.
fn ws_accept_key(req: &Request<Incoming>) -> Result<String, (StatusCode, &'static str)> {
    let has_token = |name: header::HeaderName, token: &str| {
        req.headers()
            .get_all(name)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|t| t.trim().eq_ignore_ascii_case(token))
    };
    if req.method() != hyper::Method::GET {
        return Err((
            StatusCode::METHOD_NOT_ALLOWED,
            "WebSocket protocol violation: handshake request method is not GET",
        ));
    }
    if !has_token(header::CONNECTION, "upgrade") {
        return Err((
            StatusCode::UPGRADE_REQUIRED,
            "WebSocket protocol violation: Connection header does not contain Upgrade",
        ));
    }
    if !has_token(header::UPGRADE, "websocket") {
        return Err((
            StatusCode::UPGRADE_REQUIRED,
            "WebSocket protocol violation: Upgrade header does not contain websocket",
        ));
    }
    if req
        .headers()
        .get(header::SEC_WEBSOCKET_VERSION)
        .and_then(|v| v.to_str().ok())
        != Some("13")
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "unsupported WebSocket protocol version (only 13 is supported)",
        ));
    }
    let key = req
        .headers()
        .get(header::SEC_WEBSOCKET_KEY)
        .map(header::HeaderValue::as_bytes)
        .unwrap_or_default();
    let decoded = data_encoding_len(key);
    if decoded != Some(16) {
        return Err((
            StatusCode::BAD_REQUEST,
            "WebSocket protocol violation: invalid Sec-WebSocket-Key",
        ));
    }
    Ok(tokio_tungstenite::tungstenite::handshake::derive_accept_key(key))
}

/// The decoded length of a padded standard base64 value, or `None` when it is not one.
fn data_encoding_len(v: &[u8]) -> Option<usize> {
    let s = std::str::from_utf8(v).ok()?.trim();
    if s.len() % 4 != 0 || s.is_empty() {
        return None;
    }
    let ok = s.bytes().enumerate().all(|(i, c)| {
        c.is_ascii_alphanumeric() || c == b'+' || c == b'/' || (c == b'=' && i >= s.len() - 2)
    });
    if !ok {
        return None;
    }
    let pad = s.bytes().rev().take_while(|&c| c == b'=').count();
    Some(s.len() / 4 * 3 - pad)
}

/// A TCP connection counted against the listener's caps until it is dropped (Go `directTCP`).
struct CountedTcp {
    inner: tokio::net::TcpStream,
    counts: Arc<Mutex<ConnCounts>>,
    key: String,
}

impl Drop for CountedTcp {
    fn drop(&mut self) {
        let mut c = self
            .counts
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        c.total = c.total.saturating_sub(1);
        if let Some(n) = c.per_addr.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                c.per_addr.remove(&self.key);
            }
        }
    }
}

impl AsyncRead for CountedTcp {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for CountedTcp {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

const PENDING: u8 = 0;
const ACTIVE: u8 = 1;
const RELEASED: u8 = 2;

/// One direct session: the node's side of a client socket (Go `relay.directConn`). Its slot state changes only under
/// the server's lock, so a socket gives back exactly the slot it holds, once.
struct DirectConn {
    this: Weak<DirectConn>,
    s: Weak<DirectServer>,
    env: NetEnv,
    writer: Arc<WsWriter>,
    key: String,
    inbox: Inbox,
    life: Cancel,
    done: Cancel,
    /// Ends the idle, pending and first-message timers.
    timers: Cancel,
    state: AtomicU8,
    got: Mutex<usize>,
    first_seen: Notify,
    /// Ends when the node answers (Go stops the pending timer then).
    answered: Cancel,
    last_heard: Mutex<Instant>,
    pong: Notify,
    close_once: AtomicBool,
    auth_once: AtomicBool,
}

impl DirectConn {
    fn is_pending(&self) -> bool {
        match self.s.upgrade() {
            Some(s) => {
                let _g = s.lock();
                self.state.load(Ordering::SeqCst) == PENDING
            }
            None => false,
        }
    }

    /// Moves the socket from pending to active once: (ok, first).
    fn answer(&self) -> (bool, bool) {
        let Some(s) = self.s.upgrade() else {
            return (false, false);
        };
        let mut st = s.lock();
        match self.state.load(Ordering::SeqCst) {
            ACTIVE => return (true, false),
            RELEASED => return (false, false),
            _ => {}
        }
        if st.active >= DIRECT_MAX_SESSIONS {
            return (false, true);
        }
        self.state.store(ACTIVE, Ordering::SeqCst);
        st.unpend(&self.key);
        st.active += 1;
        (true, true)
    }

    fn release(&self) {
        let Some(s) = self.s.upgrade() else { return };
        let mut st = s.lock();
        match self.state.load(Ordering::SeqCst) {
            PENDING => st.unpend(&self.key),
            ACTIVE => st.active -= 1,
            _ => return,
        }
        self.state.store(RELEASED, Ordering::SeqCst);
    }

    fn start_timers(self: &Arc<Self>) {
        let clock = self.env.clock.clone();
        // Idle: any message from the client resets it.
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                let due = *me
                    .last_heard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    + DIRECT_IDLE_TIMEOUT;
                let now = me.env.clock.now();
                if now >= due {
                    me.close_now(close_code::TIMEOUT);
                    return;
                }
                let s = me.env.clock.sleep(due - now);
                tokio::select! {
                    () = s => {}
                    () = me.timers.cancelled() => return,
                }
            }
        });
        // Pending: an unanswered socket ends after DIRECT_PENDING_TIMEOUT.
        let me = self.clone();
        let s = clock.sleep(DIRECT_PENDING_TIMEOUT);
        tokio::spawn(async move {
            tokio::select! {
                () = s => if me.is_pending() { me.close_now(close_code::TIMEOUT) },
                () = me.answered.cancelled() => {}
                () = me.timers.cancelled() => {}
            }
        });
        // First message: a socket that stays silent gives its pending slot back.
        let me = self.clone();
        let s = clock.sleep(DIRECT_FIRST_MESSAGE_TIMEOUT);
        tokio::spawn(async move {
            tokio::select! {
                () = s => if me.is_pending() { me.close_now(close_code::TIMEOUT) },
                () = me.first_seen.notified() => {}
                () = me.timers.cancelled() => {}
            }
        });
        // The server's end closes the socket 4404.
        let me = self.clone();
        tokio::spawn(async move {
            me.life.cancelled().await;
            me.close_now(close_code::OFFLINE);
        });
    }

    async fn read_loop(self: Arc<Self>, mut read: crate::socket::WsRead) {
        loop {
            let m = tokio::select! {
                m = read_message_pongs(&mut read) => m,
                () = self.life.cancelled() => Err(ReadEnd::Dropped),
            };
            let m = match m {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(end) => {
                    if end == ReadEnd::TooBig {
                        self.writer
                            .close_frame(
                                close_code::MESSAGE_TOO_BIG,
                                &self.env.clock,
                                DIRECT_CLOSE_WAIT,
                            )
                            .await;
                    }
                    if matches!(end, ReadEnd::Close(..)) {
                        self.writer.flush(&self.env.clock).await;
                    }
                    // What the client sent before stays readable, then its close code.
                    self.inbox.fail(LinkError::closed(end.code()));
                    self.ended();
                    break;
                }
            };
            if let Message::Pong(_) = m {
                self.pong.notify_one();
                continue;
            }
            *self
                .last_heard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
            let p = match m {
                Message::Text(t) => {
                    if t.as_str() == "ping" {
                        if self.write(Message::text("pong")).await.is_err() {
                            self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                            self.ended();
                            break;
                        }
                        continue;
                    }
                    if parse_ack(t.as_str()).is_some() {
                        // The client's acks pace a relay's window; here TCP does that.
                        continue;
                    }
                    self.inbox
                        .drop_all(LinkError::closed(close_code::UNSUPPORTED_DATA));
                    self.close_now(close_code::UNSUPPORTED_DATA);
                    break;
                }
                Message::Binary(p) => p,
                _ => continue,
            };
            if p.is_empty() {
                // No Noise message is empty; an empty one would cost the queue nothing per entry.
                self.inbox.drop_all(LinkError::closed(close_code::CRYPTO));
                self.close_now(close_code::CRYPTO);
                break;
            }
            if self.is_pending() {
                if p.len() > DIRECT_FIRST_MESSAGE {
                    // Go's read limit of an unanswered socket: the message is refused with 1009.
                    self.writer
                        .close_frame(
                            close_code::MESSAGE_TOO_BIG,
                            &self.env.clock,
                            DIRECT_CLOSE_WAIT,
                        )
                        .await;
                    self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                    self.ended();
                    break;
                }
                // The relay's rule: before the node answers, one message.
                let mut got = self
                    .got
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *got += 1;
                if *got > 1 {
                    drop(got);
                    self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                    self.close_now(close_code::TIMEOUT);
                    break;
                }
                drop(got);
                self.first_seen.notify_one();
            }
            if !self.inbox.push(p.to_vec()) {
                self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                self.close_now(close_code::TIMEOUT);
                break;
            }
        }
        drop(read);
        self.done.cancel();
    }

    async fn write(&self, m: Message) -> Result<(), ()> {
        match timeout(
            &*self.env.clock,
            DIRECT_WRITE_TIMEOUT,
            self.writer.send(m, &self.life),
        )
        .await
        {
            Some(Ok(())) => Ok(()),
            _ => Err(()),
        }
    }

    /// Pings the client every interval and closes the session 4408 when a pong does not come back in time.
    async fn pinger(self: Arc<Self>) {
        let Some(s) = self.s.upgrade() else { return };
        let (every, wait) = s.keepalive();
        drop(s);
        loop {
            let tick = self.env.clock.sleep(every);
            tokio::select! {
                () = tick => {}
                () = self.life.cancelled() => return,
            }
            let answered = async {
                if self
                    .writer
                    .send(Message::Ping(Bytes::from_static(b"pen")), &self.life)
                    .await
                    .is_err()
                {
                    return false;
                }
                self.pong.notified().await;
                true
            };
            let ok = timeout(&*self.env.clock, wait, answered).await == Some(true);
            if !ok {
                if !self.life.is_cancelled() {
                    if let Some(s) = self.s.upgrade() {
                        s.logf(&format!("direct: a session from {} did not answer a ping within {wait:?}; closing it", self.key));
                    }
                    self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                    self.close_now(close_code::TIMEOUT);
                }
                return;
            }
        }
    }

    fn cut(&self) {
        self.writer.try_cut();
        self.life.cancel();
    }

    /// Gives the slot back after the socket itself ended.
    fn ended(&self) {
        if self.close_once.swap(true, Ordering::SeqCst) {
            return;
        }
        self.release();
        self.timers.cancel();
        self.cut();
    }

    /// Gives the slot back at once and closes the socket in the background: the close frame goes out, and a peer that
    /// does not answer within [`DIRECT_CLOSE_WAIT`] is cut.
    fn close_now(self: &Arc<Self>, code: u16) {
        if self.close_once.swap(true, Ordering::SeqCst) {
            return;
        }
        self.release();
        self.inbox.drop_all(LinkError::LocalClosed);
        self.timers.cancel();
        let me = self.clone();
        let closing: BoxFuture<'static, ()> = Box::pin(async move {
            me.writer
                .close_frame(code, &me.env.clock, DIRECT_CLOSE_WAIT)
                .await;
            let _ = timeout(&*me.env.clock, DIRECT_CLOSE_WAIT, me.done.cancelled()).await;
            me.writer.cut().await;
            me.life.cancel();
        });
        let started = self.s.upgrade().is_some_and(|s| s.go_live(false, closing));
        if !started {
            self.cut();
        }
    }
}

impl Link for DirectConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let (ok, first) = self.answer();
            if !ok {
                if first {
                    self.close_self(close_code::CAPS);
                    return Err(LinkError::closed(close_code::CAPS));
                }
                return Err(LinkError::LocalClosed);
            }
            if first {
                self.answered.cancel();
                // Answered: from now on the listener checks the client is still there.
                if let (Some(s), Some(me)) = (self.s.upgrade(), self.this.upgrade()) {
                    s.go_live(false, Box::pin(me.pinger()));
                }
            }
            if self.write(Message::binary(p.to_vec())).await.is_err() {
                self.close_self(close_code::TIMEOUT);
                return Err(LinkError::closed(close_code::OFFLINE));
            }
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.close_self(code);
        Box::pin(async {})
    }
}

impl DirectConn {
    /// Closes through the shared handle (the trait methods take a plain reference).
    fn close_self(&self, code: u16) {
        if let Some(me) = self.this.upgrade() {
            me.close_now(code);
        }
    }
}

impl Conn for DirectConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(DIRECT_LABEL.to_owned())
    }

    fn peer_key(&self) -> Option<String> {
        Some(self.key.clone())
    }

    fn authenticated(&self) {
        if !self.auth_once.swap(true, Ordering::SeqCst)
            && let Some(s) = self.s.upgrade()
        {
            s.give_back_handshake(&self.key);
        }
    }
}
