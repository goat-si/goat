package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

class ThreadRequestClientTest {
    @Test fun unboundClientReportsUnavailableForNewThreadOperations() = runTest {
        val client = UnboundGoatCoreClient()
        assertTrue(client.respondToApproval("t", "r", ProviderApprovalDecision.ACCEPT) is CoreActionResult.Unavailable)
        assertTrue(client.submitUserInput("t", "q", mapOf("x" to listOf("a"))) is CoreActionResult.Unavailable)
        assertTrue(client.dismissUserInput("t", "q") is CoreActionResult.Unavailable)
        assertTrue(client.loadOlderThreadHistory("t") is CoreActionResult.Unavailable)
        val (result, id) = client.forkThreadFromMessage("t", "m")
        assertTrue(result is CoreActionResult.Unavailable)
        assertNull(id)
    }

    @Test fun previewRejectsStaleRequestAndInboxAnswerClearsPendingApproval() = runTest {
        val client = PreviewGoatCoreClient()
        val snapshot = client.observeThread("thread-m3b").value!!
        val request = snapshot.pendingApprovals.single()
        assertTrue(client.respondToApproval(snapshot.threadId, "missing", ProviderApprovalDecision.ACCEPT) is CoreActionResult.Rejected)
        assertTrue(client.respondToApproval(snapshot.threadId, request.requestId, ProviderApprovalDecision.CANCEL) is CoreActionResult.Rejected)
        assertTrue(client.respondToInboxItem(request.requestId, true) is CoreActionResult.Accepted)
        assertTrue(client.observeThread(snapshot.threadId).value!!.pendingApprovals.isEmpty())
    }

    @Test fun previewQuestionRequiresAnswerAndDismissClearsInboxAndThread() = runTest {
        val client = PreviewGoatCoreClient()
        val snapshot = client.observeThread("thread-m3b").value!!
        val request = snapshot.pendingUserInputs.single()
        assertTrue(client.submitUserInput(snapshot.threadId, request.requestId, emptyMap()) is CoreActionResult.Rejected)
        assertTrue(client.dismissUserInput(snapshot.threadId, request.requestId) is CoreActionResult.Accepted)
        assertTrue(client.observeThread(snapshot.threadId).value!!.pendingUserInputs.isEmpty())
        assertFalse(client.workspace.value.inboxItems.single { it.id == request.requestId }.requiresAction)
        assertTrue(client.dismissUserInput(snapshot.threadId, request.requestId) is CoreActionResult.Rejected)
    }

    @Test fun inboxAnswerClearsTheThreadQuestion() = runTest {
        val client = PreviewGoatCoreClient()
        val snapshot = client.observeThread("thread-m3b").value!!
        val request = snapshot.pendingUserInputs.single()
        assertTrue(client.answerInboxQuestion(request.requestId, "Yes") is CoreActionResult.Accepted)
        assertTrue(client.observeThread(snapshot.threadId).value!!.pendingUserInputs.isEmpty())
    }

    @Test fun previewHistoryPagesOnceAndForkCopiesThroughSelectedMessage() = runTest {
        val client = PreviewGoatCoreClient()
        val original = client.observeThread("thread-m3b").value!!
        assertTrue(original.hasMoreHistory)
        assertTrue(client.loadOlderThreadHistory(original.threadId) is CoreActionResult.Accepted)
        val loaded = client.observeThread(original.threadId).value!!
        assertFalse(loaded.hasMoreHistory)
        assertEquals("history-1", loaded.items.last().id)
        val first = loaded.feed!!.entries.first() as ThreadFeedSourceEntry.Message
        assertEquals("history-1", first.message.item.id)
        val (result, id) = client.forkThreadFromMessage(original.threadId, "msg-1")
        assertTrue(result is CoreActionResult.Accepted)
        assertNotNull(id)
        assertEquals(listOf("msg-1", "history-1"), client.observeThread(id!!).value!!.items.map { it.id })
    }

    @Test fun previewSendingAndStoppingUpdateThePresentedFeed() = runTest {
        val client = PreviewGoatCoreClient()
        val id = "thread-m3b"
        assertTrue(client.stopThreadRun(id) is CoreActionResult.Accepted)
        val stopped = client.observeThread(id).value!!.feed!!
        assertEquals(ThreadFeedRunStatus.INTERRUPTED, stopped.latestRun!!.status)
        assertNull(stopped.activeWorkStartedAt)
        assertTrue(client.sendMessage(id, "Follow up") is CoreActionResult.Accepted)
        val sent = client.observeThread(id).value!!.feed!!
        val lastMessages = sent.entries.takeLast(2).map { (it as ThreadFeedSourceEntry.Message).message.item.body }
        assertEquals("Follow up", lastMessages.first())
        assertTrue(lastMessages.last().contains("Follow up"))
        assertEquals(ThreadFeedRunStatus.COMPLETED, sent.latestRun!!.status)
    }
}
