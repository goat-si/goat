package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.inboxFocusApprovalHeading
import si.goat.mobile.features.inbox.inboxFocusApprovalOptions
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.inbox.InboxDisplayMode
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxUndoClock
import si.goat.mobile.features.inbox.InboxViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class InboxQueueActionsTest {
    private val approval = InboxQueueItem("a", InboxQueueKind.APPROVAL, "m", "Mac", "Thread", "Approval",
        environmentId = "env", requestId = "r", threadId = "thread", canOperate = true, responseCapability = InboxResponseCapability.LIVE)
    private val question = InboxQueueItem("q", InboxQueueKind.QUESTION, "m", "Mac", "Thread", "Question",
        environmentId = "env", requestId = "rq", threadId = "thread", canOperate = true, responseCapability = InboxResponseCapability.LIVE,
        questions = listOf(InboxQuestion("one", "One?", listOf(InboxQuestionOption("A", "value-a"))),
            InboxQuestion("two", "Two?", listOf(InboxQuestionOption("B")))))

    private class Client(items: List<InboxQueueItem>) : InboxQueueClient {
        override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(items))
        val approvals = mutableListOf<Triple<String, String, String>>()
        val answers = mutableListOf<Map<String, InboxQuestionAnswer>>()
        var answerResult: CoreActionResult = CoreActionResult.Accepted
        override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
            approvals += Triple(ref.itemId, ref.requestId, decision); return CoreActionResult.Accepted
        }
        override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>): CoreActionResult {
            this.answers += answers; return answerResult
        }
    }

    @Test fun groupedUndoCancelsAndWindowCommitsAt3500ms() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        assertEquals("accept", actions.actions.value.pending["a"]?.decision)
        runCurrent(); advanceTimeBy(3_499); runCurrent()
        assertTrue(client.approvals.isEmpty())
        assertTrue(actions.undo("a"))
        advanceTimeBy(2); runCurrent()
        assertTrue(client.approvals.isEmpty())
        assertTrue(actions.approve(approval, "acceptForSession", true))
        runCurrent(); advanceTimeBy(3_499); runCurrent()
        assertTrue(client.approvals.isEmpty())
        advanceTimeBy(1); runCurrent()
        assertEquals(listOf(Triple("a", "r", "acceptForSession")), client.approvals)
    }

    @Test fun questionDraftsDoNotSendUntilCompleteSubmission() = runTest {
        val client = Client(listOf(question))
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(question, question.questions[0], "value-a")
        actions.submit(question); runCurrent()
        assertTrue(client.answers.isEmpty())
        actions.custom(question, question.questions[1], "  custom  ")
        assertTrue(client.answers.isEmpty())
        actions.submit(question); runCurrent()
        assertEquals(listOf(mapOf("one" to InboxQuestionAnswer.Single("value-a"),
            "two" to InboxQuestionAnswer.Single("custom"))), client.answers)
        assertTrue(actions.actions.value.drafts.isEmpty())
    }

    @Test fun replacementQuestionDoesNotInheritEarlierDrafts() = runTest {
        val client = Client(listOf(question))
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(question, question.questions[0], "value-a")
        actions.select(question, question.questions[1], "B")
        val replacement = question.copy(requestId = "new-request")
        client.inboxQueue.value = InboxQueueSnapshot(listOf(replacement))
        assertNull(actions.answers(replacement))
        actions.submit(replacement); runCurrent()
        assertTrue(client.answers.isEmpty())
    }

    @Test fun failedQuestionSubmissionRetainsDraftAndShowsError() = runTest {
        val client = Client(listOf(question))
        client.answerResult = CoreActionResult.Rejected("Could not send answer.")
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(question, question.questions[0], "value-a")
        actions.select(question, question.questions[1], "B")
        actions.submit(question); runCurrent()
        assertNotNull(actions.answers(question))
        assertEquals("Could not send answer.", actions.actions.value.errors["q"])
        client.inboxQueue.value = InboxQueueSnapshot()
        runCurrent()
        assertNull(actions.actions.value.errors["q"])
    }

    @Test fun questionCannotMoveMachinesBeforeSubmissionDispatch() = runTest {
        val client = Client(listOf(question))
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(question, question.questions[0], "value-a")
        actions.select(question, question.questions[1], "B")
        actions.submit(question)
        client.inboxQueue.value = InboxQueueSnapshot(listOf(question.copy(machineId = "other")))
        runCurrent()
        assertTrue(client.answers.isEmpty())
    }

    @Test fun questionCannotChangeKindBeforeSubmissionDispatch() = runTest {
        val client = Client(listOf(question))
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(question, question.questions[0], "value-a")
        actions.select(question, question.questions[1], "B")
        actions.submit(question)
        client.inboxQueue.value = InboxQueueSnapshot(listOf(question.copy(kind = InboxQueueKind.APPROVAL)))
        runCurrent()
        assertTrue(client.answers.isEmpty())
        assertTrue(actions.actions.value.drafts.isEmpty())
    }

    @Test fun multiselectAndOptionalAnswersPreserveProviderValues() = runTest {
        val multi = InboxQuestion("multi", "Choose", listOf(InboxQuestionOption("First", "one"),
            InboxQuestionOption("Second", "two")), multiSelect = true, allowCustomAnswer = false)
        val item = question.copy(questions = listOf(multi, InboxQuestion("optional", "Optional", optional = true)))
        val client = Client(listOf(item))
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.select(item, multi, "two")
        actions.select(item, multi, "one")
        assertEquals(mapOf("multi" to InboxQuestionAnswer.Multiple(listOf("two", "one"))), actions.answers(item))
        actions.select(item, multi, "two")
        actions.submit(item); runCurrent()
        assertEquals(listOf(mapOf("multi" to InboxQuestionAnswer.Multiple(listOf("one")))), client.answers)
    }

    @Test fun stalePausedAndNonLiveApprovalsCannotBeSent() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        runCurrent()
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(requestId = "replacement")))
        advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(paused = true)))
        assertFalse(actions.approve(approval, "accept", true))
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(responseCapability = InboxResponseCapability.OTHER)))
        assertFalse(actions.approve(approval, "accept", true))
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(threadId = "")))
        assertFalse(actions.approve(approval.copy(threadId = ""), "accept", true))
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(environmentId = null)))
        assertFalse(actions.approve(approval.copy(environmentId = null), "accept", true))
    }

    @Test fun changedApprovalOptionsCannotBeCommitted() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        runCurrent()
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(
            approvalOptions = listOf(InboxApprovalOption("decline", "Decline")))))
        advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
    }

    @Test fun approvalCannotMoveToAnotherMachineDuringUndoWindow() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        runCurrent()
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(machineId = "other")))
        advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
    }

    @Test fun approvalCannotMoveToAnotherEnvironmentDuringUndoWindow() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        runCurrent()
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval.copy(environmentId = "other-env")))
        advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
    }

    @Test fun approvalCannotChangeKindDuringUndoWindow() = runTest {
        val offered = listOf(InboxApprovalOption("accept", "Allow once"))
        val item = approval.copy(approvalOptions = offered)
        val client = Client(listOf(item))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(item, "accept", true))
        runCurrent()
        client.inboxQueue.value = InboxQueueSnapshot(listOf(item.copy(kind = InboxQueueKind.QUESTION)))
        advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
    }

    @Test fun leavingFlushesPendingApproval() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "decline", true))
        actions.close(); runCurrent()
        assertEquals(listOf(Triple("a", "r", "decline")), client.approvals)
    }

    @Test fun blurFlushesWithoutClosingTheViewModel() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        actions.flush(); runCurrent()
        assertEquals(listOf(Triple("a", "r", "accept")), client.approvals)
        assertTrue(actions.approve(approval, "decline", true))
    }

    @Test fun shellHeldSessionKeepsDraftAndPresentationAcrossTabExit() = runTest {
        val client = PreviewGoatCoreClient()
        val owner = InboxViewModel(client, backgroundScope)
        val actions = requireNotNull(owner.queueViewModelFor(client))
        val item = client.inboxQueue.value.items.first { it.id == "question" }
        actions.select(item, item.questions[0], "Preview")
        actions.select(item, item.questions[1], "Yes")
        actions.updatePresentation { it.copy(mode = InboxDisplayMode.FOCUS, kind = InboxQueueKind.QUESTION, focusedId = item.id) }
        actions.flush(); runCurrent()
        val returned = requireNotNull(owner.queueViewModelFor(client))
        assertSame(actions, returned)
        assertEquals(InboxDisplayMode.FOCUS, returned.presentation.value.mode)
        assertEquals(InboxQueueKind.QUESTION, returned.presentation.value.kind)
        assertEquals(item.id, returned.presentation.value.focusedId)
        assertEquals(mapOf("channel" to InboxQuestionAnswer.Single("Preview"),
            "notes" to InboxQuestionAnswer.Single("Yes")), returned.answers(item))
        actions.close(); runCurrent()
    }

    @Test fun focusFallbacksFollowRequestKind() {
        assertEquals(listOf("Continue", "Cancel"), inboxFocusApprovalOptions(approval.copy(approvalAppName = "Sign in")).map { it.label })
        assertEquals("Sign-in required" to "Sign in", inboxFocusApprovalHeading(approval.copy(approvalAppName = "Sign in")))
        assertEquals(listOf("Resume", "Keep paused"), inboxFocusApprovalOptions(approval.copy(approvalAppName = "Computer use paused")).map { it.label })
        assertEquals(listOf("Check again", "Not now"), inboxFocusApprovalOptions(approval.copy(approvalAppName = "Computer use permission")).map { it.label })
        assertEquals(listOf("Allow once", "Always allow this session", "Decline"),
            inboxFocusApprovalOptions(approval.copy(approvalAppName = "Computer use: Browser")).map { it.label })
        assertEquals(listOf("Allow once", "Decline"),
            inboxFocusApprovalOptions(approval.copy(approvalAppName = "Computer use: Browser", detail = "This exact single call only")).map { it.label })
        assertEquals(listOf("Provider choice"), inboxFocusApprovalOptions(approval.copy(
            approvalOptions = listOf(InboxApprovalOption("accept", "Provider choice")))).map { it.label })
    }

    @Test fun focusApprovalTitleUsesProviderRequestKind() {
        val expected = mapOf(
            InboxApprovalRequestKind.COMMAND to "Run a command",
            InboxApprovalRequestKind.FILE_READ to "Read a file",
            InboxApprovalRequestKind.FILE_CHANGE to "Change files",
            InboxApprovalRequestKind.MCP_ELICITATION to "App access",
            InboxApprovalRequestKind.PERMISSION to "App permission",
        )
        for ((kind, title) in expected) {
            assertEquals(title, inboxFocusApprovalHeading(approval.copy(approvalRequestKind = kind)).second)
        }
    }

    @Test fun focusApprovalSendsImmediatelyOnlyWithLiveCapability() = runTest {
        val client = Client(listOf(approval.copy(responseCapability = null)))
        val actions = InboxQueueViewModel(client, backgroundScope)
        assertFalse(actions.approve(approval, "accept", false))
        client.inboxQueue.value = InboxQueueSnapshot(listOf(approval))
        assertTrue(actions.approve(approval, "accept", false))
        runCurrent()
        assertEquals(listOf(Triple("a", "r", "accept")), client.approvals)
        assertTrue(actions.actions.value.pending.isEmpty())
    }

    @Test fun unspecifiedGroupedCapabilityStagesButDoesNotDispatch() = runTest {
        val item = approval.copy(responseCapability = null)
        val client = Client(listOf(item))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(item, "accept", true))
        runCurrent(); advanceTimeBy(3_500); runCurrent()
        assertTrue(client.approvals.isEmpty())
        assertEquals("This decision is no longer available to answer. Open its thread to continue.",
            actions.actions.value.errors["a"])
    }

    @Test fun focusCanRespondBeforeAStagedGroupedChoiceCommits() = runTest {
        val client = Client(listOf(approval))
        val actions = InboxQueueViewModel(client, backgroundScope, InboxUndoClock { delay(3_500) })
        assertTrue(actions.approve(approval, "accept", true))
        assertTrue(actions.approve(approval, "decline", false))
        runCurrent()
        assertEquals(listOf(Triple("a", "r", "decline")), client.approvals)
    }

    @Test fun focusCannotSendFallbackDecisionTheRequestDoesNotOffer() = runTest {
        val item = approval.copy(approvalAppName = "Sign in")
        val client = Client(listOf(item))
        val actions = InboxQueueViewModel(client, backgroundScope)
        assertFalse(actions.approve(item, "cancel", false))
        runCurrent()
        assertTrue(client.approvals.isEmpty())
        val offered = item.copy(approvalOptions = listOf(InboxApprovalOption("cancel", "Cancel")))
        client.inboxQueue.value = InboxQueueSnapshot(listOf(offered))
        assertTrue(actions.approve(offered, "cancel", false))
        runCurrent()
        assertEquals(listOf(Triple("a", "r", "cancel")), client.approvals)
    }
}
