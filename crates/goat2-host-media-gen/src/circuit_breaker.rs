//! Bounded per-provider circuit breaker for official BYOK media APIs (`openai`, `google`, `xai`).
//!
//! Protects callers from cascading latency and repeated failing requests when an upstream BYOK
//! vendor is degraded, rate-limited, or rejecting credentials. Every transition is exposed in
//! deterministic `*_at(now)` form so unit tests run with zero wall-clock sleeps.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{MediaProviderCircuitState, MediaProviderCircuitStatus};

/// Default failure count within [`DEFAULT_FAILURE_WINDOW`] that opens a provider circuit.
pub const DEFAULT_FAILURE_THRESHOLD: usize = 3;

/// Default sliding window for counting upstream provider failures (2 minutes).
pub const DEFAULT_FAILURE_WINDOW: Duration = Duration::from_secs(120);

/// Default open-state cooldown before admitting a half-open probe (60 seconds).
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(60);

/// Hard upper bound on circuit cooldown so an open circuit is always bounded (10 minutes).
pub const MAX_COOLDOWN: Duration = Duration::from_secs(600);

/// Default concurrent probes admitted in `HalfOpen` state.
pub const DEFAULT_HALF_OPEN_MAX_PROBES: usize = 1;

/// Default consecutive probe successes needed to close a `HalfOpen` circuit.
pub const DEFAULT_HALF_OPEN_SUCCESS_THRESHOLD: usize = 1;

/// Default bounded capacity of tracked provider keys.
pub const DEFAULT_MAX_TRACKED_PROVIDERS: usize = 64;

const MAX_SUMMARY_CHARS: usize = 200;

/// Configuration validation error for [`ByokCircuitConfig`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ByokCircuitConfigError {
    #[error("failure_threshold must be >= 1")]
    ZeroFailureThreshold,
    #[error("window must be > 0")]
    ZeroWindow,
    #[error("cooldown must be > 0")]
    ZeroCooldown,
    #[error("cooldown must be <= {max_secs}s")]
    CooldownExceedsMax { max_secs: u64 },
    #[error("half_open_max_probes must be >= 1")]
    ZeroHalfOpenMaxProbes,
    #[error("half_open_success_threshold must be >= 1")]
    ZeroHalfOpenSuccessThreshold,
    #[error("max_tracked_providers must be >= 1")]
    ZeroMaxTrackedProviders,
}

/// Validated configuration for [`ByokCircuitBreaker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByokCircuitConfig {
    pub failure_threshold: usize,
    pub window: Duration,
    pub cooldown: Duration,
    pub half_open_max_probes: usize,
    pub half_open_success_threshold: usize,
    pub max_tracked_providers: usize,
}

impl Default for ByokCircuitConfig {
    fn default() -> Self {
        Self {
            failure_threshold: DEFAULT_FAILURE_THRESHOLD,
            window: DEFAULT_FAILURE_WINDOW,
            cooldown: DEFAULT_COOLDOWN,
            half_open_max_probes: DEFAULT_HALF_OPEN_MAX_PROBES,
            half_open_success_threshold: DEFAULT_HALF_OPEN_SUCCESS_THRESHOLD,
            max_tracked_providers: DEFAULT_MAX_TRACKED_PROVIDERS,
        }
    }
}

impl ByokCircuitConfig {
    pub fn validate(&self) -> Result<(), ByokCircuitConfigError> {
        if self.failure_threshold == 0 {
            return Err(ByokCircuitConfigError::ZeroFailureThreshold);
        }
        if self.window.is_zero() {
            return Err(ByokCircuitConfigError::ZeroWindow);
        }
        if self.cooldown.is_zero() {
            return Err(ByokCircuitConfigError::ZeroCooldown);
        }
        if self.cooldown > MAX_COOLDOWN {
            return Err(ByokCircuitConfigError::CooldownExceedsMax {
                max_secs: MAX_COOLDOWN.as_secs(),
            });
        }
        if self.half_open_max_probes == 0 {
            return Err(ByokCircuitConfigError::ZeroHalfOpenMaxProbes);
        }
        if self.half_open_success_threshold == 0 {
            return Err(ByokCircuitConfigError::ZeroHalfOpenSuccessThreshold);
        }
        if self.max_tracked_providers == 0 {
            return Err(ByokCircuitConfigError::ZeroMaxTrackedProviders);
        }
        Ok(())
    }
}

