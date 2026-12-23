package si.goat.mobile

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.AcceptedRequestIds
import si.goat.mobile.features.threads.detail.SentRequests
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadFeedList
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadOwnSends
import si.goat.mobile.features.threads.detail.feedListIndexOf
import si.goat.mobile.features.threads.detail.feedRecoveryTarget
import si.goat.mobile.preview.PreviewRichContentHost

/** Android Beta .26, Part 2: the feed keeps its rows and the reader's place. AN-1 to AN-9 are the names of the audit. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26feed"])
class Beta26FeedStabilityTest : Beta23BranchingHarness() {
    private val raw = "thr-stable"
    private val thread = HostScopedThreadId.format(HUB, raw)
    private var revision = 9_000L

    private fun message(id: String, kind: ThreadMessageKind, text: String, streaming: Boolean = false, at: Long = 1) = ThreadFeedRow.Message(
        "message:$id",
        ThreadFeedMessage(ThreadFeedItem(id, kind, "", text, "now", isStreaming = streaming, runId = "r1", createdAtEpochMs = at), runId = "r1", createdAt = at),
        showsAssistantMeta = false,
    )
    private fun user(id: String, text: String = id, request: String? = null, at: Long = 1) = message(id, ThreadMessageKind.USER, text, at = at).also {
        if (request != null) AcceptedRequestIds.record(JSONObject().put("type", "input.accepted").put("inputId", id).put("clientRequestId", request))
    }
    private fun answer(id: String, text: String = id, streaming: Boolean = false) = message(id, ThreadMessageKind.ASSISTANT, text, streaming)
    private fun pending(id: String, request: String?) = ThreadFeedRow.PendingMessage(
        "pending:$id", OutboxMessageItem(id = id, threadId = thread, text = id, status = OutboxStatus.SENDING, clientRequestId = request),
        null, canRetry = false, canCancel = false,
    )

    // ---- AN-1: only a message sent here moves a reader ----

    @Test
    fun an1_onlyAMessageSentHereGoesToTheEnd() {
        val old = listOf(user("m1"), answer("a1"))
        val sends = ThreadOwnSends(old)
        assertFalse("From another device", sends.hasNew(old + user("m2", request = "crq-elsewhere")))
        assertTrue("Sent here", sends.hasNew(old + pending("outbox-1", "crq-an1")))
        assertFalse("The same one, drawn again", sends.hasNew(old + pending("outbox-1", "crq-an1")))
        assertFalse("The computer's copy of it", sends.hasNew(old + user("m3", request = "crq-an1")))
        assertFalse("Rows that are there when the thread opens", ThreadOwnSends(old + pending("outbox-2", "crq-an1b")).hasNew(old + pending("outbox-2", "crq-an1b")))
    }

    @Test
    fun an1_anEarlierPageWithMyMessageDoesNotMoveMe() {
        SentRequests.note("crq-early")
        SentRequests.note("crq-quick")
        val page = listOf(user("m8", at = 80), user("m9", at = 90))
        val sends = ThreadOwnSends(page)
        val withEarlier = listOf(user("m1", request = "crq-early", at = 10)) + page
        assertFalse("It came with an earlier page", sends.hasNew(withEarlier))
        assertTrue("A quick answer brought the copy first", sends.hasNew(withEarlier + user("m10", request = "crq-quick", at = 100)))
    }

    // ---- AN-2: an empty thread says so ----

    private fun actions() = ThreadFeedActions(
        onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null,
        onRetryPending = {}, onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = null,
    )

    private fun list(rows: () -> List<ThreadFeedRow>, state: LazyListState = LazyListState(), live: () -> String = { "" }, hides: Boolean = false, verify: Ui.() -> Unit) = shown(
        {
            val text = remember { derivedStateOf(live) }
            CompositionLocalProvider(LocalRichContentScope provides RichContentScope(PreviewRichContentHost(), HUB, raw, "Mac")) {
                Box(Modifier.height(500.dp)) {
                    ThreadFeedList(rows(), ThreadContentPresentation.Ready(), state, text, actions(), hasFloatingChips = false, hidesRows = hides)
                }
            }
        },
        verify,
    )

    private fun string(id: Int) = RuntimeEnvironment.getApplication().getString(id)

    @Test
    fun an2_anEmptyThreadSaysSo() {
        list({ emptyList() }) { assertTrue(has(string(R.string.b26_feed_empty))) }
        list({ emptyList() }, hides = true) { assertTrue(has(string(R.string.b26_feed_tools_hidden))) }
        list({ listOf(user("m1", "Hello")) }) { assertFalse(has(string(R.string.b26_feed_empty))) }
    }

    @Test
    @Config(qualifiers = "ko-w411dp-h891dp-xhdpi")
    fun an2_inKoreanToo() = list({ emptyList() }) {
        assertTrue(has(string(R.string.b26_feed_empty)))
        assertTrue(texts().none { it == "No conversation yet" })
    }

    // ---- AN-5: the words under a reader stay while the reply grows ----

    @Test
    fun an5_aReplyThatGrowsDoesNotMoveTheReader() {
        val state = LazyListState()
        fun paragraphs(count: Int) = (1..count).joinToString("\n\n") { "Paragraph $it of a long reply that fills a line." }
        var rows by mutableStateOf(listOf(user("m1", "Go"), answer("a1", paragraphs(60))))
        list({ rows }, state) {
            state.dispatchRawDelta(400f)
            settle()
            assertEquals("The reader is inside the newest row", 0, state.firstVisibleItemIndex)
            fun above(): Int { val row = state.layoutInfo.visibleItemsInfo.first { it.index == 0 }; return row.size - state.firstVisibleItemScrollOffset }
            val before = above()
            val offset = state.firstVisibleItemScrollOffset
            rows = listOf(user("m1", "Go"), answer("a1", paragraphs(70)))
            settle()
            assertTrue("The reply grew under the reader", state.firstVisibleItemScrollOffset > offset)
            assertEquals("What is above the lower edge stays", before, above())
        }
    }

    @Test
    fun an5_atTheEndTheListFollows() {
        val state = LazyListState()
        var rows by mutableStateOf(listOf(user("m1", "Go"), answer("a1", "One")))
        list({ rows }, state) {
            rows = listOf(user("m1", "Go"), answer("a1", (1..60).joinToString("\n\n") { "Paragraph $it" }))
            settle()
            assertEquals(0 to 0, state.firstVisibleItemIndex to state.firstVisibleItemScrollOffset)
        }
    }

    // ---- AN-6 and AN-7: the row that is meant ----

    @Test
    fun an6_rowsTheListLeavesOutAreNotCounted() {
        val rows = listOf(user("m1"), answer("a1", "Here"), answer("silent", "  "), user("m2"))
        assertEquals(1, feedListIndexOf(rows) { it is ThreadFeedRow.Message && it.message.item.id == "a1" })
        assertEquals(-1, feedListIndexOf(rows) { it is ThreadFeedRow.Message && it.message.item.id == "silent" })
    }

    @Test
    fun an7_aShorterListKeepsTheReaderNearby() {
        assertEquals(9, feedRecoveryTarget(firstVisibleItemIndex = 40, rowCount = 10, isOpening = false, isPinned = false))
        assertEquals(4, feedRecoveryTarget(firstVisibleItemIndex = 4, rowCount = 10, isOpening = false, isPinned = false))
        assertEquals(0, feedRecoveryTarget(firstVisibleItemIndex = 40, rowCount = 10, isOpening = false, isPinned = true))
        assertEquals(0, feedRecoveryTarget(firstVisibleItemIndex = 40, rowCount = 10, isOpening = true, isPinned = false))
        assertEquals(0, feedRecoveryTarget(firstVisibleItemIndex = 3, rowCount = 0, isOpening = false, isPinned = false))
    }

    // ---- AN-3: a log that starts over ----

    @Test
    fun an3_rowsStayUntilTheNewLogArrives() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed","epoch":"e2"}""")
        assertEquals("Nothing goes blank", listOf("Line 3", "Line 2", "Line 1"), client.texts())
        assertTrue("They are marked as not confirmed", client.now().outdated != null)
        bridge.frame(event(1, line("n1", "New 1")))
        assertEquals("The new log takes their place", listOf("New 1"), client.texts())
        assertEquals(null, client.now().outdated)
    }

    @Test
    fun an3_aNewLogWithoutLinesEmptiesTheThread() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed","epoch":"e2"}""")
        bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e2","seq":0}}""")
        assertEquals(emptyList<String>(), client.texts())
    }

    @Test
    fun an3_aThreadThatIsGoneLosesItsRowsAtOnce() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"thread_missing"}""")
        assertEquals(emptyList<String>(), client.texts())
    }

    // ---- AN-4: the finished text is in its row before the live text goes ----

    @Test
    fun an4_theAnswerIsNeverShownEmpty() = open { bridge, client ->
        bridge.frame(event(5, """"type":"run.started","runId":"r1","inputIds":[]"""))
        bridge.frame("""{"type":"text_append","subId":"sub-1","threadId":"$raw","itemId":"a-1","offset":0,"text":"Hello there"}""")
        val drawn = mutableListOf<String>()
        fun draw() {
            val row = client.now().items.firstOrNull { it.id == "a-1" } ?: return
            drawn += row.body.ifEmpty { if (row.isStreaming) client.runtime.streamingDeltaFlows.getValue(thread).value else "" }
        }
        client.runtime.threadFlows.getValue(thread).onEach { draw() }.launchIn(backgroundScope)
        client.runtime.streamingDeltaFlows.getValue(thread).onEach { draw() }.launchIn(backgroundScope)
        runCurrent()
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Hello there."}"""))
        runCurrent()
        assertEquals("Hello there.", drawn.last())
        assertTrue("$drawn", drawn.none { it.isEmpty() })
    }

    // ---- Harness ----

    private fun open(block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        client.observeThread(thread)
        runCurrent()
        val read = bridge.sentRpcs.last { it.method == "read_page" }
        bridge.emitChange(NativeClientChange(
            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = read.environmentId, requestId = read.requestId, method = read.method, ok = true,
            resultJson = """{"threadId":"$raw","hasMore":false,"lines":[${(1..3).joinToString { """{"seq":$it,${line("m-$it", "Line $it")}}""" }}]}""", revision = ++revision,
        ))
        runCurrent()
        bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":3}}""")
        assertEquals(listOf("Line 3", "Line 2", "Line 1"), client.texts())
        block(bridge, client)
    }

    private fun line(id: String, text: String) =
        """"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"$id","type":"assistant_message","status":"completed","text":"$text"}"""
    private fun event(seq: Int, body: String) = """{"type":"thread_event","threadId":"$raw","line":{"seq":$seq,"at":"2026-12-20T10:00:00Z",$body}}"""
    private fun FakeNativeClientBridge.frame(json: String) = emitInboundFrame(HUB, "", json)
    private fun LiveGoatCoreClient.now() = requireNotNull(runtime.threadFlows.getValue(thread).value)
    private fun LiveGoatCoreClient.texts() = now().items.map { it.body }
}
