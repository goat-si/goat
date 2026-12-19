package si.goat.mobile.ui.features.inbox

import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.InMemoryFleetKeyValueStore
import si.goat.mobile.core.InboxQueueItem
import si.goat.mobile.core.InboxQueueKind

@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [35])
class InboxFleetSelectionTest {
    @Test fun anotherFleetConsumerChangesTheInboxFilter() {
        val storage = InMemoryFleetKeyValueStore()
        val bots = FleetSelectionStore(storage)
        val inbox = FleetSelectionStore(storage)
        val items = listOf(
            InboxQueueItem("one", InboxQueueKind.APPROVAL, "a", "A", "Thread", "First"),
            InboxQueueItem("two", InboxQueueKind.QUESTION, "b", "B", "Thread", "Second"),
        )
        bots.select("b")
        val selected = inbox.stateFlow.value.selectedMachineId
        assertEquals(listOf("two"), InboxQueueState(items = items, selectedMachineId = selected).filteredItems.map { it.id })
        bots.select(null)
        assertEquals(2, InboxQueueState(items = items, selectedMachineId = inbox.stateFlow.value.selectedMachineId).filteredItems.size)
    }
}
