//! Governor state variants, side-effect commands, pull-drain events, and telemetry counters.

use serde::{Deserialize, Serialize};

use super::hub_failover::HubFailoverState;
use super::types::{CatalogHostEntry, ConnectionStatus, RouteKind};

/// Detailed per-host connection governor state machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum GovernorHostState {
    #[default]
    Disconnected,
    Connecting {
        attempt: u32,
        socket_id: String,
        route_kind: RouteKind,
        started_at_ms: u64,
    },
    Connected {
        socket_id: String,
        route_id: String,
        route_kind: RouteKind,
        connected_at_ms: u64,
        last_activity_at_ms: u64,
    },
    Backoff {
        attempt: u32,
        retry_at_ms: u64,
        last_error: String,
    },
    Suspended {
        resume_desired: bool,
        suspended_at_ms: u64,
    },
    CircuitOpen {
        opened_at_ms: u64,
        cooldown_until_ms: u64,
        consecutive_failures: u32,
        reason: String,
    },
}

impl GovernorHostState {
    pub fn to_connection_status(&self, revoked: bool) -> ConnectionStatus {
        if revoked {
            return ConnectionStatus::Revoked;
        }
        match self {
            Self::Disconnected => ConnectionStatus::Disconnected,
            Self::Connecting { .. } => ConnectionStatus::Connecting,
            Self::Connected { .. } => ConnectionStatus::Connected,
            Self::Backoff { .. } | Self::CircuitOpen { .. } => ConnectionStatus::Reconnecting,
            Self::Suspended { .. } => ConnectionStatus::Suspended,
        }
    }
}

/// Active socket slot role enforced under [`super::types::MAX_ACTIVE_MOBILE_SOCKETS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketRole {
    Home,
    Direct,
}

/// Reason a governed socket was closed or evicted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketEvictionReason {
    Replaced,
    Idle,
    SwitchGrace,
    Background,
    RaceLost,
    HostRemoved,
    Revoked,
    KeepaliveTimeout,
}

/// OS / browser network reachability state observed by the supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NetworkConnectivity {
    #[default]
    Unknown,
    Offline,
    Online,
}

/// Why live non-essential subscriptions are currently frozen (OPT-8 / OPT-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionFreezeReason {
    HiddenTab,
    AppBackground,
    AppResigning,
    BackgroundSurface,
}

/// Result of evaluating a socket-scoped event against the 1:1 `socket_id` fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SocketEventDisposition {
    Applied,
    StaleDropped,
}

/// Candidate route passed into the route racing engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteCandidate {
    pub route_id: String,
    pub route_kind: RouteKind,
    pub endpoint: String,
    pub rtt_estimate_ms: Option<u64>,
}

/// Declarative side-effect commands emitted by the pure supervisor state machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SupervisorCommand {
    DialSocket {
        environment_id: String,
        socket_id: String,
        route_id: String,
        route_kind: RouteKind,
        endpoint: String,
        role: SocketRole,
        is_race: bool,
        delay_ms: u64,
    },
    CloseSocket {
        environment_id: String,
        socket_id: String,
        reason: SocketEvictionReason,
    },
    SendKeepalivePing {
        environment_id: String,
        socket_id: String,
    },
    ProbeSocket {
        environment_id: String,
        socket_id: String,
    },
    FreezeSubscriptions {
        reason: SubscriptionFreezeReason,
    },
    UnfreezeSubscriptions,
}

/// Revisioned supervisor state-change events delivered through pull-drain batching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SupervisorEvent {
    CatalogHostUpserted {
        host: CatalogHostEntry,
    },
    CatalogHostRemoved {
        environment_id: String,
    },
    HostStateChanged {
        environment_id: String,
        state: GovernorHostState,
        status: ConnectionStatus,
    },
    RouteWinnerSelected {
        environment_id: String,
        socket_id: String,
        route_id: String,
        route_kind: RouteKind,
        rtt_ms: Option<u64>,
    },
    SocketEvicted {
        environment_id: String,
        socket_id: String,
        role: SocketRole,
        reason: SocketEvictionReason,
    },
    SubscriptionsFrozen {
        reason: SubscriptionFreezeReason,
    },
    SubscriptionsUnfrozen,
    HubFailoverChanged {
        state: HubFailoverState,
    },
    FullResyncRequired {
        dropped_count: u64,
        latest_revision: u64,
    },
}

/// Pull-drain batch returned by [`super::ConnectionSupervisor::drain_events`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorEventBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub events: Vec<SupervisorEvent>,
    pub has_more: bool,
    pub full_resync_required: bool,
}

/// Diagnostic counters exposed by the supervisor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorStats {
    pub catalog_revision: u64,
    pub event_revision: u64,
    pub pending_events: u64,
    pub active_sockets: u32,
    pub stale_socket_events_dropped: u64,
    pub background_redials_suppressed: u64,
    pub keepalive_pings_skipped: u64,
    pub keepalive_pings_sent: u64,
    pub failovers_triggered: u64,
    pub circuit_opens: u64,
    pub overflow_resyncs: u64,
}
