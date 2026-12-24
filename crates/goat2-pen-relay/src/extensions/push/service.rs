//! The push (doorbell) service (`pen/internal/relayserver/push.go`). Phones register an APNs or FCM token for
//! (account id, device id); an account's host rings the doorbell with an opaque event id and a kind, and the relay sends
//! the fixed generic copy for that kind to the account's devices. The relay never sees chat text.
//!
//! Ownership: the first Ed25519 key that registers a pair owns it; only that key can refresh or delete it. Replay: every
//! register and unregister timestamp must be newer than the last one accepted for that pair (kept in a tombstone after a
//! delete), and notify requests are deduped per (account id, event id, device id) for longer than the clock-skew window
//! that bounds a replay. Unexpired dedupe entries and tombstones are never evicted: when either table is full the relay
//! refuses (503) instead. Without a store a notify signed before the service started is refused (the start fence, in
//! [`crate::extensions::push::http`]); with a store every accepted register and unregister is fsynced to a journal,
//! and every acknowledged notify's dedupe entries to a `.seen` file, before it is answered, so ownership, tombstones
//! and dedupe survive a crash (`push.go:22-33`).
//!
//! # Entry points
//!
//! - `serve/` (`relaypush.go`) builds the service with [`PushService::new`] inside the tokio runtime, then calls
//!   [`PushService::close`] once at shutdown.
//! - P3-A's public router hands every `/v1/push/*` request to [`crate::extensions::push::http::serve_push`] with the
//!   service (Go's `Server.Push`).
//!
//! # Concurrency
//!
//! Go's lock hierarchy (`push.go:225-228`) is kept as a strict order: `sources` is a leaf (the pre-auth source
//! buckets); `journal` then `state` (journal appends and store compaction); `seen_io` then `state` (dedupe-file
//! appends and compaction). File work runs under `journal` or `seen_io` only, never under `state`, so notify, stats
//! and the rate limits never wait for a disk. Register, unregister, notify and prune block on `fsync`: the handlers and
//! the delivery workers run them on tokio's blocking pool.
//!
//! # Time
//!
//! Go's `time.Time` arithmetic is kept as signed nanoseconds since the Unix epoch (`i128`) read from the injected
//! [`Clock`] (Go's `PushConfig.Now`); the timers (coalescing flushes, the sweep ticker, the send timeout) run on
//! tokio's clock, so tests drive them with `tokio::time::pause`.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_proto::control::goquote::go_quote;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use crate::clock::{Clock, SystemClock};
use crate::error::Error;
use crate::extensions::push::provider::{PUSH_PLATFORM_ANDROID, PUSH_PLATFORM_IOS, PushProvider};
use crate::serve::LogSink;

mod erase;
mod notify;
mod registry;
mod store;
pub(crate) mod valid;

#[cfg(test)]
mod tests_erase;
#[cfg(test)]
mod tests_service;
#[cfg(test)]
mod tests_store;
#[cfg(test)]
pub(crate) mod testutil;

pub(crate) use erase::EraseUnsaved;
pub(crate) use notify::PushRoster;
pub(crate) use notify::{Notify, NotifyError};
pub use notify::{PushNotifyResult, push_dismiss_collapse_id};
pub(crate) use registry::{Registration, RegistryError};

