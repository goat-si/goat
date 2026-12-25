package si.goat.mobile.features.settings.machines

import java.util.Locale
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsHubFailoverState
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.account.machines

/**
 * Pure Offline Hub Recovery & Standby Promotion policy matching RN
 * `packages/goat2-client/src/hubPolicy.ts:9-42,375-455`,
 * `apps/mobile/src/features/connection/OfflineHubRecoveryBanner.tsx:51-210`, and
 * `apps/mobile/src/features/home/workspace-connection-status.ts:38-71`.
 */
enum class StandbyHubRecoveryPhase {
    OFFLINE,
    CHECKING,
    BACK,
}

sealed interface OfflineHubRecovery {
    data object None : OfflineHubRecovery

    data class FailedOverToStandby(
        val offlineHub: SettingsMachine,
        val standby: SettingsMachine,
        val recoveryPhase: StandbyHubRecoveryPhase,
    ) : OfflineHubRecovery

    data class HubOfflineStandbyAvailable(
        val offlineHub: SettingsMachine,
        val standby: SettingsMachine,
    ) : OfflineHubRecovery

    data class HubOfflineNoStandby(
        val offlineHub: SettingsMachine,
    ) : OfflineHubRecovery
}

internal object OfflineHubRecoveryEvaluator {
    private val LAPTOP_PATTERN = Regex(
        """\b(macbook|laptop|notebook|thinkpad|xps|ultrabook|surface\s*laptop|chromebook|zenbook|gram)\b""",
        RegexOption.IGNORE_CASE,
    )
    private val DESKTOP_PATTERN = Regex(
        """\b(mac\s*studio|mac\s*mini|mac\s*pro|imac|desktop|workstation|studio)\b""",
        RegexOption.IGNORE_CASE,
    )
    private val SERVER_PATTERN = Regex(
        """\b(server|linux|ubuntu|debian|fedora|arch|nixos|vm|vps|cloud|node|box|rack|homelab|nas|docker|lidge|pen-cc)\b""",
        RegexOption.IGNORE_CASE,
    )

    /** True when promoting this machine to Hub should warn that laptops sleep when closed (hubPolicy.ts:40). */
    fun isSleepProne(name: String, machineKind: String? = null): Boolean {
        val kind = machineKind?.trim()?.lowercase(Locale.ROOT).orEmpty()
        if (kind == "laptop") return true
        if (kind in setOf("desktop", "imac", "studio", "mini", "server", "linux", "cloud", "vm")) return false
        val trimmed = name.trim()
        if (LAPTOP_PATTERN.containsMatchIn(trimmed)) return true
        if (DESKTOP_PATTERN.containsMatchIn(trimmed) || SERVER_PATTERN.containsMatchIn(trimmed)) return false
        return false
    }

    private fun connectionStateOf(machine: SettingsMachine): String =
        machine.connectionState?.trim()?.lowercase(Locale.ROOT)?.takeIf { it.isNotEmpty() }
            ?: if (machine.online) "connected" else "error"

    private fun standbyPhase(preferred: SettingsMachine, probing: Boolean): StandbyHubRecoveryPhase {
        val state = connectionStateOf(preferred)
        if (state == "connected" || preferred.online) return StandbyHubRecoveryPhase.BACK
        if (probing || state == "connecting" || state == "reconnecting") return StandbyHubRecoveryPhase.CHECKING
        return StandbyHubRecoveryPhase.OFFLINE
    }

    fun evaluate(
        machines: List<SettingsMachine>,
        failover: SettingsHubFailoverState = SettingsHubFailoverState(),
    ): OfflineHubRecovery {
        if (machines.isEmpty()) return OfflineHubRecovery.None
        val preferred = machines.firstOrNull { it.isHub } ?: machines.first()

        // If the phone itself is offline (all machines report "offline"), no machine is at fault.
        if (machines.all { connectionStateOf(it) == "offline" }) return OfflineHubRecovery.None

        val preferredOnline = preferred.enabled && preferred.online && connectionStateOf(preferred) == "connected"
        if (preferredOnline && !failover.failedOver) return OfflineHubRecovery.None

        val onlineAlternatives = machines.filter { candidate ->
            candidate.id != preferred.id &&
                candidate.enabled &&
                candidate.online &&
                connectionStateOf(candidate) == "connected" &&
                !candidate.serverUpdateRequired
        }.sortedBy { if (isSleepProne(it.label, it.machineKind)) 1 else 0 }

        val activeStandby = if (failover.failedOver && failover.activeHubId != null && failover.activeHubId != preferred.id) {
            onlineAlternatives.firstOrNull { it.id == failover.activeHubId }
        } else {
            null
        }
        if (activeStandby != null) {
            val phase = standbyPhase(preferred, failover.failbackProbeId == preferred.id)
            return OfflineHubRecovery.FailedOverToStandby(preferred, activeStandby, phase)
        }
        val recommended = onlineAlternatives.firstOrNull()
        if (recommended != null) {
            return OfflineHubRecovery.HubOfflineStandbyAvailable(preferred, recommended)
        }
        return OfflineHubRecovery.HubOfflineNoStandby(preferred)
    }

    fun title(recovery: OfflineHubRecovery): String? = when (recovery) {
        OfflineHubRecovery.None -> null
        is OfflineHubRecovery.FailedOverToStandby -> "Connected through standby computer ${recovery.standby.label}"
        is OfflineHubRecovery.HubOfflineStandbyAvailable -> "Main computer (${recovery.offlineHub.label}) is offline"
        is OfflineHubRecovery.HubOfflineNoStandby -> "Main computer (${recovery.offlineHub.label}) is offline"
    }

    fun detail(recovery: OfflineHubRecovery): String? = when (recovery) {
        OfflineHubRecovery.None -> null
        is OfflineHubRecovery.FailedOverToStandby -> when (recovery.recoveryPhase) {
            StandbyHubRecoveryPhase.OFFLINE ->
                "${recovery.offlineHub.label} is offline. This phone moves back to it automatically when it returns."
            StandbyHubRecoveryPhase.CHECKING ->
                "Checking whether ${recovery.offlineHub.label} is back. This phone moves back to it automatically."
            StandbyHubRecoveryPhase.BACK ->
                "${recovery.offlineHub.label} is back. Moving back to it shortly."
        }
        is OfflineHubRecovery.HubOfflineStandbyAvailable ->
            "Switch to ${recovery.standby.label} now or make it your main computer."
        is OfflineHubRecovery.HubOfflineNoStandby ->
            "Bring it back online or manage your saved machines."
    }

    fun promoteConfirmation(recovery: OfflineHubRecovery): SettingsConfirmation.PromoteHub? = when (recovery) {
        is OfflineHubRecovery.FailedOverToStandby -> SettingsConfirmation.PromoteHub(
            machineId = recovery.standby.id,
            targetLabel = recovery.standby.label,
            currentHubLabel = recovery.offlineHub.label,
            sleepProne = isSleepProne(recovery.standby.label, recovery.standby.machineKind),
        )
        is OfflineHubRecovery.HubOfflineStandbyAvailable -> SettingsConfirmation.PromoteHub(
            machineId = recovery.standby.id,
            targetLabel = recovery.standby.label,
            currentHubLabel = recovery.offlineHub.label,
            sleepProne = isSleepProne(recovery.standby.label, recovery.standby.machineKind),
        )
        else -> null
    }
}
