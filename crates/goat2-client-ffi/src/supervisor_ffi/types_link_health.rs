//! Link health and recovery across the FFI.

use goat2_client_core::supervisor::{LinkHealth, LinkObservation, LinkPhase};

use super::types::FfiSupervisorRouteKind;

/// What a host's link does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLinkPhase {
    Connected,
    /// Connected, and the app catches up on what it missed.
    Syncing,
    /// Connected, and a check after a wake or a path change waits for its answer.
    Probing,
    Reconnecting,
    /// Connected with a slow round trip.
    Degraded,
    /// The app is in the background and holds no socket.
    Suspended,
    /// No network, not wanted, signed out, or a peer its Hub cannot reach.
    Offline,
}

impl From<LinkPhase> for FfiLinkPhase {
    fn from(v: LinkPhase) -> Self {
        match v {
            LinkPhase::Connected => Self::Connected,
            LinkPhase::Syncing => Self::Syncing,
            LinkPhase::Probing => Self::Probing,
            LinkPhase::Reconnecting => Self::Reconnecting,
            LinkPhase::Degraded => Self::Degraded,
            LinkPhase::Suspended => Self::Suspended,
            LinkPhase::Offline => Self::Offline,
        }
    }
}

/// What an app that dials on its own saw on one socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLinkObservation {
    Connecting,
    Connected {
        route_kind: FfiSupervisorRouteKind,
        rtt_ms: Option<u64>,
    },
    /// The app asked the host something to see whether it answers.
    ProbeSent,
    /// The host answered.
    Answered {
        rtt_ms: Option<u64>,
    },
    /// Close code 4430 (the relay's data cap) blocks dials for 60 s: see `dial_blocked_until_ms`.
    Closed {
        close_code: Option<u16>,
        retry_at_ms: Option<u64>,
    },
    /// The app no longer wants this host connected. It is about the host, whatever socket it names.
    Stopped,
}

impl From<FfiLinkObservation> for LinkObservation {
    fn from(v: FfiLinkObservation) -> Self {
        match v {
            FfiLinkObservation::Connecting => Self::Connecting,
            FfiLinkObservation::Connected { route_kind, rtt_ms } => Self::Connected {
                route_kind: route_kind.into(),
                rtt_ms,
            },
            FfiLinkObservation::ProbeSent => Self::ProbeSent,
            FfiLinkObservation::Answered { rtt_ms } => Self::Answered { rtt_ms },
            FfiLinkObservation::Closed {
                close_code,
                retry_at_ms,
            } => Self::Closed {
                close_code,
                retry_at_ms,
            },
            FfiLinkObservation::Stopped => Self::Stopped,
        }
    }
}

/// One host's link right now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiLinkHealth {
    pub environment_id: String,
    pub phase: FfiLinkPhase,
    pub route_kind: Option<FfiSupervisorRouteKind>,
    /// The Hub that carries this peer when it has no socket of its own. The other values are that Hub's.
    pub via_hub_id: Option<String>,
    pub smoothed_rtt_ms: Option<u64>,
    pub last_rtt_ms: Option<u64>,
    pub last_inbound_age_ms: Option<u64>,
    pub phase_elapsed_ms: u64,
    pub next_retry_at_ms: Option<u64>,
    /// The relay's data cap (4430) forbids a dial before this time.
    pub dial_blocked_until_ms: Option<u64>,
    /// Tell the person that the connection is slow. A check and a sync never set it. It turns true after 3 s of
    /// Reconnecting without any event, so read the health again then.
    pub show_slow_notice: bool,
}

impl From<LinkHealth> for FfiLinkHealth {
    fn from(v: LinkHealth) -> Self {
        Self {
            environment_id: v.environment_id,
            phase: v.phase.into(),
            route_kind: v.route_kind.map(Into::into),
            via_hub_id: v.via_hub_id,
            smoothed_rtt_ms: v.smoothed_rtt_ms,
            last_rtt_ms: v.last_rtt_ms,
            last_inbound_age_ms: v.last_inbound_age_ms,
            phase_elapsed_ms: v.phase_elapsed_ms,
            next_retry_at_ms: v.next_retry_at_ms,
            dial_blocked_until_ms: v.dial_blocked_until_ms,
            show_slow_notice: v.show_slow_notice,
        }
    }
}

/// What a wake or a path change set in motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiLinkRecoveryReport {
    /// Connected sockets of the supervisor that have to answer now.
    pub sockets_probed: u32,
    pub dials_restarted: u32,
    pub hosts_redialed: u32,
    /// Relay tunnels that take no new session.
    pub tunnels_retired: u32,
    /// Relay and direct links of the process that have to answer now.
    pub links_probed: u32,
    pub idle_http_sessions_closed: u32,
}
