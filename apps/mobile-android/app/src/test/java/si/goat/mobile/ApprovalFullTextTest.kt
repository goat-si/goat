package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ThreadPageMerge
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * The computer cuts the summary of an approval at 200 characters without a mark (goat2-host-core engine_events.rs). The whole command, its
 * folder, the reason, the kind and the offered answers are only in the item. A person must never allow what the card does not show.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class ApprovalFullTextTest {
    private val thread = "env-1::thr-1"
    private val bridge = FakeNativeClientBridge()
    private val pages = ArrayDeque<Pair<JSONArray, Boolean>>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    @After
    fun tearDown() {
        scope.cancel()
        ThreadLogFactsStore.clearAllForTests()
    }

    private val command = "cd /srv/app && " + (1..12).joinToString(" && ") { "cp build/part-$it.tar dist/part-$it.tar" } + " && rm -rf /tmp/release\ncwd /srv/app"
    private val session = "Allow these commands for this session"

    private fun line(seq: Int, type: String) = JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)
    private fun item(seq: Int, run: String = "run-1", prompt: String = command) = line(seq, "item.completed").put("runId", run).put(
        "item",
        JSONObject().put("id", "approval:1").put("type", "approval_request").put("requestId", "codex:3:1").put("requestKind", "command").put("prompt", prompt)
            .put("reason", "Needs to write outside the project").put(
                "options",
                JSONArray(listOf("accept" to "Yes, run it", "acceptForSession" to session, "decline" to "No")
                    .map { (decision, label) -> JSONObject().put("decision", decision).put("label", label) }),
            ),
    )
    private fun request(seq: Int, run: String = "run-1", id: String = "req-1", prompt: String = command) = line(seq, "request.opened").put("runId", run)
        .put("requestId", id).put("itemId", "approval:1").put("kind", "approval").put("summary", prompt.take(200))

    private fun page(vararg lines: JSONObject, hasMore: Boolean = false) { pages.addLast(JSONArray(lines.toList()) to hasMore) }
    private var turnItem: JSONObject? = null

    private fun client(): LiveGoatCoreClient {
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> (if (pages.size > 1) pages.removeFirst() else pages.first()).let { (lines, more) -> true to JSONObject().put("threadId", "thr-1").put("lines", lines).put("hasMore", more).toString() }
                "get_turn_item" -> (turnItem != null) to JSONObject().put("item", turnItem ?: JSONObject()).toString()
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "phone_hello").put("environmentId", "env-1").toString())
        client.observeThread(thread)
        idle()
        return client
    }
    private fun idle() = repeat(20) { ShadowLooper.idleMainLooper() }
    private fun live(vararg lines: JSONObject) {
        bridge.emitInboundFrame("env-1", "sock-1", JSONObject().put("type", "thread_event_batch").put("threadId", "thr-1").put("lines", JSONArray(lines.toList())).toString())
        idle()
    }

    private fun card(client: LiveGoatCoreClient, verify: Beta25TestScreen.() -> Unit) {
        val controller = ThreadFeedController(thread, client, scope)
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    ProvideRichContent(RichContentScope(client, "env-1", "thr-1", "Mac")) {
                        val feed by controller.uiState.collectAsState()
                        ThreadPendingRequestSlot(feed, controller, "env-1", client, onStop = {})
                    }
                }
            }
        }
        try {
            screen.settle()
            screen.verify()
        } finally { screen.close() }
    }

    private fun Beta25TestScreen.assertWhole(text: String = command) {
        assertTrue("${texts()}", settleUntil { text in texts() })
        assertTrue("${texts()}", texts().containsAll(listOf("Run a command", "Needs to write outside the project", "Yes, run it", session, "No")))
        assertFalse("one request is one card", texts().any { it.endsWith("/ 2") })
    }
    private fun Beta25TestScreen.assertNothingToAllow() {
        assertTrue("${texts()}", texts().any { it == command.take(200) })
        assertTrue("${texts()}", texts().none { it.startsWith("Allow") || it.startsWith("Always") || it.startsWith("Yes") })
        assertTrue("${texts()}", has("Decline") && has(CUT))
    }
    private fun answers() = bridge.sentRpcs.filter { it.method == "resolve_request" }.map { JSONObject(it.paramsJson) }

    @Test
    fun theWholeCommandIsOnTheCard() {
        page(item(1), request(2))
        card(client()) {
            assertWhole()
            click("Yes, run it")
            assertEquals("req-1" to "accept", answers().single().let { it.getString("requestId") to it.getString("outcome") })
        }
    }

    @Test fun theRequestCanComeBeforeItsItem() { page(request(1), item(2)); card(client()) { assertWhole() } }

    @Test fun liveTogether() { page(line(1, "run.started").put("runId", "run-1")); val client = client(); live(item(2), request(3)); card(client) { assertWhole() } }

    @Test
    fun liveTheItemFirst() {
        page(line(1, "run.started").put("runId", "run-1"))
        val client = client()
        live(item(2))
        live(request(3))
        card(client) {
            assertWhole()
            click("Yes, run it")
            assertEquals("req-1", answers().single().getString("requestId"))
        }
    }

    @Test
    fun liveTheRequestFirst() {
        page(line(1, "run.started").put("runId", "run-1"))
        val client = client()
        live(request(2))
        live(item(3))
        card(client) { assertWhole() }
    }

    @Test
    fun afterOpeningTheThreadAgain() {
        page(line(1, "run.started").put("runId", "run-1"))
        val first = client()
        live(item(2), request(3))
        first.observeThread(thread)
        pages.clear()
        page(item(2), request(3))
        ThreadLogFactsStore.clearAllForTests()
        card(client()) { assertWhole() }
    }

    /** The items of every turn are counted anew. The command of another turn is worse than a cut one. */
    @Test
    fun theItemOfAnotherTurnIsNotTheOne() {
        page(item(1, run = "run-1", prompt = "git push --force"), request(5, run = "run-2"))
        card(client()) {
            assertNothingToAllow()
            assertFalse("${texts()}", texts().any { "git push" in it })
        }
    }

    @Test
    fun withoutItsItemACutCommandCannotBeAllowed() {
        page(request(5))
        val client = client()
        card(client) {
            assertNothingToAllow()
            click("Decline")
            assertEquals("decline", answers().single().getString("outcome"))
        }
    }

    @Test
    fun theWholeRequestCanBeLoaded() {
        page(request(5))
        turnItem = item(1).getJSONObject("item")
        card(client()) {
            assertNothingToAllow()
            click(LOAD)
            assertWhole()
            val asked = JSONObject(bridge.sentRpcs.single { it.method == "get_turn_item" }.paramsJson)
            assertEquals("approval:1" to "run-1", asked.getString("itemId") to asked.getString("runId"))
            click("Yes, run it")
            assertEquals("req-1", answers().single().getString("requestId"))
        }
    }

    @Test
    fun anOlderPageBringsTheItem() {
        page(request(5), hasMore = true)
        page(item(4))
        // A page with nothing but a request reads the one before it.
        card(client()) { assertWhole() }
        assertEquals(2, bridge.sentRpcs.count { it.method == "read_page" })
    }

    /** The thread is read again, and the fresh page begins between the item and its request. */
    @Test
    fun aFreshPageKeepsTheTextThatWasShown() {
        fun parsed(vararg lines: JSONObject) = LiveGoatCoreClientFeedParser.parseThreadPage(JSONObject().put("threadId", "thr-1").put("lines", JSONArray(lines.toList())).put("hasMore", true).toString())
        val shown = parsed(item(4), request(5)).items
        val fresh = parsed(request(5))
        val merged = ThreadPageMerge.items(fresh, shown, fresh.items.mapTo(HashSet()) { it.id }, "thr-1") { false }
        val approval = merged.mapNotNull { it.approval }.single()
        assertEquals("req-1" to command, approval.approvalId to approval.request?.detail)
        assertFalse(approval.request!!.isTextCut)
    }

    /** A short summary is the whole text, but nobody knows which answers the engine takes. */
    @Test
    fun aShortCommandWithoutItsItemOffersNoSession() {
        page(request(5, prompt = "ls -la"))
        card(client()) {
            assertTrue("${texts()}", texts().containsAll(listOf("ls -la", "Allow once", "Decline")))
            assertFalse("${texts()}", has("Allow session") || has(CUT))
        }
    }

    /** An agent's own approval has no item. An older computer cuts its summary too. */
    @Test
    fun anAgentsOwnCutApprovalCannotBeAllowed() {
        page(line(5, "request.opened").put("requestId", "ask-1").put("origin", "agent").put("kind", "approval").put("summary", command.take(200)))
        card(client()) { assertNothingToAllow(); assertFalse(has(LOAD)) }
    }

    @Test
    fun computerUseShowsAllOfItsText() {
        val words = "Allow computer use for Safari: " + "read the page and fill in the form, ".repeat(12) + "then buy the ticket"
        page(line(5, "request.opened").put("requestId", "cua_1").put("kind", "approval").put("summary", words.take(200))
            .put("item", JSONObject().put("id", "cua-item").put("type", "approval_request").put("requestKind", "permission").put("prompt", words)))
        card(client()) { assertTrue("${texts()}", words in texts() && has("Allow once") && !has(CUT)) }
    }

    private fun botChat(verify: Beta25TestScreen.() -> Unit) {
        val live = client()
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData),
            underlyingProvider = { live }, scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
        emit(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot", JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-1")))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2))
        val viewModel = GoatBotViewModelHolder().forBot(gated, "goat", "env-1")
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        val screen = Beta25TestScreen {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                    GoatBotChatScreen(
                        viewModel = viewModel, onBack = {}, onOpenArtifact = null, canOpenThread = { _, _ -> true }, onOpenThread = { _, _ -> },
                        richContentScope = RichContentScope(gated, "env-1", "thr-1", "Mac"),
                    )
                }
            }
        }
        try { screen.settle(); screen.verify() } finally { screen.close() }
    }

    @Test
    fun theBotChatShowsTheWholeCommand() {
        page(item(1), request(2))
        botChat { assertWhole() }
    }

    @Test
    fun theBotChatLoadsTheWholeCommand() {
        page(request(5))
        turnItem = item(1).getJSONObject("item")
        botChat {
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertNothingToAllow()
            click(LOAD)
            assertWhole()
        }
    }

    private companion object {
        const val CUT = "This text may be cut off. You can allow it once the whole request is shown."
        const val LOAD = "Load the whole request"
    }
}
