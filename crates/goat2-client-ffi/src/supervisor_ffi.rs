//! UniFFI megazord seam for `M1-A` (`SupervisorHandle`, catalog, connection governor & route racing).
//!
//! Disjoint lane ownership: `M1-A` owns `crates/goat2-client-ffi/src/supervisor_ffi.rs` and
//! `crates/goat2-client-ffi/src/supervisor_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

mod convert;
mod convert_events;
mod convert_failover;
mod handle;
mod link_recovery;
mod types;
mod types_failover;
mod types_link_health;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_failover;
#[cfg(test)]
pub(crate) mod tests_link_recovery;

pub use goat2_client_core::supervisor::{MAX_ACTIVE_MOBILE_SOCKETS, SupervisorError};
pub use handle::{SupervisorChangeListener, SupervisorHandle};
pub use types::{
    FfiSupervisorCatalogDiff, FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConfig,
    FfiSupervisorConnectionKind, FfiSupervisorConnectionStatus, FfiSupervisorDirectAddressHint,
    FfiSupervisorDrainState, FfiSupervisorError, FfiSupervisorEvent, FfiSupervisorEventBatch,
    FfiSupervisorEvictionReason, FfiSupervisorFreezeReason, FfiSupervisorHostInput,
    FfiSupervisorHostRecord, FfiSupervisorHostRole, FfiSupervisorHostState,
    FfiSupervisorLifecyclePhase, FfiSupervisorListenerError, FfiSupervisorNetworkConnectivity,
    FfiSupervisorPeerReachability, FfiSupervisorRouteCandidate, FfiSupervisorRouteKind,
    FfiSupervisorRoutePreference, FfiSupervisorSocketEventDisposition, FfiSupervisorSocketRole,
    FfiSupervisorStats, FfiSupervisorSurface,
};
pub use types_failover::{
    FfiFoldedMachineInterest, FfiFoldedMachineInterestPlan, FfiHubCandidate, FfiHubFailoverConfig,
    FfiHubFailoverReason, FfiHubFailoverState, FfiHubHealth, FfiMachineInterestInput,
    FfiMachineInterestLevel, FfiMobileInterestTab, FfiSocketTarget, FfiSocketTargetReason,
};
pub use types_link_health::{
    FfiLinkHealth, FfiLinkObservation, FfiLinkPhase, FfiLinkRecoveryReport,
};
