//! The push adapters' HTTPS client (Go's `pushHTTPClient` / `pushDefaultHTTPClient`, `push_jwt.go:48-79`): TLS 1.2+ over
//! tokio-rustls with ring and verified certificates, HTTP/2 by ALPN (APNs requires it; FCM and the OAuth endpoint
//! fall back to HTTP/1.1 when the server offers only that, as Go's `ForceAttemptHTTP2` transport does), Go's
//! timeouts, pooled connections, and **no redirects**: a 3xx comes back as the answer itself, so nothing in front
//! of a gateway can send a bearer token or a device token to another URL.
//!
//! Connections: one shared HTTP/2 connection per gateway (requests multiplex over it, as Go's transport does), and
//! up to 16 idle HTTP/1.1 connections (Go's `MaxIdleConnsPerHost`). An idle connection older than the idle timeout is
//! not reused. A request that a reused connection refused before sending it (the gateway closed it meanwhile) is
//! retried once on a fresh connection.
//!
//! The test seam is the root store: production uses Mozilla's roots (`webpki-roots`), tests trust an in-process
//! loopback gateway's own certificate. There is no plain-HTTP path.
//!
//! Not ported: Go's `http.ProxyFromEnvironment` (`HTTPS_PROXY`). This client always connects to the gateway directly.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard as StdMutexGuard};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::{http1, http2};
use hyper::header::{HOST, HeaderName, HeaderValue};
use hyper::{Request, Uri, Version};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::RootCertStore;
use rustls_pki_types::ServerName;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_rustls::TlsConnector;

use super::{PUSH_DRAIN_LIMIT, PUSH_RESP_LIMIT, go_io_text};

/// Go's `MaxIdleConnsPerHost`.
const MAX_IDLE_PER_HOST: usize = 16;

/// The client's timeouts. [`Default`] is Go's `pushDefaultHTTPClient`: 10 s dial, 10 s TLS handshake, 20 s
/// for response headers, 30 s for a whole request (Go's `Client.Timeout`), 90 s before an idle connection is not
/// reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PushHttpTimeouts {
    pub dial: Duration,
    pub tls_handshake: Duration,
    pub response_header: Duration,
    pub total: Duration,
    pub idle_conn: Duration,
}

impl Default for PushHttpTimeouts {
    fn default() -> Self {
        PushHttpTimeouts {
            dial: Duration::from_secs(10),
            tls_handshake: Duration::from_secs(10),
            response_header: Duration::from_secs(20),
            total: Duration::from_secs(30),
            idle_conn: Duration::from_secs(90),
        }
    }
}

/// An HTTPS client for push gateways that never follows redirects. Cloning shares its connections; it is safe for
/// concurrent use. Hand one to both providers to share connections, or leave theirs unset for a dedicated one each
/// (Go's nil `HTTPClient`).
#[derive(Clone)]
pub struct PushHttpClient {
    inner: Arc<Inner>,
}

struct Inner {
    /// ALPN `h2` only (APNs).
    tls_h2: TlsConnector,
    /// ALPN `h2`, then `http/1.1`.
    tls_any: TlsConnector,
    timeouts: PushHttpTimeouts,
    pools: StdMutex<HashMap<PoolKey, Arc<Pool>>>,
}

impl fmt::Debug for PushHttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushHttpClient")
            .field("timeouts", &self.inner.timeouts)
            .finish_non_exhaustive()
    }
}

/// Which HTTP versions a request may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Protocols {
    /// ALPN must select `h2` (the APNs provider API speaks only HTTP/2).
    Http2Only,
    /// HTTP/2 when the server offers it, else HTTP/1.1.
    Http2OrHttp1,
}

