//! Connection catalog, 1-hop socket governor, lifecycle coordination, and route racing (`M1-A`).
//!
//! Disjoint lane ownership: `M1-A` owns `crates/goat2-client-core/src/supervisor/**` and
//! `crates/goat2-client-ffi/src/supervisor_ffi.rs`.
//!
//! Pure deterministic state machines with zero I/O, zero wall-clock calls, and zero FFI/platform
//! dependencies, directly reusable across Web/WASM, iOS, and Android.

pub mod backoff;
pub mod catalog;
pub mod coordinator;
mod coordinator_failover;
mod coordinator_transport;
pub mod drain;
pub mod events;
pub mod governor;
mod governor_lifecycle;
mod governor_slot_timers;
mod governor_slots;
pub mod hub_failover;
pub mod link_health;
mod link_probe;
mod link_recovery;
mod link_telemetry;
pub mod machine_interest;
pub mod route_race;
pub mod types;

#[cfg(test)]
mod tests_catalog;
#[cfg(test)]
mod tests_governor;
#[cfg(test)]
mod tests_hub_failover;
#[cfg(test)]
mod tests_link_health;
#[cfg(test)]
mod tests_link_recovery;
#[cfg(test)]
mod tests_machine_interest;
#[cfg(test)]
mod tests_r2_regressions;
#[cfg(test)]
mod tests_r3_regressions;
#[cfg(test)]
mod tests_r5_regressions;
#[cfg(test)]
mod tests_regressions;

pub use backoff::{BackoffController, DeterministicRng};
pub use catalog::{
    CatalogHostInput, DIRECT_HINTS_SCHEMA_VERSION, DirectHintsPersistencePayload, HostCatalog,
    MAX_DIRECT_HINTS_JSON_BYTES, PersistedHostDirectHints,
};
pub use coordinator::ConnectionSupervisor;
pub use drain::{EventDrainQueue, event_byte_cost};
pub use events::{
    GovernorHostState, NetworkConnectivity, RouteCandidate, SocketEventDisposition,
    SocketEvictionReason, SocketRole, SubscriptionFreezeReason, SupervisorCommand, SupervisorEvent,
    SupervisorEventBatch, SupervisorStats,
};
pub use governor::ConnectionGovernor;
pub use hub_failover::{
    HUB_FAILBACK_PROBE_BASE_MS, HUB_FAILBACK_PROBE_MAX_MS, HUB_FAILBACK_STABLE_MS,
    HUB_FAILOVER_GRACE_MS, HUB_FAILOVER_RETRY_BASE_MS, HUB_FAILOVER_RETRY_MAX_MS, HubCandidate,
    HubFailoverConfig, HubFailoverMachine, HubFailoverReason, HubFailoverState, HubHealth,
    hub_health_from_governor, order_hub_candidates,
};
pub use link_health::{
    DEGRADED_ENTER_RTT_MS, DEGRADED_EXIT_RTT_MS, DEGRADED_MIN_SAMPLES, LinkHealth, LinkObservation,
    LinkPhase, LinkRecoveryReport, RttEstimator, SLOW_NOTICE_AFTER_MS, shows_slow_notice,
};
pub use machine_interest::{
    FoldedMachineInterest, FoldedMachineInterestPlan, MachineInterestInput, MachineInterestLevel,
    MobileInterestTab, SocketTarget, SocketTargetReason, fold_machine_interest_levels,
};
pub use route_race::{PlannedRaceLeg, RaceWinOutcome, RouteRaceEngine, StickyWinner};
pub use types::{
    BETTER_ROUTE_COOLDOWN_MS, CatalogDiff, CatalogHostEntry, CatalogMachineSummary,
    ConnectionStatus, DEFAULT_CIRCUIT_COOLDOWN_MS, DEFAULT_CIRCUIT_FAILURE_THRESHOLD,
    DIRECT_HEAD_START_MS, DIRECT_SOCKET_BACKGROUND_CLOSE_MS, DIRECT_SOCKET_LAN_IDLE_CLOSE_MS,
    DIRECT_SOCKET_RELAY_IDLE_CLOSE_MS, DIRECT_SOCKET_SWITCH_GRACE_MS, DirectAddressHint,
    DrainState, HYSTERESIS_RTT_MARGIN_MS, HostRole, KEEPALIVE_ACTIVE_INTERVAL_MS,
    KEEPALIVE_FOREGROUND_INTERVAL_MS, KEEPALIVE_MOBILE_QUIET_INTERVAL_MS,
    KEEPALIVE_PONG_TIMEOUT_MS, MAX_ACTIVE_MOBILE_SOCKETS, MAX_CATALOG_HOSTS,
    MAX_DIRECT_ADDRESSES_PER_HOST, MAX_QUEUED_SUPERVISOR_EVENTS, MAX_RACING_MOBILE_SOCKETS,
    MOBILE_RESUME_SETTLE_MS, MachineConnectionKind, PARALLEL_REPLACEMENT_DELAY_MS,
    PEN_BUSY_CLOSE_CODE, PEN_OVER_CAP_BACKOFF_MS, PEN_OVER_CAP_CLOSE_CODE, PROBE_ANSWER_LIMIT_MS,
    PROBE_ANSWER_MAX_MS, PROBE_ANSWER_MIN_MS, PROBE_ANSWER_REPEATED_MAX_MS, PeerReachability,
    QUIET_RESUME_MS, RECONNECT_BASE_DELAY_MS, RECONNECT_HEALTHY_RESET_MS, RECONNECT_MAX_DELAY_MS,
    REPLACEMENT_LIMIT_MS, RouteKind, RoutePreference, STALE_DIAL_AGE_MS,
    STICKY_WINNER_HYSTERESIS_MS, SUPERVISOR_EVENT_OVERHEAD_BYTES, SupervisorConfig,
    SupervisorError, UPLINK_BUSY_ANSWER_MS,
};
