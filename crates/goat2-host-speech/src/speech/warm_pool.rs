//! Keep one model-loaded worker between turns with bounded crash backoff. Retire it on idle expiry,
//! host shutdown or pool drop.

#[path = "warm_pool_worker.rs"]
mod worker_proc;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

#[cfg(all(test, unix))]
use worker_proc::{UnixPeekState, peek_exited_without_reap};
pub(crate) use worker_proc::{WarmWorker, WorkerProcessRegistry, WorkerRequestError};

pub const DEFAULT_WARM_IDLE_TTL: Duration = Duration::from_secs(10 * 60);
pub const DEFAULT_GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
pub const DEFAULT_INITIAL_RESPAWN_BACKOFF: Duration = Duration::from_millis(100);
pub const DEFAULT_MAX_RESPAWN_BACKOFF: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_CONSECUTIVE_CRASHES: u32 = 8;
/// Optional environment override for the warm worker idle TTL in seconds (`0` disables pooling).
pub const WARM_TTL_SECS_ENV: &str = "GOAT2_SPEECH_WARM_TTL_SECS";
const MAX_ENV_WARM_TTL_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmPoolConfig {
    /// Set `Duration::ZERO` to spawn a fresh worker for each turn.
    pub idle_ttl: Duration,
    /// Grace period after closing worker stdin before escalating to process-tree kill.
    pub graceful_shutdown_timeout: Duration,
    pub initial_respawn_backoff: Duration,
    pub max_respawn_backoff: Duration,
    /// Maximum consecutive crash count used for backoff exponent scaling.
    pub max_consecutive_crashes: u32,
}

impl Default for WarmPoolConfig {
    fn default() -> Self {
        Self {
            idle_ttl: DEFAULT_WARM_IDLE_TTL,
            graceful_shutdown_timeout: DEFAULT_GRACEFUL_SHUTDOWN_TIMEOUT,
            initial_respawn_backoff: DEFAULT_INITIAL_RESPAWN_BACKOFF,
            max_respawn_backoff: DEFAULT_MAX_RESPAWN_BACKOFF,
            max_consecutive_crashes: DEFAULT_MAX_CONSECUTIVE_CRASHES,
        }
    }
}

