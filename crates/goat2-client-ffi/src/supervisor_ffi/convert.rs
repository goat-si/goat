//! Conversions for catalog, lifecycle, config, and error types between core and UniFFI.

use goat2_client_core::contracts::{AppLifecyclePhase, ClientSurface};
use goat2_client_core::supervisor::{
    CatalogDiff, CatalogHostEntry, CatalogHostInput, ConnectionStatus, DirectAddressHint,
    DrainState, HostRole, MachineConnectionKind, NetworkConnectivity, PeerReachability,
    RouteCandidate, RouteKind, RoutePreference, SocketEventDisposition, SocketEvictionReason,
    SocketRole, SubscriptionFreezeReason, SupervisorConfig, SupervisorError,
};

use super::types::{
    FfiSupervisorCatalogDiff, FfiSupervisorConfig, FfiSupervisorConnectionKind,
    FfiSupervisorConnectionStatus, FfiSupervisorDirectAddressHint, FfiSupervisorDrainState,
    FfiSupervisorError, FfiSupervisorEvictionReason, FfiSupervisorFreezeReason,
    FfiSupervisorHostInput, FfiSupervisorHostRecord, FfiSupervisorHostRole,
    FfiSupervisorLifecyclePhase, FfiSupervisorNetworkConnectivity, FfiSupervisorPeerReachability,
    FfiSupervisorRouteCandidate, FfiSupervisorRouteKind, FfiSupervisorRoutePreference,
    FfiSupervisorSocketEventDisposition, FfiSupervisorSocketRole, FfiSupervisorSurface,
};

impl From<SupervisorError> for FfiSupervisorError {
    fn from(err: SupervisorError) -> Self {
        match err {
            SupervisorError::InvalidInput { field, reason } => Self::InvalidInput { field, reason },
            SupervisorError::MachineNotFound { environment_id } => {
                Self::MachineNotFound { environment_id }
            }
            SupervisorError::SocketCapReached { limit } => Self::SocketCapReached { limit },
            SupervisorError::SecretStore(e) => Self::Internal {
                reason: e.to_string(),
            },
            SupervisorError::Contract(e) => Self::Internal {
                reason: e.to_string(),
            },
        }
    }
}

impl From<FfiSupervisorLifecyclePhase> for AppLifecyclePhase {
    fn from(v: FfiSupervisorLifecyclePhase) -> Self {
        match v {
            FfiSupervisorLifecyclePhase::Active => Self::Active,
            FfiSupervisorLifecyclePhase::Resigning => Self::Resigning,
            FfiSupervisorLifecyclePhase::Background => Self::Background,
            FfiSupervisorLifecyclePhase::Foregrounding => Self::Foregrounding,
        }
    }
}

impl From<AppLifecyclePhase> for FfiSupervisorLifecyclePhase {
    fn from(v: AppLifecyclePhase) -> Self {
        match v {
            AppLifecyclePhase::Active => Self::Active,
            AppLifecyclePhase::Resigning => Self::Resigning,
            AppLifecyclePhase::Background => Self::Background,
            AppLifecyclePhase::Foregrounding => Self::Foregrounding,
        }
    }
}

impl From<FfiSupervisorSurface> for ClientSurface {
    fn from(v: FfiSupervisorSurface) -> Self {
        match v {
            FfiSupervisorSurface::Workspace => Self::Workspace,
            FfiSupervisorSurface::Thread {
                environment_id,
                thread_id,
            } => Self::Thread {
                environment_id,
                thread_id,
            },
            FfiSupervisorSurface::Bot {
                environment_id,
                bot_id,
            } => Self::Bot {
                environment_id,
                bot_id,
            },
            FfiSupervisorSurface::Terminal {
                environment_id,
                thread_id,
                session_id,
            } => Self::Terminal {
                environment_id,
                thread_id,
                session_id,
            },
            FfiSupervisorSurface::Review {
                environment_id,
                thread_id,
            } => Self::Review {
                environment_id,
                thread_id,
            },
            FfiSupervisorSurface::Background => Self::Background,
        }
    }
}

impl From<FfiSupervisorHostRole> for HostRole {
    fn from(v: FfiSupervisorHostRole) -> Self {
        match v {
            FfiSupervisorHostRole::Primary => Self::Primary,
            FfiSupervisorHostRole::Linked => Self::Linked,
        }
    }
}

impl From<HostRole> for FfiSupervisorHostRole {
    fn from(v: HostRole) -> Self {
        match v {
            HostRole::Primary => Self::Primary,
            HostRole::Linked => Self::Linked,
        }
    }
}

impl From<FfiSupervisorConnectionKind> for MachineConnectionKind {
    fn from(v: FfiSupervisorConnectionKind) -> Self {
        match v {
            FfiSupervisorConnectionKind::Pen => Self::Pen,
            FfiSupervisorConnectionKind::DirectLan => Self::DirectLan,
            FfiSupervisorConnectionKind::Tailscale => Self::Tailscale,
            FfiSupervisorConnectionKind::CloudRelay => Self::CloudRelay,
        }
    }
}

