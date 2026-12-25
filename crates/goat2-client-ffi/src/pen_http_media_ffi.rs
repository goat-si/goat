//! L2-B-wire + M1-F OPT-15: the phone's HTTP side of Pen in Rust for `GoatPenRs.HttpMedia`:
//! fetch to a file, upload, loopback media proxy, owner generations, pool eviction, and OPT-15
//! zero-copy streaming media spill (`MediaSpillSink` / `MediaSpillSource` / `MediaProgressCallback`).
//!
//! One [PenHttpMedia] per process (the native module holds it), like Go's process-wide `tunnelPool`.
//!
//! Invariants (as `pen_transport_ffi`):
//! - Every export is synchronous and returns at once; network work runs on a lazy 2-worker tokio runtime
//!   (`goat-pen-http`). Requests take one JSON text (the options the app already builds for Go) and a completion.
//! - A completion is called exactly once, from a runtime thread (or the calling thread for a refused request), with no
//!   Rust lock held. A foreign error or panic inside it is caught. A request that can no longer finish (shutdown, a
//!   dropped runtime) delivers `canceled`.
//! - Every export and every task runs under `catch_unwind`; a caught panic is the `internal` failure, which JS treats as
//!   fatal for the service group.
//! - Secrets: the request text and the phone key are zeroized after parsing; request types have no `Debug`; parse
//!   errors carry only their category, line and column; failure messages never carry a key, header value, body or
//!   route token.

mod dialer;
mod records;
mod requests;
mod spill_dirfd;
#[cfg(unix)]
mod spill_dirfd_sys;
#[cfg(not(unix))]
mod spill_dirfd_unsupported;
mod spill_path;
mod spill_progress;
mod spill_sink;
mod spill_source;
mod spill_types;
mod upload_body;

#[cfg(test)]
mod http_tests;
#[cfg(test)]
mod spill_security_tests;
#[cfg(test)]
mod spill_tests;
#[cfg(test)]
mod spill_tx_tests;

pub use records::{
    PenHttpCompletion, PenHttpFailure, PenHttpFailureKind, PenHttpMediaConfig,
    default_pen_http_media_config, pen_http_compiled_relays,
};
pub use requests::MAX_HTTP_MEDIA_REQUEST_JSON_BYTES;
pub use spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, MAX_PROGRESS_MIN_INTERVAL_MS,
    MediaProgressCallback, MediaProgressUpdate,
};
pub use spill_sink::MediaSpillSink;
pub use spill_source::{
    DEFAULT_MEDIA_SPILL_READ_CHUNK_BYTES, MediaSpillReadChunk, MediaSpillSource,
    MediaSpillSourceConfig, default_media_spill_source_config,
};
pub use spill_types::{
    DEFAULT_MEDIA_SPILL_MAX_BYTES, HARD_MEDIA_SPILL_MAX_BYTES, MAX_MEDIA_SPILL_THRESHOLD_BYTES,
    MEDIA_SPILL_MAX_CHUNK_BYTES, MEDIA_SPILL_THRESHOLD_BYTES, MediaSpillError, MediaSpillReceipt,
    MediaSpillSinkConfig, MediaSpillState, default_media_spill_sink_config,
};
pub use upload_body::{MAX_INLINE_UPLOAD_BODY_BYTES, PenHttpUploadProgress};

use crate::{PenChannel, PenDirectHintCache};
use dialer::{DialConfig, DialShared, PenPoolDialer, context_key};
use futures_util::FutureExt as _;
use goat2_mobile_transport::pen::identity::{PenIdentity, decode_key_32, valid_node_id};
use goat2_mobile_transport::pen::wire::ChannelTag;
use goat2_mobile_transport::svc::Cancel;
use goat2_mobile_transport::svc::http_pool::{FetchToSink, HttpPool, PoolConfig, Upload};
use goat2_mobile_transport::svc::media_proxy::{
    MediaProxy, MediaProxyConfig, PoolUpstream, RouteContext,
};
use goat2_mobile_transport::svc::owner_gen::{OwnerRegistry, OwnerTag};
use records::{Once, ended, from_owner, from_proxy, internal, invalid, lock, stopped};
use requests::{
    CloseIdleFields, FetchFields, PinnedUpstream, Prepared, RouteFields, UploadFields, fetch_json,
    file_path, headers_json, method, parse, prepare, upload_json,
};
use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use upload_body::{resolve_upload_body, wrap_progress};
use zeroize::Zeroize;

