//! Deterministic lifecycle tests. Time moves only through `tokio::time::advance` on a paused
//! runtime, and the wall clock is a fake that follows that time plus an adjustable skew.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use goat2_contracts::{
    BotCachePolicyConfig, CacheKeepWarmState, CacheKeepWarmStatus, CacheKeepWarmStopReason,
    CacheLifecycleAction, ProviderInstanceId, ThreadId,
};
use goat2_host_ports::bot::cache_lifecycle::{
    BUSY_RETRY_MS, BotCacheLifecycleHook, CACHE_TTL_MS, CacheLifecyclePort, CachePingUsage,
    CacheRequestError, CacheTtlClass, CacheTurnSettled, DEFAULT_WINDOW_MINUTES,
    KEEPWARM_BUDGET_TOKENS_PER_HOUR, MAX_CLOCK_SKEW_MS, MAX_WINDOW_MINUTES, MIN_COMPACT_TOKENS,
    MIN_KEEPWARM_TOKENS, MIN_TTL_MS, PING_AFTER_MS,
};
use tokio::sync::Notify;

use super::{
    BotCacheLifecycleManager, KEEPWARM_OUTPUT_ALLOWANCE, KeepwarmBudget, Plan, ROLLING_HOUR,
    WallClock, keepwarm_window, ping_was_warm, plan, wake_check,
};
const PING: Duration = Duration::from_millis(PING_AFTER_MS);
const BUSY: Duration = Duration::from_millis(BUSY_RETRY_MS);
const HOUR: Duration = Duration::from_millis(CACHE_TTL_MS);

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

fn warm(read: u64) -> CachePingUsage {
    CachePingUsage {
        cache_read_tokens: read,
        cache_write_tokens: 0,
        input_tokens: 0,
        output_tokens: 0,
    }
}

fn cold() -> CachePingUsage {
    CachePingUsage {
        cache_read_tokens: 100,
        cache_write_tokens: 50,
        input_tokens: 0,
        output_tokens: 0,
    }
}

fn turn(
    thread: &str,
    class: CacheTtlClass,
    tokens: u64,
    window: Option<u16>,
    compact: bool,
    ttl_ms: u64,
) -> CacheTurnSettled {
    CacheTurnSettled {
        thread: ThreadId::new(thread),
        provider_instance_id: ProviderInstanceId::new("codex"),
        ttl_class: class,
        cache_ttl_ms: ttl_ms,
        used_tokens: tokens,
        policy: BotCachePolicyConfig {
            keepwarm_window_minutes: window,
            expiry_compaction_enabled: compact,
        },
    }
}

fn sub(tokens: u64, window: Option<u16>, compact: bool) -> CacheTurnSettled {
    turn(
        "t",
        CacheTtlClass::OneHourSubscription,
        tokens,
        window,
        compact,
        CACHE_TTL_MS,
    )
}

fn stamp(time: &str) -> SystemTime {
    SystemTime::from(chrono::DateTime::parse_from_rfc3339(time).unwrap())
}

struct FakeWallClock {
    origin_mono: tokio::time::Instant,
    origin_wall: SystemTime,
    skew_ms: Mutex<i64>,
}

impl FakeWallClock {
    fn new() -> Self {
        Self {
            origin_mono: tokio::time::Instant::now(),
            origin_wall: SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600),
            skew_ms: Mutex::new(0),
        }
    }

    fn jump_ms(&self, delta: i64) {
        *self.skew_ms.lock().unwrap() += delta;
    }
}

impl WallClock for FakeWallClock {
    fn now(&self) -> SystemTime {
        let elapsed = tokio::time::Instant::now().saturating_duration_since(self.origin_mono);
        let skew = *self.skew_ms.lock().unwrap();
        let base = self
            .origin_wall
            .checked_add(elapsed)
            .unwrap_or(self.origin_wall);
        if skew >= 0 {
            base.checked_add(Duration::from_millis(skew as u64))
                .unwrap_or(base)
        } else {
            base.checked_sub(Duration::from_millis(skew.unsigned_abs()))
                .unwrap_or(SystemTime::UNIX_EPOCH)
        }
    }
}

