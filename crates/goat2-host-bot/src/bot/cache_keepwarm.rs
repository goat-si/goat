//! In-memory prompt-cache lifecycle for one host process (B-13 Part B).
//!
//! Host-core calls [`BotCacheLifecycleManager`] when a bot turn settles and when that thread sees
//! new activity. The manager arms either a keepwarm window (one cache-only ping about every 50
//! minutes) or a single expiry compaction at 90% of the cache lifetime. A keepwarm ping carries
//! zero user text and zero tools and is never appended to the transcript. That request is the
//! port's job. This module only decides when to ask, and stops when the clocks, the cache, the
//! budget or the provider say the window is over.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    CacheKeepWarmState, CacheKeepWarmStatus, CacheKeepWarmStopReason, CacheLifecycleAction,
    ThreadId,
};
use goat2_host_ports::bot::cache_lifecycle::{
    BUSY_RETRY_MS, BotCacheLifecycleHook, CacheLifecyclePort, CachePingUsage, CacheRequestError,
    CacheTtlClass, CacheTurnSettled, DEFAULT_WINDOW_MINUTES, FIRE_AT_TTL_SHARE,
    KEEPWARM_BUDGET_TOKENS_PER_HOUR, MAX_CLOCK_SKEW_MS, MAX_WINDOW_MINUTES, MIN_COMPACT_TOKENS,
    MIN_KEEPWARM_TOKENS, MIN_TTL_MS, PING_AFTER_MS,
};

/// Tokens added to the settled context size when reserving a ping that has not reported usage yet.
/// A cache-only request still has a little room to answer. The figure is an estimate for the
/// shared cap, not a provider parameter.
const KEEPWARM_OUTPUT_ALLOWANCE: u64 = 1_024;

/// Settled keepwarm spend older than this no longer counts against the cap.
const ROLLING_HOUR: Duration = Duration::from_secs(3_600);

/// Wall time the manager reads. Tests supply a clock that follows paused tokio time.
pub trait WallClock: Send + Sync {
    fn now(&self) -> SystemTime;
}

/// The process wall clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemWallClock;

impl WallClock for SystemWallClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// What a settled turn should arm, before any task is spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Ping until `window` after the settle, one request about every 50 minutes.
    Keepwarm { window: Duration },
    /// One compaction `fire_after` after the settle.
    ExpiryCompaction { fire_after: Duration },
}

/// The keepwarm length a caller should use. `None` means the caller has no explicit length, so
/// the result is [`DEFAULT_WINDOW_MINUTES`]. An explicit length is clamped to
/// [`MAX_WINDOW_MINUTES`]. [`plan`] does not treat a missing policy window as this default. A
/// missing window leaves keepwarm off.
pub fn keepwarm_window(minutes: Option<u16>) -> Duration {
    let minutes = minutes
        .unwrap_or(DEFAULT_WINDOW_MINUTES)
        .min(MAX_WINDOW_MINUTES);
    Duration::from_secs(u64::from(minutes) * 60)
}

/// Keepwarm or expiry compaction for one settled turn, or nothing.
///
/// Anything other than a 1-hour subscription is left alone, including a metered 5-minute key.
/// At 200k tokens with compaction enabled and a long enough cache, compaction wins and keepwarm
/// stays off for that idle cycle. Otherwise a context of at least 50k tokens with an explicit
/// window is kept warm.
pub fn plan(settled: &CacheTurnSettled) -> Option<Plan> {
    if settled.ttl_class != CacheTtlClass::OneHourSubscription {
        return None;
    }
    if settled.used_tokens >= MIN_COMPACT_TOKENS
        && settled.policy.expiry_compaction_enabled
        && settled.cache_ttl_ms >= MIN_TTL_MS
    {
        return Some(Plan::ExpiryCompaction {
            fire_after: Duration::from_millis(
                (settled.cache_ttl_ms as f64 * FIRE_AT_TTL_SHARE) as u64,
            ),
        });
    }
    let minutes = settled.policy.keepwarm_window_minutes?;
    if settled.used_tokens >= MIN_KEEPWARM_TOKENS {
        Some(Plan::Keepwarm {
            window: keepwarm_window(Some(minutes)),
        })
    } else {
        None
    }
}