/// Structured fail-fast error returned when a BYOK provider circuit is open or saturated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByokCircuitOpen {
    pub provider: String,
    pub state: MediaProviderCircuitState,
    pub failure_count: u32,
    pub retry_after_ms: u64,
    pub last_error_code: Option<String>,
    pub last_error_summary: Option<String>,
}

impl ByokCircuitOpen {
    pub fn retry_after_secs_ceil(&self) -> u64 {
        if self.retry_after_ms == 0 {
            1
        } else {
            self.retry_after_ms.div_ceil(1000)
        }
    }
}

impl fmt::Display for ByokCircuitOpen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state_label = match self.state {
            MediaProviderCircuitState::Closed => "closed",
            MediaProviderCircuitState::Open => "open",
            MediaProviderCircuitState::HalfOpen => "half_open",
        };
        let retry_secs = self.retry_after_secs_ceil();
        write!(
            f,
            "BYOK provider '{}' circuit breaker is {} after {} recent failure(s); failing fast (retry after ~{}s)",
            self.provider, state_label, self.failure_count, retry_secs
        )?;
        if let Some(code) = self.last_error_code.as_deref() {
            write!(f, " [last_error={code}]")?;
        }
        if let Some(summary) = self.last_error_summary.as_deref() {
            write!(f, ": {summary}")?;
        }
        Ok(())
    }
}

/// Point-in-time operator view of a tracked BYOK provider circuit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByokCircuitSnapshot {
    pub provider: String,
    pub status: MediaProviderCircuitStatus,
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
    last_error_code: Option<String>,
    last_error_summary: Option<String>,
}

impl CircuitEntry {
    fn new_closed(now: Instant) -> Self {
        Self {
            state: EntryState::Closed {
                failures: VecDeque::new(),
            },
            last_activity: now,
            epoch: 0,
            last_error_code: None,
            last_error_summary: None,
        }
    }
}

struct BreakerTable {
    entries: HashMap<String, CircuitEntry>,
}

struct BreakerInner {
    config: ByokCircuitConfig,
    table: Mutex<BreakerTable>,
}

/// Thread-safe, bounded per-provider circuit breaker for BYOK media routes.
#[derive(Clone)]
pub struct ByokCircuitBreaker {
    inner: Arc<BreakerInner>,
}

impl fmt::Debug for ByokCircuitBreaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByokCircuitBreaker")
            .field("config", &self.inner.config)
            .finish()
    }
}

impl Default for ByokCircuitBreaker {
    fn default() -> Self {
        Self::from_config(ByokCircuitConfig::default())
    }
}

fn normalize_provider(provider: &str) -> String {
    provider.trim().to_ascii_lowercase()
}

fn sanitize_summary(raw: &str) -> Option<String> {
    let redacted = goat2_secret_redaction::redact_text(raw);
    let cleaned: String = redacted
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bounded: String = trimmed.chars().take(MAX_SUMMARY_CHARS).collect();
    Some(bounded)
}

fn prune_failures(failures: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while let Some(&oldest) = failures.front() {
        if now.saturating_duration_since(oldest) >= window {
            failures.pop_front();
        } else {
            break;
        }
    }
}