struct FakePort {
    pings: Mutex<Vec<ThreadId>>,
    compacts: Mutex<Vec<ThreadId>>,
    ping_script: Mutex<VecDeque<Result<CachePingUsage, CacheRequestError>>>,
    compact_script: Mutex<VecDeque<Result<(), CacheRequestError>>>,
    hold: Mutex<Option<Arc<Notify>>>,
    gate: Mutex<Option<Arc<Notify>>>,
    holding: AtomicBool,
    notes: Mutex<Vec<ThreadId>>,
}

impl FakePort {
    fn new() -> Self {
        Self {
            pings: Mutex::new(Vec::new()),
            compacts: Mutex::new(Vec::new()),
            ping_script: Mutex::new(VecDeque::new()),
            compact_script: Mutex::new(VecDeque::new()),
            hold: Mutex::new(None),
            gate: Mutex::new(None),
            holding: AtomicBool::new(false),
            notes: Mutex::new(Vec::new()),
        }
    }

    fn push_ping(&self, result: Result<CachePingUsage, CacheRequestError>) {
        self.ping_script.lock().unwrap().push_back(result);
    }

    fn push_compact(&self, result: Result<(), CacheRequestError>) {
        self.compact_script.lock().unwrap().push_back(result);
    }

    fn hold_next(&self) {
        let gate = Arc::new(Notify::new());
        *self.hold.lock().unwrap() = Some(Arc::clone(&gate));
        *self.gate.lock().unwrap() = Some(gate);
    }

    fn release(&self) {
        if let Some(gate) = self.gate.lock().unwrap().clone() {
            gate.notify_one();
        }
    }

    fn holding(&self) -> bool {
        self.holding.load(Ordering::SeqCst)
    }

    fn ping_count(&self) -> usize {
        self.pings.lock().unwrap().len()
    }

    fn compact_count(&self) -> usize {
        self.compacts.lock().unwrap().len()
    }

    fn note_count(&self) -> usize {
        self.notes.lock().unwrap().len()
    }
}

#[async_trait]
impl CacheLifecyclePort for FakePort {
    async fn keepwarm_ping(&self, thread: &ThreadId) -> Result<CachePingUsage, CacheRequestError> {
        self.pings.lock().unwrap().push(thread.clone());
        let gate = self.hold.lock().unwrap().take();
        if let Some(gate) = gate {
            self.holding.store(true, Ordering::SeqCst);
            gate.notified().await;
            self.holding.store(false, Ordering::SeqCst);
        }
        self.ping_script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(CacheRequestError::Failed {
                dispatched: false,
                usage: None,
            }))
    }

    async fn expiry_compact(&self, thread: &ThreadId) -> Result<(), CacheRequestError> {
        self.compacts.lock().unwrap().push(thread.clone());
        let gate = self.hold.lock().unwrap().take();
        if let Some(gate) = gate {
            self.holding.store(true, Ordering::SeqCst);
            gate.notified().await;
            self.holding.store(false, Ordering::SeqCst);
        }
        self.compact_script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(CacheRequestError::Failed {
                dispatched: false,
                usage: None,
            }))
    }

    fn status_changed(&self, thread: &ThreadId) {
        self.notes.lock().unwrap().push(thread.clone());
    }
}

struct Env {
    manager: BotCacheLifecycleManager,
    port: Arc<FakePort>,
    clock: Arc<FakeWallClock>,
}

fn env(cap: u64) -> Env {
    let clock = Arc::new(FakeWallClock::new());
    let port = Arc::new(FakePort::new());
    let manager = BotCacheLifecycleManager::with_clock(clock.clone() as Arc<dyn WallClock>, cap);
    manager.start(port.clone() as Arc<dyn CacheLifecyclePort>);
    Env {
        manager,
        port,
        clock,
    }
}

fn wide() -> Env {
    env(KEEPWARM_BUDGET_TOKENS_PER_HOUR)
}

async fn settle() {
    for _ in 0..64 {
        tokio::task::yield_now().await;
    }
}

async fn elapse(step: Duration) {
    tokio::time::advance(step).await;
    settle().await;
}

