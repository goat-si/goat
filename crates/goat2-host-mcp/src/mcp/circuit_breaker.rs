//! Per-tool / per-provider sliding-window circuit breaker for MCP tool calls.
//!
//! Protects the host from cascading latency and repeated failures against degraded MCP providers
//! or individual tools. Every state transition is available in deterministic `*_at(now)` form so
//! tests require zero sleeps, alongside `Instant::now()` wrappers for production callers.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stable error code returned when a call is rejected by an open or saturated circuit.
pub const CIRCUIT_OPEN_ERROR_CODE: &str = "circuit_open";

/// Wildcard tool name used for provider-wide circuit keys.
pub const PROVIDER_WIDE_TOOL: &str = "*";

/// Default consecutive/windowed failure count that opens a circuit.
pub const DEFAULT_FAILURE_THRESHOLD: usize = 5;

/// Default sliding failure window duration (10 minutes).
pub const DEFAULT_FAILURE_WINDOW: Duration = Duration::from_secs(600);

/// Default open-state cooldown duration before admitting a half-open probe (10 minutes).
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(600);

/// Default number of concurrent probes admitted in half-open state.
pub const DEFAULT_HALF_OPEN_MAX_PROBES: usize = 1;

/// Default consecutive probe successes needed to close a half-open circuit.
pub const DEFAULT_HALF_OPEN_SUCCESS_THRESHOLD: usize = 1;

/// Default bounded capacity of tracked `(provider, tool)` circuit entries.
pub const DEFAULT_MAX_TRACKED_KEYS: usize = 1024;

/// Validation error for [`CircuitBreakerConfig`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CircuitBreakerConfigError {
    #[error("failure_threshold must be >= 1")]
    ZeroFailureThreshold,
    #[error("window must be > 0")]
    ZeroWindow,
    #[error("cooldown must be > 0")]
    ZeroCooldown,
    #[error("half_open_max_probes must be >= 1")]
    ZeroHalfOpenMaxProbes,
    #[error("half_open_success_threshold must be >= 1")]
    ZeroHalfOpenSuccessThreshold,
    #[error("max_tracked_keys must be >= 1")]
    ZeroMaxTrackedKeys,
}

/// Identifies a circuit scoped to a `(provider, tool)` pair (or provider-wide via
/// [`CircuitKey::provider_wide`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CircuitKey {
    pub provider: String,
    pub tool: String,
}

impl CircuitKey {
    /// Create a normalized `(provider, tool)` key by trimming surrounding whitespace.
    pub fn new(provider: impl Into<String>, tool: impl Into<String>) -> Self {
        Self {
            provider: provider.into().trim().to_owned(),
            tool: tool.into().trim().to_owned(),
        }
    }

    /// Create a provider-wide key covering all tools of `provider`.
    pub fn provider_wide(provider: impl Into<String>) -> Self {
        Self::new(provider, PROVIDER_WIDE_TOOL)
    }
}

/// Validated configuration for [`McpCircuitBreaker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CircuitBreakerConfig {
    pub failure_threshold: usize,
    pub window: Duration,
    pub cooldown: Duration,
    pub half_open_max_probes: usize,
    pub half_open_success_threshold: usize,
    pub max_tracked_keys: usize,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: DEFAULT_FAILURE_THRESHOLD,
            window: DEFAULT_FAILURE_WINDOW,
            cooldown: DEFAULT_COOLDOWN,
            half_open_max_probes: DEFAULT_HALF_OPEN_MAX_PROBES,
            half_open_success_threshold: DEFAULT_HALF_OPEN_SUCCESS_THRESHOLD,
            max_tracked_keys: DEFAULT_MAX_TRACKED_KEYS,
        }
    }
}

impl CircuitBreakerConfig {
    /// Validate that all thresholds, durations, and bounds are strictly positive.
    pub fn validate(&self) -> Result<(), CircuitBreakerConfigError> {
        if self.failure_threshold == 0 {
            return Err(CircuitBreakerConfigError::ZeroFailureThreshold);
        }
        if self.window.is_zero() {
            return Err(CircuitBreakerConfigError::ZeroWindow);
        }
        if self.cooldown.is_zero() {
            return Err(CircuitBreakerConfigError::ZeroCooldown);
        }
        if self.half_open_max_probes == 0 {
            return Err(CircuitBreakerConfigError::ZeroHalfOpenMaxProbes);
        }
        if self.half_open_success_threshold == 0 {
            return Err(CircuitBreakerConfigError::ZeroHalfOpenSuccessThreshold);
        }
        if self.max_tracked_keys == 0 {
            return Err(CircuitBreakerConfigError::ZeroMaxTrackedKeys);
        }
        Ok(())
    }
}

/// High-level state of a single circuit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

/// Structured rejection returned when a circuit refuses a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CircuitOpenError {
    pub code: &'static str,
    pub provider: String,
    pub tool: String,
    pub retry_after_ms: u64,
    pub failure_count: usize,
    pub state: &'static str,
}

