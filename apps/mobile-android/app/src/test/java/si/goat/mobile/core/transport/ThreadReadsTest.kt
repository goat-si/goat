package si.goat.mobile.core.transport

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange

/** Marking threads as read: what is sent, and what the person sees when a computer refuses some of it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadReadsTest {
    private fun unread(id: String, seq: Long?) = JSONObject().put("id", id).put("title", id).put("status", "idle").put("unread", true)
        .put("settledOverride", "active").apply { seq?.let { put("appliedSeq", it) } }

    private fun TestScope.computerWith(vararg cards: JSONObject): Beta26Computer = Beta26Computer.start(this).also { computer ->
        computer.hold("mark_read")
        computer.emit(JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("cards", JSONArray(cards.toList())))
    }

    /** Answers the read of one thread that is waiting. */
    private fun TestScope.answer(computer: Beta26Computer, threadId: String, ok: Boolean) {
        val sent = computer.bridge.sentRpcs.last { it.method == "mark_read" && JSONObject(it.paramsJson).getString("threadId") == threadId }
        computer.bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = ENV, requestId = sent.requestId, method = sent.method,
                ok = ok, resultJson = if (ok) "{}" else "refused by the computer", revision = 5_000L + sent.requestId.hashCode(),
            ),
        )
        runCurrent()
    }

    private fun Beta26Computer.unreadTitles() = client.workspace.value.threads.filter { it.unreadCount > 0 }.map { it.title }.toSet()

    @Test
    fun aThreadThatCouldNotBeReadStaysUnreadAndIsReportedEvenWhenAnotherWorked() = runTest(UnconfinedTestDispatcher()) {
        val computer = computerWith(unread("a", 7), unread("b", 8))
        val result = async { computer.client.markThreadsRead(listOf("$ENV::a", "$ENV::b"), 1L) }
        runCurrent()
        answer(computer, "a", ok = true)
        answer(computer, "b", ok = false)
        assertTrue("${result.await()}", result.await() !is CoreActionResult.Accepted)
        assertEquals(setOf("b"), computer.unreadTitles())
    }

    @Test
    fun newsThatArrivesAfterTheTapStaysUnread() = runTest(UnconfinedTestDispatcher()) {
        val computer = computerWith(unread("a", 7), unread("b", 8))
        val result = async { computer.client.markThreadsRead(listOf("$ENV::a", "$ENV::b"), 1L) }
        runCurrent()
        computer.emit(JSONObject().put("type", "card_changed").put("subId", "sub-cards").put("card", unread("b", 20)))
        answer(computer, "a", ok = true)
        val sentForB = computer.sent("mark_read").last { it.getString("threadId") == "b" }
        assertEquals("the sequence on screen at the tap", 8L, sentForB.getLong("seq"))
        answer(computer, "b", ok = true)
        assertEquals(CoreActionResult.Accepted, result.await())
        assertEquals(setOf("b"), computer.unreadTitles())
    }

    @Test
    fun aThreadWithoutAKnownSequenceIsNotReadWithAGuess() = runTest(UnconfinedTestDispatcher()) {
        val computer = computerWith(unread("a", null))
        val result = async { computer.client.markThreadsRead(listOf("$ENV::a"), 1L) }
        runCurrent()
        assertEquals(emptyList<JSONObject>(), computer.sent("mark_read"))
        assertTrue(result.await() !is CoreActionResult.Accepted)
    }
}