/// The ping refreshed a cache that was already warm. An empty read and write is not warm. It is
/// handled like a busy thread. Equal to 10% written is cold.
pub fn ping_was_warm(usage: &CachePingUsage) -> bool {
    usage.cache_read_tokens > 0
        && (usage.cache_write_tokens as f64) < 0.10 * usage.cache_read_tokens as f64
}

/// Whether a wakeup is still inside the cache's life.
///
/// A wall clock that moved backwards is [`CacheKeepWarmStopReason::ClockRegressionDetected`].
/// A wakeup more than [`MAX_CLOCK_SKEW_MS`] late, or a wall and monotonic gap that large, is
/// [`CacheKeepWarmStopReason::SleepOrClockDriftSkipped`]. A cache whose lifetime has elapsed since
/// the last cached request is [`CacheKeepWarmStopReason::CacheTtlExpired`].
///
/// A monotonic instant that sits before `armed_mono` saturates to a zero elapsed time instead of
/// panicking. The wall comparison still applies.
pub fn wake_check(
    armed_mono: tokio::time::Instant,
    armed_wall: SystemTime,
    delay: Duration,
    now_mono: tokio::time::Instant,
    now_wall: SystemTime,
    last_cached_wall: SystemTime,
    cache_ttl: Duration,
) -> Result<(), CacheKeepWarmStopReason> {
    let skew = Duration::from_millis(MAX_CLOCK_SKEW_MS);
    let wall_elapsed = match now_wall.duration_since(armed_wall) {
        Ok(elapsed) => elapsed,
        Err(_) => return Err(CacheKeepWarmStopReason::ClockRegressionDetected),
    };
    let mono_elapsed = now_mono.saturating_duration_since(armed_mono);
    let late_mono = mono_elapsed.saturating_sub(delay);
    let late_wall = wall_elapsed.saturating_sub(delay);
    if late_mono > skew || late_wall > skew || wall_elapsed.abs_diff(mono_elapsed) > skew {
        return Err(CacheKeepWarmStopReason::SleepOrClockDriftSkipped);
    }
    let since_cached = match now_wall.duration_since(last_cached_wall) {
        Ok(elapsed) => elapsed,
        Err(_) => return Err(CacheKeepWarmStopReason::ClockRegressionDetected),
    };
    if since_cached >= cache_ttl {
        Err(CacheKeepWarmStopReason::CacheTtlExpired)
    } else {
        Ok(())
    }
}

