//! The loopback media proxy (ported from the deleted Go bridge's `media_proxy.go`).
//!
//! A loopback-only HTTP/1.1 Range proxy that streams Pen asset routes (`GET`/`HEAD` with `Range`) to native players
//! (AVPlayer, ExoPlayer), so playback starts with the first bytes instead of after a whole download.
//!
//! Security: the proxy listens on `127.0.0.1:0` only. A route URL is a capability,
//! `http://127.0.0.1:<port>/m/<token>/<routeId>/<file>`: the token is 32 bytes and every route id 16 bytes from the OS
//! CSPRNG (base64url). The token is compared in constant time (a wrong one answers 403) and route ids by a
//! constant-time scan. The `Host` header must be exactly `127.0.0.1:<port>` (403 otherwise), so a page that rebinds a
//! DNS name to loopback cannot use the proxy even with a leaked URL. Only `Range` and `If-Range` are forwarded, after
//! syntax checks; only an allowlist of response headers comes back. Secrets live in `Zeroizing` buffers, and no
//! `Debug` output or error carries the token, a route id or a route URL.
//!
//! Owner generations: a route registered for an owner generation answers 410 once that generation is retired, and a
//! sweep removes it and cancels its requests. Every request is enrolled before it waits for one of the
//! [MAX_PROXY_STREAMS] stream slots; its enrolment, slot and owner tag live in its response body. Cancelling a request
//! (sweep, [MediaProxy::unregister_route], [MediaProxy::shutdown]) drops its player connection, which also ends a write
//! blocked on a player that stopped reading, so the slot comes free at once.

use super::http_pool::{
    HttpPool, PoolError, PoolRequest, PoolTarget, RequestBody, validate_http_path,
};
use super::owner_gen::{Owner, OwnerError, OwnerFence, OwnerRegistry, OwnerSweeper};
use super::{BoxFuture, Cancel, ct_eq, lock, random_token};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::server::conn::http1 as server_http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

pub const MAX_PROXY_ROUTES: usize = 64;
pub const MAX_PROXY_STREAMS: usize = 2;
pub const DEFAULT_PROXY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Bound of the upstream dial and its response head (Go: 20 s dial, then the 30 s idle watch).
pub const DEFAULT_PROXY_UPSTREAM_TIMEOUT: Duration = Duration::from_secs(50);
pub const MAX_PROXY_STREAM_DURATION: Duration = Duration::from_secs(30 * 60);
pub const MAX_PROXY_FILE_NAME_CHARS: usize = 64;
pub const PROXY_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN_BYTES: usize = 32;
const ROUTE_ID_BYTES: usize = 16;
const MAX_RANGE_HEADER: usize = 256;

const ALLOWED_RESPONSE_HEADERS: [header::HeaderName; 8] = [
    header::CONTENT_TYPE,
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
    header::CACHE_CONTROL,
    header::X_CONTENT_TYPE_OPTIONS,
    header::ETAG,
    header::LAST_MODIFIED,
];

type ProxyBodyBox = UnsyncBoxBody<Bytes, std::io::Error>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaProxyError {
    #[error("svc: media proxy closed")]
    Closed,
    #[error("svc: this phone key was signed out")]
    Retired,
    #[error("svc: {0}")]
    Invalid(String),
    #[error("svc: the OS random source failed")]
    Random,
}

/// One upstream request of the proxy.
pub struct UpstreamRequest {
    pub target: PoolTarget,
    /// The context the route was registered with ([MediaProxy::register_route_with_context]), held for this request.
    pub context: Option<RouteContext>,
    /// The request's owner tag: the upstream holds it until the body ends and checks it right before the first byte.
    pub owner: Option<super::owner_gen::OwnerTag>,
    pub method: Method,
    pub path: String,
    pub range: Option<HeaderValue>,
    pub if_range: Option<HeaderValue>,
    pub cancel: Cancel,
}

pub struct UpstreamResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: ProxyBodyBox,
}