impl WarmPoolConfig {
    /// Apply [`WARM_TTL_SECS_ENV`] to the defaults if it parses as nonnegative seconds.
    #[must_use]
    pub fn from_env() -> Self {
        let mut config = Self::default();
        if let Some(secs) = std::env::var(WARM_TTL_SECS_ENV)
            .ok()
            .and_then(|raw| raw.trim().parse::<u64>().ok())
        {
            config.idle_ttl = Duration::from_secs(secs.min(MAX_ENV_WARM_TTL_SECS));
        }
        config
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerKey {
    pub model_path: PathBuf,
    pub requested_acceleration: String,
    pub effective_acceleration: String,
}

impl WorkerKey {
    #[must_use]
    pub fn matches(&self, model_path: &Path, requested_acceleration: &str) -> bool {
        self.model_path == model_path
            && (self.requested_acceleration == requested_acceleration
                || (requested_acceleration == "cpu" && self.effective_acceleration == "cpu"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WarmPoolStats {
    pub hits: u64,
    pub misses: u64,
    pub idle_crashes: u64,
    pub evictions: u64,
    pub respawns: u64,
    pub has_idle_worker: bool,
    pub consecutive_crashes: u32,
}

#[derive(Debug, Default)]
pub struct RespawnBackoff {
    consecutive_crashes: u32,
    next_allowed_at: Option<Instant>,
    last_delay: Duration,
}

impl RespawnBackoff {
    /// Records an unexpected worker crash and returns the bounded backoff delay armed from `now`.
    pub fn record_crash(&mut self, config: &WarmPoolConfig, now: Instant) -> Duration {
        let cap = config.max_consecutive_crashes.max(1);
        self.consecutive_crashes = self.consecutive_crashes.saturating_add(1).min(cap);
        let shift = self.consecutive_crashes.saturating_sub(1).min(16);
        let multiplier = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        let delay = config
            .initial_respawn_backoff
            .saturating_mul(multiplier)
            .min(config.max_respawn_backoff);
        self.next_allowed_at = if delay.is_zero() {
            None
        } else {
            Some(now + delay)
        };
        self.last_delay = delay;
        delay
    }

    /// Resets crash backoff state after a completed healthy turn.
    pub fn record_success(&mut self) {
        self.consecutive_crashes = 0;
        self.next_allowed_at = None;
        self.last_delay = Duration::ZERO;
    }

    #[must_use]
    pub fn remaining_delay(&self, now: Instant) -> Duration {
        self.next_allowed_at.map_or(Duration::ZERO, |deadline| {
            deadline.saturating_duration_since(now)
        })
    }

    #[must_use]
    pub fn consecutive_crashes(&self) -> u32 {
        self.consecutive_crashes
    }

    #[must_use]
    pub fn last_delay(&self) -> Duration {
        self.last_delay
    }
}

struct IdleEntry {
    worker: WarmWorker,
    idle_since: Instant,
    generation: u64,
}

struct PoolState {
    idle: Option<IdleEntry>,
    /// Number of workers currently taken out of `idle` and undergoing async `graceful_shutdown`.
    retiring_count: usize,
    next_generation: u64,
    closed: bool,
    backoff: RespawnBackoff,
    hits: u64,
    misses: u64,
    idle_crashes: u64,
    evictions: u64,
    respawns: u64,
}

struct WarmPoolInner {
    config: WarmPoolConfig,
    procs: Arc<WorkerProcessRegistry>,
    state: Mutex<PoolState>,
    state_changed: Arc<Notify>,
    retired_notify: Arc<Notify>,
}

/// Keep eviction and shutdown waiting for all retirements, including TTL reaping.
struct RetiringGuard {
    inner: Arc<WarmPoolInner>,
}

impl Drop for RetiringGuard {
    fn drop(&mut self) {
        let done = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state.retiring_count = state.retiring_count.saturating_sub(1);
            state.retiring_count == 0
        };
        if done {
            self.inner.retired_notify.notify_waiters();
        }
    }
}

impl WarmPoolInner {
    fn begin_retirement(self: &Arc<Self>, state: &mut PoolState) -> RetiringGuard {
        state.retiring_count = state.retiring_count.saturating_add(1);
        RetiringGuard {
            inner: Arc::clone(self),
        }
    }
}

async fn retire_worker(inner: Arc<WarmPoolInner>, worker: WarmWorker, _guard: RetiringGuard) {
    worker
        .graceful_shutdown(inner.config.graceful_shutdown_timeout)
        .await;
}

async fn wait_for_retirements(inner: &WarmPoolInner) {
    loop {
        let notified = inner.retired_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let remaining = inner
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retiring_count;
        if remaining == 0 {
            return;
        }
        notified.await;
    }
}

pub struct WarmWorkerPool {
    inner: Arc<WarmPoolInner>,
    reaper: Mutex<Option<JoinHandle<()>>>,
    shutdown_rx: Option<watch::Receiver<bool>>,
}

impl WarmWorkerPool {
    pub(crate) fn new(
        config: WarmPoolConfig,
        procs: Arc<WorkerProcessRegistry>,
        shutdown_rx: Option<watch::Receiver<bool>>,
    ) -> Self {
        Self {
            inner: Arc::new(WarmPoolInner {
                config,
                procs,
                state: Mutex::new(PoolState {
                    idle: None,
                    retiring_count: 0,
                    next_generation: 1,
                    closed: false,
                    backoff: RespawnBackoff::default(),
                    hits: 0,
                    misses: 0,
                    idle_crashes: 0,
                    evictions: 0,
                    respawns: 0,
                }),
                state_changed: Arc::new(Notify::new()),
                retired_notify: Arc::new(Notify::new()),
            }),
            reaper: Mutex::new(None),
            shutdown_rx,
        }
    }

    #[must_use]
    pub fn config(&self) -> &WarmPoolConfig {
        &self.inner.config
    }

    #[must_use]
    pub fn stats(&self) -> WarmPoolStats {
        let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        WarmPoolStats {
            hits: state.hits,
            misses: state.misses,
            idle_crashes: state.idle_crashes,
            evictions: state.evictions,
            respawns: state.respawns,
            has_idle_worker: state.idle.is_some(),
            consecutive_crashes: state.backoff.consecutive_crashes(),
        }
    }

    /// Take a live, unexpired worker matching model and requested acceleration. Retire mismatches.
    pub(crate) async fn checkout(
        &self,
        model_path: &Path,
        requested_acceleration: &str,
    ) -> Option<WarmWorker> {
        let now = Instant::now();
        let taken = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.closed {
                return None;
            }
            let Some(mut entry) = state.idle.take() else {
                state.misses = state.misses.saturating_add(1);
                return None;
            };
            let expired = !self.inner.config.idle_ttl.is_zero()
                && now.saturating_duration_since(entry.idle_since) >= self.inner.config.idle_ttl;
            let alive = entry.worker.is_alive();
            if !alive {
                state.idle_crashes = state.idle_crashes.saturating_add(1);
                state.misses = state.misses.saturating_add(1);
                let delay = state.backoff.record_crash(&self.inner.config, now);
                tracing::warn!(
                    backoff_ms = delay.as_millis() as u64,
                    consecutive_crashes = state.backoff.consecutive_crashes(),
                    "warm speech worker exited unexpectedly while idle"
                );
                None
            } else if expired {
                state.evictions = state.evictions.saturating_add(1);
                state.misses = state.misses.saturating_add(1);
                Some((entry.worker, Some(self.inner.begin_retirement(&mut state))))
            } else if !entry
                .worker
                .key()
                .matches(model_path, requested_acceleration)
            {
                state.misses = state.misses.saturating_add(1);
                Some((entry.worker, Some(self.inner.begin_retirement(&mut state))))
            } else {
                state.hits = state.hits.saturating_add(1);
                Some((entry.worker, None))
            }
        };
        self.inner.state_changed.notify_one();
        match taken {
            Some((worker, None)) => Some(worker),
            Some((stale_worker, Some(guard))) => {
                retire_worker(Arc::clone(&self.inner), stale_worker, guard).await;
                None
            }
            None => None,
        }
    }

    pub(crate) async fn wait_for_respawn_backoff(&self) -> Duration {
        let delay = {
            let state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state.backoff.remaining_delay(Instant::now())
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        delay
    }

    /// Records a worker crash (during idle or while serving) and returns the armed backoff delay.
    pub(crate) fn record_crash(&self) -> Duration {
        let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
        state.respawns = state.respawns.saturating_add(1);
        state
            .backoff
            .record_crash(&self.inner.config, Instant::now())
    }

    /// Check `allow_cache` under the pool lock. Track rejected workers until exit so concurrent
    /// eviction and shutdown wait for them.
    pub(crate) async fn checkin_if(
        &self,
        mut worker: WarmWorker,
        allow_cache: impl FnOnce() -> bool,
    ) {
        if self.inner.config.idle_ttl.is_zero() || !worker.is_alive() {
            let guard = {
                let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
                state.backoff.record_success();
                self.inner.begin_retirement(&mut state)
            };
            retire_worker(Arc::clone(&self.inner), worker, guard).await;
            return;
        }
        let evicted = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state.backoff.record_success();
            if state.closed || state.idle.is_some() || !allow_cache() {
                Some((worker, self.inner.begin_retirement(&mut state)))
            } else {
                let generation = state.next_generation;
                state.next_generation = state.next_generation.saturating_add(1);
                state.idle = Some(IdleEntry {
                    worker,
                    idle_since: Instant::now(),
                    generation,
                });
                None
            }
        };
        if let Some((worker, guard)) = evicted {
            retire_worker(Arc::clone(&self.inner), worker, guard).await;
            return;
        }
        self.ensure_reaper_started();
        self.inner.state_changed.notify_one();
    }

    /// Stop the idle worker and wait for every retirement, including TTL eviction.
    pub async fn evict_idle(&self) {
        let idle = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .idle
                .take()
                .map(|entry| (entry.worker, self.inner.begin_retirement(&mut state)))
        };
        self.inner.state_changed.notify_one();
        if let Some((worker, guard)) = idle {
            retire_worker(Arc::clone(&self.inner), worker, guard).await;
        }
        wait_for_retirements(&self.inner).await;
    }

    /// Permanently close the pool, stop the reaper and idle worker and await all retirements.
    pub async fn shutdown(&self) {
        let idle = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state.closed = true;
            state
                .idle
                .take()
                .map(|entry| (entry.worker, self.inner.begin_retirement(&mut state)))
        };
        self.inner.state_changed.notify_waiters();
        let handle = self.reaper.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(handle) = handle {
            handle.abort();
        }
        if let Some((worker, guard)) = idle {
            retire_worker(Arc::clone(&self.inner), worker, guard).await;
        }
        wait_for_retirements(&self.inner).await;
    }

    /// Terminates every tracked worker process immediately (both active and idle).
    pub fn kill_all(&self) -> usize {
        self.inner.procs.kill_all()
    }

    fn ensure_reaper_started(&self) {
        let mut slot = self.reaper.lock().unwrap_or_else(|p| p.into_inner());
        if slot.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let weak = Arc::downgrade(&self.inner);
        let state_changed = Arc::clone(&self.inner.state_changed);
        let shutdown_rx = self.shutdown_rx.clone();
        *slot = Some(runtime.spawn(run_reaper(weak, state_changed, shutdown_rx)));
    }
}

impl Drop for WarmWorkerPool {
    fn drop(&mut self) {
        if let Some(handle) = self.reaper.lock().unwrap_or_else(|p| p.into_inner()).take() {
            handle.abort();
        }
        let idle = {
            let mut state = self.inner.state.lock().unwrap_or_else(|p| p.into_inner());
            state.closed = true;
            state.idle.take()
        };
        self.inner.state_changed.notify_waiters();
        // WorkerRegistration drops first, killing the group or job before Child's kill_on_drop.
        drop(idle);
    }
}

async fn wait_shutdown(rx: &mut Option<watch::Receiver<bool>>) {
    match rx {
        Some(rx) => {
            let _ = rx.wait_for(|shutting_down| *shutting_down).await;
        }
        None => std::future::pending().await,
    }
}

async fn run_reaper(
    weak: Weak<WarmPoolInner>,
    state_changed: Arc<Notify>,
    mut shutdown_rx: Option<watch::Receiver<bool>>,
) {
    loop {
        let notified = state_changed.notified();
        tokio::pin!(notified);
        // Register before inspecting idle state to avoid missing a notification.
        notified.as_mut().enable();
        let next_expiry = {
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let state = inner.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.closed {
                return;
            }
            state
                .idle
                .as_ref()
                .map(|entry| (entry.idle_since + inner.config.idle_ttl, entry.generation))
        };
        match next_expiry {
            None => {
                tokio::select! {
                    biased;
                    () = wait_shutdown(&mut shutdown_rx) => {
                        if let Some(inner) = weak.upgrade() {
                            shutdown_idle_inner(&inner).await;
                        }
                        return;
                    }
                    () = notified => {}
                }
            }
            Some((deadline, generation)) => {
                let sleep = tokio::time::sleep_until(deadline);
                tokio::select! {
                    biased;
                    () = wait_shutdown(&mut shutdown_rx) => {
                        if let Some(inner) = weak.upgrade() {
                            shutdown_idle_inner(&inner).await;
                        }
                        return;
                    }
                    () = notified => {}
                    () = sleep => {
                        let Some(inner) = weak.upgrade() else {
                            return;
                        };
                        let expired = {
                            let mut state = inner.state.lock().unwrap_or_else(|p| p.into_inner());
                            let matches = state
                                .idle
                                .as_ref()
                                .is_some_and(|entry| entry.generation == generation);
                            if matches {
                                state.evictions = state.evictions.saturating_add(1);
                                state
                                    .idle
                                    .take()
                                    .map(|entry| (entry.worker, inner.begin_retirement(&mut state)))
                            } else {
                                None
                            }
                        };
                        if let Some((worker, guard)) = expired {
                            retire_worker(Arc::clone(&inner), worker, guard).await;
                        }
                    }
                }
            }
        }
    }
}

async fn shutdown_idle_inner(inner: &Arc<WarmPoolInner>) {
    let idle = {
        let mut state = inner.state.lock().unwrap_or_else(|p| p.into_inner());
        state.closed = true;
        state
            .idle
            .take()
            .map(|entry| (entry.worker, inner.begin_retirement(&mut state)))
    };
    if let Some((worker, guard)) = idle {
        retire_worker(Arc::clone(inner), worker, guard).await;
    }
}

#[cfg(test)]
#[path = "warm_pool_tests.rs"]
mod tests;