impl CircuitOpenError {
    /// Serialize this structured rejection into a [`serde_json::Value`].
    pub fn to_json_value(&self) -> Value {
        serde_json::json!({
            "code": self.code,
            "provider": self.provider,
            "tool": self.tool,
            "retry_after_ms": self.retry_after_ms,
            "failure_count": self.failure_count,
            "state": self.state,
        })
    }
}

impl fmt::Display for CircuitOpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: circuit for {}:{} is {} (failures={}, retry_after_ms={})",
            self.code,
            self.provider,
            self.tool,
            self.state,
            self.failure_count,
            self.retry_after_ms
        )
    }
}

impl std::error::Error for CircuitOpenError {}

/// Point-in-time observability view of a single tracked circuit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CircuitSnapshot {
    pub key: CircuitKey,
    pub state: CircuitState,
    pub failures_in_window: usize,
    pub in_flight_probes: usize,
    pub consecutive_half_open_successes: usize,
    pub retry_after_ms: Option<u64>,
}

/// Aggregate observability counters for [`McpCircuitBreaker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CircuitBreakerStats {
    pub tracked_keys: usize,
    pub max_tracked_keys: usize,
    pub closed_count: usize,
    pub open_count: usize,
    pub half_open_count: usize,
    pub evictions: u64,
    pub rejections: u64,
}

#[derive(Debug)]
enum EntryState {
    Closed {
        failures: VecDeque<Instant>,
    },
    Open {
        opened_at: Instant,
        failure_count: usize,
    },
    HalfOpen {
        failure_count: usize,
        in_flight: usize,
        consecutive_successes: usize,
    },
}

#[derive(Debug)]
struct CircuitEntry {
    state: EntryState,
    last_activity: Instant,
    epoch: u64,
}

impl CircuitEntry {
    fn new_closed(now: Instant) -> Self {
        Self {
            state: EntryState::Closed {
                failures: VecDeque::new(),
            },
            last_activity: now,
            epoch: 0,
        }
    }
}

struct BreakerTable {
    entries: HashMap<CircuitKey, CircuitEntry>,
    evictions: u64,
    rejections: u64,
}

struct BreakerInner {
    config: CircuitBreakerConfig,
    table: Mutex<BreakerTable>,
    /// Repeated identical inputs that were refused before anything ran, for every tool.
    input_loops: goat2_host_kit::harness::ToolInputLoops,
}

/// Thread-safe, bounded, sliding-window circuit breaker keyed by `(provider, tool)`.
#[derive(Clone)]
pub struct McpCircuitBreaker {
    inner: Arc<BreakerInner>,
}

impl fmt::Debug for McpCircuitBreaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpCircuitBreaker")
            .field("config", &self.inner.config)
            .finish()
    }
}

impl Default for McpCircuitBreaker {
    fn default() -> Self {
        Self::with_default_config()
    }
}

impl McpCircuitBreaker {
    /// Create a circuit breaker with a validated [`CircuitBreakerConfig`].
    pub fn new(config: CircuitBreakerConfig) -> Result<Self, CircuitBreakerConfigError> {
        config.validate()?;
        Ok(Self::from_config(config))
    }

    fn from_config(config: CircuitBreakerConfig) -> Self {
        Self {
            inner: Arc::new(BreakerInner {
                config,
                table: Mutex::new(BreakerTable {
                    entries: HashMap::new(),
                    evictions: 0,
                    rejections: 0,
                }),
                input_loops: Default::default(),
            }),
        }
    }

    /// Create a circuit breaker with [`CircuitBreakerConfig::default`].
    pub fn with_default_config() -> Self {
        Self::from_config(CircuitBreakerConfig::default())
    }

    pub(super) fn input_loops(&self) -> &goat2_host_kit::harness::ToolInputLoops {
        &self.inner.input_loops
    }

    /// Return the immutable configuration of this breaker.
    pub fn config(&self) -> &CircuitBreakerConfig {
        &self.inner.config
    }

    /// Acquire a call permit for `key` at the current monotonic instant.
    pub fn acquire(&self, key: CircuitKey) -> Result<CircuitPermit, CircuitOpenError> {
        self.acquire_at(key, Instant::now())
    }

