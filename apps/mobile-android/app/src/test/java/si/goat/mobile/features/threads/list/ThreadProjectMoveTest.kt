package si.goat.mobile.features.threads.list

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta26Computer
import si.goat.mobile.Beta26Computer.Companion.REMOTE
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.features.threads.ThreadListItemMetadata

/** Moving a thread to a project (#7315): when it is offered, and what the host gets. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadProjectMoveTest {
    @After
    fun tearDown() = ThreadHostAccessStore.clearForTesting()

    private val access get() = ThreadHostAccessStore.snapshot.value
    private val operate = listOf("orchestration:read", "orchestration:operate")

    private fun TestScope.computer(vararg capabilities: String, scopes: List<String> = operate): Beta26Computer {
        ThreadHostAccessStore.clearForTesting()
        return Beta26Computer.start(this, scopes = scopes) { put("capabilities", JSONArray(capabilities.toList())) }
    }

    private fun Beta26Computer.card(id: String, node: String? = null, change: JSONObject.() -> Unit = {}): ThreadSummary {
        val card = JSONObject().put("id", id).put("title", id).put("status", "idle").put("appliedSeq", 1).apply(change)
        if (node != null) card.put("machine", JSONObject().put("nodeId", node).put("name", "macmini"))
        emit(JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put("cards", JSONArray().put(card)))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "sub-cards"))
        return client.workspace.value.threads.single { rawThreadIdOf(it.id) == id }
    }

    private fun Beta26Computer.metadata(thread: ThreadSummary): ThreadListItemMetadata = client.threadsListMetadata.value.getValue(thread.id)

    private suspend fun TestScope.move(computer: Beta26Computer, thread: ThreadSummary, projectId: String?): CoreActionResult {
        val answer = async { ThreadProjectMove.send(computer.client, thread, projectId, access) }
        runCurrent()
        computer.pump()
        return answer.await()
    }

    @Test
    fun onlyAComputerThatAnnouncedItIsAsked() = runTest(UnconfinedTestDispatcher()) {
        val older = computer("launch_pages/1")
        val thread = older.card("one")
        assertFalse(ThreadProjectMove.isOffered(thread, older.metadata(thread), access))
        older.hello(operate) { put("capabilities", JSONArray().put(SET_PROJECT_CAPABILITY)) }
        assertTrue(ThreadProjectMove.isOffered(thread, older.metadata(thread), access))
        older.hello(listOf("orchestration:read")) { put("capabilities", JSONArray().put(SET_PROJECT_CAPABILITY)) }
        assertFalse("a phone that may only read", ThreadProjectMove.isOffered(thread, older.metadata(thread), access))
    }

    @Test
    fun aThreadMovesOnItsOwnComputerAndOnALinkedOne() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer(SET_PROJECT_CAPABILITY)
        val here = computer.card("here")
        val there = computer.card("there", node = REMOTE)
        assertTrue(ThreadProjectMove.isOffered(there, computer.metadata(there), access))
        assertEquals(CoreActionResult.Accepted, move(computer, here, "p1"))
        assertEquals(CoreActionResult.Accepted, move(computer, there, null))
        val (first, second) = computer.sent("set_thread_project")
        assertEquals("here" to "p1", first.getString("threadId") to first.getString("projectId"))
        assertFalse(first.has("machine"))
        assertEquals("there", second.getString("threadId"))
        assertTrue("no project is an explicit null", second.has("projectId") && second.isNull("projectId"))
        assertEquals(REMOTE, second.getJSONObject("machine").getString("nodeId"))
    }

    @Test
    fun aRefusalKeepsTheWordsOfTheHost() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer(SET_PROJECT_CAPABILITY)
        val thread = computer.card("one")
        computer.hold("set_thread_project")
        val answer = async { ThreadProjectMove.send(computer.client, thread, "p1", access) }
        runCurrent()
        val request = computer.bridge.sentRpcs.last { it.method == "set_thread_project" }
        val words = "Stop the thread before moving it to another project."
        computer.bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
                ok = false, errorCodeText = "not_allowed", errorMessage = words, revision = 9_000L,
            ),
        )
        runCurrent()
        assertEquals(CoreActionResult.Rejected(words, reason = "not_allowed"), answer.await())
    }

    @Test
    fun runningThreadsAndWorktreesSayWhyTheyStay() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer(SET_PROJECT_CAPABILITY)
        fun reason(id: String, change: JSONObject.() -> Unit) = computer.card(id, change = change).let { ThreadProjectMove.blockedReason(computer.metadata(it)) }
        fun workspace(mode: String, path: String? = null) = JSONObject().put("mode", mode).put("root", "/repo").put("worktreePath", path)
        assertEquals(ThreadProjectMove.BLOCKED_WORKTREE, reason("tree") { put("workspace", workspace("worktree", "/repo/.w/a")) })
        assertEquals(ThreadProjectMove.BLOCKED_WORKTREE, reason("preparing") { put("workspace", workspace("worktree")) })
        assertNull(reason("folder") { put("workspace", workspace("local")) })
        assertEquals(ThreadProjectMove.BLOCKED_RUNNING, reason("busy") { put("status", "running") })
        assertEquals(ThreadProjectMove.BLOCKED_RUNNING, reason("asks") { put("status", "needs_you") })
        assertEquals(ThreadProjectMove.BLOCKED_RUNNING, reason("queued") { put("status", "queued") })
        assertEquals("a run that waits for another thread", ThreadProjectMove.BLOCKED_RUNNING, reason("waits") { put("status", "waiting").put("activeRunId", "run-1") })
        assertNull("the card does not say whether it holds the thread, so the computer decides", reason("background") { put("activeBackgroundTasks", JSONArray().put(JSONObject().put("kind", "subagent").put("mode", "completion"))) })
    }

    @Test
    fun botsSubagentsSideChatsAndArchivedThreadsStay() = runTest(UnconfinedTestDispatcher()) {
        val computer = computer(SET_PROJECT_CAPABILITY)
        val thread = computer.card("one")
        val metadata = computer.metadata(thread)
        assertTrue(ThreadProjectMove.isOffered(thread, metadata, access))
        assertFalse(ThreadProjectMove.isOffered(thread.copy(isArchived = true), metadata, access))
        assertFalse(ThreadProjectMove.isOffered(thread.copy(botId = "goat"), metadata, access))
        assertFalse(ThreadProjectMove.isOffered(thread, metadata.copy(isSideChat = true), access))
        assertFalse(ThreadProjectMove.isOffered(thread, metadata.copy(isSubagent = true), access))
    }

    @Test
    fun theFallbackTablesKnowTheThreeFrames() {
        for (method in listOf("set_thread_project", "list_codex_threads", "import_codex_threads")) {
            assertNotNull(method, MobileWireFfi.classifyClientFrameMachineSupport(method))
        }
    }

    @Test
    fun theListHoldsLiveProjectsByNameAndSearchesFolders() {
        val projects = listOf(
            NewTaskProject("studio", "1", "web", "/code/site"), NewTaskProject("studio", "2", "App", "/code/app"),
            NewTaskProject("studio", "3", "Old", "/old", isArchived = true),
        )
        assertEquals(listOf("2", "1"), ThreadProjectMove.targets(projects, "").map { it.id })
        assertEquals(listOf("1"), ThreadProjectMove.targets(projects, " SITE ").map { it.id })
        assertTrue(ThreadProjectMove.targets(projects, "old").isEmpty())
    }
}
