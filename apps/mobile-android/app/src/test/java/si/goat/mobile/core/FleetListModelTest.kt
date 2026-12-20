package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetCounts
import si.goat.mobile.core.transport.FleetFilter
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.buildFleetSwitcherListItems
import si.goat.mobile.core.transport.computeFleetCounts
import si.goat.mobile.core.transport.filterAndSortFleetMachines
import si.goat.mobile.core.transport.fleetMachines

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
    @Test fun hostFleetStatusPreservesAllSixStatesAndDefaultsToPresence() {
        val host = HostConnectionSummary("id", "Mac", ConnectionRouteKind.DIRECT_LAN, "", false, true)
        fun snapshot(host: HostConnectionSummary) = WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "G", 0, emptyList(), emptyList(), emptyList(), emptyList(), hosts = listOf(host))
        FleetStatus.entries.forEach { status ->
            val snapshot = snapshot(host.copy(fleetStatus = status))
            assertEquals(status, snapshot.fleetMachines().single().status)
        }
        assertEquals(FleetStatus.ONLINE, snapshot(host).fleetMachines().single().status)
        assertEquals(FleetStatus.OFFLINE, snapshot(host.copy(isOnline = false)).fleetMachines().single().status)
    }
}
