package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.rpc.LiveRequestWire
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.answeredWith
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.UserInputOption
import si.goat.mobile.features.threads.PendingUserInput

@RunWith(RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [34])
class LiveRequestWireTest {
    @Test fun approvalOutcomesRemainDistinct() {
        val expected = mapOf(
            ProviderApprovalDecision.ACCEPT to "accept",
            ProviderApprovalDecision.ACCEPT_FOR_SESSION to "acceptForSession",
            ProviderApprovalDecision.DECLINE to "decline",
            ProviderApprovalDecision.CANCEL to "cancel",
        )
        expected.forEach { (decision, outcome) ->
            val params = LiveRequestWire.approval("thread", "request", decision)
            assertEquals("thread", params.getString("threadId"))
            assertEquals("request", params.getString("requestId"))
            assertEquals(outcome, params.getString("outcome"))
        }
    }

    /** An engine reads a text from a single choice, and cancels the question when it gets a list instead. */
    @Test fun onlyAQuestionThatTakesSeveralSendsAList() {
        val many = UserInputQuestion("many", "", "", listOf(UserInputOption("A", "a"), UserInputOption("B", "b")), multiSelect = true)
        val sure = UserInputQuestion("sure", "", "", listOf(UserInputOption("Yes", "true"), UserInputOption("No", "false")))
        val request = PendingUserInput("r", listOf(many, many.copy(id = "one"), many.copy(id = "words"), many.copy(id = "single", multiSelect = false), sure))
        val params = LiveRequestWire.answer("t", "r", request.answeredWith(mapOf(
            "many" to listOf("a", "b"), "one" to listOf("a"), "words" to listOf("c"), "single" to listOf("b"), "sure" to listOf("false"),
        )))
        assertEquals("answered", params.getString("outcome"))
        val answers = params.getJSONObject("answers")
        assertEquals("[\"a\",\"b\"]", answers.getJSONArray("many").toString())
        assertEquals("[\"a\"]", answers.getJSONArray("one").toString())
        assertEquals("c", answers.get("words"))
        assertEquals("b", answers.get("single"))
        assertEquals("false", answers.get("sure"))
        assertFalse(params.has("text"))
    }

    @Test fun dismissUsesCancelAndFilesAreRejected() {
        assertEquals("cancel", LiveRequestWire.dismiss("t", "r").getString("outcome"))
        val file = ComposerAttachment("local", "note.txt", AttachmentKind.FILE, "1 B", "content://test", "text/plain", 1)
        assertTrue(LiveRequestWire.hasAttachments(mapOf("q" to listOf(file))))
        assertFalse(LiveRequestWire.hasAttachments(mapOf("q" to emptyList())))
    }
}