/// A gateway's answer: the status and at most [`PUSH_RESP_LIMIT`] bytes of the body.
pub(crate) struct GatewayResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why a request got no answer. The text names the host and port at most, never the path (an APNs path holds the
/// device token), a header or the body.
#[derive(Debug)]
pub(crate) enum TransportError {
    InvalidUrl,
    InvalidHeader(&'static str),
    Dial(String, io::Error),
    DialTimeout(String),
    Tls(io::Error),
    TlsTimeout,
    NoHttp2,
    Handshake(hyper::Error),
    Request(hyper::Error),
    NotSent,
    HeaderTimeout,
    TotalTimeout,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransportError::InvalidUrl => f.write_str("invalid request URL"),
            TransportError::InvalidHeader(name) => write!(f, "invalid {name} header value"),
            TransportError::Dial(addr, e) => write!(f, "dial tcp {addr}: {}", go_io_text(e)),
            TransportError::DialTimeout(addr) => write!(f, "dial tcp {addr}: i/o timeout"),
            TransportError::Tls(e) => write!(f, "tls: {e}"),
            TransportError::TlsTimeout => f.write_str("net/http: TLS handshake timeout"),
            TransportError::NoHttp2 => f.write_str(
                "server did not negotiate HTTP/2 (ALPN h2), which this gateway requires",
            ),
            TransportError::Handshake(e) => write!(f, "http handshake: {}", hyper_text(e)),
            TransportError::Request(e) => f.write_str(&hyper_text(e)),
            TransportError::NotSent => f.write_str("connection closed before the request was sent"),
            TransportError::HeaderTimeout => f.write_str("timeout awaiting response headers"),
            TransportError::TotalTimeout => f.write_str("client timeout exceeded"),
        }
    }
}