/// Request ids cancelled before their request reached Rust (a cancel that overtook the queued start), kept so that
/// start fails `canceled`. Ids are unique per JS runtime; the oldest are forgotten first.
const MAX_EARLY_CANCELS: usize = 256;
/// Hard ceiling on simultaneously tracked in-flight HTTP/media requests so runaway callers cannot OOM.
const MAX_RUNNING_OPS: usize = 256;
const RUNTIME_SHUTDOWN_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(500);

struct SharedDirectHintCaches {
    release: Option<Arc<PenDirectHintCache>>,
    dev: Option<Arc<PenDirectHintCache>>,
}

static SHARED_DIRECT_HINT_CACHES: Mutex<SharedDirectHintCaches> =
    Mutex::new(SharedDirectHintCaches {
        release: None,
        dev: None,
    });

/// Register the process-wide `PenDirectHintCache` for `channel` so `PenHttpMedia::new` inherits it
/// automatically instead of falling back to `None`.
pub(crate) fn set_shared_direct_hint_cache(channel: PenChannel, cache: Arc<PenDirectHintCache>) {
    let mut caches = lock(&SHARED_DIRECT_HINT_CACHES);
    match channel {
        PenChannel::Release => caches.release = Some(cache),
        PenChannel::Dev => caches.dev = Some(cache),
    }
}

fn shared_direct_hint_cache(channel: PenChannel) -> Option<Arc<PenDirectHintCache>> {
    let caches = lock(&SHARED_DIRECT_HINT_CACHES);
    match channel {
        PenChannel::Release => caches.release.clone(),
        PenChannel::Dev => caches.dev.clone(),
    }
}

fn shutdown_runtime_safely(rt: Runtime) {
    if Handle::try_current().is_ok() {
        // Never drop or shut down a Tokio Runtime on a Tokio worker thread (Tokio panics).
        // Offload teardown onto a dedicated OS thread with a bounded timeout.
        let slot = Arc::new(Mutex::new(Some(rt)));
        let worker_slot = Arc::clone(&slot);
        if std::thread::Builder::new()
            .name("goat-pen-http-drop".into())
            .spawn(move || {
                if let Some(rt) = lock(&worker_slot).take() {
                    rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
                }
            })
            .is_err()
        {
            // Safe non-blocking fallback when OS thread creation fails inside Tokio: never panics or leaks.
            if let Some(rt) = lock(&slot).take() {
                rt.shutdown_background();
            }
        }
    } else {
        rt.shutdown_timeout(RUNTIME_SHUTDOWN_TIMEOUT);
    }
}

#[derive(Default)]
struct OpTable {
    running: HashMap<String, Cancel>,
    early: std::collections::VecDeque<String>,
}

type Ops = Arc<Mutex<OpTable>>;

/// A running request's entry in the cancel table, removed when it ends.
struct OpGuard {
    ops: Ops,
    id: String,
    cancel: Cancel,
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        lock(&self.ops).running.remove(&self.id);
    }
}

struct Inner {
    shut: Arc<AtomicBool>,
    runtime: Mutex<Option<Runtime>>,
    owners: Arc<OwnerRegistry>,
    hint_cache: Option<Arc<PenDirectHintCache>>,
    dialer: Arc<DialShared>,
    pool: HttpPool,
    proxy: Arc<tokio::sync::OnceCell<MediaProxy>>,
    ops: Ops,
    panics: Arc<AtomicU64>,
    callback_faults: Arc<AtomicU64>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(rt) = lock(&self.runtime).take() {
            shutdown_runtime_safely(rt);
        }
    }
}

impl Inner {
    fn handle(&self) -> Result<Handle, PenHttpFailure> {
        if self.shut.load(Ordering::Acquire) {
            return Err(stopped());
        }
        let mut rt = lock(&self.runtime);
        // Re-check under the runtime lock so shutdown() cannot race past runtime creation and leak threads.
        if self.shut.load(Ordering::Acquire) {
            return Err(stopped());
        }
        if let Some(rt) = rt.as_ref() {
            return Ok(rt.handle().clone());
        }
        let built = RuntimeBuilder::new_multi_thread()
            .worker_threads(2)
            .thread_name("goat-pen-http")
            .enable_all()
            .build()
            .map_err(|_| internal("the HTTP runtime could not start"))?;
        let handle = built.handle().clone();
        *rt = Some(built);
        Ok(handle)
    }

