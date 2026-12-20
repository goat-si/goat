package si.goat.mobile.ui.features.inbox

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxCountKind
import si.goat.mobile.features.inbox.InboxDisplayMode
import si.goat.mobile.features.inbox.InboxQueueState
import si.goat.mobile.features.inbox.inboxVisibleKinds

class InboxQueueRulesTest {
    private val approval = InboxQueueItem("a", InboxQueueKind.APPROVAL, "one", "One", "Thread", "Approve")
    private val question = InboxQueueItem("q", InboxQueueKind.QUESTION, "two", "Two", "Thread", "Question")

    @Test fun approvalDefaultsMatchProviderDecisions() {
        assertEquals(listOf("accept", "acceptForSession", "decline"), approval.groupedApprovalOptions.map { it.decision })
        assertEquals(listOf("Allow once", "Allow session", "Decline"), approval.groupedApprovalOptions.map { it.label })
        assertTrue(question.groupedApprovalOptions.isEmpty())
        for (kind in listOf(InboxQueueKind.DECISION, InboxQueueKind.HANDOFF, InboxQueueKind.SECRET)) {
            assertTrue(approval.copy(kind = kind).groupedApprovalOptions.isEmpty())
        }
        assertTrue(approval.copy(approvalOptions = emptyList()).groupedApprovalOptions.isEmpty())
    }

    @Test fun chipsHideEmptyKindsButKeepAll() {
        assertEquals(listOf(null, InboxQueueKind.APPROVAL, InboxQueueKind.QUESTION), inboxVisibleKinds(listOf(approval, question)))
        assertEquals(listOf(null), inboxVisibleKinds(emptyList()))
    }

    @Test fun groupedIsDefaultAndSwitchNeedsItems() {
        val state = InboxQueueState()
        assertEquals(InboxDisplayMode.GROUPED, state.mode)
        assertFalse(state.showModeSwitch)
        assertTrue(state.copy(items = listOf(approval)).showModeSwitch)
    }

    @Test fun expandingAnotherRowClosesTheFirst() {
        val state = InboxQueueState(items = listOf(approval, question))
        assertEquals("q", state.toggleRow("a").toggleRow("q").expandedId)
        assertEquals(null, state.toggleRow("a").toggleRow("a").expandedId)
    }

    @Test fun fleetSelectionFiltersItems() {
        val state = InboxQueueState(items = listOf(approval, question), selectedMachineId = "two")
        assertEquals(listOf(question), state.filteredItems)
    }

    @Test fun countLineTracksLoadingAndAgentState() {
        assertEquals(null, InboxQueueState().count)
        assertEquals(InboxCountKind.NEED_YOU to 2, InboxQueueState().copy(items = listOf(approval, question)).count)
        assertEquals(InboxCountKind.NEED_YOU to 2, InboxQueueState(items = listOf(approval, question)).count)
        assertEquals(InboxCountKind.LOADED to 2, InboxQueueState(items = listOf(approval, question), isLoading = true).count)
        assertEquals(InboxCountKind.WITH_AGENTS to 2, InboxQueueState(items = listOf(approval, question), waitingCount = 0).count)
    }
}