fn duration_to_u64_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl ByokCircuitBreaker {
    pub fn new(config: ByokCircuitConfig) -> Result<Self, ByokCircuitConfigError> {
        config.validate()?;
        Ok(Self::from_config(config))
    }

    fn from_config(config: ByokCircuitConfig) -> Self {
        Self {
            inner: Arc::new(BreakerInner {
                config,
                table: Mutex::new(BreakerTable {
                    entries: HashMap::new(),
                }),
            }),
        }
    }

    pub fn config(&self) -> &ByokCircuitConfig {
        &self.inner.config
    }

    /// Acquire a permit for a BYOK provider call at `Instant::now()`.
    pub fn acquire(&self, provider: &str) -> Result<ByokCircuitPermit, ByokCircuitOpen> {
        self.acquire_at(provider, Instant::now())
    }

    /// Acquire a permit for a BYOK provider call at a caller-supplied instant.
    pub fn acquire_at(
        &self,
        provider: &str,
        now: Instant,
    ) -> Result<ByokCircuitPermit, ByokCircuitOpen> {
        let key = normalize_provider(provider);
        let cfg = self.inner.config;
        let mut table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        Self::evict_if_needed(&mut table, &key, cfg.max_tracked_providers);
        let entry = table
            .entries
            .entry(key.clone())
            .or_insert_with(|| CircuitEntry::new_closed(now));
        entry.last_activity = now;

        // Transition Open -> HalfOpen once cooldown has elapsed.
        if let EntryState::Open {
            opened_at,
            failure_count,
        } = entry.state
            && now.saturating_duration_since(opened_at) >= cfg.cooldown
        {
            entry.state = EntryState::HalfOpen {
                failure_count,
                in_flight: 0,
                consecutive_successes: 0,
            };
        }

        match &mut entry.state {
            EntryState::Closed { failures } => {
                prune_failures(failures, now, cfg.window);
                let epoch = entry.epoch;
                Ok(ByokCircuitPermit {
                    breaker: self.clone(),
                    provider: key,
                    epoch,
                    is_half_open_probe: false,
                    settled: false,
                })
            }
            EntryState::Open {
                opened_at,
                failure_count,
            } => {
                let elapsed = now.saturating_duration_since(*opened_at);
                let remaining = cfg.cooldown.saturating_sub(elapsed);
                Err(ByokCircuitOpen {
                    provider: key,
                    state: MediaProviderCircuitState::Open,
                    failure_count: u32::try_from(*failure_count).unwrap_or(u32::MAX),
                    retry_after_ms: duration_to_u64_ms(remaining),
                    last_error_code: entry.last_error_code.clone(),
                    last_error_summary: entry.last_error_summary.clone(),
                })
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => {
                if *in_flight < cfg.half_open_max_probes {
                    *in_flight += 1;
                    let epoch = entry.epoch;
                    Ok(ByokCircuitPermit {
                        breaker: self.clone(),
                        provider: key,
                        epoch,
                        is_half_open_probe: true,
                        settled: false,
                    })
                } else {
                    Err(ByokCircuitOpen {
                        provider: key,
                        state: MediaProviderCircuitState::HalfOpen,
                        failure_count: u32::try_from(*failure_count).unwrap_or(u32::MAX),
                        retry_after_ms: duration_to_u64_ms(cfg.cooldown),
                        last_error_code: entry.last_error_code.clone(),
                        last_error_summary: entry.last_error_summary.clone(),
                    })
                }
            }
        }
    }

    /// True when `provider` is currently in `Open` state with remaining cooldown (or saturated `HalfOpen`).
    pub fn is_open(&self, provider: &str) -> bool {
        self.is_open_at(provider, Instant::now())
    }

    pub fn is_open_at(&self, provider: &str, now: Instant) -> bool {
        let key = normalize_provider(provider);
        let cfg = self.inner.config;
        let table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = table.entries.get(&key) else {
            return false;
        };
        match &entry.state {
            EntryState::Closed { .. } => false,
            EntryState::Open { opened_at, .. } => {
                now.saturating_duration_since(*opened_at) < cfg.cooldown
            }
            EntryState::HalfOpen { in_flight, .. } => *in_flight >= cfg.half_open_max_probes,
        }
    }

    /// Point-in-time operator state for one provider at `Instant::now()`.
    pub fn snapshot(&self, provider: &str) -> Option<MediaProviderCircuitStatus> {
        self.snapshot_at(provider, Instant::now())
    }

    pub fn snapshot_at(&self, provider: &str, now: Instant) -> Option<MediaProviderCircuitStatus> {
        let key = normalize_provider(provider);
        let cfg = self.inner.config;
        let table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let entry = table.entries.get(&key)?;
        Some(Self::status_for_entry(entry, now, cfg))
    }

    /// Point-in-time operator state for all tracked providers.
    pub fn snapshots(&self) -> Vec<ByokCircuitSnapshot> {
        self.snapshots_at(Instant::now())
    }

    pub fn snapshots_at(&self, now: Instant) -> Vec<ByokCircuitSnapshot> {
        let cfg = self.inner.config;
        let table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<ByokCircuitSnapshot> = table
            .entries
            .iter()
            .map(|(provider, entry)| ByokCircuitSnapshot {
                provider: provider.clone(),
                status: Self::status_for_entry(entry, now, cfg),
            })
            .collect();
        out.sort_by(|a, b| a.provider.cmp(&b.provider));
        out
    }

    /// Immediately reset `provider`'s circuit to clean `Closed` (e.g. after key rotation or operator toggle).
    pub fn reset(&self, provider: &str) {
        let key = normalize_provider(provider);
        let mut table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = table.entries.get_mut(&key) {
            entry.epoch = entry.epoch.wrapping_add(1);
            entry.state = EntryState::Closed {
                failures: VecDeque::new(),
            };
            entry.last_error_code = None;
            entry.last_error_summary = None;
            entry.last_activity = Instant::now();
        }
    }

    fn status_for_entry(
        entry: &CircuitEntry,
        now: Instant,
        cfg: ByokCircuitConfig,
    ) -> MediaProviderCircuitStatus {
        match &entry.state {
            EntryState::Closed { failures } => {
                let count = failures
                    .iter()
                    .filter(|&&ts| now.saturating_duration_since(ts) < cfg.window)
                    .count();
                MediaProviderCircuitStatus {
                    state: MediaProviderCircuitState::Closed,
                    failure_count: u32::try_from(count).unwrap_or(u32::MAX),
                    retry_after_ms: None,
                    last_error_code: (count > 0).then(|| entry.last_error_code.clone()).flatten(),
                    last_error_summary: (count > 0)
                        .then(|| entry.last_error_summary.clone())
                        .flatten(),
                }
            }
            EntryState::Open {
                opened_at,
                failure_count,
            } => {
                let elapsed = now.saturating_duration_since(*opened_at);
                if elapsed >= cfg.cooldown {
                    MediaProviderCircuitStatus {
                        state: MediaProviderCircuitState::HalfOpen,
                        failure_count: u32::try_from(*failure_count).unwrap_or(u32::MAX),
                        retry_after_ms: None,
                        last_error_code: entry.last_error_code.clone(),
                        last_error_summary: entry.last_error_summary.clone(),
                    }
                } else {
                    let remaining = cfg.cooldown.saturating_sub(elapsed);
                    MediaProviderCircuitStatus {
                        state: MediaProviderCircuitState::Open,
                        failure_count: u32::try_from(*failure_count).unwrap_or(u32::MAX),
                        retry_after_ms: Some(duration_to_u64_ms(remaining)),
                        last_error_code: entry.last_error_code.clone(),
                        last_error_summary: entry.last_error_summary.clone(),
                    }
                }
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => MediaProviderCircuitStatus {
                state: MediaProviderCircuitState::HalfOpen,
                failure_count: u32::try_from(*failure_count).unwrap_or(u32::MAX),
                retry_after_ms: (*in_flight >= cfg.half_open_max_probes)
                    .then(|| duration_to_u64_ms(cfg.cooldown)),
                last_error_code: entry.last_error_code.clone(),
                last_error_summary: entry.last_error_summary.clone(),
            },
        }
    }

    fn evict_if_needed(table: &mut BreakerTable, incoming: &str, max: usize) {
        if table.entries.contains_key(incoming) || table.entries.len() < max {
            return;
        }
        if let Some(oldest_key) = table
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_activity)
            .map(|(k, _)| k.clone())
        {
            table.entries.remove(&oldest_key);
        }
    }

    fn finish_success(&self, provider: &str, epoch: u64, is_half_open_probe: bool, now: Instant) {
        let cfg = self.inner.config;
        let mut table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = table.entries.get_mut(provider) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if is_half_open_probe {
                    return;
                }
                entry.last_activity = now;
                failures.clear();
                entry.last_error_code = None;
                entry.last_error_summary = None;
            }
            EntryState::HalfOpen {
                in_flight,
                consecutive_successes,
                ..
            } => {
                if !is_half_open_probe {
                    return;
                }
                entry.last_activity = now;
                *in_flight = in_flight.saturating_sub(1);
                *consecutive_successes = consecutive_successes.saturating_add(1);
                if *consecutive_successes >= cfg.half_open_success_threshold {
                    entry.state = EntryState::Closed {
                        failures: VecDeque::new(),
                    };
                    entry.epoch = entry.epoch.wrapping_add(1);
                    entry.last_error_code = None;
                    entry.last_error_summary = None;
                }
            }
            EntryState::Open { .. } => {}
        }
    }

    fn finish_failure(
        &self,
        provider: &str,
        epoch: u64,
        is_half_open_probe: bool,
        now: Instant,
        error_code: &str,
        error_summary: &str,
    ) {
        let cfg = self.inner.config;
        let mut table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = table.entries.get_mut(provider) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if is_half_open_probe {
                    return;
                }
                entry.last_activity = now;
                entry.last_error_code = Some(error_code.to_owned());
                entry.last_error_summary = sanitize_summary(error_summary);
                prune_failures(failures, now, cfg.window);
                failures.push_back(now);
                let count = failures.len();
                if count >= cfg.failure_threshold {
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
                if !is_half_open_probe {
                    return;
                }
                entry.last_activity = now;
                entry.last_error_code = Some(error_code.to_owned());
                entry.last_error_summary = sanitize_summary(error_summary);
                *in_flight = in_flight.saturating_sub(1);
                let next_count = failure_count.saturating_add(1);
                entry.state = EntryState::Open {
                    opened_at: now,
                    failure_count: next_count,
                };
                entry.epoch = entry.epoch.wrapping_add(1);
            }
            EntryState::Open { .. } => {}
        }
    }

    fn finish_neutral(&self, provider: &str, epoch: u64, is_half_open_probe: bool, now: Instant) {
        let mut table = self.inner.table.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = table.entries.get_mut(provider) else {
            return;
        };
        if entry.epoch != epoch {
            return;
        }
        entry.last_activity = now;
        if is_half_open_probe && let EntryState::HalfOpen { in_flight, .. } = &mut entry.state {
            *in_flight = in_flight.saturating_sub(1);
        }
    }
}

