//! Deterministic bounded crash-restart supervisor FSM for external stdio MCP servers
//! (PRD Part 2 §5).
//!
//! State machine:
//! - `Stopped` → `Starting` (first tool call or subscription)
//! - `Starting` → `Running` (sandbox ready & MCP `initialize` handshake ok)
//! - `Starting` → `FailedClosed` (sandbox/env setup failure — NEVER falls back to unsandboxed mode)
//! - `Running` → `IdleStopping` → `Stopped` (idle TTL elapsed AND 0 in-flight calls/subscriptions)
//! - `Running` | `Starting` → `Crashed` (unexpected exit / EOF / protocol fatal)
//! - `Crashed` → `Starting` (if `restarts_in_10m < 5` and exponential backoff elapsed)
//! - `Crashed` → `Quarantined` (if `restarts_in_10m >= 5` inside the rolling 600 s window)
//! - `Quarantined` | `FailedClosed` → `Starting` (ONLY on explicit manual Restart/reset action;
//!   prunes crash timestamps older than 600 s cleanly)
//!
//! While `Quarantined` or `FailedClosed`, every tool call immediately fails closed with a typed
//! error (`McpServerQuarantined` / `McpServerFailedClosed`) and clear operator diagnostic — never
//! infinite crash-looping or silently degrading to unsandboxed execution.
//!
//! Every transition is exposed in deterministic `*_at(..., now: Instant)` form for zero-sleep
//! unit tests alongside `Instant::now()` wrappers for production callers.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

/// Stable error code when a stdio MCP server is quarantined after exceeding `5/10min` crashes.
pub const ERR_MCP_SERVER_QUARANTINED: &str = "mcp_server_quarantined";

/// Stable error code when a stdio MCP server failed sandbox/env setup and failed closed.
pub const ERR_MCP_SERVER_FAILED_CLOSED: &str = "mcp_server_failed_closed";

/// Stable error code when a crashed server is waiting out exponential restart backoff.
pub const ERR_MCP_SERVER_BACKOFF_ACTIVE: &str = "mcp_server_backoff_active";

/// Stable error code when the supervisor server table is full of active/quarantined servers.
pub const ERR_MCP_SUPERVISOR_CAPACITY: &str = "mcp_supervisor_capacity_exceeded";

/// Default maximum crashes permitted inside [`DEFAULT_CRASH_WINDOW`] before quarantining.
pub const DEFAULT_MAX_RESTARTS: usize = 5;

/// Default rolling crash window (10 minutes = 600 seconds).
pub const DEFAULT_CRASH_WINDOW: Duration = Duration::from_secs(600);

/// Default base exponential backoff after a crash (`1s`, doubling up to [`DEFAULT_BACKOFF_MAX`]).
pub const DEFAULT_BACKOFF_BASE: Duration = Duration::from_secs(1);

/// Default maximum exponential backoff wait (`30s`).
pub const DEFAULT_BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Default idle TTL before `Running` transitions to `IdleStopping`.
pub const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(120);

/// Default bounded capacity of tracked stdio MCP servers.
pub const DEFAULT_MAX_TRACKED_SERVERS: usize = 512;

/// Maximum UTF-8 byte length kept for a diagnostic exit/sandbox reason.
const MAX_REASON_BYTES: usize = 512;

/// Validation error for [`ProcessSupervisorConfig`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SupervisorConfigError {
    #[error("max_restarts must be >= 1")]
    ZeroMaxRestarts,
    #[error("crash_window must be > 0")]
    ZeroCrashWindow,
    #[error("backoff_base must be > 0")]
    ZeroBackoffBase,
    #[error("backoff_max must be >= backoff_base")]
    BackoffMaxBelowBase,
    #[error("idle_ttl must be > 0")]
    ZeroIdleTtl,
    #[error("max_tracked_servers must be >= 1")]
    ZeroMaxTrackedServers,
}

/// Validated configuration for [`McpProcessSupervisor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessSupervisorConfig {
    pub max_restarts: usize,
    pub crash_window: Duration,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
    pub idle_ttl: Duration,
    pub max_tracked_servers: usize,
}

impl Default for ProcessSupervisorConfig {
    fn default() -> Self {
        Self {
            max_restarts: DEFAULT_MAX_RESTARTS,
            crash_window: DEFAULT_CRASH_WINDOW,
            backoff_base: DEFAULT_BACKOFF_BASE,
            backoff_max: DEFAULT_BACKOFF_MAX,
            idle_ttl: DEFAULT_IDLE_TTL,
            max_tracked_servers: DEFAULT_MAX_TRACKED_SERVERS,
        }
    }
}

impl ProcessSupervisorConfig {
    pub fn validate(&self) -> Result<(), SupervisorConfigError> {
        if self.max_restarts == 0 {
            return Err(SupervisorConfigError::ZeroMaxRestarts);
        }
        if self.crash_window.is_zero() {
            return Err(SupervisorConfigError::ZeroCrashWindow);
        }
        if self.backoff_base.is_zero() {
            return Err(SupervisorConfigError::ZeroBackoffBase);
        }
        if self.backoff_max < self.backoff_base {
            return Err(SupervisorConfigError::BackoffMaxBelowBase);
        }
        if self.idle_ttl.is_zero() {
            return Err(SupervisorConfigError::ZeroIdleTtl);
        }
        if self.max_tracked_servers == 0 {
            return Err(SupervisorConfigError::ZeroMaxTrackedServers);
        }
        Ok(())
    }
}

