package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiFoldedMachineInterestPlan
import expo.modules.goatpenrs.core.FfiHubCandidate
import expo.modules.goatpenrs.core.FfiHubFailoverConfig
import expo.modules.goatpenrs.core.FfiHubFailoverReason
import expo.modules.goatpenrs.core.FfiHubFailoverState
import expo.modules.goatpenrs.core.FfiHubHealth
import expo.modules.goatpenrs.core.FfiMachineInterestInput
import expo.modules.goatpenrs.core.FfiMachineInterestLevel
import expo.modules.goatpenrs.core.FfiMobileInterestTab
import expo.modules.goatpenrs.core.FfiSupervisorEvictionReason
import si.goat.mobile.core.transport.SupervisorEvictionKind

/**
 * Compile-time Wave 17-D mappers for `SupervisorHandle` Hub failover & interest folding
 * (keeps `DirectSupervisorUniFfi.kt` strictly below the 800-line ceiling).
 */
internal object DirectSupervisorFailoverMappers {
    fun toFfiConfig(c: RustHubFailoverConfig): FfiHubFailoverConfig = FfiHubFailoverConfig(
        graceMs = c.graceMs.coerceAtLeast(0L).toULong(),
        failbackStableMs = c.failbackStableMs.coerceAtLeast(0L).toULong(),
        retryBaseMs = c.retryBaseMs.coerceAtLeast(0L).toULong(),
        retryMaxMs = c.retryMaxMs.coerceAtLeast(0L).toULong(),
        probeBaseMs = c.probeBaseMs.coerceAtLeast(0L).toULong(),
        probeMaxMs = c.probeMaxMs.coerceAtLeast(0L).toULong(),
    )

    fun toFfiCandidate(c: RustHubCandidate): FfiHubCandidate = FfiHubCandidate(
        environmentId = c.environmentId,
        desktopClass = c.desktopClass,
        standby = c.standby,
    )

    fun toFfiHealth(h: RustHubHealth): FfiHubHealth = FfiHubHealth.valueOf(h.name)

    fun mapState(s: FfiHubFailoverState): RustHubFailoverState = RustHubFailoverState(
        preferredHubId = s.preferredHubId,
        activeHubId = s.activeHubId,
        failedOver = s.failedOver,
        failoverReason = s.failoverReason?.let { r: FfiHubFailoverReason -> RustHubFailoverReason.valueOf(r.name) },
        standbyCandidates = s.standbyCandidates,
        failbackProbeId = s.failbackProbeId,
    )

    fun toFfiInterestInput(input: RustMachineInterestInput): FfiMachineInterestInput = FfiMachineInterestInput(
        tab = FfiMobileInterestTab.valueOf(input.tab.name),
        settingsOpen = input.settingsOpen,
        routeEnvironmentId = input.routeEnvironmentId,
        explicitPeerId = input.explicitPeerId,
        persistedFocusedEnvironmentId = input.persistedFocusedEnvironmentId,
        visibleEnvironmentIds = input.visibleEnvironmentIds,
        hidden = input.hidden,
        explicitPeersOnly = input.explicitPeersOnly,
        clearDirectPeer = input.clearDirectPeer,
    )

    fun toFfiInterestLevel(level: RustMachineInterestLevel): FfiMachineInterestLevel =
        FfiMachineInterestLevel.valueOf(level.name)

    fun mapInterestLevel(level: FfiMachineInterestLevel): RustMachineInterestLevel =
        RustMachineInterestLevel.valueOf(level.name)

    fun mapPlan(plan: FfiFoldedMachineInterestPlan): RustFoldedMachineInterestPlan = RustFoldedMachineInterestPlan(
        maxActiveSockets = plan.maxActiveSockets.toInt(),
        homeHubId = plan.homeHubId,
        directPeerId = plan.directPeerId,
        failbackProbeId = plan.failbackProbeId,
        activeTargets = plan.activeTargets.map { t ->
            RustSocketTarget(
                environmentId = t.environmentId,
                role = RustSupervisorSocketRole.valueOf(t.role.name),
                reason = RustSocketTargetReason.valueOf(t.reason.name),
                releaseDeadlineMs = t.releaseDeadlineMs?.toLong(),
                releaseReason = t.releaseReason?.let(::mapEviction),
            )
        },
        evictEnvironmentIds = plan.evictEnvironmentIds,
        machineInterests = plan.machineInterests.map { mi ->
            RustFoldedMachineInterest(
                environmentId = mi.environmentId,
                level = mapInterestLevel(mi.level),
                openMachine = mi.openMachine,
            )
        },
        directReleaseDeadlineMs = plan.directReleaseDeadlineMs?.toLong(),
        directReleaseReason = plan.directReleaseReason?.let(::mapEviction),
        nextDeadlineMs = plan.nextDeadlineMs?.toLong(),
        hubFailover = mapState(plan.hubFailover),
    )

    private fun mapEviction(reason: FfiSupervisorEvictionReason): SupervisorEvictionKind = when (reason) {
        FfiSupervisorEvictionReason.REPLACED -> SupervisorEvictionKind.REPLACED
        FfiSupervisorEvictionReason.IDLE -> SupervisorEvictionKind.IDLE
        FfiSupervisorEvictionReason.SWITCH_GRACE -> SupervisorEvictionKind.SWITCH_GRACE
        FfiSupervisorEvictionReason.BACKGROUND -> SupervisorEvictionKind.BACKGROUND
        FfiSupervisorEvictionReason.RACE_LOST -> SupervisorEvictionKind.RACE_LOST
        FfiSupervisorEvictionReason.HOST_REMOVED -> SupervisorEvictionKind.HOST_REMOVED
        FfiSupervisorEvictionReason.REVOKED -> SupervisorEvictionKind.REVOKED
        FfiSupervisorEvictionReason.KEEPALIVE_TIMEOUT -> SupervisorEvictionKind.KEEPALIVE_TIMEOUT
    }
}