/// RAII call permit issued by [`ByokCircuitBreaker::acquire`].
///
/// Dropping a permit without calling [`Self::record_success`] or [`Self::record_failure`] releases
/// any half-open probe slot neutrally so cancelled futures or client/content errors never deadlock
/// or falsely trip the breaker.
pub struct ByokCircuitPermit {
    breaker: ByokCircuitBreaker,
    provider: String,
    epoch: u64,
    is_half_open_probe: bool,
    settled: bool,
}

impl ByokCircuitPermit {
    pub fn record_success(mut self) {
        self.settled = true;
        self.breaker.finish_success(
            &self.provider,
            self.epoch,
            self.is_half_open_probe,
            Instant::now(),
        );
    }

    pub fn record_success_at(mut self, now: Instant) {
        self.settled = true;
        self.breaker
            .finish_success(&self.provider, self.epoch, self.is_half_open_probe, now);
    }

    pub fn record_failure(mut self, error_code: &str, error_summary: &str) {
        self.settled = true;
        self.breaker.finish_failure(
            &self.provider,
            self.epoch,
            self.is_half_open_probe,
            Instant::now(),
            error_code,
            error_summary,
        );
    }

    pub fn record_failure_at(mut self, now: Instant, error_code: &str, error_summary: &str) {
        self.settled = true;
        self.breaker.finish_failure(
            &self.provider,
            self.epoch,
            self.is_half_open_probe,
            now,
            error_code,
            error_summary,
        );
    }

