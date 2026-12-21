//! Conversions for governor states, commands, events, batches, and telemetry counters.

use goat2_client_core::supervisor::{
    GovernorHostState, SupervisorCommand, SupervisorEvent, SupervisorEventBatch, SupervisorStats,
};

use super::types::{
    FfiSupervisorCommand, FfiSupervisorEvent, FfiSupervisorEventBatch, FfiSupervisorHostState,
    FfiSupervisorStats,
};

impl From<GovernorHostState> for FfiSupervisorHostState {
    fn from(v: GovernorHostState) -> Self {
        match v {
            GovernorHostState::Disconnected => Self::Disconnected,
            GovernorHostState::Connecting {
                attempt,
                socket_id,
                route_kind,
                started_at_ms,
            } => Self::Connecting {
                attempt,
                socket_id,
                route_kind: route_kind.into(),
                started_at_ms,
            },
            GovernorHostState::Connected {
                socket_id,
                route_id,
                route_kind,
                connected_at_ms,
                last_activity_at_ms,
            } => Self::Connected {
                socket_id,
                route_id,
                route_kind: route_kind.into(),
                connected_at_ms,
                last_activity_at_ms,
            },
            GovernorHostState::Backoff {
                attempt,
                retry_at_ms,
                last_error,
            } => Self::Backoff {
                attempt,
                retry_at_ms,
                last_error,
            },
            GovernorHostState::Suspended {
                resume_desired,
                suspended_at_ms,
            } => Self::Suspended {
                resume_desired,
                suspended_at_ms,
            },
            GovernorHostState::CircuitOpen {
                opened_at_ms,
                cooldown_until_ms,
                consecutive_failures,
                reason,
            } => Self::CircuitOpen {
                opened_at_ms,
                cooldown_until_ms,
                consecutive_failures,
                reason,
            },
        }
    }
}

impl From<SupervisorCommand> for FfiSupervisorCommand {
    fn from(v: SupervisorCommand) -> Self {
        match v {
            SupervisorCommand::DialSocket {
                environment_id,
                socket_id,
                route_id,
                route_kind,
                endpoint,
                role,
                is_race,
                delay_ms,
            } => Self::DialSocket {
                environment_id,
                socket_id,
                route_id,
                route_kind: route_kind.into(),
                endpoint,
                role: role.into(),
                is_race,
                delay_ms,
            },
            SupervisorCommand::CloseSocket {
                environment_id,
                socket_id,
                reason,
            } => Self::CloseSocket {
                environment_id,
                socket_id,
                reason: reason.into(),
            },
            SupervisorCommand::SendKeepalivePing {
                environment_id,
                socket_id,
            } => Self::SendKeepalivePing {
                environment_id,
                socket_id,
            },
            SupervisorCommand::ProbeSocket {
                environment_id,
                socket_id,
            } => Self::ProbeSocket {
                environment_id,
                socket_id,
            },
            SupervisorCommand::FreezeSubscriptions { reason } => Self::FreezeSubscriptions {
                reason: reason.into(),
            },
            SupervisorCommand::UnfreezeSubscriptions => Self::UnfreezeSubscriptions,
        }
    }
}

impl From<SupervisorEvent> for FfiSupervisorEvent {
    fn from(v: SupervisorEvent) -> Self {
        match v {
            SupervisorEvent::CatalogHostUpserted { host } => {
                Self::CatalogHostUpserted { host: host.into() }
            }
            SupervisorEvent::CatalogHostRemoved { environment_id } => {
                Self::CatalogHostRemoved { environment_id }
            }
            SupervisorEvent::HostStateChanged {
                environment_id,
                state,
                status,
            } => Self::HostStateChanged {
                environment_id,
                state: state.into(),
                status: status.into(),
            },
            SupervisorEvent::RouteWinnerSelected {
                environment_id,
                socket_id,
                route_id,
                route_kind,
                rtt_ms,
            } => Self::RouteWinnerSelected {
                environment_id,
                socket_id,
                route_id,
                route_kind: route_kind.into(),
                rtt_ms,
            },
            SupervisorEvent::SocketEvicted {
                environment_id,
                socket_id,
                role,
                reason,
            } => Self::SocketEvicted {
                environment_id,
                socket_id,
                role: role.into(),
                reason: reason.into(),
            },
            SupervisorEvent::SubscriptionsFrozen { reason } => Self::SubscriptionsFrozen {
                reason: reason.into(),
            },
            SupervisorEvent::SubscriptionsUnfrozen => Self::SubscriptionsUnfrozen,
            SupervisorEvent::HubFailoverChanged { state } => Self::HubFailoverChanged {
                state: state.into(),
            },
            SupervisorEvent::FullResyncRequired {
                dropped_count,
                latest_revision,
            } => Self::FullResyncRequired {
                dropped_count,
                latest_revision,
            },
        }
    }
}

impl From<SupervisorEventBatch> for FfiSupervisorEventBatch {
    fn from(v: SupervisorEventBatch) -> Self {
        Self {
            from_revision: v.from_revision,
            revision: v.revision,
            events: v.events.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
            full_resync_required: v.full_resync_required,
        }
    }
}

pub(super) fn stats_to_ffi(stats: SupervisorStats, listener_failures: u64) -> FfiSupervisorStats {
    FfiSupervisorStats {
        catalog_revision: stats.catalog_revision,
        event_revision: stats.event_revision,
        pending_events: stats.pending_events,
        active_sockets: stats.active_sockets,
        stale_socket_events_dropped: stats.stale_socket_events_dropped,
        background_redials_suppressed: stats.background_redials_suppressed,
        keepalive_pings_skipped: stats.keepalive_pings_skipped,
        keepalive_pings_sent: stats.keepalive_pings_sent,
        failovers_triggered: stats.failovers_triggered,
        circuit_opens: stats.circuit_opens,
        overflow_resyncs: stats.overflow_resyncs,
        listener_failures,
    }
}
