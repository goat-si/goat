package si.goat.mobile

import android.os.Looper
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.UriHandler
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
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
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.FeedSubagentFacts
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveTurnWriter
import si.goat.mobile.core.rpc.RPC_OUTCOME_UNKNOWN
import si.goat.mobile.core.storage.CutoverPairedMachineRecord
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.validatedHandoffSignInUrl
import si.goat.mobile.features.richcontent.MessageLinkHandler
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.richcontent.livehtml.openExternalHttpLink
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLink
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLinkKind
import si.goat.mobile.features.richcontent.markdown.RustMarkdownSpan
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlockNode
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.media.tryOpenExternalPdfUrl
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedSourceResolver
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.ThreadSubagentTranscriptSheet
import si.goat.mobile.features.threads.detail.ThreadWorkLocally
import si.goat.mobile.features.threads.detail.ThreadWorkLocallyJournal
import si.goat.mobile.features.threads.detail.ThreadWorkLocallyTexts
import si.goat.mobile.features.threads.newtask.NewTaskStartJournal
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Android Beta .25 lane A7: a person leaves a thread that works and comes back. The feed must show what the computer sends, not only a
 * timer and "Thinking". The names R1 to R19 are those of the audit in the devlog 2026-12-23-android-b25-a7-thinking-hang.md.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta25reentry"])
class Beta25ActiveTurnReentryTest : Beta22ThreadSteerSyncHarness() {
    private val raw = "thr-turn"
    private val thread = HostScopedThreadId.format(HUB, raw)
    private var revision = 5_000L

    @After
    fun forgetOverrides() {
        DirectFleetBoardUsageUniFfi.resetForTests()
        RustRichMarkdownBridge.resetForTests()
    }

    // ---- R1: a return subscribes at once ----

    @Test
    fun r1_aReturnSubscribesFromTheLastLineWithoutWaitingForThePage() = open { bridge, client ->
        loaded(bridge)
        client.runtime.clearActiveThreadPresence(HUB, raw)
        val before = bridge.subscriptions().size
        client.runtime.setActiveThreadPresence(HUB, raw)
        val again = bridge.subscriptions().drop(before)
        assertEquals("Subscribed before the page is answered", 1, again.size)
        assertTrue("From where it was: ${again.single().cursor}", "\"seq\":3" in again.single().cursor.orEmpty())
        val reads = bridge.newestReads()
        assertEquals("The page is refreshed beside it", 2, reads.size)
        bridge.answer(reads.last(), page(1..4))
        runCurrent()
        assertEquals("One subscription, also after the page", before + 1, bridge.subscriptions().size)
        assertEquals("Line 4", client.now().items.first().body)
    }

    @Test
    fun r1_aFirstOpenWaitsAtMostTwoSecondsForItsPage() = open { bridge, client ->
        advanceTimeBy(1_900)
        assertEquals("The small page comes first", 0, bridge.subscriptions().size)
        advanceTimeBy(200)
        assertEquals(1, bridge.subscriptions().size)
        // The replay reaches further back than the page and arrives before it.
        bridge.frame(batch((50..100).map(::line)))
        bridge.frame(caughtUp(100))
        assertEquals("Line 100", client.now().items.first().body)
        bridge.answer(bridge.newestReads().single(), page(71..100, hasMore = true))
        runCurrent()
        assertEquals("The page takes nothing away", (100 downTo 50).map { "Line $it" }, client.now().items.map { it.body })
        assertTrue(client.now().hasMoreHistory)
        assertEquals(1, bridge.subscriptions().size)
    }

    @Test
    fun r1_leavingDuringTheFirstLoadStillSubscribesToNothing() = open { bridge, client ->
        advanceTimeBy(500)
        client.runtime.clearActiveThreadPresence(HUB, raw)
        advanceTimeBy(5_000)
        assertEquals("Nobody looks at it", 0, bridge.subscriptions().size)
        client.runtime.setActiveThreadPresence(HUB, raw)
        assertEquals("The wait is over already", 1, bridge.subscriptions().size)
    }

    // ---- R2: the old page leaves late ----

    @Test
    fun r2_thePageThatSlidesOutDoesNotEndTheNewOne() = open { bridge, client ->
        val app = gate(client)
        val first = Any()
        val second = Any()
        app.enterThread(HUB, raw, first)
        loaded(bridge)
        app.enterThread(HUB, raw, second)
        app.leaveThread(HUB, raw, first)
        assertTrue("The new page still shows it", thread in client.runtime.subscribedThreads)
        assertEquals(raw, client.runtime.activeThreadIdsByEnv[HUB])
        app.leaveThread(HUB, raw, second)
        assertFalse("The last page left", thread in client.runtime.subscribedThreads)
        assertNull(client.runtime.activeThreadIdsByEnv[HUB])
    }

    @Test
    fun r2_theLateLeaveDoesNotTakeBackAThreadThatStillLoads() = open { bridge, client ->
        val first = Any()
        val second = Any()
        client.enterThread(HUB, raw, first)
        client.enterThread(HUB, raw, second)
        client.leaveThread(HUB, raw, first)
        bridge.answer(bridge.newestReads().single(), page(1..3))
        runCurrent()
        assertEquals(1, bridge.subscriptions().size)
    }

    @Test
    fun r2_aBotChatThatLeavesLateDoesNotEndAThreadPage() = open { bridge, client ->
        loaded(bridge)
        client.enterThread(HUB, raw, Any())
        client.clearActiveThreadPresence(HUB, raw)
        assertTrue("A page still shows it", thread in client.runtime.subscribedThreads)
    }

    // ---- R3, R4, R5: what the agent writes ----