/// What a route carries for its upstream besides its target (the FFI's dial context: the phone identity and the node's
/// addresses). It lives exactly as long as the route, as Go keeps identity and node with each route.
pub type RouteContext = Arc<dyn std::any::Any + Send + Sync>;

/// Where the proxy gets its bytes.
pub trait MediaUpstream: Send + Sync + 'static {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>>;
}

/// The production upstream: a Pen session of its own per request (outside the pool's slots, after closing the node's
/// idle sessions), `Connection: close`, as the Go proxy dials.
#[derive(Debug, Clone)]
pub struct PoolUpstream(pub HttpPool);

impl MediaUpstream for PoolUpstream {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        let pool = self.0.clone();
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            if let Some(r) = req.range {
                headers.insert(header::RANGE, r);
            }
            if let Some(r) = req.if_range {
                headers.insert(header::IF_RANGE, r);
            }
            let preq = PoolRequest {
                method: req.method,
                path: req.path,
                headers,
                body: RequestBody::Empty,
            };
            let resp = pool
                .request_fresh(&req.target, req.owner, &preq, &req.cancel)
                .await?;
            Ok(UpstreamResponse {
                status: resp.status,
                headers: resp.headers,
                body: resp.body.boxed_unsync(),
            })
        })
    }
}

#[derive(Debug, Clone)]
pub struct MediaProxyConfig {
    pub idle_timeout: Duration,
    pub upstream_timeout: Duration,
    pub max_duration: Duration,
    pub max_streams: usize,
    pub max_routes: usize,
    pub header_read_timeout: Duration,
}

impl Default for MediaProxyConfig {
    fn default() -> Self {
        Self {
            idle_timeout: DEFAULT_PROXY_IDLE_TIMEOUT,
            upstream_timeout: DEFAULT_PROXY_UPSTREAM_TIMEOUT,
            max_duration: MAX_PROXY_STREAM_DURATION,
            max_streams: MAX_PROXY_STREAMS,
            max_routes: MAX_PROXY_ROUTES,
            header_read_timeout: PROXY_HEADER_READ_TIMEOUT,
        }
    }
}

struct Route {
    id: Zeroizing<String>,
    dedup: String,
    file_name: String,
    target: PoolTarget,
    context: Option<RouteContext>,
    path: String,
    owner: Option<OwnerFence>,
    last_used: u64,
}

impl Route {
    fn retired(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| !o.is_current())
    }
}

struct StreamEntry {
    route_dedup: String,
    owner: Option<OwnerFence>,
    cancel: Cancel,
}

#[derive(Default)]
struct ProxyState {
    closed: bool,
    routes: Vec<Route>,
    tick: u64,
    next_stream: u64,
    streams: std::collections::HashMap<u64, StreamEntry>,
}

struct ProxyInner {
    token: Zeroizing<String>,
    port: u16,
    host: String,
    upstream: Arc<dyn MediaUpstream>,
    owners: Arc<OwnerRegistry>,
    cfg: MediaProxyConfig,
    sem: Arc<Semaphore>,
    shutdown: Cancel,
    state: Mutex<ProxyState>,
    upstream_calls: AtomicU64,
}

struct ProxySweeper(Weak<ProxyInner>);

/// The running proxy. Dropping it shuts it down.
pub struct MediaProxy {
    inner: Arc<ProxyInner>,
    _sweeper: Arc<ProxySweeper>,
}

impl std::fmt::Debug for MediaProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaProxy")
            .field("port", &self.inner.port)
            .finish_non_exhaustive()
    }
}

