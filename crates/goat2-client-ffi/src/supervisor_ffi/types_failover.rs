//! Flat UniFFI-safe records and enums for cross-host Hub failover and one-hop
//! `fold_machine_interest` on [`super::SupervisorHandle`].

use super::types::{FfiSupervisorEvictionReason, FfiSupervisorSocketRole};

/// Timing configuration for cross-host Hub failover (`apps/mobile/src/connection/hubFailover.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubFailoverConfig {
    pub grace_ms: u64,
    pub failback_stable_ms: u64,
    pub retry_base_ms: u64,
    pub retry_max_ms: u64,
    pub probe_base_ms: u64,
    pub probe_max_ms: u64,
}

/// Candidate machine eligible to serve as Socket #1 Hub.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubCandidate {
    pub environment_id: String,
    pub desktop_class: bool,
    pub standby: bool,
}

/// Normalized health report for one candidate host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubHealth {
    Healthy,
    Down,
    Paused,
    Idle,
}

/// Reason why Hub failover promoted a standby machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiHubFailoverReason {
    PreferredUnreachable,
    StandbyUnreachable,
}

/// Snapshot of the cross-host Hub failover state machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiHubFailoverState {
    pub preferred_hub_id: Option<String>,
    pub active_hub_id: Option<String>,
    pub failed_over: bool,
    pub failover_reason: Option<FfiHubFailoverReason>,
    pub standby_candidates: Vec<String>,
    pub failback_probe_id: Option<String>,
}

/// Wire-level machine interest priority (`Focus > Visible > Summary`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMachineInterestLevel {
    Summary,
    Visible,
    Focus,
}

/// Top-level mobile navigation tab driving one-hop demand folding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMobileInterestTab {
    Bots,
    Threads,
    Inbox,
    Library,
}

/// Role/reason explaining why a host is included in [`FfiFoldedMachineInterestPlan::active_targets`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSocketTargetReason {
    HomeHub,
    FailoverStandby,
    FocusedPeer,
    LingeringPeer,
    FailbackProbe,
}

/// UI surface and visibility snapshot passed into [`super::SupervisorHandle::fold_machine_interest`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMachineInterestInput {
    pub tab: FfiMobileInterestTab,
    pub settings_open: bool,
    pub route_environment_id: Option<String>,
    pub explicit_peer_id: Option<String>,
    pub persisted_focused_environment_id: Option<String>,
    pub visible_environment_ids: Vec<String>,
    pub hidden: bool,
    pub explicit_peers_only: bool,
    pub clear_direct_peer: bool,
}

/// One desired active socket in the `MAX_ACTIVE_MOBILE_SOCKETS = 2` folded target set.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSocketTarget {
    pub environment_id: String,
    pub role: FfiSupervisorSocketRole,
    pub reason: FfiSocketTargetReason,
    pub release_deadline_ms: Option<u64>,
    pub release_reason: Option<FfiSupervisorEvictionReason>,
}

/// Per-machine folded wire interest level (`Focus > Visible > Summary`, `Summary` when hidden).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFoldedMachineInterest {
    pub environment_id: String,
    pub level: FfiMachineInterestLevel,
    pub open_machine: bool,
}

/// Deterministic folded socket-target & interest plan returned by `fold_machine_interest`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFoldedMachineInterestPlan {
    pub max_active_sockets: u32,
    pub home_hub_id: Option<String>,
    pub direct_peer_id: Option<String>,
    pub failback_probe_id: Option<String>,
    pub active_targets: Vec<FfiSocketTarget>,
    pub evict_environment_ids: Vec<String>,
    pub machine_interests: Vec<FfiFoldedMachineInterest>,
    pub direct_release_deadline_ms: Option<u64>,
    pub direct_release_reason: Option<FfiSupervisorEvictionReason>,
    pub next_deadline_ms: Option<u64>,
    pub hub_failover: FfiHubFailoverState,
}
