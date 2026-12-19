package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test

class FleetListModelTest {
    private val machines = listOf(
        FleetMachine("off", "Zulu", FleetStatus.OFFLINE),
        FleetMachine("conn", "Beta", FleetStatus.CONNECTING),
        FleetMachine("on", "Alpha", FleetStatus.ONLINE),
        FleetMachine("ask", "Ask", FleetStatus.ERROR, waitingCount = 2),
    )

    @Test fun countsAndFiltersFollowRnConnectionSemantics() {
        assertEquals(FleetCounts(4, 1, 1, 2), computeFleetCounts(machines))
        assertEquals(listOf("on", "conn"), filterAndSortFleetMachines(machines, filter = FleetFilter.ONLINE).map { it.id })
        assertEquals(listOf("ask"), filterAndSortFleetMachines(machines, query = "ASK").map { it.id })
    }

    @Test fun sectionsRepeatMachinesAndPreserveCallerOrderWhenRequested() {
        val items = buildFleetSwitcherListItems(machines, pinnedIds = listOf("off"), recentIds = listOf("on", "off"), includeAllOption = true, preserveOrder = true)
        assertEquals(listOf("all_machines", "section:pinned", "pinned:off", "section:recent", "recent:on", "section:all", "all:off", "all:conn", "all:on", "all:ask"), items.map { it.key })
        assertEquals(listOf("search:ask"), buildFleetSwitcherListItems(machines, query = "ask", includeAllOption = true).map { it.key })
    }
}
