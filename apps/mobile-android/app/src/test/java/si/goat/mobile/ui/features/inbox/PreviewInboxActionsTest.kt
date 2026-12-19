package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.InboxQuestionAnswer

class PreviewInboxActionsTest {
    @Test fun approvalRejectsStaleAndUnofferedDecisions() = runTest {
        val client = PreviewGoatCoreClient()
        assertTrue(client.respondInboxApproval("approval", "stale", "accept") is CoreActionResult.Rejected)
        assertTrue(client.respondInboxApproval("approval", "approval", "not-offered") is CoreActionResult.Rejected)
        assertTrue(client.inboxQueue.value.items.any { it.id == "approval" })
        assertEquals(CoreActionResult.Accepted, client.respondInboxApproval("approval", "approval", "acceptForSession"))
        assertTrue(client.inboxQueue.value.items.none { it.id == "approval" })
    }

    @Test fun pausedApprovalAndIncompleteQuestionCannotBeSubmitted() = runTest {
        val client = PreviewGoatCoreClient()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(paused = true) else it
        }))
        assertTrue(client.respondInboxApproval("approval", "approval", "accept") is CoreActionResult.Rejected)
        assertTrue(client.answerInboxQuestions("question", "question", mapOf("channel" to InboxQuestionAnswer.Single("Preview"))) is CoreActionResult.Rejected)
        assertTrue(client.answerInboxQuestions("question", "question", mapOf(
            "channel" to InboxQuestionAnswer.Single(" "), "notes" to InboxQuestionAnswer.Single("Yes")
        )) is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, client.answerInboxQuestions("question", "question",
            mapOf("channel" to InboxQuestionAnswer.Single("Preview"), "notes" to InboxQuestionAnswer.Single("Yes"))))
    }
}
