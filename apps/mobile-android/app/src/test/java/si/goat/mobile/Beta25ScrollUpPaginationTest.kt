package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustReplayGap
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.InheritedHistoryStore
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.ThreadHistoryGap
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadOlderHistory
import si.goat.mobile.features.threads.detail.findMessageRow
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Android Beta .25 lane A10: scrolling up reaches the first message of a thread, or shows Retry. The names C1 to C9 are those of the
 * causes in the devlog 2026-12-23-android-b25-a10-scroll-up-pagination.md, which also says how each test was seen to fail.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta25scrollup"])
class Beta25ScrollUpPaginationTest : Beta22ThreadSteerSyncHarness() {
    private val raw = "thr-long"
    private val thread = HostScopedThreadId.format(HUB, raw)
    private val saved = HashMap<String, Pair<Long, String>>()
    private var revision = 5_000L

    @After
    fun forgetOverrides() {
        DirectFleetBoardUsageUniFfi.resetForTests()
        InheritedHistoryStore.clearForTests()
    }

    // ---- C1: a page that adds no row at the top ----

    @Test
    fun c1_pagesInsideAClosedFoldLeadOnToTheFirstMessage() {
        val pages = (1..7).map { page -> (1..3).map { tool("t-$page-$it") } } + listOf(listOf(message("first", ThreadMessageKind.USER, "First words")))
        val client = PagedClient(listOf(message("done", ThreadMessageKind.ASSISTANT, "All done"), tool("t-0")), pages)
        mounted(client) {
            idle()
            idle()
            assertEquals("Every page was asked for", pages.size, client.loads)
            assertNotNull("The start of the thread shows: ${shown()}", find("First words"))
        }
    }

    @Test
    fun c1_aThreadThatFillsTheScreenLoadsNothingByItself() {
        val rows = (1..60).map { message("m-$it", ThreadMessageKind.USER, "Message $it", run = null) }
        val client = PagedClient(rows, listOf(listOf(message("first", ThreadMessageKind.USER, "First words", run = null))))
        mounted(client) {
            idle()
            assertEquals("Nobody scrolled up", 0, client.loads)
        }
    }

    @Test
    fun c1_aLongFoldLoadsOnOnlyWhileSomebodyLooks() = runTest(UnconfinedTestDispatcher()) {
        val client = PagedClient(listOf(message("done", ThreadMessageKind.ASSISTANT, "All done"), tool("t-0")), (1..40).map { listOf(tool("t-$it")) })
        val controller = ThreadFeedController(key, client, backgroundScope)
        runCurrent()
        controller.loadOlderHistory()
        runCurrent()
        assertEquals("Eight pages without a row", 8 to ThreadOlderHistory.IDLE, client.loads to controller.uiState.value.olderHistory)
        controller.loadOlderHistory { client.loads < 20 }
        runCurrent()
        assertEquals("As long as the person stays", 20, client.loads)
    }

    @Test
    fun c1_aJumpToAMessageOutlastsASlowPage() = open { bridge, client ->
        loaded(bridge)
        val controller = ThreadFeedController(thread, client, backgroundScope)
        runCurrent()
        val row = backgroundScope.async { controller.findMessageRow("m-880") }
        busy(bridge, seconds = 80)
        assertTrue("80 seconds, and the page may still come", row.isActive)
        bridge.answer(bridge.reads().last(), page(876..900))
        runCurrent()
        assertEquals(120, row.await())
    }

    // ---- C2: two loads that meet ----

    @Test
    fun c2_aLoadThatMeetsTheBackgroundFillSharesItsFailure() = open { bridge, client ->
        bridge.answer(bridge.newestReads().single(), page(971..1_000))
        runCurrent()
        val fill = bridge.reads().last()
        assertEquals(971L, fill.before())
        val controller = ThreadFeedController(thread, client, backgroundScope)
        controller.loadOlderHistory()
        runCurrent()
        assertEquals("The page is still on its way", ThreadOlderHistory.LOADING, controller.uiState.value.olderHistory)
        assertEquals("It is asked for once", 2, bridge.reads().size)
        bridge.refuse(fill, "store_error")
        runCurrent()
        assertEquals("Retry is offered", ThreadOlderHistory.FAILED, controller.uiState.value.olderHistory)
        assertTrue(client.now().hasMoreHistory)
    }