    /// Acquire a call permit for `key` at an explicit monotonic instant `now`.
    pub fn acquire_at(
        &self,
        key: CircuitKey,
        now: Instant,
    ) -> Result<CircuitPermit, CircuitOpenError> {
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let config = self.inner.config;

        if !table.entries.contains_key(&key) && table.entries.len() >= config.max_tracked_keys {
            if let Some(victim) = select_eviction_victim(&mut table.entries, config, now) {
                table.entries.remove(&victim);
                table.evictions = table.evictions.saturating_add(1);
            } else {
                // Every tracked slot is an active Open or HalfOpen circuit: fail closed while
                // preserving bounded memory.
                let retry_after_ms = shortest_open_retry_ms(&table.entries, config, now);
                table.rejections = table.rejections.saturating_add(1);
                return Err(CircuitOpenError {
                    code: CIRCUIT_OPEN_ERROR_CODE,
                    provider: key.provider,
                    tool: key.tool,
                    retry_after_ms,
                    failure_count: 0,
                    state: "open",
                });
            }
        }

        let entry = table
            .entries
            .entry(key.clone())
            .or_insert_with(|| CircuitEntry::new_closed(now));

        match &mut entry.state {
            EntryState::Closed { failures } => {
                prune_failures(failures, config.window, now);
                entry.last_activity = now;
                Ok(CircuitPermit {
                    inner: self.inner.clone(),
                    key,
                    is_half_open: false,
                    epoch: entry.epoch,
                    settled: false,
                })
            }
            EntryState::Open {
                opened_at,
                failure_count,
            } => {
                let elapsed = now.saturating_duration_since(*opened_at);
                if elapsed < config.cooldown {
                    let remaining = config.cooldown.saturating_sub(elapsed);
                    let failure_count = *failure_count;
                    table.rejections = table.rejections.saturating_add(1);
                    return Err(CircuitOpenError {
                        code: CIRCUIT_OPEN_ERROR_CODE,
                        provider: key.provider,
                        tool: key.tool,
                        retry_after_ms: duration_to_retry_ms(remaining),
                        failure_count,
                        state: "open",
                    });
                }
                let failure_count = *failure_count;
                entry.state = EntryState::HalfOpen {
                    failure_count,
                    in_flight: 1,
                    consecutive_successes: 0,
                };
                entry.epoch = entry.epoch.wrapping_add(1);
                entry.last_activity = now;
                Ok(CircuitPermit {
                    inner: self.inner.clone(),
                    key,
                    is_half_open: true,
                    epoch: entry.epoch,
                    settled: false,
                })
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => {
                if *in_flight < config.half_open_max_probes {
                    *in_flight += 1;
                    entry.last_activity = now;
                    Ok(CircuitPermit {
                        inner: self.inner.clone(),
                        key,
                        is_half_open: true,
                        epoch: entry.epoch,
                        settled: false,
                    })
                } else {
                    let failure_count = *failure_count;
                    table.rejections = table.rejections.saturating_add(1);
                    Err(CircuitOpenError {
                        code: CIRCUIT_OPEN_ERROR_CODE,
                        provider: key.provider,
                        tool: key.tool,
                        retry_after_ms: duration_to_retry_ms(config.cooldown),
                        failure_count,
                        state: "half_open_saturated",
                    })
                }
            }
        }
    }

    /// Observe the current state of `key` at `Instant::now()`.
    pub fn snapshot(&self, key: &CircuitKey) -> Option<CircuitSnapshot> {
        self.snapshot_at(key, Instant::now())
    }

    /// Observe the state of `key` at an explicit monotonic instant `now`.
    pub fn snapshot_at(&self, key: &CircuitKey, now: Instant) -> Option<CircuitSnapshot> {
        let table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = table.entries.get(key)?;
        let config = self.inner.config;
        let (state, failures_in_window, in_flight_probes, consecutive_half_open_successes, retry) =
            match &entry.state {
                EntryState::Closed { failures } => {
                    let count = failures
                        .iter()
                        .filter(|ts| now.saturating_duration_since(**ts) < config.window)
                        .count();
                    (CircuitState::Closed, count, 0, 0, None)
                }
                EntryState::Open {
                    opened_at,
                    failure_count,
                } => {
                    let elapsed = now.saturating_duration_since(*opened_at);
                    let retry = if elapsed < config.cooldown {
                        Some(duration_to_retry_ms(
                            config.cooldown.saturating_sub(elapsed),
                        ))
                    } else {
                        Some(0)
                    };
                    (CircuitState::Open, *failure_count, 0, 0, retry)
                }
                EntryState::HalfOpen {
                    failure_count,
                    in_flight,
                    consecutive_successes,
                } => (
                    CircuitState::HalfOpen,
                    *failure_count,
                    *in_flight,
                    *consecutive_successes,
                    if *in_flight >= config.half_open_max_probes {
                        Some(duration_to_retry_ms(config.cooldown))
                    } else {
                        None
                    },
                ),
            };
        Some(CircuitSnapshot {
            key: key.clone(),
            state,
            failures_in_window,
            in_flight_probes,
            consecutive_half_open_successes,
            retry_after_ms: retry,
        })
    }

    /// Aggregate table statistics at `Instant::now()`.
    pub fn stats(&self) -> CircuitBreakerStats {
        let table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut closed_count = 0usize;
        let mut open_count = 0usize;
        let mut half_open_count = 0usize;
        for entry in table.entries.values() {
            match entry.state {
                EntryState::Closed { .. } => closed_count += 1,
                EntryState::Open { .. } => open_count += 1,
                EntryState::HalfOpen { .. } => half_open_count += 1,
            }
        }
        CircuitBreakerStats {
            tracked_keys: table.entries.len(),
            max_tracked_keys: self.inner.config.max_tracked_keys,
            closed_count,
            open_count,
            half_open_count,
            evictions: table.evictions,
            rejections: table.rejections,
        }
    }

    /// Clear tracked state for a single key.
    pub fn reset(&self, key: &CircuitKey) {
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        table.entries.remove(key);
    }
}

/// RAII call permit returned by [`McpCircuitBreaker::acquire`] / [`McpCircuitBreaker::acquire_at`].
///
/// Callers record the outcome via [`CircuitPermit::record_success`],
/// [`CircuitPermit::record_failure`], or [`CircuitPermit::release_neutral`] (or their `*_at`
/// variants). If a half-open probe permit is dropped without settling (e.g. on task cancellation
/// or panic), `Drop` releases the in-flight slot and re-opens the circuit so the half-open state
/// can never deadlock.
pub struct CircuitPermit {
    inner: Arc<BreakerInner>,
    key: CircuitKey,
    is_half_open: bool,
    epoch: u64,
    settled: bool,
}

impl fmt::Debug for CircuitPermit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitPermit")
            .field("key", &self.key)
            .field("is_half_open", &self.is_half_open)
            .field("settled", &self.settled)
            .finish()
    }
}