    /// Runs a request's synchronous part; its failure or panic goes to the completion.
    fn run(
        &self,
        completion: Arc<dyn PenHttpCompletion>,
        start: impl FnOnce(Arc<Once>) -> Result<(), PenHttpFailure>,
    ) {
        let once = Once::new(completion, Arc::clone(&self.callback_faults));
        let mine = Arc::clone(&once);
        match std::panic::catch_unwind(AssertUnwindSafe(|| start(once))) {
            Ok(Ok(())) => {}
            Ok(Err(f)) => mine.deliver(Err(f)),
            Err(_) => {
                self.panics.fetch_add(1, Ordering::Relaxed);
                mine.deliver(Err(internal("panic caught at the FFI boundary")));
            }
        }
    }

    fn spawn(
        &self,
        once: Arc<Once>,
        work: impl Future<Output = Result<String, PenHttpFailure>> + Send + 'static,
    ) -> Result<(), PenHttpFailure> {
        let handle = self.handle()?;
        let panics = Arc::clone(&self.panics);
        handle.spawn(async move {
            let out = AssertUnwindSafe(work).catch_unwind().await;
            once.deliver(match out {
                Ok(r) => r,
                Err(_) => {
                    panics.fetch_add(1, Ordering::Relaxed);
                    Err(internal("panic caught in an HTTP task"))
                }
            });
        });
        Ok(())
    }

    fn begin_op(&self, id: &str) -> Result<OpGuard, PenHttpFailure> {
        let mut ops = lock(&self.ops);
        if self.shut.load(Ordering::Acquire) {
            return Err(stopped());
        }
        if let Some(i) = ops.early.iter().position(|e| e == id) {
            ops.early.remove(i);
            return Err(PenHttpFailure::new(
                PenHttpFailureKind::Canceled,
                None,
                "svc: canceled",
            ));
        }
        if ops.running.contains_key(id) {
            return Err(invalid("duplicate requestId"));
        }
        if ops.running.len() >= MAX_RUNNING_OPS {
            return Err(PenHttpFailure::new(
                PenHttpFailureKind::OwnerBusy,
                None,
                "too many in-flight HTTP operations",
            ));
        }
        let cancel = Cancel::new();
        ops.running.insert(id.to_owned(), cancel.clone());
        Ok(OpGuard {
            ops: Arc::clone(&self.ops),
            id: id.to_owned(),
            cancel,
        })
    }

    fn tag(&self, p: &Prepared) -> Result<Option<OwnerTag>, PenHttpFailure> {
        p.owner
            .as_ref()
            .map(|(name, generation)| self.owners.tag(name, *generation).map_err(from_owner))
            .transpose()
    }
}

/// The phone's HTTP tunnel, pool, owner generations and media proxy (`GoatPenRs.HttpMedia`).
#[derive(uniffi::Object)]
pub struct PenHttpMedia {
    inner: Arc<Inner>,
}

impl PenHttpMedia {
    fn build(config: PenHttpMediaConfig, hints: Option<Arc<PenDirectHintCache>>) -> Arc<Self> {
        let dialer = DialShared::new(
            DialConfig {
                channel: ChannelTag::from(config.channel),
                pq_mode: config.pq_mode.into(),
                allow_loopback_direct: config.allow_loopback_direct,
                enforce_relay_allowlist: config.enforce_relay_allowlist,
            },
            hints.clone(),
        );
        let owners = OwnerRegistry::new();
        let pool = HttpPool::new(
            Arc::new(PenPoolDialer(Arc::clone(&dialer))),
            PoolConfig::default(),
            Some(&owners),
        );
        Arc::new(Self {
            inner: Arc::new(Inner {
                shut: Arc::new(AtomicBool::new(false)),
                runtime: Mutex::new(None),
                owners,
                hint_cache: hints,
                dialer,
                pool,
                proxy: Arc::new(tokio::sync::OnceCell::new()),
                ops: Arc::new(Mutex::new(OpTable::default())),
                panics: Arc::new(AtomicU64::new(0)),
                callback_faults: Arc::new(AtomicU64::new(0)),
            }),
        })
    }

    /// Whether this HTTP service is wired to a persistent `PenDirectHintCache` (tests and diagnostics).
    #[doc(hidden)]
    pub fn has_direct_hint_cache(&self) -> bool {
        self.inner.hint_cache.is_some()
    }

