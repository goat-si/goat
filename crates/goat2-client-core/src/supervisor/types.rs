//! Domain vocabulary, constants, configuration, and errors for the `M1-A` connection supervisor.

use crate::contracts::{CoreContractError, SecretStoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum UTF-8 byte length of a normalized `environment_id` or `display_name`.
pub const MAX_HOST_IDENT_BYTES: usize = 128;

/// Trims an optional host id. Blank reads as absent, and an id over [`MAX_HOST_IDENT_BYTES`] is refused.
pub(crate) fn normalize_optional_host_id(
    raw: Option<String>,
    field: &str,
) -> Result<Option<String>, SupervisorError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_HOST_IDENT_BYTES {
        return Err(SupervisorError::InvalidInput {
            field: field.into(),
            reason: format!("exceeds {MAX_HOST_IDENT_BYTES} byte limit"),
        });
    }
    Ok(Some(trimmed.to_owned()))
}

/// Hard cap on simultaneous active mobile host sockets (`mobile-socket-governor.ts`).
pub const MAX_ACTIVE_MOBILE_SOCKETS: u32 = 2;
/// Extra socket a resume or upgrade race may hold beside the active slot for the same host.
pub const MAX_RACING_MOBILE_SOCKETS: u32 = 1;
/// Maximum number of hosts tracked in the normalized connection catalog.
pub const MAX_CATALOG_HOSTS: usize = 256;
/// Maximum persisted direct address hints per host.
pub const MAX_DIRECT_ADDRESSES_PER_HOST: usize = 16;
/// Default bounded capacity of the pull-drain supervisor event ring buffer.
pub const MAX_QUEUED_SUPERVISOR_EVENTS: usize = 1024;
/// Fixed per-event framing overhead in bytes for `drain_events` byte budgeting.
pub const SUPERVISOR_EVENT_OVERHEAD_BYTES: u64 = 64;

/// Full-jitter reconnect backoff base delay in milliseconds (`backoff.ts`).
pub const RECONNECT_BASE_DELAY_MS: u64 = 300;
/// Full-jitter reconnect backoff ceiling in milliseconds (`backoff.ts`).
pub const RECONNECT_MAX_DELAY_MS: u64 = 30_000;
/// Minimum healthy uptime before resetting the reconnect backoff attempt counter (`backoff.ts`).
pub const RECONNECT_HEALTHY_RESET_MS: u64 = 30_000;
/// Close code of a relay whose monthly data cap is used up.
pub const PEN_OVER_CAP_CLOSE_CODE: u16 = 4430;
/// Minimum backoff floor enforced after a `4430` over-cap close.
pub const PEN_OVER_CAP_BACKOFF_MS: u64 = 60_000;

/// Idle close timeout for an ephemeral Direct socket over a relay route (60 s).
pub const DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS: u64 = 60_000;
/// Idle close timeout for an ephemeral Direct socket over a LAN/Tailscale route (300 s).
pub const DIRECT_SOCKET_LAN_IDLE_CLOSE_MS: u64 = 300_000;
/// Grace period before closing an ephemeral Direct socket when user focus switches away (15 s).
pub const DIRECT_SOCKET_SWITCH_GRACE_MS: u64 = 15_000;
/// Background close delay for an ephemeral Direct socket (30 s).
pub const DIRECT_SOCKET_BACKGROUND_CLOSE_MS: u64 = 30_000;
/// Resume settle window confirming a background close deadline wasn't a foreground wakeup (3 s).
pub const MOBILE_RESUME_SETTLE_MS: u64 = 3_000;
/// Quiet-resume hold before treating an active socket as stale on foreground return (5 s).
pub const QUIET_RESUME_MS: u64 = 5_000;

/// Active foreground keepalive silence interval for desktop/web profiles (5 s).
pub const KEEPALIVE_ACTIVE_INTERVAL_MS: u64 = 5_000;
/// OPT-4 mobile quiet keepalive silence interval (45 s, skipped whenever traffic arrived).
pub const KEEPALIVE_MOBILE_QUIET_INTERVAL_MS: u64 = 45_000;
/// Maximum wait for inbound activity/pong after emitting `SendKeepalivePing` or `ProbeSocket` (10 s).
pub const KEEPALIVE_PONG_TIMEOUT_MS: u64 = 10_000;