/// `DefaultPushMaxDevicesPerAccount`.
pub const DEFAULT_PUSH_MAX_DEVICES_PER_ACCOUNT: usize = 16;
/// `DefaultPushMaxDevices`.
pub const DEFAULT_PUSH_MAX_DEVICES: usize = 100_000;
/// `DefaultPushCoalesceWindow`.
pub const DEFAULT_PUSH_COALESCE_WINDOW: Duration = Duration::from_secs(3);
/// `DefaultPushNeedsYouTTL`.
pub const DEFAULT_PUSH_NEEDS_YOU_TTL: Duration = Duration::from_secs(300);
/// `DefaultPushBotReplyTTL`.
pub const DEFAULT_PUSH_BOT_REPLY_TTL: Duration = Duration::from_secs(3600);
/// `MaxPushNeedsYouTTL`.
pub const MAX_PUSH_NEEDS_YOU_TTL: Duration = Duration::from_secs(3600);
/// `MaxPushBotReplyTTL`.
pub const MAX_PUSH_BOT_REPLY_TTL: Duration = Duration::from_secs(24 * 3600);
/// `DefaultPushDeviceRate`: notifications per second per device, sustained.
pub const DEFAULT_PUSH_DEVICE_RATE: f64 = 1.0 / 3.0;
/// `DefaultPushDeviceBurst`.
pub const DEFAULT_PUSH_DEVICE_BURST: f64 = 10.0;
/// `DefaultPushHostRate`: notify requests per second per signing host key.
pub const DEFAULT_PUSH_HOST_RATE: f64 = 10.0;
/// `DefaultPushHostBurst`.
pub const DEFAULT_PUSH_HOST_BURST: f64 = 50.0;
/// `DefaultPushNotifySourceRate`: pre-auth notify requests per second per source address.
pub const DEFAULT_PUSH_NOTIFY_SOURCE_RATE: f64 = 30.0;
/// `DefaultPushNotifySourceBurst`: the pre-auth notify burst per source address (fits the host burst and NAT).
pub const DEFAULT_PUSH_NOTIFY_SOURCE_BURST: f64 = 100.0;
/// `DefaultPushWorkers`.
pub const DEFAULT_PUSH_WORKERS: usize = 8;
/// `DefaultPushQueue`.
pub const DEFAULT_PUSH_QUEUE: usize = 4096;
/// `DefaultPushSendTimeout`.
pub const DEFAULT_PUSH_SEND_TIMEOUT: Duration = Duration::from_secs(15);
/// `DefaultPushDedupeEntries`.
pub const DEFAULT_PUSH_DEDUPE_ENTRIES: usize = 200_000;
/// `pushCompactEvery`: journal entries that trigger a snapshot rewrite.
pub const DEFAULT_PUSH_COMPACT_EVERY: usize = 1024;
/// How often expired tombstones and dedupe entries are swept and counters logged (Go's literal 2s in `NewPushService`).
pub const DEFAULT_PUSH_SAVE_EVERY: Duration = Duration::from_secs(2);
/// `PushSkew` bounds |now - tsMs| on every signed push request.
pub const PUSH_SKEW: Duration = Duration::from_secs(5 * 60);

/// `pushDedupeTTL`: outlives the whole window in which a signed notify can be replayed (ts in [now-skew, now+skew]).
const PUSH_DEDUPE_TTL: Duration = Duration::from_secs(2 * 5 * 60 + 60);
/// `pushTombstoneTTL`.
const PUSH_TOMBSTONE_TTL: Duration = Duration::from_secs(2 * 5 * 60 + 60);
/// `maxPushHostBuckets`, `maxPushSrcBuckets`.
const MAX_PUSH_HOST_BUCKETS: usize = 16_384;
const MAX_PUSH_SRC_BUCKETS: usize = 16_384;
/// `maxPushTargets`: a notify names at most this many devices.
pub const MAX_PUSH_TARGETS: usize = DEFAULT_PUSH_MAX_DEVICES_PER_ACCOUNT;
/// `pushBadgeMax`.
pub const PUSH_BADGE_MAX: i64 = 1_000_000;

/// Settings of a [`PushService`] (Go's `PushConfig`). A zero number or duration takes the default above; a rate or
/// burst that is not positive (NaN included) takes its default.
pub struct PushConfig {
    /// [`PUSH_PLATFORM_IOS`] and [`PUSH_PLATFORM_ANDROID`] to a delivery adapter. A platform without one keeps its
    /// registrations but delivers nothing (counted as `disabled`). Any other key is refused at start.
    pub providers: HashMap<String, Arc<dyn PushProvider>>,
    /// Keeps registrations across restarts: a 0600 JSON snapshot written atomically, plus `<path>.journal` (every
    /// accepted change appended and fsynced before it is answered) and `<path>.seen` (notify dedupe entries). None
    /// keeps them in memory only. `relay serve` refuses delivery without a store (`relaypush.go`).
    pub store_path: Option<PathBuf>,
    pub max_devices_per_account: usize,
    pub max_devices: usize,
    /// Merges bot_reply notifications to one device inside this window: the first rings at once, the latest of the
    /// rest rings when the window ends. needs_you never waits.
    pub coalesce_window: Duration,
    pub needs_you_ttl: Duration,
    pub bot_reply_ttl: Duration,
    pub device_rate: f64,
    pub device_burst: f64,
    pub host_rate: f64,
    pub host_burst: f64,
    /// Unset: the larger of [`DEFAULT_PUSH_NOTIFY_SOURCE_RATE`] and the host rate (likewise the burst).
    pub notify_source_rate: f64,
    pub notify_source_burst: f64,
    pub workers: usize,
    pub queue_size: usize,
    pub send_timeout: Duration,
    pub dedupe_entries: usize,
    /// How many journal entries trigger a snapshot rewrite.
    pub compact_every: usize,
    /// How often expired tombstones are swept and counters logged.
    pub save_every: Duration,
    /// Gets aggregate counter lines only: never tokens, device ids, event ids or payloads.
    pub log: Option<LogSink>,
    /// The wall clock (Go's `Now`); the system clock by default.
    pub clock: Arc<dyn Clock>,
}

