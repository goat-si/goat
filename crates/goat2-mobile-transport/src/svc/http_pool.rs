//! HTTP/1.1 over Pen streams with a per-node session pool (Go `apps/mobile/modules/goat-pen/go/session_pool.go` and
//! `http_tunnel.go`).
//!
//! Every image, video, voice or file request used to dial a fresh Pen session and close it after one response. The pool
//! keeps a finished session open as an HTTP/1.1 keep-alive connection to the host's phone router and hands it to the
//! next request for the same key, so a burst of requests costs one dial. A key is (phone key, node id, node key,
//! service) and, for owned work, the owner and its generation: sessions of different owners or generations never mix.
//!
//! Bounds (contract "Phone slots"): a key never has more than [POOL_MAX_LIVE] sessions open (busy, idle, dialing or
//! still closing), keeps at most [POOL_MAX_IDLE] idle one for [POOL_IDLE_TIMEOUT] by both clocks, and drops an idle
//! session that lies across a device sleep. A request waits [POOL_BUSY_GRACE] for a busy session before a second one is
//! dialed.
//!
//! The [PoolDialer] opens one Pen service stream. Its contract (owner fence): it calls [DialFence::is_canceled]
//! synchronously right before the dial reaches the network and again right before it sends the handshake's
//! confirmation, and gives up when either returns true. A session that comes up anyway for a retired generation is
//! closed here, never handed over or kept.

use super::owner_gen::{Owner, OwnerFence, OwnerRegistry, OwnerSweeper, OwnerTag};
use super::{BoxFuture, Cancel, ClockReading, SvcClock, SystemSvcClock, lock};
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::client::conn::http1;
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode, Version};
use hyper_util::rt::TokioIo;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::oneshot;

pub const POOL_MAX_LIVE: usize = 2;
pub const POOL_MAX_IDLE: usize = 1;
pub const POOL_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
pub const POOL_BUSY_GRACE: Duration = Duration::from_millis(250);
pub const POOL_SLEEP_GAP: Duration = Duration::from_secs(2);
/// How long a dial that needs a phone slot waits for the node's idle sessions to close.
pub const POOL_CLOSE_IDLE_WAIT: Duration = Duration::from_secs(1);
/// Bound of one session's close (a Pen close handshake is 5 s + 5 s).
pub const POOL_CLOSE_BOUND: Duration = Duration::from_secs(10);

pub const DEFAULT_HTTP_TIMEOUT_MS: u64 = 30_000;
pub const MAX_HTTP_TIMEOUT_MS: u64 = 120_000;
pub const MAX_HTTP_TRANSFER: Duration = Duration::from_secs(30 * 60);
pub const DEFAULT_MAX_RESPONSE_BYTES: u64 = 128 * 1024 * 1024;
pub const HARD_MAX_RESPONSE_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_ERROR_RESPONSE_BYTES: u64 = 64 * 1024;
pub const MAX_UPLOAD_REQUEST_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_UPLOAD_RESPONSE_BYTES: u64 = 8 * 1024 * 1024;

/// A byte stream the pool can run HTTP/1.1 on (a Pen service stream).
pub trait PoolIo: AsyncRead + AsyncWrite + Send + Unpin + 'static {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + 'static> PoolIo for T {}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PoolError {
    #[error("svc: this phone key was signed out")]
    Retired,
    #[error("svc: too many requests for this phone key")]
    OwnerBusy,
    #[error("svc: canceled")]
    Canceled,
    #[error("svc: http idle timeout")]
    Timeout,
    /// The dial failed (a Pen close code when it had one).
    #[error("svc: dial failed: {message}")]
    Dial { code: Option<u16>, message: String },
    #[error("svc: http exchange failed: {0}")]
    Http(String),
    #[error("svc: {0}")]
    Invalid(String),
    #[error("svc: {0}")]
    TooLarge(String),
    #[error("svc: {0}")]
    Io(String),
    #[error("svc: {0}")]
    Resume(String),
}

impl From<super::owner_gen::OwnerError> for PoolError {
    fn from(e: super::owner_gen::OwnerError) -> Self {
        match e {
            super::owner_gen::OwnerError::Retired => Self::Retired,
            super::owner_gen::OwnerError::Busy => Self::OwnerBusy,
        }
    }
}

/// Where a request goes.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PoolTarget {
    /// The phone key's noise public key (base64url).
    pub phone_key: String,
    pub node_id: String,
    /// The node's noise public key (base64url).
    pub node_noise_pub: String,
    pub service: String,
}

impl std::fmt::Debug for PoolTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolTarget")
            .field("node_id", &self.node_id)
            .field("service", &self.service)
            .finish_non_exhaustive()
    }
}

impl PoolTarget {
    fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.phone_key, self.node_id, self.node_noise_pub, self.service
        )
    }

    fn node_prefix(phone_key: &str, node_id: &str) -> String {
        format!("{phone_key}|{node_id}|")
    }
}

/// A dial's cancellation: the pool's (eviction, sweep, the waiting requests gave up) or its owner's retirement.
#[derive(Clone, Debug)]
pub struct DialFence {
    cancel: Cancel,
    owner: Option<OwnerFence>,
}

impl DialFence {
    pub fn new(cancel: Cancel, owner: Option<OwnerFence>) -> Self {
        Self { cancel, owner }
    }

    /// True once the dial must stop. One atomic load each; call it right before the network and right before the
    /// handshake's confirmation.
    pub fn is_canceled(&self) -> bool {
        self.cancel.is_canceled() || self.is_retired()
    }

    /// True once the dial's owner generation was retired.
    pub fn is_retired(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| !o.is_current())
    }

    /// Resolves on the pool's cancellation (a sweep cancels it too).
    pub async fn canceled(&self) {
        self.cancel.canceled().await
    }
}

/// Opens one Pen service stream for the pool. See the module docs for the fence contract.
pub trait PoolDialer: Send + Sync + 'static {
    fn dial(
        &self,
        target: PoolTarget,
        fence: DialFence,
    ) -> BoxFuture<'static, Result<Box<dyn PoolIo>, PoolError>>;
}

/// Pool bounds (defaults: Go parity).
#[derive(Clone)]
pub struct PoolConfig {
    pub max_live: usize,
    pub max_idle: usize,
    pub idle_timeout: Duration,
    pub busy_grace: Duration,
    pub sleep_gap: Duration,
    pub close_idle_wait: Duration,
    pub close_bound: Duration,
    pub clock: Arc<dyn SvcClock>,
}

impl std::fmt::Debug for PoolConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolConfig")
            .field("max_live", &self.max_live)
            .field("max_idle", &self.max_idle)
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_live: POOL_MAX_LIVE,
            max_idle: POOL_MAX_IDLE,
            idle_timeout: POOL_IDLE_TIMEOUT,
            busy_grace: POOL_BUSY_GRACE,
            sleep_gap: POOL_SLEEP_GAP,
            close_idle_wait: POOL_CLOSE_IDLE_WAIT,
            close_bound: POOL_CLOSE_BOUND,
            clock: Arc::new(SystemSvcClock::new()),
        }
    }
}

/// One key's counts, for tests and diagnostics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NodeStats {
    /// Sessions open: busy, idle or still closing (a dial in flight not counted).
    pub live: usize,
    pub idle: usize,
    pub dialing: bool,
    pub waiters: usize,
}

type ReqBody = BoxBody<Bytes, std::io::Error>;

/// The body of a pooled request, rebuilt for a retry.
#[derive(Debug, Clone)]
pub enum RequestBody {
    Empty,
    Bytes(Bytes),
    /// A regular file of `len` bytes, read in chunks.
    File {
        path: PathBuf,
        len: u64,
    },
}

