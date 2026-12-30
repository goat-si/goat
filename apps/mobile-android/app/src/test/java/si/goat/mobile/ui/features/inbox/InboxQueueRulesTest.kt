package si.goat.mobile.ui.features.inbox

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind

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
}