    @Test
    fun r3_reasoningShowsWhileItIsWritten() = open { bridge, client ->
        running(bridge)
        assertEquals(listOf("Thinking"), client.rows().filterIsInstance<ThreadFeedRow.Thinking>().map { it.label })
        bridge.frame(append("rs-1", "**Reading** the ", 0, "reasoning_text"))
        bridge.frame(append("rs-1", "code", 16, "reasoning_text"))
        advanceTimeBy(LiveTurnWriter.ROW_WINDOW_MS + 1)
        val row = client.now().items.first()
        assertEquals("rs-1" to "r1", row.id to row.runId)
        assertTrue(row.isReasoning)
        assertEquals("**Reading** the code", row.toolCall?.outputPreview)
        assertEquals(ToolCallStatus.RUNNING, row.toolCall?.status)
        assertTrue("A live row takes the place of the placeholder", client.rows().none { it is ThreadFeedRow.Thinking })
        assertTrue(client.rows().any { it is ThreadFeedRow.WorkGroup && it.live })
        // Sent again as a whole, as after every new subscription.
        bridge.frame(append("rs-1", "Reading it all", 0, "reasoning_text", replace = true))
        advanceTimeBy(LiveTurnWriter.ROW_WINDOW_MS + 1)
        assertEquals("Reading it all", client.now().items.first().toolCall?.outputPreview)
        assertEquals("It is no answer", "", client.runtime.streamingDeltaFlows[thread]?.value.orEmpty())

        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"rs-1","type":"reasoning","text":"All of it"}"""))
        val done = client.now().items.single { it.id == "rs-1" }
        assertEquals("All of it" to ToolCallStatus.SUCCEEDED, done.toolCall?.outputPreview to done.toolCall?.status)
    }

    @Test
    fun r3_aSummaryThatEndsWithoutTextLeavesNoRow() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("rs-1", "Hm", 0, "reasoning_summary_text"))
        assertEquals("rs-1", client.now().items.first().id)
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"rs-1","type":"reasoning","text":""}"""))
        assertTrue(client.now().items.none { it.id == "rs-1" })
    }

    @Test
    fun r4_theAnswerShowsWhileItIsWritten() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hello", 0))
        bridge.frame(append("a-1", " there", 5))
        val row = client.rows().filterIsInstance<ThreadFeedRow.Message>().last().message.item
        assertEquals("a-1" to "r1", row.id to row.runId)
        assertTrue(row.isStreaming)
        // The words reach only the row that writes them. Bot Chat draws them itself and skips a row without any.
        assertEquals("", row.body)
        assertEquals("Hello there", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue("Nothing is only thinking any more", client.rows().none { it is ThreadFeedRow.Thinking })

        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Hello there."}"""))
        val done = client.now().items.filter { it.id == "a-1" }.single()
        assertEquals("Hello there." to false, done.body to done.isStreaming)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue("The turn goes on", client.now().isStreaming)
    }

    @Test
    fun r4_anUnfinishedAnswerGoesWithItsTurn() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("rs-1", "Hm", 0, "reasoning_text"))
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame(event(9, """"type":"run.finished","runId":"r1""""))
        assertTrue(client.now().items.none { it.id == "a-1" || it.id == "rs-1" })
        assertFalse(client.now().isStreaming)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
    }

    @Test
    fun r4_aLatePieceOfAFinishedAnswerChangesNothing() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hello", 0))
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Hello there."}"""))
        bridge.frame(append("a-1", " there", 5))
        bridge.nativeDelta("a-1", " there.", isFinal = false)
        assertEquals("Hello there.", client.now().items.single { it.id == "a-1" }.body)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
    }

    @Test
    fun r5_theEndOfOneAnswerLeavesTheNextOneAlone() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "First", 0))
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"First"}"""))
        bridge.frame(append("a-2", "Second", 0))
        bridge.nativeDelta("a-1", "First", isFinal = true)
        assertEquals("Second", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue("The turn goes on", client.now().isStreaming)
        assertTrue(client.now().items.single { it.id == "a-2" }.isStreaming)
    }

    @Test
    fun r5_twoAnswersAtOnceKeepTheirOwnWords() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "First", 0))
        bridge.frame(append("a-2", "Second", 0))
        assertEquals("Second", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertEquals("What was written stays readable", "First", client.now().items.single { it.id == "a-1" }.body)
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"First."}"""))
        assertEquals("Second", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertEquals(listOf("a-2", "a-1"), client.now().items.filter { it.kind == ThreadMessageKind.ASSISTANT && it.runId == "r1" }.map { it.id })
    }

    @Test
    fun r5_aMissingPieceOfReasoningIsAskedFor() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("rs-1", "One ", 0, "reasoning_text"))
        bridge.frame(append("rs-1", "three", 8, "reasoning_text"))
        assertEquals("Nothing is shown with a hole", "One ", client.now().items.first().toolCall?.outputPreview)
        val asked = bridge.sentRawTextFrames.map { JSONObject(it.second) }.filter { it.optString("type") == "resync_item" }
        assertEquals(listOf("rs-1"), asked.map { it.getString("itemId") })
    }

    @Test
    fun r5_aMessageOfThePersonEndsNoAnswer() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"u-1","type":"user_message","messageId":"u-1","text":"Also this","createdBy":"user","inputIntent":"steer"}"""))
        bridge.frame(append("a-1", "lo", 3))
        assertEquals("Hello", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue(client.now().items.single { it.id == "a-1" }.isStreaming)
    }

    @Test
    fun r5_anIdThatALaterTurnUsesAgainKeepsBothAnswers() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Long first answer", 0))
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Long first answer"}"""))
        bridge.frame(event(9, """"type":"run.finished","runId":"r1""""))
        bridge.frame(event(10, """"type":"run.started","runId":"r2","inputIds":[]"""))
        bridge.frame(append("a-1", "Second", 0))
        assertEquals("Nothing of it is taken for a repeat", "Second", client.runtime.streamingDeltaFlows.getValue(thread).value)
        val rows = client.now().items.filter { it.kind == ThreadMessageKind.ASSISTANT && it.runId != null }
        assertEquals(listOf("r2" to true, "r1" to false), rows.map { it.runId to it.isStreaming })
        assertEquals("Long first answer", rows.last().body)
        assertEquals("A list cannot hold one id twice", 2, rows.map { it.id }.distinct().size)
    }

    @Test
    fun r5_lateWordsDoNotWakeATurnThatEnded() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame(event(9, """"type":"run.finished","runId":"r1""""))
        bridge.nativeDelta("a-1", "lo", isFinal = false)
        bridge.frame(append("a-1", "lo", 3))
        bridge.frame(started("cmd-1"))
        assertFalse(client.now().isStreaming)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue(client.rows().none { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking })
    }

    // ---- R6, R8, R12, R17: does it still work? ----

    @Test
    fun r5_anEndThatArrivesBehindNewerLinesEndsTheLiveTextToo() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("rs-1", "Hm", 0, "reasoning_text"))
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame(event(9, """"type":"item.completed","runId":"r1","item":{"id":"a-0","type":"assistant_message","text":"Earlier"}"""))
        bridge.frame(event(8, """"type":"run.finished","runId":"r1""""))
        assertFalse(client.now().isStreaming)
        assertEquals("Bot Chat draws this text below the messages", "", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue(client.now().items.none { it.id == "a-1" || it.id == "rs-1" })
    }

    @Test
    fun r12_linesLeftOutOfAResumeEndTheToolsTheyFinish() = open { bridge, client ->
        running(bridge)
        bridge.frame(started("cmd-1"))
        bridge.frame(append("a-1", "Hel", 0))
        val done = """{"seq":6,"at":"2026-12-20T10:00:06Z","type":"item.completed","runId":"r1","item":{"id":"cmd-1","type":"command_execution","status":"completed","command":"sleep 9"}}"""
        val said = """{"seq":7,"at":"2026-12-20T10:00:07Z","type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Hello"}}"""
        bridge.frame("""{"type":"history_backfill","threadId":"$raw","reqId":"bf-1","hasMore":false,"lines":[$done,$said]}""")
        assertEquals(ToolCallStatus.SUCCEEDED, client.now().items.single { it.id == "cmd-1" }.toolCall?.status)
        assertEquals("Hello", client.now().items.single { it.id == "a-1" }.body)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue("The turn goes on", client.now().isStreaming)
    }

    @Test
    fun r6_aLostConnectionDoesNotEndTheTurn() = open { bridge, client ->
        loaded(bridge)
        bridge.frame(event(5, """"type":"run.started","runId":"r1","inputIds":[]"""))
        bridge.frame(started("cmd-1"))
        reconnect(bridge, client, epoch = 2)
        bridge.frame(batch(listOf("""{"seq":5,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T10:00:00Z"}""")))
        assertEquals("No end was invented", listOf(null), client.now().runBoundaries.map { it.finishedAtEpochMs })
        bridge.frame(caughtUp(5, """"card":{"threadId":"$raw","status":"running","activeRunId":"r1"}"""))
        bridge.frame(started("cmd-1"))
        assertTrue(client.now().isStreaming)
        assertTrue("The running command shows", client.rows().any { (it as? ThreadFeedRow.WorkRow)?.live == true })
    }

    @Test
    fun r6_whileOfflineTheTurnIsNotOver() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hel", 0))
        bridge.close(client)
        assertTrue(client.now().isOffline)
        assertTrue("Only its connection is gone", client.now().isStreaming)
        assertEquals("What was read stays", "Hel", client.runtime.streamingDeltaFlows.getValue(thread).value)
    }

    @Test
    fun r8_aResumeOfATurnThatEndedMeanwhileEndsItHere() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hel", 0))
        reconnect(bridge, client, epoch = 2)
        bridge.frame(caughtUp(7, """"card":{"threadId":"$raw","status":"idle"}"""))
        assertFalse(client.now().isStreaming)
        assertTrue(client.now().runBoundaries.none { it.finishedAtEpochMs == null })
        assertTrue(client.rows().none { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking })
        assertTrue("Nothing is written any more", client.now().items.none { it.isStreaming })
    }

    @Test
    fun r8_aFoldWithoutATurnEndsItToo() = open { bridge, client ->
        running(bridge)
        bridge.frame(caughtUp(7, """"fold":{"activeRunId":null}"""))
        assertTrue(client.now().runBoundaries.none { it.finishedAtEpochMs == null })
        assertTrue(client.rows().none { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking })
    }

    @Test
    fun r8_aRelayedCardThatNamesNoTurnProvesNothing() = open(peer = true) { bridge, client ->
        val far = HostScopedThreadId.format(PEER, raw)
        client.observeThread(far)
        val machine = """"machine":{"nodeId":"$PEER","name":"Peer"},"""
        bridge.answer(bridge.newestReads().last(), page(1..3))
        runCurrent()
        bridge.frame("""{"type":"thread_event",$machine"threadId":"$raw","line":{"seq":5,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T10:00:00Z"}}""")
        fun isOpen() = client.runtime.threadFlows.getValue(far).value!!.runBoundaries.any { it.finishedAtEpochMs == null }
        assertTrue(isOpen())
        bridge.frame("""{"type":"thread_caught_up",$machine"threadId":"$raw","cursor":{"epoch":"e","seq":5},"card":{"threadId":"$raw","status":"running"}}""")
        assertTrue("An older computer never names its turn", isOpen())
        bridge.frame("""{"type":"thread_caught_up",$machine"threadId":"$raw","cursor":{"epoch":"e","seq":5},"card":{"threadId":"$raw","status":"idle"}}""")
        assertFalse("Its status does say that nothing runs", isOpen())
    }

    @Test
    fun r8_anApprovalOnAnOlderComputerDoesNotEndItsTurn() = open(peer = true) { bridge, client ->
        val far = HostScopedThreadId.format(PEER, raw)
        client.observeThread(far)
        val machine = """"machine":{"nodeId":"$PEER","name":"Peer"}"""
        bridge.answer(bridge.newestReads().last(), page(1..3))
        runCurrent()
        bridge.frame("""{"type":"thread_event",$machine,"threadId":"$raw","line":{"seq":5,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T10:00:00Z"}}""")
        fun card(status: String, seq: Int) = bridge.frame(
            """{"type":"card_changed","subId":"c","card":{"id":"$raw","title":"T","status":"$status","appliedSeq":$seq,$machine,"updatedAt":"2026-12-20T10:00:0${seq}Z"}}""",
        )
        fun isOpen() = client.runtime.threadFlows.getValue(far).value!!.runBoundaries.any { it.finishedAtEpochMs == null }
        card("needs_you", 6)
        assertTrue("It waits for an answer, in its turn", isOpen())
        card("idle", 7)
        assertFalse(isOpen())
    }

    @Test
    fun r8_aReportOlderThanThePageDoesNotWakeTheThread() = open { bridge, client ->
        val end = """{"seq":6,"type":"run.finished","runId":"r1","at":"2026-12-20T10:01:00Z"}"""
        bridge.answer(bridge.newestReads().single(), page(1..3, tail = "$RUN_STARTED,$end"))
        runCurrent()
        // The live lines are still behind the page.
        bridge.frame(caughtUp(5, """"fold":{"activeRunId":"r1"}"""))
        bridge.frame(started("cmd-1"))
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame(batch(listOf(end)))
        assertFalse(client.now().isStreaming)
        assertTrue(client.rows().none { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking })
    }

    @Test
    fun r8_aReportOlderThanTheNewestLineDoesNotEndTheNextTurn() = open { bridge, client ->
        running(bridge)
        bridge.frame(event(6, """"type":"run.finished","runId":"r1""""))
        bridge.frame(event(8, """"type":"run.started","runId":"r2","inputIds":[]"""))
        bridge.frame(caughtUp(6, """"fold":{"activeRunId":null}"""))
        assertEquals("r2", client.now().runBoundaries.single { it.finishedAtEpochMs == null }.runId)
        assertTrue(client.now().isStreaming)
    }

    @Test
    fun r12_aLongTurnWorksAlsoWithoutItsStart() = open { bridge, client ->
        val tools = (101..130).joinToString {
            """{"seq":$it,"type":"item.completed","runId":"r1","at":"2026-12-20T10:00:00Z","item":{"id":"c-$it","type":"command_execution","status":"completed","command":"ls $it"}}"""
        }
        bridge.answer(bridge.newestReads().single(), """{"threadId":"$raw","hasMore":true,"lines":[$tools]}""")
        runCurrent()
        bridge.frame(caughtUp(130, """"fold":{"activeRunId":"r1"}"""))
        bridge.frame(started("cmd-1"))
        val rows = client.rows()
        assertTrue("Works, since when is not known", rows.any { it is ThreadFeedRow.Working && it.startedAt == null })
        assertTrue("The running command shows", rows.any { (it is ThreadFeedRow.WorkGroup && it.live) || (it is ThreadFeedRow.WorkRow && it.live) })
        // Its start comes later, with older lines.
        bridge.frame(batch(listOf("""{"seq":90,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T08:00:00Z"}""")))
        assertNotNull(client.now().runBoundaries.single { it.runId == "r1" }.startedAtEpochMs)
        assertNull(client.now().runBoundaries.single { it.runId == "r1" }.finishedAtEpochMs)
    }

    @Test
    fun r17_aLogWrittenAnewStopsEverything() = open { bridge, client ->
        running(bridge)
        bridge.frame(append("a-1", "Hel", 0))
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed","epoch":"e2"}""")
        assertFalse(client.now().isStreaming)
        assertEquals("", client.runtime.streamingDeltaFlows.getValue(thread).value)
        assertTrue(client.rows().none { it is ThreadFeedRow.Working || it is ThreadFeedRow.Thinking })
    }

    // ---- R15: a page beside the live messages ----

    @Test
    fun r15_aPageKeepsWhatRunsNow() = open { bridge, client ->
        bridge.answer(bridge.newestReads().single(), page(1..3, tail = RUN_STARTED))
        runCurrent()
        bridge.frame(started("cmd-1"))
        bridge.frame(append("a-1", "Hel", 0))
        reload(bridge, page(1..3, tail = RUN_STARTED))
        val ids = client.now().items.map { it.id }
        assertTrue("The running command stays: $ids", "cmd-1" in ids)
        assertTrue("The answer being written stays: $ids", "a-1" in ids)
        assertEquals("Hel", client.runtime.streamingDeltaFlows.getValue(thread).value)
    }

    @Test
    fun r15_aPageWithOlderOnesBehindItKeepsWhatRunsNowToo() = open { bridge, client ->
        bridge.answer(bridge.newestReads().single(), page(71..100, hasMore = true))
        runCurrent()
        bridge.answer(bridge.reads().last(), page(1..70))
        runCurrent()
        bridge.frame(event(101, RUN_STARTED_BODY))
        bridge.frame(started("cmd-1"))
        reload(bridge, page(72..101, hasMore = true))
        assertTrue("cmd-1" in client.now().items.map { it.id })
        assertTrue("Line 1" in client.now().items.map { it.body })
        assertTrue("The page did not hold the start", client.now().isStreaming)
    }

    @Test
    fun r15_anOlderPageDoesNotReopenATurnThatEnded() = open { bridge, client ->
        bridge.answer(bridge.newestReads().single(), page(1..3, tail = RUN_STARTED))
        runCurrent()
        bridge.emitChange(resync())
        bridge.frame(event(6, """"type":"item.completed","runId":"r1","item":{"id":"m-6","type":"assistant_message","text":"Done"}"""))
        bridge.frame(event(7, """"type":"run.finished","runId":"r1""""))
        bridge.answer(bridge.newestReads().last(), page(1..3, tail = RUN_STARTED))
        runCurrent()
        assertFalse(client.now().isStreaming)
        assertTrue(client.now().runBoundaries.none { it.finishedAtEpochMs == null })
        assertEquals("Done", client.now().items.first().body)
    }

    @Test
    fun r15_anOlderPageDoesNotEndATurnThatBegan() = open { bridge, client ->
        val ended = """$RUN_STARTED,{"seq":6,"type":"run.finished","runId":"r1","at":"2026-12-20T10:01:00Z"}"""
        bridge.answer(bridge.newestReads().single(), page(1..3, tail = ended))
        runCurrent()
        bridge.emitChange(resync())
        bridge.frame(event(7, """"type":"run.started","runId":"r2","inputIds":[]"""))
        bridge.answer(bridge.newestReads().last(), page(1..3, tail = ended))
        runCurrent()
        assertTrue(client.now().isStreaming)
        assertEquals(listOf("r2"), client.now().runBoundaries.filter { it.finishedAtEpochMs == null }.map { it.runId })
    }

    // ---- R9, R11, R16, R18: the connection ----

    @Test
    fun r8_theLateCardOfAnEarlierTurnDoesNotEndTheNextOne() = open { bridge, client ->
        running(bridge)
        bridge.frame(event(6, """"type":"run.finished","runId":"r1""""))
        bridge.frame(event(8, """"type":"run.started","runId":"r2","inputIds":[]"""))
        bridge.frame(append("a-2", "Hel", 0))
        fun idleCard(seq: Int) = bridge.frame(
            """{"type":"card_changed","subId":"c","card":{"id":"$raw","title":"T","status":"idle","appliedSeq":$seq,"updatedAt":"2026-12-20T10:00:06Z"}}""",
        )
        idleCard(6)
        assertEquals("r2", client.now().runBoundaries.single { it.finishedAtEpochMs == null }.runId)
        assertEquals("Hel", client.runtime.streamingDeltaFlows.getValue(thread).value)
        idleCard(8)
        assertTrue(client.now().runBoundaries.none { it.finishedAtEpochMs == null })
    }

    @Test
    fun r9_aChangeAfterAnAnswerIsTestedToo() = open { bridge, client ->
        loaded(bridge)
        bridge.answersLinkQuestions = false
        val socket = client.runtime.attachedSockets.getValue(HUB).socketId
        client.onNetworkAvailable()
        advanceTimeBy(200)
        bridge.frame("""{"type":"agent_cursor","threadId":"thr-other"}""")
        advanceTimeBy(2_800)
        client.onNetworkAvailable()
        advanceTimeBy(5_100)
        assertTrue("The answer came over the network before", bridge.closedSocketIds.any { it.first == socket })
    }

    @Test
    fun r9_aChangeBeforeTheAnswerIsTestedAfterIt() = open { bridge, client ->
        loaded(bridge)
        bridge.answersLinkQuestions = false
        val socket = client.runtime.attachedSockets.getValue(HUB).socketId
        client.onNetworkAvailable()
        advanceTimeBy(100)
        client.onNetworkAvailable()
        advanceTimeBy(100)
        val question = JSONObject(bridge.sentRawTextFrames.last { "subscribe_host_status" in it.second }.second).getString("subId")
        bridge.frame("""{"type":"host_status","subId":"$question"}""")
        advanceTimeBy(2_800)
        assertTrue("It answered once", bridge.closedSocketIds.none { it.first == socket })
        advanceTimeBy(5_100) // A second socket is on its way since the first change, and has eight seconds.
        assertTrue(bridge.closedSocketIds.any { it.first == socket })
    }

    @Test
    fun r9_anotherNetworkTestsAConnectionThatLooksFine() = open { bridge, client ->
        loaded(bridge)
        bridge.answersLinkQuestions = false
        val socket = client.runtime.attachedSockets.getValue(HUB).socketId
        client.onNetworkAvailable()
        runCurrent()
        val questions = bridge.sentRawTextFrames.filter { it.first == socket && "subscribe_host_status" in it.second }
        assertEquals("One question, without the app having been away", 1, questions.size)
        client.onNetworkAvailable()
        runCurrent()
        assertEquals("One at a time", 1, bridge.sentRawTextFrames.count { it.first == socket && "subscribe_host_status" in it.second })
        advanceTimeBy(5_100)
        assertTrue("A second socket is on its way", bridge.closedSocketIds.none { it.first == socket })
        advanceTimeBy(3_000)
        assertTrue("Silence ends it", bridge.closedSocketIds.any { it.first == socket })
    }

    @Test
    fun r9_aConnectionThatAnswersStays() = open { bridge, client ->
        loaded(bridge)
        val socket = client.runtime.attachedSockets.getValue(HUB).socketId
        client.onNetworkAvailable()
        advanceTimeBy(1_000)
        bridge.frame("""{"type":"agent_cursor","threadId":"thr-other"}""")
        advanceTimeBy(5_000)
        assertEquals(socket, client.runtime.attachedSockets[HUB]?.socketId)
        assertTrue(bridge.closedSocketIds.none { it.first == socket })
    }

    @Test
    fun r11_aComputerThatConnectsItselfGetsItsThreadBack() = open(peer = true, hosts = listOf(HUB, PEER)) { bridge, client ->
        val far = HostScopedThreadId.format(PEER, raw)
        backgroundScope.launch { client.observeThread(far).collect {} }
        runCurrent()
        bridge.answer(bridge.newestReads().last(), page(1..3))
        runCurrent()
        assertEquals("Through the hub", HUB, client.runtime.threadSubIdsByScopedId[far]?.first)
        bridge.close(client)
        assertFalse("That subscription went with the hub", far in client.runtime.subscribedThreads)
        val before = bridge.sentSubscriptions.size
        bridge.emitInboundFrame(PEER, "", """{"type":"phone_hello","environmentId":"$PEER","label":"Peer"}""")
        val socket = client.runtime.pendingSockets[PEER] ?: "sock-peer".also { client.runtime.pendingSockets[PEER] = it }
        bridge.emitChange(state(PEER, socket, connected = true, epoch = 3))
        runCurrent()
        bridge.newestReads().last().takeIf { it.environmentId == PEER }?.let { bridge.answer(it, page(1..3)) }
        runCurrent()
        val own = bridge.sentSubscriptions.drop(before).filter { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD }
        assertEquals("Asked for on its own connection", listOf(PEER), own.map { it.environmentId })
    }

    @Test
    fun r16_aSubscriptionThatEndedIsAskedForAgain() = open { bridge, client ->
        loaded(bridge)
        val before = bridge.subscriptions().size
        val sub = client.runtime.threadSubIdsByScopedId.getValue(thread).second
        bridge.frame("""{"type":"error","subId":"$sub","code":"store_error","message":"busy"}""")
        advanceTimeBy(1_100)
        assertEquals(before + 1, bridge.subscriptions().size)
        val next = client.runtime.threadSubIdsByScopedId.getValue(thread).second
        for (code in listOf("payload_too_large", "owner_stream_lagged")) {
            bridge.frame("""{"type":"error","subId":"$next","code":"$code","message":"one line"}""")
        }
        advanceTimeBy(40_000)
        assertEquals("Those leave the subscription open", before + 1, bridge.subscriptions().size)
    }

    @Test
    fun r16_aForkWhoseOriginIsTooLargeOpensWithoutIt() = open { bridge, client ->
        loaded(bridge)
        val before = bridge.subscriptions().size
        fun refuse() {
            val sub = client.runtime.threadSubIdsByScopedId.getValue(thread).second
            bridge.frame("""{"type":"error","subId":"$sub","code":"payload_too_large","message":"inherited history line exceeds frame limit"}""")
            runCurrent()
        }
        refuse()
        val again = bridge.subscriptions().drop(before)
        assertEquals(1, again.size)
        assertFalse(JSONObject(requireNotNull(again.single().paramsJson)).getBoolean("includeInherited"))
        refuse()
        advanceTimeBy(40_000)
        assertEquals("Only once", before + 1, bridge.subscriptions().size)
    }

    @Test
    fun r18_theThreadOnScreenIsStillThereAfterTheAppWasAway() = open(alerts = true) { bridge, client ->
        loaded(bridge)
        client.didEnterBackground()
        assertEquals("Away, the computer hears of no thread", emptyList<String>(), bridge.activeThreads())
        client.willEnterForeground()
        client.didBecomeActive()
        assertEquals(listOf(raw), bridge.activeThreads())
        assertEquals(raw, client.runtime.activeThreadIdsByEnv[HUB])
    }

    // ---- R19: the work of a provider's own agent ----

    @Test
    fun r19_theSheetOfAWorkingAgentKeepsReading() {
        FeedRowFactsStore.recordSubagent("b25-live-agent", FeedSubagentFacts("item-1", "r1", "Look", ""))
        var asked = 0
        var status by mutableStateOf(ThreadFeedSubagentStatus.RUNNING)
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    ThreadSubagentTranscriptSheet(
                        agent = ThreadFeedSubagent("b25-live-agent", "Explore", status, "", isProviderNative = true),
                        fetch = { _, _, _, onLoaded -> asked += 1; onLoaded(JSONObject("""{"turnItem":{"prompt":"Look"}}""")) },
                        onClose = {}, refreshMs = 40L,
                    )
                }
            }
            // Compose waits in real time here.
            val until = System.nanoTime() + 10_000_000_000L
            while (asked < 3 && System.nanoTime() < until) pause()
            assertTrue("It works, so there is more to read: $asked", asked >= 3)
            status = ThreadFeedSubagentStatus.COMPLETED
            repeat(5) { pause() }
            val settled = asked
            repeat(20) { pause() }
            assertEquals("Nothing more comes", settled, asked)
        } finally {
            controller.pause().stop().destroy()
            idleFor(300)
        }
    }

    private fun pause() {
        idleFor(100)
        java.util.concurrent.locks.LockSupport.parkNanos(10_000_000L)
    }

    private fun idleFor(ms: Long) = repeat((ms / 100).toInt()) {
        androidx.compose.runtime.snapshots.Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(100))
    }

    // ---- Links in a message ----

    @Test
    fun aMessageOpensNoLinkThatPairsOrApproves() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val token = "a".repeat(43)
        val refused = listOf(
            "goat2://pair?pen=$token", "goat2://PAIR/?pen=$token", "goat2://%70air?pen=$token", "goat2:pair?pen=$token", "goat2://connections/new", "goat2://settings/environment-new",
            "goat2://approve/req-1", "goat2://oauth/callback?code=1", "goat2://threads/env-1/t2/git-confirm", "goat2://decisions",
        )
        fun links(href: String) = inlineMarkdown("[open]($href)", colors, canOpenAppLink = { true }, canOpenThreadLink = { true })
            .let { text -> text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item } }

        fun check(renderer: String) {
            for (href in refused) assertEquals("$renderer: $href", emptyList<String>(), links(href))
            assertEquals("$renderer: a thread still opens", listOf("goat2://threads/env-1/t2"), links("goat2://threads/env-1/t2"))
        }
        check("Kotlin")
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { text, _ -> rustDocument(text.substringAfter('(').substringBeforeLast(')')) }
        check("Rust")
    }

    /** Android hands web links of goat.si and trygoat.ai back to this app, where they open the same pages. */
    @Test
    fun aMessageOpensNoWebLinkThatPairsHereEither() {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val refused = listOf(
            "https://goat.si/pair?pen=${"a".repeat(43)}", "HTTPS://GOAT.SI/pair", "http://goat.si/pair", "https://app.goat.si/connections/new",
            "https://trygoat.ai/settings/environment-new", "https://app.trygoat.ai/threads/env-1/t2/git-confirm?confirmAction=push",
        )
        val harmless = listOf("https://goat.si/threads/env-1/t2", "https://goat.si/blog", "https://example.com/pair")
        fun links(markdown: String) = inlineMarkdown(markdown, colors, canOpenAppLink = { true }, canOpenThreadLink = { true })
            .let { text -> text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item } }

        for (href in refused) for (markdown in listOf("[docs]($href)", "<$href>", "See $href now")) assertEquals(markdown, emptyList<String>(), links(markdown))
        for (href in harmless) for (markdown in listOf("[docs]($href)", "<$href>", "See $href now")) assertEquals(markdown, listOf(href), links(markdown))
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { text, _ -> rustDocument(text.substringAfter('(').substringBeforeLast(')'), blockedReason = null) }
        for (href in refused) assertEquals("Rust: $href", emptyList<String>(), links("[docs]($href)"))
        for (href in harmless) assertEquals("Rust: $href", listOf(href), links("[docs]($href)"))

        // A page, a picture or a card in the message has links of its own, which only meet the tap.
        val opened = ArrayList<String>()
        val browser = object : UriHandler { override fun openUri(uri: String) { opened += uri } }
        val taps = MessageLinkHandler(browser, scope = null, navigator = { null }, lookups = CoroutineScope(Dispatchers.Unconfined))
        (refused + harmless).forEach(taps::openUri)
        assertEquals(harmless, opened)
        val activities = shadowOf(app())
        for (href in refused) {
            assertTrue("Nobody else opens it: $href", RichContentWebLinks.open(app(), null, RichContentScope(PreviewGoatCoreClient(), HUB, raw, "Mac"), href))
            RichContentWebLinks.openBrowser(app(), href)
            openExternalHttpLink(app(), href)
            assertFalse("A PDF in the message: $href", tryOpenExternalPdfUrl(app(), href))
            assertFalse("The sign-in button in the thread: $href", ThreadRequestWireParser.isSafeHttpsUrl(href))
            assertNull("The sign-in button in the inbox: $href", validatedHandoffSignInUrl(href))
        }
        assertEquals(null, activities.nextStartedActivity)
        assertTrue(ThreadRequestWireParser.isSafeHttpsUrl("https://login.example.com/device"))
        RichContentWebLinks.openBrowser(app(), harmless.first())
        assertEquals(harmless.first(), activities.nextStartedActivity?.dataString)
        assertNull("The app itself refuses hidden letters", MainActivity.resolveIncomingDeepLinkUrl("https://goat.si/%70air"))
    }

    /** What Rust answers today: it refuses the whole goat2 scheme. */
    private fun rustDocument(href: String, blockedReason: String? = "UNSUPPORTED_SCHEME"): RustRichMarkdownDocument {
        val span = RustMarkdownSpan(0, 0, 0, 4)
        val text = RustRichMarkdownText(
            text = "open",
            runs = listOf(RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 0, linkIndex = 0, displayUtf16Start = 0, displayUtf16End = 4)),
            links = listOf(RustMarkdownLink(RustMarkdownLinkKind.INLINE, href, blockedReason = blockedReason)),
        )
        return RustRichMarkdownDocument(listOf(RustRichMarkdownBlock(1L, span, listOf(RustRichMarkdownBlockNode(null, 0, span, RustRichMarkdownNodeKind.Paragraph(text))))))
    }

    // ---- Work locally: a start whose answer got lost ----

    private val moving = HostScopedThreadId.format(env, rawThread)
    private var now = START_MS
    private val problems = mutableListOf<String>()
    private val texts = ThreadWorkLocallyTexts({ it }, "failed", "already started", "maybe started")

    /** A computer that takes a start and gives [answers], one for each. */
    private inner class Starts(private val base: HostClient, private vararg val answers: String?) : GoatCoreClient by base, ThreadsListClient by PreviewGoatCoreClient() {
        val ids = mutableListOf<String>()
        val sent = mutableListOf<String>()
        val savedWhenSent = mutableListOf<Boolean>()
        override val workspace = base.workspace
        override fun observeThread(threadId: String) = base.observeThread(threadId)
        override fun threadKey(environmentId: String, threadId: String) = base.threadKey(environmentId, threadId)
        override val threadsListMetadata = MutableStateFlow(mapOf(moving to ThreadListItemMetadata(moving, env, projectId = "p1", projectWorkspaceRoot = "/repo")))
        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            val journal = requireNotNull(kotlin.coroutines.coroutineContext[NewTaskStartJournal])
            val params = journal.saved ?: "request ${sent.size}"
            journal.onSend(params)
            savedWhenSent += app().getSharedPreferences("goat_work_locally", 0).contains(moving)
            ids += request.requestId
            sent += params
            return answers[ids.size - 1]?.let { CoreValueResult.Success(NewTaskStarted(env, it)) }
                ?: CoreValueResult.Failure("no answer", isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
        }
    }

    private fun app() = RuntimeEnvironment.getApplication()

    /** One tap on "Work locally", in an app that just started when [isRestarted]. */
    private fun TestScope.tap(client: Starts, isRestarted: Boolean = false): ThreadWorkLocally {
        if (isRestarted) ThreadWorkLocallyJournal.forgetForTests(andSaved = false)
        ThreadWorkLocallyJournal.attach(app())
        val local = ThreadWorkLocally(moving, client, backgroundScope, { problems += (it as CoreActionResult.Rejected).message }, { now }) { CoreActionResult.Accepted }
        local.start(java.nio.file.Files.createTempDirectory("b25").toFile(), texts) {}
        val until = System.nanoTime() + 10_000_000_000L
        while (local.isRunning.value && System.nanoTime() < until) java.util.concurrent.locks.LockSupport.parkNanos(5_000_000L)
        assertFalse("It did not finish", local.isRunning.value)
        return local
    }

    private fun workLocally(vararg answers: String?, block: suspend TestScope.(Starts) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        ThreadWorkLocallyJournal.attach(app())
        ThreadWorkLocallyJournal.forgetForTests(andSaved = true)
        try { block(Starts(HostClient(snapshot()), *answers)) } finally { ThreadWorkLocallyJournal.forgetForTests(andSaved = true) }
    }

    @Test
    fun aLostStartIsRepeatedWordForWordAfterARestart() = workLocally(null, "thr-new") { client ->
        tap(client)
        now += 24 * 60_000L
        tap(client, isRestarted = true)
        assertEquals("The computer starts nothing twice", 1, client.ids.distinct().size)
        assertEquals(listOf("request 0", "request 0"), client.sent)
        assertEquals("Saved before it left", listOf(true, true), client.savedWhenSent)
    }

    @Test
    fun aLostStartIsNotRepeatedOnceTheComputerForgotIt() = workLocally(null, "thr-new") { client ->
        tap(client)
        now += 25 * 60_000L + 1
        tap(client, isRestarted = true)
        assertEquals("Nothing left the phone", 1, client.sent.size)
        assertEquals("maybe started", problems.last())
        tap(client)
        assertEquals("The person looked and tapped again", 2, client.ids.distinct().size)
    }

    @Test
    fun aThreadThatWentOnElsewhereIsNotOfferedAgainAfterARestart() = workLocally("thr-new") { client ->
        tap(client)
        val local = tap(client, isRestarted = true)
        assertNull(local.waiting(snapshot()))
        assertEquals(1, client.sent.size)
    }

    // ---- Harness ----

    /** The real client over a scripted bridge, with the thread just opened. With [peer], the hub also lists another computer. */
    private fun open(
        peer: Boolean = false, hosts: List<String> = listOf(HUB), alerts: Boolean = false, block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient) -> Unit,
    ) = runTest(UnconfinedTestDispatcher()) {
        val secrets = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        CutoverPairedMachineStore(secrets).savePairedMachines(hosts.map { id ->
            CutoverPairedMachineRecord(
                environmentId = id, label = id, nodeId = "pen${id.filter(Char::isLetter)}".padEnd(26, 'a'), remoteNoisePubB64 = "a".repeat(43), deviceId = "dev-$id",
                relays = listOf("wss://relay.example.com"), direct = emptyList(), routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = null,
            )
        })
        val bridge = FakeNativeClientBridge()
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = secrets,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { START_MS + testScheduler.currentTime },
            alertContext = if (alerts) RuntimeEnvironment.getApplication() else null, // Presence is sent only by an app that shows alerts.
        )
        connect(bridge, epoch = 1)
        if (peer) {
            bridge.frame("""{"type":"fleet_summary","subId":"fleet","seq":1,"machines":[{"machine":{"nodeId":"$PEER","name":"Peer"},"state":"online"}]}""")
            runCurrent()
        }
        client.observeThread(thread)
        block(bridge, client)
    }

    private fun TestScope.gate(client: LiveGoatCoreClient) = CutoverGatedGoatCoreClient(
        PenChannel.DEV, MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData), { client }, backgroundScope, UnconfinedTestDispatcher(testScheduler),
    )

    /** Three messages, confirmed and up to date. */
    private fun TestScope.loaded(bridge: FakeNativeClientBridge) {
        bridge.answer(bridge.newestReads().single(), page(1..3))
        runCurrent()
        bridge.frame(caughtUp(3))
    }

    /** A turn that runs since line 5. */
    private fun TestScope.running(bridge: FakeNativeClientBridge) {
        loaded(bridge)
        bridge.frame(event(5, RUN_STARTED_BODY))
    }

    private fun TestScope.reload(bridge: FakeNativeClientBridge, answer: String) {
        bridge.emitChange(resync())
        runCurrent()
        bridge.answer(bridge.newestReads().last(), answer)
        runCurrent()
    }

    private fun resync() = NativeClientChange(revision = ++revision, kind = NativeChangeKind.RESYNC_REQUESTED, environmentId = HUB, threadId = raw)

    private fun state(id: String, socket: String, connected: Boolean, epoch: Long) = NativeClientChange(
        revision = ++revision, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = id, socketId = socket, attachmentEpoch = epoch,
        connected = connected, closeCode = if (connected) null else 1006,
    )

    private fun FakeNativeClientBridge.close(client: LiveGoatCoreClient) =
        emitChange(state(HUB, client.runtime.attachedSockets.getValue(HUB).socketId, connected = false, epoch = 1))

    private fun TestScope.reconnect(bridge: FakeNativeClientBridge, client: LiveGoatCoreClient, epoch: Long) {
        val dials = bridge.openedManagedSockets.size
        bridge.close(client)
        advanceTimeBy(61_000)
        assertTrue("The client dials again", bridge.openedManagedSockets.size > dials)
        connect(bridge, epoch)
        runCurrent()
    }

    private fun LiveGoatCoreClient.now(): ThreadDetailSnapshot = requireNotNull(runtime.threadFlows.getValue(thread).value)
    private fun LiveGoatCoreClient.rows() = ThreadFeedPresenter.rows(ThreadFeedSourceResolver.resolve(now()), ThreadFeedDisclosure())

    private fun FakeNativeClientBridge.reads() = sentRpcs.filter { it.method == "read_page" }
    private fun FakeNativeClientBridge.newestReads() = reads().filter { JSONObject(it.paramsJson).getLong("before") > 1_000_000 }
    private fun FakeNativeClientBridge.subscriptions() =
        sentSubscriptions.filter { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && raw in it.paramsJson.orEmpty() }
    private fun FakeNativeClientBridge.activeThreads(): List<String> {
        val ids = sentRawTextFrames.map { JSONObject(it.second) }.last { it.optString("type") == "set_client_presence" }.getJSONArray("activeThreadIds")
        return List(ids.length()) { ids.getString(it) }
    }
    private fun FakeNativeClientBridge.frame(json: String) = emitInboundFrame(HUB, "", json)
    private fun FakeNativeClientBridge.answer(request: FakeNativeClientBridge.SentRpc, json: String) = emitChange(NativeClientChange(
        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId, method = request.method,
        ok = true, resultJson = json, revision = ++revision,
    ))
    private fun FakeNativeClientBridge.nativeDelta(itemId: String, text: String, isFinal: Boolean) = emitChange(NativeClientChange(
        kind = NativeChangeKind.VISIBLE_THREAD_DELTA, environmentId = HUB, threadId = raw, itemId = itemId, text = text, isFinal = isFinal, revision = ++revision,
    ))

    private fun event(seq: Int, body: String) = """{"type":"thread_event","threadId":"$raw","line":{"seq":$seq,"at":"2026-12-20T10:00:0${seq % 10}Z",$body}}"""
    private fun batch(lines: List<String>) = """{"type":"thread_event_batch","threadId":"$raw","lines":[${lines.joinToString()}]}"""
    private fun caughtUp(seq: Int, more: String = "") =
        """{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":$seq}${if (more.isEmpty()) "" else ",$more"}}"""
    private fun started(id: String) =
        """{"type":"item_started","threadId":"$raw","item":{"id":"$id","runId":"r1","type":"command_execution","command":"sleep 9","startedAt":"2026-12-20T10:00:06Z"}}"""
    private fun append(id: String, text: String, offset: Int, kind: String? = null, replace: Boolean = false) = JSONObject()
        .put("type", "text_append").put("subId", "sub-1").put("threadId", raw).put("itemId", id).put("offset", offset).put("text", text)
        .apply { kind?.let { put("streamKind", it) }; if (replace) put("replace", true) }.toString()

    private fun line(seq: Int) =
        """{"seq":$seq,"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"m-$seq","type":"assistant_message","status":"completed","text":"Line $seq"}}"""

    private fun page(seqs: IntRange, hasMore: Boolean = false, tail: String = "") =
        """{"threadId":"$raw","hasMore":$hasMore,"lines":[${(seqs.map(::line) + listOf(tail).filter { it.isNotEmpty() }).joinToString()}]}"""

    private companion object {
        const val START_MS = 1_797_768_000_000L
        const val PEER = "env-peer"
        const val RUN_STARTED_BODY = """"type":"run.started","runId":"r1","inputIds":[]"""
        const val RUN_STARTED = """{"seq":5,"at":"2026-12-20T10:00:00Z",$RUN_STARTED_BODY}"""
    }
}
