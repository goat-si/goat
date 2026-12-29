//! Per-tool / per-provider sliding-window circuit breaker for MCP tool calls.
//!
//! Protects the host from cascading latency and repeated failures against degraded MCP providers
//! or individual tools. Every state transition is available in deterministic `*_at(now)` form so
//! tests require zero sleeps, alongside `Instant::now()` wrappers for production callers.

mod permit;
#[cfg(test)]
mod tests;
mod types;

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub use permit::CircuitPermit;
pub use types::{
    CIRCUIT_OPEN_ERROR_CODE, CircuitBreakerConfig, CircuitBreakerConfigError, CircuitBreakerStats,
    CircuitKey, CircuitOpenError, CircuitSnapshot, CircuitState, DEFAULT_COOLDOWN,
    DEFAULT_FAILURE_THRESHOLD, DEFAULT_FAILURE_WINDOW, DEFAULT_HALF_OPEN_MAX_PROBES,
    DEFAULT_HALF_OPEN_SUCCESS_THRESHOLD, DEFAULT_MAX_TRACKED_KEYS, PROVIDER_WIDE_TOOL,
};

#[derive(Debug)]
pub(super) enum EntryState {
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
pub(super) struct CircuitEntry {
    pub(super) state: EntryState,
    pub(super) last_activity: Instant,
    pub(super) epoch: u64,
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

pub(super) struct BreakerTable {
    pub(super) entries: HashMap<CircuitKey, CircuitEntry>,
    pub(super) evictions: u64,
    pub(super) rejections: u64,
}

pub(super) struct BreakerInner {
    pub(super) config: CircuitBreakerConfig,
    pub(super) table: Mutex<BreakerTable>,
    /// Repeated identical inputs that were refused before anything ran, for every tool.
    input_loops: goat2_host_kit::harness::ToolInputLoops,
}

impl BreakerInner {
    pub(super) fn lock_table(&self) -> MutexGuard<'_, BreakerTable> {
        self.table
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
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
        let mut table = self.inner.lock_table();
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
                Ok(CircuitPermit::new(
                    self.inner.clone(),
                    key,
                    false,
                    entry.epoch,
                ))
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
                Ok(CircuitPermit::new(
                    self.inner.clone(),
                    key,
                    true,
                    entry.epoch,
                ))
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => {
                if *in_flight < config.half_open_max_probes {
                    *in_flight += 1;
                    entry.last_activity = now;
                    Ok(CircuitPermit::new(
                        self.inner.clone(),
                        key,
                        true,
                        entry.epoch,
                    ))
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
        let table = self.inner.lock_table();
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
        let table = self.inner.lock_table();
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
        let mut table = self.inner.lock_table();
        table.entries.remove(key);
    }
}

pub(super) fn prune_failures(failures: &mut VecDeque<Instant>, window: Duration, now: Instant) {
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
