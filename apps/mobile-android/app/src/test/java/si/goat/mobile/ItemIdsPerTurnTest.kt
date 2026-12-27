package si.goat.mobile

import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.bots.chat.rememberGoatBotMessageJump
import si.goat.mobile.features.liveview.overlay.Wave11FHistoryHitAction
import si.goat.mobile.features.liveview.overlay.resolveWave11FHistoryHitAction
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.features.threads.detail.feedListIndexOf
import si.goat.mobile.features.threads.detail.findMessageRow
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.ThreadSearchReply
import si.goat.mobile.features.threads.list.matchedMessageId
import si.goat.mobile.features.threads.openQuestions

/** An engine can count its items anew after a restart, so a later turn uses the ids of an earlier one. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ItemIdsPerTurnTest {
    private val bridge = FakeNativeClientBridge()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val page = JSONArray()
    private var threadId = "thr-1"

    @After
    fun clear() {
        ThreadLogFactsStore.clearAllForTests()
        scope.cancel()
    }

    private fun line(seq: Int, type: String, run: String?) = JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type).putOpt("runId", run)
    private fun reply(seq: Int, run: String?, text: String) =
        line(seq, "item.completed", run).put("item", JSONObject().put("id", "said-1").put("type", "assistant_message").put("threadId", threadId).put("text", text))
    private fun question(run: String, text: String, option: String) = JSONObject().put("id", "ask-1").put("type", "user_input_request").put("threadId", threadId)
        .put("questions", JSONArray().put(JSONObject().put("id", "q").put("question", text).put("options", JSONArray().put(JSONObject().put("label", option).put("value", "$option of $run")))))

    /** One turn as the log has it: a message, a question with its answer, and a reply. Every turn uses the item ids "ask-1" and "said-1". */
    private fun turn(first: Int, n: Int, isAnswered: Boolean = true): List<JSONObject> = listOfNotNull(
        line(first, "input.accepted", null).put("inputId", "in-$n").put("text", "Message $n").put("from", JSONObject().put("kind", "user")),
        line(first + 1, "run.started", "run-$n").put("inputIds", JSONArray().put("in-$n")),
        line(first + 2, "item.completed", "run-$n").put("item", question("run-$n", "Question $n?", "Option $n")),
        line(first + 3, "request.opened", "run-$n").put("requestId", "req-$n").put("itemId", "ask-1").put("kind", "question").put("summary", "Question $n?"),
        if (isAnswered) line(first + 4, "request.resolved", null).put("requestId", "req-$n").put("outcome", "answered").put("answers", JSONObject().put("q", "Own words $n")) else null,
        if (isAnswered) reply(first + 5, "run-$n", "Turn $n") else null,
        if (isAnswered) line(first + 6, "run.finished", "run-$n").put("outcome", "completed") else null,
    )

    private fun client(): LiveGoatCoreClient {
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") JSONObject().put("threadId", threadId).put("lines", page).put("hasMore", false).toString() else "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        return client
    }
    private fun emit(frame: JSONObject) {
        bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
        idle()
    }
    private fun idle() = repeat(20) { ShadowLooper.idleMainLooper() }
    private fun live(lines: List<JSONObject>) = lines.forEach { emit(JSONObject().put("type", "thread_event_batch").put("threadId", threadId).put("lines", JSONArray().put(it))) }
    private fun LiveGoatCoreClient.rows(): List<ThreadFeedItem> {
        val flow = observeThread("env-1::$threadId")
        idle()
        return flow.value!!.items.asReversed()
    }

    private fun shown(rows: List<ThreadFeedItem>) = rows.mapNotNull { row ->
        when (row.kind) {
            ThreadMessageKind.USER, ThreadMessageKind.ASSISTANT -> row.body
            ThreadMessageKind.ASK -> "${row.ask!!.askId} ${row.ask!!.question} ${row.ask!!.options} ${row.ask!!.selectedAnswer}"
            else -> null
        }
    }
    private val bothTurns = (1..2).flatMap { listOf("Message $it", "req-$it Question $it? [Option $it] Own words $it", "Turn $it") }
    private fun assertBothTurns(rows: List<ThreadFeedItem>) {
        assertEquals(bothTurns, shown(rows))
        assertEquals("every row has an id of its own", rows.size, rows.map { it.id }.toSet().size)
    }

    @Test
    fun bothTurnsStayWhenTheThreadIsOpened() {
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        assertBothTurns(client().rows())
    }

    @Test
    fun bothTurnsStayWhenTheyComeLive() {
        turn(1, 1).forEach(page::put)
        val client = client()
        client.rows()
        live(turn(8, 2))
        assertBothTurns(client.rows())
    }

    @Test
    fun bothTurnsStayWhenTheOlderOneIsReadLater() {
        fun parsed(lines: List<JSONObject>) = LiveGoatCoreClientFeedParser.parseThreadPage(JSONObject().put("threadId", threadId).put("lines", JSONArray(lines)).put("hasMore", false).toString()).items
        val newest = parsed(turn(8, 2))
        val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(newest, parsed(turn(1, 1)).asReversed())
        assertBothTurns(merged.asReversed())
        // The same page once more changes nothing.
        assertBothTurns(LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(merged, parsed(turn(8, 2)).asReversed()).asReversed())
    }

    /** Found by the review: the second question showed the words and the options of the first. */
    @Test
    fun anOpenSecondQuestionOnOnePageIsItsOwn() {
        (turn(1, 1) + turn(8, 2, isAnswered = false)).forEach(page::put)
        val client = client()
        assertEquals(bothTurns.take(4) + "req-2 Question 2? [Option 2] null", shown(client.rows()))
        val open = client.observeThread("env-1::$threadId").value!!.openQuestions().single()
        assertEquals("req-2" to "Question 2?", open.requestId to open.questions.single().question)
        assertEquals(listOf("Option 2"), open.questions.single().options.map { it.label })
        assertEquals(CoreActionResult.Accepted, runBlocking { client.submitUserInput("env-1::$threadId", "req-2", mapOf("q" to listOf("Option 2 of run-2"))) })
        val sent = JSONObject(bridge.sentRpcs.single { it.method == "resolve_request" }.paramsJson)
        assertEquals("req-2", sent.getString("requestId"))
        assertEquals("Option 2 of run-2", sent.getJSONObject("answers").getString("q"))
    }

    private fun started(run: String) = emit(
        JSONObject().put("type", "item_started").put("threadId", threadId).put("runId", run)
            .put("item", JSONObject().put("id", "said-1").put("type", "assistant_message").put("threadId", threadId).put("text", "")),
    )
    private fun append(run: String, text: String, offset: Int) = emit(
        JSONObject().put("type", "text_append").put("subId", "s").put("threadId", threadId).put("runId", run).put("itemId", "said-1").put("streamKind", "assistant_text").put("offset", offset).put("text", text),
    )

    @Test
    fun anItemThatIsWrittenInASecondTurnIsOneEntry() {
        turn(1, 1).forEach(page::put)
        val client = client()
        client.rows()
        val second = turn(8, 2)
        live(second.take(2))
        started("run-2")
        append("run-2", "Turn", 0)
        val written = client.rows().filter { it.kind == ThreadMessageKind.ASSISTANT }
        assertEquals("the first reply stays while the second is written", 2, written.size)
        assertEquals("Turn 1", written.first().body)
        append("run-2", " 2", 4)
        live(second.drop(2))
        val done = client.rows().filter { it.kind == ThreadMessageKind.ASSISTANT }
        assertEquals(listOf("Turn 1", "Turn 2"), done.map { it.body })
        assertEquals("the row keeps its id, so the list does not jump", written.last().id, done.last().id)
    }

    @Test
    fun anUpdateWithinOneTurnChangesItsEntry() {
        turn(1, 1).forEach(page::put)
        val client = client()
        client.rows()
        live(turn(8, 2))
        live(listOf(reply(18, "run-2", "Turn 2, corrected")))
        assertEquals(listOf("Turn 1", "Turn 2, corrected"), client.rows().filter { it.kind == ThreadMessageKind.ASSISTANT }.map { it.body })
    }

    @Test
    fun anEntryWithoutATurnJoinsTheOneItMeans() {
        turn(1, 1).forEach(page::put)
        val client = client()
        client.rows()
        live(listOf(reply(8, null, "Turn 1, corrected")))
        assertEquals(listOf("Turn 1, corrected"), client.rows().filter { it.kind == ThreadMessageKind.ASSISTANT }.map { it.body })
    }

    /** A request that does not say its turn is joined by its words, also when an older turn has the item id. */
    @Test
    fun aRequestWithoutATurnStillJoinsItsReusedItem() {
        turn(1, 1).forEach(page::put)
        val client = client()
        client.rows()
        live(listOf(line(8, "run.started", "run-2")))
        val asked = question("run-2", "Question 2?", "Option 2")
        live(listOf(line(9, "request.opened", null).put("requestId", "req-2").put("itemId", "ask-1").put("kind", "question").put("summary", "Question 2?").put("restartQuestions", asked.getJSONArray("questions"))))
        emit(JSONObject().put("type", "item_started").put("threadId", threadId).put("runId", "run-2").put("item", asked))
        assertEquals(listOf("req-2 Question 2? [Option 2] null"), shown(client.rows()).filter { "Question 2" in it })
    }

    /** The computer knows its own item id and never the one of the row. */
    @Test
    fun theDetailsOfARowAreAskedForByItemAndTurn() {
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        val client = client()
        val replies = client.rows().filter { it.kind == ThreadMessageKind.ASSISTANT }
        replies.forEach { runBlocking { client.getTurnItem("env-1::$threadId", it.id, null) } }
        val asked = bridge.sentRpcs.filter { it.method == "get_turn_item" }.map { JSONObject(it.paramsJson) }
        assertEquals(listOf("said-1", "said-1"), asked.map { it.getString("itemId") })
        assertEquals("run-2", asked.last().optString("runId"))
    }

    private fun botChat(verify: (() -> List<String>) -> Unit) {
        botChatWith { shown, _ -> verify(shown) }
    }

    private fun botChatWith(verify: Beta25TestScreen.(() -> List<String>, GoatBotFullViewModel) -> Unit) {
        threadId = "thr-bot"
        val live = client()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        emit(
            JSONObject().put("type", "bot_changed").put("subId", "cards-1")
                .put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", threadId)),
        )
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2))
        val viewModel = GoatBotViewModelHolder().forBot(gated, "goat", "env-1")
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    GoatBotChatScreen(viewModel = viewModel, onBack = {}, onOpenArtifact = null, canOpenThread = { _, _ -> true }, onOpenThread = { _, _ -> })
                    rememberGoatBotMessageJump(viewModel, threadId)?.let { jumpedTo = it }
                }
            }
        }
        val shown = {
            idle()
            viewModel.uiState.value.snapshot?.entries.orEmpty().also { entries -> assertEquals(entries.size, entries.map { it.rowKey }.toSet().size) }.mapNotNull { entry ->
                when (entry) {
                    is GoatBotEntry.User -> entry.text
                    is GoatBotEntry.Bot -> listOfNotNull(entry.text, entry.answeredText).joinToString(" ")
                    is GoatBotEntry.Approval -> "${entry.request.requestId} ${entry.request.detail}"
                    else -> null
                }
            }
        }
        try { screen.verify(shown, viewModel) } finally { screen.close() }
    }
    private var jumpedTo: String? = null
    private val bothInBotChat = (1..2).flatMap { listOf("Message $it", "Question $it? Own words $it", "Turn $it") }

    @Test
    fun aBotChatKeepsBothTurnsWhenItIsOpened() {
        threadId = "thr-bot"
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        botChat { shown -> assertEquals(bothInBotChat, shown()) }
    }

    @Test
    fun aBotChatKeepsBothTurnsWhenTheyComeLive() {
        threadId = "thr-bot"
        turn(1, 1).forEach(page::put)
        botChat { shown ->
            assertTrue("${shown()}", "Turn 1" in shown())
            live(turn(8, 2))
            assertEquals(bothInBotChat, shown())
        }
    }

    /** An open request must never stand under the command of another turn. */
    @Test
    fun aBotChatShowsTheCommandOfTheTurnThatAsks() {
        threadId = "thr-bot"
        fun approval(first: Int, n: Int, command: String) = listOf(
            line(first, "run.started", "run-$n").put("inputIds", JSONArray()),
            line(first + 1, "item.completed", "run-$n").put(
                "item", JSONObject().put("id", "approval:1").put("type", "approval_request").put("requestId", "codex:$n:1").put("requestKind", "command").put("prompt", command),
            ),
            line(first + 2, "request.opened", "run-$n").put("requestId", "req-$n").put("itemId", "approval:1").put("kind", "approval").put("summary", command),
        )
        val first = approval(1, 1, "git push --force") + line(4, "request.resolved", null).put("requestId", "req-1").put("outcome", "accept") +
            line(5, "run.finished", "run-1").put("outcome", "completed")
        // The item of the second turn can be missing: on an older page, or still on its way.
        for ((isLive, hasItem) in listOf(false to true, true to true, false to false, true to false)) {
            while (page.length() > 0) page.remove(0)
            ThreadLogFactsStore.clearAllForTests()
            val second = approval(6, 2, "ls").filter { hasItem || !it.has("item") }
            (if (isLive) first else first + second).forEach(page::put)
            botChat { shown ->
                if (isLive) live(second)
                assertEquals("live: $isLive, with its item: $hasItem", listOf("req-2 ls"), shown().filter { it.startsWith("req-") })
            }
        }
    }

    /** The computer names a hit by its item and its turn (thread_search.rs). */
    private fun hit(n: Int): String = matchedMessageId(
        ThreadSearchReply.parse(
            JSONObject().put("searchThreads", JSONObject().put("matches", JSONArray().put(
                JSONObject().put("threadId", threadId).put("messageId", "said-1").put("runId", "run-$n").put("source", "assistant").put("snippet", "Turn $n"),
            ))).toString(),
            "env-1",
        )!!.matches.single(),
    )!!

    @Test
    fun aSearchHitOpensTheReplyOfItsTurn() {
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        val client = client()
        client.rows()
        val controller = ThreadFeedController("env-1::$threadId", client, scope)
        idle()
        for (n in 1..2) {
            var index: Int? = null
            scope.launch { index = controller.findMessageRow(hit(n)) }
            idle()
            val rows = controller.uiState.value.rows
            val shown = rows.filterIsInstance<ThreadFeedRow.Message>().single { row -> feedListIndexOf(rows) { it === row } == index }
            assertEquals("Turn $n", shown.message.item.body)
        }
    }

    @Test
    fun aSearchHitInTheOpenThreadIsTheRowOfItsTurn() {
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        val items = client().rows()
        for (n in 1..2) {
            val found = HistorySearchHit("env-1::$threadId", "Thread", HistoryHitSource.ASSISTANT, "Turn $n", messageId = hit(n), environmentId = "env-1")
            val action = resolveWave11FHistoryHitAction("env-1", threadId, items, found) { true }
            assertEquals("Turn $n", items[(action as Wave11FHistoryHitAction.JumpInThread).scrollIndex].body)
        }
    }

    /** The find of a thread names the turn of a message of the person too, and that message has only its own id. */
    @Test
    fun aHitOnAMessageOfThePersonIsFoundWithItsTurn() {
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        val items = client().rows()
        val message = items.first { it.body == "Message 2" }.id
        assertEquals(message, ThreadItemIds.rowOf(threadId, ThreadItemIds.wanted(message, "run-2")))
    }

    @Test
    fun aSearchHitOpensTheReplyOfItsTurnInABotChat() {
        threadId = "thr-bot"
        (turn(1, 1) + turn(8, 2)).forEach(page::put)
        botChatWith { shown, viewModel ->
            assertEquals(bothInBotChat, shown())
            for (n in 1..2) {
                jumpedTo = null
                ThreadPendingJumps.request(threadId, hit(n))
                assertTrue("a jump to turn $n", settleUntil { jumpedTo != null })
                assertEquals("Turn $n", viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Bot>().single { it.id == jumpedTo }.text)
                assertTrue("the jump ends", settleUntil { ThreadPendingJumps.requests.value.isEmpty() })
            }
        }
    }
}
