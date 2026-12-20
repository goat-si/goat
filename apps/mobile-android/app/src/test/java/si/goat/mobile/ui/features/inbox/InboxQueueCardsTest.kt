package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.Assert.*
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.inboxSecretValid
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.inboxShowsFilters

class InboxQueueCardsTest {
    @Test fun aHandoffCannotOpenAgainOnceReviewed() = runTest {
        val client = PreviewGoatCoreClient()
        val request = client.inboxQueue.value.items.single { it.kind == InboxQueueKind.HANDOFF }.requestRef()!!
        assertEquals(CoreActionResult.Accepted, client.respondInboxHandoff(request, InboxHandoffAction.OPENED))
        assertTrue(client.respondInboxHandoff(request, InboxHandoffAction.OPENED) is CoreActionResult.Rejected)
    }

    @Test fun validationNormalizesRepliesWithoutChangingPasswordContents() {
        assertEquals("example", InboxSecretReply.Save("  example  ").fields["secret"])
        val login = InboxSecretReply.Login("  example  ", "  sample  ", "")
        assertEquals("example", login.fields["username"])
        assertEquals("  sample  ", login.fields["password"])
        assertFalse("authenticatorSetupKey" in login.fields)
        val reply = InboxSecretReply.Card(mapOf("expiryYear" to "31", "number" to "1234-5678 9012"))
        assertEquals("2031", reply.fields["expiryYear"])
        assertEquals("123456789012", reply.fields["number"])
    }

    @Test fun filtersAppearOnlyForMultipleRequestsOrMachines() {
        assertFalse(inboxShowsFilters(0, 0))
        assertFalse(inboxShowsFilters(1, 1))
        assertTrue(inboxShowsFilters(2, 1))
        assertTrue(inboxShowsFilters(0, 2))
    }
    @Test fun previewCardsValidateAndResolve() = runTest {
        val client = PreviewGoatCoreClient()
        fun ref(id: String) = client.inboxQueue.value.items.first { it.id == id }.requestRef()!!
        val decision = ref("decision")
        assertTrue(client.answerInboxDecision(decision, "missing") is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, client.answerInboxDecision(decision, "android"))
        val handoff = ref("handoff")
        assertTrue(client.respondInboxHandoff(handoff, InboxHandoffAction.COMPLETED) is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, client.respondInboxHandoff(handoff, InboxHandoffAction.OPENED))
        assertEquals(CoreActionResult.Accepted, client.respondInboxHandoff(handoff, InboxHandoffAction.COMPLETED))
        val secret = ref("secret")
        assertTrue(client.answerInboxSecret(secret, InboxSecretReply.Save("")) is CoreActionResult.Rejected)
        assertEquals(CoreActionResult.Accepted, client.answerInboxSecret(secret, InboxSecretReply.Save("private")))
        assertFalse(client.inboxQueue.value.items.any { it.id in setOf("decision", "handoff", "secret") })
    }

    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    @Test fun secretFailureNeverDisplaysExceptionOrReplyContents() = runTest {
        val item = InboxQueueItem("s", InboxQueueKind.SECRET, "m", "Machine", "Thread", "Secret",
            environmentId = "e", threadId = "t", requestId = "r", canOperate = true, secretCanAnswer = true)
        val client = object : InboxQueueClient {
            override val inboxQueue = MutableStateFlow(InboxQueueSnapshot(listOf(item)))
            override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = CoreActionResult.Accepted
            override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = CoreActionResult.Accepted
            override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult {
                throw IllegalStateException(answer.fields["secret"])
            }
        }
        val actions = InboxQueueViewModel(client, backgroundScope)
        actions.secret(item, InboxSecretReply.Save("private"))
        runCurrent()
        assertEquals("Could not answer the request. Try again.", actions.actions.value.errors["s"])
        assertFalse(actions.actions.value.toString().contains("private"))
        assertFalse(InboxSecretReply.Save("private").toString().contains("private"))
    }

    @Test fun cardValidationMatchesRequestedShape() {
        val invalid = InboxSecretReply.Card(mapOf("number" to "123", "expiryMonth" to "13", "expiryYear" to "26", "cvc" to "12", "name" to "A"))
        assertFalse(inboxSecretValid(InboxSecretKind.CARD, invalid))
        val valid = InboxSecretReply.Card(mapOf("number" to "1234 5678 9012", "expiryMonth" to "1", "expiryYear" to "26", "cvc" to "123", "name" to "A"))
        assertTrue(inboxSecretValid(InboxSecretKind.CARD, valid))
    }
}
