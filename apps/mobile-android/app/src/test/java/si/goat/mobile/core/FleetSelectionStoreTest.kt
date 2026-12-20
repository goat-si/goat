package si.goat.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.transport.FleetSelectionState
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class FleetSelectionStoreTest {
    @Test fun sharedConsumersObserveAndPreserveEachOthersUpdates() {
        val storage = InMemoryFleetKeyValueStore()
        val bots = FleetSelectionStore(storage)
        val library = FleetSelectionStore(storage)
        bots.select("one")
        assertEquals("one", library.stateFlow.value.selectedMachineId)
        library.togglePin("two")
        bots.select("three")
        assertEquals(listOf("two"), bots.stateFlow.value.pinnedIds)
        assertEquals(listOf("three", "one"), library.stateFlow.value.recentIds)
        assertEquals(2L, library.stateFlow.value.selectionRevision)
    }
    @Test fun preferenceWrappersForOneFileShareUpdates() {
        val prefs = org.robolectric.RuntimeEnvironment.getApplication()
            .getSharedPreferences("fleet-shared-test", android.content.Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        val first = FleetSelectionStore(FleetPreferences(prefs))
        val second = FleetSelectionStore(FleetPreferences(prefs))
        first.select("shared")
        second.togglePin("pinned")
        assertEquals("shared", second.stateFlow.value.selectedMachineId)
        assertEquals(listOf("pinned"), first.stateFlow.value.pinnedIds)
    }
    @Test fun flowSurvivesStoreAndStorageCollection() {
        val values = mutableMapOf<String, String>()
        class NamedStorage(private val name: String) : FleetKeyValueStore {
            override fun get(key: String): String? = values[key]
            override fun put(key: String, value: String) { values[key] = value }
            override fun equals(other: Any?) = other is NamedStorage && name == other.name
            override fun hashCode() = name.hashCode()
        }
        fun oldFlow() = FleetSelectionStore(NamedStorage("gc-test")).stateFlow
        val old = oldFlow()
        repeat(5) { System.gc(); ByteArray(1024 * 1024) }
        FleetSelectionStore(NamedStorage("gc-test")).select("new-machine")
        assertEquals("new-machine", old.value.selectedMachineId)
    }
    @Test fun concurrentWritesPreserveSelectionAndPins() {
        val storage = InMemoryFleetKeyValueStore()
        val first = FleetSelectionStore(storage)
        val second = FleetSelectionStore(storage)
        val start = java.util.concurrent.CountDownLatch(1)
        val selector = Thread { start.await(); repeat(100) { first.select("machine:$it") } }
        val pinner = Thread { start.await(); repeat(100) { second.togglePin("pin:$it") } }
        selector.start(); pinner.start(); start.countDown(); selector.join(); pinner.join()
        assertEquals("machine:99", second.stateFlow.value.selectedMachineId)
        assertEquals(100L, first.state.selectionRevision)
        assertEquals((99 downTo 95).map { "pin:$it" }, first.state.pinnedIds)
    }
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