    /// The `PenDirectHintCache` wired into this HTTP service, if any (tests and diagnostics).
    #[doc(hidden)]
    pub fn direct_hint_cache(&self) -> Option<Arc<PenDirectHintCache>> {
        self.inner.hint_cache.clone()
    }

    /// Dials in progress (tests).
    #[doc(hidden)]
    pub fn live_dials(&self) -> usize {
        self.inner.dialer.live_dials()
    }

    /// Dial contexts of `owner` still in the dial table (tests).
    #[doc(hidden)]
    pub fn dial_contexts_of(&self, owner: &str) -> usize {
        self.inner.dialer.contexts_of(owner)
    }

    /// Counters of this service's relay tunnels (tests and diagnostics).
    #[doc(hidden)]
    pub fn tunnel_stats(&self) -> goat2_mobile_transport::svc::tunnel_v2::TunnelStats {
        self.inner.dialer.tunnels.stats()
    }

    /// Whether this service's probe found that `relay_url` offers tunnels (tests).
    #[doc(hidden)]
    pub fn relay_tunnel_supported(&self, relay_url: &str) -> bool {
        self.inner.dialer.tunnels.supported(relay_url)
    }

    fn upload_inner(
        &self,
        request_json: String,
        raw_body: Option<Vec<u8>>,
        progress: Option<Arc<dyn PenHttpUploadProgress>>,
        completion: Arc<dyn PenHttpCompletion>,
    ) {
        let inner = &self.inner;
        inner.run(completion, |once| {
            let req: UploadFields = parse(request_json)?;
            let p = prepare(&req.node)?;
            let body = resolve_upload_body(
                req.source_path.as_deref(),
                req.body_base64.as_deref(),
                req.body_text.as_deref(),
                raw_body,
            )?;
            let u = Upload {
                method: method(req.method.as_deref().unwrap_or("POST"))?,
                path: req.path.clone(),
                headers_json: headers_json(&req.headers),
                body,
                timeout_ms: req.node.timeout_ms,
            };
            let tag = inner.tag(&p)?;
            let op = inner.begin_op(&p.request_id)?;
            inner.dialer.remember(
                context_key(&p.target, p.owner.as_ref().map(|(n, g)| (n.as_str(), *g))),
                &p.ctx,
            );
            let pool = inner.pool.clone();
            let on_progress = wrap_progress(progress, Arc::clone(&inner.callback_faults));
            inner.spawn(once, async move {
                let fence = tag.as_ref().map(|t| t.fence().clone());
                let out = pool
                    .upload_with_progress(&p.target, tag, &u, on_progress, &op.cancel)
                    .await;
                let out = out
                    .map(upload_json)
                    .map_err(|e| ended(e, fence.as_ref(), &op.cancel));
                drop((p, op));
                out
            })
        });
    }

    /// Idle pooled sessions right now (tests and diagnostics).
    #[doc(hidden)]
    pub fn idle_sessions(&self) -> usize {
        self.inner.pool.idle_sessions()
    }
}

#[uniffi::export]
impl PenHttpMedia {
    #[uniffi::constructor]
    pub fn new(config: PenHttpMediaConfig) -> Arc<Self> {
        let hints = shared_direct_hint_cache(config.channel);
        Self::build(config, hints)
    }

    /// Reads the process's direct hint store (when Rust owns it) for every dial, read only.
    #[uniffi::constructor]
    pub fn new_with_direct_hint_cache(
        config: PenHttpMediaConfig,
        cache: Arc<PenDirectHintCache>,
    ) -> Arc<Self> {
        Self::build(config, Some(cache))
    }

