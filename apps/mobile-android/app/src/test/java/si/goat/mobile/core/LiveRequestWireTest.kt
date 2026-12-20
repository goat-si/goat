package si.goat.mobile.core

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.rpc.LiveRequestWire
import si.goat.mobile.features.threads.ProviderApprovalDecision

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

    @Test fun answersKeepQuestionIdsAndMultipleValues() {
        val params = LiveRequestWire.answers("t", "r", mapOf("q1" to listOf("a", "b"), "q2" to listOf("c")))
        assertEquals("answered", params.getString("outcome"))
        val answers = params.getJSONObject("answers")
        assertEquals("a", answers.getJSONArray("q1").getString(0))
        assertEquals("b", answers.getJSONArray("q1").getString(1))
        assertEquals("c", answers.getJSONArray("q2").getString(0))
    }

    @Test fun dismissUsesCancelAndFilesAreRejected() {
        assertEquals("cancel", LiveRequestWire.dismiss("t", "r").getString("outcome"))
        val file = ComposerAttachment("local", "note.txt", AttachmentKind.FILE, "1 B", "content://test", "text/plain", 1)
        assertTrue(LiveRequestWire.hasAttachments(mapOf("q" to listOf(file))))
        assertFalse(LiveRequestWire.hasAttachments(mapOf("q" to emptyList())))
    }
}