fn rfc3339(time: SystemTime) -> String {
    DateTime::<Utc>::from(time).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn ping_estimate(used_tokens: u64) -> u64 {
    used_tokens.saturating_add(KEEPWARM_OUTPUT_ALLOWANCE)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Spend {
    at: SystemTime,
    tokens: u64,
}

struct KeepwarmBudget {
    cap: u64,
    reserved: u64,
    settled: Vec<Spend>,
}

impl KeepwarmBudget {
    fn new(cap: u64) -> Self {
        Self {
            cap,
            reserved: 0,
            settled: Vec::new(),
        }
    }

    fn prune(&mut self, now: SystemTime) {
        self.settled
            .retain(|spend| match now.duration_since(spend.at) {
                Ok(age) => age < ROLLING_HOUR,
                Err(_) => true,
            });
    }

    fn settled_sum(&self) -> u64 {
        self.settled
            .iter()
            .fold(0u64, |total, spend| total.saturating_add(spend.tokens))
    }

    fn try_reserve(&mut self, estimate: u64, now: SystemTime) -> bool {
        self.prune(now);
        let used = self.settled_sum().saturating_add(self.reserved);
        if used.saturating_add(estimate) > self.cap {
            return false;
        }
        self.reserved = self.reserved.saturating_add(estimate);
        true
    }

    fn commit(&mut self, estimate: u64, actual: u64, now: SystemTime) {
        self.reserved = self.reserved.saturating_sub(estimate);
        if actual > 0 {
            self.settled.push(Spend {
                at: now,
                tokens: actual,
            });
        }
        self.prune(now);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReserveState {
    Held,
    Dispatched,
    Closed,
}

/// Outstanding hold on the shared cap.
///
/// [`BudgetReservation::release`] records nothing because the request never left. [`Drop`] after
/// [`BudgetReservation::mark_dispatched`] records the estimate, including when the task is aborted
/// while the ping is in flight. [`BudgetReservation::settle`] records the provider's total.
struct BudgetReservation {
    shared: Arc<Shared>,
    estimate: u64,
    state: ReserveState,
}

impl BudgetReservation {
    fn try_new(shared: &Arc<Shared>, estimate: u64, now: SystemTime) -> Option<Self> {
        if !lock(&shared.budget).try_reserve(estimate, now) {
            return None;
        }
        Some(Self {
            shared: Arc::clone(shared),
            estimate,
            state: ReserveState::Held,
        })
    }

    fn mark_dispatched(&mut self) {
        if self.state == ReserveState::Held {
            self.state = ReserveState::Dispatched;
        }
    }

    fn settle(mut self, actual: u64) {
        self.close(actual);
    }

    fn release(mut self) {
        self.close(0);
    }

    fn close(&mut self, actual: u64) {
        if self.state == ReserveState::Closed {
            return;
        }
        let now = self.shared.clock.now();
        lock(&self.shared.budget).commit(self.estimate, actual, now);
        self.state = ReserveState::Closed;
    }
}

impl Drop for BudgetReservation {
    fn drop(&mut self) {
        match self.state {
            ReserveState::Closed => {}
            ReserveState::Held => self.close(0),
            ReserveState::Dispatched => {
                let estimate = self.estimate;
                self.close(estimate);
            }
        }
    }
}

struct ThreadSlot {
    generation: u64,
    task: Option<tokio::task::JoinHandle<()>>,
    status: Option<CacheKeepWarmStatus>,
}

impl Default for ThreadSlot {
    fn default() -> Self {
        Self {
            generation: 0,
            task: None,
            status: None,
        }
    }
}

struct Inner {
    port: Option<Arc<dyn CacheLifecyclePort>>,
    threads: HashMap<ThreadId, ThreadSlot>,
    shutdown: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    budget: Mutex<KeepwarmBudget>,
    clock: Arc<dyn WallClock>,
    /// Every generation ever handed out: a slot removed and created again never reuses one, so a
    /// late wakeup of an aborted task can never match a newer job.
    generations: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn fresh_generation(&self) -> u64 {
        self.generations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1
    }
}

#[derive(Clone, Copy)]
enum WorkKind {
    Keepwarm,
    Compact,
}

struct Job {
    thread: ThreadId,
    generation: u64,
    used_tokens: u64,
    cache_ttl: Duration,
    action: CacheLifecycleAction,
    /// Keepwarm only. The instant the window ends and a later ping is not sent.
    window_end: Option<SystemTime>,
    last_cached_wall: SystemTime,
    first_delay: Duration,
    kind: WorkKind,
}

enum Wake {
    Ready,
    Stale,
    Stopped(CacheKeepWarmStopReason),
}

enum Step {
    Stale,
    Stop(CacheKeepWarmStopReason),
    Retry,
    Warm(SystemTime),
    Done,
}

/// Per-host keepwarm and expiry-compaction scheduler.
///
/// One tokio task per thread. A new settle or any activity aborts that task and bumps a
/// generation so a late wakeup exits without touching status. The shared token cap is a rolling
/// hour of settled spend plus outstanding reservations.
pub struct BotCacheLifecycleManager {
    shared: Arc<Shared>,
}

impl BotCacheLifecycleManager {
    /// System wall clock and [`KEEPWARM_BUDGET_TOKENS_PER_HOUR`].
    pub fn new() -> Self {
        Self::with_clock(Arc::new(SystemWallClock), KEEPWARM_BUDGET_TOKENS_PER_HOUR)
    }

    /// `clock` and a per-hour token cap. The cap is the whole host, not one thread.
    pub fn with_clock(clock: Arc<dyn WallClock>, budget_tokens_per_hour: u64) -> Self {
        Self {
            shared: Arc::new(Shared {
                inner: Mutex::new(Inner {
                    port: None,
                    threads: HashMap::new(),
                    shutdown: false,
                }),
                budget: Mutex::new(KeepwarmBudget::new(budget_tokens_per_hour)),
                clock,
                generations: std::sync::atomic::AtomicU64::new(0),
            }),
        }
    }

    #[cfg(test)]
    fn budget_totals(&self) -> (u64, u64) {
        let now = self.shared.clock.now();
        let mut budget = lock(&self.shared.budget);
        budget.prune(now);
        (budget.reserved, budget.settled_sum())
    }

    fn can_arm(&self) -> bool {
        let inner = lock(&self.shared.inner);
        !inner.shutdown && inner.port.is_some()
    }

    /// Drops an armed task and clears an Armed status. A Stopped or Ended status stays so the
    /// card can still show it.
    fn cancel_armed(&self, thread: &ThreadId) {
        let port = {
            let mut inner = lock(&self.shared.inner);
            let armed = {
                let Some(slot) = inner.threads.get_mut(thread) else {
                    return;
                };
                slot.generation = self.shared.fresh_generation();
                if let Some(task) = slot.task.take() {
                    task.abort();
                }
                let armed = matches!(
                    slot.status.as_ref().map(|status| &status.state),
                    Some(CacheKeepWarmState::Armed)
                );
                if armed {
                    slot.status = None;
                }
                armed
            };
            if !armed {
                return;
            }
            inner.threads.remove(thread);
            inner.port.clone()
        };
        if let Some(port) = port {
            port.status_changed(thread);
        }
    }

    fn install(&self, thread: ThreadId, status: CacheKeepWarmStatus, job: Option<Job>) {
        let notify = {
            let mut inner = lock(&self.shared.inner);
            if inner.shutdown || inner.port.is_none() {
                return;
            }
            let generation = {
                let slot = inner.threads.entry(thread.clone()).or_default();
                slot.generation = self.shared.fresh_generation();
                if let Some(task) = slot.task.take() {
                    task.abort();
                }
                let generation = slot.generation;
                let changed = slot.status.as_ref() != Some(&status);
                slot.status = Some(status);
                (generation, changed)
            };
            let (generation, changed) = generation;
            if let Some(mut job) = job {
                job.generation = generation;
                let shared = Arc::clone(&self.shared);
                let handle = tokio::spawn(async move {
                    match job.kind {
                        WorkKind::Keepwarm => run_keepwarm(shared, job).await,
                        WorkKind::Compact => run_compact(shared, job).await,
                    }
                });
                if let Some(slot) = inner.threads.get_mut(&thread) {
                    slot.task = Some(handle);
                }
            }
            if changed { inner.port.clone() } else { None }
        };
        if let Some(port) = notify {
            port.status_changed(&thread);
        }
    }
}

impl BotCacheLifecycleHook for BotCacheLifecycleManager {
    fn start(&self, port: Arc<dyn CacheLifecyclePort>) {
        lock(&self.shared.inner).port = Some(port);
    }

    fn turn_settled(&self, settled: CacheTurnSettled) {
        if !self.can_arm() {
            return;
        }
        let Some(planned) = plan(&settled) else {
            self.cancel_armed(&settled.thread);
            return;
        };
        let now = self.shared.clock.now();
        let cache_ttl = Duration::from_millis(settled.cache_ttl_ms);
        match planned {
            Plan::Keepwarm { window } => {
                let window_end = now.checked_add(window).unwrap_or(now);
                let delay = Duration::from_millis(PING_AFTER_MS);
                let next_at = now.checked_add(delay).unwrap_or(now);
                let action = CacheLifecycleAction::Keepwarm;
                if next_at > window_end {
                    self.install(
                        settled.thread,
                        ended_status(action, 0, Some(window_end)),
                        None,
                    );
                    return;
                }
                let status = armed_status(action.clone(), 0, Some(window_end), next_at);
                let thread = settled.thread.clone();
                self.install(
                    settled.thread,
                    status,
                    Some(Job {
                        thread,
                        generation: 0,
                        used_tokens: settled.used_tokens,
                        cache_ttl,
                        action,
                        window_end: Some(window_end),
                        last_cached_wall: now,
                        first_delay: delay,
                        kind: WorkKind::Keepwarm,
                    }),
                );
            }
            Plan::ExpiryCompaction { fire_after } => {
                let next_at = now.checked_add(fire_after).unwrap_or(now);
                let action = CacheLifecycleAction::ExpiryCompaction;
                let status = armed_status(action.clone(), 0, None, next_at);
                let thread = settled.thread.clone();
                self.install(
                    settled.thread,
                    status,
                    Some(Job {
                        thread,
                        generation: 0,
                        used_tokens: settled.used_tokens,
                        cache_ttl,
                        action,
                        window_end: None,
                        last_cached_wall: now,
                        first_delay: fire_after,
                        kind: WorkKind::Compact,
                    }),
                );
            }
        }
    }

    fn activity(&self, thread: &ThreadId) {
        self.cancel_armed(thread);
    }

    fn forget(&self, thread: &ThreadId) {
        let port = {
            let mut inner = lock(&self.shared.inner);
            let Some(slot) = inner.threads.remove(thread) else {
                return;
            };
            if let Some(task) = slot.task {
                task.abort();
            }
            if slot.status.is_some() {
                inner.port.clone()
            } else {
                None
            }
        };
        if let Some(port) = port {
            port.status_changed(thread);
        }
    }

    fn status(&self, thread: &ThreadId) -> Option<CacheKeepWarmStatus> {
        lock(&self.shared.inner)
            .threads
            .get(thread)
            .and_then(|slot| slot.status.clone())
    }

    fn shutdown(&self) {
        let mut inner = lock(&self.shared.inner);
        inner.shutdown = true;
        for slot in inner.threads.values_mut() {
            slot.generation = self.shared.fresh_generation();
            if let Some(task) = slot.task.take() {
                task.abort();
            }
        }
    }
}

fn armed_status(
    action: CacheLifecycleAction,
    pings_sent: u32,
    window_end: Option<SystemTime>,
    next_at: SystemTime,
) -> CacheKeepWarmStatus {
    CacheKeepWarmStatus {
        state: CacheKeepWarmState::Armed,
        action,
        pings_sent,
        window_ends_at: window_end.map(rfc3339),
        next_at: Some(rfc3339(next_at)),
        stopped_reason: None,
    }
}

fn ended_status(
    action: CacheLifecycleAction,
    pings_sent: u32,
    window_end: Option<SystemTime>,
) -> CacheKeepWarmStatus {
    CacheKeepWarmStatus {
        state: CacheKeepWarmState::Ended,
        action,
        pings_sent,
        window_ends_at: window_end.map(rfc3339),
        next_at: None,
        stopped_reason: None,
    }
}

fn live(shared: &Shared, thread: &ThreadId, generation: u64) -> bool {
    let inner = lock(&shared.inner);
    !inner.shutdown
        && inner
            .threads
            .get(thread)
            .is_some_and(|slot| slot.generation == generation)
}

fn publish(shared: &Shared, thread: &ThreadId, generation: u64, status: CacheKeepWarmStatus) {
    let port = {
        let mut inner = lock(&shared.inner);
        if inner.shutdown {
            return;
        }
        let Some(slot) = inner.threads.get_mut(thread) else {
            return;
        };
        if slot.generation != generation || slot.status.as_ref() == Some(&status) {
            return;
        }
        slot.status = Some(status);
        inner.port.clone()
    };
    if let Some(port) = port {
        port.status_changed(thread);
    }
}

fn publish_state(
    shared: &Shared,
    job: &Job,
    state: CacheKeepWarmState,
    pings_sent: u32,
    next_at: Option<SystemTime>,
    stopped: Option<CacheKeepWarmStopReason>,
) {
    publish(
        shared,
        &job.thread,
        job.generation,
        CacheKeepWarmStatus {
            state,
            action: job.action.clone(),
            pings_sent,
            window_ends_at: job.window_end.map(rfc3339),
            next_at: next_at.map(rfc3339),
            stopped_reason: stopped,
        },
    );
}

async fn sleep_checked(
    shared: &Shared,
    job: &Job,
    delay: Duration,
    last_cached_wall: SystemTime,
) -> Wake {
    if !live(shared, &job.thread, job.generation) {
        return Wake::Stale;
    }
    let armed_mono = tokio::time::Instant::now();
    let armed_wall = shared.clock.now();
    tokio::time::sleep(delay).await;
    if !live(shared, &job.thread, job.generation) {
        return Wake::Stale;
    }
    let now_mono = tokio::time::Instant::now();
    let now_wall = shared.clock.now();
    match wake_check(
        armed_mono,
        armed_wall,
        delay,
        now_mono,
        now_wall,
        last_cached_wall,
        job.cache_ttl,
    ) {
        Ok(()) => Wake::Ready,
        Err(reason) => Wake::Stopped(reason),
    }
}

fn port_of(shared: &Shared) -> Option<Arc<dyn CacheLifecyclePort>> {
    lock(&shared.inner).port.clone()
}

fn settle_failed(reservation: BudgetReservation, dispatched: bool, usage: Option<CachePingUsage>) {
    if let Some(usage) = usage {
        reservation.settle(usage.total());
    } else if dispatched {
        let estimate = reservation.estimate;
        reservation.settle(estimate);
    } else {
        reservation.release();
    }
}

fn usage_is_empty(usage: &CachePingUsage) -> bool {
    usage.cache_read_tokens == 0 && usage.cache_write_tokens == 0
}

async fn keepwarm_once(shared: &Arc<Shared>, job: &Job) -> Step {
    if !live(shared, &job.thread, job.generation) {
        return Step::Stale;
    }
    let Some(port) = port_of(shared) else {
        return Step::Stale;
    };
    let now = shared.clock.now();
    let Some(mut reservation) =
        BudgetReservation::try_new(shared, ping_estimate(job.used_tokens), now)
    else {
        if !live(shared, &job.thread, job.generation) {
            return Step::Stale;
        }
        return Step::Stop(CacheKeepWarmStopReason::BudgetExhausted);
    };
    if !live(shared, &job.thread, job.generation) {
        return Step::Stale;
    }
    reservation.mark_dispatched();
    // Zero user text and zero tools. The port builds that request.
    let result = port.keepwarm_ping(&job.thread).await;
    if !live(shared, &job.thread, job.generation) {
        settle_returned(&mut reservation, &result);
        return Step::Stale;
    }
    match result {
        Ok(usage) => {
            let warm = ping_was_warm(&usage);
            let empty = usage_is_empty(&usage);
            reservation.settle(usage.total());
            if empty {
                Step::Retry
            } else if warm {
                Step::Warm(shared.clock.now())
            } else {
                Step::Stop(CacheKeepWarmStopReason::PingWasCold)
            }
        }
        Err(CacheRequestError::Busy) => {
            reservation.release();
            Step::Retry
        }
        Err(CacheRequestError::Unsupported) => {
            reservation.release();
            Step::Stop(CacheKeepWarmStopReason::EngineUnsupported)
        }
        Err(CacheRequestError::Failed { dispatched, usage }) => {
            settle_failed(reservation, dispatched, usage);
            Step::Stop(CacheKeepWarmStopReason::RequestFailed)
        }
    }
}

fn settle_returned(
    reservation: &mut BudgetReservation,
    result: &Result<CachePingUsage, CacheRequestError>,
) {
    match result {
        Ok(usage) => {
            // settle consumes the reservation. This path only runs when the task is already stale,
            // so close in place and let Drop see Closed.
            reservation.close(usage.total());
        }
        Err(CacheRequestError::Failed {
            usage: Some(usage), ..
        }) => {
            reservation.close(usage.total());
        }
        Err(CacheRequestError::Failed {
            dispatched: true,
            usage: None,
        }) => {
            let estimate = reservation.estimate;
            reservation.close(estimate);
        }
        Err(_) => reservation.close(0),
    }
}

async fn compact_once(shared: &Arc<Shared>, job: &Job) -> Step {
    if !live(shared, &job.thread, job.generation) {
        return Step::Stale;
    }
    let Some(port) = port_of(shared) else {
        return Step::Stale;
    };
    let now = shared.clock.now();
    let Some(mut reservation) =
        BudgetReservation::try_new(shared, ping_estimate(job.used_tokens), now)
    else {
        if !live(shared, &job.thread, job.generation) {
            return Step::Stale;
        }
        return Step::Stop(CacheKeepWarmStopReason::BudgetExhausted);
    };
    if !live(shared, &job.thread, job.generation) {
        return Step::Stale;
    }
    reservation.mark_dispatched();
    let result = port.expiry_compact(&job.thread).await;
    if !live(shared, &job.thread, job.generation) {
        match &result {
            Ok(()) => {
                let estimate = reservation.estimate;
                reservation.close(estimate);
            }
            Err(CacheRequestError::Failed {
                usage: Some(usage), ..
            }) => {
                reservation.close(usage.total());
            }
            Err(CacheRequestError::Failed {
                dispatched: true,
                usage: None,
            }) => {
                let estimate = reservation.estimate;
                reservation.close(estimate);
            }
            Err(_) => reservation.close(0),
        }
        return Step::Stale;
    }
    match result {
        Ok(()) => {
            // Compaction reports no usage: the dispatched request is charged its estimate.
            let estimate = reservation.estimate;
            reservation.settle(estimate);
            Step::Done
        }
        Err(CacheRequestError::Busy) => {
            reservation.release();
            Step::Retry
        }
        Err(CacheRequestError::Unsupported) => {
            reservation.release();
            Step::Stop(CacheKeepWarmStopReason::EngineUnsupported)
        }
        Err(CacheRequestError::Failed { dispatched, usage }) => {
            settle_failed(reservation, dispatched, usage);
            Step::Stop(CacheKeepWarmStopReason::RequestFailed)
        }
    }
}

async fn run_keepwarm(shared: Arc<Shared>, job: Job) {
    let mut delay = job.first_delay;
    let mut last_cached = job.last_cached_wall;
    let mut pings_sent = 0u32;
    let mut retrying = false;
    loop {
        match sleep_checked(&shared, &job, delay, last_cached).await {
            Wake::Stale => return,
            Wake::Stopped(reason) => {
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Stopped,
                    pings_sent,
                    None,
                    Some(reason),
                );
                return;
            }
            Wake::Ready => {}
        }
        match keepwarm_once(&shared, &job).await {
            Step::Stale | Step::Done => return,
            Step::Stop(reason) => {
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Stopped,
                    pings_sent,
                    None,
                    Some(reason),
                );
                return;
            }
            Step::Retry => {
                if retrying {
                    publish_state(
                        &shared,
                        &job,
                        CacheKeepWarmState::Stopped,
                        pings_sent,
                        None,
                        Some(CacheKeepWarmStopReason::BusyRetryExhausted),
                    );
                    return;
                }
                retrying = true;
                delay = Duration::from_millis(BUSY_RETRY_MS);
                let next_at = shared
                    .clock
                    .now()
                    .checked_add(delay)
                    .unwrap_or_else(|| shared.clock.now());
                // The retry never runs past the window.
                if job.window_end.is_some_and(|end| next_at > end) {
                    publish_state(
                        &shared,
                        &job,
                        CacheKeepWarmState::Ended,
                        pings_sent,
                        None,
                        None,
                    );
                    return;
                }
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Armed,
                    pings_sent,
                    Some(next_at),
                    None,
                );
            }
            Step::Warm(at) => {
                pings_sent = pings_sent.saturating_add(1);
                last_cached = at;
                retrying = false;
                delay = Duration::from_millis(PING_AFTER_MS);
                let next_at = last_cached.checked_add(delay).unwrap_or(last_cached);
                let past_window = job.window_end.is_some_and(|end| next_at > end);
                if past_window {
                    publish_state(
                        &shared,
                        &job,
                        CacheKeepWarmState::Ended,
                        pings_sent,
                        None,
                        None,
                    );
                    return;
                }
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Armed,
                    pings_sent,
                    Some(next_at),
                    None,
                );
            }
        }
    }
}