    /// A GET or HEAD written to `sinkPath` (Go `FetchToSinkResume`).
    pub fn fetch_to_sink(&self, request_json: String, completion: Arc<dyn PenHttpCompletion>) {
        let inner = &self.inner;
        inner.run(completion, |once| {
            let req: FetchFields = parse(request_json)?;
            let p = prepare(&req.node)?;
            let f = FetchToSink {
                method: method(req.method.as_deref().unwrap_or("GET"))?,
                path: req.path.clone(),
                headers_json: headers_json(&req.headers),
                sink_path: file_path(&req.sink_path, "sinkPath")?,
                max_bytes: req.max_bytes.unwrap_or(0),
                timeout_ms: req.node.timeout_ms,
                keep_partial: req.keep_partial.unwrap_or(false),
                append_on_206: req.append_on206.unwrap_or(false),
            };
            let tag = inner.tag(&p)?;
            let op = inner.begin_op(&p.request_id)?;
            inner.dialer.remember(
                context_key(&p.target, p.owner.as_ref().map(|(n, g)| (n.as_str(), *g))),
                &p.ctx,
            );
            let pool = inner.pool.clone();
            inner.spawn(once, async move {
                let fence = tag.as_ref().map(|t| t.fence().clone());
                let out = pool.fetch_to_sink(&p.target, tag, &f, &op.cancel).await;
                let out = out
                    .map(fetch_json)
                    .map_err(|e| ended(e, fence.as_ref(), &op.cancel));
                drop((p, op));
                out
            })
        });
    }

    /// A POST, PUT or PATCH of `sourcePath`, `bodyBase64` (<= 64 KiB) or `bodyText` (<= 64 KiB).
    pub fn upload(&self, request_json: String, completion: Arc<dyn PenHttpCompletion>) {
        self.upload_inner(request_json, None, None, completion);
    }

    /// Like [Self::upload], streaming throttled `(bytes_sent, total_bytes)` progress to `progress`.
    pub fn upload_with_progress(
        &self,
        request_json: String,
        progress: Option<Arc<dyn PenHttpUploadProgress>>,
        completion: Arc<dyn PenHttpCompletion>,
    ) {
        self.upload_inner(request_json, None, progress, completion);
    }

    /// A POST, PUT or PATCH carrying raw binary `body` bytes directly over FFI without base64 JSON.
    pub fn upload_bytes(
        &self,
        request_json: String,
        body: Vec<u8>,
        progress: Option<Arc<dyn PenHttpUploadProgress>>,
        completion: Arc<dyn PenHttpCompletion>,
    ) {
        self.upload_inner(request_json, Some(body), progress, completion);
    }

    /// Registers (or refreshes) a loopback route for `path` and answers its capability URL (a secret).
    pub fn register_media_proxy_route(
        &self,
        request_json: String,
        completion: Arc<dyn PenHttpCompletion>,
    ) {
        let inner = &self.inner;
        inner.run(completion, |once| {
            let req: RouteFields = parse(request_json)?;
            let p = prepare(&req.node)?;
            let path = req.path.clone();
            let (cell, owners, shut) = (
                Arc::clone(&inner.proxy),
                Arc::clone(&inner.owners),
                Arc::clone(&inner.shut),
            );
            let upstream = PinnedUpstream {
                pool: PoolUpstream(inner.pool.clone()),
                dialer: Arc::clone(&inner.dialer),
            };
            inner.spawn(once, async move {
                let proxy = cell
                    .get_or_try_init(|| async {
                        if shut.load(Ordering::Acquire) {
                            return Err(stopped());
                        }
                        MediaProxy::start(Arc::new(upstream), owners, MediaProxyConfig::default())
                            .await
                            .map_err(|e| {
                                PenHttpFailure::new(
                                    PenHttpFailureKind::Io,
                                    None,
                                    format!("the media proxy could not start: {}", e.kind()),
                                )
                            })
                    })
                    .await?;
                if shut.load(Ordering::Acquire) {
                    proxy.shutdown();
                    return Err(stopped());
                }
                let context: RouteContext = p.ctx.clone();
                let url = proxy
                    .register_route_with_context(
                        p.target.clone(),
                        &path,
                        p.owner.as_ref().map(|(n, g)| (n.as_str(), *g)),
                        Some(context),
                    )
                    .map_err(from_proxy)?;
                Ok(serde_json::json!({ "url": url.as_str() }).to_string())
            })
        });
    }

