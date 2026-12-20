package si.goat.mobile.features.pairing.fleet

import androidx.compose.runtime.Immutable
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.core.models.WorkspaceSnapshot

const val MAX_PINNED_MACHINES: Int = 5
const val MAX_RECENT_MACHINES: Int = 5

enum class FleetHealthFilter {
    ALL,
    NEEDS_YOU,
    ONLINE,
    OFFLINE,
}

enum class FleetMachineStatus(val label: String) {
    ONLINE("Online"),
    CONNECTING("Connecting"),
    SLEEPING("Sleeping"),
    OFFLINE("Offline"),
    SWITCHED_OFF("Switched off"),
    ERROR("Error"),
}

enum class FleetSwitcherSectionKind(val title: String) {
    PINNED("Pinned"),
    RECENT("Recent"),
    ALL("All machines"),
}

@Immutable
data class FleetMachineSummary(
    val environmentId: String,
    val label: String,
    val status: FleetMachineStatus,
    val waitingCount: Int = 0,
    val runningCount: Int = 0,
    val displayUrl: String? = null,
    val isEnabled: Boolean = true,
)

@Immutable
data class FleetCounts(
    val total: Int,
    val online: Int,
    val needsYou: Int,
    val offline: Int,
)

@Immutable
sealed interface FleetSwitcherListItem {
    val id: String

    @Immutable
    data class Section(
        override val id: String,
        val section: FleetSwitcherSectionKind,
        val count: Int,
    ) : FleetSwitcherListItem

    @Immutable
    data class AllMachines(
        val total: Int,
        val online: Int,
    ) : FleetSwitcherListItem {
        override val id: String = "all_machines"
    }

    @Immutable
    data class Machine(
        override val id: String,
        val machine: FleetMachineSummary,
        val pinned: Boolean,
        val section: FleetSwitcherSectionKind,
    ) : FleetSwitcherListItem
}

/**
 * Pure fleet machine sorting, filtering, counting, and section layout logic.
 * Ports `apps/mobile/src/features/fleet/fleetModel.ts` 1:1.
 */
object FleetSwitcherModel {
    fun mapHostStatus(host: HostConnectionSummary): FleetMachineStatus = when {
        host.authExpired -> FleetMachineStatus.ERROR
        host.isOnline -> FleetMachineStatus.ONLINE
        else -> FleetMachineStatus.OFFLINE
    }

    fun mapConnectionState(connectionState: String, isEnabled: Boolean = true): FleetMachineStatus {
        if (connectionState == "switched_off") return FleetMachineStatus.SWITCHED_OFF
        if (!isEnabled) return FleetMachineStatus.SLEEPING
        return when (connectionState) {
            "connected" -> FleetMachineStatus.ONLINE
            "connecting", "reconnecting" -> FleetMachineStatus.CONNECTING
            "error", "unsupported" -> FleetMachineStatus.ERROR
            "available" -> FleetMachineStatus.SLEEPING
            else -> FleetMachineStatus.OFFLINE
        }
    }

    fun isOnline(machine: FleetMachineSummary): Boolean =
        machine.status == FleetMachineStatus.ONLINE || machine.status == FleetMachineStatus.CONNECTING

    fun isOffline(machine: FleetMachineSummary): Boolean =
        machine.status == FleetMachineStatus.OFFLINE ||
            machine.status == FleetMachineStatus.SLEEPING ||
            machine.status == FleetMachineStatus.SWITCHED_OFF ||
            machine.status == FleetMachineStatus.ERROR

    /** 0: Needs you -> 1: Online -> 2: Connecting / Sleeping / Offline / Switched off -> 3: Error */
    fun sortRank(machine: FleetMachineSummary): Int = when {
        machine.waitingCount > 0 -> 0
        machine.status == FleetMachineStatus.ONLINE -> 1
        machine.status == FleetMachineStatus.ERROR -> 3
        else -> 2
    }