impl MediaProxy {
    /// Binds `127.0.0.1:0` with a fresh token and starts serving on the current tokio runtime.
    pub async fn start(
        upstream: Arc<dyn MediaUpstream>,
        owners: Arc<OwnerRegistry>,
        cfg: MediaProxyConfig,
    ) -> std::io::Result<MediaProxy> {
        let token = random_token(TOKEN_BYTES)
            .ok_or_else(|| std::io::Error::other("media proxy token: OS random source failed"))?;
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let inner = Arc::new(ProxyInner {
            token,
            port,
            host: format!("127.0.0.1:{port}"),
            upstream,
            owners: Arc::clone(&owners),
            sem: Arc::new(Semaphore::new(cfg.max_streams)),
            cfg,
            shutdown: Cancel::new(),
            state: Mutex::new(ProxyState::default()),
            upstream_calls: AtomicU64::new(0),
        });
        let sweeper = Arc::new(ProxySweeper(Arc::downgrade(&inner)));
        let weak: Weak<dyn OwnerSweeper> = Arc::downgrade(&sweeper) as _;
        owners.register_sweeper(weak);
        let accept = Arc::clone(&inner);
        tokio::spawn(async move {
            loop {
                let next = tokio::select! {
                    _ = accept.shutdown.canceled() => return,
                    r = listener.accept() => r,
                };
                match next {
                    Ok((tcp, peer)) if peer.ip().is_loopback() => {
                        let _ = tcp.set_nodelay(true);
                        tokio::spawn(serve_conn(Arc::clone(&accept), tcp));
                    }
                    Ok(_) => {}
                    // Out of descriptors or a transient accept error: back off briefly.
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        });
        Ok(MediaProxy {
            inner,
            _sweeper: sweeper,
        })
    }

    /// The loopback base URL (`http://127.0.0.1:<port>`).
    pub fn base_url(&self) -> String {
        format!("http://{}", self.inner.host)
    }

    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// Upstream requests started so far (tests prove rejected requests start none).
    pub fn upstream_calls(&self) -> u64 {
        self.inner.upstream_calls.load(Ordering::Relaxed)
    }

    /// Stream slots in use.
    pub fn active_streams(&self) -> usize {
        self.inner.cfg.max_streams - self.inner.sem.available_permits()
    }

    pub fn route_count(&self) -> usize {
        lock(&self.inner.state).routes.len()
    }

    /// Registers (or refreshes) a route and returns its capability URL. `owner` is the owner name and the generation
    /// read before the phone key was read; it is refused when not current. An owned route never shares a URL with an
    /// untagged one or another generation's. The URL is a secret: keep it out of logs.
    pub fn register_route(
        &self,
        target: PoolTarget,
        path: &str,
        owner: Option<(&str, u64)>,
    ) -> Result<Zeroizing<String>, MediaProxyError> {
        self.register_route_with_context(target, path, owner, None)
    }

    /// [Self::register_route] with a context the route keeps and hands to every upstream request it starts. Refreshing a
    /// route replaces its target and context.
    pub fn register_route_with_context(
        &self,
        target: PoolTarget,
        path: &str,
        owner: Option<(&str, u64)>,
        context: Option<RouteContext>,
    ) -> Result<Zeroizing<String>, MediaProxyError> {
        let inner = &self.inner;
        if target.service.trim().is_empty() || target.node_id.is_empty() {
            return Err(MediaProxyError::Invalid(
                "service and node are required".into(),
            ));
        }
        validate_http_path(path).map_err(|e| MediaProxyError::Invalid(e.to_string()))?;
        let fence = match owner {
            None => None,
            Some((name, generation)) => Some(
                inner
                    .owners
                    .fence(name, generation)
                    .map_err(|_| MediaProxyError::Retired)?,
            ),
        };
        let dedup = [
            fence
                .as_ref()
                .map(|f| f.owner().name().to_owned())
                .unwrap_or_default(),
            fence.as_ref().map_or(0, |f| f.generation()).to_string(),
            target.phone_key.clone(),
            target.node_id.clone(),
            target.node_noise_pub.clone(),
            target.service.clone(),
            path.to_owned(),
        ]
        .join("\0");
        let file_name = sanitize_proxy_file_name(path);
        let mut st = lock(&inner.state);
        if st.closed {
            return Err(MediaProxyError::Closed);
        }
        // Read under the state lock: a sweep that runs after this finds the route.
        if fence.as_ref().is_some_and(|f| !f.is_current()) {
            return Err(MediaProxyError::Retired);
        }
        st.tick += 1;
        let tick = st.tick;
        if let Some(r) = st.routes.iter_mut().find(|r| r.dedup == dedup) {
            r.last_used = tick;
            r.target = target;
            r.context = context;
            return Ok(inner.route_url(&r.id, &r.file_name));
        }
        let id = random_token(ROUTE_ID_BYTES).ok_or(MediaProxyError::Random)?;
        if st.routes.len() >= inner.cfg.max_routes
            && let Some(oldest) = st
                .routes
                .iter()
                .enumerate()
                .min_by_key(|(_, r)| r.last_used)
                .map(|(i, _)| i)
        {
            st.routes.swap_remove(oldest);
        }
        let url = inner.route_url(&id, &file_name);
        st.routes.push(Route {
            id,
            dedup,
            file_name,
            target,
            context,
            path: path.to_owned(),
            owner: fence,
            last_used: tick,
        });
        Ok(url)
    }

    /// Removes a route by its URL and cancels its requests. A URL with a wrong token or an unknown route does nothing.
    pub fn unregister_route(&self, route_url: &str) {
        let inner = &self.inner;
        let Some(rest) = route_url
            .strip_prefix("http://")
            .and_then(|r| r.strip_prefix(inner.host.as_str()))
        else {
            return;
        };
        let Some((token, route_id, _)) = parse_route_path(rest) else {
            return;
        };
        if !ct_eq(token.as_bytes(), inner.token.as_bytes()) {
            return;
        }
        let mut st = lock(&inner.state);
        if let Some(i) = find_route(&st.routes, route_id) {
            let r = st.routes.swap_remove(i);
            cancel_streams(&mut st, |s| s.route_dedup == r.dedup);
        }
    }

    /// Stops accepting, drops every route and cancels every request (their player connections close).
    pub fn shutdown(&self) {
        {
            let mut st = lock(&self.inner.state);
            st.closed = true;
            st.routes.clear();
        }
        self.inner.shutdown.cancel();
    }
}

impl Drop for MediaProxy {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ProxyInner {
    fn route_url(&self, id: &str, file_name: &str) -> Zeroizing<String> {
        Zeroizing::new(format!(
            "http://{}/m/{}/{}/{}",
            self.host,
            self.token.as_str(),
            id,
            file_name
        ))
    }
}

fn find_route(routes: &[Route], id: &str) -> Option<usize> {
    // Every route is compared, so the time does not depend on which one matched.
    let mut found = None;
    for (i, r) in routes.iter().enumerate() {
        if ct_eq(r.id.as_bytes(), id.as_bytes()) {
            found = Some(i);
        }
    }
    found
}

fn cancel_streams(st: &mut ProxyState, mut pick: impl FnMut(&StreamEntry) -> bool) -> usize {
    let mut n = 0;
    for s in st.streams.values() {
        if pick(s) && !s.cancel.is_canceled() {
            s.cancel.cancel();
            n += 1;
        }
    }
    n
}

impl OwnerSweeper for ProxySweeper {
    fn sweep_owner(&self, owner: &Arc<Owner>, below: u64) -> usize {
        let Some(inner) = self.0.upgrade() else {
            return 0;
        };
        let mut st = lock(&inner.state);
        let before = st.routes.len();
        st.routes
            .retain(|r| !r.owner.as_ref().is_some_and(|o| o.is_below(owner, below)));
        let removed = before - st.routes.len();
        removed
            + cancel_streams(&mut st, |s| {
                s.owner.as_ref().is_some_and(|o| o.is_below(owner, below))
            })
    }
}

/// `/m/<token>/<routeId>/<file>` split into its three secrets-and-name parts.
fn parse_route_path(path: &str) -> Option<(&str, &str, &str)> {
    let rest = path.strip_prefix("/m/")?;
    let mut parts = rest.split('/');
    let token = parts.next()?;
    let route = parts.next()?;
    let file = parts.next()?;
    if parts.next().is_some() || token.is_empty() || route.is_empty() || file.is_empty() {
        return None;
    }
    Some((token, route, file))
}

/// The last path segment reduced to `[A-Za-z0-9._-]`, at most 64 characters, never `.`/`..` (Go
/// `sanitizeProxyFileName`); `media` when nothing is left.
pub fn sanitize_proxy_file_name(raw_path: &str) -> String {
    let trimmed = raw_path.split(['?', '#']).next().unwrap_or("");
    let base = trimmed
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let mut out = String::new();
    for c in base.chars() {
        if out.len() >= MAX_PROXY_FILE_NAME_CHARS {
            break;
        }
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            out.push(c);
        }
    }
    let cleaned = out.trim_matches('.');
    if cleaned.is_empty() || cleaned.contains("..") {
        "media".into()
    } else {
        cleaned.to_owned()
    }
}

async fn serve_conn(inner: Arc<ProxyInner>, tcp: TcpStream) {
    let conn_cancel = inner.shutdown.child();
    let cc = conn_cancel.clone();
    let svc_inner = Arc::clone(&inner);
    let svc = service_fn(move |req: Request<Incoming>| {
        let inner = Arc::clone(&svc_inner);
        let cc = cc.clone();
        async move { Ok::<_, Infallible>(handle(inner, req, cc).await) }
    });
    let conn = server_http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(inner.cfg.header_read_timeout)
        .keep_alive(true)
        .serve_connection(TokioIo::new(tcp), svc);
    // A cancelled request (its owner retired, its route removed, the proxy shut down) drops the connection: a write to
    // a player that stopped reading ends with it, and the request's body (slot, enrolment, tag) is released.
    tokio::select! {
        _ = conn => {}
        _ = conn_cancel.canceled() => {}
    }
}

fn plain(status: StatusCode) -> Response<ProxyBodyBox> {
    let text = status.canonical_reason().unwrap_or("Error");
    let mut resp = Response::new(
        Full::new(Bytes::from(text.to_owned()))
            .map_err(|never| match never {})
            .boxed_unsync(),
    );
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn single_header<'a>(
    h: &'a HeaderMap,
    name: &header::HeaderName,
) -> Result<Option<&'a HeaderValue>, ()> {
    let mut all = h.get_all(name).iter();
    let first = all.next();
    if all.next().is_some() {
        return Err(());
    }
    Ok(first)
}

fn valid_range(v: &HeaderValue) -> bool {
    let b = v.as_bytes();
    if b.len() > MAX_RANGE_HEADER {
        return false;
    }
    let Some(specs) = v.to_str().ok().and_then(|s| s.strip_prefix("bytes=")) else {
        return false;
    };
    // Every spec is `first-last`, `first-` or `-suffix` (RFC 9110 14.1.1), with decimal numbers.
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    specs.split(',').all(|spec| match spec.trim().split_once('-') {
        Some((first, "")) => digits(first),
        Some(("", suffix)) => digits(suffix),
        Some((first, last)) => {
            digits(first)
                && digits(last)
                && matches!((first.parse::<u64>(), last.parse::<u64>()), (Ok(a), Ok(b)) if a <= b)
        }
        None => false,
    })
}

fn valid_if_range(v: &HeaderValue) -> bool {
    let b = v.as_bytes();
    !b.is_empty() && b.len() <= MAX_RANGE_HEADER && b.iter().all(|c| (0x20..0x7f).contains(c))
}

/// Removes the request's enrolment when its body (or the handler) ends, and stops its watchdog.
struct Enrolment {
    inner: Arc<ProxyInner>,
    id: u64,
    done: Cancel,
}

impl Drop for Enrolment {
    fn drop(&mut self) {
        lock(&self.inner.state).streams.remove(&self.id);
        self.done.cancel();
    }
}

/// Progress of one streaming response, read by its watchdog.
struct Progress {
    start: tokio::time::Instant,
    streaming: AtomicBool,
    /// Milliseconds from `start` to the response head or the last chunk.
    last_ms: AtomicU64,
}

impl Progress {
    fn new() -> Self {
        Self {
            start: tokio::time::Instant::now(),
            streaming: AtomicBool::new(false),
            last_ms: AtomicU64::new(0),
        }
    }