/// One HTTP/1.1 request for [HttpPool::request].
#[derive(Debug, Clone)]
pub struct PoolRequest {
    pub method: Method,
    /// A relative path (validated by [validate_http_path]).
    pub path: String,
    pub headers: HeaderMap,
    pub body: RequestBody,
}

struct IoStats {
    read: AtomicU64,
    ended: AtomicBool,
}

/// Counts bytes read (a reused session that died before the host sent a byte may be retried) and records the stream's
/// end.
struct CountingIo {
    inner: Box<dyn PoolIo>,
    stats: Arc<IoStats>,
}

impl AsyncRead for CountingIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let wanted = buf.remaining() > 0;
        let stats = Arc::clone(&self.stats);
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        match &r {
            Poll::Ready(Ok(())) => {
                let n = buf.filled().len() - before;
                stats.read.fetch_add(n as u64, Ordering::AcqRel);
                if n == 0 && wanted {
                    stats.ended.store(true, Ordering::Release);
                }
            }
            Poll::Ready(Err(_)) => stats.ended.store(true, Ordering::Release),
            Poll::Pending => {}
        }
        r
    }
}

impl AsyncWrite for CountingIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let stats = Arc::clone(&self.stats);
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(r, Poll::Ready(Err(_))) {
            stats.ended.store(true, Ordering::Release);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// One HTTP/1.1 connection over a Pen stream.
struct Session {
    id: u64,
    sender: http1::SendRequest<ReqBody>,
    conn: tokio::task::JoinHandle<()>,
    stats: Arc<IoStats>,
    epoch: u64,
    idle_at: Option<ClockReading>,
    idle_token: u64,
}

impl Session {
    async fn start(io: Box<dyn PoolIo>, id: u64, epoch: u64) -> Result<Self, PoolError> {
        let stats = Arc::new(IoStats {
            read: AtomicU64::new(0),
            ended: AtomicBool::new(false),
        });
        let io = CountingIo {
            inner: io,
            stats: Arc::clone(&stats),
        };
        let (sender, conn) = http1::Builder::new()
            .handshake::<_, ReqBody>(TokioIo::new(io))
            .await
            .map_err(|e| PoolError::Http(e.to_string()))?;
        let conn = tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(Self {
            id,
            sender,
            conn,
            stats,
            epoch,
            idle_at: None,
            idle_token: 0,
        })
    }

    /// Fit for another request: the connection did not end, saw no stray byte (hyper ends an idle connection that
    /// receives one) and its stream neither ended nor broke.
    fn healthy(&self) -> bool {
        !self.sender.is_closed()
            && !self.conn.is_finished()
            && !self.stats.ended.load(Ordering::Acquire)
    }

    /// Closes the session: the connection shuts its stream down, bounded by `bound`.
    async fn close(self, bound: Duration) {
        let Session { sender, conn, .. } = self;
        drop(sender);
        let abort = conn.abort_handle();
        if tokio::time::timeout(bound, conn).await.is_err() {
            abort.abort();
        }
    }
}

struct Waiter {
    id: u64,
    tx: oneshot::Sender<Result<(Session, bool), PoolError>>,
    /// May make a second session dial (it waited out the busy grace, or retries a dead session).
    urgent: Arc<AtomicBool>,
}

struct NodePool {
    target: PoolTarget,
    owner: Option<OwnerFence>,
    idle: Vec<Session>,
    live: usize,
    dialing: Option<Cancel>,
    waiters: VecDeque<Waiter>,
}

impl NodePool {
    fn retired(&self) -> bool {
        self.owner.as_ref().is_some_and(|o| !o.is_current())
    }
}

struct PoolState {
    epoch: u64,
    nodes: HashMap<String, NodePool>,
}

struct PoolInner {
    dialer: Arc<dyn PoolDialer>,
    cfg: PoolConfig,
    state: Mutex<PoolState>,
    dials: AtomicU64,
    next_id: AtomicU64,
    sweeper: std::sync::OnceLock<Arc<PoolSweeper>>,
}

/// The HTTP tunnel's session pool. Clones share it.
#[derive(Clone)]
pub struct HttpPool {
    inner: Arc<PoolInner>,
}

impl std::fmt::Debug for HttpPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpPool")
            .field("dials", &self.dials())
            .finish_non_exhaustive()
    }
}

impl HttpPool {
    /// A pool over `dialer`. With `owners`, a sweep of an owner reaches this pool's dials, waiters and idle sessions.
    pub fn new(
        dialer: Arc<dyn PoolDialer>,
        cfg: PoolConfig,
        owners: Option<&OwnerRegistry>,
    ) -> Self {
        let inner = Arc::new(PoolInner {
            dialer,
            cfg,
            state: Mutex::new(PoolState {
                epoch: 0,
                nodes: HashMap::new(),
            }),
            dials: AtomicU64::new(0),
            next_id: AtomicU64::new(1),
            sweeper: std::sync::OnceLock::new(),
        });
        if let Some(owners) = owners {
            let sweeper = Arc::new(PoolSweeper(Arc::downgrade(&inner)));
            let weak: std::sync::Weak<dyn OwnerSweeper> = Arc::downgrade(&sweeper) as _;
            owners.register_sweeper(weak);
            let _ = inner.sweeper.set(sweeper);
        }
        Self { inner }
    }

    /// Dials started so far.
    pub fn dials(&self) -> u64 {
        self.inner.dials.load(Ordering::Relaxed)
    }

    /// Counts of the key of `target` (and `owner`).
    pub fn node_stats(&self, target: &PoolTarget, owner: Option<&OwnerFence>) -> NodeStats {
        let key = pool_key(target, owner);
        lock(&self.inner.state)
            .nodes
            .get(&key)
            .map(|np| NodeStats {
                live: np.live,
                idle: np.idle.len(),
                dialing: np.dialing.is_some(),
                waiters: np.waiters.len(),
            })
            .unwrap_or_default()
    }

    /// Keys with any state (gone ones are collected).
    pub fn keys(&self) -> usize {
        lock(&self.inner.state).nodes.len()
    }

    pub fn dialer(&self) -> Arc<dyn PoolDialer> {
        Arc::clone(&self.inner.dialer)
    }

    /// Interrupts pending setup, closes idle sessions and keeps busy ones out of the pool, so the next request dials
    /// fresh. Call it after a long background stay or a network change. Returns how many idle sessions it closed.
    pub fn evict(&self) -> usize {
        self.inner.evict()
    }

    /// Closes every idle session `phone_key` holds to `node_id` and waits for them up to the close-idle wait: a dial
    /// that needs a phone slot of its own (the phone's WebSocket, a pairing, a media stream) calls it first.
    pub async fn close_idle_for_node(&self, phone_key: &str, node_id: &str) {
        self.inner.close_idle_for_node(phone_key, node_id).await
    }