/// Lifecycle state of one supervised stdio MCP server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupervisorState {
    Stopped,
    Starting,
    Running,
    IdleStopping,
    Crashed,
    Quarantined,
    FailedClosed,
}

impl SupervisorState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::IdleStopping => "idle_stopping",
            Self::Crashed => "crashed",
            Self::Quarantined => "quarantined",
            Self::FailedClosed => "failed_closed",
        }
    }

    pub const fn is_fail_closed(self) -> bool {
        matches!(self, Self::Quarantined | Self::FailedClosed)
    }
}

/// Typed fail-closed error when a server is in `Quarantined` state (`>= 5 crashes / 10 min`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerQuarantined {
    pub code: &'static str,
    pub server_name: String,
    pub crashes_in_window: usize,
    pub max_restarts: usize,
    pub window_secs: u64,
    pub last_exit_reason: Option<String>,
    pub diagnostic: String,
}

impl std::fmt::Display for McpServerQuarantined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.diagnostic)
    }
}

impl std::error::Error for McpServerQuarantined {}

impl McpServerQuarantined {
    pub fn to_surface_result(&self) -> SurfaceResult {
        SurfaceError::new(ErrorCode::Unavailable, self.code, self.diagnostic.clone(), false)
            .with_details(json!({
                "code": self.code,
                "serverName": self.server_name,
                "state": SupervisorState::Quarantined.as_str(),
                "crashesInWindow": self.crashes_in_window,
                "maxRestarts": self.max_restarts,
                "windowSecs": self.window_secs,
                "lastExitReason": self.last_exit_reason,
                "recoveryAction": "Fix the MCP server configuration or binary and invoke manual restart/reset.",
            }))
            .into()
    }
}

/// Typed fail-closed error when sandbox or environment setup failed during `Starting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerFailedClosed {
    pub code: &'static str,
    pub server_name: String,
    pub reason: String,
    pub diagnostic: String,
}

impl std::fmt::Display for McpServerFailedClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.diagnostic)
    }
}

impl std::error::Error for McpServerFailedClosed {}

impl McpServerFailedClosed {
    pub fn to_surface_result(&self) -> SurfaceResult {
        SurfaceError::new(ErrorCode::Unavailable, self.code, self.diagnostic.clone(), false)
            .with_details(json!({
                "code": self.code,
                "serverName": self.server_name,
                "state": SupervisorState::FailedClosed.as_str(),
                "reason": self.reason,
                "recoveryAction": "Fix the sandbox or environment error and invoke manual restart/reset. Unsandboxed fallback is prohibited.",
            }))
            .into()
    }
}

/// Error returned when a spawn/call attempt is refused by the supervisor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorAdmitError {
    Quarantined(McpServerQuarantined),
    FailedClosed(McpServerFailedClosed),
    BackoffActive {
        server_name: String,
        retry_after_ms: u64,
        crashes_in_window: usize,
    },
    InvalidServerName,
    CapacityExceeded {
        max_tracked_servers: usize,
    },
}

impl SupervisorAdmitError {
    pub fn to_surface_result(&self) -> SurfaceResult {
        match self {
            Self::Quarantined(err) => err.to_surface_result(),
            Self::FailedClosed(err) => err.to_surface_result(),
            Self::BackoffActive {
                server_name,
                retry_after_ms,
                crashes_in_window,
            } => SurfaceError::new(
                ErrorCode::Unavailable,
                ERR_MCP_SERVER_BACKOFF_ACTIVE,
                format!(
                    "MCP server '{server_name}' is backing off after {crashes_in_window} crash(es); retry in {retry_after_ms} ms."
                ),
                true,
            )
            .with_details(json!({
                "code": ERR_MCP_SERVER_BACKOFF_ACTIVE,
                "serverName": server_name,
                "retryAfterMs": retry_after_ms,
                "crashesInWindow": crashes_in_window,
            }))
            .into(),
            Self::InvalidServerName => SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_server_name",
                "MCP server name must not be blank.",
                false,
            ),
            Self::CapacityExceeded {
                max_tracked_servers,
            } => SurfaceResult::err(
                ErrorCode::Unavailable,
                ERR_MCP_SUPERVISOR_CAPACITY,
                format!(
                    "MCP process supervisor reached its bounded capacity of {max_tracked_servers} active/quarantined servers."
                ),
                false,
            ),
        }
    }
}

/// Permit returned when the supervisor admits a `Starting` transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnPermit {
    pub server_name: String,
    pub generation: u64,
}

/// Outcome of recording an unexpected process crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashOutcome {
    /// Crash was from a stale process generation and was ignored.
    IgnoredStaleGeneration,
    /// Server transitioned to `Crashed` and remains eligible for automatic restart after `backoff`.
    RestartAllowed {
        crashes_in_window: usize,
        remaining_restarts: usize,
        backoff: Duration,
    },
    /// Server reached the `5/10min` crash cap and transitioned fail-closed to `Quarantined`.
    Quarantined(McpServerQuarantined),
}

/// Outcome of an explicit operator manual restart / reset action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualRestartOutcome {
    pub server_name: String,
    pub previous_state: SupervisorState,
    pub cleared_crashes: usize,
    pub generation: u64,
}

/// Serializable diagnostic snapshot for a supervised server (used by `mcp_server.status`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorServerSnapshot {
    pub server_name: String,
    pub state: SupervisorState,
    pub generation: u64,
    pub pid: Option<u32>,
    pub crashes_in_window: usize,
    pub max_restarts: usize,
    pub window_secs: u64,
    pub in_flight_calls: usize,
    pub active_subscriptions: usize,
    pub manual_restart_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_exit_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