fn status_of(env: &Env) -> Option<CacheKeepWarmStatus> {
    env.manager.status(&ThreadId::new("t"))
}

fn arm_keepwarm(env: &Env, tokens: u64, window: u16) {
    env.manager.turn_settled(sub(tokens, Some(window), false));
}

#[test]
fn plan_rules_metered_unknown_thresholds_and_window_clamp() {
    assert!(
        plan(&turn(
            "m",
            CacheTtlClass::FiveMinuteMetered,
            u64::MAX,
            Some(180),
            true,
            CACHE_TTL_MS,
        ))
        .is_none()
    );
    assert!(
        plan(&turn(
            "u",
            CacheTtlClass::Unknown,
            MIN_COMPACT_TOKENS,
            Some(180),
            true,
            CACHE_TTL_MS,
        ))
        .is_none()
    );
    assert!(plan(&sub(MIN_KEEPWARM_TOKENS - 1, Some(180), false)).is_none());
    assert!(plan(&sub(MIN_KEEPWARM_TOKENS, None, false)).is_none());
    assert_eq!(
        plan(&sub(MIN_KEEPWARM_TOKENS, Some(180), false)),
        Some(Plan::Keepwarm {
            window: Duration::from_secs(180 * 60),
        })
    );
    assert_eq!(
        plan(&sub(MIN_COMPACT_TOKENS - 1, Some(90), true)),
        Some(Plan::Keepwarm {
            window: Duration::from_secs(90 * 60),
        })
    );
    assert_eq!(
        plan(&sub(MIN_COMPACT_TOKENS, Some(180), true)),
        Some(Plan::ExpiryCompaction {
            fire_after: Duration::from_secs(54 * 60),
        })
    );
    assert_eq!(
        plan(&sub(MIN_COMPACT_TOKENS, None, true)),
        Some(Plan::ExpiryCompaction {
            fire_after: Duration::from_secs(54 * 60),
        })
    );
    assert_eq!(
        plan(&sub(MIN_COMPACT_TOKENS, Some(180), false)),
        Some(Plan::Keepwarm {
            window: Duration::from_secs(180 * 60),
        })
    );
    let short_ttl = turn(
        "t",
        CacheTtlClass::OneHourSubscription,
        MIN_COMPACT_TOKENS,
        Some(180),
        true,
        MIN_TTL_MS - 1,
    );
    assert_eq!(
        plan(&short_ttl),
        Some(Plan::Keepwarm {
            window: Duration::from_secs(180 * 60),
        })
    );
    assert_eq!(
        plan(&sub(
            MIN_KEEPWARM_TOKENS,
            Some(MAX_WINDOW_MINUTES + 50),
            false
        )),
        Some(Plan::Keepwarm {
            window: Duration::from_secs(u64::from(MAX_WINDOW_MINUTES) * 60),
        })
    );
    assert_eq!(
        keepwarm_window(None),
        Duration::from_secs(u64::from(DEFAULT_WINDOW_MINUTES) * 60)
    );
    assert_eq!(keepwarm_window(Some(15)), Duration::from_secs(15 * 60));
    assert!(plan(&sub(0, Some(180), false)).is_none());
}

#[test]
fn ping_was_warm_treats_ten_percent_as_cold_and_empty_as_not_warm() {
    assert!(ping_was_warm(&warm(1)));
    assert!(ping_was_warm(&CachePingUsage {
        cache_read_tokens: 1_000,
        cache_write_tokens: 99,
        input_tokens: 0,
        output_tokens: 0,
    }));
    assert!(!ping_was_warm(&CachePingUsage {
        cache_read_tokens: 1_000,
        cache_write_tokens: 100,
        input_tokens: 0,
        output_tokens: 0,
    }));
    assert!(!ping_was_warm(&CachePingUsage::default()));
    assert!(!ping_was_warm(&CachePingUsage {
        cache_read_tokens: 0,
        cache_write_tokens: 1,
        input_tokens: 0,
        output_tokens: 0,
    }));
}