/// Keepalive silence interval while the app is in the foreground and visible, once the app switched it on (10 s).
pub const KEEPALIVE_FOREGROUND_INTERVAL_MS: u64 = 10_000;
/// Shortest wait for an answer when the app reports whether bytes arrive (3.5 s).
pub const PROBE_ANSWER_MIN_MS: u64 = 3_500;
/// Longest wait that a slow round trip alone gives (10 s).
pub const PROBE_ANSWER_MAX_MS: u64 = 10_000;
/// Longest wait after several sockets in a row ended in silence (30 s).
pub const PROBE_ANSWER_REPEATED_MAX_MS: u64 = 30_000;
/// Longest life of a check without its answer, whatever else arrives. Above the two minutes a slow stream may need (180 s).
pub const PROBE_ANSWER_LIMIT_MS: u64 = 180_000;
/// Wait for an answer while the uplink is busy: the answer queues behind what is being sent (30 s).
pub const UPLINK_BUSY_ANSWER_MS: u64 = 30_000;
/// A dial beside a socket that does not answer starts after this long, or at once after a path change (1 s).
pub const PARALLEL_REPLACEMENT_DELAY_MS: u64 = 1_000;
/// How long a socket that did not answer is kept while another dial is on its way (10 s).
pub const REPLACEMENT_LIMIT_MS: u64 = 10_000;
/// A dial of at least this age belongs to the old path when the path changes (500 ms).
pub const STALE_DIAL_AGE_MS: u64 = 500;
/// Close code of a node or relay without a free slot.
pub const PEN_BUSY_CLOSE_CODE: u16 = 4429;

/// Direct-path head start window before launching parallel Pen relay fallback (150 ms).
pub const DIRECT_HEAD_START_MS: u64 = 150;
/// Minimum hold duration before switching away from a sticky route winner (15 s).
pub const STICKY_WINNER_HYSTERESIS_MS: u64 = 15_000;
/// Minimum RTT improvement required to switch between equal-rank routes under hysteresis (30 ms).
pub const HYSTERESIS_RTT_MARGIN_MS: u64 = 30;
/// Cooldown applied to a better route after a failed upgrade attempt (300 s).
pub const BETTER_ROUTE_COOLDOWN_MS: u64 = 300_000;

/// Consecutive transient failures required to open a host's circuit breaker.
pub const DEFAULT_CIRCUIT_FAILURE_THRESHOLD: u32 = 5;
/// Cooldown period while a host's circuit breaker remains open (60 s).
pub const DEFAULT_CIRCUIT_COOLDOWN_MS: u64 = 60_000;

/// Transport family used to reach a paired environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineConnectionKind {
    Pen,
    DirectLan,
    Tailscale,
    CloudRelay,
}

/// High-level connection state reported by the supervisor for an environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Suspended,
    Revoked,
}

/// Non-secret summary record of a machine in the connection catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogMachineSummary {
    pub environment_id: String,
    pub display_name: String,
    pub connection_kind: MachineConnectionKind,
    pub is_hub: bool,
    pub last_seen_ms: Option<u64>,
}

/// Logical host role in the catalog (primary hub vs linked peer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HostRole {
    Primary,
    #[default]
    Linked,
}

/// Observed peer reachability state in the host catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PeerReachability {
    #[default]
    Unknown,
    Reachable,
    Unreachable,
    Offline,
}

/// Host drain lifecycle state reported by the peer or fleet summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DrainState {
    #[default]
    Active,
    Draining,
    Drained,
}

/// Concrete transport path kind ranked for route racing and idle timeouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    Loopback,
    DirectLan,
    Tailscale,
    PenRelay,
    HubProxy,
    CloudRelay,
}

impl RouteKind {
    /// Priority rank (lower is preferred).
    pub const fn rank(self) -> u8 {
        match self {
            Self::Loopback => 0,
            Self::DirectLan => 1,
            Self::Tailscale => 2,
            Self::PenRelay => 3,
            Self::HubProxy => 4,
            Self::CloudRelay => 5,
        }
    }

    /// Whether this route is a direct local/tailnet path rather than a relay.
    pub const fn is_direct(self) -> bool {
        matches!(self, Self::Loopback | Self::DirectLan | Self::Tailscale)
    }

    /// Idle close duration for an ephemeral Direct socket on this route.
    pub const fn direct_idle_close_ms(self) -> u64 {
        if self.is_direct() {
            DIRECT_SOCKET_LAN_IDLE_CLOSE_MS
        } else {
            DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS
        }
    }
}