    @Test
    fun c2_whoeverWaitsReadsWhenTheOtherOneIsCancelled() = open { bridge, client ->
        loaded(bridge)
        val first = older(client)
        val second = older(client)
        val reads = bridge.reads().size
        first.cancel()
        runCurrent()
        assertEquals("The page is asked for again", listOf(901L), bridge.reads().drop(reads).map { it.before() })
        bridge.answer(bridge.reads().last(), page(801..900))
        runCurrent()
        assertTrue(second.isCompleted)
        assertEquals("Line 801", client.texts().last())
    }

    // ---- C3: no place to read from yet ----

    @Test
    fun c3_scrollingUpOverASavedPageWaitsForTheFreshOne() {
        saved["$HUB:$raw"] = 1_000L to page(971..1_000)
        open { bridge, client ->
            older(client)
            assertTrue("There is more, whatever the phone knows by now", client.now().hasMoreHistory)
            bridge.answer(bridge.newestReads().single(), page(971..1_000))
            runCurrent()
            assertTrue("Then the older page is asked for", bridge.reads().any { it.before() == 971L })
        }
    }

    @Test
    fun c3_aReplayWithoutAPageIsAPlaceToReadFrom() = open { bridge, client ->
        advanceTimeBy(31_000)
        bridge.frame(batch(400..405))
        runCurrent()
        assertTrue("Lines 1 to 399 exist", client.now().hasMoreHistory)
        older(client)
        assertEquals("Only a page says which lines are there", 2, bridge.newestReads().size)
        bridge.answer(bridge.newestReads().last(), page(376..405))
        runCurrent()
        val read = bridge.reads().last()
        assertEquals(376L, read.before())
        bridge.answer(read, page(300..375))
        runCurrent()
        assertEquals((405 downTo 300).map { "Line $it" }, client.texts())
    }

    // ---- C4: pages without anything to show ----

    @Test
    fun c4_aPageWithoutAReadableLineIsNotTheEnd() = open { bridge, client ->
        loaded(bridge)
        older(client)
        bridge.answer(bridge.reads().last(), """{"threadId":"$raw","hasMore":true,"lines":[]}""")
        runCurrent()
        val next = bridge.reads().last()
        assertEquals("Only the line right before is known to be unreadable", 900L, next.before())
        bridge.answer(next, page(800..899))
        runCurrent()
        assertEquals("Line 800", client.texts().last())
        assertTrue(client.now().hasMoreHistory)
    }

    @Test
    fun c4_aPageOfBookkeepingLeadsOnToTheNext() = open { bridge, client ->
        loaded(bridge)
        val load = older(client)
        bridge.answer(bridge.reads().last(), """{"threadId":"$raw","hasMore":true,"lines":[${(801..900).joinToString { """{"seq":$it,"type":"goal.updated","at":"2026-12-20T09:00:00Z"}""" }}]}""")
        runCurrent()
        assertEquals("One scroll, one more page", 801L, bridge.reads().last().before())
        assertTrue("Still loading", load.isActive)
        bridge.answer(bridge.reads().last(), page(701..800))
        runCurrent()
        assertEquals("Line 701", client.texts().last())
    }

    // ---- C5: answers that are too large, late or lost ----

    @Test
    fun c5_aPageThatIsTooLargeIsAskedForInSmallerParts() = open { bridge, client ->
        loaded(bridge)
        older(client)
        val limits = mutableListOf<Int>()
        repeat(2) {
            limits += bridge.reads().last().limit()
            assertEquals(901L, bridge.reads().last().before())
            bridge.refuse(bridge.reads().last(), "payload_too_large")
            runCurrent()
        }
        assertEquals(listOf(100, 1), limits)
        val next = bridge.reads().last()
        assertEquals("One line no phone can get does not end the history", 900L, next.before())
        bridge.answer(next, page(800..899))
        runCurrent()
        assertEquals("Line 800", client.texts().last())
        val gap = client.now().items.single { it.seq == 900L }
        assertEquals("The place of the line is marked", ThreadMessageKind.SYSTEM, gap.kind)
    }

