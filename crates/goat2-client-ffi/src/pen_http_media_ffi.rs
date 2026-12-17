//! L2-B-wire: the phone's HTTP side of Pen in Rust for `GoatPenRs.HttpMedia`: fetch to a file, upload, the loopback
//! media proxy, owner generations and pool eviction, over `goat2_mobile_transport::svc::{http_pool, owner_gen,
//! media_proxy}` and a production dialer ([dialer]).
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

use crate::{PenChannel, PenDirectHintCache, PenPqMode};
use base64::Engine as _;
use dialer::{DialConfig, DialContext, DialShared, PenPoolDialer, context_key};
use futures_util::FutureExt as _;
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_key_32, encode_b64url, valid_node_id, valid_service_name,
};
use goat2_mobile_transport::pen::wire::{ChannelTag, close_code, compiled_relays};
use goat2_mobile_transport::svc::http_pool::{
    FetchResult, FetchToSink, HttpPool, MAX_HTTP_TIMEOUT_MS, PoolConfig, PoolError, PoolTarget,
    Upload, UploadBody, UploadResult,
};
use goat2_mobile_transport::svc::media_proxy::{
    MediaProxy, MediaProxyConfig, MediaProxyError, MediaUpstream, PoolUpstream, RouteContext,
    UpstreamRequest, UpstreamResponse,
};
use goat2_mobile_transport::svc::owner_gen::{OwnerError, OwnerRegistry, valid_owner_name};
use goat2_mobile_transport::svc::{BoxFuture, Cancel};
use hyper::Method;
use hyper::body::Bytes;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use zeroize::{Zeroize, Zeroizing};

/// A request text above this is refused unread (a 128 MiB upload body in base64 plus the options).
pub const MAX_HTTP_MEDIA_REQUEST_JSON_BYTES: u64 = 176 * 1024 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_RELAYS: usize = 32;
/// Direct hint lines a request may carry (LAN discovery's and the QR's); the dial keeps Go's `NodeFromHints` rules: at
/// most 2 MagicDNS names, at most 16 checked literals, the rest dropped.
const MAX_DIRECT: usize = 64;
/// Request ids cancelled before their request reached Rust (a cancel that overtook the queued start), kept so that
/// start fails `canceled`. Ids are unique per JS runtime; the oldest are forgotten first.
const MAX_EARLY_CANCELS: usize = 256;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- records ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpMediaConfig {
    pub channel: PenChannel,
    pub pq_mode: PenPqMode,
    /// Tests only: allow loopback direct candidates. `false` in the app.
    pub allow_loopback_direct: bool,
    /// The app keeps the channel's compiled relay allowlist.
    pub enforce_relay_allowlist: bool,
}

/// The app's configuration for `channel`.
#[uniffi::export]
pub fn default_pen_http_media_config(channel: PenChannel) -> PenHttpMediaConfig {
    PenHttpMediaConfig {
        channel,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: false,
        enforce_relay_allowlist: true,
    }
}