impl Default for PushConfig {
    fn default() -> Self {
        Self {
            providers: HashMap::new(),
            store_path: None,
            max_devices_per_account: 0,
            max_devices: 0,
            coalesce_window: Duration::ZERO,
            needs_you_ttl: Duration::ZERO,
            bot_reply_ttl: Duration::ZERO,
            device_rate: 0.0,
            device_burst: 0.0,
            host_rate: 0.0,
            host_burst: 0.0,
            notify_source_rate: 0.0,
            notify_source_burst: 0.0,
            workers: 0,
            queue_size: 0,
            send_timeout: Duration::ZERO,
            dedupe_entries: 0,
            compact_every: 0,
            save_every: Duration::ZERO,
            log: None,
            clock: Arc::new(SystemClock),
        }
    }
}

impl fmt::Debug for PushConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut platforms: Vec<&str> = self.providers.keys().map(String::as_str).collect();
        platforms.sort_unstable();
        f.debug_struct("PushConfig")
            .field("providers", &platforms)
            .field("store_path", &self.store_path)
            .field("max_devices_per_account", &self.max_devices_per_account)
            .field("max_devices", &self.max_devices)
            .field("coalesce_window", &self.coalesce_window)
            .field("log", &self.log.is_some())
            .finish_non_exhaustive()
    }
}

/// Aggregate counters (`PushStats`); they never name an account, device or event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PushStats {
    /// Live registrations.
    pub registered: u64,
    pub delivered: u64,
    pub failed: u64,
    /// Registrations removed because the gateway said the token is dead.
    pub pruned: u64,
    /// Deliveries skipped: no provider for the platform.
    pub disabled: u64,
    pub coalesced: u64,
    pub duplicate: u64,
    pub rate_limited: u64,
    /// The delivery queue was full, or the registration was gone before its turn.
    pub dropped: u64,
    /// Notify requests refused 429 by the per-host limit.
    pub host_limited: u64,
    pub save_failures: u64,
}

/// The three files of a store.
struct StorePaths {
    snapshot: PathBuf,
    journal: PathBuf,
    seen: PathBuf,
}

/// `PushConfig` after Go's defaults (`push.go:276-328`).
struct Settings {
    max_devices_per_account: usize,
    max_devices: usize,
    coalesce_window: Duration,
    needs_you_ttl: Duration,
    bot_reply_ttl: Duration,
    device_rate: f64,
    device_burst: f64,
    host_rate: f64,
    host_burst: f64,
    notify_source_rate: f64,
    notify_source_burst: f64,
    workers: usize,
    queue_size: usize,
    send_timeout: Duration,
    dedupe_entries: usize,
    compact_every: usize,
    save_every: Duration,
    store: Option<StorePaths>,
}

fn or_count(v: usize, d: usize) -> usize {
    if v == 0 { d } else { v }
}

fn or_rate(v: f64, d: f64) -> f64 {
    if v > 0.0 { v } else { d }
}

fn or_duration(v: Duration, d: Duration) -> Duration {
    if v.is_zero() { d } else { v }
}

/// `path` with `suffix` appended to its last component (Go's `StorePath + ".journal"`).
fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

