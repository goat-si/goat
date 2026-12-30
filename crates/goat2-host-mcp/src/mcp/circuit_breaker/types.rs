//! Configuration, key, error, and observability snapshot types for [`super::McpCircuitBreaker`].

use std::fmt;
use std::time::Duration;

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

/// Validated configuration for [`super::McpCircuitBreaker`].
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

/// Aggregate observability counters for [`super::McpCircuitBreaker`].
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