/// The checked-in relay list of `channel` (`pen/internal/relays`), so a Rust request needs no Go call to learn it.
#[uniffi::export]
pub fn pen_http_compiled_relays(channel: PenChannel) -> Vec<String> {
    std::panic::catch_unwind(|| compiled_relays(channel.into())).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PenHttpFailureKind {
    Invalid,
    Retired,
    OwnerBusy,
    Canceled,
    Timeout,
    Dial,
    Http,
    TooLarge,
    Io,
    Resume,
    /// A Rust fault (a caught panic, a runtime that would not start): the group's fatal outcome.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PenHttpFailure {
    pub kind: PenHttpFailureKind,
    /// The promise rejection code: `ERR_PEN_REFUSED` (4401) and `ERR_PEN_OVER_CAP` (4430) as Go's module, else
    /// `ERR_PEN_HTTP_<KIND>`.
    pub code: String,
    pub close_code: Option<u16>,
    pub message: String,
}

impl PenHttpFailure {
    fn new(kind: PenHttpFailureKind, close: Option<u16>, message: impl Into<String>) -> Self {
        let message = message.into();
        let (code, message) = match close {
            Some(close_code::NOT_ADMITTED) => (
                "ERR_PEN_REFUSED".to_owned(),
                format!("ERR_PEN_REFUSED: {message}"),
            ),
            Some(close_code::OVER_CAP) => (
                "ERR_PEN_OVER_CAP".to_owned(),
                format!("ERR_PEN_OVER_CAP: {message}"),
            ),
            _ => (format!("ERR_PEN_HTTP_{}", kind_code(kind)), message),
        };
        Self {
            kind,
            code,
            close_code: close,
            message,
        }
    }
}

fn kind_code(kind: PenHttpFailureKind) -> &'static str {
    match kind {
        PenHttpFailureKind::Invalid => "INVALID",
        PenHttpFailureKind::Retired => "RETIRED",
        PenHttpFailureKind::OwnerBusy => "OWNER_BUSY",
        PenHttpFailureKind::Canceled => "CANCELED",
        PenHttpFailureKind::Timeout => "TIMEOUT",
        PenHttpFailureKind::Dial => "DIAL",
        PenHttpFailureKind::Http => "HTTP",
        PenHttpFailureKind::TooLarge => "TOO_LARGE",
        PenHttpFailureKind::Io => "IO",
        PenHttpFailureKind::Resume => "RESUME",
        PenHttpFailureKind::Internal => "INTERNAL",
    }
}

fn invalid(message: impl Into<String>) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Invalid, None, message)
}

fn stopped() -> PenHttpFailure {
    PenHttpFailure::new(
        PenHttpFailureKind::Canceled,
        None,
        "the HTTP service stopped",
    )
}

fn internal(message: &str) -> PenHttpFailure {
    PenHttpFailure::new(PenHttpFailureKind::Internal, None, message)
}

fn from_pool(e: PoolError) -> PenHttpFailure {
    use PenHttpFailureKind as K;
    let message = e.to_string();
    match e {
        PoolError::Retired => PenHttpFailure::new(K::Retired, None, message),
        PoolError::OwnerBusy => PenHttpFailure::new(K::OwnerBusy, None, message),
        PoolError::Canceled => PenHttpFailure::new(K::Canceled, None, message),
        PoolError::Timeout => PenHttpFailure::new(K::Timeout, None, message),
        PoolError::Dial { code, .. } => PenHttpFailure::new(K::Dial, code, message),
        PoolError::Http(_) => PenHttpFailure::new(K::Http, None, message),
        // Header names and values can be quoted in these: keep only the first clause.
        PoolError::Invalid(inner) => {
            PenHttpFailure::new(K::Invalid, None, format!("svc: {}", redacted(&inner)))
        }
        PoolError::TooLarge(_) => PenHttpFailure::new(K::TooLarge, None, message),
        PoolError::Io(_) => PenHttpFailure::new(K::Io, None, message),
        PoolError::Resume(_) => PenHttpFailure::new(K::Resume, None, message),
    }
}

fn from_owner(e: OwnerError) -> PenHttpFailure {
    from_pool(e.into())
}

/// The text of a refusal up to the first quote, colon or brace: the category, never a header name or value.
fn redacted(message: &str) -> &str {
    message
        .split(['"', ':', '{', '`'])
        .next()
        .unwrap_or_default()
        .trim()
}

/// A request that failed after its owner was retired, or after it was cancelled, failed for that reason (a body cut by a
/// sweep or a cancel surfaces from hyper as an HTTP error).
fn ended(
    e: PoolError,
    owner: Option<&goat2_mobile_transport::svc::owner_gen::OwnerFence>,
    cancel: &Cancel,
) -> PenHttpFailure {
    if owner.is_some_and(|f| !f.is_current()) {
        return from_pool(PoolError::Retired);
    }
    if cancel.is_canceled() {
        return from_pool(PoolError::Canceled);
    }
    from_pool(e)
}