impl CircuitPermit {
    /// Whether this permit represents an admitted half-open recovery probe.
    pub fn is_half_open_probe(&self) -> bool {
        self.is_half_open
    }

    /// Key associated with this permit.
    pub fn key(&self) -> &CircuitKey {
        &self.key
    }

    /// Record call success at `Instant::now()`.
    pub fn record_success(self) {
        self.record_success_at(Instant::now());
    }

    /// Record call success at an explicit monotonic instant `now`.
    pub fn record_success_at(mut self, now: Instant) {
        self.settled = true;
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let config = self.inner.config;
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        entry.last_activity = now;
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if entry.epoch != self.epoch {
                    return;
                }
                prune_failures(failures, config.window, now);
            }
            EntryState::HalfOpen {
                in_flight,
                consecutive_successes,
                ..
            } => {
                if self.is_half_open && entry.epoch == self.epoch {
                    *in_flight = in_flight.saturating_sub(1);
                    *consecutive_successes = consecutive_successes.saturating_add(1);
                    if *consecutive_successes >= config.half_open_success_threshold {
                        entry.state = EntryState::Closed {
                            failures: VecDeque::new(),
                        };
                        entry.epoch = entry.epoch.wrapping_add(1);
                    }
                }
            }
            EntryState::Open { .. } => {}
        }
    }

    /// Record call failure at `Instant::now()`.
    pub fn record_failure(self) {
        self.record_failure_at(Instant::now());
    }

    /// Record call failure at an explicit monotonic instant `now`.
    pub fn record_failure_at(mut self, now: Instant) {
        self.settled = true;
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let config = self.inner.config;
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        entry.last_activity = now;
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if entry.epoch != self.epoch {
                    return;
                }
                prune_failures(failures, config.window, now);
                failures.push_back(now);
                if failures.len() >= config.failure_threshold {
                    let count = failures.len();
                    entry.state = EntryState::Open {
                        opened_at: now,
                        failure_count: count,
                    };
                    entry.epoch = entry.epoch.wrapping_add(1);
                }
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => {
                if self.is_half_open && entry.epoch == self.epoch {
                    *in_flight = in_flight.saturating_sub(1);
                    let count = failure_count.saturating_add(1);
                    entry.state = EntryState::Open {
                        opened_at: now,
                        failure_count: count,
                    };
                    entry.epoch = entry.epoch.wrapping_add(1);
                }
            }
            EntryState::Open { .. } => {}
        }
    }

    /// Release this permit neutrally at `Instant::now()` without penalizing downstream health.
    ///
    /// Used for caller/domain refusals (`PermissionDenied`, `InvalidRequest`, `NotFound`,
    /// `Conflict`, etc.) so a bad caller request during a half-open probe does not re-open the
    /// circuit for another full cooldown.
    pub fn release_neutral(self) {
        self.release_neutral_at(Instant::now());
    }

    /// Release this permit neutrally at an explicit monotonic instant `now`.
    ///
    /// In `HalfOpen`, decrements `in_flight` while keeping the circuit in `HalfOpen` so the next
    /// valid probe can run immediately. In `Closed` or `Open`, this is a no-op.
    pub fn release_neutral_at(mut self, now: Instant) {
        self.settled = true;
        if !self.is_half_open {
            return;
        }
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        if entry.epoch != self.epoch {
            return;
        }
        if let EntryState::HalfOpen { in_flight, .. } = &mut entry.state {
            *in_flight = in_flight.saturating_sub(1);
            entry.last_activity = now;
        }
    }
}

impl Drop for CircuitPermit {
    fn drop(&mut self) {
        if self.settled || !self.is_half_open {
            return;
        }
        let mut table = self
            .inner
            .table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        if entry.epoch != self.epoch {
            return;
        }
        if let EntryState::HalfOpen {
            failure_count,
            in_flight,
            ..
        } = &mut entry.state
        {
            *in_flight = in_flight.saturating_sub(1);
            // Keep monotonic ordering when callers drive tests with future synthetic instants.
            let reopen_at = Instant::now().max(entry.last_activity);
            let count = *failure_count;
            entry.state = EntryState::Open {
                opened_at: reopen_at,
                failure_count: count,
            };
            entry.last_activity = reopen_at;
            entry.epoch = entry.epoch.wrapping_add(1);
        }
    }
}

