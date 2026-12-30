package si.goat.mobile

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.ThreadRunState
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLivePhase
import si.goat.mobile.features.bots.chat.GoatBotLiveStatus
import si.goat.mobile.features.bots.chat.GoatBotLiveStatusResolver
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/**
 * Android Beta .25 lane A8: a bot chat that is opened, refreshed or used while its turn runs. The real client, service and view model
 * run against a scripted computer that answers a request only when the test says so.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta25BotActiveTurnReentryTest {
    private val savedPages = HashMap<String, Pair<Long, String>>()

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean): Pair<Long, String>? =
                    savedPages[threadId]

                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean): Long = seq
            }
        }
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
    }

    @After
    fun tearDown() {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = null
        ThreadLogFactsStore.clearAllForTests()
        ServerQueueAndHoldStore.clearAllForTests()
        Dispatchers.resetMain()
    }

    // ---- R7: the page never takes back what came live after it was asked for ----

    // ---- R4 of lane A7: the shared thread state holds a row for the answer that is being written, and the chat draws it once ----

    @Test
    fun r4_aReplyThatIsBeingWrittenShowsOnce() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.text("a1", "Here is")
        assertEquals(listOf("Hello", "Here is"), chat.texts())
        pc.text("a1", " the answer")
        testScheduler.advanceTimeBy(LiveGoatBotFullSupport.BOT_STREAMING_TAIL_THROTTLE_MS + 1L)
        testScheduler.runCurrent()
        assertEquals(listOf("Hello", "Here is the answer"), chat.texts())
        pc.hold("read_page")
        chat.pullRefresh()
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals("A page read meanwhile adds no second row", listOf("Hello", "Here is the answer"), chat.texts())
        pc.lines(message(3, "a1", "assistant_message", "Here is the answer"))
        assertEquals("The finished line takes its place", listOf("Hello", "Here is the answer"), chat.texts())
        pc.lines(finished(4, "run-1"))
        assertEquals(listOf("Hello", "Here is the answer"), chat.texts())
        assertEquals(chat.snapshot().entries.size, chat.snapshot().entries.map { it.id }.toSet().size)
    }

    @Test
    fun r4_aGrowingReplyLeavesTheSettledRowsAlone() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.text("a1", "chunk0")
        assertEquals(GoatBotLivePhase.WRAPPING_UP, chat.phase())
        val rows = chat.uiState.value.rows
        val settled = chat.transcriptState.value.settledRows
        for (i in 1..11) pc.text("a1", " chunk$i")
        testScheduler.advanceTimeBy(LiveGoatBotFullSupport.BOT_STREAMING_TAIL_THROTTLE_MS + 1L)
        runCurrent()
        assertTrue(chat.streamingEntry.value!!.text.endsWith("chunk11"))
        assertSame(rows, chat.uiState.value.rows)
        assertSame(settled, chat.transcriptState.value.settledRows)
        assertTrue(chat.transcriptState.value.hasStreaming && chat.snapshot().entries.none { it.id.startsWith("streaming-") })
        val worker = Executors.newSingleThreadExecutor()
        val parsedOn = CopyOnWriteArrayList<Thread>()
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = { text, _ -> parsedOn.add(Thread.currentThread()); text }
        try {
            pc.client.runtime.streamingDeltaFlows["$ENV::thr-other"] = MutableStateFlow("Off the main thread")
            runBlocking { LiveGoatBotFullSupport.observeStreamingTail(MutableStateFlow("$ENV::thr-other"), pc.client.runtime, worker.asCoroutineDispatcher()).first() }
        } finally {
            ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = null
            worker.shutdownNow()
        }
        assertTrue(parsedOn.isNotEmpty() && Thread.currentThread() !in parsedOn)
        pc.lines(message(3, "a1", "assistant_message", "Final bot reply"), finished(4, "run-1"))
        assertNull(chat.streamingEntry.value)
        assertFalse(chat.transcriptState.value.hasStreaming)
        assertEquals(listOf("Hello", "Final bot reply"), chat.texts())
    }

    /** After a reconnect the page can bring the finished reply before the live lines do. */
    @Test
    fun r4_aReplyThatThePageFinishesShowsOnce() = runTest {
        for (isOver in listOf(false, true)) {
            val pc = computer()
            pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
            val chat = pc.openChat()
            pc.text("a1", "Here is")
            pc.hold("read_page")
            chat.pullRefresh()
            val finished = listOf(message(1, "u1", "user_message", "Hello"), started(2, "run-1"), message(3, "a1", "assistant_message", "Here is the answer"))
            pc.answer("read_page", page(*(if (isOver) finished + finished(4, "run-1") else finished).toTypedArray()))
            assertEquals("run over: $isOver", listOf("Hello", "Here is the answer"), chat.texts())
        }
    }

    /** The computer can have written the reply under another id than the one it was streamed with. */
    @Test
    fun r4_noLiveTextStaysWhenThePageSaysTheRunIsOver() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.text("live-1", "Here is")
        pc.hold("read_page")
        chat.pullRefresh()
        pc.answer(
            "read_page",
            page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"), message(3, "a1", "assistant_message", "Here is the answer"), finished(4, "run-1")),
        )
        assertEquals(listOf("Hello", "Here is the answer"), chat.texts())
    }

    @Test
    fun r4_twoRepliesOfOneTurnShowOnceEach() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.text("a1", "First")
        pc.text("a2", "Second")
        assertEquals(listOf("Hello", "First", "Second"), chat.texts())
        pc.hold("read_page")
        chat.pullRefresh()
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals("A page that has neither yet leaves both", listOf("Hello", "First", "Second"), chat.texts())
        pc.lines(message(3, "a1", "assistant_message", "First"))
        assertEquals(listOf("Hello", "First", "Second"), chat.texts())
        pc.lines(message(4, "a2", "assistant_message", "Second"), finished(5, "run-1"))
        assertEquals(listOf("Hello", "First", "Second"), chat.texts())
    }

    @Test
    fun r7_aReplyAndTheEndOfTheRunSurviveAnOlderPage() = runTest {
        val pc = computer()
        pc.hold("read_page")
        val chat = pc.openChat()
        pc.lines(message(1, "u1", "user_message", "Hello"), started(2, "run-1"), message(3, "a1", "assistant_message", "Here is the answer"), finished(4, "run-1"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals(listOf("Hello", "Here is the answer"), chat.texts())
        assertNull("The run ended before the page came", chat.snapshot().activeRunId)
        assertNull(chat.phase())
    }

    @Test
    fun r7_aRefreshKeepsTheReplyThatCameMeanwhile() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        assertNotNull(chat.snapshot().activeRunId)
        pc.hold("read_page")
        chat.pullRefresh()
        pc.lines(message(3, "a1", "assistant_message", "Here is the answer"), finished(4, "run-1"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals(listOf("Hello", "Here is the answer"), chat.texts())
        assertNull(chat.snapshot().activeRunId)
    }

    @Test
    fun r7_aRunningToolStaysWhenThePageLacksIt() = runTest {
        val pc = computer()
        pc.hold("read_page")
        val chat = pc.openChat()
        pc.lines(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        pc.toolStarted("t1", "run-1", command = "cargo test")
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals(GoatBotLivePhase.WORKING, chat.phase())
    }

    @Test
    fun r7_aToolThatFinishedOnThePageDoesNotRunAgain() = runTest {
        val pc = computer()
        pc.pages = page(started(1, "run-1"))
        val chat = pc.openChat()
        pc.toolStarted("t1", "run-1", command = "cargo test")
        pc.hold("read_page")
        chat.pullRefresh()
        pc.answer("read_page", page(started(1, "run-1"), command(2, "t1", "cargo test")))
        assertEquals(GoatBotLivePhase.THINKING, chat.phase())
        assertEquals(1, chat.snapshot().entries.filterIsInstance<GoatBotEntry.WorkLog>().size)
    }

    @Test
    fun r7_theNextRunStaysOpenWhenThePageOnlyKnowsTheOneBefore() = runTest {
        val pc = computer()
        pc.hold("read_page")
        val chat = pc.openChat()
        pc.lines(finished(2, "run-1"), started(3, "run-2"))
        pc.answer("read_page", page(started(1, "run-1"), finished(2, "run-1")))
        assertNotNull(chat.snapshot().activeRunId)
        pc.lines(finished(4, "run-2"))
        assertNull(chat.snapshot().activeRunId)
    }

    @Test
    fun r7_aRunThatEndedOnThePageIsOver() = runTest {
        val pc = computer()
        pc.pages = page(started(1, "run-1"))
        val chat = pc.openChat()
        pc.toolStarted("t1", "run-1", command = "cargo test")
        pc.pages = page(started(1, "run-1"), message(2, "a1", "assistant_message", "Done"), finished(3, "run-1"))
        chat.pullRefresh()
        pc.pump()
        assertNull(chat.snapshot().activeRunId)
        assertTrue("What ran in it is over too", chat.snapshot().entries.none { it is GoatBotEntry.WorkLog && it.isRunning })
    }

    @Test
    fun r7_anApprovalAnsweredMeanwhileDoesNotAskAgain() = runTest {
        val pc = computer()
        val opened = JSONObject().put("seq", 2).put("type", "request.opened").put("at", AT).put("requestId", "req-1").put("kind", "command").put("summary", "rm -r build")
        pc.pages = page(started(1, "run-1"), opened)
        val chat = pc.openChat()
        assertEquals(1, chat.snapshot().entries.filterIsInstance<GoatBotEntry.Approval>().size)
        pc.hold("read_page")
        chat.pullRefresh()
        pc.lines(JSONObject().put("seq", 3).put("type", "request.resolved").put("at", AT).put("requestId", "req-1").put("outcome", "accept"))
        pc.answer("read_page", page(started(1, "run-1"), opened))
        assertEquals(emptyList<GoatBotEntry>(), chat.snapshot().entries.filterIsInstance<GoatBotEntry.Approval>())
    }

    @Test
    fun r7_savedMessagesOfALogThatWasWrittenAnewGiveWay() = runTest {
        savedPages[THREAD] = 90L to page(message(90, "old", "assistant_message", "From the old log"))
        val pc = computer()
        pc.hold("read_page")
        val chat = pc.openChat()
        assertEquals(listOf("From the old log"), chat.texts())
        pc.answer("read_page", page(message(1, "a1", "assistant_message", "From the new log")))
        assertEquals(listOf("From the new log"), chat.texts())
    }

    @Test
    fun r7_anOlderPageLeavesTheRunOfTodayAlone() = runTest {
        val pc = computer()
        pc.pages = page(finished(50, "run-1"), message(51, "u2", "user_message", "Next"), started(52, "run-2"), hasMore = true)
        val chat = pc.openChat()
        // The older page ends in the middle of the run before.
        pc.pages = page(message(40, "u1", "user_message", "First"), started(41, "run-1", "2026-12-23T07:00:00Z"))
        chat.loadOlderHistory()
        pc.pump()
        assertEquals(listOf("First", "Next"), chat.texts())
        assertNotNull(chat.snapshot().activeRunId)
        pc.lines(message(53, "a2", "assistant_message", "Done"), finished(54, "run-2"))
        assertNull("No run is left open", chat.snapshot().activeRunId)
    }

    @Test
    fun r7_anEndThatWasOnlyAssumedGivesWayToThePage() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"))
        val chat = pc.openChat()
        pc.lines(started(2, "run-1"))
        pc.hold("read_page")
        chat.pullRefresh()
        pc.lines(message(3, "a1", "assistant_message", "First part"))
        pc.toolStarted("t1", "run-1", command = "cargo test")
        // What an old report of an idle thread leaves behind: the phone assumes that the run is over.
        pc.assumeEnd()
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")), keepHolding = true)
        assertEquals("The page and the live lines disagree, so the computer is asked once more", 1, pc.pending("read_page"))
        pc.lines(message(4, "a2", "assistant_message", "Second part"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"), message(3, "a1", "assistant_message", "First part")), keepHolding = true)
        assertEquals("Once is enough", 0, pc.pending("read_page"))
        assertEquals(listOf("Hello", "First part", "Second part"), chat.texts())
        assertTrue("The run is on", pc.client.runtime.threadFlows.getValue("$ENV::$THREAD").value?.runBoundaries?.last()?.finishedAtEpochMs == null)
        assertEquals(GoatBotLivePhase.WORKING, chat.phase())
    }

    /** The client takes back an end it guessed when more text comes. The end that a page brings is no guess any more. */
    @Test
    fun r7_lateTextDoesNotWakeARunWhoseEndIsOnThePage() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.hold("read_page")
        chat.pullRefresh()
        pc.assumeEnd()
        pc.lines(message(4, "u2", "user_message", "Next"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"), finished(3, "run-1")))
        pc.text("a9", "late")
        assertNull(chat.phase())
        assertEquals(listOf("Hello", "Next"), chat.texts())
    }

    @Test
    fun r7_aMessageThatLeftTheQueueMeanwhileDoesNotWaitAgain() = runTest {
        val pc = computer()
        val queued = line(2, "input.accepted").put("inputId", "in-1").put("text", "Later").put("mode", "followup")
        pc.hold("read_page")
        val chat = pc.openChat()
        val cancelled = line(3, "input.cancelled").put("inputId", "in-1")
        pc.lines(cancelled)
        pc.pages = page(started(1, "run-1"), queued, cancelled)
        pc.answer("read_page", page(started(1, "run-1"), queued))
        assertEquals(emptyList<String>(), chat.texts())
        assertEquals(emptyList<Any>(), ServerQueueAndHoldStore.serverQueuedFor("$ENV::$THREAD"))
    }

    // ---- R13: live updates show while lists load and while something is being saved ----

    @Test
    fun r13_textShowsWhileTheNotesLoad() = runTest {
        val pc = computer()
        pc.hold("list_bot_notes")
        val chat = pc.openChat()
        pc.lines(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        pc.text("a1", "Writing this")
        assertEquals("Writing this", chat.streamingEntry.value?.text)
        assertEquals(1, pc.pending("list_bot_notes"))
        pc.answer("list_bot_notes", """{"notes":[{"id":"n1","text":"Remember"}]}""")
        assertEquals("Writing this", chat.streamingEntry.value?.text)
        assertEquals(listOf("Remember"), chat.snapshot().memoryNotes.map { it.text })
    }

    @Test
    fun r13_anEmptyChatWaitsForItsPage() = runTest {
        val pc = computer()
        pc.hold("read_page", "list_bot_notes")
        val chat = pc.openChat()
        pc.card("thr-other", "running")
        assertNull("Nothing says yet that the chat is empty", chat.uiState.value.snapshot)
    }

    @Test
    fun r13_theEndOfARunShowsWhileARefreshWaitsForTheNotes() = runTest {
        val pc = computer()
        pc.pages = page(started(1, "run-1"))
        val chat = pc.openChat()
        pc.hold("list_bot_notes")
        chat.pullRefresh()
        pc.lines(message(2, "a1", "assistant_message", "Done"), finished(3, "run-1"))
        assertEquals(listOf("Done"), chat.texts())
        assertNull(chat.snapshot().activeRunId)
    }

    @Test
    fun r13_updatesShowWhileAChangeIsSaved() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.hold("rename_thread")
        chat.renameChatTab(THREAD, "Plans")
        assertEquals(1, pc.pending("rename_thread"))
        pc.text("a1", "Writing this")
        assertEquals("Writing this", chat.streamingEntry.value?.text)
        pc.lines(message(3, "a1", "assistant_message", "Written"), finished(4, "run-1"))
        assertEquals(listOf("Hello", "Written"), chat.texts())
        assertNull(chat.snapshot().activeRunId)
    }

    @Test
    fun r13_aMessageBeingSentIsNotShownTwice() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.hold("send_input")
        chat.updateComposer("One more thing")
        chat.send()
        pc.text("a1", "Writing this")
        assertEquals("Writing this", chat.streamingEntry.value?.text)
        assertEquals("The text is still in the message box", "One more thing", chat.uiState.value.composerText)
        assertFalse("So it is not in the chat as well: ${chat.texts()}", "One more thing" in chat.texts())
        pc.answer("send_input", """{"inputId":"in-2"}""")
        assertTrue("${chat.texts()}", "One more thing" in chat.texts())
        assertEquals("", chat.uiState.value.composerText)
    }

    @Test
    fun r13_aRelayedChatIsFollowedBeforeTheBotListArrives() = runTest {
        val pc = computer()
        pc.behindRelay()
        pc.hold("list_bots", "read_page")
        val chat = pc.openChat()
        assertEquals("The bot list is still on its way", 1, pc.pending("list_bots"))
        assertTrue("The chat is followed at once", pc.follows(THREAD))
        assertEquals(1, pc.pending("read_page"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello"), started(2, "run-1")))
        assertEquals(listOf("Hello"), chat.texts())
        pc.answer("list_bots", pc.botList(THREAD))
        assertEquals("One page is enough", 1, pc.sent("read_page").size)
        assertEquals(THREAD, chat.snapshot().activeThreadId)
    }

    @Test
    fun r13_aRelayedChatThatMovedOnOpensTheNewThread() = runTest {
        val pc = computer()
        pc.behindRelay()
        pc.hold("list_bots", "read_page")
        val chat = pc.openChat()
        pc.answer("list_bots", pc.botList("thr-next"))
        assertTrue(pc.follows("thr-next"))
        pc.answerFor("read_page", "thr-next", page(message(1, "u9", "user_message", "New chat")))
        assertEquals(listOf("New chat"), chat.texts())
        assertEquals("thr-next", chat.snapshot().activeThreadId)
    }

    @Test
    fun r13_theComputersOwnLineOfAMessageBeingSentIsNotShownTwice() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        val chat = pc.openChat()
        pc.hold("send_input")
        chat.updateComposer("One more thing")
        chat.send()
        pc.lines(message(3, "in-2", "user_message", "One more thing"))
        assertEquals(listOf("Hello"), chat.texts())
        pc.answer("send_input", """{"inputId":"in-2"}""")
        assertEquals(listOf("Hello", "One more thing"), chat.texts())
    }

    @Test
    fun r13_aChatOpenedAgainShowsWhatIsKnownBeforeTheListsArrive() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"), started(2, "run-1"))
        pc.openChat()
        pc.hold("list_bot_notes")
        val live = pc.client.goatBotFull(null, ENV)
        // The app reaches the service through a wrapper that has no saved snapshot.
        val chat = GoatBotFullViewModel(object : GoatBotFullService by live { override suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? = null })
        chat.load()
        pc.pump()
        assertEquals(1, pc.pending("list_bot_notes"))
        assertEquals(listOf("Hello"), chat.texts())
        assertEquals(GoatBotLivePhase.THINKING, chat.phase())
    }

    @Test
    fun r13_messagesStayWhileTheThreadIsReadAnewDuringALoad() = runTest {
        val pc = computer()
        pc.pages = page(message(1, "u1", "user_message", "Hello"))
        val chat = pc.openChat()
        pc.hold("read_page")
        chat.pullRefresh()
        pc.emit(JSONObject().put("type", "thread_reset").put("threadId", THREAD))
        assertEquals(listOf("Hello"), chat.texts())
        // The question was about the log that is gone, so it is asked once more.
        pc.pages = page(message(1, "u7", "user_message", "Anew"))
        pc.answer("read_page", page(message(1, "u1", "user_message", "Hello")))
        assertEquals(listOf("Anew"), chat.texts())
    }

    @Test
    fun r13_theStatusShowsWhileTheListsLoadAfterAReconnect() = runTest {
        val service = ScriptedService()
        val chat = GoatBotFullViewModel(service)
        chat.load()
        val lists = CompletableDeferred<Unit>()
        service.loading = lists
        service.current = service.current.copy(isOnline = true, availability = GoatBotAvailability.READY, activeRunId = "run-1")
        service.updates.emit(Unit)
        assertEquals("The reload is on its way", 2, service.loads.get())
        service.updates.emit(Unit)
        assertEquals(GoatBotLivePhase.THINKING, chat.phase())
        lists.complete(Unit)
        assertEquals("And runs once", 2, service.loads.get())
    }

    @Test
    fun r13_aConnectionLostAndFoundDuringAChangeLoadsTheChatAgain() = runTest {
        val service = ScriptedService()
        val online = service.current.copy(isOnline = true, availability = GoatBotAvailability.READY)
        val offline = service.current
        service.current = online
        val chat = GoatBotFullViewModel(service)
        chat.load()
        val change = CompletableDeferred<Unit>()
        service.change = change
        chat.resetOffline()
        service.current = offline
        service.updates.emit(Unit)
        service.current = online
        service.updates.emit(Unit)
        assertEquals(1, service.loads.get())
        change.complete(Unit)
        assertEquals("The new connection was not read yet", 2, service.loads.get())
    }

    @Test
    fun r13_aConnectionThatReturnsDuringAChangeStillLoadsTheChatAgain() = runTest {
        val service = ScriptedService()
        val chat = GoatBotFullViewModel(service)
        chat.load()
        assertFalse(chat.snapshot().isOnline)
        val change = CompletableDeferred<Unit>()
        service.change = change
        chat.resetOffline()
        service.current = service.current.copy(isOnline = true, availability = GoatBotAvailability.READY)
        service.updates.emit(Unit)
        assertEquals("Nothing restarts under a change", 1, service.loads.get())
        change.complete(Unit)
        service.updates.emit(Unit)
        assertEquals("The lists of the computer are read once it is back", 2, service.loads.get())
        assertTrue(chat.snapshot().isOnline)
    }

    // ---- R14: the chat's own card ----

    @Test
    fun r14_theChatFollowsItsOwnCard() = runTest {
        val pc = computer()
        val service = pc.client.goatBotFull(null, ENV)
        val chat = GoatBotFullViewModel(service)
        chat.load()
        pc.pump()
        val ticks = AtomicInteger()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler), CoroutineStart.UNDISPATCHED) { service.observeUpdates().collect { ticks.incrementAndGet() } }
        val atFirst = ticks.get()
        pc.card(THREAD, "running")
        val running = ticks.get()
        assertTrue("The card started to run", running > atFirst)
        assertNotNull(chat.snapshot().activeRunId)
        pc.card(THREAD, "idle")
        assertTrue("The card went idle", ticks.get() > running)
        assertNull(chat.snapshot().activeRunId)
        assertNull(chat.phase())
        assertFalse(chat.uiState.value.showsStopAction)
    }

    // ---- The bot's face ----

    /** The bot's face says how the last run ended. That can change while the chat runs nothing. */
    @Test
    fun theChatFollowsHowItsLastRunEnded() = runTest {
        val pc = computer()
        val service = pc.client.goatBotFull(null, ENV)
        val chat = GoatBotFullViewModel(service)
        chat.load()
        pc.pump()
        fun ended(status: String, at: String) = pc.emit(
            JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put(
                "cards",
                JSONArray().put(
                    JSONObject().put("id", THREAD).put("title", "Chat").put("status", status).put("kind", "user").put("botId", "goat")
                        .put("unread", true).put("updatedAt", AT).put("createdAt", AT).put("latestRunCompletedAt", at),
                ),
            ),
        )
        ended("idle", "2026-12-23T08:00:01Z")
        val ticks = AtomicInteger()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler), CoroutineStart.UNDISPATCHED) { service.observeUpdates().collect { ticks.incrementAndGet() } }
        val atFirst = ticks.get()
        ended("idle", "2026-12-23T08:05:00Z")
        val later = ticks.get()
        assertTrue("A later run ended", later > atFirst)
        assertEquals(java.time.Instant.parse("2026-12-23T08:05:00Z").toEpochMilli(), chat.snapshot().face?.shell?.runCompletedAtMs)
        ended("failed", "2026-12-23T08:05:00Z")
        assertTrue("The run failed", ticks.get() > later)
        assertEquals("failed", chat.snapshot().face?.shell?.status)
    }

    // ---- R20: a tool without a path or a diff ----

    @Test
    fun r20_aRunningToolWithoutAPathIsWork() = runTest {
        val pc = computer()
        pc.pages = page(started(1, "run-1"))
        val chat = pc.openChat()
        assertEquals(GoatBotLivePhase.THINKING, chat.phase())
        pc.itemStarted("run-1", JSONObject().put("id", "t1").put("type", "todo_list"))
        assertEquals(GoatBotLivePhase.WORKING, chat.phase())
        assertTrue("It is named", chat.snapshot().entries.filterIsInstance<GoatBotEntry.WorkLog>().single().title.isNotBlank())
    }

    @Test
    fun r20_reasoningIsStillThinking() = runTest {
        val pc = computer()
        pc.pages = page(started(1, "run-1"))
        val chat = pc.openChat()
        pc.itemStarted("run-1", JSONObject().put("id", "r1").put("type", "reasoning").put("text", "Let me see").put("streaming", true))
        assertEquals(GoatBotLivePhase.THINKING, chat.phase())
    }

    // ---- The scripted computer ----

    private inner class Computer(val bridge: FakeNativeClientBridge, private val scope: TestScope) {
        lateinit var client: LiveGoatCoreClient
        lateinit var socketId: String
        var pages: String = page()
        private val held = HashSet<String>()
        private val answered = HashSet<String>()

        fun hold(vararg methods: String) { held += methods }

        fun emit(frame: JSONObject) {
            bridge.emitInboundFrame(ENV, socketId, frame.toString())
            scope.runCurrent()
        }

        fun openChat(): GoatBotFullViewModel = GoatBotFullViewModel(client.goatBotFull(null, ENV)).also {
            it.load()
            pump()
        }

        fun sent(method: String) = bridge.sentRpcs.filter { it.method == method }
        private fun open(method: String) = sent(method).filter { it.requestId !in answered }
        fun pending(method: String): Int = open(method).size
        fun follows(threadId: String) = bridge.sentSubscriptions.any { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && threadId in it.paramsJson.orEmpty() }

        fun answer(method: String, json: String, keepHolding: Boolean = false) = reply(open(method).last(), json, keepHolding)
        fun answerFor(method: String, threadId: String, json: String) =
            reply(open(method).last { JSONObject(it.paramsJson).optString("threadId") == threadId }, json)

        private fun reply(request: FakeNativeClientBridge.SentRpc, json: String, keepHolding: Boolean = false) {
            answered += request.requestId
            if (!keepHolding) held -= request.method
            respond(request, json)
            pump()
        }

        private fun respond(request: FakeNativeClientBridge.SentRpc, json: String) {
            bridge.emitChange(
                NativeClientChange(
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = request.environmentId, requestId = request.requestId,
                    method = request.method, ok = true, resultJson = json, revision = 1_000L + answered.size,
                ),
            )
            scope.runCurrent()
        }

        /** Answers what is not held, and what the answers lead to. */
        fun pump() {
            scope.runCurrent()
            while (true) {
                val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered && it.method !in held } ?: return
                answered += next.requestId
                respond(next, if (next.method == "read_page") pages else if (next.method == "list_bots") botList(THREAD) else "{}")
            }
        }

        fun lines(vararg lines: JSONObject) =
            emit(JSONObject().put("type", "thread_event_batch").put("threadId", THREAD).put("lines", JSONArray(lines.toList())))

        fun assumeEnd() = client.runtime.threadFlows.getValue("$ENV::$THREAD").update { shown -> shown?.let { ThreadRunState.ended(it) { NOW_MS } } }

        fun text(itemId: String, text: String) =
            emit(JSONObject().put("type", "text_append").put("threadId", THREAD).put("itemId", itemId).put("streamKind", "assistant_text").put("text", text))

        fun itemStarted(runId: String, item: JSONObject) =
            emit(JSONObject().put("type", "item_started").put("threadId", THREAD).put("runId", runId).put("item", item))

        fun toolStarted(id: String, runId: String, command: String) =
            itemStarted(runId, JSONObject().put("id", id).put("type", "command_execution").put("input", command))

        fun card(threadId: String, status: String) = emit(
            JSONObject().put("type", "cards_changed").put("subId", "sub-cards").put(
                "cards",
                JSONArray().put(
                    JSONObject().put("id", threadId).put("title", "Chat").put("status", status).put("kind", "user").put("updatedAt", AT)
                        .apply { if (status == "running") put("activeRunId", "run-card") },
                ),
            ),
        )

        private fun bot(threadId: String) = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", threadId)
            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))

        fun botList(threadId: String): String = JSONObject().put("bots", JSONArray().put(bot(threadId))).toString()

        fun showBot() {
            emit(JSONObject().put("type", "cards_reset").put("subId", "sub-cards"))
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot(THREAD)))
            emit(JSONObject().put("type", "cards_caught_up").put("subId", "sub-cards"))
        }

        /** The bot lives on another computer that this one reaches. The phone read its bots once. */
        fun behindRelay() {
            emit(
                JSONObject().put("type", "fleet_summary").put(
                    "machines", JSONArray().put(JSONObject().put("nodeId", HUB).put("name", "Hub").put("state", "online").put("path", "relay")),
                ),
            )
            emit(
                JSONObject().put("type", "host_status").put("contractsVersion", 2).put(
                    "poolOwner",
                    JSONObject().put("clusterId", "cls").put("generation", "3").put("rosterRevision", "6").put("nodeId", HUB).put("phase", "ready"),
                ),
            )
            pump()
        }
    }

    private fun TestScope.computer(): Computer {
        val pc = Computer(FakeNativeClientBridge(), this)
        val store = object : SecureSecretStore {
            private val data = HashMap<String, String>()
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
            override fun remove(key: String) = data.remove(key) != null
            override fun contains(key: String) = key in data
        }
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        pc.client = LiveGoatCoreClient(PenChannel.DEV, pc.bridge, store, UnconfinedTestDispatcher(testScheduler), clockMs = { NOW_MS + testScheduler.currentTime })
        runCurrent()
        pc.socketId = pc.bridge.openedManagedSockets.last().second.socketId
        pc.bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = pc.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        pc.emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-1")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))),
        )
        pc.showBot()
        pc.pump()
        return pc
    }

    /** A chat whose computer is away, with one change that takes as long as the test wants. */
    private class ScriptedService : GoatBotFullService {
        val updates = MutableSharedFlow<Unit>()
        val loads = AtomicInteger()
        var change: CompletableDeferred<Unit>? = null
        var loading: CompletableDeferred<Unit>? = null
        var current: GoatBotFullSnapshot = GoatBotFullFixtures.snapshot().copy(isOnline = false, availability = GoatBotAvailability.OFFLINE, activeThreadId = THREAD)

        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
            loads.incrementAndGet()
            loading?.await()
            return M4CResult.Success(current)
        }

        override fun observeUpdates(): Flow<Unit> = updates
        override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(current)
        override suspend fun renameChatTab(threadId: String, title: String): M4CResult<GoatBotFullSnapshot> {
            change?.await()
            return M4CResult.Failure(M4CServiceError.Offline("The computer is away."))
        }

        override suspend fun sendMessage(text: String) = refused<GoatBotFullSnapshot>()
        override suspend fun resetSession() = refused<GoatBotFullSnapshot>()
        override suspend fun readApproval(requestId: String) = refused<si.goat.mobile.features.bots.chat.GoatBotApprovalRequest?>()
        override suspend fun respondToApproval(requestId: String, optionId: String) = refused<GoatBotFullSnapshot>()
        override suspend fun resolveProposal(proposalId: String, accept: Boolean) = refused<GoatBotFullSnapshot>()
        override suspend fun answerQuestion(messageId: String, optionIndex: Int) = refused<GoatBotFullSnapshot>()
        override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = refused<GoatBotFullSnapshot>()
        override suspend fun runRoutineNow(routineId: String) = refused<GoatBotFullSnapshot>()
        override suspend fun openNewChat() = refused<GoatBotFullSnapshot>()
        override suspend fun reopenClosedChat() = refused<GoatBotFullSnapshot>()

        private fun <T> refused(): M4CResult<T> = M4CResult.Failure(M4CServiceError.Offline("The computer is away."))
    }

    private fun GoatBotFullViewModel.resetOffline() = renameChatTab(THREAD, "Plans")
    private fun GoatBotFullViewModel.snapshot(): GoatBotFullSnapshot = requireNotNull(uiState.value.snapshot) { "${uiState.value.loadState}" }
    private fun GoatBotFullViewModel.phase(): GoatBotLivePhase? = (GoatBotLiveStatusResolver.deriveStatus(uiState.value) as? GoatBotLiveStatus.Phase)?.phase
    private fun GoatBotFullViewModel.texts(): List<String> {
        val entries = snapshot().entries
        val tail = streamingEntry.value
        val all = if (tail != null && entries.none { it.id == tail.id }) entries + tail else entries
        return all.mapNotNull {
            when (it) {
                is GoatBotEntry.User -> it.text
                is GoatBotEntry.Bot -> it.text
                else -> null
            }
        }
    }

    private fun line(seq: Long, type: String, at: String = AT) = JSONObject().put("seq", seq).put("type", type).put("at", at)
    private fun started(seq: Long, runId: String, at: String = AT) = line(seq, "run.started", at).put("runId", runId)
    private fun finished(seq: Long, runId: String) = line(seq, "run.finished").put("runId", runId).put("outcome", "completed")
    private fun message(seq: Long, id: String, type: String, text: String) =
        line(seq, "item.completed").put("item", JSONObject().put("id", id).put("messageId", id).put("type", type).put("text", text))
    private fun command(seq: Long, id: String, command: String) =
        line(seq, "item.completed").put("item", JSONObject().put("id", id).put("type", "command_execution").put("input", command).put("status", "completed"))
    private fun page(vararg lines: JSONObject, hasMore: Boolean = false): String =
        JSONObject().put("threadId", THREAD).put("hasMore", hasMore).put("lines", JSONArray(lines.toList())).toString()

    private companion object {
        const val ENV = "env-a8"
        const val HUB = "hub-remote"
        const val THREAD = "thr-main"
        const val AT = "2026-12-23T08:00:00Z"
        const val NOW_MS = 1_798_012_800_000L
    }
}
