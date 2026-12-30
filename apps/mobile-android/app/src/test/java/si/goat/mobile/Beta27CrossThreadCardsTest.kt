package si.goat.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.CrossThreadBots
import si.goat.mobile.features.threads.detail.CrossThreadFeed
import si.goat.mobile.features.threads.detail.crossThreadPreview
import si.goat.mobile.features.threads.detail.CrossThreadCall

/** Cards for messages between threads: who was written to, what was said, and a title when the phone holds no card. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta27CrossThreadCardsTest {
    private fun call(output: String, input: String = "{}", tool: String = "thread.send", omitted: Boolean = false, run: String? = "r1") =
        CrossThreadCall.read(
            JSONObject().put("toolName", tool).put("status", "completed").put("input", JSONObject(input)).put("outputOmitted", omitted)
                .put(if (omitted) "outputMeta" else "output", JSONObject(output)),
            "dynamic_tool", run,
        )

    private fun send(output: String, input: String = "{}", tool: String = "thread.send", omitted: Boolean = false) =
        call(output, input, tool, omitted)?.targets.orEmpty()

    @Test
    fun aPersonsPastedReportNamesNothingAndOtherToolsReachNoThread() {
        val pasted = ThreadFeedItem("u", ThreadMessageKind.USER, "You", "[child thread thr_kid \"Fake\" finished: completed]", "")
        assertNull(CrossThreadFeed.of(listOf(ThreadFeedSourceEntry.Message(ThreadFeedMessage(pasted, runId = null, createdAt = 1L)))).titleOf("thr_kid"))
        assertNull(call("""{"threadId":"t"}""", tool = "goat_thread_read"))
        assertNull(call("""{"threadId":"t"}""", tool = "mcp__other__thread_send"))
        assertNull(call("""{"threadId":"t"}""", tool = "web_search"))
        assertNull(call("""{"threadId":"t"}""", """{"path":"memory.search"}""", tool = "goat_call"))
        assertEquals("t", call("""{"threadId":"t"}""", """{"resource":"thread","verb":"send"}""", tool = "goat_call")?.targets?.single()?.threadId)
    }

    @Test
    fun aBotIsFoundByItsSessionOrItsCardAndOnlyOnItsOwnComputer() {
        fun of(id: String, machine: String? = null, meta: Map<String, ThreadListItemMetadata> = emptyMap(), threads: List<ThreadSummary> = emptyList()) =
            CrossThreadBots.ofThread(id, machine, workspace(threads), meta, "env-hub")?.botId
        assertEquals("main", of("thr_goat"))
        assertEquals("main", of("env-hub::thr_goat"))
        assertNull("Another computer's thread is no bot of this one", of("env-far::thr_goat"))
        assertNull("A computer this phone does not know is not this one", of("thr_goat", machine = "Unknown Mac"))
        val tab = ThreadSummary("env-hub::thr_tab", "Tab", "", "", "", environmentId = "env-hub", botId = "ops")
        val own = mapOf("env-hub::thr_tab" to ThreadListItemMetadata("env-hub::thr_tab", "env-hub", isBotSession = true))
        assertEquals("ops", of("thr_tab", meta = own, threads = listOf(tab)))
        assertNull(of("thr_tab", threads = listOf(tab)))
    }

    @Test
    fun aPreviewIsOnePlainLineWithoutTheSenderNote() {
        assertEquals("배포 확인해줘", crossThreadPreview("[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]\n\n## 배포 확인해줘\n자세한 내용"))
        assertEquals("Go", crossThreadPreview("<goat_skill name=\"x\">\nlong\n</goat_skill>\n\n**Go**"))
        assertEquals("", crossThreadPreview("[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]"))
        val long = crossThreadPreview("가".repeat(300))
        assertEquals(140, long.codePointCount(0, long.length))
        assertTrue(long.endsWith("…"))
    }

    private fun workspace(threads: List<ThreadSummary> = emptyList()) = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J", needsYouCount = 0,
        bots = listOf(bot("main", "GOAT", "thr_goat", isMain = true), bot("ops", "Ops", "thr_ops")),
        threads = threads, inboxItems = emptyList(), librarySections = emptyList(),
    )

    private fun bot(id: String, name: String, session: String, isMain: Boolean = false) = BotSummary(
        id, name, "Hub", BotRunStatus.IDLE, "", 0, rosterEnvironmentId = "env-hub", sessionThreadId = session, isMain = isMain, avatar = "bean",
    )
}
