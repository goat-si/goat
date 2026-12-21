package si.goat.mobile.core.transport

import java.text.Collator
import si.goat.mobile.core.models.WorkspaceSnapshot

/** RN features/fleet/fleetModel.ts:24-50. */
enum class FleetStatus { ONLINE, CONNECTING, SLEEPING, OFFLINE, SWITCHED_OFF, ERROR }
enum class FleetFilter { ALL, NEEDS_YOU, ONLINE, OFFLINE }

data class FleetMachine(
    val id: String,
    val label: String,
    val status: FleetStatus,
    val waitingCount: Int = 0,
    val runningCount: Int = 0,
    val displayUrl: String? = null,
)
data class FleetCounts(val total: Int, val online: Int, val needsYou: Int, val offline: Int)

/** RN features/fleet/fleetModel.ts:145-160. */
fun computeFleetCounts(machines: List<FleetMachine>) = FleetCounts(
    machines.size, machines.count { it.status == FleetStatus.ONLINE },
    machines.count { it.waitingCount > 0 }, machines.count { it.isOffline() },
)

private fun FleetMachine.isOffline() = status in setOf(FleetStatus.OFFLINE, FleetStatus.SLEEPING, FleetStatus.SWITCHED_OFF, FleetStatus.ERROR)
internal fun FleetMachine.rank() = when {
    waitingCount > 0 -> 0
    status == FleetStatus.ONLINE -> 1
    status == FleetStatus.ERROR -> 3
    else -> 2
}

/** RN features/fleet/fleetModel.ts:118-190. */
fun filterAndSortFleetMachines(
    machines: List<FleetMachine>, query: String = "", filter: FleetFilter = FleetFilter.ALL,
    preserveOrder: Boolean = false,
): List<FleetMachine> {
    val needle = query.trim().lowercase()
    val matches = machines.filter { machine ->
        val healthy = when (filter) {
            FleetFilter.ALL -> true
            FleetFilter.NEEDS_YOU -> machine.waitingCount > 0
            FleetFilter.ONLINE -> machine.status == FleetStatus.ONLINE || machine.status == FleetStatus.CONNECTING
            FleetFilter.OFFLINE -> machine.isOffline()
        }
        healthy && (needle.isEmpty() || machine.label.lowercase().contains(needle) ||
            machine.id.lowercase().contains(needle) || machine.displayUrl?.lowercase()?.contains(needle) == true)
    }
    val collator = Collator.getInstance()
    return if (preserveOrder) matches else matches.sortedWith { a, b ->
        compareValues(a.rank(), b.rank()).takeIf { it != 0 }
            ?: compareValues(b.waitingCount, a.waitingCount).takeIf { it != 0 }
            ?: compareValues(b.runningCount, a.runningCount).takeIf { it != 0 }
            ?: collator.compare(a.label, b.label)
    }
}

sealed interface FleetListItem {
    val key: String
    data class AllMachines(val counts: FleetCounts, override val key: String = "all_machines") : FleetListItem
    data class Section(val name: String, val count: Int, override val key: String = "section:$name") : FleetListItem
    data class Machine(val machine: FleetMachine, val pinned: Boolean, val section: String, override val key: String = "$section:${machine.id}") : FleetListItem
}

/** RN features/fleet/fleetModel.ts:191-310. */
fun buildFleetSwitcherListItems(
    machines: List<FleetMachine>, query: String = "", filter: FleetFilter = FleetFilter.ALL,
    pinnedIds: List<String> = emptyList(), recentIds: List<String> = emptyList(),
    includeAllOption: Boolean = false, preserveOrder: Boolean = false,
): List<FleetListItem> {
    val filtered = filterAndSortFleetMachines(machines, query, filter, preserveOrder)
    val pins = pinnedIds.take(5).toSet()
    val plain = query.trim().isEmpty() && filter == FleetFilter.ALL
    return buildList {
        if (plain && includeAllOption && machines.isNotEmpty()) add(FleetListItem.AllMachines(computeFleetCounts(machines)))
        if (!plain) {
            filtered.forEach { add(FleetListItem.Machine(it, it.id in pins, "all", "search:${it.id}")) }
        } else {
            val byId = filtered.associateBy { it.id }
            val pinned = pinnedIds.mapNotNull(byId::get).take(5)
            val recent = recentIds.filterNot { it in pins }.mapNotNull(byId::get).take(5)
            fun section(name: String, entries: List<FleetMachine>) {
                if (entries.isNotEmpty()) {
                    add(FleetListItem.Section(name, entries.size))
                    entries.forEach { add(FleetListItem.Machine(it, it.id in pins, name)) }
                }
            }
            section("pinned", pinned)
            section("recent", recent)
            section("all", filtered)
        }
    }
}

/** RN features/fleet/fleetModel.ts:75-97. A missing status derives from host presence. */
fun WorkspaceSnapshot.fleetMachines(): List<FleetMachine> = hosts.map {
    FleetMachine(it.id, it.name, it.fleetStatus ?: if (it.isOnline) FleetStatus.ONLINE else FleetStatus.OFFLINE,
        waitingCount = it.waitingCount, runningCount = it.runningCount, displayUrl = it.endpointSummary)
}