    /// Removes a route and cancels its streams. Unknown URLs do nothing.
    pub fn unregister_media_proxy_route(&self, route_url: String) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            if let Some(proxy) = self.inner.proxy.get() {
                proxy.unregister_route(&route_url);
            }
        }));
    }

    /// Cancels a fetch or upload by its request id: true when it was running. A cancel that arrives before its request
    /// (the start is queued on the native side) is remembered, so that request fails `canceled` when it starts.
    pub fn cancel(&self, request_id: String) -> bool {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let running = {
                let mut ops = lock(&self.inner.ops);
                let running = ops.running.get(&request_id).cloned();
                if running.is_none() && !ops.early.contains(&request_id) {
                    if ops.early.len() >= MAX_EARLY_CANCELS {
                        ops.early.pop_front();
                    }
                    ops.early.push_back(request_id);
                }
                running
            };
            running.map(|c| c.cancel()).is_some()
        }))
        .unwrap_or(false)
    }

    /// Interrupts pending setup, closes idle sessions and keeps busy ones out of the pool, and retires the process's relay
    /// tunnels (Go `EvictTunnelSessions`). Returns the idle sessions closed.
    pub fn evict(&self) -> u32 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            goat2_mobile_transport::svc::tunnel_v2::retire_process_tunnels();
            u32::try_from(self.inner.pool.evict()).unwrap_or(u32::MAX)
        }))
        .unwrap_or(0)
    }

    /// Cancels every request, stops the proxy and empties the pool; later requests fail `canceled`. Idempotent.
    pub fn shutdown(&self) {
        // Also tears down the Tokio runtime safely (offloading off Tokio worker threads if called reentrantly).
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            if self.inner.shut.swap(true, Ordering::AcqRel) {
                return;
            }
            let running: Vec<Cancel> = {
                let mut ops = lock(&self.inner.ops);
                ops.early.clear();
                ops.running.values().cloned().collect()
            };
            for c in running {
                c.cancel();
            }
            if let Some(proxy) = self.inner.proxy.get() {
                proxy.shutdown();
            }
            self.inner.pool.evict();
            self.inner.dialer.clear();
            let runtime = lock(&self.inner.runtime).take();
            if let Some(rt) = runtime {
                shutdown_runtime_safely(rt);
            }
        }));
    }
}

/// Not called by an app today, so not exported.
impl PenHttpMedia {
    /// Before a dial that needs a phone slot of its own on another transport (a Go socket or pairing): closes the idle
    /// sessions that the request's phone key holds at its node in every Rust pool of the process, and completes with
    /// `{"closed":true}` once they closed or the close-idle wait passed. Request JSON: `{noiseKey, nodeId}`.
    pub fn close_idle_for_node(
        &self,
        request_json: String,
        completion: Arc<dyn PenHttpCompletion>,
    ) {
        let inner = &self.inner;
        inner.run(completion, |once| {
            let req: CloseIdleFields = parse(request_json)?;
            let mut key = decode_key_32(&req.noise_key).map_err(|_| invalid("invalid noiseKey"))?;
            let identity = PenIdentity::from_phone_noise_key(key);
            key.zeroize();
            let phone_key = identity
                .map_err(|_| invalid("invalid noiseKey"))?
                .noise_pub_b64();
            if !valid_node_id(&req.node_id) {
                return Err(invalid("invalid nodeId"));
            }
            let node_id = req.node_id.clone();
            inner.spawn(once, async move {
                goat2_mobile_transport::svc::http_pool::close_idle_everywhere(&phone_key, &node_id)
                    .await;
                Ok(r#"{"closed":true}"#.to_owned())
            })
        });
    }

    /// The owner's current generation (1 or more), 0 for an invalid name or a full owner table. A map read.
    pub fn owner_generation(&self, owner: String) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| self.inner.owners.generation(&owner)))
            .unwrap_or(0)
    }

    /// Retires the owner's generation and returns the new one (0: not committed). Its live dials are cancelled before
    /// the commit and its dial contexts are forgotten.
    pub fn commit_owner_retirement(&self, owner: String) -> u64 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            let owners = &self.inner.owners;
            self.inner
                .dialer
                .retire_owner(&owner, || owners.commit_retirement(&owner))
        }))
        .unwrap_or(0)
    }

    /// Stops the owner's work of generations below `below` (requests, pooled sessions, routes, streams).
    pub fn sweep_owner(&self, owner: String, below: u64) -> u32 {
        std::panic::catch_unwind(AssertUnwindSafe(|| {
            u32::try_from(self.inner.owners.sweep(&owner, below)).unwrap_or(u32::MAX)
        }))
        .unwrap_or(0)
    }

    /// Panics caught at the boundary or in tasks, and completions whose foreign call failed.
    pub fn fault_counts(&self) -> Vec<u64> {
        vec![
            self.inner.panics.load(Ordering::Relaxed),
            self.inner.callback_faults.load(Ordering::Relaxed),
        ]
    }
}
