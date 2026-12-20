//! Isolated pre-compaction readiness policy, concurrency deduplication, and per-instance failure
//! latch for Pi-family sessions.
//!
//! When context usage reaches or exceeds the configured threshold (default 85%), pre-turn
//! compaction runs via the active Pi RPC channel before the next user turn starts, respecting user
//! opt-outs, enforcing at most one in-flight pre-compaction per session, bounding execution time,
//! and latching unsupported CLI versions per provider instance so older versions degrade silently
//! to normal turns without repeated errors.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

/// Default context-window usage threshold percentage (`85%`) at or above which pre-turn compaction
/// runs automatically when enabled.
pub const DEFAULT_PRE_COMPACTION_THRESHOLD_PCT: u8 = 85;

/// Default bounded timeout for a single pre-compaction attempt.
pub const DEFAULT_PRE_COMPACTION_TIMEOUT: Duration = Duration::from_secs(30);

const MIN_TIMEOUT: Duration = Duration::from_millis(1);
const MAX_ERROR_SCAN_CHARS: usize = 512;

/// Environment variable names that disable Pi pre-turn compaction when set to a truthy value.
const OPT_OUT_ENV_VARS: &[&str] = &["GOAT_PI_DISABLE_PRE_COMPACTION", "PI_DISABLE_AUTO_COMPACT"];

/// Launch flag names that disable Pi pre-turn compaction unless explicitly set to a falsy value.
const OPT_OUT_FLAGS: &[&str] = &["--no-auto-compact", "--disable-auto-compact"];

const UNSUPPORTED_RPC_PHRASES: &[&str] = &[
    "unknown command",
    "unsupported",
    "not supported",
    "not implemented",
    "invalid command",
    "unrecognized command",
    "unknown request",
    "method not found",
    "command not found",
    "does not support compact",
];

/// Observed context-window occupancy for a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContextUsageSnapshot {
    pub used_tokens: u64,
    pub context_window: u64,
}

/// Policy governing whether and how pre-turn compaction runs for a Pi session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreCompactionPolicy {
    pub enabled: bool,
    pub threshold_pct: u8,
    pub timeout: Duration,
}

impl Default for PreCompactionPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold_pct: DEFAULT_PRE_COMPACTION_THRESHOLD_PCT,
            timeout: DEFAULT_PRE_COMPACTION_TIMEOUT,
        }
    }
}

impl PreCompactionPolicy {
    /// Construct a policy with safe clamped bounds (`threshold_pct` in `1..=100`, `timeout >= 1ms`).
    #[must_use]
    pub fn new(enabled: bool, threshold_pct: u8, timeout: Duration) -> Self {
        Self {
            enabled,
            threshold_pct: threshold_pct.clamp(1, 100),
            timeout: timeout.max(MIN_TIMEOUT),
        }
    }

    /// Derive a policy from raw Pi launch arguments, raw launch env (before `GOAT_*` child
    /// stripping), and the host process environment.
    #[must_use]
    pub fn from_launch(args: &[String], launch_env: &BTreeMap<String, String>) -> Self {
        Self::from_launch_with_host_env(args, launch_env, |key| std::env::var_os(key))
    }

    /// Pure constructor accepting an injectable host-environment lookup for deterministic tests.
    #[must_use]
    pub fn from_launch_with_host_env<F>(
        args: &[String],
        launch_env: &BTreeMap<String, String>,
        host_env: F,
    ) -> Self
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let mut enabled = true;

        for key in OPT_OUT_ENV_VARS {
            if let Some(val) = host_env(key)
                && is_truthy(&val.to_string_lossy())
            {
                enabled = false;
            }
            if let Some(val) = launch_env.get(*key) {
                if is_truthy(val) {
                    enabled = false;
                } else if is_falsy(val) {
                    // Explicit falsy override in launch env keeps default enabled unless another
                    // flag/var disables it.
                }
            }
        }

        for arg in args {
            if let Some((flag, value)) = arg.split_once('=') {
                if OPT_OUT_FLAGS.contains(&flag) && is_truthy(value) {
                    enabled = false;
                }
            } else if OPT_OUT_FLAGS.contains(&arg.as_str()) {
                enabled = false;
            }
        }