    fn touch(&self) {
        let ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_ms.store(ms, Ordering::Release);
    }

    fn last(&self) -> tokio::time::Instant {
        self.start + Duration::from_millis(self.last_ms.load(Ordering::Acquire))
    }
}

/// Ends a request that outlives the stream's time cap (from enrolment), or that streams nothing for `idle` after its
/// response head or its last chunk (Go resets its idle watch on both): a player that stopped reading never polls its
/// body again, so neither limit can live in the body. Cancelling the request drops the player's connection, which frees
/// its slot. Runs from enrolment until the request ends.
async fn watchdog(
    req: Cancel,
    done: Cancel,
    progress: Arc<Progress>,
    idle: Duration,
    cap: Duration,
) {
    let deadline = tokio::time::sleep(cap);
    tokio::pin!(deadline);
    loop {
        let wake = if progress.streaming.load(Ordering::Acquire) {
            progress.last() + idle
        } else {
            tokio::time::Instant::now() + idle
        };
        tokio::select! {
            _ = done.canceled() => return,
            _ = req.canceled() => return,
            _ = &mut deadline => {
                req.cancel();
                return;
            }
            _ = tokio::time::sleep_until(wake) => {
                if progress.streaming.load(Ordering::Acquire)
                    && tokio::time::Instant::now() >= progress.last() + idle
                {
                    req.cancel();
                    return;
                }
            }
        }
    }
}

async fn handle(
    inner: Arc<ProxyInner>,
    req: Request<Incoming>,
    conn_cancel: Cancel,
) -> Response<ProxyBodyBox> {
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        let mut r = plain(StatusCode::METHOD_NOT_ALLOWED);
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return r;
    }
    let Some((token, route_id, _file)) = parse_route_path(req.uri().path()) else {
        return plain(StatusCode::NOT_FOUND);
    };
    if !ct_eq(token.as_bytes(), inner.token.as_bytes()) {
        return plain(StatusCode::FORBIDDEN);
    }
    match single_header(req.headers(), &header::HOST) {
        Ok(Some(h)) if h.as_bytes() == inner.host.as_bytes() => {}
        _ => return plain(StatusCode::FORBIDDEN),
    }
    let (range, if_range) = match (
        single_header(req.headers(), &header::RANGE),
        single_header(req.headers(), &header::IF_RANGE),
    ) {
        (Ok(r), Ok(ir)) => (r.cloned(), ir.cloned()),
        _ => return plain(StatusCode::BAD_REQUEST),
    };
    if range.as_ref().is_some_and(|r| !valid_range(r))
        || if_range.as_ref().is_some_and(|r| !valid_if_range(r))
    {
        return plain(StatusCode::BAD_REQUEST);
    }

