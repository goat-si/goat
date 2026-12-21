//! Conversions between `goat2-client-core` Hub failover / machine-interest types and UniFFI.

use goat2_client_core::supervisor::{
    FoldedMachineInterest, FoldedMachineInterestPlan, HubCandidate, HubFailoverConfig,
    HubFailoverReason, HubFailoverState, HubHealth, MachineInterestInput, MachineInterestLevel,
    MobileInterestTab, SocketTarget, SocketTargetReason,
};

use super::types_failover::{
    FfiFoldedMachineInterest, FfiFoldedMachineInterestPlan, FfiHubCandidate, FfiHubFailoverConfig,
    FfiHubFailoverReason, FfiHubFailoverState, FfiHubHealth, FfiMachineInterestInput,
    FfiMachineInterestLevel, FfiMobileInterestTab, FfiSocketTarget, FfiSocketTargetReason,
};

impl From<FfiHubFailoverConfig> for HubFailoverConfig {
    fn from(v: FfiHubFailoverConfig) -> Self {
        Self {
            grace_ms: v.grace_ms,
            failback_stable_ms: v.failback_stable_ms,
            retry_base_ms: v.retry_base_ms,
            retry_max_ms: v.retry_max_ms,
            probe_base_ms: v.probe_base_ms,
            probe_max_ms: v.probe_max_ms,
        }
    }
}

impl From<FfiHubCandidate> for HubCandidate {
    fn from(v: FfiHubCandidate) -> Self {
        Self {
            environment_id: v.environment_id,
            desktop_class: v.desktop_class,
            standby: v.standby,
        }
    }
}

impl From<FfiHubHealth> for HubHealth {
    fn from(v: FfiHubHealth) -> Self {
        match v {
            FfiHubHealth::Healthy => Self::Healthy,
            FfiHubHealth::Down => Self::Down,
            FfiHubHealth::Paused => Self::Paused,
            FfiHubHealth::Idle => Self::Idle,
        }
    }
}

impl From<HubFailoverReason> for FfiHubFailoverReason {
    fn from(v: HubFailoverReason) -> Self {
        match v {
            HubFailoverReason::PreferredUnreachable => Self::PreferredUnreachable,
            HubFailoverReason::StandbyUnreachable => Self::StandbyUnreachable,
        }
    }
}

impl From<HubFailoverState> for FfiHubFailoverState {
    fn from(v: HubFailoverState) -> Self {
        Self {
            preferred_hub_id: v.preferred_hub_id,
            active_hub_id: v.active_hub_id,
            failed_over: v.failed_over,
            failover_reason: v.failover_reason.map(Into::into),
            standby_candidates: v.standby_candidates,
            failback_probe_id: v.failback_probe_id,
        }
    }
}

impl From<FfiMachineInterestLevel> for MachineInterestLevel {
    fn from(v: FfiMachineInterestLevel) -> Self {
        match v {
            FfiMachineInterestLevel::Summary => Self::Summary,
            FfiMachineInterestLevel::Visible => Self::Visible,
            FfiMachineInterestLevel::Focus => Self::Focus,
        }
    }
}

impl From<MachineInterestLevel> for FfiMachineInterestLevel {
    fn from(v: MachineInterestLevel) -> Self {
        match v {
            MachineInterestLevel::Summary => Self::Summary,
            MachineInterestLevel::Visible => Self::Visible,
            MachineInterestLevel::Focus => Self::Focus,
        }
    }
}

impl From<FfiMobileInterestTab> for MobileInterestTab {
    fn from(v: FfiMobileInterestTab) -> Self {
        match v {
            FfiMobileInterestTab::Bots => Self::Bots,
            FfiMobileInterestTab::Threads => Self::Threads,
            FfiMobileInterestTab::Inbox => Self::Inbox,
            FfiMobileInterestTab::Library => Self::Library,
        }
    }
}

impl From<SocketTargetReason> for FfiSocketTargetReason {
    fn from(v: SocketTargetReason) -> Self {
        match v {
            SocketTargetReason::HomeHub => Self::HomeHub,
            SocketTargetReason::FailoverStandby => Self::FailoverStandby,
            SocketTargetReason::FocusedPeer => Self::FocusedPeer,
            SocketTargetReason::LingeringPeer => Self::LingeringPeer,
            SocketTargetReason::FailbackProbe => Self::FailbackProbe,
        }
    }
}

impl From<FfiMachineInterestInput> for MachineInterestInput {
    fn from(v: FfiMachineInterestInput) -> Self {
        Self {
            tab: v.tab.into(),
            settings_open: v.settings_open,
            route_environment_id: v.route_environment_id,
            explicit_peer_id: v.explicit_peer_id,
            persisted_focused_environment_id: v.persisted_focused_environment_id,
            visible_environment_ids: v.visible_environment_ids,
            hidden: v.hidden,
            explicit_peers_only: v.explicit_peers_only,
            clear_direct_peer: v.clear_direct_peer,
        }
    }
}

impl From<SocketTarget> for FfiSocketTarget {
    fn from(v: SocketTarget) -> Self {
        Self {
            environment_id: v.environment_id,
            role: v.role.into(),
            reason: v.reason.into(),
            release_deadline_ms: v.release_deadline_ms,
            release_reason: v.release_reason.map(Into::into),
        }
    }
}

impl From<FoldedMachineInterest> for FfiFoldedMachineInterest {
    fn from(v: FoldedMachineInterest) -> Self {
        Self {
            environment_id: v.environment_id,
            level: v.level.into(),
            open_machine: v.open_machine,
        }
    }
}

impl From<FoldedMachineInterestPlan> for FfiFoldedMachineInterestPlan {
    fn from(v: FoldedMachineInterestPlan) -> Self {
        Self {
            max_active_sockets: v.max_active_sockets,
            home_hub_id: v.home_hub_id,
            direct_peer_id: v.direct_peer_id,
            failback_probe_id: v.failback_probe_id,
            active_targets: v.active_targets.into_iter().map(Into::into).collect(),
            evict_environment_ids: v.evict_environment_ids,
            machine_interests: v.machine_interests.into_iter().map(Into::into).collect(),
            direct_release_deadline_ms: v.direct_release_deadline_ms,
            direct_release_reason: v.direct_release_reason.map(Into::into),
            next_deadline_ms: v.next_deadline_ms,
            hub_failover: v.hub_failover.into(),
        }
    }
}