impl Settings {
    fn resolve(c: &PushConfig) -> Self {
        let max_devices = or_count(c.max_devices, DEFAULT_PUSH_MAX_DEVICES);
        let host_rate = or_rate(c.host_rate, DEFAULT_PUSH_HOST_RATE);
        let host_burst = or_rate(c.host_burst, DEFAULT_PUSH_HOST_BURST);
        Self {
            max_devices_per_account: or_count(
                c.max_devices_per_account,
                DEFAULT_PUSH_MAX_DEVICES_PER_ACCOUNT,
            )
            .min(max_devices),
            max_devices,
            coalesce_window: or_duration(c.coalesce_window, DEFAULT_PUSH_COALESCE_WINDOW),
            needs_you_ttl: or_duration(c.needs_you_ttl, DEFAULT_PUSH_NEEDS_YOU_TTL)
                .min(MAX_PUSH_NEEDS_YOU_TTL),
            bot_reply_ttl: or_duration(c.bot_reply_ttl, DEFAULT_PUSH_BOT_REPLY_TTL)
                .min(MAX_PUSH_BOT_REPLY_TTL),
            device_rate: or_rate(c.device_rate, DEFAULT_PUSH_DEVICE_RATE),
            device_burst: or_rate(c.device_burst, DEFAULT_PUSH_DEVICE_BURST),
            host_rate,
            host_burst,
            notify_source_rate: or_rate(
                c.notify_source_rate,
                DEFAULT_PUSH_NOTIFY_SOURCE_RATE.max(host_rate),
            ),
            notify_source_burst: or_rate(
                c.notify_source_burst,
                DEFAULT_PUSH_NOTIFY_SOURCE_BURST.max(host_burst),
            ),
            workers: or_count(c.workers, DEFAULT_PUSH_WORKERS),
            queue_size: or_count(c.queue_size, DEFAULT_PUSH_QUEUE),
            send_timeout: or_duration(c.send_timeout, DEFAULT_PUSH_SEND_TIMEOUT),
            dedupe_entries: or_count(c.dedupe_entries, DEFAULT_PUSH_DEDUPE_ENTRIES),
            compact_every: or_count(c.compact_every, DEFAULT_PUSH_COMPACT_EVERY),
            save_every: or_duration(c.save_every, DEFAULT_PUSH_SAVE_EVERY),
            store: c.store_path.as_ref().map(|p| StorePaths {
                snapshot: p.clone(),
                journal: suffixed(p, ".journal"),
                seen: suffixed(p, ".seen"),
            }),
        }
    }
}

/// The atomic counters behind [`PushStats`].
#[derive(Default)]
struct Counters {
    delivered: AtomicU64,
    failed: AtomicU64,
    pruned: AtomicU64,
    disabled: AtomicU64,
    coalesced: AtomicU64,
    duplicate: AtomicU64,
    rate_limited: AtomicU64,
    dropped: AtomicU64,
    host_limited: AtomicU64,
    save_failures: AtomicU64,
}

fn bump(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

/// Locks `m`; a panic elsewhere while it was held does not wedge the service (the data it guards stays consistent
/// at every unlock point).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the service's tasks and handlers share.
struct Shared {
    cfg: Settings,
    providers: HashMap<String, Arc<dyn PushProvider>>,
    log: Option<LogSink>,
    clock: Arc<dyn Clock>,
    /// Where workers, the background task and the flush timers run (any thread may arm a timer).
    rt: tokio::runtime::Handle,
    /// Go's `startMs`: fences out requests signed before this service started when it has no store.
    start_ms: i64,
    sources: Mutex<registry::Sources>,
    journal: Mutex<store::JournalIo>,
    seen_io: Mutex<store::SeenIo>,
    state: Mutex<registry::State>,
    jobs: mpsc::Sender<notify::Job>,
    jobs_rx: tokio::sync::Mutex<mpsc::Receiver<notify::Job>>,
    stop: watch::Sender<bool>,
    counters: Counters,
    next_id: AtomicU64,
    /// Counts account erases, and whether the store's files may still hold an erased account's registrations. Both
    /// change under `journal` (see `erase`).
    erasures: AtomicU64,
    erase_unsaved: AtomicBool,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    #[cfg(test)]
    hooks: Mutex<store::IoHooks>,
}

impl Shared {
    fn now(&self) -> i128 {
        wall_ns(self.clock.now())
    }

    fn state(&self) -> MutexGuard<'_, registry::State> {
        lock(&self.state)
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn stats(&self) -> PushStats {
        let registered = self.state().devices as u64;
        let c = &self.counters;
        let get = |a: &AtomicU64| a.load(Ordering::Relaxed);
        PushStats {
            registered,
            delivered: get(&c.delivered),
            failed: get(&c.failed),
            pruned: get(&c.pruned),
            disabled: get(&c.disabled),
            coalesced: get(&c.coalesced),
            duplicate: get(&c.duplicate),
            rate_limited: get(&c.rate_limited),
            dropped: get(&c.dropped),
            host_limited: get(&c.host_limited),
            save_failures: get(&c.save_failures),
        }
    }

    /// Close's first half under `state`: refuse new work and drop every pending coalesced notification.
    fn mark_closed(&self) {
        let mut st = self.state();
        st.closed = true;
        st.stop_timers();
    }

    #[cfg(test)]
    fn tasks_finished(&self) -> bool {
        lock(&self.tasks).iter().all(JoinHandle::is_finished)
    }
}

/// Push registrations and doorbell delivery (Go's `PushService`). Share it as `Arc<PushService>`; call
/// [`PushService::close`] once at shutdown. Dropping it without closing stops its tasks without the final save, as a
/// crash would (the journal already holds every acknowledged change).
pub struct PushService {
    shared: Arc<Shared>,
    closing: tokio::sync::Mutex<bool>,
}

impl fmt::Debug for PushService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushService")
            .field("persistent", &self.shared.cfg.store.is_some())
            .finish_non_exhaustive()
    }
}

