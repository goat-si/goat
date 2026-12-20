package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxRequestRef

class PreviewInboxActionsTest {
    private fun ref(item: String, request: String = item) =
        InboxRequestRef(item, "host-mac-lan", "host-mac-lan", "thread-m3b", request)

    @Test fun approvalRejectsStaleAndUnofferedDecisions() = runTest {
        val client = PreviewGoatCoreClient()
        assertTrue(client.respondInboxApproval(ref("approval", "stale"), "accept") is CoreActionResult.Rejected)
        assertTrue(client.respondInboxApproval(ref("approval").copy(environmentId = "other"), "accept") is CoreActionResult.Rejected)
        assertTrue(client.respondInboxApproval(ref("approval"), "not-offered") is CoreActionResult.Rejected)
        assertTrue(client.inboxQueue.value.items.any { it.id == "approval" })
        assertEquals(CoreActionResult.Accepted, client.respondInboxApproval(ref("approval"), "acceptForSession"))
        assertTrue(client.inboxQueue.value.items.none { it.id == "approval" })
    }

    @Test fun pausedApprovalAndIncompleteQuestionCannotBeSubmitted() = runTest {
        val client = PreviewGoatCoreClient()
        val snapshot = client.inboxQueue.value
        client.setPreviewInboxQueue(snapshot.copy(items = snapshot.items.map {
            if (it.id == "approval") it.copy(paused = true) else it
        }))
        assertTrue(client.respondInboxApproval(ref("approval"), "accept") is CoreActionResult.Rejected)
        assertTrue(client.answerInboxQuestions(ref("question"), mapOf("channel" to InboxQuestionAnswer.Single("Preview"))) is CoreActionResult.Rejected)
        assertTrue(client.answerInboxQuestions(ref("question"), mapOf(
            "channel" to InboxQuestionAnswer.Single(" "), "notes" to InboxQuestionAnswer.Single("Yes")
        )) is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, client.answerInboxQuestions(ref("question"),
            mapOf("channel" to InboxQuestionAnswer.Single("Preview"), "notes" to InboxQuestionAnswer.Single("Yes"))))
    }
}