    @Test
    fun c5_aPageThatDoesNotArriveIsAskedForInSmallerParts() = open { bridge, client ->
        loaded(bridge)
        val load = older(client)
        assertEquals(100, bridge.reads().last().limit())
        advanceTimeBy(31_000)
        val smaller = bridge.reads().last()
        assertEquals(901L to 25, smaller.before() to smaller.limit())
        assertTrue(load.isActive)
        bridge.answer(smaller, page(876..900))
        runCurrent()
        assertEquals("Line 876", client.texts().last())
        older(client)
        val next = bridge.reads().last()
        assertEquals("It came quickly, so a little more", 876L to 50, next.before() to next.limit())
        advanceTimeBy(20_000)
        bridge.answer(next, page(826..875))
        runCurrent()
        older(client)
        assertEquals("It came slowly, so not more than that", 50, bridge.reads().last().limit())
    }

    @Test
    fun c5_aConnectionReplacedDuringTheReadIsAskedAtOnce() = open { bridge, client ->
        loaded(bridge)
        older(client)
        val before = bridge.reads().size
        client.runtime.pendingSockets[HUB] = "sock-second"
        bridge.emitChange(NativeClientChange(
            revision = ++revision, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = "sock-second", attachmentEpoch = 9, connected = true,
        ))
        advanceTimeBy(2_000)
        val again = bridge.reads().drop(before).filter { it.before() == 901L }
        assertEquals("Asked again over the new connection", 1, again.size)
        bridge.answer(again.single(), page(801..900))
        runCurrent()
        assertEquals("Line 801", client.texts().last())
    }