impl PushService {
    /// `NewPushService`: resolves Go's defaults, loads the store when it exists (snapshot, then journal replay, then
    /// the dedupe file) and folds it into a fresh snapshot, which also proves the files are writable; then starts the
    /// delivery workers and the background sweep on the current tokio runtime.
    ///
    /// Errors carry Go's text: a provider for an unknown platform, a store that exists but cannot be read whole, a
    /// snapshot that is not JSON or of another version, a journal corrupt before its last line, or a store that
    /// cannot be opened or rewritten (`relayserver: push store <path>: <cause>`). Calling it outside a tokio runtime
    /// is refused too. The store work blocks on the disk, as Go's does; call it at start-up.
    pub fn new(config: PushConfig) -> Result<Self, Error> {
        let mut unknown: Vec<&String> = config
            .providers
            .keys()
            .filter(|p| p.as_str() != PUSH_PLATFORM_IOS && p.as_str() != PUSH_PLATFORM_ANDROID)
            .collect();
        unknown.sort_unstable();
        if let Some(p) = unknown.first() {
            return Err(Error::Config(format!(
                "relayserver: push provider for unknown platform {}",
                go_quote(p.as_bytes())
            )));
        }
        let rt = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::Config("relayserver: push service needs a tokio runtime".into()))?;
        let cfg = Settings::resolve(&config);
        let (jobs, jobs_rx) = mpsc::channel(cfg.queue_size);
        let (stop, _) = watch::channel(false);
        let mut shared = Shared {
            cfg,
            providers: config.providers,
            log: config.log,
            clock: config.clock,
            rt,
            start_ms: 0,
            sources: Mutex::new(registry::Sources::default()),
            journal: Mutex::new(store::JournalIo::default()),
            seen_io: Mutex::new(store::SeenIo::default()),
            state: Mutex::new(registry::State::default()),
            jobs,
            jobs_rx: tokio::sync::Mutex::new(jobs_rx),
            stop,
            counters: Counters::default(),
            next_id: AtomicU64::new(1),
            erasures: AtomicU64::new(0),
            erase_unsaved: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
            #[cfg(test)]
            hooks: Mutex::new(store::IoHooks::default()),
        };
        if let Some(paths) = &shared.cfg.store {
            shared.remove_stale_snapshots().map_err(|e| {
                Error::Config(format!(
                    "relayserver: push store {}: {e}",
                    paths.snapshot.display()
                ))
            })?;
            shared.load().map_err(Error::Config)?;
            if let Err(e) = shared.open_store() {
                shared.close_files();
                return Err(Error::Config(e));
            }
        }
        shared.start_ms = unix_ms(shared.now());
        let shared = Arc::new(shared);
        let mut tasks = Vec::with_capacity(shared.cfg.workers + 1);
        for _ in 0..shared.cfg.workers {
            tasks.push(shared.rt.spawn(notify::worker(Arc::clone(&shared))));
        }
        tasks.push(shared.rt.spawn(notify::background(Arc::clone(&shared))));
        *lock(&shared.tasks) = tasks;
        Ok(Self {
            shared,
            closing: tokio::sync::Mutex::new(false),
        })
    }

    /// `Enabled`: whether `platform` has a delivery adapter.
    pub fn enabled(&self, platform: &str) -> bool {
        self.shared.providers.contains_key(platform)
    }

    /// `Stats`: the aggregate counters.
    pub fn stats(&self) -> PushStats {
        self.shared.stats()
    }

    /// `Close`: stops delivery (pending coalesced notifications are dropped and in-flight sends cancelled), waits for
    /// the workers and the background task, then writes the snapshot one last time, empties the journal and closes the
    /// store's files. A second call waits for the first and returns without error.
    pub async fn close(&self) -> io::Result<()> {
        let mut done = self.closing.lock().await;
        if *done {
            return Ok(());
        }
        *done = true;
        self.shared.mark_closed();
        self.shared.stop.send_replace(true);
        let mut tasks = std::mem::take(&mut *lock(&self.shared.tasks));
        for t in &mut tasks {
            // A task ends on the stop signal; a panic in one was already reported by the panic hook.
            let _ = t.await;
        }
        // Kept (finished) so a test can see every task ended.
        *lock(&self.shared.tasks) = tasks;
        if self.shared.cfg.store.is_none() {
            return Ok(());
        }
        let shared = Arc::clone(&self.shared);
        match tokio::task::spawn_blocking(move || shared.final_save()).await {
            Ok(r) => r,
            Err(e) => Err(io::Error::other(format!(
                "relayserver: push store close: {e}"
            ))),
        }
    }

    pub(crate) fn register(&self, r: Registration) -> Result<i64, RegistryError> {
        self.shared.register(r)
    }

    /// How many accounts were erased so far; read it before checking a register's entitlement
    /// ([`Registration::erasures`]).
    pub(crate) fn erasures(&self) -> u64 {
        self.shared.erasures.load(Ordering::Acquire)
    }

    /// Permanently deletes every push registration of a deleted account. Blocks on the disk.
    pub(crate) fn erase_account(&self, account: &str) -> Result<(), EraseUnsaved> {
        self.shared.erase_account(account)
    }

    pub(crate) fn unregister(
        &self,
        account: &str,
        device: &str,
        owner: &[u8; 32],
        ts_ms: i64,
    ) -> Result<(), RegistryError> {
        self.shared.unregister(account, device, owner, ts_ms)
    }

    pub(crate) fn notify(&self, n: Notify) -> Result<PushNotifyResult, NotifyError> {
        self.shared.notify(n).map(|(res, _)| res)
    }

    /// A notify whose request carries sealed envelopes; also names the devices without one.
    pub(crate) fn notify_sealed(
        &self,
        n: Notify,
    ) -> Result<(PushNotifyResult, PushRoster), NotifyError> {
        self.shared.notify(n)
    }

    pub(crate) fn allow_source(&self, src: &str) -> bool {
        self.shared.allow_source(src)
    }

    pub(crate) fn allow_notify_source(&self, src: &str) -> bool {
        self.shared.allow_notify_source(src)
    }

    /// The service clock, Go's `pushNow` (signed Unix nanoseconds).
    pub(crate) fn now_ns(&self) -> i128 {
        self.shared.now()
    }

    #[cfg(test)]
    pub(crate) fn now_ms(&self) -> i64 {
        unix_ms(self.shared.now())
    }

    pub(crate) fn start_ms(&self) -> i64 {
        self.shared.start_ms
    }

    pub(crate) fn has_store(&self) -> bool {
        self.shared.cfg.store.is_some()
    }

    pub(crate) fn needs_you_ttl(&self) -> Duration {
        self.shared.cfg.needs_you_ttl
    }

    pub(crate) fn bot_reply_ttl(&self) -> Duration {
        self.shared.cfg.bot_reply_ttl
    }
}

impl Drop for PushService {
    fn drop(&mut self) {
        self.shared.mark_closed();
        self.shared.stop.send_replace(true);
    }
}

/// Saturates an `i128` into `i64`.
fn sat_i64(v: i128) -> i64 {
    i64::try_from(v).unwrap_or(if v < 0 { i64::MIN } else { i64::MAX })
}

/// Signed nanoseconds since the Unix epoch.
fn wall_ns(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => dur_ns(d),
        Err(e) => -dur_ns(e.duration()),
    }
}

/// A duration in nanoseconds.
fn dur_ns(d: Duration) -> i128 {
    i128::try_from(d.as_nanos()).unwrap_or(i128::MAX)
}

/// Go's `Time.UnixMilli`: milliseconds, floored.
fn unix_ms(ns: i128) -> i64 {
    sat_i64(ns.div_euclid(1_000_000))
}

/// Go's `time.UnixMilli`.
fn from_unix_ms(ms: i64) -> i128 {
    i128::from(ms) * 1_000_000
}