    /// Runs one request on a pooled session. A reused session that fails before the host sent a byte is replaced by a
    /// fresh dial once for GET and HEAD; any request that was never written moves on too. Never after `cancel` or the
    /// owner's sweep. The session returns to the pool when the body was read to its end, and is closed when it is
    /// dropped early. `owner` stays held by the response until then.
    pub async fn request(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        req: &PoolRequest,
        cancel: &Cancel,
    ) -> Result<PooledResponse, PoolError> {
        let inner = &self.inner;
        let stop = cancel.child();
        if let Some(tag) = &owner {
            stop.link_to(tag.cancel());
        }
        let fence = owner.as_ref().map(|t| t.fence().clone());
        let retired = || fence.as_ref().is_some_and(|f| !f.is_current());
        let stop_err = |retired: bool| {
            if retired {
                PoolError::Retired
            } else {
                PoolError::Canceled
            }
        };
        let key = pool_key(target, fence.as_ref());
        let idempotent = req.method == Method::GET || req.method == Method::HEAD;
        for attempt in 0..2 {
            // A request whose owner was retired never acquires a session, a first one or a retry.
            if retired() {
                return Err(PoolError::Retired);
            }
            let http_req = build_request(target, req).await?;
            let (mut s, reused) = inner
                .acquire(&key, target, &fence, attempt > 0, &stop)
                .await
                .map_err(|e| if retired() { PoolError::Retired } else { e })?;
            // Checked again once the session is in hand: a retirement committed while this request waited never gets
            // a request written.
            if retired() || stop.is_canceled() {
                // The session is unused: it goes back for the next request (a retired key's is closed by release).
                inner.release(&key, s, true);
                return Err(stop_err(retired()));
            }
            let mark = s.stats.read.load(Ordering::Acquire);
            let ready = tokio::select! {
                biased;
                _ = stop.canceled() => None,
                r = s.sender.ready() => Some(r),
            };
            match ready {
                None => {
                    inner.release(&key, s, false);
                    return Err(stop_err(retired()));
                }
                Some(Err(_)) => {
                    // The connection ended before a byte of this request: any request moves on.
                    inner.release(&key, s, false);
                    if attempt == 0 && !stop.is_canceled() {
                        continue;
                    }
                    return Err(PoolError::Http("the pooled session closed".into()));
                }
                Some(Ok(())) => {}
            }
            // The last check before the first byte of the request.
            if retired() {
                inner.release(&key, s, false);
                return Err(PoolError::Retired);
            }
            let sent = s.sender.try_send_request(http_req);
            let res = tokio::select! {
                biased;
                _ = stop.canceled() => {
                    inner.release(&key, s, false);
                    return Err(stop_err(retired()));
                }
                r = sent => r,
            };
            match res {
                Ok(resp) => {
                    let keep = keep_after(&req.method, &resp);
                    let guard = Guard {
                        pool: Some(Arc::clone(inner)),
                        key,
                        session: Some(s),
                        keep,
                        stop: stop.clone(),
                        owner,
                        close_bound: inner.cfg.close_bound,
                    };
                    return Ok(PooledResponse::new(resp, guard));
                }
                Err(err) => {
                    let unsent = err.message().is_some();
                    let got_bytes = s.stats.read.load(Ordering::Acquire) > mark;
                    inner.release(&key, s, false);
                    let retry = attempt == 0
                        && !stop.is_canceled()
                        && (unsent || (reused && idempotent && !got_bytes));
                    if retry {
                        continue;
                    }
                    if stop.is_canceled() {
                        return Err(stop_err(retired()));
                    }
                    return Err(PoolError::Http(err.into_error().to_string()));
                }
            }
        }
        Err(PoolError::Http("the pooled session closed".into()))
    }

    /// One request on a session of its own (outside the pool's slots, after closing the node's idle sessions), with
    /// `Connection: close`: the media proxy's upstream. The same owner fences as [Self::request].
    pub async fn request_fresh(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        req: &PoolRequest,
        cancel: &Cancel,
    ) -> Result<PooledResponse, PoolError> {
        let stop = cancel.child();
        if let Some(tag) = &owner {
            stop.link_to(tag.cancel());
        }
        let fence = owner.as_ref().map(|t| t.fence().clone());
        let retired = || fence.as_ref().is_some_and(|f| !f.is_current());
        self.close_idle_for_node(&target.phone_key, &target.node_id)
            .await;
        if retired() {
            return Err(PoolError::Retired);
        }
        let mut http_req = build_request(target, req).await?;
        http_req
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
        let dial_fence = DialFence::new(stop.clone(), fence.clone());
        self.inner.dials.fetch_add(1, Ordering::Relaxed);
        let io = tokio::select! {
            biased;
            _ = stop.canceled() => return Err(if retired() { PoolError::Retired } else { PoolError::Canceled }),
            r = self.inner.dialer.dial(target.clone(), dial_fence) => r?,
        };
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut s = Session::start(io, id, 0).await?;
        let bound = self.inner.cfg.close_bound;
        // A dial that came up after the retirement never sends its request.
        if retired() || stop.is_canceled() {
            tokio::spawn(s.close(bound));
            return Err(if retired() {
                PoolError::Retired
            } else {
                PoolError::Canceled
            });
        }
        let ready = tokio::select! {
            biased;
            _ = stop.canceled() => None,
            r = s.sender.ready() => Some(r),
        };
        if !matches!(ready, Some(Ok(()))) || retired() {
            tokio::spawn(s.close(bound));
            return Err(if retired() {
                PoolError::Retired
            } else if stop.is_canceled() {
                PoolError::Canceled
            } else {
                PoolError::Http("the session closed".into())
            });
        }
        let sent = s.sender.try_send_request(http_req);
        let res = tokio::select! {
            biased;
            _ = stop.canceled() => None,
            r = sent => Some(r),
        };
        match res {
            Some(Ok(resp)) => {
                let guard = Guard {
                    pool: None,
                    key: String::new(),
                    session: Some(s),
                    keep: false,
                    stop: stop.clone(),
                    owner,
                    close_bound: bound,
                };
                Ok(PooledResponse::new(resp, guard))
            }
            Some(Err(e)) => {
                tokio::spawn(s.close(bound));
                Err(PoolError::Http(e.into_error().to_string()))
            }
            None => {
                tokio::spawn(s.close(bound));
                Err(if retired() {
                    PoolError::Retired
                } else {
                    PoolError::Canceled
                })
            }
        }
    }
}

fn pool_key(target: &PoolTarget, owner: Option<&OwnerFence>) -> String {
    match owner {
        None => target.key(),
        Some(o) => format!("{}|{}", target.key(), o.key_suffix()),
    }
}

impl PoolInner {
    fn now(&self) -> ClockReading {
        self.cfg.clock.now()
    }

    /// Returns a session for `key`: an idle one (reused), the result of a dial, or one another request released.
    /// `fresh` skips idle sessions and may dial at once (a retry). `stop` abandons the wait.
    async fn acquire(
        self: &Arc<Self>,
        key: &str,
        target: &PoolTarget,
        owner: &Option<OwnerFence>,
        fresh: bool,
        stop: &Cancel,
    ) -> Result<(Session, bool), PoolError> {
        let (id, mut rx, urgent) = {
            let mut st = lock(&self.state);
            if stop.is_canceled() {
                return Err(PoolError::Canceled);
            }
            let np = st.nodes.entry(key.to_owned()).or_insert_with(|| NodePool {
                target: target.clone(),
                owner: owner.clone(),
                idle: Vec::new(),
                live: 0,
                dialing: None,
                waiters: VecDeque::new(),
            });
            // The generation is read here under the pool lock: a sweep that runs after this sees the waiter below.
            if np.retired() {
                self.gc_locked(&mut st, key);
                return Err(PoolError::Retired);
            }
            if !fresh && let Some(s) = self.take_idle_locked(&mut st, key) {
                return Ok((s, true));
            }
            let np = st.nodes.get_mut(key).expect("node pool present");
            let (tx, rx) = oneshot::channel();
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let urgent = Arc::new(AtomicBool::new(fresh));
            np.waiters.push_back(Waiter {
                id,
                tx,
                urgent: Arc::clone(&urgent),
            });
            self.maybe_dial_locked(&mut st, key);
            (id, rx, urgent)
        };
        let grace = tokio::time::sleep(self.cfg.busy_grace);
        tokio::pin!(grace);
        let mut grace_done = fresh;
        loop {
            tokio::select! {
                r = &mut rx => return r.unwrap_or(Err(PoolError::Canceled)),
                _ = &mut grace, if !grace_done => {
                    grace_done = true;
                    let mut st = lock(&self.state);
                    let queued = st
                        .nodes
                        .get(key)
                        .is_some_and(|np| np.waiters.iter().any(|w| w.id == id));
                    if queued {
                        urgent.store(true, Ordering::Release);
                        self.maybe_dial_locked(&mut st, key);
                    }
                }
                _ = stop.canceled() => {
                    {
                        let mut st = lock(&self.state);
                        let removed = st.nodes.get_mut(key).is_some_and(|np| {
                            let before = np.waiters.len();
                            np.waiters.retain(|w| w.id != id);
                            np.waiters.len() != before
                        });
                        if removed {
                            self.gc_locked(&mut st, key);
                            return Err(PoolError::Canceled);
                        }
                    }
                    // Handed over just as this request gave up: it is unused, so it goes back for the next one.
                    if let Ok(Ok((s, _))) = rx.await {
                        self.release(key, s, true);
                    }
                    return Err(PoolError::Canceled);
                }
            }
        }
    }