async fn run_compact(shared: Arc<Shared>, job: Job) {
    let mut delay = job.first_delay;
    let last_cached = job.last_cached_wall;
    let mut retrying = false;
    loop {
        match sleep_checked(&shared, &job, delay, last_cached).await {
            Wake::Stale => return,
            Wake::Stopped(reason) => {
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Stopped,
                    0,
                    None,
                    Some(reason),
                );
                return;
            }
            Wake::Ready => {}
        }
        match compact_once(&shared, &job).await {
            Step::Stale | Step::Warm(_) => return,
            Step::Done => {
                publish_state(&shared, &job, CacheKeepWarmState::Ended, 0, None, None);
                return;
            }
            Step::Stop(reason) => {
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Stopped,
                    0,
                    None,
                    Some(reason),
                );
                return;
            }
            Step::Retry => {
                if retrying {
                    publish_state(
                        &shared,
                        &job,
                        CacheKeepWarmState::Stopped,
                        0,
                        None,
                        Some(CacheKeepWarmStopReason::BusyRetryExhausted),
                    );
                    return;
                }
                retrying = true;
                delay = Duration::from_millis(BUSY_RETRY_MS);
                let next_at = shared
                    .clock
                    .now()
                    .checked_add(delay)
                    .unwrap_or_else(|| shared.clock.now());
                publish_state(
                    &shared,
                    &job,
                    CacheKeepWarmState::Armed,
                    0,
                    Some(next_at),
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "cache_keepwarm_tests.rs"]
mod tests;