    /// Release this permit without affecting circuit health (used for client/content errors).
    pub fn release_neutral(mut self) {
        self.settled = true;
        self.breaker.finish_neutral(
            &self.provider,
            self.epoch,
            self.is_half_open_probe,
            Instant::now(),
        );
    }

    pub fn release_neutral_at(mut self, now: Instant) {
        self.settled = true;
        self.breaker
            .finish_neutral(&self.provider, self.epoch, self.is_half_open_probe, now);
    }
}

impl Drop for ByokCircuitPermit {
    fn drop(&mut self) {
        if !self.settled {
            self.breaker.finish_neutral(
                &self.provider,
                self.epoch,
                self.is_half_open_probe,
                Instant::now(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_config() -> ByokCircuitConfig {
        ByokCircuitConfig {
            failure_threshold: 3,
            window: Duration::from_secs(60),
            cooldown: Duration::from_secs(30),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_providers: 8,
        }
    }

    #[test]
    fn config_rejects_zero_and_unbounded_cooldown() {
        assert_eq!(
            ByokCircuitBreaker::new(ByokCircuitConfig {
                failure_threshold: 0,
                ..test_config()
            })
            .unwrap_err(),
            ByokCircuitConfigError::ZeroFailureThreshold
        );
        assert_eq!(
            ByokCircuitBreaker::new(ByokCircuitConfig {
                cooldown: Duration::ZERO,
                ..test_config()
            })
            .unwrap_err(),
            ByokCircuitConfigError::ZeroCooldown
        );
        assert_eq!(
            ByokCircuitBreaker::new(ByokCircuitConfig {
                cooldown: MAX_COOLDOWN + Duration::from_secs(1),
                ..test_config()
            })
            .unwrap_err(),
            ByokCircuitConfigError::CooldownExceedsMax {
                max_secs: MAX_COOLDOWN.as_secs()
            }
        );
    }

    #[test]
    fn closed_to_open_to_half_open_to_closed_with_deterministic_clock() {
        let breaker = ByokCircuitBreaker::new(test_config()).unwrap();
        let t0 = Instant::now();

        for i in 0..3 {
            let permit = breaker
                .acquire_at("openai", t0 + Duration::from_secs(i))
                .unwrap();
            permit.record_failure_at(
                t0 + Duration::from_secs(i),
                "provider_error",
                "upstream 503",
            );
        }
        assert!(breaker.is_open_at("openai", t0 + Duration::from_secs(3)));

        // Fail-fast during cooldown.
        let open_err = breaker
            .acquire_at("openai", t0 + Duration::from_secs(10))
            .err()
            .expect("circuit must fail fast while open");
        assert_eq!(open_err.state, MediaProviderCircuitState::Open);
        assert_eq!(open_err.failure_count, 3);
        assert_eq!(open_err.retry_after_ms, 22_000);
        assert_eq!(open_err.last_error_code.as_deref(), Some("provider_error"));

        // After cooldown elapses, exactly one half-open probe is admitted.
        let t_probe = t0 + Duration::from_secs(33);
        let probe = breaker.acquire_at("openai", t_probe).unwrap();
        let second = breaker.acquire_at("openai", t_probe).err().unwrap();
        assert_eq!(second.state, MediaProviderCircuitState::HalfOpen);

        // Probe succeeds -> circuit closes cleanly.
        probe.record_success_at(t_probe + Duration::from_secs(1));
        assert!(!breaker.is_open_at("openai", t_probe + Duration::from_secs(1)));
        let snap = breaker
            .snapshot_at("openai", t_probe + Duration::from_secs(1))
            .unwrap();
        assert_eq!(snap.state, MediaProviderCircuitState::Closed);
        assert_eq!(snap.failure_count, 0);
        assert_eq!(snap.last_error_code, None);
    }

    #[test]
    fn half_open_neutral_release_frees_probe_slot_without_reopening() {
        let breaker = ByokCircuitBreaker::new(test_config()).unwrap();
        let t0 = Instant::now();
        for i in 0..3 {
            let p = breaker
                .acquire_at("google", t0 + Duration::from_secs(i))
                .unwrap();
            p.record_failure_at(t0 + Duration::from_secs(i), "upstream_timeout", "timed out");
        }
        let t_probe = t0 + Duration::from_secs(40);
        let probe = breaker.acquire_at("google", t_probe).unwrap();
        probe.release_neutral_at(t_probe + Duration::from_secs(1));

        // Slot is free again and state stayed HalfOpen (did NOT reopen into a fresh 30s cooldown).
        let snap = breaker
            .snapshot_at("google", t_probe + Duration::from_secs(1))
            .unwrap();
        assert_eq!(snap.state, MediaProviderCircuitState::HalfOpen);
        assert_eq!(snap.retry_after_ms, None);
        let next_probe = breaker
            .acquire_at("google", t_probe + Duration::from_secs(2))
            .expect("neutral release must free half-open slot");
        next_probe.record_success_at(t_probe + Duration::from_secs(3));
        assert_eq!(
            breaker
                .snapshot_at("google", t_probe + Duration::from_secs(3))
                .unwrap()
                .state,
            MediaProviderCircuitState::Closed
        );
    }

    #[test]
    fn half_open_failure_reopens_circuit_and_reset_clears_it_immediately() {
        let breaker = ByokCircuitBreaker::new(test_config()).unwrap();
        let t0 = Instant::now();
        for i in 0..3 {
            let p = breaker
                .acquire_at("xai", t0 + Duration::from_secs(i))
                .unwrap();
            p.record_failure_at(t0 + Duration::from_secs(i), "quota_exceeded", "429");
        }
        let t_probe = t0 + Duration::from_secs(40);
        let probe = breaker.acquire_at("xai", t_probe).unwrap();
        probe.record_failure_at(
            t_probe + Duration::from_secs(1),
            "provider_error",
            "Bearer sk-secret-1234567890abcdef failed",
        );

        let err = breaker
            .acquire_at("xai", t_probe + Duration::from_secs(2))
            .err()
            .expect("failed half-open probe must reopen");
        assert_eq!(err.state, MediaProviderCircuitState::Open);
        assert!(
            !err.last_error_summary
                .as_deref()
                .unwrap_or_default()
                .contains("sk-secret-1234567890abcdef"),
            "error summary must redact API keys"
        );

        // Operator reset (e.g. key rotation) immediately closes the circuit.
        breaker.reset("xai");
        assert!(!breaker.is_open_at("xai", t_probe + Duration::from_secs(3)));
        assert!(
            breaker
                .acquire_at("xai", t_probe + Duration::from_secs(3))
                .is_ok()
        );
    }

    #[test]
    fn sliding_window_expires_old_failures_before_tripping() {
        let breaker = ByokCircuitBreaker::new(test_config()).unwrap();
        let t0 = Instant::now();
        breaker
            .acquire_at("openai", t0)
            .unwrap()
            .record_failure_at(t0, "provider_error", "err 1");
        breaker
            .acquire_at("openai", t0 + Duration::from_secs(10))
            .unwrap()
            .record_failure_at(t0 + Duration::from_secs(10), "provider_error", "err 2");
        // After 75s, both earlier failures (at t0 and t0+10s) have aged out of the 60s window.
        let t_later = t0 + Duration::from_secs(75);
        breaker
            .acquire_at("openai", t_later)
            .unwrap()
            .record_failure_at(t_later, "provider_error", "err 3");
        assert!(!breaker.is_open_at("openai", t_later));
        assert_eq!(
            breaker
                .snapshot_at("openai", t_later)
                .unwrap()
                .failure_count,
            1
        );
    }

    #[test]
    fn stale_pre_outage_permits_never_corrupt_open_half_open_or_recovered_state() {
        let breaker = ByokCircuitBreaker::new(test_config()).unwrap();
        let t0 = Instant::now();

        // Long-running video jobs acquire permits while Closed (epoch 0).
        let stale_ok = breaker.acquire_at("xai", t0).unwrap();
        let stale_err_open = breaker.acquire_at("xai", t0).unwrap();
        let stale_err_half_open = breaker.acquire_at("xai", t0).unwrap();
        let stale_err_recovered = breaker.acquire_at("xai", t0).unwrap();

        // Three other calls fail and open the circuit (epoch -> 1).
        for i in 0..3 {
            let ti = t0 + Duration::from_secs(i + 1);
            breaker.acquire_at("xai", ti).unwrap().record_failure_at(
                ti,
                "provider_error",
                "HTTP 503",
            );
        }
        assert!(breaker.is_open_at("xai", t0 + Duration::from_secs(5)));

        // Stale failure settling while Open must not overwrite last_error_summary or state.
        stale_err_open.record_failure_at(
            t0 + Duration::from_secs(6),
            "stale_code",
            "stale pre-outage error",
        );
        let snap_open = breaker
            .snapshot_at("xai", t0 + Duration::from_secs(6))
            .unwrap();
        assert_eq!(snap_open.state, MediaProviderCircuitState::Open);
        assert_eq!(snap_open.last_error_code.as_deref(), Some("provider_error"));

        // After cooldown, acquire real HalfOpen probe.
        let t_probe = t0 + Duration::from_secs(35);
        let real_probe = breaker.acquire_at("xai", t_probe).unwrap();

        // Stale pre-outage permits settling Ok or Err during HalfOpen must be ignored.
        stale_ok.record_success_at(t_probe + Duration::from_secs(1));
        stale_err_half_open.record_failure_at(
            t_probe + Duration::from_secs(2),
            "stale_code",
            "stale error",
        );
        let snap_ho = breaker
            .snapshot_at("xai", t_probe + Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            snap_ho.state,
            MediaProviderCircuitState::HalfOpen,
            "stale pre-outage permits must neither close nor reopen HalfOpen"
        );

        // Real probe succeeds -> Closed (epoch -> 2).
        real_probe.record_success_at(t_probe + Duration::from_secs(3));
        // Another stale pre-outage permit failing after recovery must not count against new window.
        stale_err_recovered.record_failure_at(
            t_probe + Duration::from_secs(4),
            "stale_code",
            "very late failure",
        );
        let snap_closed = breaker
            .snapshot_at("xai", t_probe + Duration::from_secs(4))
            .unwrap();
        assert_eq!(snap_closed.state, MediaProviderCircuitState::Closed);
        assert_eq!(snap_closed.failure_count, 0);
        assert_eq!(snap_closed.last_error_code, None);
    }
}