        Self::new(
            enabled,
            DEFAULT_PRE_COMPACTION_THRESHOLD_PCT,
            DEFAULT_PRE_COMPACTION_TIMEOUT,
        )
    }

    /// Returns `true` when `usage` is at or above `self.threshold_pct` of `usage.context_window`.
    /// Uses `u128` integer math to prevent overflow and returns `false` when `context_window == 0`.
    #[must_use]
    pub fn should_trigger(&self, usage: ContextUsageSnapshot) -> bool {
        if !self.enabled || usage.context_window == 0 {
            return false;
        }
        let threshold = u128::from(self.threshold_pct.clamp(1, 100));
        u128::from(usage.used_tokens).saturating_mul(100)
            >= u128::from(usage.context_window).saturating_mul(threshold)
    }
}

fn is_truthy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn is_falsy(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off" | ""
    )
}

/// Parameters passed to a [`PreCompactionRunner`] invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreCompactionRequest {
    pub provider_instance_id: String,
    pub session_key: String,
    pub usage: ContextUsageSnapshot,
    pub timeout: Duration,
}

/// Structured result of a successful pre-compaction run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PreCompactionReport {
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
}

/// Fixed-category runner failure. Never carries raw engine error strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreCompactionRunError {
    /// CLI/RPC version does not support compaction; trips the per-instance latch.
    Unsupported,
    /// Compaction was declined for a session/transient reason; does not trip the latch.
    Rejected,
    /// Transport or process failure; does not trip the latch.
    Transport,
    /// Runner timed out internally; does not trip the latch.
    TimedOut,
    /// P0-01.8 send gate refused writes (memory withdrawn); must abort turn without latching.
    SendRefused,
}

/// Reason pre-compaction was skipped without invoking the runner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    Disabled,
    BelowThreshold,
    AlreadyInFlight,
    UnsupportedLatched,
}

/// Final outcome of [`PreCompactionCoordinator::maybe_pre_compact`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreCompactionOutcome {
    Compacted(PreCompactionReport),
    Skipped(SkipReason),
    TimedOut,
    UnsupportedLatched,
    Failed(&'static str),
    SendRefused,
}

/// Pluggable timeout clock for deterministic testing.
#[async_trait]
pub trait PreCompactionClock: Send + Sync {
    async fn wait_timeout(&self, duration: Duration);
}

/// Pluggable compaction executor (live Pi RPC or fake test runner).
#[async_trait]
pub trait PreCompactionRunner: Send + Sync {
    async fn run_compact(
        &self,
        request: &PreCompactionRequest,
    ) -> Result<PreCompactionReport, PreCompactionRunError>;
}

/// Production clock backed by `tokio::time::sleep`.
pub struct TokioPreCompactionClock;

#[async_trait]
impl PreCompactionClock for TokioPreCompactionClock {
    async fn wait_timeout(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

struct InFlightGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    key: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.set.lock().unwrap_or_else(|p| p.into_inner());
        guard.remove(&self.key);
    }
}

/// Coordinates per-session pre-compaction concurrency deduplication, bounded timeout enforcement,
/// and per-provider-instance unsupported-version latching.
pub struct PreCompactionCoordinator {
    clock: Arc<dyn PreCompactionClock>,
    in_flight: Mutex<HashSet<String>>,
    unsupported_instances: Mutex<HashSet<String>>,
}

