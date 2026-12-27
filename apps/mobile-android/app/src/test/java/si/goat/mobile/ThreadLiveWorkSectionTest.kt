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
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedExtrasController
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadLiveWorkActions
import si.goat.mobile.features.threads.detail.WorkflowAgentItem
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
    /** Answers "read_page" with the item each thread has for "agent-1". The first page has older lines behind it. */
    private class Host(base: PreviewGoatCoreClient = PreviewGoatCoreClient(), val itemOf: (threadId: String) -> String?) :
        GoatCoreClient by base, LiveViewHostRpc {
        val before = mutableListOf<Long>()

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            if (method != "read_page") return CoreValueResult.Failure(method)
            before += params.getLong("before")
            val isNewest = before.last() > OLDEST_OF_FIRST_PAGE
            val threadId = params.getString("threadId")
            val item = itemOf(threadId)
            val line = if (item == null) "" else """,{"seq":950,"type":"item.completed","runId":"run-$item","at":"2026-12-27T10:00:00Z","item":{"id":"$item",
                "type":"subagent","subagentId":"agent-1","origin":"provider_native","status":"running","prompt":"Look","title":"Look"}}"""
            val seq = if (isNewest) OLDEST_OF_FIRST_PAGE else 1
            val message = """{"seq":$seq,"type":"item.completed","at":"2026-12-27T10:00:00Z","item":{"id":"m$seq","type":"assistant_message","text":"Hello"}}"""
            return CoreValueResult.Success("""{"threadId":"$threadId","hasMore":$isNewest,"lines":[$message$line]}""")
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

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
    fun anAgentIsFoundInItsOwnThreadOnly() = runBlocking {
        val host = Host { thread -> mapOf("one" to "item-one", "two" to "item-two")[thread] }
        fun live(threadKey: String) = ThreadLiveWorkActions(host, threadKey, LiveThreadWorkStore { Reader(emptyList(), 0) })
        assertEquals(WorkflowAgentItem("item-one", "run-item-one"), live("env::one").findAgent("agent-1"))
        assertEquals(WorkflowAgentItem("item-two", "run-item-two"), live("env::two").findAgent("agent-1"))
        assertNull("Another thread's agent is no answer", live("env::three").findAgent("agent-1"))
    }

    @Test
    fun aWorkingAgentIsLookedForUntilItsItemArrives() {
        var asked = 0
        val host = Host { if (++asked < 4) null else "item-late" }
        val live = ThreadLiveWorkActions(host, "env::t", LiveThreadWorkStore { Reader(emptyList(), 0) })
        val agent = RustWorkflowAgent(
            0, "Review", RustWorkflowAgentState.RUNNING, agentId = "agent-1", phaseIndex = null, model = null,
            error = null, lastToolSummary = null, tokens = null, toolCalls = null, durationMs = null,
        )
        val run = RustWorkflowRun(
            taskId = "task-1", name = "Review", status = RustWorkflowRunStatus.RUNNING, isActive = true, currentPhase = null, phases = emptyList(),
            counts = RustWorkflowAgentCounts(1, 0, 1, 0, 0), autoOpen = true, visibleAgents = listOf(agent), moreAgents = emptyList(), hiddenCount = 0,
            failureCount = 0, inlineFailures = emptyList(), stopTarget = null, usageLimitResetsAt = null, interruptionReason = null,
        )
        val fetched = mutableListOf<String>()
        val screen = Beta22TestScreen {
            GoatNativeTheme(darkTheme = false) {
                WorkflowAgentTranscriptSheet(
                    run, 0, live, fetch = { itemId, _, _, onLoaded -> fetched += itemId; onLoaded(JSONObject("""{"turnItem":{"prompt":"Look"}}""")) },
                    onSelect = {}, onClose = {}, refreshMs = 20L,
                )
            }
        }
        try {
            screen.settleUntil { fetched.isNotEmpty() }
            assertEquals("item-late", fetched.first())
            // The whole thread once, then only its newest page.
            assertEquals(listOf(true, false, true, true), host.before.take(4).map { it > OLDEST_OF_FIRST_PAGE })
        } finally {
            screen.close()
        }
    }

    private companion object {
        const val OLDEST_OF_FIRST_PAGE = 900L
    }
}