impl SupervisorServerSnapshot {
    pub fn to_json_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_else(|_| json!({"state": self.state.as_str()}))
    }
}

struct ServerEntry {
    state: SupervisorState,
    generation: u64,
    pid: Option<u32>,
    crash_timestamps: VecDeque<Instant>,
    retry_after: Option<Instant>,
    last_activity: Instant,
    in_flight_calls: usize,
    active_subscriptions: usize,
    last_exit_reason: Option<String>,
    failed_closed_reason: Option<String>,
    manual_restart_count: u64,
}

impl ServerEntry {
    fn new(now: Instant) -> Self {
        Self {
            state: SupervisorState::Stopped,
            generation: 0,
            pid: None,
            crash_timestamps: VecDeque::new(),
            retry_after: None,
            last_activity: now,
            in_flight_calls: 0,
            active_subscriptions: 0,
            last_exit_reason: None,
            failed_closed_reason: None,
            manual_restart_count: 0,
        }
    }

    fn prune_crashes(&mut self, now: Instant, window: Duration) {
        while let Some(&oldest) = self.crash_timestamps.front() {
            if now.saturating_duration_since(oldest) >= window {
                self.crash_timestamps.pop_front();
            } else {
                break;
            }
        }
    }

    fn quarantined_error(
        &self,
        server_name: &str,
        cfg: &ProcessSupervisorConfig,
    ) -> McpServerQuarantined {
        let crashes = self.crash_timestamps.len();
        let window_secs = cfg.crash_window.as_secs();
        let reason_suffix = self
            .last_exit_reason
            .as_deref()
            .map(|r| format!(" Last exit: {r}."))
            .unwrap_or_default();
        McpServerQuarantined {
            code: ERR_MCP_SERVER_QUARANTINED,
            server_name: server_name.to_owned(),
            crashes_in_window: crashes,
            max_restarts: cfg.max_restarts,
            window_secs,
            last_exit_reason: self.last_exit_reason.clone(),
            diagnostic: format!(
                "MCP server '{server_name}' is quarantined after {crashes}/{} crashes within {window_secs}s.{reason_suffix} Automatic restarts are disabled; fix the server and trigger a manual restart.",
                cfg.max_restarts,
            ),
        }
    }

    fn failed_closed_error(&self, server_name: &str) -> McpServerFailedClosed {
        let reason = self
            .failed_closed_reason
            .clone()
            .unwrap_or_else(|| "sandbox or environment setup failed".to_owned());
        McpServerFailedClosed {
            code: ERR_MCP_SERVER_FAILED_CLOSED,
            server_name: server_name.to_owned(),
            reason: reason.clone(),
            diagnostic: format!(
                "MCP server '{server_name}' failed closed during startup ({reason}). Unsandboxed fallback is prohibited; fix the configuration and trigger a manual restart."
            ),
        }
    }

    fn snapshot(
        &self,
        server_name: &str,
        cfg: &ProcessSupervisorConfig,
    ) -> SupervisorServerSnapshot {
        let diagnostic = match self.state {
            SupervisorState::Quarantined => {
                Some(self.quarantined_error(server_name, cfg).diagnostic)
            }
            SupervisorState::FailedClosed => Some(self.failed_closed_error(server_name).diagnostic),
            _ => None,
        };
        SupervisorServerSnapshot {
            server_name: server_name.to_owned(),
            state: self.state,
            generation: self.generation,
            pid: self.pid,
            crashes_in_window: self.crash_timestamps.len(),
            max_restarts: cfg.max_restarts,
            window_secs: cfg.crash_window.as_secs(),
            in_flight_calls: self.in_flight_calls,
            active_subscriptions: self.active_subscriptions,
            manual_restart_count: self.manual_restart_count,
            last_exit_reason: self.last_exit_reason.clone(),
            diagnostic,
        }
    }
}

/// Process-wide shared [`McpProcessSupervisor`] used by `goat2-host-mcp` and
/// `goat2-host-mcp-dispatch` (`mcp_server.status` and live spawn/crash reporting).
pub fn global_process_supervisor() -> &'static McpProcessSupervisor {
    static GLOBAL: OnceLock<McpProcessSupervisor> = OnceLock::new();
    GLOBAL.get_or_init(McpProcessSupervisor::with_default_config)
}

/// Thread-safe, deterministic stdio MCP process supervisor with a `5/10min` fail-closed
/// quarantine circuit breaker.
#[derive(Clone)]
pub struct McpProcessSupervisor {
    cfg: ProcessSupervisorConfig,
    servers: Arc<Mutex<HashMap<String, ServerEntry>>>,
}

impl Default for McpProcessSupervisor {
    fn default() -> Self {
        Self::with_default_config()
    }
}