    @Test
    fun c5_aFailedLoadStartsAgainWhenTheConnectionIsBack() = runTest(UnconfinedTestDispatcher()) {
        val flow = MutableStateFlow<ThreadDetailSnapshot?>(snapshot(more = true))
        val base = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String) = flow
            override suspend fun loadOlderThreadHistory(threadId: String) = CoreActionResult.Unavailable("no connection")
        }
        val controller = ThreadFeedController(key, client, backgroundScope)
        controller.loadOlderHistory()
        runCurrent()
        assertEquals(ThreadOlderHistory.FAILED, controller.uiState.value.olderHistory)
        flow.update { it!!.copy(isOffline = true) }
        runCurrent()
        assertEquals("Retry stays while there is no connection", ThreadOlderHistory.FAILED, controller.uiState.value.olderHistory)
        flow.update { it!!.copy(isOffline = false) }
        runCurrent()
        assertEquals("The list may ask again", ThreadOlderHistory.IDLE, controller.uiState.value.olderHistory)
    }

    @Test
    fun c5_aLoadThatChangesNothingOffersRetry() = runTest(UnconfinedTestDispatcher()) {
        val controller = ThreadFeedController(key, HostClient(thread = snapshot(more = true)), backgroundScope)
        controller.loadOlderHistory()
        advanceTimeBy(5_000)
        assertEquals("No spinner without an end", ThreadOlderHistory.FAILED, controller.uiState.value.olderHistory)
    }

    // ---- C6: the conversation a fork inherited ----

    @Test
    fun c6_anInheritedPartMayTakeAsLongAsAnyPage() = open { bridge, client ->
        val controller = fork(bridge, client)
        controller.loadOlderHistory()
        runCurrent()
        val read = bridge.reads().last()
        assertEquals(40, JSONObject(read.paramsJson).getJSONObject("inheritedCursor").getInt("through"))
        advanceTimeBy(20_000)
        assertEquals("20 seconds are not a failure", ThreadOlderHistory.LOADING, controller.uiState.value.olderHistory)
        bridge.answer(read, """{"threadId":"$raw","lines":[],"hasMore":false,"inheritedHistory":${inherited(39..40)}}""")
        runCurrent()
        assertEquals(listOf("old-39", "old-40", "old-41", "old-42"), InheritedHistoryStore.of(thread)!!.items.map { it.id }.reversed())
        assertFalse(controller.uiState.value.hasMoreHistory)
    }

    @Test
    fun c6_anInheritedPartThatDoesNotMoveOnOffersRetry() = open { bridge, client ->
        val controller = fork(bridge, client)
        controller.loadOlderHistory()
        repeat(12) {
            runCurrent()
            val read = bridge.reads().last()
            bridge.answer(read, """{"threadId":"$raw","lines":[],"hasMore":true,"inheritedHistory":{"status":"resolved","segments":[],"nextCursor":{"through":40}}}""")
            advanceTimeBy(3_000)
        }
        assertEquals("The same place again and again", ThreadOlderHistory.FAILED, controller.uiState.value.olderHistory)
    }

    // ---- C7: a refresh must not throw away what was loaded ----

    @Test
    fun c7_aPageThatArrivesBeforeTheReplayKeepsTheLoadedRows() = open { bridge, client ->
        loaded(bridge)
        client.runtime.clearActiveThreadPresence(HUB, raw)
        client.runtime.setActiveThreadPresence(HUB, raw)
        bridge.answer(bridge.newestReads().last(), page(1_071..1_100))
        runCurrent()
        assertEquals("What was read stays", "Line 901", client.texts().last())
        bridge.frame(batch(1_001..1_070))
        bridge.frame(caughtUp(1_100))
        runCurrent()
        assertEquals("And nothing is missing", (1_100 downTo 901).map { "Line $it" }, client.texts())
        older(client)
        assertEquals("Reading goes on where it was", 901L, bridge.reads().last().before())
    }

    @Test
    fun c7_whatAFailedReplayLeftOutIsReadAsPages() = open { bridge, client ->
        loaded(bridge)
        client.runtime.clearActiveThreadPresence(HUB, raw)
        client.runtime.setActiveThreadPresence(HUB, raw)
        bridge.answer(bridge.newestReads().last(), page(1_071..1_100))
        runCurrent()
        val reads = bridge.reads().size
        val subscription = client.runtime.threadSubIdsByScopedId.getValue(thread).second
        bridge.frame("""{"type":"error","subId":"$subscription","code":"store_error","message":"disk"}""")
        runCurrent()
        val missing = bridge.reads().drop(reads).first { it.before() < 1_000_000 }
        assertEquals("Nobody else brings lines 1001 to 1070", 1_071L, missing.before())
        bridge.answer(missing, page(871..1_070))
        runCurrent()
        assertEquals((1_100 downTo 871).map { "Line $it" }, client.texts())
    }

    @Test
    fun c7_aGapThatWasGivenUpIsAskedForAgain() = open { bridge, client ->
        loaded(bridge)
        // The Rust session owns the gap: lines 100 to 400 never came, because there was no connection for a while.
        val session = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RustThreadSessionBinding::class.java)) { _, method, args ->
            when (method.name) {
                "replayGapState", "applyThreadCaughtUpJson" -> RustThreadBackfillState(HUB, raw, "e", 1_000L, RustReplayGap(100L, 400L, 301L, "e", 1_000L), null, null, true)
                "beginHistoryBackfill" -> RustHistoryBackfillCommand(
                    args[2] as String, raw, null, 100L, 401L, args[4] as Int, null, "{\"type\":\"history_backfill\",\"reqId\":\"" + args[2] + "\"}",
                )
                "openThreadSession", "closeThreadSession", "failHistoryBackfill", "clearReplayGap" -> true
                else -> null
            }
        } as RustThreadSessionBinding
        client.runtime.frames.setThreadSessionForTests(session)
        assertEquals(0, bridge.sentRawTextFrames.count { "history_backfill" in it.second })
        older(client)
        assertEquals(1, bridge.sentRawTextFrames.count { "history_backfill" in it.second })
    }

    @Test
    fun c7_aGapNobodyFillsIsReadAsPages() = open { bridge, client ->
        val gap = Gap(bridge, client)
        val reads = bridge.reads().size
        busy(bridge, seconds = 70)
        assertEquals("After one that did not come, smaller parts", listOf(null, 131_072, 131_072), gap.asked)
        val first = bridge.reads().drop(reads).first()
        assertEquals("The parts never came, the pages have the lines too", 1_251L to 200, first.before() to first.limit())
        busy(bridge, seconds = 65)
        assertEquals("And smaller pages when one does not come", 1_251L to 25, bridge.reads().last().before() to bridge.reads().last().limit())
        while (bridge.reads().last().before() > 1_001) {
            val read = bridge.reads().last()
            bridge.answer(read, page((read.before() - read.limit()).toInt() until read.before().toInt()))
            runCurrent()
            if (bridge.reads().last() === read) break
        }
        assertEquals("Nothing is missing", (1_300 downTo 901).map { "Line $it" }, client.texts().take(400))
    }

    @Test
    fun c7_aNewestPageAfterAGapKeepsTheRowsAboveIt() = open { bridge, client ->
        Gap(bridge, client)
        bridge.emitChange(NativeClientChange(revision = ++revision, kind = NativeChangeKind.RESYNC_REQUESTED, environmentId = HUB, threadId = raw))
        runCurrent()
        bridge.answer(bridge.newestReads().last(), page(1_871..1_900))
        busy(bridge, seconds = 70)
        val shown = (1_900 downTo 1_871) + (1_300 downTo 1_251) + (1_000 downTo 901)
        assertEquals("What was loaded stays (iOS ThreadHistoryGap)", shown.map { "Line $it" }, client.texts())
        assertEquals("Both places are marked", 2, client.now().gaps.size)
        assertEquals("Older pages go on above them", 901L, client.now().oldestSeq)
    }

    // ---- C8: an older page that comes after a newer window ----

    @Test
    fun c8_anOlderPageStillBelongsAboveTheRowsItWasAskedFor() = open { bridge, client ->
        loaded(bridge)
        older(client)
        val late = bridge.reads().last()
        bridge.emitChange(NativeClientChange(revision = ++revision, kind = NativeChangeKind.RESYNC_REQUESTED, environmentId = HUB, threadId = raw))
        runCurrent()
        bridge.answer(bridge.newestReads().last(), page(1_971..2_000))
        runCurrent()
        bridge.answer(late, page(801..900))
        runCurrent()
        assertEquals("Both stay", ((2_000 downTo 1_971) + (1_000 downTo 801)).map { "Line $it" }, client.texts())
        assertEquals("What is missing in between is marked", listOf(ThreadHistoryGap(1_000L, 1_971L)), client.now().gaps)
        assertEquals("And asked for", 1, bridge.reads().count { it.before() == 1_971L })
    }

    // ---- C9: a log that starts over ----

    @Test
    fun c9_afterAResetTheOlderPagesOfTheNewLogCanBeRead() = open { bridge, client ->
        bridge.answer(bridge.newestReads().single(), page(1..3, hasMore = false))
        runCurrent()
        bridge.frame(caughtUp(3))
        assertFalse(client.now().hasMoreHistory)
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"too_far_behind"}""")
        bridge.frame(batch(400..405))
        bridge.frame(caughtUp(405))
        runCurrent()
        assertTrue("The new window starts at line 400", client.now().hasMoreHistory)
        older(client)
        bridge.answer(bridge.newestReads().last(), page(376..405))
        runCurrent()
        assertEquals(376L, bridge.reads().last().before())
    }

    @Test
    fun c9_aPageOfTheOldLogThatArrivesAfterTheResetIsDropped() = open { bridge, client ->
        loaded(bridge)
        older(client)
        val oldOlder = bridge.reads().last()
        bridge.emitChange(NativeClientChange(revision = ++revision, kind = NativeChangeKind.RESYNC_REQUESTED, environmentId = HUB, threadId = raw))
        runCurrent()
        val oldNewest = bridge.newestReads().last()
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed"}""")
        bridge.frame(batch(5..8))
        bridge.answer(oldOlder, page(801..900))
        bridge.answer(oldNewest, page(971..1_000))
        runCurrent()
        assertEquals("Only the new log", (8 downTo 5).map { "Line $it" }, client.texts())
        client.runtime.threadFlows.getValue(thread).update { it!!.copy(items = emptyList()) }
        assertTrue("The phone's copy of the old log stays away", !client.runtime.outboxSync.showSavedPage(HostScopedThreadId.parse(thread), HUB))
    }

    @Test
    fun c9_aReplayWithAJumpBeginsAfterTheJump() = open { bridge, client ->
        advanceTimeBy(31_000)
        // A branched thread sends the line that created it, and then only the newest ones.
        bridge.frame(batch(1..1))
        bridge.frame(batch(400..405))
        bridge.frame(caughtUp(405))
        runCurrent()
        assertTrue("Lines 2 to 399 exist", client.now().hasMoreHistory)
        older(client)
        bridge.answer(bridge.newestReads().last(), page(376..405))
        runCurrent()
        assertEquals(376L, bridge.reads().last().before())
        bridge.answer(bridge.reads().last(), page(300..375))
        runCurrent()
        assertEquals((405 downTo 300).map { "Line $it" }, client.texts())
        assertTrue(client.now().hasMoreHistory)
    }

    // ---- Through the app's own copy of the thread ----

    @Test
    fun theWholeWayUpThroughTheAppsClient() = open { bridge, client ->
        val app = CutoverGatedGoatCoreClient(
            PenChannel.DEV, MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData), { client }, backgroundScope, StandardTestDispatcher(testScheduler), // Its copy of the thread follows a moment later.
        )
        loaded(bridge)
        val controller = ThreadFeedController(thread, app, backgroundScope)
        runCurrent()
        var oldest = 901
        while (oldest > 1) {
            controller.loadOlderHistory()
            runCurrent()
            val read = bridge.reads().last()
            assertEquals(oldest.toLong(), read.before())
            oldest = maxOf(1, oldest - read.limit())
            bridge.answer(read, page(oldest until read.before().toInt()))
            runCurrent()
            assertEquals(ThreadOlderHistory.IDLE, controller.uiState.value.olderHistory)
        }
        assertEquals((1_000 downTo 1).map { "Line $it" }, client.texts())
        assertFalse(controller.uiState.value.hasMoreHistory)
    }

    // ---- Harness ----

    /** A thread whose older pages are lists of rows, newest first. */
    private inner class PagedClient(
        newest: List<ThreadFeedItem>, private val pages: List<List<ThreadFeedItem>>, private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        var loads = 0
        private val flow = MutableStateFlow<ThreadDetailSnapshot?>(snapshot(more = true).copy(
            items = newest, runBoundaries = listOf(ThreadRunBoundary("r1", 1_000L, 224_000L)),
        ))

        override fun threadKey(environmentId: String, threadId: String) = HostScopedThreadId.format(environmentId, threadId)
        override fun observeThread(threadId: String) = flow
        override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
            val page = pages.getOrNull(loads++) ?: return CoreActionResult.Accepted
            flow.update { it!!.copy(items = it.items + page, hasMoreHistory = loads < pages.size) }
            return CoreActionResult.Accepted
        }
    }

    private fun message(id: String, kind: ThreadMessageKind, text: String, run: String? = "r1") =
        ThreadFeedItem(id, kind, "", text, "now", runId = run, createdAtEpochMs = 1_000L)

    private fun tool(id: String) = ThreadFeedItem(
        id, ThreadMessageKind.TOOL, "", "", "now", runId = "r1", createdAtEpochMs = 1_000L,
        toolCall = ToolCallPayload("command_execution", "ls", "Ran ls", "", ToolCallStatus.SUCCEEDED, "1s", itemType = "command_execution"),
    )

    /** The real client over a scripted bridge, with the thread just opened. The clock is the test's own. */
    private fun open(block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean) = saved["$environmentId:$threadId"]
                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean): Long {
                    saved["$environmentId:$threadId"] = seq to rawPageJson
                    return seq
                }
            }
        }
        val secrets = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        CutoverPairedMachineStore(secrets).savePairedMachines(listOf(CutoverPairedMachineRecord(
            environmentId = HUB, label = "Mac Studio", nodeId = "pennode".padEnd(26, 'a'), remoteNoisePubB64 = "a".repeat(43), deviceId = "dev-hub",
            relays = listOf("wss://relay.example.com"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = null,
        )))
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = secrets,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 1_797_768_000_000L + testScheduler.currentTime },
        )
        connect(bridge, epoch = 1)
        client.observeThread(thread)
        block(bridge, client)
    }

    /** A return after a long time: rows 901 to 1000 and 1251 to 1300 show, and nobody answers when the lines in between are asked for. */
    private inner class Gap(bridge: FakeNativeClientBridge, client: LiveGoatCoreClient, var isOpen: Boolean = false) {
        val asked = mutableListOf<Int?>()

        init {
            bridge.answer(bridge.newestReads().single(), page(971..1_000))
            bridge.answer(bridge.reads().last(), page(901..970))
            bridge.frame(caughtUp(1_000))
            val session = java.lang.reflect.Proxy.newProxyInstance(javaClass.classLoader, arrayOf(RustThreadSessionBinding::class.java)) { _, method, args ->
                when (method.name) {
                    "replayGapState", "applyThreadCaughtUpJson" ->
                        RustThreadBackfillState(HUB, raw, "e", 1_300L, if (isOpen) RustReplayGap(1_001L, 1_250L, 250L, "e", 1_300L) else null, null, null, isOpen)
                    "beginHistoryBackfill" -> {
                        asked += args[5] as Int?
                        RustHistoryBackfillCommand(args[2] as String, raw, null, 1_001L, 1_251L, args[4] as Int, args[5] as Int?, "{\"type\":\"history_backfill\"}")
                    }
                    "clearReplayGap" -> true.also { isOpen = false }
                    "openThreadSession", "closeThreadSession", "failHistoryBackfill" -> true
                    else -> null
                }
            } as RustThreadSessionBinding
            client.runtime.frames.setThreadSessionForTests(session)
            client.runtime.clearActiveThreadPresence(HUB, raw)
            client.runtime.setActiveThreadPresence(HUB, raw)
            bridge.answer(bridge.newestReads().last(), page(1_271..1_300))
            isOpen = true
            bridge.frame(batch(1_251..1_300))
            bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":1300},"replayGap":{"fromSeq":1001,"toSeq":1250}}""")
        }
    }

    /** Lines 901 to 1000: the first page, the part behind it and the end of the replay. */
    private fun TestScope.loaded(bridge: FakeNativeClientBridge) {
        bridge.answer(bridge.newestReads().single(), page(971..1_000))
        runCurrent()
        bridge.answer(bridge.reads().last(), page(901..970))
        runCurrent()
        bridge.frame(caughtUp(1_000))
        runCurrent()
    }

    /** Something else arrives all the time. */
    private fun TestScope.busy(bridge: FakeNativeClientBridge, seconds: Int) = repeat(seconds / 5) {
        advanceTimeBy(5_000)
        bridge.frame("""{"type":"agent_cursor","threadId":"thr-other"}""")
    }

    private fun TestScope.older(client: LiveGoatCoreClient): Job = backgroundScope.launch { client.loadOlderThreadHistory(thread) }.also { runCurrent() }

    /** A fork whose own log is complete, with two inherited messages and more before them. */
    private fun TestScope.fork(bridge: FakeNativeClientBridge, client: LiveGoatCoreClient): ThreadFeedController {
        bridge.answer(bridge.newestReads().single(), page(1..3, hasMore = false))
        runCurrent()
        bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":3},"inheritedHistory":${inherited(41..42, ""","nextCursor":{"through":40}""")}}""")
        return ThreadFeedController(thread, client, backgroundScope).also { runCurrent() }
    }

    private fun inherited(seqs: IntRange, more: String = "") =
        """{"status":"resolved","segments":[{"threadId":"thr-source","epoch":"e","through":42,"contextLines":[],"lines":[${seqs.joinToString { """{"seq":$it,"type":"item.completed","at":"2026-12-20T08:00:00Z","item":{"id":"old-$it","type":"assistant_message","status":"completed","text":"Old $it"}}""" }}]}]$more}"""

    private fun LiveGoatCoreClient.now(): ThreadDetailSnapshot = requireNotNull(runtime.threadFlows.getValue(thread).value)
    private fun LiveGoatCoreClient.texts() = now().items.map { it.body }

    private fun FakeNativeClientBridge.SentRpc.before() = JSONObject(paramsJson).getLong("before")
    private fun FakeNativeClientBridge.SentRpc.limit() = JSONObject(paramsJson).getInt("limit")
    private fun FakeNativeClientBridge.reads() = sentRpcs.filter { it.method == "read_page" }
    private fun FakeNativeClientBridge.newestReads() = reads().filter { it.before() > 1_000_000 && it.limit() == 30 }
    private fun FakeNativeClientBridge.frame(json: String) = emitInboundFrame(HUB, "", json)
    private fun FakeNativeClientBridge.answer(request: FakeNativeClientBridge.SentRpc, json: String) = emitChange(NativeClientChange(
        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
        ok = true, resultJson = json, revision = ++revision,
    ))
    private fun FakeNativeClientBridge.refuse(request: FakeNativeClientBridge.SentRpc, code: String) = emitChange(NativeClientChange(
        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
        ok = false, errorCodeText = code, errorMessage = code, revision = ++revision,
    ))

    private fun batch(seqs: IntRange) = """{"type":"thread_event_batch","threadId":"$raw","lines":[${seqs.joinToString { line(it) }}]}"""
    private fun caughtUp(seq: Int) = """{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":$seq}}"""
    private fun line(seq: Int) =
        """{"seq":$seq,"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"m-$seq","type":"assistant_message","status":"completed","text":"Line $seq"}}"""

    private fun page(seqs: IntRange, hasMore: Boolean = seqs.first > 1) = """{"threadId":"$raw","hasMore":$hasMore,"lines":[${seqs.joinToString { line(it) }}]}"""
}