fn from_proxy(e: MediaProxyError) -> PenHttpFailure {
    let message = e.to_string();
    match e {
        MediaProxyError::Closed => PenHttpFailure::new(PenHttpFailureKind::Canceled, None, message),
        MediaProxyError::Retired => PenHttpFailure::new(PenHttpFailureKind::Retired, None, message),
        MediaProxyError::Invalid(_) => invalid(message),
        MediaProxyError::Random => internal(&message),
    }
}

/// Where a request's result goes. Called once; see the module invariants.
#[uniffi::export(foreign)]
pub trait PenHttpCompletion: Send + Sync {
    /// `{status, headers, contentType, bytesWritten}` (fetch), `{status, headers, contentType, body}` (upload) or
    /// `{url}` (media route).
    fn on_success(&self, result_json: String);
    fn on_failure(&self, failure: PenHttpFailure);
}

/// The terminal slot of one request's completion.
struct Once {
    slot: Mutex<Option<Arc<dyn PenHttpCompletion>>>,
    callback_faults: Arc<AtomicU64>,
}

impl Once {
    fn new(c: Arc<dyn PenHttpCompletion>, callback_faults: Arc<AtomicU64>) -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(Some(c)),
            callback_faults,
        })
    }

    fn deliver(&self, result: Result<String, PenHttpFailure>) {
        // Taken under the lock, called outside it.
        let Some(c) = lock(&self.slot).take() else {
            return;
        };
        let call = std::panic::catch_unwind(AssertUnwindSafe(|| match result {
            Ok(json) => c.on_success(json),
            Err(f) => c.on_failure(f),
        }));
        if call.is_err() {
            self.callback_faults.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for Once {
    fn drop(&mut self) {
        // Nothing when already delivered.
        self.deliver(Err(stopped()));
    }
}

// ---- requests ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NodeFields {
    request_id: String,
    noise_key: String,
    node_id: String,
    noise_pub: String,
    #[serde(default)]
    relays: Vec<String>,
    #[serde(default)]
    direct: Vec<String>,
    service: String,
    timeout_ms: u64,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    owner_gen: Option<u64>,
}

impl Drop for NodeFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FetchFields {
    #[serde(flatten)]
    node: NodeFields,
    #[serde(default)]
    method: Option<String>,
    path: String,
    #[serde(default)]
    headers: Option<serde_json::Value>,
    sink_path: String,
    #[serde(default)]
    max_bytes: Option<u64>,
    #[serde(default)]
    keep_partial: Option<bool>,
    #[serde(default)]
    append_on206: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadFields {
    #[serde(flatten)]
    node: NodeFields,
    #[serde(default)]
    method: Option<String>,
    path: String,
    #[serde(default)]
    headers: Option<serde_json::Value>,
    #[serde(default)]
    source_path: Option<String>,
    #[serde(default)]
    body_base64: Option<String>,
    #[serde(default)]
    body_text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloseIdleFields {
    noise_key: String,
    node_id: String,
}

impl Drop for CloseIdleFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RouteFields {
    #[serde(flatten)]
    node: NodeFields,
    path: String,
}

fn parse<T: DeserializeOwned>(json: String) -> Result<T, PenHttpFailure> {
    let json = Zeroizing::new(json);
    if json.len() as u64 > MAX_HTTP_MEDIA_REQUEST_JSON_BYTES {
        return Err(PenHttpFailure::new(
            PenHttpFailureKind::TooLarge,
            None,
            "request too large",
        ));
    }
    serde_json::from_str(&json).map_err(|e| {
        invalid(format!(
            "malformed request ({:?} at line {} column {})",
            e.classify(),
            e.line(),
            e.column()
        ))
    })
}

/// One request's checked node fields.
struct Prepared {
    request_id: String,
    target: PoolTarget,
    ctx: Arc<DialContext>,
    owner: Option<(String, u64)>,
}

fn line_ok(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains(['\n', '\r', '\0'])
}

fn prepare(n: &NodeFields) -> Result<Prepared, PenHttpFailure> {
    if n.request_id.is_empty()
        || n.request_id.len() > MAX_REQUEST_ID_LEN
        || n.request_id.chars().any(char::is_control)
    {
        return Err(invalid("requestId must be 1..=128 printable characters"));
    }
    let mut key = decode_key_32(&n.noise_key).map_err(|_| invalid("invalid noiseKey"))?;
    let identity = PenIdentity::from_phone_noise_key(key);
    key.zeroize();
    let identity = identity.map_err(|_| invalid("invalid noiseKey"))?;
    let node_noise_pub = decode_key_32(&n.noise_pub).map_err(|_| invalid("invalid noisePub"))?;
    if !valid_node_id(&n.node_id) {
        return Err(invalid("invalid nodeId"));
    }
    if !valid_service_name(&n.service) {
        return Err(invalid("invalid service"));
    }
    if n.relays.len() > MAX_RELAYS || !n.relays.iter().all(|r| line_ok(r)) {
        return Err(invalid("each relay is one non-empty line"));
    }
    if n.direct.len() > MAX_DIRECT || !n.direct.iter().all(|r| line_ok(r)) {
        return Err(invalid("direct addresses are at most 64 lines"));
    }
    if n.relays.is_empty() && n.direct.is_empty() {
        return Err(invalid("at least one relay or direct address is required"));
    }
    if n.timeout_ms == 0 || n.timeout_ms > MAX_HTTP_TIMEOUT_MS {
        return Err(invalid(format!(
            "timeoutMs must be 1..{MAX_HTTP_TIMEOUT_MS}"
        )));
    }
    let owner = match (&n.owner, n.owner_gen) {
        (None, None) => None,
        (Some(o), Some(g)) if valid_owner_name(o) && g >= 1 => Some((o.clone(), g)),
        _ => return Err(invalid("owner and ownerGen go together")),
    };
    let target = PoolTarget {
        phone_key: identity.noise_pub_b64(),
        node_id: n.node_id.clone(),
        node_noise_pub: encode_b64url(&node_noise_pub),
        service: n.service.clone(),
    };
    Ok(Prepared {
        request_id: n.request_id.clone(),
        target,
        ctx: Arc::new(DialContext {
            identity,
            node_noise_pub,
            relays: n.relays.clone(),
            direct: n.direct.clone(),
            timeout: Duration::from_millis(n.timeout_ms),
            owner: owner.as_ref().map(|(o, _)| o.clone()),
        }),
        owner,
    })
}

/// A path, or a `file://` URI (percent-decoded), as the Go module's `normalizeFilePath`.
fn file_path(raw: &str, label: &str) -> Result<PathBuf, PenHttpFailure> {
    if raw.starts_with("file://") {
        return url::Url::parse(raw)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .ok_or_else(|| invalid(format!("invalid {label}")));
    }
    if !line_ok(raw) {
        return Err(invalid(format!("invalid {label}")));
    }
    Ok(PathBuf::from(raw))
}

fn method(raw: &str) -> Result<Method, PenHttpFailure> {
    Method::from_bytes(raw.as_bytes()).map_err(|_| invalid("invalid method"))
}

fn headers_json(h: &Option<serde_json::Value>) -> String {
    h.as_ref().map(|v| v.to_string()).unwrap_or_default()
}

fn headers_value(json: &str) -> serde_json::Value {
    serde_json::from_str(json).unwrap_or_else(|_| serde_json::json!({}))
}

fn fetch_json(r: FetchResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "bytesWritten": r.bytes_written,
    })
    .to_string()
}

fn upload_json(r: UploadResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "body": r.body,
    })
    .to_string()
}