    /// Starts the key's one dial when a waiter needs it: nothing is open, or a waiter waited out the busy grace, and
    /// the key is below its session cap.
    fn maybe_dial_locked(self: &Arc<Self>, st: &mut PoolState, key: &str) {
        let epoch = st.epoch;
        let Some(np) = st.nodes.get_mut(key) else {
            return;
        };
        if np.retired() {
            fail_waiters(np, PoolError::Retired);
            return;
        }
        np.waiters.retain(|w| !w.tx.is_closed());
        if np.dialing.is_some() || np.live >= self.cfg.max_live {
            return;
        }
        let need = np
            .waiters
            .iter()
            .any(|w| np.live == 0 || w.urgent.load(Ordering::Acquire));
        if !need {
            return;
        }
        let cancel = Cancel::new();
        np.dialing = Some(cancel.clone());
        let fence = DialFence::new(cancel, np.owner.clone());
        let target = np.target.clone();
        self.dials.fetch_add(1, Ordering::Relaxed);
        let me = Arc::clone(self);
        let key = key.to_owned();
        tokio::spawn(async move {
            let res = if fence.is_retired() {
                Err(PoolError::Retired)
            } else if fence.is_canceled() {
                Err(PoolError::Canceled)
            } else {
                me.dialer.dial(target, fence.clone()).await
            };
            let id = me.next_id.fetch_add(1, Ordering::Relaxed);
            let res = match res {
                Ok(io) => Session::start(io, id, epoch).await,
                Err(e) => Err(e),
            };
            me.dial_done(&key, epoch, res);
        });
    }

    fn dial_done(self: &Arc<Self>, key: &str, epoch: u64, res: Result<Session, PoolError>) {
        let mut st = lock(&self.state);
        let cur_epoch = st.epoch;
        let Some(np) = st.nodes.get_mut(key) else {
            // Unreachable: a key with a dial in flight is never collected. Close what came up.
            if let Ok(s) = res {
                tokio::spawn(s.close(self.cfg.close_bound));
            }
            return;
        };
        np.dialing = None;
        if np.retired() {
            // Its owner was retired while it dialed: a session that came up anyway is closed, never handed over or kept.
            if let Ok(s) = res {
                np.live += 1;
                self.drop_locked(key, s);
            }
            fail_waiters(np, PoolError::Retired);
            self.gc_locked(&mut st, key);
            return;
        }
        match res {
            Err(PoolError::Canceled) if epoch != cur_epoch => {
                // An eviction cancelled its setup; no HTTP byte was sent. Dial again on the new path.
                self.maybe_dial_locked(&mut st, key);
                self.gc_locked(&mut st, key);
            }
            Ok(s) if epoch != cur_epoch => {
                // Dialed before an eviction (a network change): it may sit on the old path.
                np.live += 1;
                self.drop_locked(key, s);
            }
            Err(e) => {
                // One dial answers every request waiting on it: with nothing open it fails them all; with a session
                // still busy, only the requests that asked for this dial get its failure.
                let live = np.live;
                let mut kept = VecDeque::new();
                for w in np.waiters.drain(..) {
                    if live == 0 || w.urgent.load(Ordering::Acquire) {
                        let _ = w.tx.send(Err(e.clone()));
                    } else {
                        kept.push_back(w);
                    }
                }
                np.waiters = kept;
                self.gc_locked(&mut st, key);
            }
            Ok(s) => {
                np.live += 1;
                if let Some(s) = hand_locked(np, s, false) {
                    self.put_idle_locked(&mut st, key, s);
                }
                self.maybe_dial_locked(&mut st, key);
            }
        }
    }

    /// Returns a session after an exchange: to a waiting request or the idle list when the exchange left it reusable,
    /// otherwise it closes it.
    fn release(self: &Arc<Self>, key: &str, s: Session, reusable: bool) {
        let mut st = lock(&self.state);
        let epoch = st.epoch;
        let Some(np) = st.nodes.get_mut(key) else {
            tokio::spawn(s.close(self.cfg.close_bound));
            return;
        };
        if !reusable || s.epoch != epoch || np.retired() || !s.healthy() {
            self.drop_locked(key, s);
            self.maybe_dial_locked(&mut st, key);
            self.gc_locked(&mut st, key);
            return;
        }
        if let Some(s) = hand_locked(np, s, true) {
            self.put_idle_locked(&mut st, key, s);
        }
    }

    /// Closes `s` in the background. It stays counted in `live` until its close returns, so a key never has more than
    /// `max_live` sessions open, closing ones included.
    fn drop_locked(self: &Arc<Self>, key: &str, s: Session) {
        let me = Arc::clone(self);
        let key = key.to_owned();
        tokio::spawn(async move {
            s.close(me.cfg.close_bound).await;
            me.closed(&key);
        });
    }

    fn closed(self: &Arc<Self>, key: &str) {
        let mut st = lock(&self.state);
        if let Some(np) = st.nodes.get_mut(key) {
            np.live = np.live.saturating_sub(1);
        }
        self.maybe_dial_locked(&mut st, key);
        self.gc_locked(&mut st, key);
    }

    fn put_idle_locked(self: &Arc<Self>, st: &mut PoolState, key: &str, mut s: Session) {
        let epoch = st.epoch;
        let now = self.now();
        let Some(np) = st.nodes.get_mut(key) else {
            tokio::spawn(s.close(self.cfg.close_bound));
            return;
        };
        if s.epoch != epoch || np.retired() || np.idle.len() >= self.cfg.max_idle {
            self.drop_locked(key, s);
            self.gc_locked(st, key);
            return;
        }
        let token = self.next_id.fetch_add(1, Ordering::Relaxed);
        s.idle_at = Some(now);
        s.idle_token = token;
        let id = s.id;
        np.idle.push(s);
        let me = Arc::clone(self);
        let key = key.to_owned();
        let ttl = self.cfg.idle_timeout;
        tokio::spawn(async move {
            tokio::time::sleep(ttl).await;
            let mut st = lock(&me.state);
            let Some(np) = st.nodes.get_mut(&key) else {
                return;
            };
            let Some(pos) = np
                .idle
                .iter()
                .position(|c| c.id == id && c.idle_token == token)
            else {
                return;
            };
            let s = np.idle.remove(pos);
            me.drop_locked(&key, s);
            me.gc_locked(&mut st, &key);
        });
    }

