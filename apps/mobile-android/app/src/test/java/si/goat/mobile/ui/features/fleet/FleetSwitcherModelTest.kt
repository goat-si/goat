package si.goat.mobile.ui.features.fleet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.pairing.fleet.FleetCounts
import si.goat.mobile.features.pairing.fleet.FleetHealthFilter
import si.goat.mobile.features.pairing.fleet.FleetMachineStatus
import si.goat.mobile.features.pairing.fleet.FleetMachineSummary
import si.goat.mobile.features.pairing.fleet.FleetSwitcherListItem
import si.goat.mobile.features.pairing.fleet.FleetSwitcherModel
import si.goat.mobile.features.pairing.fleet.FleetSwitcherSectionKind
import si.goat.mobile.features.pairing.fleet.MAX_PINNED_MACHINES

class FleetSwitcherModelTest {
    private val demoMac = FleetMachineSummary(
        environmentId = "env-demo",
        label = "Demo Mac",
        status = FleetMachineStatus.ONLINE,
        waitingCount = 2,
        runningCount = 1,
        displayUrl = "https://demo.tailnet.ts.net",
    )
    private val macStudio = FleetMachineSummary(
        environmentId = "env-studio",
        label = "Mac Studio",
        status = FleetMachineStatus.ONLINE,
        waitingCount = 0,
        runningCount = 3,
    )
    private val offlineMini = FleetMachineSummary(
        environmentId = "env-mini",
        label = "Mac mini",
        status = FleetMachineStatus.OFFLINE,
    )
    private val errorBox = FleetMachineSummary(
        environmentId = "env-err",
        label = "Linux Box",
        status = FleetMachineStatus.ERROR,
    )

    @Test
    fun countsAndSortOrderMatchRnFleetModel() {
        val machines = listOf(errorBox, offlineMini, macStudio, demoMac)
        val counts = FleetSwitcherModel.computeCounts(machines)
        assertEquals(FleetCounts(total = 4, online = 2, needsYou = 1, offline = 2), counts)

        val sorted = FleetSwitcherModel.filterAndSort(machines, query = "", filter = FleetHealthFilter.ALL)
        assertEquals(
            listOf("env-demo", "env-studio", "env-mini", "env-err"),
            sorted.map { it.environmentId },
        )
    }

    @Test
    fun unfilteredListShowsAllMachinesSummaryAndSectionsLikeScreenshotAll() {
        val items = FleetSwitcherModel.buildListItems(
            machines = listOf(demoMac),
            query = "",
            filter = FleetHealthFilter.ALL,
            pinnedIds = emptyList(),
            recentIds = listOf("env-demo"),
            includeAllOption = true,
        )

        assertTrue(items[0] is FleetSwitcherListItem.AllMachines)
        val allSummary = items[0] as FleetSwitcherListItem.AllMachines
        assertEquals(1, allSummary.online)
        assertEquals(1, allSummary.total)

        val sectionKinds = items.filterIsInstance<FleetSwitcherListItem.Section>().map { it.section }
        assertEquals(listOf(FleetSwitcherSectionKind.RECENT, FleetSwitcherSectionKind.ALL), sectionKinds)
    }

    @Test
    fun filteredNeedsYouListOmitsAllMachinesAndSectionsLikeScreenshotNeedsYou() {
        val items = FleetSwitcherModel.buildListItems(
            machines = listOf(demoMac, macStudio, offlineMini),
            query = "",
            filter = FleetHealthFilter.NEEDS_YOU,
            pinnedIds = listOf("env-demo"),
            recentIds = listOf("env-studio"),
            includeAllOption = true,
        )

        assertFalse(items.any { it is FleetSwitcherListItem.AllMachines })
        assertFalse(items.any { it is FleetSwitcherListItem.Section })
        assertEquals(1, items.size)
        val row = items.single() as FleetSwitcherListItem.Machine
        assertEquals("env-demo", row.machine.environmentId)
        assertEquals("Needs you \u00b7 2", FleetSwitcherModel.formatMetaLabel(row.machine))
    }

    @Test
    fun pinnedCapAndRecentDeduplicationRespectMaxFive() {
        val many = (1..8).map { i ->
            FleetMachineSummary(
                environmentId = "env-$i",
                label = "Host $i",
                status = FleetMachineStatus.ONLINE,
            )
        }
        val items = FleetSwitcherModel.buildListItems(
            machines = many,
            pinnedIds = (1..7).map { "env-$it" },
            recentIds = listOf("env-1", "env-2", "env-6", "env-7", "env-8"),
            includeAllOption = false,
        )
        val pinnedRows = items.filterIsInstance<FleetSwitcherListItem.Machine>()
            .filter { it.section == FleetSwitcherSectionKind.PINNED }
        val recentRows = items.filterIsInstance<FleetSwitcherListItem.Machine>()
            .filter { it.section == FleetSwitcherSectionKind.RECENT }

        assertEquals(MAX_PINNED_MACHINES, pinnedRows.size)
        // env-1 & env-2 are pinned so excluded from Recent; env-6, env-7, env-8 remain.
        assertEquals(listOf("env-6", "env-7", "env-8"), recentRows.map { it.machine.environmentId })
    }

    @Test
    fun searchFiltersByLabelIdAndUrl() {
        val machines = listOf(demoMac, macStudio, offlineMini)
        assertEquals(
            listOf("env-demo"),
            FleetSwitcherModel.filterAndSort(machines, query = "tailnet", filter = FleetHealthFilter.ALL)
                .map { it.environmentId },
        )
        assertEquals(
            listOf("env-studio"),
            FleetSwitcherModel.filterAndSort(machines, query = "studio", filter = FleetHealthFilter.ALL)
                .map { it.environmentId },
        )
    }

    @Test
    fun offlineHubStandbyPrefersAlwaysOnDesktopOverLaptop() {
        val laptop = FleetMachineSummary("env-mbp", "MacBook Pro", FleetMachineStatus.ONLINE)
        val desktop = FleetMachineSummary("env-studio", "Mac Studio", FleetMachineStatus.ONLINE)
        val hub = FleetMachineSummary("env-hub", "Old Hub", FleetMachineStatus.OFFLINE)

        val pair = FleetSwitcherModel.resolveOfflineHubStandby(listOf(hub, laptop, desktop), "env-hub")
        assertNotNull(pair)
        assertEquals("env-hub", pair!!.first.environmentId)
        assertEquals("env-studio", pair.second.environmentId)

        // When hub is online, no standby banner is needed.
        assertNull(FleetSwitcherModel.resolveOfflineHubStandby(listOf(desktop, laptop), "env-studio"))
    }
}
