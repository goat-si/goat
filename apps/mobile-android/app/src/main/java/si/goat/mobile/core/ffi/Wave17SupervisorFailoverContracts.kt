package si.goat.mobile.core.ffi

import si.goat.mobile.core.transport.SupervisorEvictionKind

/**
 * Pure-Kotlin Wave 17-D contracts for cross-host Hub failover and one-hop machine interest
 * folding on Rust `SupervisorHandle` (`crates/goat2-client-ffi/src/supervisor_ffi/`).
 */
internal data class RustHubFailoverConfig(
    val graceMs: Long,
    val failbackStableMs: Long,
    val retryBaseMs: Long,
    val retryMaxMs: Long,
    val probeBaseMs: Long,
    val probeMaxMs: Long,
)

internal data class RustHubCandidate(
    val environmentId: String,
    val desktopClass: Boolean,
    val standby: Boolean,
)

internal enum class RustHubHealth { HEALTHY, DOWN, PAUSED, IDLE }

internal enum class RustHubFailoverReason { PREFERRED_UNREACHABLE, STANDBY_UNREACHABLE }

internal data class RustHubFailoverState(
    val preferredHubId: String?,
    val activeHubId: String?,
    val failedOver: Boolean,
    val failoverReason: RustHubFailoverReason?,
    val standbyCandidates: List<String>,
    val failbackProbeId: String?,
)

internal enum class RustMachineInterestLevel { SUMMARY, VISIBLE, FOCUS }

internal enum class RustMobileInterestTab { BOTS, THREADS, INBOX, LIBRARY }

internal enum class RustSupervisorSocketRole { HOME, DIRECT }

internal enum class RustSocketTargetReason {
    HOME_HUB,
    FAILOVER_STANDBY,
    FOCUSED_PEER,
    LINGERING_PEER,
    FAILBACK_PROBE,
}

internal data class RustMachineInterestInput(
    val tab: RustMobileInterestTab,
    val settingsOpen: Boolean,
    val routeEnvironmentId: String?,
    val explicitPeerId: String?,
    val persistedFocusedEnvironmentId: String?,
    val visibleEnvironmentIds: List<String>,
    val hidden: Boolean,
    val explicitPeersOnly: Boolean,
    val clearDirectPeer: Boolean,
)

internal data class RustSocketTarget(
    val environmentId: String,
    val role: RustSupervisorSocketRole,
    val reason: RustSocketTargetReason,
    val releaseDeadlineMs: Long?,
    val releaseReason: SupervisorEvictionKind?,
)

internal data class RustFoldedMachineInterest(
    val environmentId: String,
    val level: RustMachineInterestLevel,
    val openMachine: Boolean,
)

internal data class RustFoldedMachineInterestPlan(
    val maxActiveSockets: Int,
    val homeHubId: String?,
    val directPeerId: String?,
    val failbackProbeId: String?,
    val activeTargets: List<RustSocketTarget>,
    val evictEnvironmentIds: List<String>,
    val machineInterests: List<RustFoldedMachineInterest>,
    val directReleaseDeadlineMs: Long?,
    val directReleaseReason: SupervisorEvictionKind?,
    val nextDeadlineMs: Long?,
    val hubFailover: RustHubFailoverState,
)