fn prune_failures(failures: &mut VecDeque<Instant>, window: Duration, now: Instant) {
    while let Some(&oldest) = failures.front() {
        if now.saturating_duration_since(oldest) >= window {
            failures.pop_front();
        } else {
            break;
        }
    }
}

fn duration_to_retry_ms(d: Duration) -> u64 {
    let ceil_ms = d.as_nanos().saturating_add(999_999) / 1_000_000;
    ceil_ms.clamp(1, u64::MAX as u128) as u64
}

fn select_eviction_victim(
    entries: &mut HashMap<CircuitKey, CircuitEntry>,
    config: CircuitBreakerConfig,
    now: Instant,
) -> Option<CircuitKey> {
    // 1. Prefer oldest idle Closed entry with zero failures in the current window.
    let mut best_idle_closed: Option<(&CircuitKey, Instant)> = None;
    let mut best_any_closed: Option<(&CircuitKey, Instant)> = None;
    let mut best_expired_open: Option<(&CircuitKey, Instant)> = None;

    for (k, entry) in entries.iter_mut() {
        match &mut entry.state {
            EntryState::Closed { failures } => {
                prune_failures(failures, config.window, now);
                if failures.is_empty()
                    && best_idle_closed.is_none_or(|(_, ts)| entry.last_activity < ts)
                {
                    best_idle_closed = Some((k, entry.last_activity));
                }
                if best_any_closed.is_none_or(|(_, ts)| entry.last_activity < ts) {
                    best_any_closed = Some((k, entry.last_activity));
                }
            }
            EntryState::Open { opened_at, .. } => {
                if now.saturating_duration_since(*opened_at) >= config.cooldown
                    && best_expired_open.is_none_or(|(_, ts)| *opened_at < ts)
                {
                    best_expired_open = Some((k, *opened_at));
                }
            }
            EntryState::HalfOpen { .. } => {}
        }
    }

    best_idle_closed
        .or(best_expired_open)
        .or(best_any_closed)
        .map(|(k, _)| k.clone())
}

