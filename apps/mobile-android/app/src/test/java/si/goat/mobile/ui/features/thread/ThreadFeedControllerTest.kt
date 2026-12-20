package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.canRespondToApproval

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadFeedControllerTest {
    @Test fun approvalRequiresPendingLiveRequestAndClosesOnNotFound() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshots = MutableStateFlow(base.observeThread("thread-m3b").value)
        val calls = mutableListOf<ProviderApprovalDecision>()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshots
            override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult {
                calls += decision
                return CoreActionResult.Rejected("Already answered", "request_not_found")
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        controller.respondToApproval("other", ProviderApprovalDecision.ACCEPT)
        assertTrue(calls.isEmpty())
        val initial = snapshots.value!!
        snapshots.value = initial.copy(pendingApprovals = initial.pendingApprovals.map { it.copy(responseCapability = RequestResponseCapability.NOT_RESUMABLE) })
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertTrue(calls.isEmpty())
        snapshots.value = initial
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.DECLINE)
        assertEquals(listOf(ProviderApprovalDecision.DECLINE), calls)
        assertTrue(controller.uiState.value.approvalClosed)
        assertNull(controller.uiState.value.errorMessage)
        assertFalse(canRespondToApproval(controller.uiState.value.approval!!, true, false, controller.uiState.value.approvalClosed, setOf("appr-release-1")))
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertEquals(1, calls.size)
        snapshots.value = snapshots.value!!.copy(pendingApprovals = emptyList())
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertEquals(1, calls.size)
    }

    @Test fun anInFlightDecisionBlocksASecondDecision() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val gate = CompletableDeferred<CoreActionResult>()
        val decisions = mutableListOf<ProviderApprovalDecision>()
        val client = object : GoatCoreClient by base {
            override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult {
                decisions += decision
                return gate.await()
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.DECLINE)
        controller.respondToApproval("appr-release-1", ProviderApprovalDecision.ACCEPT)
        assertEquals(listOf(ProviderApprovalDecision.DECLINE), decisions)
        gate.complete(CoreActionResult.Rejected("Try again"))
        assertEquals("Try again", controller.uiState.value.errorMessage)
    }

    @Test fun selectingIsDraftOnlyAndSubmitSendsAllAnswers() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val submitted = mutableListOf<Map<String, List<String>>>()
        val client = object : GoatCoreClient by base {
            override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>): CoreActionResult {
                submitted += answers
                return CoreActionResult.Accepted
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        val request = controller.uiState.value.question!!
        val question = request.questions.single()
        controller.submitUserInput()
        assertTrue(submitted.isEmpty())
        controller.selectUserInputOption(request.requestId, question, "Safe generic (Recommended)")
        assertTrue(submitted.isEmpty())
        assertEquals(mapOf("privacy" to listOf("Safe generic (Recommended)")), controller.uiState.value.questionAnswers)
        controller.submitUserInput()
        assertEquals(listOf(mapOf("privacy" to listOf("Safe generic (Recommended)"))), submitted)
    }

    @Test fun expandingDeferredWorkLoadsOlderHistory() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val activity = ThreadFeedActivity(
            "deferred", 0, null, kind = ThreadFeedItemKind.COMMAND_EXECUTION,
            lifecycle = ThreadFeedLifecycle.COMPLETED, label = "deferred", deferredWork = true,
        )
        val snapshot = base.observeThread("thread-m3b").value!!.copy(
            feed = ThreadFeedSource(listOf(ThreadFeedSourceEntry.Activity(activity))),
        )
        val snapshots = MutableStateFlow<ThreadDetailSnapshot?>(snapshot)
        var loads = 0
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshots
            override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
                loads++
                return CoreActionResult.Accepted
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        val fold = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.RunFold>().single()
        assertEquals("Earlier work", fold.fold.label)
        controller.toggleRunFold(fold.fold.runId)
        assertEquals(1, loads)
    }

    @Test fun offlineOutboxAppearsAsPendingFeedRow() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        client.setOfflineMode(true)
        assertTrue(client.sendMessage("thread-m3b", "Queued message") is CoreActionResult.QueuedOffline)
        val pending = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.PendingMessage>()
        assertEquals("Queued message", pending.single().item.text)
    }

    @Test fun dismissRequiresDismissibleAndOperateScopeButNotResumability() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshots = MutableStateFlow(base.observeThread("thread-m3b").value)
        var calls = 0
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = snapshots
            override suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult {
                calls++
                return CoreActionResult.Accepted
            }
        }
        val initial = snapshots.value!!
        snapshots.value = initial.copy(pendingUserInputs = initial.pendingUserInputs.map { it.copy(dismissible = false) })
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        controller.dismissUserInput()
        assertEquals(0, calls)
        snapshots.value = initial.copy(pendingUserInputs = initial.pendingUserInputs.map { it.copy(responseCapability = RequestResponseCapability.NOT_RESUMABLE) })
        controller.dismissUserInput()
        assertEquals(1, calls)
        snapshots.value = initial.copy(canOperateThread = false)
        controller.dismissUserInput()
        assertEquals(1, calls)
        snapshots.value = initial
        controller.dismissUserInput()
        assertEquals(2, calls)
    }
}
