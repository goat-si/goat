package si.goat.mobile.features.threads

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectSideChatsUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustLastSideChat
import si.goat.mobile.core.ffi.RustSideChatCard
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.detail.openSideChatAndNavigate
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** "Open side chat" goes back to the side chat a thread has. It starts one only when there is none. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class SideChatResumeTest {
    @Before
    @After
    fun reset() = ThreadHostAccessStore.clearForTesting()

    private class Phone(private val scope: TestScope, vararg answers: String) {
        private val ids = ArrayDeque(answers.toList())
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { rpc -> true to if (rpc.method == "create_side_chat") JSONObject().put("threadId", ids.removeFirst()).toString() else "{}" }
        }
        val client = LiveGoatCoreClient(PenChannel.RELEASE, bridge, ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler))
        val starts get() = bridge.sentRpcs.filter { it.method == "create_side_chat" }

        init {
            bridge.emitChange(NativeClientChange(kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = SOCKET, attachmentEpoch = 1L, connected = true))
        }

        fun cards(vararg cards: JSONObject) {
            bridge.emitInboundFrame(ENV, SOCKET, JSONObject().put("type", "cards_changed").put("subId", "cards").put("cards", JSONArray(cards.toList())).toString())
            scope.advanceUntilIdle()
        }

        /** Taps Open side chat on [thread] and returns the thread that opens. */
        suspend fun open(thread: String): String? {
            var opened: String? = null
            assertEquals(CoreActionResult.Accepted, openSideChatAndNavigate(client, thread, prompt = null, onOpenThread = { opened = it }))
            return opened
        }
    }

    private fun card(id: String, node: String? = null) = JSONObject().put("id", id).put("kind", "user").put("title", id).put("status", "idle")
        .put("appliedSeq", 5).put("createdAt", "2026-12-28T08:00:00Z").put("updatedAt", "2026-12-28T08:00:00Z")
        .apply { if (node != null) put("machine", JSONObject().put("nodeId", node).put("name", node)) }

    private fun side(id: String, of: String, minute: Int, answer: String = "", archived: Boolean = false, node: String? = null) = card(id, node)
        .put("sideChatOf", of).put("createdAt", "2026-12-28T09:%02d:00Z".format(minute)).put("latestAnswerExcerpt", answer)
        .apply { if (archived) put("archivedAt", "2026-12-28T10:00:00Z") }

    @Test
    fun goingToTheMainThreadAndBackKeepsTheSideChat() = runTest {
        val phone = Phone(this, "s1", "s2", "s3")
        phone.cards(card("main"))
        assertEquals("$ENV::s1", phone.open("$ENV::main"))
        assertEquals("its card is still on the way", "$ENV::s1", phone.open("$ENV::main"))
        phone.cards(side("s1", of = "main", minute = 1, answer = "Yes"))
        assertEquals("$ENV::s1", phone.open("$ENV::main"))
        assertEquals(1, phone.starts.size)
    }

    @Test
    fun afterARestartTheConversationComesBackAndNotAnEmptySideChat() = runTest {
        val phone = Phone(this, "new")
        phone.cards(
            card("main"), side("talk", of = "main", minute = 1, answer = "Yes"), side("empty", of = "main", minute = 2),
            side("other", of = "elsewhere", minute = 3, answer = "No"),
        )
        assertEquals("$ENV::talk", phone.open("$ENV::main"))
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun anArchivedSideChatIsNotReopened() = runTest {
        val phone = Phone(this, "fresh")
        phone.cards(card("main"), side("old", of = "main", minute = 1, answer = "Yes", archived = true))
        assertEquals("$ENV::fresh", phone.open("$ENV::main"))
    }

    @Test
    fun aSideChatArchivedHereIsNotReopened() = runTest {
        val phone = Phone(this, "s1", "s2")
        phone.cards(card("main"))
        val first = phone.open("$ENV::main")
        phone.client.setThreadArchived(requireNotNull(first), archived = true)
        assertEquals("$ENV::s2", phone.open("$ENV::main"))
    }

    @Test
    fun aSideChatOnAnotherMachineComesBackThere() = runTest {
        val phone = Phone(this, "r1", "r2")
        phone.cards(card("main", node = "node-other"), side("here", of = "main", minute = 9, answer = "Not this one"))
        assertEquals("node-other::r1", phone.open("node-other::main"))
        assertEquals("node-other", JSONObject(phone.starts.single().paramsJson).getJSONObject("machine").getString("nodeId"))
        phone.cards(side("r1", of = "main", minute = 1, answer = "Yes", node = "node-other"))
        assertEquals("node-other::r1", phone.open("node-other::main"))
        assertEquals(1, phone.starts.size)
    }

    private companion object {
        fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)

        val vectors: File = generateSequence(File("").absoluteFile) { it.parentFile }
            .map { File(it, "crates/goat2-client-core/tests/fixtures/side-chats.json") }.first { it.isFile }

        const val ENV = "env-side"
        const val SOCKET = "sock-side"
    }

    @Test
    fun aQuestionStartsANewSideChatAndThatOneComesBack() = runTest {
        val phone = Phone(this, "asked")
        phone.cards(card("main"), side("talk", of = "main", minute = 1, answer = "Yes"))
        assertEquals("$ENV::asked", phone.client.openSideChat("$ENV::main", "Which file?").second)
        assertEquals("$ENV::asked", phone.open("$ENV::main"))
        assertEquals(1, phone.starts.size)
    }

    @Test
    fun theRuleFollowsTheCoreVectors() {
        val cases = JSONObject(vectors.readText()).getJSONArray("cases")
        assertTrue(cases.length() >= 12)
        for (index in 0 until cases.length()) {
            val case = cases.getJSONObject(index)
            val cards = case.getJSONArray("cards").let { all -> List(all.length()) { all.getJSONObject(it) } }.map {
                RustSideChatCard(
                    it.getString("id"), it.getString("machine"), it.text("sideChatOf"), it.optBoolean("archived"), it.optBoolean("conversation"),
                    if (it.isNull("createdMs")) null else it.getLong("createdMs"),
                )
            }
            val last = case.optJSONObject("last")?.let { RustLastSideChat(it.getString("id"), it.getBoolean("hadCard")) }
            assertEquals(case.getString("name"), case.text("resumes"), DirectSideChatsUniFfi.resume(case.getString("parent"), case.getString("machine"), cards, last))
        }
    }
}