// ---- the media proxy's upstream ----

/// [PoolUpstream] that pins the route's dial context while its request dials.
struct PinnedUpstream {
    pool: PoolUpstream,
    dialer: Arc<DialShared>,
}

impl MediaUpstream for PinnedUpstream {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        let ctx = req
            .context
            .clone()
            .and_then(|c| c.downcast::<DialContext>().ok());
        if let Some(c) = &ctx {
            let owner = req
                .owner
                .as_ref()
                .map(|t| (t.fence().owner().name(), t.fence().generation()));
            self.dialer.remember(context_key(&req.target, owner), c);
        }
        let fetch = self.pool.fetch(req);
        Box::pin(async move {
            let out = fetch.await;
            drop(ctx);
            out
        })
    }
}

// ---- the service ----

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
            rt.shutdown_background();
        }
    }
}

impl Inner {
    fn handle(&self) -> Result<Handle, PenHttpFailure> {
        if self.shut.load(Ordering::Acquire) {
            return Err(stopped());
        }
        let mut rt = lock(&self.runtime);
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
        let cancel = Cancel::new();
        ops.running.insert(id.to_owned(), cancel.clone());
        Ok(OpGuard {
            ops: Arc::clone(&self.ops),
            id: id.to_owned(),
            cancel,
        })
    }