/// A hyper error with its cause, e.g. `connection error: connection reset by peer`.
fn hyper_text(e: &hyper::Error) -> String {
    use std::error::Error as _;
    match e.source() {
        Some(src) => format!("{e}: {src}"),
        None => e.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PoolKey {
    host: String,
    port: u16,
    protocols: Protocols,
}

/// The connections to one gateway. `idle` is locked only to take or put back a connection, never across an await,
/// so giving a connection back never waits for a dial. `dial` is held while dialing (inside the request's total
/// timeout), so concurrent first requests share one HTTP/2 connection instead of racing to open many.
#[derive(Default)]
struct Pool {
    idle: StdMutex<PoolState>,
    dial: Mutex<()>,
}

impl Pool {
    fn idle(&self) -> StdMutexGuard<'_, PoolState> {
        self.idle
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Default)]
struct PoolState {
    h2: Option<(http2::SendRequest<Full<Bytes>>, Instant)>,
    h1_idle: Vec<(http1::SendRequest<Full<Bytes>>, Instant)>,
}

enum Conn {
    H2(http2::SendRequest<Full<Bytes>>),
    H1(http1::SendRequest<Full<Bytes>>),
}

/// The parts of a request URL the client needs.
struct Target {
    uri: Uri,
    host: String,
    port: u16,
    authority: String,
    path_and_query: String,
}

impl Target {
    fn parse(url: &str) -> Result<Target, TransportError> {
        let uri: Uri = url.parse().map_err(|_| TransportError::InvalidUrl)?;
        if uri.scheme_str() != Some("https") {
            return Err(TransportError::InvalidUrl);
        }
        let authority = uri.authority().ok_or(TransportError::InvalidUrl)?.clone();
        // http's Authority keeps IPv6 brackets in host(); connect and SNI want the bare address.
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        if host.is_empty() || authority.as_str().contains('@') {
            return Err(TransportError::InvalidUrl);
        }
        let port = authority.port_u16().unwrap_or(443);
        let path_and_query = uri
            .path_and_query()
            .map(|p| p.as_str().to_string())
            .unwrap_or_else(|| "/".to_string());
        Ok(Target {
            authority: authority.as_str().to_string(),
            uri,
            host,
            port,
            path_and_query,
        })
    }
}

impl PushHttpClient {
    /// A client that trusts Mozilla's roots (`webpki-roots`), with Go's timeouts.
    pub fn new() -> Self {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self::with_roots(roots)
    }

    /// A client that trusts only `roots`, with Go's timeouts (tests: a loopback gateway's certificate).
    pub fn with_roots(roots: RootCertStore) -> Self {
        Self::with_roots_and_timeouts(roots, PushHttpTimeouts::default())
    }

    /// A client that trusts only `roots`, with the given timeouts.
    pub fn with_roots_and_timeouts(roots: RootCertStore, timeouts: PushHttpTimeouts) -> Self {
        let roots = Arc::new(roots);
        PushHttpClient {
            inner: Arc::new(Inner {
                tls_h2: tls_connector(roots.clone(), vec![b"h2".to_vec()]),
                tls_any: tls_connector(roots, vec![b"h2".to_vec(), b"http/1.1".to_vec()]),
                timeouts,
                pools: StdMutex::new(HashMap::new()),
            }),
        }
    }

    /// The timeouts this client applies.
    pub fn timeouts(&self) -> PushHttpTimeouts {
        self.inner.timeouts
    }

    /// POSTs `body` to `url` (an absolute https URL) and returns the status and at most
    /// [`PUSH_RESP_LIMIT`] bytes of the answer; up to [`PUSH_DRAIN_LIMIT`] more are read and dropped so the
    /// connection can be reused (Go's `pushReadBody`). A 3xx is returned like any other status.
    pub(crate) async fn post(
        &self,
        protocols: Protocols,
        url: &str,
        headers: &[(&'static str, &str)],
        body: Vec<u8>,
    ) -> Result<GatewayResponse, TransportError> {
        let target = Target::parse(url)?;
        let mut header_map = Vec::with_capacity(headers.len());
        for &(name, value) in headers {
            let value =
                HeaderValue::from_str(value).map_err(|_| TransportError::InvalidHeader(name))?;
            header_map.push((HeaderName::from_static(name), value));
        }
        let body = Bytes::from(body);
        let deadline = Instant::now() + self.inner.timeouts.total;
        let key = PoolKey {
            host: target.host.clone(),
            port: target.port,
            protocols,
        };
        let pool = self.pool(&key);
        let headers =
            tokio::time::timeout_at(deadline, self.send(&pool, &key, &target, &header_map, body))
                .await
                .map_err(|_| TransportError::TotalTimeout)??;
        let (response, conn) = headers;
        let status = response.status().as_u16();
        // Go's Client.Timeout also bounds the body; Go keeps what it read and judges by the status, so a body
        // cut short by the deadline still yields an answer here.
        let (body, complete) = read_bounded(response.into_body(), deadline).await;
        if complete && let Some(tx) = conn {
            Self::release_h1(&pool, tx);
        }
        Ok(GatewayResponse { status, body })
    }

    fn pool(&self, key: &PoolKey) -> Arc<Pool> {
        let mut pools = self
            .inner
            .pools
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pools.entry(key.clone()).or_default().clone()
    }

    /// Sends the request and waits for its headers. Returns the HTTP/1.1 connection to give back once the body is
    /// drained (an HTTP/2 connection stays in the pool while it is used).
    async fn send(
        &self,
        pool: &Pool,
        key: &PoolKey,
        target: &Target,
        headers: &[(HeaderName, HeaderValue)],
        body: Bytes,
    ) -> Result<
        (
            hyper::Response<Incoming>,
            Option<http1::SendRequest<Full<Bytes>>>,
        ),
        TransportError,
    > {
        let (conn, reused) = self.lease(pool, key, target, true).await?;
        match self.try_send(conn, target, headers, body.clone()).await {
            Err(SendFailure::NotSent) if reused => {
                // The gateway closed the idle connection before this request went out: one retry, fresh.
                let (conn, _) = self.lease(pool, key, target, false).await?;
                match self.try_send(conn, target, headers, body).await {
                    Ok(answer) => Ok(answer),
                    Err(SendFailure::NotSent) => Err(TransportError::NotSent),
                    Err(SendFailure::Error(e)) => Err(e),
                }
            }
            Err(SendFailure::NotSent) => Err(TransportError::NotSent),
            Err(SendFailure::Error(e)) => Err(e),
            Ok(answer) => Ok(answer),
        }
    }

    async fn try_send(
        &self,
        conn: Conn,
        target: &Target,
        headers: &[(HeaderName, HeaderValue)],
        body: Bytes,
    ) -> Result<
        (
            hyper::Response<Incoming>,
            Option<http1::SendRequest<Full<Bytes>>>,
        ),
        SendFailure,
    > {
        let header_timeout = self.inner.timeouts.response_header;
        match conn {
            Conn::H2(mut tx) => {
                let mut req = Request::post(target.uri.clone()).version(Version::HTTP_2);
                for (k, v) in headers {
                    req = req.header(k, v);
                }
                let req = req
                    .body(Full::new(body))
                    .map_err(|_| SendFailure::Error(TransportError::InvalidUrl))?;
                let answer = tokio::time::timeout(header_timeout, tx.try_send_request(req))
                    .await
                    .map_err(|_| SendFailure::Error(TransportError::HeaderTimeout))?;
                match answer {
                    Ok(resp) => Ok((resp, None)),
                    Err(mut e) => match e.take_message() {
                        Some(_) => Err(SendFailure::NotSent),
                        None => Err(SendFailure::Error(TransportError::Request(e.into_error()))),
                    },
                }
            }
            Conn::H1(mut tx) => {
                let mut req = Request::post(target.path_and_query.as_str())
                    .version(Version::HTTP_11)
                    .header(HOST, target.authority.as_str());
                for (k, v) in headers {
                    req = req.header(k, v);
                }
                let req = req
                    .body(Full::new(body))
                    .map_err(|_| SendFailure::Error(TransportError::InvalidUrl))?;
                let answer = tokio::time::timeout(header_timeout, tx.try_send_request(req))
                    .await
                    .map_err(|_| SendFailure::Error(TransportError::HeaderTimeout))?;
                match answer {
                    Ok(resp) => Ok((resp, Some(tx))),
                    Err(mut e) => match e.take_message() {
                        Some(_) => Err(SendFailure::NotSent),
                        None => Err(SendFailure::Error(TransportError::Request(e.into_error()))),
                    },
                }
            }
        }
    }

    /// A pooled connection when `reuse` allows one that is open and not idle too long, else a new one. The
    /// second value says whether it was reused.
    async fn lease(
        &self,
        pool: &Pool,
        key: &PoolKey,
        target: &Target,
        reuse: bool,
    ) -> Result<(Conn, bool), TransportError> {
        let idle = self.inner.timeouts.idle_conn;
        if reuse {
            if let Some(conn) = Self::pooled(pool, idle).await {
                return Ok((conn, true));
            }
        } else {
            pool.idle().h2 = None;
        }
        let _dialing = pool.dial.lock().await;
        // Another request may have opened (or given back) a connection while this one waited to dial.
        if reuse && let Some(conn) = Self::pooled(pool, idle).await {
            return Ok((conn, true));
        }
        let conn = self.dial(key.protocols, target).await?;
        if let Conn::H2(tx) = &conn {
            pool.idle().h2 = Some((tx.clone(), Instant::now()));
        }
        Ok((conn, false))
    }

    /// The shared HTTP/2 connection, or an idle HTTP/1.1 one, when open and not idle too long.
    async fn pooled(pool: &Pool, idle: Duration) -> Option<Conn> {
        loop {
            let mut tx = {
                let mut st = pool.idle();
                if let Some((tx, last)) = st.h2.as_mut() {
                    if !tx.is_closed() && last.elapsed() < idle {
                        *last = Instant::now();
                        return Some(Conn::H2(tx.clone()));
                    }
                    st.h2 = None;
                }
                loop {
                    let (tx, since) = st.h1_idle.pop()?;
                    if !tx.is_closed() && since.elapsed() < idle {
                        break tx;
                    }
                }
            };
            // An idle HTTP/1.1 connection is ready at once unless the server closed it; the pool is not locked here.
            if tx.ready().await.is_ok() {
                return Some(Conn::H1(tx));
            }
        }
    }

    /// Gives an HTTP/1.1 connection back to the pool; never waits (the idle lock is held only for the push).
    fn release_h1(pool: &Pool, tx: http1::SendRequest<Full<Bytes>>) {
        if tx.is_closed() {
            return;
        }
        let mut st = pool.idle();
        if st.h1_idle.len() < MAX_IDLE_PER_HOST {
            st.h1_idle.push((tx, Instant::now()));
        }
    }

    async fn dial(&self, protocols: Protocols, target: &Target) -> Result<Conn, TransportError> {
        let t = self.inner.timeouts;
        let addr = format!("{}:{}", target.authority_host(), target.port);
        let tcp = tokio::time::timeout(
            t.dial,
            TcpStream::connect((target.host.as_str(), target.port)),
        )
        .await
        .map_err(|_| TransportError::DialTimeout(addr.clone()))?
        .map_err(|e| TransportError::Dial(addr, e))?;
        // Go's dialer: no Nagle delay, 30 s keep-alive probes. Both only tune the socket; a platform that refuses
        // them still carries the request, as Go's dialer does.
        let _ = tcp.set_nodelay(true);
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(30))
            .with_interval(Duration::from_secs(30));
        let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&keepalive);

        let name = match target.host.parse::<IpAddr>() {
            Ok(ip) => ServerName::IpAddress(ip.into()),
            Err(_) => {
                ServerName::try_from(target.host.clone()).map_err(|_| TransportError::InvalidUrl)?
            }
        };
        let connector = match protocols {
            Protocols::Http2Only => &self.inner.tls_h2,
            Protocols::Http2OrHttp1 => &self.inner.tls_any,
        };
        let tls = tokio::time::timeout(t.tls_handshake, connector.connect(name, tcp))
            .await
            .map_err(|_| TransportError::TlsTimeout)?
            .map_err(TransportError::Tls)?;
        let h2 = tls.get_ref().1.alpn_protocol() == Some(b"h2".as_slice());
        if !h2 && protocols == Protocols::Http2Only {
            return Err(TransportError::NoHttp2);
        }
        let io = TokioIo::new(tls);
        // The connection futures below run until the gateway or the last request handle closes them; their
        // errors reach the requests in flight, so the tasks have nothing left to report.
        if h2 {
            let (tx, conn) = http2::Builder::new(TokioExecutor::new())
                .handshake(io)
                .await
                .map_err(TransportError::Handshake)?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(Conn::H2(tx))
        } else {
            let (tx, conn) = http1::Builder::new()
                .handshake(io)
                .await
                .map_err(TransportError::Handshake)?;
            tokio::spawn(async move {
                let _ = conn.await;
            });
            Ok(Conn::H1(tx))
        }
    }
}

impl Target {
    /// The host as written in the URL (IPv6 in brackets), for error text.
    fn authority_host(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        }
    }
}