impl McpProcessSupervisor {
    /// Construct a supervisor with validated `cfg`.
    pub fn new(cfg: ProcessSupervisorConfig) -> Result<Self, SupervisorConfigError> {
        cfg.validate()?;
        Ok(Self {
            cfg,
            servers: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    /// Construct a supervisor with [`ProcessSupervisorConfig::default`] (`5 crashes / 10 min`).
    pub fn with_default_config() -> Self {
        Self {
            cfg: ProcessSupervisorConfig::default(),
            servers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub const fn config(&self) -> ProcessSupervisorConfig {
        self.cfg
    }

    /// Admit a server start transition (`Stopped | Crashed -> Starting`), or return a permit
    /// for an already-`Starting` / `Running` server.
    ///
    /// Fail-closed rules:
    /// - `Quarantined` -> immediately returns `Err(SupervisorAdmitError::Quarantined(_))` even if
    ///   10 minutes have elapsed (requires explicit manual restart).
    /// - `FailedClosed` -> immediately returns `Err(SupervisorAdmitError::FailedClosed(_))`
    ///   (never falls back to unsandboxed mode; requires explicit manual restart).
    /// - `Crashed` during backoff -> returns `Err(SupervisorAdmitError::BackoffActive { .. })`.
    pub fn admit_start_at(
        &self,
        server_name: &str,
        now: Instant,
    ) -> Result<SpawnPermit, SupervisorAdmitError> {
        let name =
            normalize_server_name(server_name).ok_or(SupervisorAdmitError::InvalidServerName)?;
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        ensure_capacity(&mut map, &name, self.cfg.max_tracked_servers)?;
        let entry = map
            .entry(name.clone())
            .or_insert_with(|| ServerEntry::new(now));

        match entry.state {
            SupervisorState::Quarantined => {
                return Err(SupervisorAdmitError::Quarantined(
                    entry.quarantined_error(&name, &self.cfg),
                ));
            }
            SupervisorState::FailedClosed => {
                return Err(SupervisorAdmitError::FailedClosed(
                    entry.failed_closed_error(&name),
                ));
            }
            SupervisorState::Running | SupervisorState::Starting => {
                entry.last_activity = now;
                return Ok(SpawnPermit {
                    server_name: name,
                    generation: entry.generation,
                });
            }
            SupervisorState::IdleStopping => {
                return Err(SupervisorAdmitError::BackoffActive {
                    server_name: name,
                    retry_after_ms: 100,
                    crashes_in_window: entry.crash_timestamps.len(),
                });
            }
            SupervisorState::Crashed => {
                entry.prune_crashes(now, self.cfg.crash_window);
                if entry.crash_timestamps.len() >= self.cfg.max_restarts {
                    entry.state = SupervisorState::Quarantined;
                    return Err(SupervisorAdmitError::Quarantined(
                        entry.quarantined_error(&name, &self.cfg),
                    ));
                }
                if let Some(until) = entry.retry_after
                    && now < until
                {
                    let wait_ms = u64::try_from(until.saturating_duration_since(now).as_millis())
                        .unwrap_or(u64::MAX)
                        .max(1);
                    return Err(SupervisorAdmitError::BackoffActive {
                        server_name: name,
                        retry_after_ms: wait_ms,
                        crashes_in_window: entry.crash_timestamps.len(),
                    });
                }
            }
            SupervisorState::Stopped => {
                entry.prune_crashes(now, self.cfg.crash_window);
            }
        }

        entry.generation = entry.generation.saturating_add(1);
        entry.state = SupervisorState::Starting;
        entry.pid = None;
        entry.retry_after = None;
        entry.last_activity = now;
        Ok(SpawnPermit {
            server_name: name,
            generation: entry.generation,
        })
    }

    pub fn admit_start(&self, server_name: &str) -> Result<SpawnPermit, SupervisorAdmitError> {
        self.admit_start_at(server_name, Instant::now())
    }

    /// Transition `Starting -> Running` once sandbox setup & MCP `initialize` handshake succeed.
    pub fn mark_initialized_at(
        &self,
        server_name: &str,
        generation: u64,
        pid: Option<u32>,
        now: Instant,
    ) -> bool {
        let Some(name) = normalize_server_name(server_name) else {
            return false;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&name) else {
            return false;
        };
        if entry.generation != generation || entry.state != SupervisorState::Starting {
            return false;
        }
        entry.state = SupervisorState::Running;
        entry.pid = pid;
        entry.last_activity = now;
        entry.failed_closed_reason = None;
        true
    }

    pub fn mark_initialized(&self, server_name: &str, generation: u64, pid: Option<u32>) -> bool {
        self.mark_initialized_at(server_name, generation, pid, Instant::now())
    }

    /// Transition `Starting -> FailedClosed` on sandbox or environment setup failure.
    ///
    /// NEVER falls back to unsandboxed execution.
    pub fn record_sandbox_failure_at(
        &self,
        server_name: &str,
        generation: u64,
        reason: impl Into<String>,
        now: Instant,
    ) -> Option<McpServerFailedClosed> {
        let name = normalize_server_name(server_name)?;
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.get_mut(&name)?;
        if entry.generation != generation {
            return None;
        }
        let reason = clamp_reason(reason.into());
        entry.state = SupervisorState::FailedClosed;
        entry.pid = None;
        entry.in_flight_calls = 0;
        entry.active_subscriptions = 0;
        entry.last_activity = now;
        entry.failed_closed_reason = Some(reason);
        Some(entry.failed_closed_error(&name))
    }

    pub fn record_sandbox_failure(
        &self,
        server_name: &str,
        generation: u64,
        reason: impl Into<String>,
    ) -> Option<McpServerFailedClosed> {
        self.record_sandbox_failure_at(server_name, generation, reason, Instant::now())
    }

    /// Track an in-flight tool call starting on a `Running` server.
    pub fn begin_call_at(&self, server_name: &str, now: Instant) -> bool {
        let Some(name) = normalize_server_name(server_name) else {
            return false;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&name) else {
            return false;
        };
        if entry.state != SupervisorState::Running {
            return false;
        }
        entry.in_flight_calls = entry.in_flight_calls.saturating_add(1);
        entry.last_activity = now;
        true
    }

    /// Track an in-flight tool call completing.
    pub fn end_call_at(&self, server_name: &str, now: Instant) {
        let Some(name) = normalize_server_name(server_name) else {
            return;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&name) {
            entry.in_flight_calls = entry.in_flight_calls.saturating_sub(1);
            entry.last_activity = now;
        }
    }

    /// Update active subscription count on a server (pins against idle stop while > 0).
    pub fn set_subscriptions_at(&self, server_name: &str, count: usize, now: Instant) {
        let Some(name) = normalize_server_name(server_name) else {
            return;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&name) {
            entry.active_subscriptions = count;
            entry.last_activity = now;
        }
    }

    /// Attempt `Running -> IdleStopping` ONLY if `idle_ttl` has elapsed AND
    /// `in_flight_calls == 0 && active_subscriptions == 0`.
    pub fn begin_idle_stop_at(&self, server_name: &str, now: Instant) -> bool {
        let Some(name) = normalize_server_name(server_name) else {
            return false;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&name) else {
            return false;
        };
        if entry.state != SupervisorState::Running {
            return false;
        }
        if entry.in_flight_calls > 0 || entry.active_subscriptions > 0 {
            return false;
        }
        if now.saturating_duration_since(entry.last_activity) < self.cfg.idle_ttl {
            return false;
        }
        entry.state = SupervisorState::IdleStopping;
        true
    }

    /// Complete `IdleStopping -> Stopped` cleanly without recording a crash.
    pub fn complete_idle_stop_at(&self, server_name: &str, generation: u64, now: Instant) -> bool {
        let Some(name) = normalize_server_name(server_name) else {
            return false;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(&name) else {
            return false;
        };
        if entry.generation != generation || entry.state != SupervisorState::IdleStopping {
            return false;
        }
        entry.state = SupervisorState::Stopped;
        entry.pid = None;
        entry.last_activity = now;
        true
    }

    /// Record an unexpected process exit / EOF / protocol fatal.
    ///
    /// - Ignores stale generation events.
    /// - Prunes crash timestamps older than `crash_window` (600 s).
    /// - Appends `now`; if `crashes_in_window >= max_restarts` (5), transitions fail-closed to
    ///   `Quarantined` and returns [`CrashOutcome::Quarantined`].
    /// - Otherwise transitions to `Crashed`, computes exponential backoff, and returns
    ///   [`CrashOutcome::RestartAllowed`].
    pub fn record_crash_at(
        &self,
        server_name: &str,
        generation: Option<u64>,
        exit_reason: impl Into<String>,
        now: Instant,
    ) -> CrashOutcome {
        let Some(name) = normalize_server_name(server_name) else {
            return CrashOutcome::IgnoredStaleGeneration;
        };
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        if ensure_capacity(&mut map, &name, self.cfg.max_tracked_servers).is_err() {
            return CrashOutcome::IgnoredStaleGeneration;
        }
        let entry = map
            .entry(name.clone())
            .or_insert_with(|| ServerEntry::new(now));

        if let Some(expected_gen) = generation
            && entry.generation != expected_gen
        {
            return CrashOutcome::IgnoredStaleGeneration;
        }

        // Fail-closed states MUST NEVER be cleared or downgraded by late/duplicate crash events.
        match entry.state {
            SupervisorState::Quarantined => {
                return CrashOutcome::Quarantined(entry.quarantined_error(&name, &self.cfg));
            }
            SupervisorState::FailedClosed
            | SupervisorState::Stopped
            | SupervisorState::IdleStopping
            | SupervisorState::Crashed => {
                return CrashOutcome::IgnoredStaleGeneration;
            }
            SupervisorState::Starting | SupervisorState::Running => {}
        }

        entry.pid = None;
        entry.in_flight_calls = 0;
        entry.active_subscriptions = 0;
        entry.last_activity = now;
        entry.last_exit_reason = Some(clamp_reason(exit_reason.into()));

        entry.prune_crashes(now, self.cfg.crash_window);
        entry.crash_timestamps.push_back(now);

        let crashes = entry.crash_timestamps.len();
        if crashes >= self.cfg.max_restarts {
            entry.state = SupervisorState::Quarantined;
            entry.retry_after = None;
            return CrashOutcome::Quarantined(entry.quarantined_error(&name, &self.cfg));
        }

        let shift = u32::try_from(crashes.saturating_sub(1))
            .unwrap_or(16)
            .min(16);
        let factor = 1u32 << shift;
        let backoff = self
            .cfg
            .backoff_base
            .saturating_mul(factor)
            .min(self.cfg.backoff_max);
        entry.state = SupervisorState::Crashed;
        entry.retry_after = Some(now + backoff);

        CrashOutcome::RestartAllowed {
            crashes_in_window: crashes,
            remaining_restarts: self.cfg.max_restarts.saturating_sub(crashes),
            backoff,
        }
    }

    pub fn record_crash(
        &self,
        server_name: &str,
        generation: Option<u64>,
        exit_reason: impl Into<String>,
    ) -> CrashOutcome {
        self.record_crash_at(server_name, generation, exit_reason, Instant::now())
    }

    /// Explicit operator manual Restart / reset action.
    ///
    /// Transitions `Quarantined | FailedClosed | Crashed | Stopped -> Starting`, clearing the
    /// rolling crash window and backoff so a repaired server can recover cleanly.
    pub fn manual_restart_at(
        &self,
        server_name: &str,
        now: Instant,
    ) -> Result<ManualRestartOutcome, SupervisorAdmitError> {
        let name =
            normalize_server_name(server_name).ok_or(SupervisorAdmitError::InvalidServerName)?;
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        ensure_capacity(&mut map, &name, self.cfg.max_tracked_servers)?;
        let entry = map
            .entry(name.clone())
            .or_insert_with(|| ServerEntry::new(now));

        let previous_state = entry.state;
        let cleared_crashes = entry.crash_timestamps.len();
        entry.crash_timestamps.clear();
        entry.retry_after = None;
        entry.failed_closed_reason = None;
        entry.pid = None;
        entry.in_flight_calls = 0;
        entry.active_subscriptions = 0;
        entry.generation = entry.generation.saturating_add(1);
        entry.state = SupervisorState::Starting;
        entry.last_activity = now;
        entry.manual_restart_count = entry.manual_restart_count.saturating_add(1);

        Ok(ManualRestartOutcome {
            server_name: name,
            previous_state,
            cleared_crashes,
            generation: entry.generation,
        })
    }

    pub fn manual_restart(
        &self,
        server_name: &str,
    ) -> Result<ManualRestartOutcome, SupervisorAdmitError> {
        self.manual_restart_at(server_name, Instant::now())
    }

    /// Snapshot one server's current supervisor status (pruning expired crashes for non-quarantined
    /// entries so reported window counts stay accurate).
    pub fn status_at(&self, server_name: &str, now: Instant) -> Option<SupervisorServerSnapshot> {
        let name = normalize_server_name(server_name)?;
        let mut map = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.get_mut(&name)?;
        if entry.state != SupervisorState::Quarantined {
            entry.prune_crashes(now, self.cfg.crash_window);
        }
        Some(entry.snapshot(&name, &self.cfg))
    }

    pub fn status(&self, server_name: &str) -> Option<SupervisorServerSnapshot> {
        self.status_at(server_name, Instant::now())
    }
}

fn normalize_server_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.contains('\0') {
        return None;
    }
    Some(trimmed.to_owned())
}

fn clamp_reason(raw: String) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= MAX_REASON_BYTES {
        return trimmed.to_owned();
    }
    let mut end = MAX_REASON_BYTES;
    while !trimmed.is_char_boundary(end) && end > 0 {
        end -= 1;
    }
    format!("{}...", &trimmed[..end])
}

/// Evict only `Stopped` entries when at capacity; NEVER evict `Quarantined`, `FailedClosed`,
/// `Starting`, `Running`, `IdleStopping`, or `Crashed` entries.
fn ensure_capacity(
    map: &mut HashMap<String, ServerEntry>,
    incoming: &str,
    max_tracked: usize,
) -> Result<(), SupervisorAdmitError> {
    if map.contains_key(incoming) || map.len() < max_tracked {
        return Ok(());
    }
    let victim = map
        .iter()
        .filter(|(_, e)| e.state == SupervisorState::Stopped)
        .min_by_key(|(_, e)| e.last_activity)
        .map(|(k, _)| k.clone());
    if let Some(key) = victim {
        map.remove(&key);
        Ok(())
    } else {
        Err(SupervisorAdmitError::CapacityExceeded {
            max_tracked_servers: max_tracked,
        })
    }
}

// ------------------------------------------------------------------ Safe Python Probe

/// Reason why a candidate local Python executable was rejected before spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PythonProbeRejection {
    /// Windows Store app execution alias stub (`...\AppData\Local\Microsoft\WindowsApps\python*.exe`).
    WindowsStoreAliasStub,
    /// Unconfigured macOS Command Line Tools shim (`/usr/bin/python3` without installed CLT/Xcode).
    MacOsUnconfiguredCltShim,
    /// Executable path is empty or blank.
    EmptyPath,
}

/// Safe cross-OS check for a local Python MCP server executable BEFORE spawning it.
///
/// - Rejects Windows Store app execution alias stubs (`AppData\Local\Microsoft\WindowsApps\python*.exe`,
///   or 0-byte stub executables under `WindowsApps`) so spawning them never launches the Microsoft
///   Store UI or hangs.
/// - Rejects `/usr/bin/python3` on macOS when Command Line Tools / Xcode are not configured
///   (passing `macos_clt_configured = false`), preventing the macOS GUI CLT installer prompt.
pub fn validate_python_executable(
    path: &Path,
    is_macos: bool,
    macos_clt_configured: bool,
) -> Result<(), PythonProbeRejection> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PythonProbeRejection::EmptyPath);
    }

