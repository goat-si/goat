package si.goat.mobile.ui.features.library

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.transport.FleetMachine
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.features.library.memory.LibraryMachineSelection
import si.goat.mobile.features.library.memory.orderedLibraryMachines

class LibrarySelectionRulesTest {
    @Test fun allMachinesUsesSavedChoiceThenConnectionRankAndLatestActivity() {
        val machines = listOf(
            FleetMachine("office", "Office", FleetStatus.OFFLINE, waitingCount = 1),
            FleetMachine("home", "Home", FleetStatus.CONNECTING),
            FleetMachine("failed", "Failed", FleetStatus.ERROR),
            FleetMachine("sleeping", "Sleeping", FleetStatus.SLEEPING),
            FleetMachine("studio", "Studio", FleetStatus.CONNECTING),
        )
        val sorted = orderedLibraryMachines(machines, mapOf("studio" to 80L, "home" to 10L, "failed" to 100L))
            .map { it.id }
        assertEquals("sleeping", LibraryMachineSelection("sleeping").resolve(null, 1, sorted))
        assertEquals("studio", LibraryMachineSelection("gone").resolve(null, 1, sorted))
        assertEquals(listOf("studio", "home", "office", "sleeping", "failed"), sorted)
    }

    @Test
    fun localChoiceYieldsToNewerSharedSelection() {
        val selection = LibraryMachineSelection(lastBrowsableId = "a")
        selection.choose("b", sharedRevision = 1, browsable = true)
        assertEquals("b", selection.resolve("a", 1, listOf("a", "b")))
        assertEquals("a", selection.resolve("a", 2, listOf("a", "b")))
    }

    @Test
    fun remoteChoiceDoesNotOverwriteLastBrowsableMachine() {
        val selection = LibraryMachineSelection(lastBrowsableId = "a")
        selection.choose("remote", sharedRevision = 1, browsable = false)
        assertEquals("remote", selection.resolve(null, 1, listOf("a"), setOf("remote")))
        assertEquals("a", selection.lastBrowsableId)
        assertEquals("a", selection.resolve(null, 2, listOf("a"), setOf("remote")))
    }
}