impl Default for PreCompactionCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl PreCompactionCoordinator {
    /// Construct a coordinator using [`TokioPreCompactionClock`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_clock(Arc::new(TokioPreCompactionClock))
    }

    /// Construct a coordinator with a custom deterministic [`PreCompactionClock`].
    #[must_use]
    pub fn with_clock(clock: Arc<dyn PreCompactionClock>) -> Self {
        Self {
            clock,
            in_flight: Mutex::new(HashSet::new()),
            unsupported_instances: Mutex::new(HashSet::new()),
        }
    }

    /// Returns `true` if `provider_instance_id` has been latched as unsupported.
    #[must_use]
    pub fn is_unsupported_latched(&self, provider_instance_id: &str) -> bool {
        let guard = self
            .unsupported_instances
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.contains(provider_instance_id)
    }

    fn latch_unsupported(&self, provider_instance_id: &str) {
        let mut guard = self
            .unsupported_instances
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.insert(provider_instance_id.to_owned());
    }

    fn try_acquire_in_flight(&self, session_key: &str) -> Option<InFlightGuard<'_>> {
        let mut guard = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
        if guard.insert(session_key.to_owned()) {
            Some(InFlightGuard {
                set: &self.in_flight,
                key: session_key.to_owned(),
            })
        } else {
            None
        }
    }

    /// Evaluate policy, latch, and concurrency guard, then execute bounded pre-compaction when due.
    pub async fn maybe_pre_compact(
        &self,
        policy: &PreCompactionPolicy,
        provider_instance_id: &str,
        session_key: &str,
        usage: ContextUsageSnapshot,
        runner: &dyn PreCompactionRunner,
    ) -> PreCompactionOutcome {
        if !policy.enabled {
            return PreCompactionOutcome::Skipped(SkipReason::Disabled);
        }
        if !policy.should_trigger(usage) {
            return PreCompactionOutcome::Skipped(SkipReason::BelowThreshold);
        }
        if self.is_unsupported_latched(provider_instance_id) {
            return PreCompactionOutcome::Skipped(SkipReason::UnsupportedLatched);
        }
        let Some(_slot_guard) = self.try_acquire_in_flight(session_key) else {
            return PreCompactionOutcome::Skipped(SkipReason::AlreadyInFlight);
        };

        let timeout = policy.timeout.max(MIN_TIMEOUT);
        let request = PreCompactionRequest {
            provider_instance_id: provider_instance_id.to_owned(),
            session_key: session_key.to_owned(),
            usage,
            timeout,
        };

        let result = tokio::select! {
            biased;
            res = runner.run_compact(&request) => res,
            () = self.clock.wait_timeout(timeout) => return PreCompactionOutcome::TimedOut,
        };

        match result {
            Ok(report) => PreCompactionOutcome::Compacted(report),
            Err(PreCompactionRunError::Unsupported) => {
                self.latch_unsupported(provider_instance_id);
                PreCompactionOutcome::UnsupportedLatched
            }
            Err(PreCompactionRunError::SendRefused) => PreCompactionOutcome::SendRefused,
            Err(PreCompactionRunError::TimedOut) => PreCompactionOutcome::TimedOut,
            Err(PreCompactionRunError::Rejected) => PreCompactionOutcome::Failed("rejected"),
            Err(PreCompactionRunError::Transport) => PreCompactionOutcome::Failed("transport"),
        }
    }
}

/// Classify a raw Pi RPC error string into a fixed [`PreCompactionRunError`] category using a
/// bounded lowercase prefix, never retaining or returning the raw message text.
#[must_use]
pub fn classify_rpc_compact_error(raw_message: &str) -> PreCompactionRunError {
    let prefix: String = raw_message
        .chars()
        .take(MAX_ERROR_SCAN_CHARS)
        .collect::<String>()
        .to_ascii_lowercase();
    if UNSUPPORTED_RPC_PHRASES
        .iter()
        .any(|phrase| prefix.contains(phrase))
    {
        PreCompactionRunError::Unsupported
    } else {
        PreCompactionRunError::Rejected
    }
}

/// Extract optional token counts from a Pi RPC `compact` response payload.
#[must_use]
pub(super) fn extract_compact_report(data: &Value) -> PreCompactionReport {
    let token_u64 = |v: &Value, key: &str| {
        v.get(key)
            .and_then(Value::as_f64)
            .map(|n| n.trunc().max(0.0))
            .filter(|n| *n <= 9_007_199_254_740_991.0)
            .map(|n| n as u64)
    };
    let container = data.get("result").filter(|v| v.is_object()).unwrap_or(data);
    PreCompactionReport {
        tokens_before: token_u64(container, "tokensBefore"),
        tokens_after: token_u64(container, "estimatedTokensAfter")
            .or_else(|| token_u64(container, "tokensAfter")),
    }
}