    fn tag(
        &self,
        p: &Prepared,
    ) -> Result<Option<goat2_mobile_transport::svc::owner_gen::OwnerTag>, PenHttpFailure> {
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
            hints,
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
                dialer,
                pool,
                proxy: Arc::new(tokio::sync::OnceCell::new()),
                ops: Arc::new(Mutex::new(OpTable::default())),
                panics: Arc::new(AtomicU64::new(0)),
                callback_faults: Arc::new(AtomicU64::new(0)),
            }),
        })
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
        Self::build(config, None)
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

    /// A POST, PUT or PATCH of `sourcePath`, `bodyBase64` or `bodyText` (Go `UploadFile` / `UploadBytes`).
    pub fn upload(&self, request_json: String, completion: Arc<dyn PenHttpCompletion>) {
        let inner = &self.inner;
        inner.run(completion, |once| {
            let req: UploadFields = parse(request_json)?;
            let p = prepare(&req.node)?;
            let given = [
                req.source_path.is_some(),
                req.body_base64.is_some(),
                req.body_text.is_some(),
            ];
            if given.iter().filter(|g| **g).count() > 1 {
                return Err(invalid(
                    "specify at most one of sourcePath, bodyBase64, or bodyText",
                ));
            }
            let body = if let Some(src) = &req.source_path {
                UploadBody::File(file_path(src, "sourcePath")?)
            } else if let Some(b64) = &req.body_base64 {
                UploadBody::Bytes(Bytes::from(
                    base64::engine::general_purpose::STANDARD
                        .decode(b64)
                        .map_err(|_| invalid("bodyBase64 is not base64"))?,
                ))
            } else if let Some(text) = &req.body_text {
                UploadBody::Bytes(Bytes::from(text.clone().into_bytes()))
            } else {
                UploadBody::Bytes(Bytes::new())
            };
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
            inner.spawn(once, async move {
                let fence = tag.as_ref().map(|t| t.fence().clone());
                let out = pool.upload(&p.target, tag, &u, &op.cancel).await;
                let out = out
                    .map(upload_json)
                    .map_err(|e| ended(e, fence.as_ref(), &op.cancel));
                drop((p, op));
                out
            })
        });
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
                // A shutdown that raced the start finds no proxy to stop: stop it here.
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

    /// Cancels every request, stops the proxy and empties the pool; later requests fail `canceled`. Idempotent.
    pub fn shutdown(&self) {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            if self.inner.shut.swap(true, Ordering::AcqRel) {
                return;
            }
            let running: Vec<Cancel> = lock(&self.inner.ops).running.values().cloned().collect();
            for c in running {
                c.cancel();
            }
            if let Some(proxy) = self.inner.proxy.get() {
                proxy.shutdown();
            }
            self.inner.pool.evict();
        }));
    }

    /// Panics caught at the boundary or in tasks, and completions whose foreign call failed.
    pub fn fault_counts(&self) -> Vec<u64> {
        vec![
            self.inner.panics.load(Ordering::Relaxed),
            self.inner.callback_faults.load(Ordering::Relaxed),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Tx(Mutex<mpsc::Sender<Result<String, PenHttpFailure>>>, bool);

    impl PenHttpCompletion for Tx {
        fn on_success(&self, json: String) {
            let _ = lock(&self.0).send(Ok(json));
            assert!(!self.1, "a foreign callback that throws");
        }
        fn on_failure(&self, f: PenHttpFailure) {
            let _ = lock(&self.0).send(Err(f));
            assert!(!self.1, "a foreign callback that throws");
        }
    }

    fn completion(
        throws: bool,
    ) -> (
        Arc<dyn PenHttpCompletion>,
        mpsc::Receiver<Result<String, PenHttpFailure>>,
    ) {
        let (tx, rx) = mpsc::channel();
        (Arc::new(Tx(Mutex::new(tx), throws)), rx)
    }

    fn svc() -> Arc<PenHttpMedia> {
        PenHttpMedia::new(default_pen_http_media_config(PenChannel::Release))
    }

    fn s_panics() -> bool {
        true
    }

    const SECRET_KEY: &str = "c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3I";

    fn base() -> serde_json::Value {
        let node = PenIdentity::from_phone_noise_key([3u8; 32]).unwrap();
        serde_json::json!({
            "requestId": "r1",
            "noiseKey": SECRET_KEY,
            "nodeId": node.node_id(),
            "noisePub": node.noise_pub_b64(),
            "relays": ["https://relay.invalid"],
            "service": "goat2",
            "timeoutMs": 1000,
            "path": "/a",
            "sinkPath": "/tmp/x",
        })
    }

    fn refused(v: serde_json::Value) -> PenHttpFailure {
        let s = svc();
        let (c, rx) = completion(false);
        s.fetch_to_sink(v.to_string(), c);
        rx.try_recv().expect("refused synchronously").unwrap_err()
    }

    #[test]
    fn refused_requests_answer_once_on_the_calling_thread_without_secrets() {
        let mut cases = Vec::new();
        let mut v = base();
        v["timeoutMs"] = "abc-SECRET-HEADER-VALUE".into();
        cases.push(v);
        let mut v = base();
        v["owner"] = "goat.mobile.cloud.x".into();
        cases.push(v);
        let mut v = base();
        v["ownerGen"] = 0.into();
        v["owner"] = "goat.mobile.cloud.x".into();
        cases.push(v);
        let mut v = base();
        v["relays"] = serde_json::json!([]);
        cases.push(v);
        let mut v = base();
        v["noiseKey"] = "short".into();
        cases.push(v);
        let mut v = base();
        v["timeoutMs"] = 120_001.into();
        cases.push(v);
        for v in cases {
            let f = refused(v);
            assert_eq!(f.kind, PenHttpFailureKind::Invalid, "{f:?}");
            assert_eq!(f.code, "ERR_PEN_HTTP_INVALID");
            for secret in [SECRET_KEY, "SECRET-HEADER", "short"] {
                assert!(!f.message.contains(secret), "{f:?}");
            }
        }
        assert!(prepare(&serde_json::from_value::<FetchFields>(base()).unwrap().node).is_ok());
    }

    #[test]
    fn file_uris_are_percent_decoded_and_bad_paths_refused() {
        assert_eq!(
            file_path("file:///var/mobile/a%20b.bin", "sinkPath").unwrap(),
            PathBuf::from("/var/mobile/a b.bin")
        );
        assert_eq!(
            file_path("/plain/path", "sinkPath").unwrap(),
            PathBuf::from("/plain/path")
        );
        assert!(file_path("", "sinkPath").is_err());
        assert!(file_path("/a\nb", "sinkPath").is_err());
    }

    #[test]
    fn a_cancel_that_overtakes_its_start_cancels_that_start_once() {
        let s = svc();
        assert!(!s.cancel("r1".into()));
        let (c, rx) = completion(false);
        s.fetch_to_sink(base().to_string(), c);
        let f = rx.try_recv().expect("refused synchronously").unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::Canceled);
        assert_eq!(
            lock(&s.inner.ops).early.len(),
            0,
            "the remembered cancel is used once"
        );
        for i in 0..(MAX_EARLY_CANCELS + 10) {
            s.cancel(format!("gone-{i}"));
        }
        assert_eq!(lock(&s.inner.ops).early.len(), MAX_EARLY_CANCELS);
    }

    #[test]
    fn header_refusals_never_echo_a_header_name_or_value() {
        for headers in [
            serde_json::json!({ "X-Secret-Name": "v\nSECRETVALUE" }),
            serde_json::json!({ "Bad SecretName": "x" }),
            serde_json::json!({ "X-Token": 12345678 }),
            serde_json::json!({ "Cookie": "SECRETVALUE" }),
        ] {
            let s = svc();
            let mut v = base();
            v["headers"] = headers;
            let (c, rx) = completion(false);
            s.fetch_to_sink(v.to_string(), c);
            let f = rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap_err();
            assert_eq!(f.kind, PenHttpFailureKind::Invalid, "{f:?}");
            for secret in ["SECRETVALUE", "Secret", "12345678", "Cookie"] {
                assert!(!f.message.contains(secret), "{f:?}");
            }
        }
    }

    #[test]
    fn refusal_and_over_cap_keep_the_go_codes() {
        let f = from_pool(PoolError::Dial {
            code: Some(close_code::NOT_ADMITTED),
            message: "refused".into(),
        });
        assert_eq!(f.code, "ERR_PEN_REFUSED");
        assert!(f.message.starts_with("ERR_PEN_REFUSED: "));
        let f = from_pool(PoolError::Dial {
            code: Some(close_code::OVER_CAP),
            message: "over cap".into(),
        });
        assert_eq!(f.code, "ERR_PEN_OVER_CAP");
        assert_eq!(from_pool(PoolError::Timeout).code, "ERR_PEN_HTTP_TIMEOUT");
    }

    #[test]
    fn a_panic_is_internal_and_a_throwing_callback_is_counted() {
        let s = svc();
        let (c, rx) = completion(false);
        s.inner.run(c, |_| panic!("boom"));
        assert_eq!(
            rx.try_recv().unwrap().unwrap_err().kind,
            PenHttpFailureKind::Internal
        );
        let (c, rx) = completion(false);
        s.inner.run(c, |once| {
            s.inner.spawn(once, async {
                if s_panics() {
                    panic!("task boom");
                }
                Ok(String::new())
            })
        });
        let f = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::Internal);
        assert_eq!(s.fault_counts()[0], 2);
        let (c, rx) = completion(true);
        s.inner.run(c, |_| Err(invalid("x")));
        assert!(rx.try_recv().unwrap().is_err());
        assert_eq!(s.fault_counts()[1], 1);
    }

    #[test]
    fn a_dropped_runtime_delivers_canceled_once() {
        let s = svc();
        let (c, rx) = completion(false);
        s.inner
            .run(c, |once| s.inner.spawn(once, std::future::pending()));
        drop(s);
        let f = rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
            .unwrap_err();
        assert_eq!(f.kind, PenHttpFailureKind::Canceled);
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn shutdown_is_idempotent_and_refuses_new_requests() {
        let s = svc();
        s.shutdown();
        s.shutdown();
        let (c, rx) = completion(false);
        s.fetch_to_sink(base().to_string(), c);
        assert_eq!(
            rx.try_recv().unwrap().unwrap_err().kind,
            PenHttpFailureKind::Canceled
        );
        assert_eq!(s.evict(), 0);
    }

    #[test]
    fn the_compiled_relay_list_is_the_channels() {
        assert!(!pen_http_compiled_relays(PenChannel::Release).is_empty());
    }
}