    let lowered = trimmed.replace('\\', "/").to_ascii_lowercase();
    if lowered.contains("/microsoft/windowsapps/")
        && let Some(file_name) = lowered.rsplit('/').next()
        && (file_name == "python"
            || file_name == "python.exe"
            || file_name == "python3"
            || file_name == "python3.exe"
            || file_name.starts_with("python3."))
    {
        return Err(PythonProbeRejection::WindowsStoreAliasStub);
    }

    if is_macos && trimmed == "/usr/bin/python3" && !macos_clt_configured {
        return Err(PythonProbeRejection::MacOsUnconfiguredCltShim);
    }

    Ok(())
}

/// Platform-aware convenience wrapper around [`validate_python_executable`].
pub fn probe_local_python_executable(path: &Path) -> Result<(), PythonProbeRejection> {
    #[cfg(target_os = "macos")]
    let clt_configured = Path::new("/Library/Developer/CommandLineTools/usr/bin/python3").exists()
        || Path::new("/Applications/Xcode.app/Contents/Developer/usr/bin/python3").exists();
    #[cfg(not(target_os = "macos"))]
    let clt_configured = true;

    validate_python_executable(path, cfg!(target_os = "macos"), clt_configured)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_crashes_within_ten_minutes_quarantines_fail_closed_until_manual_restart() {
        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();

        // 4 crashes within 10 minutes -> Crashed + RestartAllowed with exponential backoff
        for i in 0..4 {
            let now = t0 + Duration::from_secs(i * 60);
            let permit = sup.admit_start_at("flaky-mcp", now).unwrap();
            assert!(sup.mark_initialized_at(
                "flaky-mcp",
                permit.generation,
                Some(1000 + i as u32),
                now
            ));
            match sup.record_crash_at(
                "flaky-mcp",
                Some(permit.generation),
                "exit status 1",
                now + Duration::from_secs(1),
            ) {
                CrashOutcome::RestartAllowed {
                    crashes_in_window,
                    remaining_restarts,
                    backoff,
                } => {
                    assert_eq!(crashes_in_window, (i as usize) + 1);
                    assert_eq!(remaining_restarts, 5 - ((i as usize) + 1));
                    assert_eq!(backoff, Duration::from_secs(1u64 << i));
                }
                other => panic!("expected RestartAllowed on crash {}, got {other:?}", i + 1),
            }
        }

        // During backoff after 4th crash (backoff = 8s), admit_start MUST refuse with BackoffActive
        let t_backoff = t0 + Duration::from_secs(3 * 60 + 2);
        assert!(matches!(
            sup.admit_start_at("flaky-mcp", t_backoff),
            Err(SupervisorAdmitError::BackoffActive { .. })
        ));

        // 5th crash at t0 + 240s -> Quarantined fail-closed!
        let t5 = t0 + Duration::from_secs(240);
        let permit = sup.admit_start_at("flaky-mcp", t5).unwrap();
        let quarantined = match sup.record_crash_at(
            "flaky-mcp",
            Some(permit.generation),
            "SIGSEGV",
            t5 + Duration::from_secs(1),
        ) {
            CrashOutcome::Quarantined(q) => q,
            other => panic!("expected Quarantined on 5th crash, got {other:?}"),
        };
        assert_eq!(quarantined.code, ERR_MCP_SERVER_QUARANTINED);
        assert_eq!(quarantined.crashes_in_window, 5);
        assert!(quarantined.diagnostic.contains("quarantined"));

        // Even 20 minutes later, Quarantined MUST stay fail-closed (no auto-respawn!)
        let err = sup
            .admit_start_at("flaky-mcp", t5 + Duration::from_secs(1200))
            .unwrap_err();
        assert!(matches!(err, SupervisorAdmitError::Quarantined(_)));
        match err.to_surface_result() {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::Unavailable);
                assert_eq!(error.reason, ERR_MCP_SERVER_QUARANTINED);
                assert!(!error.retryable);
            }
            other => panic!("expected Unavailable SurfaceResult, got {other:?}"),
        }

        // Explicit manual restart clears quarantine and transitions to Starting -> Running
        let t_reset = t5 + Duration::from_secs(1201);
        let reset = sup.manual_restart_at("flaky-mcp", t_reset).unwrap();
        assert_eq!(reset.previous_state, SupervisorState::Quarantined);
        assert_eq!(reset.cleared_crashes, 5);
        assert!(sup.mark_initialized_at(
            "flaky-mcp",
            reset.generation,
            Some(2000),
            t_reset + Duration::from_secs(1)
        ));

        let snap = sup
            .status_at("flaky-mcp", t_reset + Duration::from_secs(2))
            .unwrap();
        assert_eq!(snap.state, SupervisorState::Running);
        assert_eq!(snap.crashes_in_window, 0);
        assert_eq!(snap.manual_restart_count, 1);
    }

    #[test]
    fn crashes_outside_ten_minute_window_expire_cleanly_without_quarantine() {
        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();

        // 4 crashes at t0, t0+60s, t0+120s, t0+180s
        for i in 0..4 {
            let now = t0 + Duration::from_secs(i * 60);
            let permit = sup.admit_start_at("intermittent", now).unwrap();
            sup.record_crash_at(
                "intermittent",
                Some(permit.generation),
                "transient",
                now + Duration::from_secs(1),
            );
        }

        // 5th crash at t0 + 602s: the first crash at t0+1s is >= 600s old and expires!
        let t_later = t0 + Duration::from_secs(602);
        let permit = sup.admit_start_at("intermittent", t_later).unwrap();
        match sup.record_crash_at(
            "intermittent",
            Some(permit.generation),
            "transient",
            t_later + Duration::from_secs(1),
        ) {
            CrashOutcome::RestartAllowed {
                crashes_in_window,
                remaining_restarts,
                ..
            } => {
                assert_eq!(crashes_in_window, 4);
                assert_eq!(remaining_restarts, 1);
            }
            other => panic!("expired crash should not trip quarantine, got {other:?}"),
        }
    }

    #[test]
    fn sandbox_failure_transitions_to_failed_closed_and_never_auto_recovers() {
        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();

        let permit = sup.admit_start_at("sandboxed-mcp", t0).unwrap();
        let failed = sup
            .record_sandbox_failure_at(
                "sandboxed-mcp",
                permit.generation,
                "seatbelt profile denied",
                t0 + Duration::from_secs(1),
            )
            .expect("must transition to FailedClosed");
        assert_eq!(failed.code, ERR_MCP_SERVER_FAILED_CLOSED);

        // Subsequent automatic start MUST fail closed
        let err = sup
            .admit_start_at("sandboxed-mcp", t0 + Duration::from_secs(900))
            .unwrap_err();
        assert!(matches!(err, SupervisorAdmitError::FailedClosed(_)));

        // Explicit manual restart recovers
        let reset = sup
            .manual_restart_at("sandboxed-mcp", t0 + Duration::from_secs(901))
            .unwrap();
        assert_eq!(reset.previous_state, SupervisorState::FailedClosed);
        assert!(sup.mark_initialized_at(
            "sandboxed-mcp",
            reset.generation,
            Some(42),
            t0 + Duration::from_secs(902)
        ));
    }

    #[test]
    fn late_or_duplicate_crash_events_never_clear_failed_closed_or_quarantined() {
        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();

        // 1. Late same-generation crash after FailedClosed MUST keep FailedClosed
        let p1 = sup.admit_start_at("sbx-srv", t0).unwrap();
        assert!(
            sup.record_sandbox_failure_at("sbx-srv", p1.generation, "sandbox denied", t0)
                .is_some()
        );
        assert_eq!(
            sup.record_crash_at(
                "sbx-srv",
                Some(p1.generation),
                "late exit",
                t0 + Duration::from_secs(5)
            ),
            CrashOutcome::IgnoredStaleGeneration
        );
        assert!(matches!(
            sup.admit_start_at("sbx-srv", t0 + Duration::from_secs(10)),
            Err(SupervisorAdmitError::FailedClosed(_))
        ));

        // 2. Duplicate/late crash after Quarantined (even >10 min later) MUST stay Quarantined
        let mut last_gen = 0;
        for i in 0..5 {
            let now = t0 + Duration::from_secs(i * 30);
            let p = sup.admit_start_at("q-srv", now).unwrap();
            last_gen = p.generation;
            sup.record_crash_at(
                "q-srv",
                Some(p.generation),
                "boom",
                now + Duration::from_secs(1),
            );
        }
        assert!(matches!(
            sup.record_crash_at(
                "q-srv",
                Some(last_gen),
                "late duplicate",
                t0 + Duration::from_secs(3600),
            ),
            CrashOutcome::Quarantined(_)
        ));
        assert!(matches!(
            sup.admit_start_at("q-srv", t0 + Duration::from_secs(3601)),
            Err(SupervisorAdmitError::Quarantined(_))
        ));
    }

    #[test]
    fn idle_stop_requires_ttl_and_zero_inflight_calls_and_subscriptions() {
        let sup = McpProcessSupervisor::with_default_config();
        let t0 = Instant::now();

        let permit = sup.admit_start_at("idle-mcp", t0).unwrap();
        assert!(sup.mark_initialized_at("idle-mcp", permit.generation, Some(99), t0));

        // Active call blocks idle stop even after TTL
        assert!(sup.begin_call_at("idle-mcp", t0));
        assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(300)));
        sup.end_call_at("idle-mcp", t0 + Duration::from_secs(301));

        // Active subscription blocks idle stop even after TTL
        sup.set_subscriptions_at("idle-mcp", 1, t0 + Duration::from_secs(301));
        assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(600)));
        sup.set_subscriptions_at("idle-mcp", 0, t0 + Duration::from_secs(601));

        // Before TTL elapses -> refused
        assert!(!sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(700)));

        // After TTL elapses with 0 in-flight calls and 0 subscriptions -> IdleStopping -> Stopped
        assert!(sup.begin_idle_stop_at("idle-mcp", t0 + Duration::from_secs(721)));
        assert!(sup.complete_idle_stop_at(
            "idle-mcp",
            permit.generation,
            t0 + Duration::from_secs(722)
        ));
        let snap = sup
            .status_at("idle-mcp", t0 + Duration::from_secs(722))
            .unwrap();
        assert_eq!(snap.state, SupervisorState::Stopped);
        assert_eq!(snap.crashes_in_window, 0);
    }

    #[test]
    fn capacity_guard_never_evicts_quarantined_servers() {
        let cfg = ProcessSupervisorConfig {
            max_restarts: 1,
            max_tracked_servers: 1,
            ..Default::default()
        };
        let sup = McpProcessSupervisor::new(cfg).unwrap();
        let t0 = Instant::now();

        let permit = sup.admit_start_at("bad-server", t0).unwrap();
        assert!(matches!(
            sup.record_crash_at("bad-server", Some(permit.generation), "boom", t0),
            CrashOutcome::Quarantined(_)
        ));

        // A second server MUST NOT evict the quarantined entry
        assert!(matches!(
            sup.admit_start_at("other-server", t0 + Duration::from_secs(1)),
            Err(SupervisorAdmitError::CapacityExceeded { .. })
        ));
    }

    #[test]
    fn safe_python_probe_rejects_windows_store_stubs_and_unconfigured_macos_clt_shims() {
        assert_eq!(
            validate_python_executable(
                Path::new(r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\python3.exe"),
                false,
                true,
            ),
            Err(PythonProbeRejection::WindowsStoreAliasStub)
        );
        assert_eq!(
            validate_python_executable(Path::new("/usr/bin/python3"), true, false),
            Err(PythonProbeRejection::MacOsUnconfiguredCltShim)
        );
        assert_eq!(
            validate_python_executable(Path::new("/usr/bin/python3"), true, true),
            Ok(())
        );
        assert_eq!(
            validate_python_executable(Path::new("/opt/homebrew/bin/python3"), true, false),
            Ok(())
        );
    }
}