enum SendFailure {
    /// The connection refused the request before any of it was written.
    NotSent,
    Error(TransportError),
}

fn tls_connector(roots: Arc<RootCertStore>, alpn: Vec<Vec<u8>>) -> TlsConnector {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    // ring supports TLS 1.2 and 1.3, so the version list cannot be refused.
    let builder = match rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
    {
        Ok(b) => b,
        Err(e) => unreachable!("ring provider refused TLS 1.2/1.3: {e}"),
    };
    let mut config = builder.with_root_certificates(roots).with_no_client_auth();
    config.alpn_protocols = alpn;
    TlsConnector::from(Arc::new(config))
}

/// Reads at most [`PUSH_RESP_LIMIT`] bytes and drains at most [`PUSH_DRAIN_LIMIT`] more before `deadline`. The flag
/// says whether the body ended within those bounds without an error, so its connection may be reused.
async fn read_bounded(mut body: Incoming, deadline: Instant) -> (Vec<u8>, bool) {
    let mut kept = Vec::new();
    let mut dropped = 0usize;
    loop {
        let frame = match tokio::time::timeout_at(deadline, body.frame()).await {
            Err(_) => return (kept, false),
            Ok(None) => return (kept, true),
            Ok(Some(Err(_))) => return (kept, false),
            Ok(Some(Ok(frame))) => frame,
        };
        let Ok(data) = frame.into_data() else {
            continue; // trailers
        };
        let room = PUSH_RESP_LIMIT - kept.len();
        let take = room.min(data.len());
        kept.extend_from_slice(&data[..take]);
        dropped += data.len() - take;
        if dropped > PUSH_DRAIN_LIMIT {
            return (kept, false);
        }
    }
}
