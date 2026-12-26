package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.inbox.InboxQueueViewModel
import si.goat.mobile.features.inbox.InboxRequestBody
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.askText
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * An agent's question has a summary of at most 200 characters and a context. A longer question ends with an ellipsis, and all of it stands in
 * the context (goat2-host-mcp-dispatch attachments_requests.rs, shown_ask). The person sees the whole text, and everything only once.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class QuestionContextTest {
    private val bridge = FakeNativeClientBridge()
    private val scope by lazy { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        ThreadLogFactsStore.clearAllForTests()
    }

    @After
    fun tearDown() {
        scope.cancel()
        ThreadLogFactsStore.clearAllForTests()
        Dispatchers.resetMain()
    }

    private val whole = "Which of the two release trains should carry the new pairing screen, " + "given that the first one closes at noon and the second one next week, ".repeat(3) + "and who tells the testers?"
    private val cut = whole.take(180).trimEnd() + "…"
    private val reason = "The build goes out at noon."
    private val short = "Which name?"

    private fun request(kind: String, summary: String, context: String?, change: JSONObject.() -> Unit = {}) = JSONObject().put("v", 1).put("seq", 3).put("at", Beta26Computer.AT)
        .put("type", "request.opened").put("origin", "agent").put("requestId", "ask-1").put("kind", kind).put("runId", "run-1").put("summary", summary).putOpt("context", context).apply(change)
    private fun options() = JSONArray(listOf("a" to "Canary", "b" to "Stable").map { (id, label) -> JSONObject().put("id", id).put("label", label) })
    private fun question(text: String) = JSONArray().put(JSONObject().put("id", "q").put("header", "").put("question", text).put("options", JSONArray().put(JSONObject().put("label", "Canary").put("value", "c"))))

    private fun client(line: JSONObject): LiveGoatCoreClient {
        val page = JSONObject().put("lines", JSONArray().put(line)).put("hasMore", false).toString()
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "read_page") page else "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        return client
    }
    private fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.toString())

    private fun thread(line: JSONObject, verify: Beta25TestScreen.() -> Unit) {
        val client = client(line)
        client.observeThread("env-1::thr-1")
        repeat(20) { ShadowLooper.idleMainLooper() }
        val controller = ThreadFeedController("env-1::thr-1", client, scope)
        show(verify) {
            ProvideRichContent(RichContentScope(client, "env-1", "thr-1", "Mac")) {
                val feed by controller.uiState.collectAsState()
                ThreadPendingRequestSlot(feed, controller, "env-1", client, onStop = {})
            }
        }
    }

    private fun botChat(line: JSONObject, verify: Beta25TestScreen.() -> Unit) {
        val live = client(line)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        emit(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-1")))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2))
        val viewModel = GoatBotViewModelHolder().forBot(gated, "goat", "env-1")
        show(verify) { GoatBotChatScreen(viewModel = viewModel, onBack = {}, onOpenArtifact = null, canOpenThread = { _, _ -> true }, onOpenThread = { _, _ -> }) }
    }

    private fun show(verify: Beta25TestScreen.() -> Unit, content: @androidx.compose.runtime.Composable () -> Unit) {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() } } }
        try { screen.settle(); screen.verify() } finally { screen.close() }
    }

    private fun Beta25TestScreen.assertOnce(vararg parts: String) {
        for (part in parts) {
            assertTrue("$part in ${texts()}", settleUntil { texts().any { part in it } })
            assertEquals("$part in ${texts()}", 1, texts().joinToString("\n").split(part).size - 1)
        }
        assertTrue("${texts()}", texts().none { it.contains("…") || it == CUT })
    }

    /** An older computer sets no mark and puts nothing whole into the context, and a context can be cut itself. */
    private val mayBeCut = listOf(whole.take(200) to "$whole And more.", cut to null, cut to "As we said: $whole And more.", short to "x".repeat(4_000))

    private fun Beta25TestScreen.assertHint(summary: String, context: String?) {
        assertTrue("${texts()}", settleUntil { has(CUT) })
        val all = texts().joinToString("\n")
        assertTrue("both are there: $all", summary.trim() in all && context.orEmpty().trim() in all)
    }

    @Test
    fun aQuestionThatMayBeCutSaysSoAndCanBeAnsweredInTheThread() {
        for ((summary, context) in mayBeCut) {
            ThreadLogFactsStore.clearAllForTests()
            thread(request("decision", summary, context) { put("options", options()) }) {
                assertHint(summary, context)
                click("Canary")
                assertTrue("${texts()}", settleUntil { isEnabled("Submit answers") })
            }
        }
    }

    @Test
    fun aQuestionThatMayBeCutSaysSoAndCanBeAnsweredInTheBotChat() {
        for ((summary, context) in mayBeCut) {
            ThreadLogFactsStore.clearAllForTests()
            botChat(request("decision", summary, context) { put("options", options()) }) {
                assertHint(summary, context)
                click("Canary")
                assertTrue("${texts()}", settleUntil { isEnabled("Send answer") })
            }
        }
    }

    @Test fun aLongQuestionIsWholeInTheThread() = thread(request("question", cut, whole)) { assertOnce(whole) }
    @Test fun aLongQuestionIsWholeInTheBotChat() = botChat(request("question", cut, whole)) { assertOnce(whole) }
    @Test fun theReasonStandsUnderTheQuestionInTheThread() = thread(request("question", short, reason)) { assertOnce(short, reason) }
    @Test fun theReasonStandsUnderTheQuestionInTheBotChat() = botChat(request("question", short, reason)) { assertOnce(short, reason) }
    @Test fun aLongDecisionIsWholeInTheThread() = thread(request("decision", cut, "$whole\n\n$reason") { put("options", options()) }) { assertOnce(whole, reason, "Canary") }
    @Test fun aLongDecisionIsWholeInTheBotChat() = botChat(request("decision", cut, "$whole\n\n$reason") { put("options", options()) }) { assertOnce(whole, reason, "Canary") }
    @Test fun aQuestionWithChoicesHasItsReasonInTheThread() = thread(request("question", short, reason) { put("questions", question(short)) }) { assertOnce(short, reason, "Canary") }
    @Test fun aQuestionWithChoicesHasItsReasonInTheBotChat() = botChat(request("question", short, reason) { put("questions", question(short)) }) { assertOnce(short, reason, "Canary") }
    @Test fun aContextThatRepeatsTheQuestionIsNotShownTwice() = thread(request("question", cut, "$whole\n\n$reason") { put("questions", question(whole)) }) { assertOnce(whole, reason) }

    /** With the request read from its thread, and with the list alone. A question that is only a summary is always read first. */
    private fun TestScope.inbox(line: JSONObject, isListEnough: Boolean = true, verify: Beta25TestScreen.() -> Unit) {
        for (hasThread in if (isListEnough) listOf(true, false) else listOf(true)) {
            val pc = Beta26Computer.start(this)
            val kind = line.getString("kind")
            if (hasThread) pc.pages["thr-w"] = Beta26Computer.page("thr-w", line)
            val questions = line.optJSONArray("questions") ?: JSONArray()
            pc.inbox(
                JSONObject().put("id", "${if (kind == "decision") "decision" else "pending"}:thr-w:ask-1").put("kind", kind).put("source", if (kind == "decision") "decision" else "pending_request")
                    .put("title", line.getString("summary")).put("context", line.optString("context")).put("from", JSONObject().put("threadId", "thr-w").put("threadTitle", "Builder")).put("status", "open")
                    .put("options", line.optJSONArray("options") ?: JSONArray()).put("createdAt", Beta26Computer.AT).put("updatedAt", Beta26Computer.AT)
                    .put("dock", JSONObject().put("threadId", "thr-w").put("requestId", "ask-1"))
                    .put("pending", JSONObject().put("threadId", "thr-w").put("requestId", "ask-1").put("questions", questions)),
            )
            pc.pump()
            val vm = InboxQueueViewModel(pc.client, scope)
            show({ pc.pump(); settle(); verify() }) {
                val queue by pc.client.inboxQueue.collectAsState()
                val actions by vm.actions.collectAsState()
                queue.items.firstOrNull()?.let { InboxRequestBody(it, true, vm, actions, onApprove = {}, onOpenThread = {}) }
            }
        }
    }

    @Test fun aQuestionWithChoicesHasItsReasonInTheInbox() = runTest { inbox(request("question", short, reason) { put("questions", question(short)) }) { assertOnce(short, reason, "Canary") } }
    @Test fun aLongDecisionIsWholeInTheInbox() = runTest { inbox(request("decision", cut, "$whole\n\n$reason") { put("options", options()) }) { assertOnce(whole, reason, "Canary") } }
    @Test fun aLongQuestionIsWholeInTheInbox() = runTest { inbox(request("question", cut, whole), isListEnough = false) { assertOnce(whole) } }

    @Test
    fun aQuestionThatMayBeCutSaysSoInTheInbox() = runTest {
        for ((summary, context) in mayBeCut) inbox(request("decision", summary, context) { put("options", options()) }) { assertHint(summary, context) }
    }

    /** The same beginning is not the same question. */
    @Test
    fun aContextThatOnlyBeginsLikeTheQuestionLeavesItThere() {
        assertEquals("Ship\n\nShipping costs rise", askText("Ship", "Shipping costs rise"))
        assertEquals("Ship it? Yes or no.", askText("Ship it?", "Ship it? Yes or no."))
        assertEquals("Only a context", askText("", "Only a context"))
        assertEquals("Cut here…\n\nSomething else", askText("Cut here…", "Something else"))
        assertEquals("$cut\n\nBefore: $whole", askText(cut, "Before: $whole"))
        assertEquals(whole, askText(cut, whole))
    }

    private companion object {
        const val CUT = "This text may be incomplete."
    }
}
