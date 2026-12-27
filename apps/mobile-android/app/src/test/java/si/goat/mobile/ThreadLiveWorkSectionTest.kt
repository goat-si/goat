package si.goat.mobile

import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.RustLiveWork
import si.goat.mobile.core.ffi.RustLiveWorkReader
import si.goat.mobile.core.ffi.RustWorkflowAgent
import si.goat.mobile.core.ffi.RustWorkflowAgentCounts
import si.goat.mobile.core.ffi.RustWorkflowAgentState
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.core.ffi.RustWorkflowRunStatus
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.LiveThreadWorkStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedExtrasController
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadLiveWorkActions
import si.goat.mobile.features.threads.detail.WorkflowAgentTranscriptSheet
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The running work below the feed, and where the work of a workflow's agent is found. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-rUS-w390dp-h1400dp-xhdpi")
class ThreadLiveWorkSectionTest {
    /** One line of a log: a message, or the item with the work of "agent-1". */
    private class Line(val seq: Long, val itemId: String? = null) {
        val json: String get() {
            val item = if (itemId == null) """{"id":"m$seq","type":"assistant_message","text":"Hello"}""" else """{"id":"$itemId","type":"subagent",
                "subagentId":"agent-1","origin":"provider_native","status":"completed","prompt":"Look","title":"Look"}"""
            return """{"seq":$seq,"type":"item.completed","runId":"run-1","at":"2026-12-27T10:00:00Z","item":$item}"""
        }
    }

