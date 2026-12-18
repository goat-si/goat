//! B-13 Part B seam: the bot prompt-cache lifecycle (1-hour keepwarm and 90% TTL expiry
//! compaction). Host-core (layer 5) holds an `Arc<dyn BotCacheLifecycleHook>` and tells it when a
//! bot turn settles and when a bot thread sees new activity; `goat2-host-bot` (layer 6) implements
//! the hook (`BotCacheLifecycleManager`), and the facade (`goat2-host`, layer 8) injects it. The
//! manager reaches back into the host only through [CacheLifecyclePort], which host-core
//! implements on the live engine session. [NoCacheLifecycle] is the default: nothing is armed.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{BotCachePolicyConfig, CacheKeepWarmStatus, ProviderInstanceId, ThreadId};

/// The prompt cache's lifetime on a subscription sign-in (1 hour).
pub const CACHE_TTL_MS: u64 = 3_600_000;
/// A keepwarm request goes out this long after the last cached request (50 minutes).
pub const PING_AFTER_MS: u64 = 50 * 60_000;
/// The least context worth keeping warm.
pub const MIN_KEEPWARM_TOKENS: u64 = 50_000;
/// The keepwarm window when the policy gives none (3 hours).
pub const DEFAULT_WINDOW_MINUTES: u16 = goat2_contracts::BOT_KEEPWARM_DEFAULT_WINDOW_MINUTES;
/// The longest keepwarm window (24 hours).
pub const MAX_WINDOW_MINUTES: u16 = goat2_contracts::BOT_KEEPWARM_MAX_WINDOW_MINUTES;
/// A busy thread (or an empty answer) gets one retry this much later, then the window stops.
pub const BUSY_RETRY_MS: u64 = 60_000;
/// Expiry compaction needs a cache that lives at least this long.
pub const MIN_TTL_MS: u64 = 3_600_000;
/// Expiry compaction fires at this share of the cache lifetime (54 minutes of 60).
pub const FIRE_AT_TTL_SHARE: f64 = 0.90;
/// The least context worth compacting before the cache expires.
pub const MIN_COMPACT_TOKENS: u64 = 200_000;
/// The most a wakeup may be late, or the wall and monotonic clocks may disagree, before the
/// window ends ("sleep_or_clock_drift_skipped").
pub const MAX_CLOCK_SKEW_MS: u64 = 60_000;
/// Shared keepwarm spend cap across every bot thread of one host, in tokens per rolling hour.
pub const KEEPWARM_BUDGET_TOKENS_PER_HOUR: u64 = 10_000_000;

/// Which prompt cache the thread's provider sign-in gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheTtlClass {
    /// A subscription sign-in with the 1-hour cache: the only class keepwarm and expiry
    /// compaction ever run for.
    OneHourSubscription,
    /// A metered API key with the 5-minute cache: never pinged.
    FiveMinuteMetered,
    /// Not known: treated as metered.
    Unknown,
}

/// A bot turn settled (finished and accepted by the engine) on a thread whose bot has a cache
/// policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheTurnSettled {
    pub thread: ThreadId,
    pub provider_instance_id: ProviderInstanceId,
    pub ttl_class: CacheTtlClass,
    /// The cache lifetime in ms ([CACHE_TTL_MS] for [CacheTtlClass::OneHourSubscription]).
    pub cache_ttl_ms: u64,
    /// Tokens the session's context holds after the turn.
    pub used_tokens: u64,
    pub policy: BotCachePolicyConfig,
}

/// What one keepwarm request cost, as the engine reported it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CachePingUsage {
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl CachePingUsage {
    /// Every token the request was billed for (the budget's unit).
    pub fn total(&self) -> u64 {
        self.cache_read_tokens
            .saturating_add(self.cache_write_tokens)
            .saturating_add(self.input_tokens)
            .saturating_add(self.output_tokens)
    }
}

/// Why a keepwarm request or expiry compaction did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheRequestError {
    /// The thread has a run, a starting run or queued input: retry once after [BUSY_RETRY_MS].
    Busy,
    /// The thread's engine cannot send a cache-only request (or compact on its own).
    Unsupported,
    /// The provider failed it. `dispatched`: the request may have reached the provider, so its
    /// estimated spend is settled even without `usage`.
    Failed {
        dispatched: bool,
        usage: Option<CachePingUsage>,
    },
}

/// What host-core does for the manager.
#[async_trait]
pub trait CacheLifecyclePort: Send + Sync {
    /// One cache-only request on the thread's live engine session: the session's cached prefix
    /// with zero user text and zero tools, never appended to the thread's transcript.
    async fn keepwarm_ping(&self, thread: &ThreadId) -> Result<CachePingUsage, CacheRequestError>;
    /// Compacts the thread's session once (expiry compaction).
    async fn expiry_compact(&self, thread: &ThreadId) -> Result<(), CacheRequestError>;
    /// The thread's [CacheKeepWarmStatus] changed: republish its card.
    fn status_changed(&self, thread: &ThreadId);
}

/// What host-core calls (see the module docs). Implementations never block: work runs on their
/// own tasks.
pub trait BotCacheLifecycleHook: Send + Sync + 'static {
    /// Host start: the port the manager sends requests through.
    fn start(&self, port: Arc<dyn CacheLifecyclePort>);
    /// A bot turn settled: arms keepwarm or expiry compaction (or neither) for its thread,
    /// replacing whatever was armed there.
    fn turn_settled(&self, settled: CacheTurnSettled);
    /// New input or a run start on the thread: whatever is armed there ends at once.
    fn activity(&self, thread: &ThreadId);
    /// The thread's bot turned the policy off or was archived: end and forget the thread.
    fn forget(&self, thread: &ThreadId);
    /// The status `ThreadCard.cacheKeepWarm` serves.
    fn status(&self, thread: &ThreadId) -> Option<CacheKeepWarmStatus>;
    /// Host shutdown: abort every task.
    fn shutdown(&self);
}

/// The default hook: nothing is ever armed.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoCacheLifecycle;

impl BotCacheLifecycleHook for NoCacheLifecycle {
    fn start(&self, _port: Arc<dyn CacheLifecyclePort>) {}
    fn turn_settled(&self, _settled: CacheTurnSettled) {}
    fn activity(&self, _thread: &ThreadId) {}
    fn forget(&self, _thread: &ThreadId) {}
    fn status(&self, _thread: &ThreadId) -> Option<CacheKeepWarmStatus> {
        None
    }
    fn shutdown(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    // The schedule's invariants, checked when the crate compiles.
    const _: () = assert!(
        PING_AFTER_MS + BUSY_RETRY_MS < CACHE_TTL_MS,
        "the retry still lands warm"
    );
    const _: () = assert!(MIN_TTL_MS >= 3_600_000);
    const _: () = assert!(MIN_COMPACT_TOKENS > MIN_KEEPWARM_TOKENS);

    #[test]
    fn constants_match_the_spec() {
        assert_eq!(PING_AFTER_MS, 3_000_000);
        assert_eq!(
            (CACHE_TTL_MS as f64 * FIRE_AT_TTL_SHARE) as u64,
            54 * 60_000
        );
        assert_eq!(DEFAULT_WINDOW_MINUTES, 180);
        assert_eq!(MAX_WINDOW_MINUTES, 1_440);
    }

    #[test]
    fn usage_total_saturates() {
        let usage = CachePingUsage {
            cache_read_tokens: u64::MAX,
            cache_write_tokens: 1,
            input_tokens: 0,
            output_tokens: 0,
        };
        assert_eq!(usage.total(), u64::MAX);
    }
}