    fun compare(left: FleetMachineSummary, right: FleetMachineSummary): Int {
        val rankDiff = sortRank(left) - sortRank(right)
        if (rankDiff != 0) return rankDiff
        if (right.waitingCount != left.waitingCount) return right.waitingCount - left.waitingCount
        if (right.runningCount != left.runningCount) return right.runningCount - left.runningCount
        return left.label.compareTo(right.label, ignoreCase = true)
    }

    fun computeCounts(machines: List<FleetMachineSummary>): FleetCounts {
        var online = 0
        var needsYou = 0
        var offline = 0
        for (machine in machines) {
            if (machine.status == FleetMachineStatus.ONLINE) online += 1
            if (machine.waitingCount > 0) needsYou += 1
            if (isOffline(machine)) offline += 1
        }
        return FleetCounts(
            total = machines.size,
            online = online,
            needsYou = needsYou,
            offline = offline,
        )
    }

    fun matchesFilter(machine: FleetMachineSummary, filter: FleetHealthFilter): Boolean = when (filter) {
        FleetHealthFilter.ALL -> true
        FleetHealthFilter.NEEDS_YOU -> machine.waitingCount > 0
        FleetHealthFilter.ONLINE -> isOnline(machine)
        FleetHealthFilter.OFFLINE -> isOffline(machine)
    }

    fun filterAndSort(
        machines: List<FleetMachineSummary>,
        query: String,
        filter: FleetHealthFilter,
        preserveOrder: Boolean = false,
    ): List<FleetMachineSummary> {
        val normalized = query.trim().lowercase()
        val matching = machines.filter { machine ->
            if (!matchesFilter(machine, filter)) return@filter false
            if (normalized.isEmpty()) return@filter true
            machine.label.lowercase().contains(normalized) ||
                machine.environmentId.lowercase().contains(normalized) ||
                (machine.displayUrl?.lowercase()?.contains(normalized) == true)
        }
        return if (preserveOrder) matching else matching.sortedWith(::compare)
    }

    fun buildListItems(
        machines: List<FleetMachineSummary>,
        query: String = "",
        filter: FleetHealthFilter = FleetHealthFilter.ALL,
        pinnedIds: List<String> = emptyList(),
        recentIds: List<String> = emptyList(),
        includeAllOption: Boolean = true,
        preserveOrder: Boolean = false,
    ): List<FleetSwitcherListItem> {
        val counts = computeCounts(machines)
        val filtered = filterAndSort(
            machines = machines,
            query = query,
            filter = filter,
            preserveOrder = preserveOrder,
        )
        val pinnedSet = pinnedIds.take(MAX_PINNED_MACHINES).toSet()
        val items = mutableListOf<FleetSwitcherListItem>()

        val isUnfiltered = query.trim().isEmpty() && filter == FleetHealthFilter.ALL
        if (includeAllOption && isUnfiltered && machines.isNotEmpty()) {
            items += FleetSwitcherListItem.AllMachines(
                total = counts.total,
                online = counts.online,
            )
        }

        if (!isUnfiltered) {
            for (machine in filtered) {
                items += FleetSwitcherListItem.Machine(
                    id = "search:${machine.environmentId}",
                    machine = machine,
                    pinned = machine.environmentId in pinnedSet,
                    section = FleetSwitcherSectionKind.ALL,
                )
            }
            return items
        }

        val byId = filtered.associateBy { it.environmentId }

        val pinnedMachines = buildList {
            for (id in pinnedIds) {
                if (size >= MAX_PINNED_MACHINES) break
                byId[id]?.let(::add)
            }
        }
        val recentMachines = buildList {
            for (id in recentIds) {
                if (size >= MAX_RECENT_MACHINES) break
                if (id in pinnedSet) continue
                byId[id]?.let(::add)
            }
        }

        if (pinnedMachines.isNotEmpty()) {
            items += FleetSwitcherListItem.Section(
                id = "section:pinned",
                section = FleetSwitcherSectionKind.PINNED,
                count = pinnedMachines.size,
            )
            for (machine in pinnedMachines) {
                items += FleetSwitcherListItem.Machine(
                    id = "pinned:${machine.environmentId}",
                    machine = machine,
                    pinned = true,
                    section = FleetSwitcherSectionKind.PINNED,
                )
            }
        }

        if (recentMachines.isNotEmpty()) {
            items += FleetSwitcherListItem.Section(
                id = "section:recent",
                section = FleetSwitcherSectionKind.RECENT,
                count = recentMachines.size,
            )
            for (machine in recentMachines) {
                items += FleetSwitcherListItem.Machine(
                    id = "recent:${machine.environmentId}",
                    machine = machine,
                    pinned = false,
                    section = FleetSwitcherSectionKind.RECENT,
                )
            }
        }

        if (filtered.isNotEmpty()) {
            items += FleetSwitcherListItem.Section(
                id = "section:all",
                section = FleetSwitcherSectionKind.ALL,
                count = filtered.size,
            )
            for (machine in filtered) {
                items += FleetSwitcherListItem.Machine(
                    id = "all:${machine.environmentId}",
                    machine = machine,
                    pinned = machine.environmentId in pinnedSet,
                    section = FleetSwitcherSectionKind.ALL,
                )
            }
        }

        return items
    }