fn shortest_open_retry_ms(
    entries: &HashMap<CircuitKey, CircuitEntry>,
    config: CircuitBreakerConfig,
    now: Instant,
) -> u64 {
    let mut min_remaining: Option<Duration> = None;
    for entry in entries.values() {
        if let EntryState::Open { opened_at, .. } = entry.state {
            let elapsed = now.saturating_duration_since(opened_at);
            if elapsed < config.cooldown {
                let rem = config.cooldown.saturating_sub(elapsed);
                min_remaining = Some(min_remaining.map_or(rem, |cur| cur.min(rem)));
            }
        }
    }
    duration_to_retry_ms(min_remaining.unwrap_or(config.cooldown))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> CircuitBreakerConfig {
        CircuitBreakerConfig {
            failure_threshold: 3,
            window: Duration::from_secs(60),
            cooldown: Duration::from_secs(30),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_keys: 16,
        }
    }

    #[test]
    fn config_validation_rejects_zero_values() {
        let base = CircuitBreakerConfig::default();
        assert!(base.validate().is_ok());

        let mut c = base;
        c.failure_threshold = 0;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroFailureThreshold
        );

        let mut c = base;
        c.window = Duration::ZERO;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroWindow
        );

        let mut c = base;
        c.cooldown = Duration::ZERO;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroCooldown
        );

        let mut c = base;
        c.half_open_max_probes = 0;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroHalfOpenMaxProbes
        );

        let mut c = base;
        c.half_open_success_threshold = 0;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroHalfOpenSuccessThreshold
        );

        let mut c = base;
        c.max_tracked_keys = 0;
        assert_eq!(
            McpCircuitBreaker::new(c).unwrap_err(),
            CircuitBreakerConfigError::ZeroMaxTrackedKeys
        );
    }

    #[test]
    fn closed_to_open_to_half_open_to_closed_lifecycle() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let key = CircuitKey::new("  docs-mcp ", " search_docs ");
        assert_eq!(key.provider, "docs-mcp");
        assert_eq!(key.tool, "search_docs");

        let t0 = Instant::now();

        // 2 failures keep circuit closed.
        for i in 0..2 {
            let permit = breaker
                .acquire_at(key.clone(), t0 + Duration::from_secs(i))
                .unwrap();
            assert!(!permit.is_half_open_probe());
            permit.record_failure_at(t0 + Duration::from_secs(i));
        }
        assert_eq!(
            breaker
                .snapshot_at(&key, t0 + Duration::from_secs(2))
                .unwrap()
                .state,
            CircuitState::Closed
        );

        // 3rd failure opens the circuit.
        let p3 = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(2))
            .unwrap();
        p3.record_failure_at(t0 + Duration::from_secs(2));

        // During cooldown, calls are immediately rejected with structured circuit_open error.
        let err = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(12))
            .unwrap_err();
        assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
        assert_eq!(err.provider, "docs-mcp");
        assert_eq!(err.tool, "search_docs");
        assert_eq!(err.state, "open");
        assert_eq!(err.failure_count, 3);
        assert_eq!(err.retry_after_ms, 20_000);

        let json = err.to_json_value();
        assert_eq!(json["code"], "circuit_open");
        assert_eq!(json["provider"], "docs-mcp");
        assert_eq!(json["tool"], "search_docs");
        assert_eq!(json["state"], "open");
        assert_eq!(json["failure_count"], 3);
        assert_eq!(json["retry_after_ms"], 20_000);

        // After cooldown elapses (t0 + 2 + 30 = t0 + 32), half-open probe is admitted.
        let probe = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(32))
            .unwrap();
        assert!(probe.is_half_open_probe());
        assert_eq!(
            breaker
                .snapshot_at(&key, t0 + Duration::from_secs(32))
                .unwrap()
                .state,
            CircuitState::HalfOpen
        );

        // Second concurrent caller during active probe receives half_open_saturated.
        let sat = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(33))
            .unwrap_err();
        assert_eq!(sat.code, CIRCUIT_OPEN_ERROR_CODE);
        assert_eq!(sat.state, "half_open_saturated");
        assert!(sat.retry_after_ms > 0);

        // Probe succeeds -> transitions back to Closed and clears failure history.
        probe.record_success_at(t0 + Duration::from_secs(34));
        let snap = breaker
            .snapshot_at(&key, t0 + Duration::from_secs(34))
            .unwrap();
        assert_eq!(snap.state, CircuitState::Closed);
        assert_eq!(snap.failures_in_window, 0);
        assert_eq!(snap.in_flight_probes, 0);
    }

    #[test]
    fn sliding_window_expires_old_failures() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let key = CircuitKey::new("git-mcp", "diff");
        let t0 = Instant::now();

        // Two failures at t=0 and t=10.
        breaker
            .acquire_at(key.clone(), t0)
            .unwrap()
            .record_failure_at(t0);
        breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(10))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(10));

        // At t=61, failure at t=0 has aged out of the 60s window, so one more failure keeps it Closed.
        breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(61))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(61));
        let snap = breaker
            .snapshot_at(&key, t0 + Duration::from_secs(61))
            .unwrap();
        assert_eq!(snap.state, CircuitState::Closed);
        assert_eq!(snap.failures_in_window, 2);

        // One more failure at t=62 reaches threshold 3 -> Open.
        breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(62))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(62));
        assert_eq!(
            breaker
                .snapshot_at(&key, t0 + Duration::from_secs(62))
                .unwrap()
                .state,
            CircuitState::Open
        );
    }

    #[test]
    fn half_open_failure_reopens_and_restarts_cooldown() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let key = CircuitKey::new("search", "query");
        let t0 = Instant::now();

        for _ in 0..3 {
            breaker
                .acquire_at(key.clone(), t0)
                .unwrap()
                .record_failure_at(t0);
        }

        // Cooldown expires at t0 + 30s.
        let probe = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(30))
            .unwrap();
        assert!(probe.is_half_open_probe());

        // Probe fails at t0 + 35s -> restarts 30s cooldown until t0 + 65s.
        probe.record_failure_at(t0 + Duration::from_secs(35));
        let err = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(50))
            .unwrap_err();
        assert_eq!(err.state, "open");
        assert_eq!(err.retry_after_ms, 15_000);
        assert_eq!(err.failure_count, 4);

        // At t0 + 65s, a fresh probe is admitted.
        let probe2 = breaker
            .acquire_at(key.clone(), t0 + Duration::from_secs(65))
            .unwrap();
        assert!(probe2.is_half_open_probe());
        probe2.record_success_at(t0 + Duration::from_secs(66));
        assert_eq!(
            breaker
                .snapshot_at(&key, t0 + Duration::from_secs(66))
                .unwrap()
                .state,
            CircuitState::Closed
        );
    }

    #[test]
    fn half_open_multi_probe_success_threshold() {
        let mut cfg = test_config();
        cfg.half_open_max_probes = 2;
        cfg.half_open_success_threshold = 2;
        let breaker = McpCircuitBreaker::new(cfg).unwrap();
        let key = CircuitKey::new("db", "select");
        let t0 = Instant::now();

        for _ in 0..3 {
            breaker
                .acquire_at(key.clone(), t0)
                .unwrap()
                .record_failure_at(t0);
        }

        let t_probe = t0 + Duration::from_secs(30);
        let p1 = breaker.acquire_at(key.clone(), t_probe).unwrap();
        let p2 = breaker.acquire_at(key.clone(), t_probe).unwrap();
        assert!(p1.is_half_open_probe());
        assert!(p2.is_half_open_probe());

        // Third concurrent probe is rejected while 2 are in flight.
        let sat = breaker.acquire_at(key.clone(), t_probe).unwrap_err();
        assert_eq!(sat.state, "half_open_saturated");

        // First success keeps circuit HalfOpen until threshold (2) is reached.
        p1.record_success_at(t_probe + Duration::from_secs(1));
        assert_eq!(
            breaker
                .snapshot_at(&key, t_probe + Duration::from_secs(1))
                .unwrap()
                .state,
            CircuitState::HalfOpen
        );

        // Second success closes the circuit.
        p2.record_success_at(t_probe + Duration::from_secs(2));
        assert_eq!(
            breaker
                .snapshot_at(&key, t_probe + Duration::from_secs(2))
                .unwrap()
                .state,
            CircuitState::Closed
        );
    }

    #[test]
    fn dropped_half_open_permit_recovers_without_deadlock() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let key = CircuitKey::new("flaky", "run");
        let t0 = Instant::now();

        for _ in 0..3 {
            breaker
                .acquire_at(key.clone(), t0)
                .unwrap()
                .record_failure_at(t0);
        }

        let t_probe = t0 + Duration::from_secs(30);
        let probe = breaker.acquire_at(key.clone(), t_probe).unwrap();
        assert!(probe.is_half_open_probe());
        // Drop without calling record_success or record_failure (e.g. panic or cancellation).
        drop(probe);

        // Circuit re-opened cleanly with 0 in-flight probes.
        let snap = breaker.snapshot_at(&key, t_probe).unwrap();
        assert_eq!(snap.state, CircuitState::Open);
        assert_eq!(snap.in_flight_probes, 0);

        // Immediately blocked during re-opened cooldown.
        let err = breaker
            .acquire_at(key.clone(), t_probe + Duration::from_secs(1))
            .unwrap_err();
        assert_eq!(err.state, "open");

        // After cooldown elapses again, a new probe is admitted (no deadlock).
        let probe2 = breaker
            .acquire_at(key.clone(), t_probe + Duration::from_secs(31))
            .unwrap();
        assert!(probe2.is_half_open_probe());
        probe2.record_success_at(t_probe + Duration::from_secs(32));
        assert_eq!(
            breaker
                .snapshot_at(&key, t_probe + Duration::from_secs(32))
                .unwrap()
                .state,
            CircuitState::Closed
        );
    }

    #[test]
    fn per_tool_and_per_provider_isolation() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let k1 = CircuitKey::new("provider-a", "tool-1");
        let k2 = CircuitKey::new("provider-a", "tool-2");
        let k3 = CircuitKey::new("provider-b", "tool-1");
        let wide = CircuitKey::provider_wide("provider-a");
        assert_eq!(wide.tool, PROVIDER_WIDE_TOOL);

        let t0 = Instant::now();
        for _ in 0..3 {
            breaker
                .acquire_at(k1.clone(), t0)
                .unwrap()
                .record_failure_at(t0);
        }

        // k1 is Open, while k2, k3, and wide remain Closed and admit calls.
        assert!(breaker.acquire_at(k1.clone(), t0).is_err());
        breaker
            .acquire_at(k2.clone(), t0)
            .unwrap()
            .record_success_at(t0);
        breaker
            .acquire_at(k3.clone(), t0)
            .unwrap()
            .record_success_at(t0);
        breaker
            .acquire_at(wide.clone(), t0)
            .unwrap()
            .record_success_at(t0);
    }

    #[test]
    fn bounded_key_eviction_and_fail_closed_when_all_open() {
        let mut cfg = test_config();
        cfg.failure_threshold = 1;
        cfg.max_tracked_keys = 2;
        let breaker = McpCircuitBreaker::new(cfg).unwrap();
        let t0 = Instant::now();

        let k1 = CircuitKey::new("p", "t1");
        let k2 = CircuitKey::new("p", "t2");
        let k3 = CircuitKey::new("p", "t3");

        // Fill table with two idle Closed keys.
        breaker
            .acquire_at(k1.clone(), t0)
            .unwrap()
            .record_success_at(t0);
        breaker
            .acquire_at(k2.clone(), t0 + Duration::from_secs(1))
            .unwrap()
            .record_success_at(t0 + Duration::from_secs(1));

        // Adding k3 evicts the oldest idle Closed entry (k1).
        breaker
            .acquire_at(k3.clone(), t0 + Duration::from_secs(2))
            .unwrap()
            .record_success_at(t0 + Duration::from_secs(2));
        assert!(
            breaker
                .snapshot_at(&k1, t0 + Duration::from_secs(2))
                .is_none()
        );
        assert!(
            breaker
                .snapshot_at(&k2, t0 + Duration::from_secs(2))
                .is_some()
        );
        assert!(
            breaker
                .snapshot_at(&k3, t0 + Duration::from_secs(2))
                .is_some()
        );
        assert_eq!(breaker.stats().evictions, 1);
        assert_eq!(breaker.stats().tracked_keys, 2);

        // Open both k2 and k3.
        breaker
            .acquire_at(k2.clone(), t0 + Duration::from_secs(3))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(3));
        breaker
            .acquire_at(k3.clone(), t0 + Duration::from_secs(4))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(4));

        // While both are actively Open, a new key fails closed without exceeding max_tracked_keys.
        let k4 = CircuitKey::new("p", "t4");
        let err = breaker
            .acquire_at(k4.clone(), t0 + Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
        assert_eq!(err.state, "open");
        assert!(err.retry_after_ms > 0);
        assert_eq!(breaker.stats().tracked_keys, 2);

        // Once k2's cooldown has expired, k4 evicts the expired Open entry (k2) and is admitted.
        breaker
            .acquire_at(k4.clone(), t0 + Duration::from_secs(34))
            .unwrap()
            .record_success_at(t0 + Duration::from_secs(34));
        assert!(
            breaker
                .snapshot_at(&k2, t0 + Duration::from_secs(34))
                .is_none()
        );
        assert!(
            breaker
                .snapshot_at(&k4, t0 + Duration::from_secs(34))
                .is_some()
        );
        assert_eq!(breaker.stats().tracked_keys, 2);
        assert_eq!(breaker.stats().evictions, 2);
    }

    #[test]
    fn default_config_uses_ten_minute_window_and_open_cooldown() {
        assert_eq!(DEFAULT_FAILURE_WINDOW, Duration::from_secs(600));
        assert_eq!(DEFAULT_COOLDOWN, Duration::from_secs(600));

        let breaker = McpCircuitBreaker::with_default_config();
        assert_eq!(breaker.config().window, Duration::from_secs(600));
        assert_eq!(breaker.config().cooldown, Duration::from_secs(600));
        assert_eq!(
            breaker.config().failure_threshold,
            DEFAULT_FAILURE_THRESHOLD
        );

        let key = CircuitKey::new("external-mcp", "query");
        let t0 = Instant::now();
        for i in 0..DEFAULT_FAILURE_THRESHOLD {
            breaker
                .acquire_at(key.clone(), t0 + Duration::from_secs(i as u64))
                .unwrap()
                .record_failure_at(t0 + Duration::from_secs(i as u64));
        }

        let opened_at = t0 + Duration::from_secs((DEFAULT_FAILURE_THRESHOLD - 1) as u64);
        // Still open at 599s into the 10-minute (600s) cooldown.
        let err = breaker
            .acquire_at(key.clone(), opened_at + Duration::from_secs(599))
            .unwrap_err();
        assert_eq!(err.code, CIRCUIT_OPEN_ERROR_CODE);
        assert_eq!(err.state, "open");
        assert_eq!(err.retry_after_ms, 1_000);

        // At 600s, a half-open probe is admitted and recovery closes the circuit.
        let probe = breaker
            .acquire_at(key.clone(), opened_at + Duration::from_secs(600))
            .unwrap();
        assert!(probe.is_half_open_probe());
        probe.record_success_at(opened_at + Duration::from_secs(601));
        assert_eq!(
            breaker
                .snapshot_at(&key, opened_at + Duration::from_secs(601))
                .unwrap()
                .state,
            CircuitState::Closed
        );
    }

    #[test]
    fn half_open_neutral_release_frees_probe_slot_without_reopening_circuit() {
        let breaker = McpCircuitBreaker::new(test_config()).unwrap();
        let key = CircuitKey::new("remote:peer-a", "thread.send");
        let t0 = Instant::now();

        // Neutral release in Closed state is a no-op and does not count as a failure.
        let closed_permit = breaker.acquire_at(key.clone(), t0).unwrap();
        assert!(!closed_permit.is_half_open_probe());
        closed_permit.release_neutral_at(t0);
        assert_eq!(breaker.snapshot_at(&key, t0).unwrap().failures_in_window, 0);

        // Open the circuit with 3 downstream failures.
        for _ in 0..3 {
            breaker
                .acquire_at(key.clone(), t0)
                .unwrap()
                .record_failure_at(t0);
        }
        assert_eq!(
            breaker.snapshot_at(&key, t0).unwrap().state,
            CircuitState::Open
        );

        // After cooldown elapses (t0 + 30s), a half-open probe is admitted.
        let t_probe = t0 + Duration::from_secs(30);
        let probe = breaker.acquire_at(key.clone(), t_probe).unwrap();
        assert!(probe.is_half_open_probe());

        // Caller error settles the probe neutrally: circuit remains HalfOpen with 0 in-flight
        // probes instead of re-opening for another full cooldown.
        probe.release_neutral_at(t_probe + Duration::from_secs(1));
        let snap = breaker
            .snapshot_at(&key, t_probe + Duration::from_secs(1))
            .unwrap();
        assert_eq!(snap.state, CircuitState::HalfOpen);
        assert_eq!(snap.in_flight_probes, 0);
        assert_eq!(snap.consecutive_half_open_successes, 0);

        // Next valid probe is admitted immediately without waiting another cooldown.
        let probe2 = breaker
            .acquire_at(key.clone(), t_probe + Duration::from_secs(2))
            .unwrap();
        assert!(probe2.is_half_open_probe());
        probe2.record_success_at(t_probe + Duration::from_secs(3));
        assert_eq!(
            breaker
                .snapshot_at(&key, t_probe + Duration::from_secs(3))
                .unwrap()
                .state,
            CircuitState::Closed
        );
    }
}