impl From<MachineConnectionKind> for FfiSupervisorConnectionKind {
    fn from(v: MachineConnectionKind) -> Self {
        match v {
            MachineConnectionKind::Pen => Self::Pen,
            MachineConnectionKind::DirectLan => Self::DirectLan,
            MachineConnectionKind::Tailscale => Self::Tailscale,
            MachineConnectionKind::CloudRelay => Self::CloudRelay,
        }
    }
}

impl From<FfiSupervisorPeerReachability> for PeerReachability {
    fn from(v: FfiSupervisorPeerReachability) -> Self {
        match v {
            FfiSupervisorPeerReachability::Unknown => Self::Unknown,
            FfiSupervisorPeerReachability::Reachable => Self::Reachable,
            FfiSupervisorPeerReachability::Unreachable => Self::Unreachable,
            FfiSupervisorPeerReachability::Offline => Self::Offline,
        }
    }
}

impl From<PeerReachability> for FfiSupervisorPeerReachability {
    fn from(v: PeerReachability) -> Self {
        match v {
            PeerReachability::Unknown => Self::Unknown,
            PeerReachability::Reachable => Self::Reachable,
            PeerReachability::Unreachable => Self::Unreachable,
            PeerReachability::Offline => Self::Offline,
        }
    }
}

impl From<FfiSupervisorDrainState> for DrainState {
    fn from(v: FfiSupervisorDrainState) -> Self {
        match v {
            FfiSupervisorDrainState::Active => Self::Active,
            FfiSupervisorDrainState::Draining => Self::Draining,
            FfiSupervisorDrainState::Drained => Self::Drained,
        }
    }
}

impl From<DrainState> for FfiSupervisorDrainState {
    fn from(v: DrainState) -> Self {
        match v {
            DrainState::Active => Self::Active,
            DrainState::Draining => Self::Draining,
            DrainState::Drained => Self::Drained,
        }
    }
}

impl From<FfiSupervisorRouteKind> for RouteKind {
    fn from(v: FfiSupervisorRouteKind) -> Self {
        match v {
            FfiSupervisorRouteKind::Loopback => Self::Loopback,
            FfiSupervisorRouteKind::DirectLan => Self::DirectLan,
            FfiSupervisorRouteKind::Tailscale => Self::Tailscale,
            FfiSupervisorRouteKind::PenRelay => Self::PenRelay,
            FfiSupervisorRouteKind::HubProxy => Self::HubProxy,
            FfiSupervisorRouteKind::CloudRelay => Self::CloudRelay,
        }
    }
}

impl From<RouteKind> for FfiSupervisorRouteKind {
    fn from(v: RouteKind) -> Self {
        match v {
            RouteKind::Loopback => Self::Loopback,
            RouteKind::DirectLan => Self::DirectLan,
            RouteKind::Tailscale => Self::Tailscale,
            RouteKind::PenRelay => Self::PenRelay,
            RouteKind::HubProxy => Self::HubProxy,
            RouteKind::CloudRelay => Self::CloudRelay,
        }
    }
}

impl From<FfiSupervisorRoutePreference> for RoutePreference {
    fn from(v: FfiSupervisorRoutePreference) -> Self {
        match v {
            FfiSupervisorRoutePreference::Auto => Self::Auto,
            FfiSupervisorRoutePreference::PreferDirect => Self::PreferDirect,
            FfiSupervisorRoutePreference::PreferRelay => Self::PreferRelay,
            FfiSupervisorRoutePreference::DirectOnly => Self::DirectOnly,
            FfiSupervisorRoutePreference::RelayOnly => Self::RelayOnly,
        }
    }
}

impl From<RoutePreference> for FfiSupervisorRoutePreference {
    fn from(v: RoutePreference) -> Self {
        match v {
            RoutePreference::Auto => Self::Auto,
            RoutePreference::PreferDirect => Self::PreferDirect,
            RoutePreference::PreferRelay => Self::PreferRelay,
            RoutePreference::DirectOnly => Self::DirectOnly,
            RoutePreference::RelayOnly => Self::RelayOnly,
        }
    }
}

impl From<ConnectionStatus> for FfiSupervisorConnectionStatus {
    fn from(v: ConnectionStatus) -> Self {
        match v {
            ConnectionStatus::Disconnected => Self::Disconnected,
            ConnectionStatus::Connecting => Self::Connecting,
            ConnectionStatus::Connected => Self::Connected,
            ConnectionStatus::Reconnecting => Self::Reconnecting,
            ConnectionStatus::Suspended => Self::Suspended,
            ConnectionStatus::Revoked => Self::Revoked,
        }
    }
}

impl From<SocketRole> for FfiSupervisorSocketRole {
    fn from(v: SocketRole) -> Self {
        match v {
            SocketRole::Home => Self::Home,
            SocketRole::Direct => Self::Direct,
        }
    }
}

