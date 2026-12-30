use crate::contracts::{CoreContractError, SecretStoreError};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_HOST_IDENT_BYTES: usize = 128;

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

pub const MAX_ACTIVE_MOBILE_SOCKETS: u32 = 2;
pub const MAX_RACING_MOBILE_SOCKETS: u32 = 1;
pub const MAX_CATALOG_HOSTS: usize = 256;
pub const MAX_DIRECT_ADDRESSES_PER_HOST: usize = 16;
/// Default bounded capacity of the pull-drain supervisor event ring buffer.
pub const MAX_QUEUED_SUPERVISOR_EVENTS: usize = 1024;
pub const SUPERVISOR_EVENT_OVERHEAD_BYTES: u64 = 64;

pub const RECONNECT_BASE_DELAY_MS: u64 = 300;
pub const RECONNECT_MAX_DELAY_MS: u64 = 30_000;
pub const RECONNECT_HEALTHY_RESET_MS: u64 = 30_000;
pub const PEN_OVER_CAP_CLOSE_CODE: u16 = 4430;
pub const PEN_OVER_CAP_BACKOFF_MS: u64 = 60_000;

pub const DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS: u64 = 60_000;
pub const DIRECT_SOCKET_LAN_IDLE_CLOSE_MS: u64 = 300_000;
pub const DIRECT_SOCKET_SWITCH_GRACE_MS: u64 = 15_000;
pub const DIRECT_SOCKET_BACKGROUND_CLOSE_MS: u64 = 30_000;
pub const MOBILE_RESUME_SETTLE_MS: u64 = 3_000;
pub const QUIET_RESUME_MS: u64 = 5_000;

pub const KEEPALIVE_ACTIVE_INTERVAL_MS: u64 = 5_000;
/// OPT-4 mobile quiet keepalive silence interval (45 s, skipped whenever traffic arrived).
pub const KEEPALIVE_MOBILE_QUIET_INTERVAL_MS: u64 = 45_000;
pub const KEEPALIVE_PONG_TIMEOUT_MS: u64 = 10_000;

pub const KEEPALIVE_FOREGROUND_INTERVAL_MS: u64 = 10_000;
pub const PROBE_ANSWER_MIN_MS: u64 = 3_500;
pub const PROBE_ANSWER_MAX_MS: u64 = 10_000;
pub const PROBE_ANSWER_REPEATED_MAX_MS: u64 = 30_000;
pub const UPLINK_BUSY_ANSWER_MS: u64 = 30_000;
pub const PARALLEL_REPLACEMENT_DELAY_MS: u64 = 1_000;
pub const REPLACEMENT_LIMIT_MS: u64 = 10_000;
pub const STALE_DIAL_AGE_MS: u64 = 500;
pub const PEN_BUSY_CLOSE_CODE: u16 = 4429;

pub const DIRECT_HEAD_START_MS: u64 = 150;
pub const STICKY_WINNER_HYSTERESIS_MS: u64 = 15_000;
pub const HYSTERESIS_RTT_MARGIN_MS: u64 = 30;
pub const BETTER_ROUTE_COOLDOWN_MS: u64 = 300_000;

pub const DEFAULT_CIRCUIT_FAILURE_THRESHOLD: u32 = 5;
pub const DEFAULT_CIRCUIT_COOLDOWN_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineConnectionKind {
    Pen,
    DirectLan,
    Tailscale,
    CloudRelay,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogMachineSummary {
    pub environment_id: String,
    pub display_name: String,
    pub connection_kind: MachineConnectionKind,
    pub is_hub: bool,
    pub last_seen_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HostRole {
    Primary,
    #[default]
    Linked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PeerReachability {
    #[default]
    Unknown,
    Reachable,
    Unreachable,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DrainState {
    #[default]
    Active,
    Draining,
    Drained,
}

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

    pub const fn is_direct(self) -> bool {
        matches!(self, Self::Loopback | Self::DirectLan | Self::Tailscale)
    }

    pub const fn direct_idle_close_ms(self) -> u64 {
        if self.is_direct() {
            DIRECT_SOCKET_LAN_IDLE_CLOSE_MS
        } else {
            DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS
        }
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectAddressHint {
    pub address: String,
    pub port: u16,
    pub route_kind: RouteKind,
    pub observed_at_ms: u64,
}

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