    /** Pages through the log of each thread as a computer does. */
    private class Host(base: PreviewGoatCoreClient = PreviewGoatCoreClient(), val logOf: (threadId: String) -> List<Line>?) :
        GoatCoreClient by base, LiveViewHostRpc {
        var reads = 0

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            if (method != "read_page") return CoreValueResult.Failure(method)
            reads += 1
            val threadId = params.getString("threadId")
            val log = logOf(threadId) ?: return CoreValueResult.Failure("The computer is away")
            val older = log.filter { it.seq < params.getLong("before") }
            val page = older.takeLast(params.getInt("limit"))
            return CoreValueResult.Success("""{"threadId":"$threadId","hasMore":${older.size > page.size},"lines":[${page.joinToString(",") { it.json }}]}""")
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun messages(seqs: LongRange) = seqs.map { Line(it) }

    private fun live(host: Host, threadKey: String = "env::t") = ThreadLiveWorkActions(host, threadKey, LiveThreadWorkStore { Reader(emptyList(), 0) })

    private fun itemOf(live: ThreadLiveWorkActions): String? = runBlocking { (live.findAgent("agent-1") as CoreValueResult.Success).value?.itemId }

    private class Reader(private val shown: List<RustLiveWork>, private val hidden: Int) : RustLiveWorkReader {
        override fun subscribed(subId: String) = Unit
        override fun applyFrameJson(frameJson: String) = true
        override fun items() = shown
        override fun hiddenCount() = hidden
    }

    /** What a thread without a single row shows. */
    private fun emptyFeed(shown: List<RustLiveWork>, hidden: Int): List<String> {
        val store = LiveThreadWorkStore { Reader(shown, hidden) }
        store.caughtUp("env", "env::t", JSONObject("""{"subId":"sub"}"""))
        store.apply("env::t", "{}")
        val client = PreviewGoatCoreClient()
        val job = Job()
        val controller = ThreadFeedExtrasController(
            "env::t", client, CoroutineScope(job + Dispatchers.Unconfined), { _, _ -> CoreActionResult.Accepted }, {}, liveWorkStore = store,
        )
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val actions = ThreadFeedActions(
            onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
            onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
        )
        val screen = Beta22TestScreen {
            GoatNativeTheme(darkTheme = false) {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(client, "env", "t", "Mac")) {
                        ThreadFeedList(
                            rows = emptyList(), presentation = ThreadContentPresentation.Ready(), listState = rememberLazyListState(),
                            streamingState = mutableStateOf(""), actions = actions, hasFloatingChips = false, extras = controller.state.value,
                        )
                    }
                }
            }
        }
        try {
            screen.settle()
            return screen.texts()
        } finally {
            screen.close()
            job.cancel()
        }
    }

    private val task = RustLiveWork("task-2", false, "Look up the schema", null, "Read", "schema.sql", null, null)
    private val saysEmpty = RuntimeEnvironment.getApplication().getString(R.string.b26_feed_empty)

    @Test
    fun workShowsBeforeTheFeedHasARow() {
        val texts = emptyFeed(listOf(task), hidden = 0)
        assertTrue("$texts", "Look up the schema" in texts)
        assertFalse("Something runs, so the thread is not empty", saysEmpty in texts)
        assertTrue("Nothing runs", saysEmpty in emptyFeed(emptyList(), hidden = 0))
    }

    @Test
    fun theTasksTheHostLeftOutAreCounted() {
        val some = emptyFeed(listOf(task), hidden = 3)
        assertTrue("$some", "Other running tasks: 3" in some)
        val all = emptyFeed(emptyList(), hidden = 2)
        assertTrue("$all", "Other running tasks: 2" in all)
    }

    @Test
    fun anAgentIsFoundInItsOwnThreadOnly() {
        val host = Host { thread -> mapOf("one" to listOf(Line(1, "item-one")), "two" to listOf(Line(1, "item-two")))[thread] ?: messages(1L..5L) }
        assertEquals("item-one", itemOf(live(host, "env::one")))
        assertEquals("item-two", itemOf(live(host, "env::two")))
        assertNull("Another thread's agent is no answer", itemOf(live(host, "env::three")))
    }

    @Test
    fun aRepeatedSearchReadsEveryNewLineAndNoOldOne() {
        var log = messages(1L..450L)
        val host = Host { log }
        val live = live(host)
        assertNull(itemOf(live))
        assertEquals("The whole thread once", 5, host.reads)
        assertNull(itemOf(live))
        assertEquals("Then only what is new", 6, host.reads)
        // More than a page came after the item.
        log = log + Line(451, "item-late") + messages(452L..800L)
        assertEquals("item-late", itemOf(live))
        assertEquals(10, host.reads)
    }

    @Test
    fun anAgentTheThreadShowsNeedsNoSearch() {
        val host = Host { null }
        val live = live(host)
        live.items = listOf(
            ThreadFeedItem(
                "item-live", ThreadMessageKind.SUBAGENT, "Look", "", "", runId = "run-1",
                subagent = SubagentCallPayload("agent-1", "Look", SubagentRunStatus.RUNNING),
            ),
        )
        assertEquals("item-live", itemOf(live))
        assertEquals(0, host.reads)
    }

    // ---- the sheet of one agent ----

    private val agent = RustWorkflowAgent(
        0, "Review", RustWorkflowAgentState.RUNNING, agentId = "agent-1", phaseIndex = null, model = null,
        error = null, lastToolSummary = null, tokens = null, toolCalls = null, durationMs = null,
    )

    private fun run(state: RustWorkflowAgentState) = RustWorkflowRun(
        taskId = "task-1", name = "Review", status = RustWorkflowRunStatus.RUNNING, isActive = true, currentPhase = null, phases = emptyList(),
        counts = RustWorkflowAgentCounts(1, 0, 1, 0, 0), autoOpen = true, visibleAgents = listOf(agent.copy(state = state)), moreAgents = emptyList(),
        hiddenCount = 0, failureCount = 0, inlineFailures = emptyList(), stopTarget = null, usageLimitResetsAt = null, interruptionReason = null,
    )

    private fun sheet(host: Host, fetch: (itemId: String, onLoaded: (JSONObject) -> Unit) -> Unit, check: (Beta22TestScreen, (RustWorkflowAgentState) -> Unit) -> Unit) {
        val state = mutableStateOf(RustWorkflowAgentState.RUNNING)
        val live = live(host)
        val screen = Beta22TestScreen {
            GoatNativeTheme(darkTheme = false) {
                WorkflowAgentTranscriptSheet(
                    run(state.value), 0, live, fetch = { itemId, _, _, onLoaded -> fetch(itemId, onLoaded) }, onSelect = {}, onClose = {}, refreshMs = 20L,
                )
            }
        }
        try {
            check(screen) { state.value = it }
        } finally {
            screen.close()
        }
    }

    private fun answer(prompt: String) = JSONObject("""{"turnItem":{"type":"subagent","status":"completed","prompt":"$prompt"}}""")

    @Test
    fun aWorkingAgentWithoutAnItemSaysSoUntilItArrives() {
        var log = messages(1L..5L)
        sheet(Host { log }, fetch = { itemId, onLoaded -> onLoaded(answer("Task of $itemId")) }) { screen, _ ->
            screen.settleUntil { "No recorded steps yet." in screen.texts() }
            assertTrue("${screen.texts()}", "No recorded steps yet." in screen.texts())
            log = log + Line(6, "item-late")
            screen.settleUntil { "Task of item-late" in screen.texts() }
            assertTrue("${screen.texts()}", "Task of item-late" in screen.texts())
        }
    }

    @Test
    fun aFailedSearchSaysWhyAndCanBeRetried() {
        var log: List<Line>? = null
        sheet(Host { log }, fetch = { itemId, onLoaded -> onLoaded(answer("Task of $itemId")) }) { screen, _ ->
            screen.settleUntil { "The computer is away" in screen.texts() }
            assertTrue("${screen.texts()}", "The computer is away" in screen.texts())
            log = listOf(Line(1, "item-1"))
            screen.click(RuntimeEnvironment.getApplication().getString(R.string.b24f_retry))
            screen.settleUntil { "Task of item-1" in screen.texts() }
            assertTrue("${screen.texts()}", "Task of item-1" in screen.texts())
        }
    }

    @Test
    fun aLateAnswerDoesNotReplaceANewerOne() {
        val waiting = mutableListOf<(JSONObject) -> Unit>()
        sheet(Host { listOf(Line(1, "item-1")) }, fetch = { _, onLoaded -> waiting += onLoaded }) { screen, become ->
            screen.settleUntil { waiting.size == 1 }
            become(RustWorkflowAgentState.COMPLETED)
            screen.settleUntil { waiting.size == 2 }
            waiting[1](answer("The end"))
            screen.settleUntil { "The end" in screen.texts() }
            waiting[0](answer("The beginning"))
            screen.settle()
            assertTrue("${screen.texts()}", "The end" in screen.texts())
            assertFalse("${screen.texts()}", "The beginning" in screen.texts())
        }
    }
}
