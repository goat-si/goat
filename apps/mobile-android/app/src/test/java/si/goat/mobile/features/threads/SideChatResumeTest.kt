package si.goat.mobile.features.threads

import java.io.File
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer.Companion.ENV
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.ZeroIdleHost
import si.goat.mobile.core.ffi.DirectSideChatsUniFfi
import si.goat.mobile.core.ffi.RustLastSideChat
import si.goat.mobile.core.ffi.RustSideChatCard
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

    /** The computer leaves idle side chats out of its first answer, as current ones do. [sendsWholeList]: an older one. */
    private class Phone(private val scope: TestScope, sendsWholeList: Boolean = false) {
        val host = ZeroIdleHost(scope, sendsWholeList = sendsWholeList)
        private var created = 0
        var said: String? = null
        val starts get() = host.computer.sent("create_side_chat")
        val shown get() = host.computer.client.workspace.value.threads.map { it.id }

        init { host.computer.answers["create_side_chat"] = { JSONObject().put("threadId", "new-${++created}").toString() } }

        fun side(id: String, of: String = "main", minute: Int, answer: String = "", node: String? = null) = host.thread(id, node = node, minute = minute) {
            put("sideChatOf", of).put("createdAt", "2026-12-28T09:%02d:00Z".format(minute)).put("latestAnswerExcerpt", answer)
        }

        private suspend fun <T> answered(call: suspend () -> T): T {
            val result = scope.async(UnconfinedTestDispatcher(scope.testScheduler)) { call() }
            var rounds = 0
            while (!result.isCompleted && rounds++ < 20) {
                host.computer.pump()
                host.serve()
            }
            return result.await()
        }

        /** Taps Open side chat on [thread] and returns the thread that opens. */
        suspend fun open(thread: String = "$ENV::main"): String? {
            var opened: String? = null
            answered { openSideChatAndNavigate(host.computer.client, thread, prompt = null, onOpenThread = { opened = it }, onFeedback = { said = it }) }
            return opened
        }

        suspend fun ask(question: String) = answered { host.computer.client.openSideChat("$ENV::main", question) }.second
    }

    @Test
    fun goingToTheMainThreadAndBackKeepsTheSideChat() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.host.answer()
        assertEquals("$ENV::new-1", phone.open())
        phone.side("new-1", minute = 1)
        assertEquals("its card has not come", "$ENV::new-1", phone.open())
        phone.host.change("new-1") { put("latestAnswerExcerpt", "Yes") }
        assertEquals("$ENV::new-1", phone.open())
        assertEquals(1, phone.starts.size)
    }

    @Test
    fun afterARestartTheConversationComesBackAndNotAnEmptySideChat() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.side("empty", minute = 2)
        phone.side("other", of = "elsewhere", minute = 3, answer = "No")
        phone.host.answer()
        assertTrue("the first answer has no idle side chat", "$ENV::talk" !in phone.shown)
        assertEquals("$ENV::talk", phone.open())
        assertTrue("its header needs the card", "$ENV::talk" in phone.shown)
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun afterAReconnectTheSideChatIsStillThere() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        phone.host.disconnect()
        phone.host.reconnect()
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun aSideChatBehindManyOtherThreadsIsFound() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 0, answer = "Yes")
        repeat(120) { phone.host.thread("child-$it", minute = it + 1) { put("launchedBy", JSONObject().put("kind", "launch").put("threadId", "main")) } }
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun aSideChatArchivedElsewhereWhileThePhoneWasAwayIsNotReopened() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        phone.host.disconnect()
        phone.host.cards.getValue(null).getValue("talk").put("archivedAt", "2026-12-28T10:00:00Z")
        phone.host.reconnect()
        phone.host.answer()
        assertEquals("$ENV::new-1", phone.open())
    }

    @Test
    fun aSideChatOnAnotherMachineComesBackThere() = runTest {
        val phone = Phone(this)
        phone.host.thread("main", node = REMOTE) { put("status", "running") }
        phone.side("talk", minute = 1, answer = "Yes", node = REMOTE)
        phone.side("here", minute = 9, answer = "Not this one")
        phone.host.answer()
        assertEquals("$REMOTE::talk", phone.open("$REMOTE::main"))
        assertEquals(REMOTE, phone.host.asked.last { it.getString("groupKey") == "thread:main" }.getString("nodeId"))
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun aTapBeforeTheFirstAnswerDoesNotTrustAnOldCard() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        phone.host.disconnect()
        phone.host.cards.getValue(null).getValue("talk").put("archivedAt", "2026-12-28T10:00:00Z")
        phone.host.reconnect()
        assertTrue("its card is still here", "$ENV::talk" in phone.shown)
        assertEquals("$ENV::new-1", phone.open())
    }

    @Test
    fun aLinkedMachineThatIsTooOldToBeAskedStillOpensItsSideChats() = runTest {
        val phone = Phone(this)
        phone.host.thread("main", node = REMOTE) { put("status", "running") }
        phone.host.outdated += REMOTE
        phone.host.answer()
        assertEquals("$REMOTE::new-1", phone.open("$REMOTE::main"))
        assertEquals("without its card nothing says that it is gone", "$REMOTE::new-1", phone.open("$REMOTE::main"))
        assertEquals(1, phone.starts.size)
    }

    @Test
    fun aCardThatCameAfterThePageWasMadeStays() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Old")
        phone.host.answer()
        phone.host.change("talk") { put("latestAnswerExcerpt", "New") }
        phone.host.cards.getValue(null).getValue("talk").put("latestAnswerExcerpt", "Old").put("appliedSeq", 1)
        assertEquals("$ENV::talk", phone.open())
        assertEquals("New", phone.host.computer.client.workspace.value.threads.first { it.id == "$ENV::talk" }.lastMessagePreview)
    }

    @Test
    fun withoutAnAnswerNothingIsStarted() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        phone.host.refused += "thread:main"
        assertEquals(null, phone.open())
        assertEquals("Not now.", phone.said)
        phone.host.disconnect()
        assertEquals(null, phone.open())
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun anOlderComputerIsWaitedForAndItsCardsAreEnough() = runTest {
        val phone = Phone(this, sendsWholeList = true)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        assertEquals("$ENV::talk", phone.open())
        assertEquals(emptyList<JSONObject>(), phone.host.asked)
        assertEquals(0, phone.starts.size)
    }

    @Test
    fun aQuestionStartsANewSideChatAndThatOneComesBack() = runTest {
        val phone = Phone(this)
        phone.host.thread("main")
        phone.side("talk", minute = 1, answer = "Yes")
        phone.host.answer()
        assertEquals("$ENV::new-1", phone.ask("Which file?"))
        phone.side("new-1", minute = 2)
        assertEquals("$ENV::new-1", phone.open())
        assertEquals(1, phone.starts.size)
    }

    private companion object {
        fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)

        val vectors: File = generateSequence(File("").absoluteFile) { it.parentFile }
            .map { File(it, "crates/goat2-client-core/tests/fixtures/side-chats.json") }.first { it.isFile }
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