    /// Pops the newest idle session that still looks alive, closing the ones that do not.
    fn take_idle_locked(self: &Arc<Self>, st: &mut PoolState, key: &str) -> Option<Session> {
        let epoch = st.epoch;
        let now = self.now();
        let np = st.nodes.get_mut(key)?;
        let retired = np.retired();
        while let Some(s) = np.idle.pop() {
            // The health check before reuse: within the idle timeout by both clocks (a timer does not fire while the
            // app is suspended), no device sleep in between, and a session still open.
            let fresh = s
                .idle_at
                .is_some_and(|at| !now.stale(at, self.cfg.idle_timeout, self.cfg.sleep_gap))
                && s.epoch == epoch
                && !retired
                && s.healthy();
            if fresh {
                return Some(s);
            }
            self.drop_locked(key, s);
        }
        None
    }

    fn gc_locked(&self, st: &mut PoolState, key: &str) {
        let gone = st.nodes.get(key).is_some_and(|np| {
            np.live == 0 && np.dialing.is_none() && np.waiters.is_empty() && np.idle.is_empty()
        });
        if gone {
            st.nodes.remove(key);
        }
    }

    fn evict(self: &Arc<Self>) -> usize {
        let mut st = lock(&self.state);
        st.epoch += 1;
        let mut n = 0;
        let keys: Vec<String> = st.nodes.keys().cloned().collect();
        for key in keys {
            let Some(np) = st.nodes.get_mut(&key) else {
                continue;
            };
            if let Some(d) = &np.dialing {
                // Cancels setup only; the slot is kept until the dial returns.
                d.cancel();
            }
            let idle = std::mem::take(&mut np.idle);
            n += idle.len();
            for s in idle {
                self.drop_locked(&key, s);
            }
            self.gc_locked(&mut st, &key);
        }
        n
    }

    async fn close_idle_for_node(self: &Arc<Self>, phone_key: &str, node_id: &str) {
        let prefix = PoolTarget::node_prefix(phone_key, node_id);
        let closing: Vec<(String, Session)> = {
            let mut st = lock(&self.state);
            st.nodes
                .iter_mut()
                .filter(|(k, _)| k.starts_with(&prefix))
                .flat_map(|(k, np)| {
                    std::mem::take(&mut np.idle)
                        .into_iter()
                        .map(move |s| (k.clone(), s))
                })
                .collect()
        };
        if closing.is_empty() {
            return;
        }
        let mut set = tokio::task::JoinSet::new();
        for (key, s) in closing {
            let me = Arc::clone(self);
            set.spawn(async move {
                s.close(me.cfg.close_bound).await;
                me.closed(&key);
            });
        }
        // A close still running after the wait goes on behind the dial.
        let _ = tokio::time::timeout(self.cfg.close_idle_wait, async {
            while set.join_next().await.is_some() {}
        })
        .await;
        set.detach_all();
    }
}

/// The pool's entry in an owner registry (held weakly by the registry, owned by the pool).
struct PoolSweeper(std::sync::Weak<PoolInner>);

impl OwnerSweeper for PoolSweeper {
    /// Stops the pools of `owner`'s generations below `below`: cancels their dial's setup (a session that comes up
    /// anyway is closed when the dial returns), fails their waiting requests and closes their idle sessions (each stays
    /// counted until its close returns). A busy session belongs to a request, which the owner's tag cancels; it is
    /// closed when it comes back.
    fn sweep_owner(&self, owner: &Arc<Owner>, below: u64) -> usize {
        let Some(pool) = self.0.upgrade() else {
            return 0;
        };
        let mut st = lock(&pool.state);
        let keys: Vec<String> = st
            .nodes
            .iter()
            .filter(|(_, np)| np.owner.as_ref().is_some_and(|o| o.is_below(owner, below)))
            .map(|(k, _)| k.clone())
            .collect();
        let mut n = 0;
        for key in keys {
            let Some(np) = st.nodes.get_mut(&key) else {
                continue;
            };
            if let Some(d) = &np.dialing {
                d.cancel();
                n += 1;
            }
            n += np.waiters.len();
            fail_waiters(np, PoolError::Retired);
            let idle = std::mem::take(&mut np.idle);
            n += idle.len();
            for s in idle {
                pool.drop_locked(&key, s);
            }
            pool.gc_locked(&mut st, &key);
        }
        n
    }
}

fn fail_waiters(np: &mut NodePool, err: PoolError) {
    for w in np.waiters.drain(..) {
        let _ = w.tx.send(Err(err.clone()));
    }
}

/// Gives `s` to the oldest waiter still waiting; returns it when there is none.
fn hand_locked(np: &mut NodePool, mut s: Session, reused: bool) -> Option<Session> {
    while let Some(w) = np.waiters.pop_front() {
        match w.tx.send(Ok((s, reused))) {
            Ok(()) => return None,
            Err(Ok((back, _))) => s = back,
            Err(Err(_)) => unreachable!("a hand-over sends Ok"),
        }
    }
    Some(s)
}

/// Whether a connection may carry another request after `resp` (GOAT 1 penFetch.ts): a body delimited by its length or
/// by chunks, and no close asked. HEAD, 204 and 304 carry no delimiter, so a stray body after them could not be told
/// from the next response: the connection ends.
fn keep_after<B>(method: &Method, resp: &Response<B>) -> bool {
    let h = resp.headers();
    let close = h.get_all(header::CONNECTION).iter().any(|v| {
        v.to_str()
            .is_ok_and(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case("close")))
    });
    let chunked = h
        .get(header::TRANSFER_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("chunked"));
    !close
        && resp.version() == Version::HTTP_11
        && *method != Method::HEAD
        && resp.status() != StatusCode::NO_CONTENT
        && resp.status() != StatusCode::NOT_MODIFIED
        && (h.contains_key(header::CONTENT_LENGTH) || chunked)
}

async fn build_request(
    target: &PoolTarget,
    req: &PoolRequest,
) -> Result<Request<ReqBody>, PoolError> {
    validate_http_path(&req.path)?;
    let body: ReqBody = match &req.body {
        RequestBody::Empty => Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed(),
        RequestBody::Bytes(b) => Full::new(b.clone()).map_err(|never| match never {}).boxed(),
        RequestBody::File { path, len } => {
            let file = tokio::fs::File::open(path)
                .await
                .map_err(|e| PoolError::Io(format!("open upload source: {e}")))?;
            ReaderBody {
                file,
                remaining: *len,
                buf: vec![0u8; 64 * 1024],
            }
            .boxed()
        }
    };
    let mut builder = Request::builder()
        .method(req.method.clone())
        .uri(req.path.as_str())
        .version(Version::HTTP_11);
    for (name, value) in &req.headers {
        builder = builder.header(name, value);
    }
    builder = builder.header(header::HOST, target.node_id.as_str());
    match &req.body {
        RequestBody::Empty => {}
        RequestBody::Bytes(b) => {
            builder = builder.header(header::CONTENT_LENGTH, b.len());
        }
        RequestBody::File { len, .. } => {
            builder = builder.header(header::CONTENT_LENGTH, *len);
        }
    }
    builder
        .body(body)
        .map_err(|e| PoolError::Invalid(format!("request: {e}")))
}

/// A file request body of a fixed length.
struct ReaderBody {
    file: tokio::fs::File,
    remaining: u64,
    buf: Vec<u8>,
}