    fun formatMetaLabel(machine: FleetMachineSummary): String = when {
        machine.waitingCount > 0 -> "Needs you \u00b7 ${machine.waitingCount}"
        machine.runningCount > 0 -> "${machine.status.label} \u00b7 ${machine.runningCount} working"
        else -> machine.status.label
    }

    /** Heuristic mirroring `@goat2/client` `isSleepProneMachine` for standby Hub promotion notice. */
    fun isSleepProneMachine(label: String): Boolean {
        val lower = label.lowercase()
        return lower.contains("macbook") ||
            lower.contains("laptop") ||
            lower.contains("thinkpad") ||
            lower.contains("surface") ||
            lower.contains("xps")
    }

    /** Selects the best online standby machine when the current Hub is offline (RN FleetSwitcherSheet.tsx:252-261). */
    fun resolveOfflineHubStandby(
        machines: List<FleetMachineSummary>,
        hubEnvironmentId: String?,
    ): Pair<FleetMachineSummary, FleetMachineSummary>? {
        val hub = hubEnvironmentId?.let { id -> machines.firstOrNull { it.environmentId == id } } ?: return null
        if (hub.status == FleetMachineStatus.ONLINE) return null
        val standby = machines
            .filter { it.environmentId != hub.environmentId && it.status == FleetMachineStatus.ONLINE }
            .sortedBy { if (isSleepProneMachine(it.label)) 1 else 0 }
            .firstOrNull() ?: return null
        return hub to standby
    }

    /** Builds [FleetMachineSummary] rows from [WorkspaceSnapshot.hosts] and their thread counts. */
    fun fromWorkspaceSnapshot(snapshot: WorkspaceSnapshot): List<FleetMachineSummary> {
        val threadsByEnv = snapshot.threads.groupBy { it.environmentId }
        val inboxWaitingByEnv = snapshot.inboxItems
            .filter { it.bucket == InboxBucket.NEEDS_YOU }
            .groupingBy { item ->
                snapshot.threads.firstOrNull { it.id == item.threadId }?.environmentId
                    ?.takeIf { it.isNotBlank() }
                    ?: HostScopedThreadId.parse(item.threadId).environmentId.takeIf { it.isNotBlank() }
            }
            .eachCount()
        return snapshot.hosts.map { host: HostConnectionSummary ->
            val hostThreads = threadsByEnv[host.id].orEmpty()
            val waiting = maxOf(
                inboxWaitingByEnv[host.id] ?: 0,
                hostThreads.count { it.needsAttention },
            )
            val running = hostThreads.count { it.isRunning }
            FleetMachineSummary(
                environmentId = host.id,
                label = host.name,
                status = mapHostStatus(host),
                waitingCount = waiting,
                runningCount = running,
                displayUrl = host.endpointSummary.takeIf { it.isNotBlank() },
            )
        }
    }
}