    // Look the route up and enrol the request in one critical section, before it waits for a stream slot: a route
    // whose owner was retired answers 410, and a retirement committed after this finds the enrolled request.
    let req_cancel = inner.shutdown.child();
    let (target, context, path, tag, enrol) = {
        let mut st = lock(&inner.state);
        let Some(i) = find_route(&st.routes, route_id).filter(|_| !st.closed) else {
            return plain(StatusCode::NOT_FOUND);
        };
        if st.routes[i].retired() {
            st.routes.swap_remove(i);
            return plain(StatusCode::GONE);
        }
        st.tick += 1;
        let tick = st.tick;
        let route = &mut st.routes[i];
        route.last_used = tick;
        let tag = match &route.owner {
            None => None,
            Some(fence) => match inner.owners.tag_fenced(fence) {
                Ok(tag) => Some(tag),
                Err(OwnerError::Retired) => {
                    st.routes.swap_remove(i);
                    return plain(StatusCode::GONE);
                }
                Err(OwnerError::Busy) => return plain(StatusCode::SERVICE_UNAVAILABLE),
            },
        };
        if let Some(t) = &tag {
            req_cancel.link_to(t.cancel());
        }
        let (target, context, path, dedup, owner) = (
            route.target.clone(),
            route.context.clone(),
            route.path.clone(),
            route.dedup.clone(),
            route.owner.clone(),
        );
        st.next_stream += 1;
        let id = st.next_stream;
        st.streams.insert(
            id,
            StreamEntry {
                route_dedup: dedup,
                owner,
                cancel: req_cancel.clone(),
            },
        );
        (
            target,
            context,
            path,
            tag,
            Enrolment {
                inner: Arc::clone(&inner),
                id,
                done: Cancel::new(),
            },
        )
    };
    // Cancelling the request drops its connection.
    conn_cancel.link_to(&req_cancel);
    let progress = Arc::new(Progress::new());
    tokio::spawn(watchdog(
        req_cancel.clone(),
        enrol.done.clone(),
        Arc::clone(&progress),
        inner.cfg.idle_timeout,
        inner.cfg.max_duration,
    ));
    let retired = || tag.as_ref().is_some_and(|t| !t.fence().is_current());

