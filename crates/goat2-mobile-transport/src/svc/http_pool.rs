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
use crate::pen::wire::close_code;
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

mod conn;
mod http_tunnel;

use conn::{Guard, Session, build_request, keep_after};
pub use conn::{PooledBody, PooledResponse};
pub use http_tunnel::{
    FetchResult, FetchToSink, Upload, UploadBody, UploadResult, encode_response_headers,
    etag_sidecar_path, normalize_timeout_ms, parse_headers_json, validate_http_path,
};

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
/// Bounds of a request's headers JSON (the app sends a handful; HeaderMap itself panics past 32768 entries).
pub const MAX_HEADERS_JSON_BYTES: usize = 64 * 1024;
pub const MAX_REQUEST_HEADERS: usize = 100;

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

struct Waiter {
    id: u64,
    tx: oneshot::Sender<Result<(Lease, bool), PoolError>>,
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

pub(crate) struct PoolInner {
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
            // From here the session is a lease: whatever ends this request (an error, a cancel, this future dropped)
            // gives its slot back.
            let (mut lease, reused) = inner
                .acquire(&key, target, &fence, attempt > 0, &stop)
                .await
                .map_err(|e| if retired() { PoolError::Retired } else { e })?;
            // Checked again once the session is in hand: a retirement committed while this request waited never gets
            // a request written.
            if retired() || stop.is_canceled() {
                // The session is unused: it goes back for the next request (a retired key's is closed by release).
                lease.release(true);
                return Err(stop_err(retired()));
            }
            let s = lease.session_mut()?;
            let mark = s.stats.read.load(Ordering::Acquire);
            let ready = tokio::select! {
                biased;
                _ = stop.canceled() => None,
                r = s.sender.ready() => Some(r),
            };
            match ready {
                None => return Err(stop_err(retired())),
                Some(Err(_)) => {
                    // The connection ended before a byte of this request: any request moves on.
                    drop(lease);
                    if attempt == 0 && !stop.is_canceled() {
                        continue;
                    }
                    return Err(PoolError::Http("the pooled session closed".into()));
                }
                Some(Ok(())) => {}
            }
            if retired() {
                return Err(PoolError::Retired);
            }
            // The connection writes the request on its own task: the fence goes with it and is checked again right
            // before the first byte reaches the stream.
            let s = lease.session_mut()?;
            s.arm_write_fence(fence.clone());
            let sent = s.sender.try_send_request(http_req);
            let res = tokio::select! {
                biased;
                _ = stop.canceled() => return Err(stop_err(retired())),
                r = sent => r,
            };
            match res {
                Ok(resp) => {
                    let keep = keep_after(&req.method, &resp);
                    let guard = Guard {
                        pool: Some(Arc::clone(inner)),
                        key,
                        session: lease.take(),
                        keep,
                        stop: stop.clone(),
                        owner,
                        close_bound: inner.cfg.close_bound,
                    };
                    return Ok(PooledResponse::new(resp, guard));
                }
                Err(err) => {
                    let unsent = err.message().is_some();
                    let got_bytes = lease.session_mut()?.stats.read.load(Ordering::Acquire) > mark;
                    drop(lease);
                    if retired() {
                        return Err(PoolError::Retired);
                    }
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
        s.arm_write_fence(fence.clone());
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
    ) -> Result<(Lease, bool), PoolError> {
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
                return Ok((Lease::new(self, key, s), true));
            }
            // take_idle_locked never collects the key it was given.
            let Some(np) = st.nodes.get_mut(key) else {
                return Err(PoolError::Http("the pool lost its key".into()));
            };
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
                    if let Ok(Ok((lease, _))) = rx.await {
                        lease.release(true);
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
            // During the handshake Pen reports a cancelled setup as a timeout (4408); only an eviction makes either
            // replaceable (Go evictedSetupError). A refusal, crypto failure, offline answer or capacity error is not.
            Err(
                PoolError::Canceled
                | PoolError::Dial {
                    code: Some(close_code::TIMEOUT),
                    ..
                },
            ) if epoch != cur_epoch => {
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
                if let Some(s) = hand_locked(self, np, key, s, false) {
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
        if let Some(s) = hand_locked(self, np, key, s, true) {
            self.put_idle_locked(&mut st, key, s);
        }
    }

    /// Closes `s` in the background. It stays counted in `live` until its close returns, so a key never has more than
    /// `max_live` sessions open, closing ones included.
    fn drop_locked(self: &Arc<Self>, key: &str, s: Session) {
        let me = Arc::clone(self);
        let key = key.to_owned();
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => {
                rt.spawn(async move {
                    s.close(me.cfg.close_bound).await;
                    me.closed(&key);
                });
            }
            // Outside a runtime (a lease dropped at shutdown): the session is dropped and its slot given back from a
            // thread, since this one may hold the pool lock.
            Err(_) => {
                drop(s);
                std::thread::spawn(move || {
                    let mut st = lock(&me.state);
                    if let Some(np) = st.nodes.get_mut(&key) {
                        np.live = np.live.saturating_sub(1);
                    }
                    me.gc_locked(&mut st, &key);
                });
            }
        }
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
        // Waiters whose request was dropped are gone.
        if let Some(np) = st.nodes.get_mut(key) {
            np.waiters.retain(|w| !w.tx.is_closed());
        }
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
        // Every close runs in a task of its own and gives its slot back when it returns, even when this wait is given up.
        let n = closing.len();
        let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        for (key, s) in closing {
            let me = Arc::clone(self);
            let done = done_tx.clone();
            tokio::spawn(async move {
                s.close(me.cfg.close_bound).await;
                me.closed(&key);
                let _ = done.send(());
            });
        }
        drop(done_tx);
        // A close still running after the wait goes on behind the dial.
        let _ = tokio::time::timeout(self.cfg.close_idle_wait, async {
            for _ in 0..n {
                if done_rx.recv().await.is_none() {
                    break;
                }
            }
        })
        .await;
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

/// Gives `s` to the oldest waiter still waiting, as a lease; returns it when there is none. A waiter whose request was
/// dropped (its receiver closed) is skipped, so the session is never stranded in a dead hand-over.
fn hand_locked(
    pool: &Arc<PoolInner>,
    np: &mut NodePool,
    key: &str,
    s: Session,
    reused: bool,
) -> Option<Session> {
    let mut lease = Lease::new(pool, key, s);
    while let Some(w) = np.waiters.pop_front() {
        match w.tx.send(Ok((lease, reused))) {
            Ok(()) => return None,
            Err(Ok((back, _))) => lease = back,
            Err(Err(_)) => return None,
        }
    }
    lease.take()
}

/// A session out of the pool for one request. Dropping it gives the slot back (the session is closed); [Lease::release]
/// gives it back reusable.
pub(crate) struct Lease {
    pool: Arc<PoolInner>,
    key: String,
    session: Option<Session>,
}

impl Lease {
    fn new(pool: &Arc<PoolInner>, key: &str, s: Session) -> Self {
        Self {
            pool: Arc::clone(pool),
            key: key.to_owned(),
            session: Some(s),
        }
    }

    fn session_mut(&mut self) -> Result<&mut Session, PoolError> {
        self.session
            .as_mut()
            .ok_or_else(|| PoolError::Http("the session lease was already spent".into()))
    }

    fn take(&mut self) -> Option<Session> {
        self.session.take()
    }

    fn release(mut self, reusable: bool) {
        if let Some(s) = self.session.take() {
            self.pool.release(&self.key, s, reusable);
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            self.pool.release(&self.key, s, false);
        }
    }
}

fn fail_waiters(np: &mut NodePool, err: PoolError) {
    for w in np.waiters.drain(..) {
        let _ = w.tx.send(Err(err.clone()));
    }
}
