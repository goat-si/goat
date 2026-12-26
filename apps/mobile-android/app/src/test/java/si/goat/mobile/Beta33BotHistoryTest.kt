package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.InternalCoroutinesApi
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.BotTargetRoute
import si.goat.mobile.features.bots.LiveGoatBotThreadPages
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore

/**
 * AND-B33-L3: the history of a bot chat. The real client, service and view model read the log of a scripted computer page by page
 * (iOS Build 31 and 32: `Build31BotHistoryTests`).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta33BotHistoryTest {
    private val saved = HashMap<String, Pair<Long, String>>()

    /** Each read and write of the saved page, and whether it ran on the client's background dispatcher. */
    private val savedPageCalls = mutableListOf<Pair<String, Boolean>>()

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride = {
            object : RustThreadBaselineStore {
                override fun loadThreadBaselineJson(environmentId: String, threadId: String, required: Boolean): Pair<Long, String>? {
                    savedPageCalls += "load" to BackgroundTestDispatcher.isInside()
                    return saved[threadId]
                }
                override fun saveThreadBaselineJson(environmentId: String, threadId: String, seq: Long, rawPageJson: String, essential: Boolean): Long {
                    savedPageCalls += "save" to BackgroundTestDispatcher.isInside()
                    saved[threadId] = seq to rawPageJson
                    return seq
                }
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

    // ---- The way up ----

    @Test
    fun scrollingUpReachesTheFirstOfManyMessages() = runTest {
        val pc = computer(messages(1..950))
        val chat = pc.openChat()
        assertEquals("Line 950", chat.texts().last())
        chat.readUpToTheStart(pc)
        assertEquals("Every message, once and in order", (1..950).map { "Line $it" }, chat.texts())
    }

    @Test
    fun anOlderPageThatDidNotArriveIsAskedForAgain() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        pc.refuses = { it.before() < 1_000_000L }
        chat.older(pc)
        assertTrue("There is more, whatever one failure says", chat.snapshot().hasMoreHistory)
        pc.refuses = { false }
        chat.readUpToTheStart(pc)
        assertEquals((1..300).map { "Line $it" }, chat.texts())
    }

    @Test
    fun aLongStretchOfToolCallsDoesNotEndTheWayUp() = runTest {
        val pc = computer(messages(1..20) + (21..620).map { tool(it) } + messages(621..640))
        val chat = pc.openChat()
        chat.older(pc)
        assertTrue("A message from before the work shows: ${chat.texts().take(3)}", "Line 20" in chat.texts())
        chat.readUpToTheStart(pc)
        assertEquals((1..20).map { "Line $it" } + (621..640).map { "Line $it" }, chat.texts())
    }

    @Test
    fun aPageOfBookkeepingDoesNotEndTheWayUp() = runTest {
        val pc = computer(messages(1..20) + (21..260).map { line(it, "goal.updated") } + messages(261..280))
        val chat = pc.openChat()
        chat.readUpToTheStart(pc)
        assertEquals((1..20).map { "Line $it" } + (261..280).map { "Line $it" }, chat.texts())
    }

    // ---- What was read stays ----

    @Test
    fun aRefreshKeepsWhatWasRead() = runTest {
        val pc = computer(messages(1..500))
        val chat = pc.openChat()
        repeat(2) { chat.older(pc) }
        val read = chat.texts()
        assertEquals("Line 201", read.first())
        chat.pullRefresh()
        pc.pump()
        assertEquals("The newest page takes nothing away", read, chat.texts())
        chat.readUpToTheStart(pc)
        assertEquals("And the way up goes on where it was", (1..500).map { "Line $it" }, chat.texts())
    }

    @Test
    fun aChatThatIsOpenedAgainGoesOnWhereItWas() = runTest {
        val pc = computer(messages(1..500))
        val first = pc.openChat()
        repeat(2) { first.older(pc) }
        val again = pc.openChat()
        assertEquals("Line 201", again.texts().first())
        again.readUpToTheStart(pc)
        assertEquals((1..500).map { "Line $it" }, again.texts())
    }

    @Test
    fun aChatThatIsOpenedAgainWithoutAnAnswerStillOffersOlderMessages() = runTest {
        val pc = computer(messages(1..500))
        pc.openChat()
        pc.refuses = { it.before() > 1_000_000L }
        val again = pc.openChat()
        assertTrue("The place in the log is known", again.snapshot().hasMoreHistory)
        again.older(pc)
        assertEquals("Line 301", again.texts().first())
    }

    @Test
    fun aSavedChatIsLongerThanTheFirstPage() = runTest {
        saved[THREAD] = 500L to page(messages(451..500), hasMore = true)
        val pc = computer(messages(1..520))
        pc.pageLimit = 30
        val chat = pc.openChat()
        assertEquals("The saved messages stay above the page they touch", "Line 451", chat.texts().first())
        pc.pageLimit = 100
        chat.readUpToTheStart(pc)
        assertEquals((1..520).map { "Line $it" }, chat.texts())
    }

    @Test
    fun aSavedChatThatTheAppReadMeanwhileHasNoHiddenHole() = runTest {
        saved[THREAD] = 500L to page(messages(451..500), hasMore = true)
        val pc = computer(messages(1..700))
        pc.refuses = { true }
        val chat = pc.openChat()
        assertEquals("The saved messages show", "Line 451", chat.texts().first())
        pc.refuses = { false }
        pc.client.runtime.outboxSync.loadThreadPage("$ENV::$THREAD")
        pc.pump()
        chat.pullRefresh()
        pc.pump()
        chat.readUpToTheStart(pc)
        assertEquals((1..700).map { "Line $it" }, chat.texts())
    }

    @Test
    fun aLogThatStartsAnewTakesTheOldMessagesAway() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        chat.older(pc)
        pc.log = (1..5).map { message(it, text = "New $it", id = "n-$it") }
        pc.emit(JSONObject().put("type", "thread_reset").put("threadId", THREAD).put("reason", "epoch_changed"))
        chat.pullRefresh()
        pc.pump()
        assertEquals((1..5).map { "New $it" }, chat.texts())
        assertFalse(chat.snapshot().hasMoreHistory)
        assertEquals(0, chat.gaps())
    }

    // ---- A long absence ----

    @Test
    fun afterAnAbsenceTheHistoryStaysAboveAMarkedGap() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        repeat(2) { chat.older(pc) }
        assertEquals("Line 1", chat.texts().first())
        pc.log += messages(301..700)
        pc.reconnect()
        chat.load()
        pc.pump()
        val texts = chat.texts()
        assertEquals("What was read is still there", (1..300).map { "Line $it" }, texts.take(300))
        assertEquals("The newest messages are there", "Line 700", texts.last())
        assertEquals("The place of the missing ones is marked", 1, chat.gaps())
        val rows = chat.snapshot().entries.map { it.id }
        val gap = rows.indexOfFirst { it.startsWith("history-gap") }
        assertEquals("Between the two", listOf("m-300", "m-601"), listOf(rows[gap - 1], rows[gap + 1]))
        // The computer goes on from the last line this phone had.
        pc.lines((301..450).map { message(it) })
        assertEquals("It stays until the last one is there", 1, chat.gaps())
        pc.lines((451..600).map { message(it) })
        assertEquals((1..700).map { "Line $it" }, chat.texts())
        assertEquals("Nothing is missing any more", 0, chat.gaps())
    }

    @Test
    fun aGapNoSubscriptionFillsIsReadAsPages() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        repeat(2) { chat.older(pc) }
        pc.log += messages(301..900)
        pc.reconnect()
        chat.load()
        pc.pump()
        assertEquals(1, chat.gaps())
        val subscription = pc.client.runtime.threadSubIdsByScopedId.getValue("$ENV::$THREAD").second
        pc.emit(JSONObject().put("type", "error").put("subId", subscription).put("code", "store_error").put("message", "disk"))
        pc.pump()
        advanceTimeBy(1_000)
        pc.pump()
        assertEquals((1..900).map { "Line $it" }, chat.texts())
        assertEquals(0, chat.gaps())
    }

    // ---- A reply and its copy ----

    @Test
    fun aGapThatCannotBeReadSaysSoAndIsReadAgain() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        pc.log += messages(301..900)
        pc.reconnect()
        chat.load()
        pc.pump()
        pc.refuses = { it.before() < 1_000_000L }
        val subscription = pc.client.runtime.threadSubIdsByScopedId.getValue("$ENV::$THREAD").second
        pc.emit(JSONObject().put("type", "error").put("subId", subscription).put("code", "store_error").put("message", "disk"))
        fun says() = chat.snapshot().entries.filterIsInstance<GoatBotEntry.Event>().single { it.id.startsWith("history-gap") }.text
        pc.pump()
        assertEquals("Still on its way", "loading", says())
        repeat(30) { advanceTimeBy(1_000); pc.pump() }
        assertEquals("Nothing loads any more, so it must not look like that", "stuck", says())
        pc.refuses = { false }
        chat.pullRefresh()
        pc.pump()
        assertEquals((201..900).map { "Line $it" }, chat.texts())
        assertEquals(0, chat.gaps())
    }

    @Test
    fun aChatBehindAnotherComputerHasNoHiddenHoleAfterAnAbsence() = runTest {
        val pc = computer(messages(1..300))
        val runtime = pc.client.runtime
        val pages = LiveGoatBotThreadPages(runtime, ConcurrentHashMap(), ConcurrentHashMap())
        val route = BotTargetRoute(ENV, targetNodeId = "node-far", isRemoteHub = true, expectedPoolOwner = null, hostStatus = null)
        fun far(frame: JSONObject) = pc.emit(frame.put("threadId", THREAD).put("machine", JSONObject().put("nodeId", "node-far").put("name", "Far")))
        fun replay(seqs: IntRange) = far(JSONObject().put("type", "thread_event_batch").put("lines", JSONArray(messages(seqs))))
        fun texts() = requireNotNull(runtime.threadFlows.getValue("node-far::$THREAD").value).items.map { it.body }
        launch { pages.open(route, THREAD, forceReadPage = true) }
        pc.pump()
        replay(251..300)
        far(JSONObject().put("type", "thread_caught_up").put("cursor", JSONObject().put("epoch", "e").put("seq", 300)))
        assertEquals((300 downTo 201).map { "Line $it" }, texts())
        pc.log += messages(301..700)
        pc.reconnect()
        // Its subscription has no place to go on from, so the computer sends the newest lines, and they come before the page.
        replay(551..700)
        launch { pages.open(route, THREAD, forceReadPage = true) }
        pc.pump()
        assertEquals((700 downTo 201).map { "Line $it" }, texts())
    }

    // ---- Requests that were answered ----

    @Test
    fun aRequestOnAnOlderPageThatWasAnsweredDoesNotAskAgain() = runTest {
        val pc = computer(messages(1..99) + opened(100) + resolved(101) + messages(102..200))
        val chat = pc.openChat()
        chat.readUpToTheStart(pc)
        assertEquals("Line 1", chat.texts().first())
        assertEquals("The answer was on the page after it", 0, chat.asks())
    }

    @Test
    fun aRequestThatWasAnsweredInsideAGapDoesNotAskAgain() = runTest {
        val pc = computer(messages(1..249) + opened(250) + messages(251..300))
        val chat = pc.openChat()
        assertEquals(1, chat.asks())
        pc.log += messages(301..399) + resolved(400) + messages(401..700)
        pc.reconnect()
        chat.load()
        pc.pump()
        val subscription = pc.client.runtime.threadSubIdsByScopedId.getValue("$ENV::$THREAD").second
        pc.emit(JSONObject().put("type", "error").put("subId", subscription).put("code", "store_error").put("message", "disk"))
        pc.pump()
        assertEquals("The gap is closed", 0, chat.gaps())
        assertTrue("Line 350" in chat.texts())
        assertEquals(0, chat.asks())
    }

    // ---- A heavy chat ----

    @Test
    fun aNewestPageOfHugeToolOutputsStillOpens() = runTest {
        // 125 lines of about 100 KB each: the newest 100 lines would be over the 8 MiB a host frame may hold.
        val pc = computer(messages(1..20) + (21..140).map { tool(it, output = "x".repeat(100_000)) } + messages(141..145))
        val chat = pc.openChat()
        val asked = pc.sent("read_page").map { JSONObject(it.paramsJson) }
        assertTrue("The newest page has a byte budget: ${asked.map { it.opt("maxBytes") }}", asked.isNotEmpty() && asked.all { it.optInt("maxBytes") in 4_096..1_048_576 })
        assertEquals("The newest messages show", "Line 145", chat.texts().lastOrNull())
        assertFalse("The chat does not say it failed", chat.snapshot().historyFailed)
    }

    @Test
    fun aHostWithoutAPageBudgetStillOpensAHeavyChat() = runTest {
        val pc = computer(messages(1..20) + (21..140).map { tool(it, output = "x".repeat(100_000)) } + messages(141..145))
        pc.honorsMaxBytes = false
        val chat = pc.openChat()
        val limits = pc.sent("read_page").map { JSONObject(it.paramsJson).getInt("limit") }
        assertEquals("Asked again for fewer lines after a page too large to send", listOf(100, 10), limits)
        assertEquals("Line 145", chat.texts().lastOrNull())
        assertFalse(chat.snapshot().historyFailed)
    }

    @Test
    fun aChatReadsAndSavesItsPagesAwayFromTheMainThread() = runTest {
        saved[THREAD] = 500L to page(messages(451..500), hasMore = true)
        val pc = computer(messages(1..520), io = BackgroundTestDispatcher(UnconfinedTestDispatcher(testScheduler)))
        val chat = pc.openChat()
        chat.older(pc)
        assertEquals("Line 321", chat.texts().first())
        assertEquals("Line 520", chat.texts().last())
        assertTrue("The saved page was read and written: $savedPageCalls", savedPageCalls.any { it.first == "load" } && savedPageCalls.any { it.first == "save" })
        assertEquals("No read or write of the saved page on the main thread", emptyList<Pair<String, Boolean>>(), savedPageCalls.filterNot { it.second })
    }

    // ---- A Hub that cannot take a message ----

    @Test
    fun aMessageTheHubCannotTakeSaysWhyInPlainWords() = runTest {
        val pc = computer(messages(1..30))
        val chat = pc.openChat()
        // goat2-host-core core/actor/bot_write.rs: code failed_precondition, reason brain_fenced. The client core passes on code and sentence.
        pc.errorFor = { if (it.method == "send_input") "failed_precondition" to "The Hub could not accept this message. Check the connection and retry." else null }
        chat.updateComposer("Hello")
        chat.send()
        pc.pump()
        assertEquals(
            "The main computer couldn't take this message right now, so it wasn't sent. Check the connection and try again.",
            chat.uiState.value.actionErrorMessage,
        )
        assertEquals("The words stay in the message box", "Hello", chat.uiState.value.composerText)
    }

    @Test
    fun aPlainRefusalStillSaysWhatTheComputerSaid() = runTest {
        val pc = computer(messages(1..30))
        val chat = pc.openChat()
        pc.errorFor = { if (it.method == "send_input") "failed_precondition" to "This host runs an older GOAT 2; update it to send here." else null }
        chat.updateComposer("Hello")
        chat.send()
        pc.pump()
        assertEquals("This host runs an older GOAT 2; update it to send here.", chat.uiState.value.actionErrorMessage)
    }

    // ---- More of the way up ----

    @Test
    fun aLogThatStartsAnewStillLeadsUp() = runTest {
        val pc = computer(messages(1..300))
        val chat = pc.openChat()
        pc.log = (1..500).map { message(it, text = "New $it", id = "n-$it") }
        pc.emit(JSONObject().put("type", "thread_reset").put("threadId", THREAD).put("reason", "epoch_changed"))
        pc.lines(pc.log.takeLast(100))
        assertEquals("Without a refresh", "New 500", chat.texts().last())
        assertTrue("There is more above", chat.snapshot().hasMoreHistory)
        chat.readUpToTheStart(pc)
        assertEquals((1..500).map { "New $it" }, chat.texts())
    }

    @Test
    fun aWayAroundIsNotTakenOnceTheComputerIsConnected() = runTest {
        val pc = computer(messages(1..300))
        pc.openChat()
        pc.client.runtime.outboxSync.relayRoutes["$ENV::$THREAD"] = "env-gone" to null
        val route = pc.client.runtime.outboxSync.routeOf(HostScopedThreadId(ENV, THREAD))
        assertEquals("The computer the chat was first reached through is gone", ENV, route.first)
    }

    @Test
    fun aReplyAndItsCopyOnTwoPagesShowOnce() = runTest {
        val reply = message(100, text = "The answer", run = "run-1")
        val copy = line(101, "user.notified").put("runId", "run-1").put("kind", "result").put("text", "The answer")
        val pc = computer(messages(1..99) + reply + copy + messages(102..200))
        val chat = pc.openChat()
        assertEquals("Only the copy is on the newest page", "The answer", chat.texts().first())
        chat.readUpToTheStart(pc)
        assertEquals(1, chat.texts().count { it == "The answer" })
        assertEquals(199, chat.texts().size)
        chat.pullRefresh()
        pc.pump()
        assertEquals("Also after the newest page came again", 1, chat.texts().count { it == "The answer" })
    }

    // ---- What a phone may ask ----

    @Test
    fun aComputerIsNeverAskedForItsOwnBots() = runTest {
        val pc = computer(messages(1..30), showsBot = false)
        val chat = pc.openChat()
        advanceTimeBy(5_000)
        pc.pump()
        chat.pullRefresh()
        pc.pump()
        pc.reconnect()
        chat.load()
        pc.pump()
        pc.showBot()
        chat.load()
        pc.pump()
        val asked = pc.sent("list_bots").map { JSONObject(it.paramsJson).optJSONObject("machine")?.optString("nodeId") }
        assertTrue("phone_policy.rs refuses it without a machine: $asked", asked.all { !it.isNullOrBlank() && it != ENV })
        assertFalse("No refusal in the chat", "not allowed" in chat.uiState.value.actionErrorMessage.orEmpty())
        assertEquals("Line 30", chat.texts().last())
    }

    // ---- The scripted computer ----

    private inner class Computer(val bridge: FakeNativeClientBridge, private val scope: TestScope, var log: List<JSONObject>) {
        lateinit var client: LiveGoatCoreClient
        lateinit var socketId: String
        var refuses: (FakeNativeClientBridge.SentRpc) -> Boolean = { false }
        /** The computer sends fewer lines than asked when they are long. */
        var pageLimit = 100
        /** Codes and messages the computer answers instead, as for the refusals of a Hub. */
        var errorFor: (FakeNativeClientBridge.SentRpc) -> Pair<String, String>? = { null }
        /** False for a host older than read_page.maxBytes, which ignores it. */
        var honorsMaxBytes = true
        private val answered = HashSet<String>()

        fun emit(frame: JSONObject) {
            bridge.emitInboundFrame(ENV, socketId, frame.toString())
            scope.runCurrent()
        }

        fun openChat(): GoatBotFullViewModel = GoatBotFullViewModel(client.goatBotFull(null, ENV)).also {
            it.load()
            pump()
        }

        fun sent(method: String) = bridge.sentRpcs.filter { it.method == method }

        fun pump() {
            scope.runCurrent()
            while (true) {
                val next = bridge.sentRpcs.firstOrNull { it.requestId !in answered } ?: return
                answered += next.requestId
                val answer = if (next.method == "read_page" && refuses(next)) null else answer(next)
                // A host never sends a frame over 8 MiB: the read is answered with payload_too_large (goat2-contracts limits.rs).
                val error = errorFor(next) ?: when {
                    answer == null -> "store_error" to "disk"
                    answer.length > HOST_FRAME_MAX_BYTES -> "payload_too_large" to "The page is too large."
                    else -> null
                }
                bridge.emitChange(
                    NativeClientChange(
                        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = next.environmentId, requestId = next.requestId,
                        method = next.method, ok = error == null, resultJson = if (error == null) answer else null,
                        errorCodeText = error?.first, errorMessage = error?.second, revision = 1_000L + answered.size,
                    ),
                )
                scope.runCurrent()
            }
        }

        /** The newest lines before `before`, at most `limit` and, with `maxBytes`, the ones that fit, but always one (page_budget.rs). */
        private fun answer(rpc: FakeNativeClientBridge.SentRpc): String {
            if (rpc.method != "read_page") return "{}"
            val params = JSONObject(rpc.paramsJson)
            val older = log.filter { it.getLong("seq") < rpc.before() }
            var lines = older.takeLast(minOf(params.getInt("limit"), pageLimit))
            if (honorsMaxBytes && params.has("maxBytes")) {
                val budget = params.getInt("maxBytes").coerceIn(4_096, 1_048_576)
                var used = 0
                lines = lines.asReversed().takeWhile { line ->
                    used += line.toString().length
                    used <= budget || used == line.toString().length
                }.asReversed()
            }
            return page(lines, hasMore = lines.size < older.size)
        }

        fun lines(lines: List<JSONObject>) =
            emit(JSONObject().put("type", "thread_event_batch").put("threadId", THREAD).put("lines", JSONArray(lines)))

        fun showBot() {
            val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", THREAD)
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))
            emit(JSONObject().put("type", "cards_reset").put("subId", "sub-cards"))
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot))
            emit(JSONObject().put("type", "cards_caught_up").put("subId", "sub-cards"))
        }

        /** Another connection takes the place of this one. */
        fun reconnect() {
            val cursor = log.last().getLong("seq").coerceAtMost(client.runtime.latestSeqForThread("$ENV::$THREAD"))
            emit(JSONObject().put("type", "thread_caught_up").put("threadId", THREAD).put("cursor", JSONObject().put("epoch", "e").put("seq", cursor)))
            socketId = "sock-second"
            client.runtime.pendingSockets[ENV] = socketId
            bridge.emitChange(
                NativeClientChange(
                    revision = 9_000L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = socketId, attachmentEpoch = 9L, connected = true,
                ),
            )
            hello()
            pump()
        }

        fun hello() = emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-1")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))),
        )
    }

    private fun TestScope.computer(log: List<JSONObject>, showsBot: Boolean = true, io: CoroutineDispatcher? = null): Computer {
        val pc = Computer(FakeNativeClientBridge(), this, log)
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
        pc.client = LiveGoatCoreClient(PenChannel.DEV, pc.bridge, store, io ?: UnconfinedTestDispatcher(testScheduler), clockMs = { NOW_MS + testScheduler.currentTime })
        runCurrent()
        pc.socketId = pc.bridge.openedManagedSockets.last().second.socketId
        pc.bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV, socketId = pc.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        pc.hello()
        if (showsBot) pc.showBot()
        pc.pump()
        return pc
    }

    private fun GoatBotFullViewModel.older(pc: Computer) {
        loadOlderHistory()
        pc.pump()
    }

    /** As a reader who keeps scrolling. */
    private fun GoatBotFullViewModel.readUpToTheStart(pc: Computer) {
        var loads = 0
        while (snapshot().hasMoreHistory && loads++ < 40) older(pc)
        assertFalse("The start was reached after $loads loads", snapshot().hasMoreHistory)
    }

    private fun GoatBotFullViewModel.snapshot(): GoatBotFullSnapshot = requireNotNull(uiState.value.snapshot) { "${uiState.value.loadState}" }
    private fun GoatBotFullViewModel.gaps() = snapshot().entries.count { it.id.startsWith("history-gap") }
    private fun GoatBotFullViewModel.asks() = snapshot().entries.count { it is GoatBotEntry.Approval }
    private fun GoatBotFullViewModel.texts(): List<String> = snapshot().entries.mapNotNull { (it as? GoatBotEntry.Bot)?.text }
    private fun FakeNativeClientBridge.SentRpc.before() = JSONObject(paramsJson).getLong("before")

    private fun messages(seqs: IntRange) = seqs.map { message(it) }
    private fun opened(seq: Int) = line(seq, "request.opened").put("requestId", "req-1").put("kind", "approval").put("summary", "Run ls").put("context", "ls -la")
    private fun resolved(seq: Int) = line(seq, "request.resolved").put("requestId", "req-1").put("outcome", "accept")
    private fun line(seq: Int, type: String) = JSONObject().put("seq", seq).put("type", type)
        .put("at", java.time.Instant.ofEpochMilli(NOW_MS - 10_000_000L + seq * 1_000L).toString())
    private fun message(seq: Int, text: String = "Line $seq", run: String? = null, id: String = "m-$seq") = line(seq, "item.completed").apply { run?.let { put("runId", it) } }
        .put("item", JSONObject().put("id", id).put("type", "assistant_message").put("status", "completed").put("text", text))
    private fun tool(seq: Int, output: String? = null) = line(seq, "item.completed")
        .put("item", JSONObject().put("id", "t-$seq").put("type", "command_execution").put("input", "ls").put("status", "completed").apply { output?.let { put("aggregatedOutput", it) } })
    private fun page(lines: List<JSONObject>, hasMore: Boolean) =
        JSONObject().put("threadId", THREAD).put("hasMore", hasMore).put("lines", JSONArray(lines)).toString()

    private companion object {
        const val ENV = "env-studio"
        const val THREAD = "thr-bot"
        const val NOW_MS = 1_797_768_000_000L
        const val HOST_FRAME_MAX_BYTES = 8 * 1024 * 1024
    }
}

/**
 * The client's background dispatcher in these tests: it runs what it is given at once, as [UnconfinedTestDispatcher] does,
 * and says whether the current code runs inside it. Which thread runs that code is the dispatcher's choice, Dispatchers.IO in
 * the app, so being inside it is what a test can prove here. Its name keeps the client's test-dispatcher behavior.
 */
@OptIn(InternalCoroutinesApi::class)
internal class BackgroundTestDispatcher(private val inner: CoroutineDispatcher) : CoroutineDispatcher(), Delay by (inner as Delay) {
    override fun isDispatchNeeded(context: CoroutineContext): Boolean = true

    override fun dispatch(context: CoroutineContext, block: Runnable) {
        depth.set(depth.get() + 1)
        try {
            block.run()
        } finally {
            depth.set(depth.get() - 1)
        }
    }

    companion object {
        private val depth = ThreadLocal.withInitial { 0 }

        fun isInside(): Boolean = depth.get() > 0
    }
}