    let permit = tokio::select! {
        biased;
        _ = req_cancel.canceled() => return plain(StatusCode::SERVICE_UNAVAILABLE),
        p = Arc::clone(&inner.sem).acquire_owned() => match p {
            Ok(p) => p,
            Err(_) => return plain(StatusCode::SERVICE_UNAVAILABLE),
        },
    };
    // The owner may have been retired while this request waited for its slot.
    if retired() {
        return plain(StatusCode::GONE);
    }

    inner.upstream_calls.fetch_add(1, Ordering::Relaxed);
    let up_cancel = req_cancel.child();
    let fetch = inner.upstream.fetch(UpstreamRequest {
        target,
        context,
        owner: tag.clone(),
        method: method.clone(),
        path,
        range,
        if_range,
        cancel: up_cancel.clone(),
    });
    let upstream = tokio::select! {
        r = fetch => r,
        _ = tokio::time::sleep(inner.cfg.upstream_timeout) => {
            up_cancel.cancel();
            return plain(StatusCode::GATEWAY_TIMEOUT);
        }
    };
    let up = match upstream {
        Ok(up) => up,
        Err(PoolError::Retired) => return plain(StatusCode::GONE),
        Err(_) if retired() => return plain(StatusCode::GONE),
        Err(PoolError::Timeout) => return plain(StatusCode::GATEWAY_TIMEOUT),
        Err(_) => return plain(StatusCode::BAD_GATEWAY),
    };

