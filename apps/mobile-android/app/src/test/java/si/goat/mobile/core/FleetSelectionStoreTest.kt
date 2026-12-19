package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner

@RunWith(RobolectricTestRunner::class)
class FleetSelectionStoreTest {
    @Test fun libraryRecentDoesNotChangeSharedSelectionOrRevision() {
        val store = FleetSelectionStore(InMemoryFleetKeyValueStore())
        store.select("shared")
        store.recordRecent("library")
        assertEquals("shared", store.state.selectedMachineId)
        assertEquals(1L, store.state.selectionRevision)
        assertEquals(listOf("library", "shared"), store.state.recentIds)
    }
    @Test fun malformedAndDuplicateStoredValuesAreSanitized() {
        val storage = InMemoryFleetKeyValueStore()
        storage.put(FleetSelectionStore.KEY, """{"selectedEnvironmentId":"","pinnedIds":["a","a","",42,"b"],"recentIds":["b","b","a"]}""")
        val state = FleetSelectionStore(storage).state
        assertEquals(null, state.selectedMachineId)
        assertEquals(listOf("a", "b"), state.pinnedIds)
        assertEquals(listOf("b", "a"), state.recentIds)
        storage.put(FleetSelectionStore.KEY, "invalid json")
        assertEquals(FleetSelectionState(), FleetSelectionStore(storage).state)
    }
    @Test
    fun capsPinsAndRecentAndKeepsNewestFirst() {
        val storage = InMemoryFleetKeyValueStore()
        val store = FleetSelectionStore(storage)
        repeat(7) { store.select("id:$it"); store.togglePin("id:$it") }
        assertEquals(listOf("id:6", "id:5", "id:4", "id:3", "id:2"), FleetSelectionStore(storage).state.pinnedIds)
        assertEquals(listOf("id:6", "id:5", "id:4", "id:3", "id:2"), FleetSelectionStore(storage).state.recentIds)
        assertEquals(7L, store.state.selectionRevision)
        store.select("id:6")
        assertEquals(7L, store.state.selectionRevision)
        store.select(null)
        assertEquals(8L, store.state.selectionRevision)
    }

    @Test
    fun selectionPinsAndRecentSurviveReloadAndSelectionChangesAdvanceRevision() {
        val values = mutableMapOf<String, String>()
        val storage = object : FleetKeyValueStore {
            override fun get(key: String): String? = values[key]
            override fun put(key: String, value: String) { values[key] = value }
        }
        val store = FleetSelectionStore(storage)
        store.select("machine:a")
        store.togglePin("machine:a")
        store.select("machine:b")
        assertEquals(2L, store.state.selectionRevision)
        val restored = FleetSelectionStore(storage).state
        assertEquals("machine:b", restored.selectedMachineId)
        assertEquals(listOf("machine:a"), restored.pinnedIds)
        assertEquals(listOf("machine:b", "machine:a"), restored.recentIds)
        assertEquals(2L, restored.selectionRevision)
    }
}