#[test]
fn wake_check_table_covers_skew_regression_and_ttl() {
    let armed_mono = tokio::time::Instant::now();
    let armed_wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let delay = Duration::from_secs(50 * 60);
    let ttl = HOUR;
    // `age` is how long the cache has lived at the wakeup, not how old it was when the sleep was armed.
    let check = |mono_extra: Duration, wall_extra: Duration, age: Duration| {
        let now_wall = armed_wall + wall_extra;
        wake_check(
            armed_mono,
            armed_wall,
            delay,
            armed_mono + mono_extra,
            now_wall,
            now_wall.checked_sub(age).unwrap_or(armed_wall),
            ttl,
        )
    };
    assert_eq!(check(delay, delay, delay), Ok(()));
    let skew = ms(MAX_CLOCK_SKEW_MS);
    assert_eq!(check(delay + skew, delay + skew, delay + skew), Ok(()));
    assert_eq!(
        check(delay + skew + ms(1), delay + skew, delay),
        Err(CacheKeepWarmStopReason::SleepOrClockDriftSkipped)
    );
    assert_eq!(
        check(delay, delay + skew + ms(1), delay),
        Err(CacheKeepWarmStopReason::SleepOrClockDriftSkipped)
    );
    // Woke early on the monotonic clock and late on the wall, neither side more than a minute
    // past the delay, but the two clocks disagree by more than a minute.
    assert_eq!(
        check(ms(10_000), ms(80_000), ms(10_000)),
        Err(CacheKeepWarmStopReason::SleepOrClockDriftSkipped)
    );
    assert_eq!(
        wake_check(
            armed_mono,
            armed_wall,
            delay,
            armed_mono + delay,
            armed_wall - ms(1),
            armed_wall,
            ttl,
        ),
        Err(CacheKeepWarmStopReason::ClockRegressionDetected)
    );
    assert_eq!(
        wake_check(
            armed_mono,
            armed_wall,
            delay,
            armed_mono + delay,
            armed_wall + delay,
            armed_wall + delay + ms(1),
            ttl,
        ),
        Err(CacheKeepWarmStopReason::ClockRegressionDetected)
    );
    assert_eq!(
        check(delay, delay, ttl),
        Err(CacheKeepWarmStopReason::CacheTtlExpired)
    );
    assert_eq!(check(delay, delay, ttl - ms(1)), Ok(()));
    // Drift is decided before the cache lifetime, so a late wakeup does not report expiry.
    assert_eq!(
        check(delay + skew + ms(1), delay + skew + ms(1), ttl),
        Err(CacheKeepWarmStopReason::SleepOrClockDriftSkipped)
    );
}

#[test]
fn rolling_budget_releases_holds_and_ages_out_at_one_hour() {
    let mut budget = KeepwarmBudget::new(100);
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(50_000);
    assert!(budget.try_reserve(40, t0));
    budget.commit(40, 0, t0);
    assert_eq!(budget.reserved, 0);
    assert_eq!(budget.settled_sum(), 0);
    assert!(budget.try_reserve(40, t0));
    budget.commit(40, 40, t0);
    assert!(!budget.try_reserve(70, t0));
    assert!(budget.try_reserve(60, t0));
    assert!(!budget.try_reserve(1, t0));
    budget.commit(60, 60, t0 + Duration::from_secs(30 * 60));
    let almost = t0 + ROLLING_HOUR - ms(1);
    assert!(!budget.try_reserve(1, almost));
    let hour = t0 + ROLLING_HOUR;
    assert!(budget.try_reserve(40, hour));
    assert!(!budget.try_reserve(1, hour));
}