    let mut resp = Response::new(if method == Method::HEAD {
        drop(up.body);
        Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed_unsync()
    } else {
        progress.touch();
        progress.streaming.store(true, Ordering::Release);
        ProxyBody {
            inner: up.body,
            progress: Arc::clone(&progress),
            cancel: req_cancel.canceled_owned(),
            _hold: Hold {
                _permit: permit,
                _enrol: enrol,
                _tag: tag,
            },
        }
        .boxed_unsync()
    });
    *resp.status_mut() = up.status;
    let dst = resp.headers_mut();
    for name in ALLOWED_RESPONSE_HEADERS.iter() {
        if let Some(v) = up.headers.get(name) {
            dst.insert(name.clone(), v.clone());
        }
    }
    resp
}

/// What a streaming response holds until it ends.
struct Hold {
    _permit: OwnedSemaphorePermit,
    _enrol: Enrolment,
    _tag: Option<super::owner_gen::OwnerTag>,
}

/// The upstream body with its cancellation; every chunk counts as progress for the request's watchdog.
struct ProxyBody {
    inner: ProxyBodyBox,
    progress: Arc<Progress>,
    cancel: BoxFuture<'static, ()>,
    _hold: Hold,
}

impl Body for ProxyBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let this = &mut *self;
        if this.cancel.as_mut().poll(cx).is_ready() {
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "media request canceled",
            ))));
        }
        let r = Pin::new(&mut this.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &r
            && frame.data_ref().is_some_and(|d| !d.is_empty())
        {
            this.progress.touch();
        }
        r
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
