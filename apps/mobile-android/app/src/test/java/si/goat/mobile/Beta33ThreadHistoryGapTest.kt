package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.preview.PreviewGoatCoreClient

/** AND-B33-L3: a running thread keeps the pages its reader loaded, whatever newest page arrives (iOS Build 31, lane 4). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta33gap"])
class Beta33ThreadHistoryGapTest : Beta22ThreadSteerSyncHarness() {
    private val raw = "thr-long"
    private val thread = HostScopedThreadId.format(HUB, raw)
    private var revision = 5_000L

    @After
    fun forgetOverrides() = DirectFleetBoardUsageUniFfi.resetForTests()

    @Test
    fun aRunningThreadNeverShrinksWhileItsReaderLoadsOlderPages() = open { bridge, client ->
        loaded(bridge)
        val counts = mutableListOf(client.texts().size)
        var newest = 1_000
        var oldest = 901
        repeat(3) {
            older(client)
            val waiting = bridge.reads().last()
            assertEquals(oldest.toLong(), waiting.before())
            // The turn wrote more than a page since the last refresh.
            newest += 200
            refresh(bridge, page(newest - 29..newest))
            counts += client.texts().size
            bridge.answer(waiting, page(oldest - 100 until oldest))
            runCurrent()
            oldest -= 100
            counts += client.texts().size
            assertEquals("The history that was loaded is there", "Line $oldest", client.texts().last())
            fillGaps(bridge)
            counts += client.texts().size
        }
        assertEquals("It only grows: $counts", counts.sorted(), counts)
        assertEquals("Nothing is missing", (1_600 downTo 601).map { "Line $it" }, client.texts())
    }

    @Test
    fun theFeedMarksWhatIsMissingUntilItIsThere() = open { bridge, client ->
        loaded(bridge)
        val controller = ThreadFeedController(thread, client, backgroundScope)
        refresh(bridge, page(1_171..1_200))
        runCurrent()
        val rows = controller.uiState.value.rows.map { it.key }
        val gap = rows.indexOfFirst { "history-gap" in it }
        assertTrue("A row says so: ${rows.takeLast(33)}", gap > 0)
        assertTrue("${rows[gap - 1]} ${rows[gap + 1]}", rows[gap - 1].endsWith("m-1000") && rows[gap + 1].endsWith("m-1171"))
        fillGaps(bridge)
        runCurrent()
        assertTrue(controller.uiState.value.rows.none { "history-gap" in it.key })
        assertEquals((1_200 downTo 901).map { "Line $it" }, client.texts())
    }

    @Test
    fun aSecondGapKeepsTheMarkOfTheFirst() = open { bridge, client ->
        loaded(bridge)
        val controller = ThreadFeedController(thread, client, backgroundScope)
        fun marks() = controller.uiState.value.rows.count { "history-gap" in it.key }
        refresh(bridge, page(1_171..1_200))
        refresh(bridge, page(1_371..1_400))
        runCurrent()
        assertEquals(2, marks())
        fillGaps(bridge)
        runCurrent()
        assertEquals(0, marks())
        assertEquals((1_400 downTo 901).map { "Line $it" }, client.texts())
    }

    @Test
    fun aReaderOfOldMessagesKeepsThemThroughAGapOfManyPages() = open { bridge, client ->
        loaded(bridge)
        older(client)
        bridge.answer(bridge.reads().last(), page(801..900))
        runCurrent()
        refresh(bridge, page(2_571..2_600))
        fillGaps(bridge)
        assertEquals("1570 lines are read", (2_600 downTo 801).map { "Line $it" }, client.texts())
    }

    @Test
    fun aGapThatIsNotWorthLoadingLeavesNoHole() = open { bridge, client ->
        loaded(bridge)
        older(client)
        bridge.answer(bridge.reads().last(), page(801..900))
        runCurrent()
        refresh(bridge, page(9_971..10_000))
        fillGaps(bridge)
        val seqs = client.now().items.mapNotNull { it.seq }
        assertEquals("One stretch without a hole", (10_000L downTo seqs.last()).toList(), seqs)
        assertTrue("Far enough to read on: ${seqs.last()}", seqs.last() <= 8_000L)
        assertTrue(client.now().hasMoreHistory)
        older(client)
        assertEquals("And the way up goes on from there", seqs.last(), bridge.reads().last().before())
    }

    @Test
    fun aReplyAndItsCopyOnTwoPagesShowOnce() = open { bridge, client ->
        copiesShowOnce(bridge, client)
    }

    @Test
    fun aProviderEchoKeepsTheUploaderAcrossPages() = open { bridge, client ->
        val body = "<remote_reports>\nReport 1 from thread \"Build\" on \"Studio\" [\"review\"]: progress\n> Checks\n</remote_reports>"
        fun message(id: String) = JSONObject().put("text", body).put("attachments", JSONArray().put(JSONObject().put("id", id).put("name", "$id.json")))
        val sources = listOf("user", "child")
        val echoes = sources.mapIndexed { i, id -> line(971 + i).put("item", message(id).put("type", "user_message").put("messageId", id).put("creationSource", "provider")) }
        val newest = page(echoes + (973..1_000).map(::line))
        bridge.answer(bridge.newestReads().single(), newest)
        runCurrent()
        val accepted = sources.mapIndexed { i, id -> message(id).put("seq", 969 + i).put("type", "input.accepted").put("inputId", id).put("from", JSONObject().put("kind", id)) }
        bridge.answer(bridge.reads().last(), page((901..968).map(::line) + accepted))
        runCurrent()
        fun checkAuthors() {
            val rows = sources.map { id -> client.now().items.single { it.id == id } }
            assertEquals(listOf(ThreadMessageKind.USER, ThreadMessageKind.SYSTEM), rows.map { it.kind })
            assertEquals(sources, rows.map { it.attachments.single().id })
        }
        checkAuthors()
        refresh(bridge, newest)
        checkAuthors()
    }

    @Test
    fun aSecondReplayDoesNotForgetTheFirstGap() = open { bridge, client ->
        loaded(bridge)
        fun replay(seqs: IntRange) {
            // Without a place to go on from, the computer sends the newest lines and does not say what it left out.
            client.runtime.frames.coverage.subscribes(thread, hasCursor = false)
            bridge.emitInboundFrame(HUB, "", JSONObject().put("type", "thread_event_batch").put("threadId", raw).put("lines", JSONArray(seqs.map(::line))).toString())
            runCurrent()
        }
        replay(1_301..1_310)
        replay(1_601..1_610)
        assertEquals("Both are marked", 2, client.now().gaps.size)
        fillGaps(bridge)
        assertEquals((1_610 downTo 901).map { "Line $it" }, client.texts())
        assertEquals(0, client.now().gaps.size)
    }

    @Test
    fun aLineThatIsTooLargeDoesNotHoldUpTheRestOfAGap() = open { bridge, client ->
        loaded(bridge)
        refresh(bridge, page(1_171..1_200))
        // A page always has its first line, so it is only too large when that line alone is.
        fillGaps(bridge) { read ->
            val newest = read.before().toInt() - 1
            if (newest == 1_100) null else page(maxOf(1_101.takeIf { newest > 1_100 } ?: 1, newest + 1 - read.limit())..newest)
        }
        val expected = (1_200 downTo 901).map { if (it == 1_100) "This message is too large to load here." else "Line $it" }
        assertEquals(expected, client.texts())
        assertEquals(0, client.now().gaps.size)
    }

    /** The newest page arrives each time, so a reload by itself would find the same gap and ask for it again without end. */
    @Test
    fun aGapThatCannotBeReadIsNotAskedForForever() = open { bridge, client ->
        loaded(bridge)
        val controller = ThreadFeedController(thread, client, backgroundScope)
        client.runtime.screenThreads[thread] = true
        refresh(bridge, page(1_171..1_200))
        val before = bridge.reads().size
        repeat(600) {
            for (read in bridge.reads().filter { it.requestId !in answered }) {
                if (read.before() > 1_000_000L) bridge.answer(read, page(1_171..1_200)) else bridge.refuse(read, "internal_error")
            }
            advanceTimeBy(1_000)
            runCurrent()
        }
        assertTrue("${bridge.reads().size - before} reads in ten minutes", bridge.reads().size - before <= 6)
        assertTrue("The row stays and says so", controller.uiState.value.rows.any { "history-gap" in it.key })
        assertEquals((1_200 downTo 1_171).map { "Line $it" }, client.texts().take(30))
    }

    @Test
    fun aLineTheComputerCannotReadDoesNotEndAGap() = open { bridge, client ->
        loaded(bridge)
        refresh(bridge, page(1_171..1_200))
        fillGaps(bridge) { read ->
            val newest = read.before().toInt() - 1
            if (newest == 1_100) """{"threadId":"$raw","hasMore":true,"lines":[]}"""
            else page(maxOf(1_101.takeIf { newest > 1_100 } ?: 1, newest + 1 - read.limit())..newest)
        }
        // The last page goes one line further than the gap.
        assertEquals("Everything but that one line", ((1_200 downTo 900) - 1_100).map { "Line $it" }, client.texts())
        assertEquals(0, client.now().gaps.size)
    }

    private fun TestScope.copiesShowOnce(bridge: FakeNativeClientBridge, client: LiveGoatCoreClient) {
        fun reply(seq: Int) = line(seq).put("runId", "run-1").apply { getJSONObject("item").put("text", "The answer") }
        fun copy(seq: Int) = JSONObject().put("seq", seq).put("type", "user.notified").put("at", AT).put("runId", "run-1").put("kind", "result").put("text", "The answer")
        bridge.answer(bridge.newestReads().single(), page(listOf(copy(971)) + (972..1_000).map(::line)))
        runCurrent()
        assertEquals("The answer", client.texts().last())
        bridge.answer(bridge.reads().last(), page((901..969).map(::line) + reply(970)))
        runCurrent()
        assertEquals("The older page brings the reply itself", 1, client.texts().count { it == "The answer" })
        assertEquals("m-970", client.now().items.single { it.body == "The answer" }.id)
        refresh(bridge, page(listOf(copy(971)) + (972..1_000).map(::line)))
        assertEquals("The newest page has the copy again", 1, client.texts().count { it == "The answer" })
    }

    @Test
    fun anOpenGroupOfToolCallsStaysOpenWhenAnOlderPageAddsToIt() = runTest(UnconfinedTestDispatcher()) {
        val flow = MutableStateFlow<ThreadDetailSnapshot?>(
            snapshot(more = true).copy(items = listOf(tool("t-4"), tool("t-3")), runBoundaries = listOf(ThreadRunBoundary("r1", 1_000L, null)), isStreaming = true),
        )
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String) = flow
            override suspend fun loadOlderThreadHistory(threadId: String) = CoreActionResult.Accepted
        }
        val controller = ThreadFeedController(key, client, backgroundScope)
        runCurrent()
        val group = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        controller.toggleWorkGroup(group.groupId)
        runCurrent()
        assertTrue(controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkGroup>().single().expanded)
        flow.update { it!!.copy(items = it.items + listOf(tool("t-2"), tool("t-1"))) }
        runCurrent()
        val grown = controller.uiState.value.rows.filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals(4, grown.activities.size)
        assertEquals("It is the same row", group.key, grown.key)
        assertTrue("It stays open", grown.expanded)
    }

    // ---- Harness ----

    private fun tool(id: String) = ThreadFeedItem(
        id, ThreadMessageKind.TOOL, "", "", "now", runId = "r1", createdAtEpochMs = 1_000L,
        toolCall = ToolCallPayload("command_execution", "ls", "Ran ls", "", ToolCallStatus.SUCCEEDED, "1s", itemType = "command_execution"),
    )

    private fun open(block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean): Pair<Long, String>? = null
                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean) = seq
            }
        }
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        client.observeThread(thread)
        block(bridge, client)
    }

    /** Lines 901 to 1000: the first page, the part behind it and the end of the replay. */
    private fun TestScope.loaded(bridge: FakeNativeClientBridge) {
        bridge.answer(bridge.newestReads().single(), page(971..1_000))
        runCurrent()
        bridge.answer(bridge.reads().last(), page(901..970))
        runCurrent()
        bridge.emitInboundFrame(HUB, "", """{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":1000}}""")
        runCurrent()
    }

    private fun TestScope.refresh(bridge: FakeNativeClientBridge, json: String) {
        bridge.emitChange(NativeClientChange(revision = ++revision, kind = NativeChangeKind.RESYNC_REQUESTED, environmentId = HUB, threadId = raw))
        runCurrent()
        bridge.answer(bridge.newestReads().last(), json)
        runCurrent()
    }

    /** Answers what is asked about the lines in between, until nothing is asked any more. Null stands for an answer that is too large. */
    private fun TestScope.fillGaps(
        bridge: FakeNativeClientBridge,
        answer: (FakeNativeClientBridge.SentRpc) -> String? = { read -> page(maxOf(1L, read.before() - read.limit()).toInt() until read.before().toInt()) },
    ) {
        repeat(80) {
            val read = bridge.reads().firstOrNull { it.requestId !in answered && it.before() < 1_000_000L } ?: return
            val json = answer(read)
            if (json != null) bridge.answer(read, json) else bridge.refuse(read, "payload_too_large")
            advanceTimeBy(if (json != null) 10 else 6_000)
            runCurrent()
        }
    }

    private fun TestScope.older(client: LiveGoatCoreClient): Job = backgroundScope.launch { client.loadOlderThreadHistory(thread) }.also { runCurrent() }

    private val answered = HashSet<String>()
    private fun LiveGoatCoreClient.now(): ThreadDetailSnapshot = requireNotNull(runtime.threadFlows.getValue(thread).value)
    private fun LiveGoatCoreClient.texts() = now().items.map { it.body }
    private fun FakeNativeClientBridge.SentRpc.before() = JSONObject(paramsJson).getLong("before")
    private fun FakeNativeClientBridge.SentRpc.limit() = JSONObject(paramsJson).getInt("limit")
    private fun FakeNativeClientBridge.reads() = sentRpcs.filter { it.method == "read_page" }
    private fun FakeNativeClientBridge.newestReads() = reads().filter { it.before() > 1_000_000 && it.limit() == 30 }
    private fun FakeNativeClientBridge.answer(request: FakeNativeClientBridge.SentRpc, json: String) {
        answered += request.requestId
        emitChange(NativeClientChange(
            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
            ok = true, resultJson = json, revision = ++revision,
        ))
    }

    private fun FakeNativeClientBridge.refuse(request: FakeNativeClientBridge.SentRpc, code: String) {
        answered += request.requestId
        emitChange(NativeClientChange(
            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
            ok = false, resultJson = null, errorCodeText = code, errorMessage = code, revision = ++revision,
        ))
    }

    private fun line(seq: Int) = JSONObject().put("seq", seq).put("type", "item.completed").put("at", AT)
        .put("item", JSONObject().put("id", "m-$seq").put("type", "assistant_message").put("status", "completed").put("text", "Line $seq"))
    private fun page(seqs: IntRange) = page(seqs.map(::line))
    private fun page(lines: List<JSONObject>) =
        JSONObject().put("threadId", raw).put("hasMore", lines.first().getInt("seq") > 1).put("lines", JSONArray(lines)).toString()

    private companion object {
        const val AT = "2026-12-20T09:00:00Z"
    }
}