#[tokio::test(start_paused = true)]
async fn first_ping_is_at_50m_and_absent_one_second_earlier() {
    let env = wide();
    let t0 = env.clock.now();
    env.port.push_ping(Ok(warm(1_000)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    let armed = status_of(&env).unwrap();
    assert_eq!(armed.state, CacheKeepWarmState::Armed);
    assert_eq!(armed.action, CacheLifecycleAction::Keepwarm);
    assert_eq!(armed.pings_sent, 0);
    assert!(armed.stopped_reason.is_none());
    let next = armed.next_at.unwrap();
    assert!(next.ends_with('Z'));
    assert_eq!(stamp(&next), t0 + PING);
    assert_eq!(
        stamp(&armed.window_ends_at.unwrap()),
        t0 + Duration::from_secs(180 * 60)
    );
    settle().await;
    elapse(PING - ms(1_000)).await;
    assert_eq!(env.port.ping_count(), 0);
    assert_eq!(status_of(&env).unwrap().pings_sent, 0);
    elapse(ms(1_000)).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(env.port.compact_count(), 0);
    let after = status_of(&env).unwrap();
    assert_eq!(after.state, CacheKeepWarmState::Armed);
    assert_eq!(after.pings_sent, 1);
    assert_eq!(stamp(&after.next_at.unwrap()), t0 + PING + PING);
    assert_eq!(env.manager.budget_totals(), (0, 1_000));
}

#[tokio::test(start_paused = true)]
async fn warm_pings_repeat_every_50m_and_end_after_three_in_a_3h_window() {
    let env = wide();
    for _ in 0..4 {
        env.port.push_ping(Ok(warm(1_000)));
    }
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    for expected in 1..=3 {
        elapse(PING).await;
        assert_eq!(env.port.ping_count(), expected);
    }
    let ended = status_of(&env).unwrap();
    assert_eq!(ended.state, CacheKeepWarmState::Ended);
    assert_eq!(ended.pings_sent, 3);
    assert!(ended.next_at.is_none());
    assert!(ended.stopped_reason.is_none());
    assert!(ended.window_ends_at.is_some());
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 3);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Ended);
}