impl Body for ReaderBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        if self.remaining == 0 {
            return Poll::Ready(None);
        }
        let this = &mut *self;
        let want = this.buf.len().min(this.remaining as usize);
        let mut rb = ReadBuf::new(&mut this.buf[..want]);
        match Pin::new(&mut this.file).poll_read(cx, &mut rb) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
            Poll::Ready(Ok(())) => {
                let n = rb.filled().len();
                if n == 0 {
                    return Poll::Ready(Some(Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "upload source shrank",
                    ))));
                }
                this.remaining -= n as u64;
                Poll::Ready(Some(Ok(Frame::data(Bytes::copy_from_slice(
                    &this.buf[..n],
                )))))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.remaining == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

/// Keeps a response's session (and its owner tag) until the body ends.
struct Guard {
    pool: Option<Arc<PoolInner>>,
    key: String,
    session: Option<Session>,
    keep: bool,
    stop: Cancel,
    owner: Option<OwnerTag>,
    close_bound: Duration,
}

impl Guard {
    /// Hands the session back. `eof`: the whole body was read.
    fn finish(&mut self, eof: bool) {
        let Some(s) = self.session.take() else {
            return;
        };
        let current = self.owner.as_ref().is_none_or(|t| t.is_current());
        let reusable = eof && self.keep && !self.stop.is_canceled() && current;
        match &self.pool {
            Some(pool) => pool.release(&self.key, s, reusable),
            None => {
                if let Ok(rt) = tokio::runtime::Handle::try_current() {
                    rt.spawn(s.close(self.close_bound));
                }
            }
        }
        self.owner = None;
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.finish(false);
    }
}

/// A response on a pooled session.
pub struct PooledResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub version: Version,
    pub body: PooledBody,
}

impl std::fmt::Debug for PooledResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl PooledResponse {
    fn new(resp: Response<Incoming>, guard: Guard) -> Self {
        let (parts, body) = resp.into_parts();
        let cancel = guard.stop.canceled_owned();
        Self {
            status: parts.status,
            headers: parts.headers,
            version: parts.version,
            body: PooledBody {
                inner: body,
                guard: Some(guard),
                cancel,
            },
        }
    }
}

/// A response body. Reading it to its end returns the session to the pool; dropping it early closes the session. It
/// ends with an error when the request is cancelled (its owner's sweep included).
pub struct PooledBody {
    inner: Incoming,
    guard: Option<Guard>,
    cancel: BoxFuture<'static, ()>,
}

impl std::fmt::Debug for PooledBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PooledBody").finish_non_exhaustive()
    }
}

impl PooledBody {
    fn done(&mut self, eof: bool) {
        if let Some(mut g) = self.guard.take() {
            g.finish(eof);
        }
    }

    /// The next chunk of data; `None` at the end.
    pub async fn chunk(&mut self) -> Option<Result<Bytes, std::io::Error>> {
        loop {
            match self.frame().await? {
                Ok(f) => {
                    if let Ok(data) = f.into_data() {
                        return Some(Ok(data));
                    }
                }
                Err(e) => return Some(Err(e)),
            }
        }
    }
}

