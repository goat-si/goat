package si.goat.mobile.ui.features.library

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.features.library.memory.LibraryMachineSelection

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LibraryFleetIntegrationTest {
    @Test fun newerSharedChoiceReplacesLocalWithoutLosingLastBrowsable() {
        val store = FleetSelectionStore(InMemoryFleetKeyValueStore())
        store.select("a")
        val selection = LibraryMachineSelection()
        selection.choose("b", store.state.selectionRevision, true)
        store.recordRecent("b")
        assertEquals("b", selection.resolve(store.state.selectedMachineId, store.state.selectionRevision, listOf("a", "b")))
        store.select("a-new")
        assertEquals("a-new", selection.resolve(store.state.selectedMachineId, store.state.selectionRevision, listOf("a", "b", "a-new")))
        selection.choose("remote", store.state.selectionRevision, false)
        assertEquals("b", selection.lastBrowsableId)
        assertEquals("remote", selection.resolve(store.state.selectedMachineId, store.state.selectionRevision, listOf("a", "b", "a-new"), setOf("remote")))
    }
}