#[tokio::test(start_paused = true)]
async fn a_50m_window_pings_once_then_ends() {
    let env = wide();
    env.port.push_ping(Ok(warm(10)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 50);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Armed);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Ended);
    assert_eq!(status_of(&env).unwrap().pings_sent, 1);
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_window_shorter_than_50m_ends_without_a_ping() {
    let env = wide();
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 49);
    let ended = status_of(&env).unwrap();
    assert_eq!(ended.state, CacheKeepWarmState::Ended);
    assert_eq!(ended.pings_sent, 0);
    assert_eq!(env.port.note_count(), 1);
    elapse(HOUR * 2).await;
    assert_eq!(env.port.ping_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_cold_ping_stops_the_window() {
    let env = wide();
    env.port.push_ping(Ok(cold()));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    let stopped = status_of(&env).unwrap();
    assert_eq!(stopped.state, CacheKeepWarmState::Stopped);
    assert_eq!(
        stopped.stopped_reason,
        Some(CacheKeepWarmStopReason::PingWasCold)
    );
    assert_eq!(stopped.pings_sent, 0);
    assert!(stopped.next_at.is_none());
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn busy_then_a_warm_ping_retries_once_after_60s() {
    let env = wide();
    env.port.push_ping(Err(CacheRequestError::Busy));
    env.port.push_ping(Ok(warm(1_000)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(status_of(&env).unwrap().pings_sent, 0);
    elapse(BUSY - ms(1)).await;
    assert_eq!(env.port.ping_count(), 1);
    elapse(ms(1)).await;
    assert_eq!(env.port.ping_count(), 2);
    let armed = status_of(&env).unwrap();
    assert_eq!(armed.state, CacheKeepWarmState::Armed);
    assert_eq!(armed.pings_sent, 1);
    assert_eq!(env.manager.budget_totals(), (0, 1_000));
}

#[tokio::test(start_paused = true)]
async fn busy_twice_stops_with_retry_exhausted() {
    let env = wide();
    env.port.push_ping(Err(CacheRequestError::Busy));
    env.port.push_ping(Err(CacheRequestError::Busy));
    env.port.push_ping(Ok(warm(1_000)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    elapse(BUSY).await;
    assert_eq!(env.port.ping_count(), 2);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::BusyRetryExhausted)
    );
    elapse(BUSY + PING).await;
    assert_eq!(env.port.ping_count(), 2);
}

#[tokio::test(start_paused = true)]
async fn empty_usage_is_retried_like_busy_and_twice_stops() {
    let env = wide();
    env.port.push_ping(Ok(CachePingUsage::default()));
    env.port.push_ping(Ok(warm(40)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    elapse(BUSY - ms(1)).await;
    assert_eq!(env.port.ping_count(), 1);
    elapse(ms(1)).await;
    assert_eq!(env.port.ping_count(), 2);
    assert_eq!(status_of(&env).unwrap().pings_sent, 1);

    let env = wide();
    env.port.push_ping(Ok(CachePingUsage::default()));
    env.port.push_ping(Ok(CachePingUsage {
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        input_tokens: 5,
        output_tokens: 0,
    }));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    elapse(BUSY).await;
    assert_eq!(env.port.ping_count(), 2);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::BusyRetryExhausted)
    );
}

#[tokio::test(start_paused = true)]
async fn unsupported_and_failed_stop_and_failed_settles_the_budget() {
    let env = wide();
    env.port.push_ping(Err(CacheRequestError::Unsupported));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::EngineUnsupported)
    );
    assert_eq!(env.manager.budget_totals(), (0, 0));
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);

    let estimate = MIN_KEEPWARM_TOKENS + KEEPWARM_OUTPUT_ALLOWANCE;
    let undispatched = wide();
    undispatched.port.push_ping(Err(CacheRequestError::Failed {
        dispatched: false,
        usage: None,
    }));
    arm_keepwarm(&undispatched, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(
        status_of(&undispatched).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::RequestFailed)
    );
    assert_eq!(undispatched.manager.budget_totals(), (0, 0));

    let dispatched = wide();
    dispatched.port.push_ping(Err(CacheRequestError::Failed {
        dispatched: true,
        usage: None,
    }));
    arm_keepwarm(&dispatched, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(
        status_of(&dispatched).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::RequestFailed)
    );
    assert_eq!(dispatched.manager.budget_totals(), (0, estimate));

    let reported = wide();
    reported.port.push_ping(Err(CacheRequestError::Failed {
        dispatched: true,
        usage: Some(warm(12_345)),
    }));
    arm_keepwarm(&reported, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(reported.manager.budget_totals(), (0, 12_345));

    let reported_idle = wide();
    reported_idle.port.push_ping(Err(CacheRequestError::Failed {
        dispatched: false,
        usage: Some(warm(77)),
    }));
    arm_keepwarm(&reported_idle, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(reported_idle.manager.budget_totals(), (0, 77));
}

#[tokio::test(start_paused = true)]
async fn activity_before_50m_sends_nothing_and_clears_armed_status() {
    let env = wide();
    env.port.push_ping(Ok(warm(1)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    assert_eq!(env.port.note_count(), 1);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Armed);
    env.manager.activity(&ThreadId::new("t"));
    assert!(status_of(&env).is_none());
    assert_eq!(env.port.note_count(), 2);
    elapse(PING + HOUR).await;
    assert_eq!(env.port.ping_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn activity_during_an_in_flight_ping_settles_the_estimate() {
    let env = wide();
    let estimate = MIN_KEEPWARM_TOKENS + KEEPWARM_OUTPUT_ALLOWANCE;
    env.port.hold_next();
    env.port.push_ping(Ok(warm(1_000)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    for _ in 0..40 {
        if env.port.holding() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(env.port.holding(), "the ping should be parked in the port");
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(env.manager.budget_totals(), (estimate, 0));
    env.manager.activity(&ThreadId::new("t"));
    let mut settled_estimate = false;
    for _ in 0..40 {
        tokio::task::yield_now().await;
        if env.manager.budget_totals() == (0, estimate) {
            settled_estimate = true;
            break;
        }
    }
    assert!(
        settled_estimate,
        "abort should record the estimate, not zero"
    );
    assert!(status_of(&env).is_none());
    env.port.release();
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_second_settle_replaces_the_first_task() {
    let env = wide();
    env.port.push_ping(Ok(warm(10)));
    env.port.push_ping(Ok(warm(10)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(Duration::from_secs(10 * 60)).await;
    assert_eq!(env.port.ping_count(), 0);
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(Duration::from_secs(40 * 60)).await;
    assert_eq!(env.port.ping_count(), 0, "the first schedule must not ping");
    elapse(Duration::from_secs(10 * 60)).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(status_of(&env).unwrap().pings_sent, 1);
}

#[tokio::test(start_paused = true)]
async fn wall_clock_backwards_stops_before_a_ping() {
    let env = wide();
    env.port.push_ping(Ok(warm(10)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    env.clock.jump_ms(-((PING_AFTER_MS as i64) + 5_000));
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 0);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::ClockRegressionDetected)
    );
}

#[tokio::test(start_paused = true)]
async fn wall_jump_past_60s_skips_and_exactly_60s_still_pings() {
    let early = wide();
    early.port.push_ping(Ok(warm(10)));
    arm_keepwarm(&early, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    early.clock.jump_ms(MAX_CLOCK_SKEW_MS as i64);
    elapse(PING).await;
    assert_eq!(early.port.ping_count(), 1);
    assert_eq!(status_of(&early).unwrap().state, CacheKeepWarmState::Armed);

    let late = wide();
    late.port.push_ping(Ok(warm(10)));
    arm_keepwarm(&late, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    late.clock.jump_ms(MAX_CLOCK_SKEW_MS as i64 + 1);
    elapse(PING).await;
    assert_eq!(late.port.ping_count(), 0);
    assert_eq!(
        status_of(&late).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::SleepOrClockDriftSkipped)
    );
}

#[tokio::test(start_paused = true)]
async fn compaction_fires_once_at_54m_and_not_again() {
    let env = wide();
    let t0 = env.clock.now();
    env.port.push_compact(Ok(()));
    env.port.push_compact(Ok(()));
    env.manager
        .turn_settled(sub(MIN_COMPACT_TOKENS, Some(180), true));
    let armed = status_of(&env).unwrap();
    assert_eq!(armed.action, CacheLifecycleAction::ExpiryCompaction);
    assert!(armed.window_ends_at.is_none());
    assert_eq!(
        stamp(&armed.next_at.unwrap()),
        t0 + Duration::from_secs(54 * 60)
    );
    settle().await;
    elapse(Duration::from_secs(54 * 60) - ms(1_000)).await;
    assert_eq!(env.port.compact_count(), 0);
    assert_eq!(env.port.ping_count(), 0);
    elapse(ms(1_000)).await;
    assert_eq!(env.port.compact_count(), 1);
    assert_eq!(env.port.ping_count(), 0);
    let ended = status_of(&env).unwrap();
    assert_eq!(ended.state, CacheKeepWarmState::Ended);
    assert_eq!(ended.pings_sent, 0);
    assert!(ended.next_at.is_none());
    // Compaction reports no usage: the dispatched request is charged its estimate, never 0.
    assert_eq!(env.manager.budget_totals(), (0, 201_024));
    elapse(HOUR * 2).await;
    assert_eq!(env.port.compact_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn compaction_busy_retries_once() {
    let env = wide();
    env.port.push_compact(Err(CacheRequestError::Busy));
    env.port.push_compact(Ok(()));
    env.manager
        .turn_settled(sub(MIN_COMPACT_TOKENS, None, true));
    settle().await;
    elapse(Duration::from_secs(54 * 60)).await;
    assert_eq!(env.port.compact_count(), 1);
    elapse(BUSY).await;
    assert_eq!(env.port.compact_count(), 2);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Ended);
    elapse(HOUR).await;
    assert_eq!(env.port.compact_count(), 2);

    let exhausted = wide();
    exhausted.port.push_compact(Err(CacheRequestError::Busy));
    exhausted.port.push_compact(Err(CacheRequestError::Busy));
    exhausted
        .manager
        .turn_settled(sub(MIN_COMPACT_TOKENS, None, true));
    settle().await;
    elapse(Duration::from_secs(54 * 60)).await;
    assert_eq!(exhausted.port.compact_count(), 1);
    elapse(BUSY).await;
    assert_eq!(exhausted.port.compact_count(), 2);
    assert_eq!(
        status_of(&exhausted).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::BusyRetryExhausted)
    );
}

#[tokio::test(start_paused = true)]
async fn large_context_without_compaction_keepwarms() {
    let env = wide();
    env.port.push_ping(Ok(warm(8)));
    env.manager
        .turn_settled(sub(MIN_COMPACT_TOKENS, Some(180), false));
    assert_eq!(
        status_of(&env).unwrap().action,
        CacheLifecycleAction::Keepwarm
    );
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(env.port.compact_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn metered_and_unknown_classes_never_ping() {
    for class in [CacheTtlClass::FiveMinuteMetered, CacheTtlClass::Unknown] {
        let env = wide();
        env.port.push_ping(Ok(warm(1)));
        env.manager.turn_settled(turn(
            "t",
            class,
            MIN_COMPACT_TOKENS,
            Some(180),
            true,
            5 * 60_000,
        ));
        assert!(status_of(&env).is_none());
        settle().await;
        elapse(HOUR * 2).await;
        assert_eq!(env.port.ping_count(), 0);
        assert_eq!(env.port.compact_count(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn budget_cap_stops_and_a_rolled_hour_lets_a_new_window_ping() {
    let estimate = MIN_KEEPWARM_TOKENS + KEEPWARM_OUTPUT_ALLOWANCE;
    let blocked = env(estimate - 1);
    blocked.port.push_ping(Ok(warm(estimate)));
    arm_keepwarm(&blocked, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(blocked.port.ping_count(), 0);
    assert_eq!(
        status_of(&blocked).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::BudgetExhausted)
    );

    let env = env(estimate);
    env.port.push_ping(Ok(warm(estimate)));
    env.port.push_ping(Ok(warm(estimate)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(env.manager.budget_totals(), (0, estimate));
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::BudgetExhausted)
    );
    // The spend is stamped at 50m. One rolling hour later it no longer counts.
    elapse(Duration::from_secs(10 * 60)).await;
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 2);
    assert_eq!(status_of(&env).unwrap().state, CacheKeepWarmState::Armed);
    assert_eq!(status_of(&env).unwrap().pings_sent, 1);
}

#[tokio::test(start_paused = true)]
async fn status_changes_notify_and_a_stopped_status_survives_activity() {
    let env = wide();
    env.port.push_ping(Ok(cold()));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    assert_eq!(env.port.note_count(), 1);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.note_count(), 2);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::PingWasCold)
    );
    let notes = env.port.note_count();
    env.manager.activity(&ThreadId::new("t"));
    assert_eq!(env.port.note_count(), notes);
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::PingWasCold)
    );
    env.manager.forget(&ThreadId::new("t"));
    assert!(status_of(&env).is_none());
    assert_eq!(env.port.note_count(), notes + 1);
}

#[tokio::test(start_paused = true)]
async fn a_turn_that_does_not_arm_clears_armed_state_and_keeps_stopped() {
    let env = wide();
    env.port.push_ping(Ok(warm(1)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    env.manager.turn_settled(sub(1_000, Some(180), false));
    assert!(status_of(&env).is_none());
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 0);

    let env = wide();
    env.port.push_ping(Ok(cold()));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    env.manager.turn_settled(sub(1_000, Some(180), false));
    assert_eq!(
        status_of(&env).unwrap().stopped_reason,
        Some(CacheKeepWarmStopReason::PingWasCold)
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_aborts_a_sleeping_task_and_refuses_new_work() {
    let env = wide();
    env.port.push_ping(Ok(warm(1)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    env.manager.shutdown();
    elapse(PING + HOUR).await;
    assert_eq!(env.port.ping_count(), 0);
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn shutdown_during_an_in_flight_ping_settles_the_estimate() {
    let env = wide();
    let estimate = MIN_KEEPWARM_TOKENS + KEEPWARM_OUTPUT_ALLOWANCE;
    env.port.hold_next();
    env.port.push_ping(Ok(warm(1)));
    arm_keepwarm(&env, MIN_KEEPWARM_TOKENS, 180);
    settle().await;
    elapse(PING).await;
    for _ in 0..40 {
        if env.port.holding() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(env.port.holding());
    env.manager.shutdown();
    let mut charged = false;
    for _ in 0..40 {
        tokio::task::yield_now().await;
        if env.manager.budget_totals() == (0, estimate) {
            charged = true;
            break;
        }
    }
    assert!(charged);
    env.port.release();
    settle().await;
    elapse(PING).await;
    assert_eq!(env.port.ping_count(), 1);
}