impl Body for PooledBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        let this = &mut *self;
        if this.guard.is_some() && this.cancel.as_mut().poll(cx).is_ready() {
            this.done(false);
            return Poll::Ready(Some(Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "request canceled",
            ))));
        }
        if this.guard.is_none() && this.inner.is_end_stream() {
            return Poll::Ready(None);
        }
        match Pin::new(&mut this.inner).poll_frame(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(None) => {
                this.done(true);
                Poll::Ready(None)
            }
            Poll::Ready(Some(Err(e))) => {
                this.done(false);
                Poll::Ready(Some(Err(std::io::Error::other(e))))
            }
            Poll::Ready(Some(Ok(frame))) => {
                if this.inner.is_end_stream() {
                    this.done(true);
                }
                Poll::Ready(Some(Ok(frame)))
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

// ---- Validation (Go http_tunnel.go) ----

const FORBIDDEN_REQUEST_HEADERS: [&str; 9] = [
    "host",
    "origin",
    "cookie",
    "transfer-encoding",
    "content-length",
    "connection",
    "upgrade",
    "proxy-connection",
    "te",
];

fn is_valid_header_token(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(
                    c,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

/// A relative request path: starts with one `/`, no control characters, no fragment, a valid origin-form target.
pub fn validate_http_path(path: &str) -> Result<(), PoolError> {
    if !path.starts_with('/') || path.starts_with("//") {
        return Err(PoolError::Invalid("invalid HTTP path".into()));
    }
    if path.bytes().any(|c| c < 0x20 || c == 0x7f) || path.contains('#') {
        return Err(PoolError::Invalid(
            "HTTP path contains control characters".into(),
        ));
    }
    let uri: hyper::Uri = path
        .parse()
        .map_err(|_| PoolError::Invalid("invalid HTTP path".into()))?;
    if uri.scheme().is_some() || uri.authority().is_some() {
        return Err(PoolError::Invalid("HTTP path must be relative".into()));
    }
    Ok(())
}

/// Parses the request headers JSON object (`{"name": "value"}`), refusing invalid names, forbidden headers and control
/// characters.
pub fn parse_headers_json(headers_json: &str) -> Result<HeaderMap, PoolError> {
    let mut out = HeaderMap::new();
    let trimmed = headers_json.trim();
    if trimmed.is_empty() {
        return Ok(out);
    }
    let raw: BTreeMap<String, String> = serde_json::from_str(trimmed)
        .map_err(|e| PoolError::Invalid(format!("invalid headers JSON: {e}")))?;
    for (k, v) in raw {
        if !is_valid_header_token(&k) {
            return Err(PoolError::Invalid(format!(
                "invalid HTTP header name {k:?}"
            )));
        }
        if FORBIDDEN_REQUEST_HEADERS.contains(&k.to_ascii_lowercase().as_str()) {
            return Err(PoolError::Invalid(format!("forbidden HTTP header {k:?}")));
        }
        if v.contains(['\r', '\n', '\0']) {
            return Err(PoolError::Invalid(format!(
                "HTTP header {k:?} contains control characters"
            )));
        }
        let name = HeaderName::from_bytes(k.as_bytes())
            .map_err(|_| PoolError::Invalid(format!("invalid HTTP header name {k:?}")))?;
        let value = HeaderValue::from_bytes(v.as_bytes())
            .map_err(|_| PoolError::Invalid(format!("invalid HTTP header value for {k:?}")))?;
        out.insert(name, value);
    }
    Ok(out)
}

/// Response headers as a JSON object of lowercase names to comma-joined values (keys sorted).
pub fn encode_response_headers(headers: &HeaderMap) -> String {
    let mut flat: BTreeMap<String, String> = BTreeMap::new();
    for name in headers.keys() {
        let joined = headers
            .get_all(name)
            .iter()
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        flat.insert(name.as_str().to_ascii_lowercase(), joined);
    }
    serde_json::to_string(&flat).unwrap_or_else(|_| "{}".into())
}

fn validate_file_path(path: &Path, label: &str) -> Result<(), PoolError> {
    let s = path.to_string_lossy();
    if s.trim().is_empty() || s.contains(['\r', '\n', '\0']) {
        return Err(PoolError::Invalid(format!("invalid {label}")));
    }
    Ok(())
}

/// 0 means the default; otherwise 1..=120000 ms.
pub fn normalize_timeout_ms(timeout_ms: u64) -> Result<Duration, PoolError> {
    match timeout_ms {
        0 => Ok(Duration::from_millis(DEFAULT_HTTP_TIMEOUT_MS)),
        1..=MAX_HTTP_TIMEOUT_MS => Ok(Duration::from_millis(timeout_ms)),
        _ => Err(PoolError::Invalid(format!(
            "timeoutMs must be 1..{MAX_HTTP_TIMEOUT_MS}"
        ))),
    }
}

fn is_strong_etag(header: &str) -> bool {
    let t = header.trim();
    t.len() >= 2 && t.starts_with('"') && t.ends_with('"') && !t.contains(['\r', '\n', '\0'])
}

/// The ETag sidecar of a sink: `<sink>.etag` (the layout the app's media and voice caches already hold).
pub fn etag_sidecar_path(sink: &Path) -> PathBuf {
    let mut s = sink.as_os_str().to_owned();
    s.push(".etag");
    PathBuf::from(s)
}

fn parse_content_range_start(header: &str) -> Option<u64> {
    let t = header.trim();
    if !t.get(..6).is_some_and(|p| p.eq_ignore_ascii_case("bytes ")) {
        return None;
    }
    let rest = t[6..].trim();
    let slash = rest.find('/').filter(|&i| i > 0)?;
    let span = rest[..slash].trim();
    let dash = span.find('-').filter(|&i| i > 0)?;
    span[..dash].trim().parse::<u64>().ok()
}

fn temp_name(prefix: &str) -> String {
    let mut b = [0u8; 8];
    let _ = crate::pen::identity::fill_random(&mut b);
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{prefix}{hex}")
}

/// A temp file in `dir` that is removed on drop unless committed.
struct TempFile {
    path: PathBuf,
    file: Option<tokio::fs::File>,
    committed: bool,
}

impl TempFile {
    async fn create(dir: &Path, prefix: &str) -> Result<Self, PoolError> {
        for _ in 0..8 {
            let path = dir.join(temp_name(prefix));
            match tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        committed: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(PoolError::Io(format!("create sink temp file: {e}"))),
            }
        }
        Err(PoolError::Io(
            "create sink temp file: name collision".into(),
        ))
    }

    fn file(&mut self) -> &mut tokio::fs::File {
        self.file.as_mut().expect("temp file open")
    }

    async fn commit(mut self, to: &Path) -> Result<(), PoolError> {
        if let Some(mut f) = self.file.take() {
            f.flush()
                .await
                .map_err(|e| PoolError::Io(format!("close sink temp file: {e}")))?;
        }
        tokio::fs::rename(&self.path, to)
            .await
            .map_err(|e| PoolError::Io(format!("commit sink file: {e}")))?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.committed {
            self.file.take();
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

async fn write_etag_sidecar(sink: &Path, etag: &str) -> Result<(), PoolError> {
    let dir = sink.parent().unwrap_or(Path::new("."));
    let mut tmp = TempFile::create(dir, ".pen-etag-").await?;
    tmp.file()
        .write_all(etag.trim().as_bytes())
        .await
        .map_err(|e| PoolError::Io(e.to_string()))?;
    tmp.commit(&etag_sidecar_path(sink)).await
}

async fn read_etag_sidecar(sink: &Path) -> Option<String> {
    let raw = tokio::fs::read_to_string(etag_sidecar_path(sink))
        .await
        .ok()?;
    let t = raw.trim().to_owned();
    is_strong_etag(&t).then_some(t)
}

/// One GET or HEAD written to a file (Go `FetchToSinkResume`).
#[derive(Debug, Clone)]
pub struct FetchToSink {
    pub method: Method,
    pub path: String,
    pub headers_json: String,
    pub sink_path: PathBuf,
    /// 0: the default (128 MiB); at most 256 MiB.
    pub max_bytes: u64,
    /// Idle-progress timeout: resets whenever bytes arrive (0: 30 s; at most 120 s).
    pub timeout_ms: u64,
    /// Keep a partial body with a strong ETag (and its sidecar) for a later Range resume.
    pub keep_partial: bool,
    /// Append a 206 answer to the existing sink after checking its ETag and Content-Range start.
    pub append_on_206: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchResult {
    pub status: u16,
    pub headers_json: String,
    pub content_type: String,
    pub bytes_written: u64,
}

/// One POST, PUT or PATCH (Go `UploadFile` / `UploadBytes`).
#[derive(Debug, Clone)]
pub struct Upload {
    pub method: Method,
    pub path: String,
    pub headers_json: String,
    pub body: UploadBody,
    /// Whole-exchange timeout (0: 30 s; at most 120 s).
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub enum UploadBody {
    Bytes(Bytes),
    File(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadResult {
    pub status: u16,
    pub headers_json: String,
    pub content_type: String,
    pub body: String,
}

fn content_type(h: &HeaderMap) -> String {
    h.get(header::CONTENT_TYPE)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default()
}

impl HttpPool {
    /// A streaming GET or HEAD written atomically to `f.sink_path` (Go `FetchToSinkResume`): 2xx bodies through a
    /// `.pen-fetch-*` temp file and a rename; a non-2xx GET's first 64 KiB the same way, so the caller can read a
    /// structured error; HEAD writes nothing. The idle timeout resets on every chunk; the whole transfer is capped at
    /// 30 minutes; neither is retried.
    pub async fn fetch_to_sink(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        f: &FetchToSink,
        cancel: &Cancel,
    ) -> Result<FetchResult, PoolError> {
        if f.method != Method::GET && f.method != Method::HEAD {
            return Err(PoolError::Invalid(
                "fetchToSink method must be GET or HEAD".into(),
            ));
        }
        validate_http_path(&f.path)?;
        let headers = parse_headers_json(&f.headers_json)?;
        validate_file_path(&f.sink_path, "sinkPath")?;
        if f.max_bytes > HARD_MAX_RESPONSE_BYTES {
            return Err(PoolError::Invalid(format!(
                "maxBytes must be 0..{HARD_MAX_RESPONSE_BYTES}"
            )));
        }
        let limit = if f.max_bytes == 0 {
            DEFAULT_MAX_RESPONSE_BYTES
        } else {
            f.max_bytes
        };
        let idle = normalize_timeout_ms(f.timeout_ms)?;
        let op = cancel.child();
        let req = PoolRequest {
            method: f.method.clone(),
            path: f.path.clone(),
            headers,
            body: RequestBody::Empty,
        };
        let work = async {
            let resp =
                match tokio::time::timeout(idle, self.request(target, owner, &req, &op)).await {
                    Ok(r) => r?,
                    Err(_) => {
                        op.cancel();
                        return Err(PoolError::Timeout);
                    }
                };
            fetch_body_to_sink(resp, f, limit, idle, &op).await
        };
        tokio::select! {
            r = work => r,
            _ = tokio::time::sleep(MAX_HTTP_TRANSFER) => {
                op.cancel();
                Err(PoolError::Timeout)
            }
        }
    }

    /// A POST, PUT or PATCH with a bounded body; the response body (at most 8 MiB) comes back as text. An upload whose
    /// write was attempted is never repeated.
    pub async fn upload(
        &self,
        target: &PoolTarget,
        owner: Option<OwnerTag>,
        u: &Upload,
        cancel: &Cancel,
    ) -> Result<UploadResult, PoolError> {
        if u.method != Method::POST && u.method != Method::PUT && u.method != Method::PATCH {
            return Err(PoolError::Invalid(
                "upload method must be POST, PUT, or PATCH".into(),
            ));
        }
        validate_http_path(&u.path)?;
        let headers = parse_headers_json(&u.headers_json)?;
        let timeout = normalize_timeout_ms(u.timeout_ms)?;
        let body = match &u.body {
            UploadBody::Bytes(b) => {
                if b.len() as u64 > MAX_UPLOAD_REQUEST_BYTES {
                    return Err(PoolError::TooLarge(format!(
                        "upload payload exceeds {MAX_UPLOAD_REQUEST_BYTES} bytes"
                    )));
                }
                if b.is_empty() {
                    RequestBody::Empty
                } else {
                    RequestBody::Bytes(b.clone())
                }
            }
            UploadBody::File(path) => {
                validate_file_path(path, "sourcePath")?;
                let meta = tokio::fs::metadata(path)
                    .await
                    .map_err(|e| PoolError::Io(format!("stat upload source: {e}")))?;
                if !meta.is_file() {
                    return Err(PoolError::Invalid(
                        "upload source must be a regular file".into(),
                    ));
                }
                if meta.len() > MAX_UPLOAD_REQUEST_BYTES {
                    return Err(PoolError::TooLarge(format!(
                        "upload source exceeds {MAX_UPLOAD_REQUEST_BYTES} bytes"
                    )));
                }
                RequestBody::File {
                    path: path.clone(),
                    len: meta.len(),
                }
            }
        };
        let req = PoolRequest {
            method: u.method.clone(),
            path: u.path.clone(),
            headers,
            body,
        };
        let op = cancel.child();
        let work = async {
            let mut resp = self.request(target, owner, &req, &op).await?;
            let mut data = Vec::new();
            while let Some(chunk) = resp.body.chunk().await {
                let chunk =
                    chunk.map_err(|e| PoolError::Http(format!("upload response body: {e}")))?;
                data.extend_from_slice(&chunk);
                if data.len() as u64 > MAX_UPLOAD_RESPONSE_BYTES {
                    return Err(PoolError::TooLarge(format!(
                        "upload response exceeds {MAX_UPLOAD_RESPONSE_BYTES} bytes"
                    )));
                }
            }
            Ok(UploadResult {
                status: resp.status.as_u16(),
                headers_json: encode_response_headers(&resp.headers),
                content_type: content_type(&resp.headers),
                body: String::from_utf8_lossy(&data).into_owned(),
            })
        };
        match tokio::time::timeout(timeout, work).await {
            Ok(r) => r,
            Err(_) => {
                op.cancel();
                Err(PoolError::Timeout)
            }
        }
    }
}

async fn next_chunk(
    body: &mut PooledBody,
    idle: Duration,
    op: &Cancel,
) -> Result<Option<Bytes>, PoolError> {
    match tokio::time::timeout(idle, body.chunk()).await {
        Err(_) => {
            op.cancel();
            Err(PoolError::Timeout)
        }
        Ok(None) => Ok(None),
        Ok(Some(Ok(b))) => Ok(Some(b)),
        Ok(Some(Err(e))) => {
            if op.is_canceled() {
                Err(PoolError::Canceled)
            } else {
                Err(PoolError::Http(format!("http fetch body: {e}")))
            }
        }
    }
}

async fn fetch_body_to_sink(
    mut resp: PooledResponse,
    f: &FetchToSink,
    limit: u64,
    idle: Duration,
    op: &Cancel,
) -> Result<FetchResult, PoolError> {
    let headers_json = encode_response_headers(&resp.headers);
    let ctype = content_type(&resp.headers);
    let status = resp.status.as_u16();
    let result = |written: u64| FetchResult {
        status,
        headers_json: headers_json.clone(),
        content_type: ctype.clone(),
        bytes_written: written,
    };
    let sink = f.sink_path.as_path();
    let dir = sink.parent().unwrap_or(Path::new("."));

    if f.method == Method::HEAD {
        return Ok(result(0));
    }

    if !(200..300).contains(&status) {
        // Bounded error bodies (up to 64 KiB) go to the sink so callers can surface structured errors.
        let err_limit = MAX_ERROR_RESPONSE_BYTES.min(limit) as usize;
        let mut buf = Vec::new();
        while buf.len() < err_limit {
            match next_chunk(&mut resp.body, idle, op).await? {
                None => break,
                Some(c) => buf.extend_from_slice(&c),
            }
        }
        buf.truncate(err_limit);
        if buf.is_empty() || f.append_on_206 {
            return Ok(result(0));
        }
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| PoolError::Io(format!("create sink directory: {e}")))?;
        let mut tmp = TempFile::create(dir, ".pen-fetch-").await?;
        tmp.file()
            .write_all(&buf)
            .await
            .map_err(|e| PoolError::Io(format!("write error sink temp file: {e}")))?;
        tmp.commit(sink).await?;
        return Ok(result(buf.len() as u64));
    }

    tokio::fs::create_dir_all(dir)
        .await
        .map_err(|e| PoolError::Io(format!("create sink directory: {e}")))?;
    let etag = resp
        .headers
        .get(header::ETAG)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).trim().to_owned())
        .unwrap_or_default();

    if f.append_on_206 && status == 206 {
        let existing = match tokio::fs::metadata(sink).await {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(PoolError::Io(format!("stat resume sink: {e}"))),
        };
        let saved = read_etag_sidecar(sink).await;
        if saved.as_deref() != Some(etag.as_str()) || !is_strong_etag(&etag) {
            let _ = tokio::fs::remove_file(sink).await;
            let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
            return Err(PoolError::Resume("resume validator mismatch".into()));
        }
        let range = resp
            .headers
            .get(header::CONTENT_RANGE)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
            .unwrap_or_default();
        if parse_content_range_start(&range) != Some(existing) {
            return Err(PoolError::Resume(format!(
                "content-range offset mismatch (sink size {existing})"
            )));
        }
        let remaining = limit.checked_sub(existing).ok_or_else(|| {
            PoolError::TooLarge(format!("response exceeds maxBytes limit ({limit})"))
        })?;
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(sink)
            .await
            .map_err(|e| PoolError::Io(format!("open resume sink file: {e}")))?;
        let mut written = 0u64;
        loop {
            let chunk = next_chunk(&mut resp.body, idle, op).await?;
            let Some(c) = chunk else { break };
            written += c.len() as u64;
            if written > remaining {
                drop(file);
                if let Ok(fh) = std::fs::OpenOptions::new().write(true).open(sink) {
                    let _ = fh.set_len(existing);
                }
                return Err(PoolError::TooLarge(format!(
                    "response exceeds maxBytes limit ({limit})"
                )));
            }
            file.write_all(&c)
                .await
                .map_err(|e| PoolError::Io(format!("write resume sink file: {e}")))?;
        }
        file.flush()
            .await
            .map_err(|e| PoolError::Io(format!("close resume sink file: {e}")))?;
        return Ok(result(written));
    }

    let mut tmp = TempFile::create(dir, ".pen-fetch-").await?;
    let mut written = 0u64;
    loop {
        let chunk = match next_chunk(&mut resp.body, idle, op).await {
            Ok(c) => c,
            Err(err) => {
                // A partial body with a strong validator is kept for a Range resume; any other partial is dropped.
                if f.keep_partial && written > 0 && written <= limit && is_strong_etag(&etag) {
                    if tmp.commit(sink).await.is_ok()
                        && write_etag_sidecar(sink, &etag).await.is_err()
                    {
                        let _ = tokio::fs::remove_file(sink).await;
                        let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
                    }
                } else if f.keep_partial {
                    let _ = tokio::fs::remove_file(sink).await;
                    let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
                }
                return Err(err);
            }
        };
        let Some(c) = chunk else { break };
        written += c.len() as u64;
        if written > limit {
            return Err(PoolError::TooLarge(format!(
                "response exceeds maxBytes limit ({limit})"
            )));
        }
        tmp.file()
            .write_all(&c)
            .await
            .map_err(|e| PoolError::Io(format!("write sink temp file: {e}")))?;
    }
    tmp.commit(sink).await?;
    let _ = tokio::fs::remove_file(etag_sidecar_path(sink)).await;
    Ok(result(written))
}