impl From<SocketEvictionReason> for FfiSupervisorEvictionReason {
    fn from(v: SocketEvictionReason) -> Self {
        match v {
            SocketEvictionReason::Replaced => Self::Replaced,
            SocketEvictionReason::Idle => Self::Idle,
            SocketEvictionReason::SwitchGrace => Self::SwitchGrace,
            SocketEvictionReason::Background => Self::Background,
            SocketEvictionReason::RaceLost => Self::RaceLost,
            SocketEvictionReason::HostRemoved => Self::HostRemoved,
            SocketEvictionReason::Revoked => Self::Revoked,
        }
    }
}

impl From<FfiSupervisorNetworkConnectivity> for NetworkConnectivity {
    fn from(v: FfiSupervisorNetworkConnectivity) -> Self {
        match v {
            FfiSupervisorNetworkConnectivity::Unknown => Self::Unknown,
            FfiSupervisorNetworkConnectivity::Offline => Self::Offline,
            FfiSupervisorNetworkConnectivity::Online => Self::Online,
        }
    }
}

impl From<SubscriptionFreezeReason> for FfiSupervisorFreezeReason {
    fn from(v: SubscriptionFreezeReason) -> Self {
        match v {
            SubscriptionFreezeReason::HiddenTab => Self::HiddenTab,
            SubscriptionFreezeReason::AppBackground => Self::AppBackground,
            SubscriptionFreezeReason::AppResigning => Self::AppResigning,
            SubscriptionFreezeReason::BackgroundSurface => Self::BackgroundSurface,
        }
    }
}

impl From<SocketEventDisposition> for FfiSupervisorSocketEventDisposition {
    fn from(v: SocketEventDisposition) -> Self {
        match v {
            SocketEventDisposition::Applied => Self::Applied,
            SocketEventDisposition::StaleDropped => Self::StaleDropped,
        }
    }
}

impl From<FfiSupervisorDirectAddressHint> for DirectAddressHint {
    fn from(v: FfiSupervisorDirectAddressHint) -> Self {
        Self {
            address: v.address,
            port: v.port,
            route_kind: v.route_kind.into(),
            observed_at_ms: v.observed_at_ms,
        }
    }
}

impl From<DirectAddressHint> for FfiSupervisorDirectAddressHint {
    fn from(v: DirectAddressHint) -> Self {
        Self {
            address: v.address,
            port: v.port,
            route_kind: v.route_kind.into(),
            observed_at_ms: v.observed_at_ms,
        }
    }
}

impl From<FfiSupervisorHostInput> for CatalogHostInput {
    fn from(v: FfiSupervisorHostInput) -> Self {
        Self {
            environment_id: v.environment_id,
            display_name: v.display_name,
            role: v.role.into(),
            connection_kind: v.connection_kind.into(),
            is_hub: v.is_hub,
            enabled: v.enabled,
            reachability: v.reachability.into(),
            server_version: v.server_version,
            drain_state: v.drain_state.into(),
            route_preference: v.route_preference.into(),
            direct_addresses: v.direct_addresses.into_iter().map(Into::into).collect(),
            last_seen_ms: v.last_seen_ms,
        }
    }
}

impl From<CatalogHostEntry> for FfiSupervisorHostRecord {
    fn from(v: CatalogHostEntry) -> Self {
        Self {
            environment_id: v.environment_id,
            display_name: v.display_name,
            role: v.role.into(),
            connection_kind: v.connection_kind.into(),
            is_hub: v.is_hub,
            enabled: v.enabled,
            reachability: v.reachability.into(),
            server_version: v.server_version,
            drain_state: v.drain_state.into(),
            route_preference: v.route_preference.into(),
            direct_addresses: v.direct_addresses.into_iter().map(Into::into).collect(),
            last_seen_ms: v.last_seen_ms,
            revision: v.revision,
        }
    }
}

impl From<CatalogDiff> for FfiSupervisorCatalogDiff {
    fn from(v: CatalogDiff) -> Self {
        Self {
            revision: v.revision,
            added: v.added.into_iter().map(Into::into).collect(),
            updated: v.updated.into_iter().map(Into::into).collect(),
            removed: v.removed,
        }
    }
}

impl From<FfiSupervisorRouteCandidate> for RouteCandidate {
    fn from(v: FfiSupervisorRouteCandidate) -> Self {
        Self {
            route_id: v.route_id,
            route_kind: v.route_kind.into(),
            endpoint: v.endpoint,
            rtt_estimate_ms: v.rtt_estimate_ms,
        }
    }
}

impl From<FfiSupervisorConfig> for SupervisorConfig {
    fn from(v: FfiSupervisorConfig) -> Self {
        Self {
            max_active_sockets: v.max_active_sockets,
            max_queued_events: v.max_queued_events as usize,
            keepalive_interval_ms: v.keepalive_interval_ms,
            sticky_hysteresis_ms: v.sticky_hysteresis_ms,
            hysteresis_rtt_margin_ms: v.hysteresis_rtt_margin_ms,
            better_route_cooldown_ms: v.better_route_cooldown_ms,
            circuit_failure_threshold: v.circuit_failure_threshold,
            circuit_cooldown_ms: v.circuit_cooldown_ms,
            rng_seed: v.rng_seed,
        }
    }
}
