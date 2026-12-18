//! Flat UniFFI-safe records, enums, and errors for the `M1-A` connection supervisor facade.

const SAFE_LISTENER_FAILURE_REASON: &str = "supervisor change listener callback failed";

/// Errors returned across the UniFFI boundary by [`super::SupervisorHandle`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSupervisorError {
    #[error("invalid supervisor input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("machine `{environment_id}` was not found in catalog")]
    MachineNotFound { environment_id: String },
    #[error("active socket cap ({limit}) reached")]
    SocketCapReached { limit: u32 },
    #[error("a change listener is already subscribed")]
    ListenerAlreadySubscribed,
    #[error("supervisor state lock was poisoned; rebuild the handle and resync")]
    Poisoned,
    #[error("internal supervisor FFI error: {reason}")]
    Internal { reason: String },
}

/// Errors thrown by a foreign [`super::SupervisorChangeListener`] callback.
///
/// As defense in depth, foreign exception descriptions are discarded when converted via
/// [`uniffi::UnexpectedUniFFICallbackError`] so arbitrary foreign strings cannot propagate.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiSupervisorListenerError {
    #[error("supervisor listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiSupervisorListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_LISTENER_FAILURE_REASON.into(),
        }
    }
}

/// Wake signal delivered once per non-empty event cycle to [`super::SupervisorChangeListener`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorChangeSignal {
    pub revision: u64,
    pub pending_events: u64,
}

/// Mirror of `goat2_client_core::contracts::AppLifecyclePhase` scoped to the supervisor FFI seam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorLifecyclePhase {
    Active,
    Resigning,
    Background,
    Foregrounding,
}

/// Mirror of `goat2_client_core::contracts::ClientSurface` scoped to the supervisor FFI seam.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorSurface {
    Workspace,
    Thread {
        environment_id: String,
        thread_id: String,
    },
    Bot {
        environment_id: String,
        bot_id: String,
    },
    Terminal {
        environment_id: String,
        thread_id: String,
        session_id: String,
    },
    Review {
        environment_id: String,
        thread_id: String,
    },
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorHostRole {
    Primary,
    Linked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorConnectionKind {
    Pen,
    DirectLan,
    Tailscale,
    CloudRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorPeerReachability {
    Unknown,
    Reachable,
    Unreachable,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorDrainState {
    Active,
    Draining,
    Drained,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorRouteKind {
    Loopback,
    DirectLan,
    Tailscale,
    PenRelay,
    HubProxy,
    CloudRelay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorRoutePreference {
    Auto,
    PreferDirect,
    PreferRelay,
    DirectOnly,
    RelayOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
    Suspended,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorSocketRole {
    Home,
    Direct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorEvictionReason {
    Replaced,
    Idle,
    SwitchGrace,
    Background,
    RaceLost,
    HostRemoved,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorNetworkConnectivity {
    Unknown,
    Offline,
    Online,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorFreezeReason {
    HiddenTab,
    AppBackground,
    AppResigning,
    BackgroundSurface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorSocketEventDisposition {
    Applied,
    StaleDropped,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorDirectAddressHint {
    pub address: String,
    pub port: u16,
    pub route_kind: FfiSupervisorRouteKind,
    pub observed_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorHostInput {
    pub environment_id: String,
    pub display_name: String,
    pub role: FfiSupervisorHostRole,
    pub connection_kind: FfiSupervisorConnectionKind,
    pub is_hub: bool,
    pub enabled: bool,
    pub reachability: FfiSupervisorPeerReachability,
    pub server_version: Option<String>,
    pub drain_state: FfiSupervisorDrainState,
    pub route_preference: FfiSupervisorRoutePreference,
    pub direct_addresses: Vec<FfiSupervisorDirectAddressHint>,
    pub last_seen_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorHostRecord {
    pub environment_id: String,
    pub display_name: String,
    pub role: FfiSupervisorHostRole,
    pub connection_kind: FfiSupervisorConnectionKind,
    pub is_hub: bool,
    pub enabled: bool,
    pub reachability: FfiSupervisorPeerReachability,
    pub server_version: Option<String>,
    pub drain_state: FfiSupervisorDrainState,
    pub route_preference: FfiSupervisorRoutePreference,
    pub direct_addresses: Vec<FfiSupervisorDirectAddressHint>,
    pub last_seen_ms: Option<u64>,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorCatalogDiff {
    pub revision: u64,
    pub added: Vec<FfiSupervisorHostRecord>,
    pub updated: Vec<FfiSupervisorHostRecord>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorRouteCandidate {
    pub route_id: String,
    pub route_kind: FfiSupervisorRouteKind,
    pub endpoint: String,
    pub rtt_estimate_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorConfig {
    pub max_active_sockets: u32,
    pub max_queued_events: u32,
    pub keepalive_interval_ms: u64,
    pub sticky_hysteresis_ms: u64,
    pub hysteresis_rtt_margin_ms: u64,
    pub better_route_cooldown_ms: u64,
    pub circuit_failure_threshold: u32,
    pub circuit_cooldown_ms: u64,
    pub rng_seed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorHostState {
    Disconnected,
    Connecting {
        attempt: u32,
        socket_id: String,
        route_kind: FfiSupervisorRouteKind,
        started_at_ms: u64,
    },
    Connected {
        socket_id: String,
        route_id: String,
        route_kind: FfiSupervisorRouteKind,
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

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorCommand {
    DialSocket {
        environment_id: String,
        socket_id: String,
        route_id: String,
        route_kind: FfiSupervisorRouteKind,
        endpoint: String,
        role: FfiSupervisorSocketRole,
        is_race: bool,
        delay_ms: u64,
    },
    CloseSocket {
        environment_id: String,
        socket_id: String,
        reason: FfiSupervisorEvictionReason,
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
        reason: FfiSupervisorFreezeReason,
    },
    UnfreezeSubscriptions,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSupervisorEvent {
    CatalogHostUpserted {
        host: FfiSupervisorHostRecord,
    },
    CatalogHostRemoved {
        environment_id: String,
    },
    HostStateChanged {
        environment_id: String,
        state: FfiSupervisorHostState,
        status: FfiSupervisorConnectionStatus,
    },
    RouteWinnerSelected {
        environment_id: String,
        socket_id: String,
        route_id: String,
        route_kind: FfiSupervisorRouteKind,
        rtt_ms: Option<u64>,
    },
    SocketEvicted {
        environment_id: String,
        socket_id: String,
        role: FfiSupervisorSocketRole,
        reason: FfiSupervisorEvictionReason,
    },
    SubscriptionsFrozen {
        reason: FfiSupervisorFreezeReason,
    },
    SubscriptionsUnfrozen,
    FullResyncRequired {
        dropped_count: u64,
        latest_revision: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorEventBatch {
    pub from_revision: u64,
    pub revision: u64,
    pub events: Vec<FfiSupervisorEvent>,
    pub has_more: bool,
    pub full_resync_required: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiSupervisorStats {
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
    pub listener_failures: u64,
}