/// User or host routing policy governing direct vs relay candidate selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutePreference {
    #[default]
    Auto,
    PreferDirect,
    PreferRelay,
    DirectOnly,
    RelayOnly,
}

/// Persisted non-secret direct address hint for LAN or Tailscale route racing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectAddressHint {
    pub address: String,
    pub port: u16,
    pub route_kind: RouteKind,
    pub observed_at_ms: u64,
}

/// Normalized host entry held by [`super::catalog::HostCatalog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogHostEntry {
    pub environment_id: String,
    pub display_name: String,
    pub role: HostRole,
    pub connection_kind: MachineConnectionKind,
    pub is_hub: bool,
    pub enabled: bool,
    pub reachability: PeerReachability,
    pub server_version: Option<String>,
    pub drain_state: DrainState,
    pub route_preference: RoutePreference,
    pub direct_addresses: Vec<DirectAddressHint>,
    pub last_seen_ms: Option<u64>,
    pub revision: u64,
}

impl CatalogHostEntry {
    pub fn to_summary(&self) -> CatalogMachineSummary {
        CatalogMachineSummary {
            environment_id: self.environment_id.clone(),
            display_name: self.display_name.clone(),
            connection_kind: self.connection_kind,
            is_hub: self.is_hub,
            last_seen_ms: self.last_seen_ms,
        }
    }
}

/// Atomic diff emitted by a catalog snapshot reconciliation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogDiff {
    pub revision: u64,
    pub added: Vec<CatalogHostEntry>,
    pub updated: Vec<CatalogHostEntry>,
    pub removed: Vec<String>,
}

impl CatalogDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.updated.is_empty() && self.removed.is_empty()
    }
}

/// Configuration knobs for [`super::ConnectionSupervisor`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorConfig {
    pub max_active_sockets: u32,
    pub max_queued_events: usize,
    pub keepalive_interval_ms: u64,
    pub sticky_hysteresis_ms: u64,
    pub hysteresis_rtt_margin_ms: u64,
    pub better_route_cooldown_ms: u64,
    pub circuit_failure_threshold: u32,
    pub circuit_cooldown_ms: u64,
    pub rng_seed: u64,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            max_active_sockets: MAX_ACTIVE_MOBILE_SOCKETS,
            max_queued_events: MAX_QUEUED_SUPERVISOR_EVENTS,
            keepalive_interval_ms: KEEPALIVE_MOBILE_QUIET_INTERVAL_MS,
            sticky_hysteresis_ms: STICKY_WINNER_HYSTERESIS_MS,
            hysteresis_rtt_margin_ms: HYSTERESIS_RTT_MARGIN_MS,
            better_route_cooldown_ms: BETTER_ROUTE_COOLDOWN_MS,
            circuit_failure_threshold: DEFAULT_CIRCUIT_FAILURE_THRESHOLD,
            circuit_cooldown_ms: DEFAULT_CIRCUIT_COOLDOWN_MS,
            rng_seed: 0x60A7_2026_1A1A_0001,
        }
    }
}

impl SupervisorConfig {
    pub fn validate(&self) -> Result<(), SupervisorError> {
        if self.max_active_sockets == 0 || self.max_active_sockets > MAX_ACTIVE_MOBILE_SOCKETS {
            return Err(SupervisorError::InvalidInput {
                field: "max_active_sockets".into(),
                reason: format!("must be in 1..={MAX_ACTIVE_MOBILE_SOCKETS}"),
            });
        }
        if self.max_queued_events == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "max_queued_events".into(),
                reason: "must be >= 1".into(),
            });
        }
        if self.keepalive_interval_ms == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "keepalive_interval_ms".into(),
                reason: "must be >= 1".into(),
            });
        }
        if self.circuit_failure_threshold == 0 {
            return Err(SupervisorError::InvalidInput {
                field: "circuit_failure_threshold".into(),
                reason: "must be >= 1".into(),
            });
        }
        Ok(())
    }
}

/// Typed error surface for `M1-A` supervisor operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SupervisorError {
    #[error("invalid supervisor input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("machine `{environment_id}` was not found in catalog")]
    MachineNotFound { environment_id: String },
    #[error("active socket cap ({limit}) reached")]
    SocketCapReached { limit: u32 },
    #[error(transparent)]
    SecretStore(#[from] SecretStoreError),
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}
