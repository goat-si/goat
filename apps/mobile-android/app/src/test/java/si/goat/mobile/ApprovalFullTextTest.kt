package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ThreadPageMerge
import si.goat.mobile.core.rpc.ThreadPageState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.bots.work.BotTypedApprovalComposer
import si.goat.mobile.features.bots.work.BotTypedChatApprovalSender
import si.goat.mobile.features.bots.work.ChatApprovalAnswer
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.contextHasAll
import si.goat.mobile.features.threads.hasLogGap
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadPendingRequestSlot
import si.goat.mobile.features.threads.detail.ThreadTypedApproval
import si.goat.mobile.features.threads.detail.TypedApprovalAnswer
import si.goat.mobile.features.threads.mayBeCutSummary
import si.goat.mobile.features.threads.openApprovals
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
    private fun parsed(vararg lines: JSONObject) =
        LiveGoatCoreClientFeedParser.parseThreadPage(JSONObject().put("threadId", "thr-1").put("lines", JSONArray(lines.toList())).put("hasMore", true).toString())

    private fun client(): LiveGoatCoreClient {
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> (if (pages.size > 1) pages.removeFirst() else pages.first()).let { (lines, more) -> true to JSONObject().put("threadId", "thr-1").put("lines", lines).put("hasMore", more).toString() }
                // command_value_core.rs names it "turnItem".
                "get_turn_item" -> (turnItem != null) to JSONObject().put("turnItem", turnItem ?: JSONObject()).toString()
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
    private fun Beta25TestScreen.assertNothingToAllow(shown: String = command.take(200)) {
        assertTrue("${texts()}", texts().any { it == shown })
        assertTrue("${texts()}", texts().none { it.startsWith("Allow") || it.startsWith("Always") || it.startsWith("Yes") })
        assertTrue("${texts()}", (has("Decline") || has("No")) && has(CUT))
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
        val shown = parsed(item(4), request(5)).items
        val fresh = parsed(request(5))
        val merged = ThreadPageMerge.items(fresh, shown, fresh.items.mapTo(HashSet()) { it.id }, "thr-1") { false }
        val approval = merged.mapNotNull { it.approval }.single()
        assertEquals("req-1" to command, approval.approvalId to approval.request?.detail)
        assertFalse(approval.request!!.isTextCut)
    }

    /** A short summary says nothing of the reason, the folder and the engine's own answers. Those are only in the item. */
    @Test
    fun aShortSummaryWithoutItsItemCannotBeAllowed() {
        page(request(5).put("summary", "Screen tool"))
        turnItem = item(1).getJSONObject("item")
        val client = client()
        val shown = client.observeThread(thread).value!!.openApprovals().single()
        assertEquals(TypedApprovalAnswer.NeedsTap, runBlocking { ThreadTypedApproval.answer(client, thread, "yes", shown) { true } })
        assertTrue(answers().isEmpty())
        card(client) {
            assertNothingToAllow("Screen tool")
            click(LOAD)
            assertWhole()
            click("Yes, run it")
            assertEquals("req-1", answers().single().getString("requestId"))
        }
    }

    /** Not even when the context has all of the summary: the answers of the engine are still missing. */
    @Test
    fun aContextDoesNotStandInForTheItem() {
        page(request(5).put("summary", marked).put("context", command))
        card(client()) {
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertTrue("${texts()}", texts().none { it.startsWith("Allow") } && has("Decline") && has(LOAD))
        }
    }

    @Test
    fun theBotChatAllowsNothingWithoutTheItem() {
        page(request(5).put("summary", "Screen tool"))
        botChat {
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertTrue("${texts()}", texts().none { it.startsWith("Allow") } && has("Decline") && has(LOAD))
        }
    }

    /** Pi ends a long tool input with this line (pi-goat-mcp-extension.ts, toolInputSummary). Nobody has the rest. */
    private val piMark = "\n... 812 more characters not shown (sha256 " + "0f".repeat(32) + ")"
    private val piCut = "{\n  \"command\": \"" + "make all && ".repeat(60).trimEnd() + piMark

    @Test
    fun aTextThatTheEngineCutCannotBeAllowed() {
        page(item(1, prompt = piCut), request(2, prompt = piCut))
        card(client()) {
            assertNothingToAllow(piCut)
            assertFalse("there is nothing to load: ${texts()}", has(LOAD))
            click("No")
            assertEquals("decline", answers().single().getString("outcome"))
        }
    }

    @Test
    fun theBotChatAllowsNothingThatTheEngineCut() {
        page(item(1, prompt = piCut), request(2, prompt = piCut))
        botChat {
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertNothingToAllow(piCut)
            assertFalse("${texts()}", has(LOAD))
        }
    }

    /** Loading shows what there is, once, and does not ask to load again. */
    @Test
    fun loadingATextThatTheEngineCutEndsThere() {
        page(request(5).put("summary", "Screen tool"))
        turnItem = item(1, prompt = piCut).getJSONObject("item")
        card(client()) {
            assertNothingToAllow("Screen tool")
            click(LOAD)
            assertTrue("${texts()}", settleUntil { piCut in texts() })
            assertNothingToAllow(piCut)
            assertFalse("${texts()}", has(LOAD) || has("The whole request could not be loaded. Open it on your computer."))
            assertEquals(1, bridge.sentRpcs.count { it.method == "get_turn_item" })
        }
    }

    /** The words count only as the last line. A command may print them. */
    @Test
    fun theLineOfTheEngineCountsOnlyAtTheEnd() {
        val asked = "cat log.txt" + piMark + "\necho done"
        page(item(1, prompt = asked), request(2, prompt = "cat log.txt"))
        card(client()) { assertWhole(asked) }
    }

    @Test
    fun aReasonWithAGapCannotBeAllowed() {
        fun withReason(reason: String) = item(1).apply { getJSONObject("item").put("reason", reason) }
        val gap = "The old release\n… [70000 bytes left out] …\nis in the way"
        page(withReason(gap), request(2))
        turnItem = withReason(gap).getJSONObject("item")
        card(client()) {
            assertNothingToAllow(command)
            click(LOAD)
            assertTrue("${texts()}", settleUntil { has("The whole request could not be loaded. Open it on your computer.") })
            assertNothingToAllow(command)
            turnItem = item(1).getJSONObject("item")
            click(LOAD)
            assertWhole()
        }
        ThreadLogFactsStore.clearAllForTests()
        pages.clear()
        page(withReason("Screen input" + piMark), request(2))
        card(client()) {
            assertNothingToAllow(command)
            assertFalse("the engine cut it: ${texts()}", has(LOAD))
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

    /** A newer computer cuts at a space near the end and marks it (cut_with_ellipsis), so the summary has fewer than 200 characters. */
    private val marked = command.take(165).trimEnd() + "…"
    private fun agentAsks(summary: String, context: String? = null) =
        line(5, "request.opened").put("requestId", "ask-1").put("origin", "agent").put("kind", "approval").put("summary", summary).putOpt("context", context)

    @Test
    fun aSummaryWithItsMarkCannotBeAllowed() {
        page(request(5, prompt = command).put("summary", marked))
        card(client()) { assertNothingToAllow(marked) }
    }

    @Test
    fun aShortTextMayEndWithAnEllipsis() {
        page(agentAsks("Continue with the release…"))
        card(client()) { assertTrue("${texts()}", has("Allow once") && !has(CUT)) }
    }

    /** The context has all of it, in front of what the agent explains. The cut text above it would only say it twice. */
    @Test
    fun theWholeTextInTheContextCanBeAllowed() {
        page(agentAsks(marked, "$command\n\nThe disk is full."))
        card(client()) {
            assertTrue("${texts()}", settleUntil { has("Allow once") })
            assertFalse("${texts()}", has(CUT) || texts().any { marked in it })
            assertTrue("${texts()}", texts().any { command in it && "The disk is full." in it })
        }
    }

    @Test
    fun aContextWithoutTheWholeTextDoesNotHelp() {
        for (context in listOf(
            "The disk is full.", command.take(165).trimEnd(), command + " ".repeat(2) + "x".repeat(4_000 - command.length - 2),
            (command + " and more".repeat(400)).take(3_700).trimEnd() + "…", command.replace(" && ", "  &&  "),
        )) {
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(agentAsks(marked, context))
            card(client()) {
                assertTrue("${texts()}", settleUntil { has(CUT) })
                assertTrue("${texts()}", texts().none { it.startsWith("Allow") } && has("Decline"))
            }
        }
    }

    /** What is approved can stand in the context alone. A context that is cut then hides its end as a summary would. */
    @Test
    fun aShortSummaryDoesNotMakeACutContextWhole() {
        val long = command + " && echo done".repeat(400)
        for (summary in listOf("Run this script?", "Request")) for (context in listOf(long.take(4_000), long.take(3_300).trimEnd() + "…")) {
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(agentAsks(summary, context))
            card(client()) {
                assertTrue("${texts()}", settleUntil { has(CUT) })
                assertTrue("${texts()}", texts().none { it.startsWith("Allow") } && has("Decline") && texts().any { summary in it })
            }
        }
        ThreadLogFactsStore.clearAllForTests()
        pages.clear()
        page(agentAsks("Run this script?", command))
        card(client()) { assertTrue("${texts()}", settleUntil { has("Allow once") } && command in texts() && has("Run this script?") && !has(CUT)) }
    }

    /** Loading the item does not bring the rest of the context. */
    @Test
    fun aCutContextStaysCutBesideAWholeItem() {
        page(item(1), request(2).put("context", "x".repeat(4_000)))
        card(client()) {
            assertTrue("${texts()}", settleUntil { has(CUT) })
            assertTrue("${texts()}", texts().none { it == "Yes, run it" || it == session } && has("No") && !has(LOAD))
        }
    }

    /** Only a marked summary with its text at the beginning of the context is proof. A detail can repeat the start and go on in another way. */
    @Test
    fun aTextThatStandsLaterInTheContextHidesNothing() {
        for ((summary, context) in listOf(marked to "As we said: $command\n\nThe disk is full.", command.take(200) to "$command\n\nThe disk is full.", command.take(200) to "Background first. $command and more")) {
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(agentAsks(summary, context))
            card(client()) {
                assertTrue("${texts()}", settleUntil { has(CUT) })
                assertTrue("both are there: ${texts()}", texts().any { it == summary.trim() } && texts().any { it == context })
                assertTrue("${texts()}", texts().none { it.startsWith("Allow") })
            }
        }
    }

    /** The log keeps the start and the end of a very long text and says how much it left out (goat2-thread-store blob/fit.rs). */
    private val middleLeftOut = command.take(60) + "\n… [70000 bytes left out] …\n" + command.takeLast(60)

    @Test
    fun aCommandWithoutItsMiddleCannotBeAllowed() {
        page(item(1, prompt = middleLeftOut), request(2))
        turnItem = item(1, prompt = middleLeftOut).getJSONObject("item")
        card(client()) {
            assertNothingToAllow(middleLeftOut)
            click(LOAD)
            assertTrue("${texts()}", settleUntil { has("The whole request could not be loaded. Open it on your computer.") })
            assertNothingToAllow(middleLeftOut)
            turnItem = item(1).getJSONObject("item")
            click(LOAD)
            assertWhole()
            click("Yes, run it")
            assertEquals("req-1", answers().single().getString("requestId"))
        }
    }

    /** Trimming takes the line break beside a mark at the start or the end. The item can come before its request, after it, and live. */
    @Test
    fun aMarkAtTheStartOrTheEndCannotBeAllowed() {
        val mark = "\n… [70000 bytes left out] …\n"
        for (marked in listOf("make all$mark", "${mark}make all")) for (prompt in listOf(marked, marked.trim())) {
            assertTrue(prompt, hasLogGap(prompt))
            for (order in listOf("item first", "request first", "item live")) {
                ThreadLogFactsStore.clearAllForTests()
                pages.clear()
                val asked = request(2, prompt = "make all")
                when (order) {
                    "item first" -> page(item(1, prompt = prompt), asked)
                    "request first" -> page(asked, item(3, prompt = prompt))
                    else -> page(asked)
                }
                val client = client()
                if (order == "item live") live(item(3, prompt = prompt))
                card(client) {
                    assertTrue("$order, $prompt: ${texts()}", settleUntil { has("No") && has(CUT) && has(LOAD) })
                    assertTrue("$order, $prompt: ${texts()}", texts().none { it.startsWith("Allow") || it.startsWith("Yes") })
                }
            }
        }
        assertFalse("inside a line it is only text", hasLogGap("echo '… [5 bytes left out] …'"))
    }

    /** What was loaded stays when the same page comes once more. */
    @Test
    fun aLoadedCommandStaysWhole() {
        page(item(1, prompt = middleLeftOut), request(2))
        turnItem = item(1).getJSONObject("item")
        val client = client()
        assertEquals(CoreActionResult.Accepted, runBlocking { client.loadWholeApproval(thread, "req-1") })
        live(item(1, prompt = middleLeftOut), request(2))
        card(client) { assertWhole() }
    }

    /** The computer counts characters and not UTF-16 units: a decomposed Korean syllable has three, an emoji has one. */
    @Test
    fun charactersAreCountedAsTheComputerDoes() {
        val syllable = "\u1112\u1161\u11ab"
        assertTrue(mayBeCutSummary(syllable.repeat(67)))
        assertFalse(mayBeCutSummary(syllable.repeat(66)))
        assertTrue(mayBeCutSummary(syllable.repeat(33) + "…"))
        assertFalse(mayBeCutSummary(syllable.repeat(32) + "…"))
        assertFalse("120 emoji have 240 units", mayBeCutSummary("🚢".repeat(120)))
        assertTrue(mayBeCutSummary("🚢".repeat(200)))
        assertTrue(mayBeCutSummary("🚢".repeat(99) + "…"))
        assertFalse(mayBeCutSummary("🚢".repeat(98) + "…"))
        val asked = (syllable.repeat(4) + " 🚢 ").repeat(20)
        assertTrue(contextHasAll(asked.take(170).trimEnd() + "…", asked))
        assertFalse("composed is another text", contextHasAll(asked.take(170).trimEnd() + "…", java.text.Normalizer.normalize(asked, java.text.Normalizer.Form.NFC)))
    }

    @Test
    fun aTypedYesDoesNotAllowWhatIsCut() {
        page(request(5, prompt = command).put("summary", marked))
        val client = client()
        val shown = client.observeThread(thread).value!!.openApprovals().single()
        assertEquals(TypedApprovalAnswer.NeedsTap, runBlocking { ThreadTypedApproval.answer(client, thread, "yes", shown) { true } })
        val card = LiveGoatBotFullSupport.findOpenApproval(thread, "req-1", client.runtime)!!
        var checks = 0
        // It agrees to everything, so only the cut text can refuse.
        val sender = BotTypedChatApprovalSender(client as LiveViewHostRpc, client as ThreadExtendedActionsClient, "env-1", M4CBiometricAuthorizer { checks++; M4CBiometricOutcome.Authorized })
        var said = ""
        assertEquals(ChatApprovalAnswer.REFUSED, runBlocking { sender.answer("thr-1", "yes", card, { true }) { said = it } })
        assertEquals("Tap the card to answer it.", said)
        assertEquals(0, checks)
        assertTrue(bridge.sentRpcs.none { it.method == "send_chat_approval" })
        // The composer does not even ask when it cannot reach the computer of the bot, as with one behind another machine.
        for (one in listOf(sender, null)) for (word in listOf("yes", "승인", "Yes.")) {
            var messages = 0
            val viewModel = GoatBotViewModelHolder().forBot(client, "goat", "env-1")
            viewModel.updateComposer(word)
            BotTypedApprovalComposer(one, viewModel, scope, { card }, "thr-1", CUT).send(word, hasExtras = false) { messages++ }
            idle()
            assertEquals("'$word' went on as a message", 0, messages)
            assertEquals(word, viewModel.uiState.value.composerText)
            assertEquals(CUT, viewModel.uiState.value.actionErrorMessage)
        }
        assertTrue(bridge.sentRpcs.none { it.method in setOf("send_chat_approval", "resolve_request", "send_input") })
    }

    /** The same way with the whole command, so the test above refuses for no other reason. */
    @Test
    fun aTypedYesAllowsWhatIsWhole() {
        page(item(1), request(2))
        val client = client()
        val card = LiveGoatBotFullSupport.findOpenApproval(thread, "req-1", client.runtime)!!
        val sender = BotTypedChatApprovalSender(client as LiveViewHostRpc, client as ThreadExtendedActionsClient, "env-1", M4CBiometricAuthorizer { M4CBiometricOutcome.Authorized })
        assertEquals(ChatApprovalAnswer.SENT, runBlocking { sender.answer("thr-1", "yes", card, { true }) {} })
        assertEquals(1, bridge.sentRpcs.count { it.method == "send_chat_approval" })
    }

    /** The item is logged in front of its request. Its id is the engine's own, and the computer takes no answer for that. */
    @Test
    fun anItemAloneIsNoOpenRequest() {
        page(item(1))
        val client = client()
        assertEquals(emptyList<String>(), client.observeThread(thread).value!!.openApprovals().map { it.requestId })
        assertEquals(null, LiveGoatBotFullSupport.findOpenApproval(thread, "codex:3:1", client.runtime))
        card(client) { assertFalse("${texts()}", has("Yes, run it") || has("No")) }
        live(request(2))
        assertEquals(listOf("req-1"), client.observeThread(thread).value!!.openApprovals().map { it.requestId })
        card(client) { assertWhole() }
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

    /** The computer names an item for every sign-in and never writes one (engine_events.rs). It must not wait for it. */
    private val signIn = line(5, "request.opened").put("runId", "run-1").put("requestId", "req-s").put("itemId", "signin:req-s").put("kind", "signin").put("summary", "Claude needs a sign-in")

    @Test
    fun aSignInDoesNotWaitForAnItem() {
        page(signIn)
        card(client()) {
            assertTrue("${texts()}", settleUntil { has("Continue") })
            assertTrue("${texts()}", has("Sign-in required") && has("Cancel") && !has(CUT) && !has(LOAD) && !has("Decline"))
            click("Continue")
            assertEquals("req-s" to "accept", answers().single().let { it.getString("requestId") to it.getString("outcome") })
        }
    }

    @Test
    fun aSignInInTheBotChatDoesNotWaitForAnItem() {
        page(signIn)
        botChat {
            assertTrue("${texts()}", settleUntil { has("Continue") })
            assertTrue("${texts()}", has("Cancel") && !has(CUT) && !has(LOAD))
        }
    }

    /** Outside a turn the request has a made-up item id and the item in itself (steer.rs). */
    @Test
    fun aRequestOutsideATurnBringsItsItem() {
        page(request(5).put("itemId", "session-request:req-1").put("item", item(1).getJSONObject("item")).apply { remove("runId") })
        card(client()) { assertWhole(); assertFalse("${texts()}", has(CUT)) }
    }

    /** Without a turn the computer takes the newest item of that id, which can be the one of another request. */
    @Test
    fun aRequestOutsideATurnLoadsOnlyItsOwnItem() {
        page(request(5).apply { remove("runId") })
        turnItem = item(1).getJSONObject("item").put("requestId", "codex:9")
        card(client()) {
            assertNothingToAllow()
            click(LOAD)
            assertTrue("${texts()}", settleUntil { has("The whole request could not be loaded. Open it on your computer.") })
            assertNothingToAllow()
            turnItem = item(1).getJSONObject("item").put("requestId", "req-1")
            click(LOAD)
            assertWhole()
            assertFalse(JSONObject(bridge.sentRpcs.last { it.method == "get_turn_item" }.paramsJson).has("runId"))
        }
    }

    /** A gate of the computer inside a script (grants.rs): the text says that one call is asked for, and only codeCellApproval which one. */
    private fun scriptCall(arguments: String): JSONObject {
        val reason = "The agent wants to write. Approve: this exact single call only. Decline: not in this run."
        return line(5, "request.opened").put("runId", "run-1").put("requestId", "grant_1").put("kind", "approval").put("summary", "Allow this agent to write?").put("context", reason)
            .put("codeCellApproval", JSONObject().put("cellId", "c1").put("blockedStep", 1).put("blockedPath", "github.create_issue").put("blockedLine", 7).put("blockedArgsSummary", arguments))
            .put(
                "item",
                JSONObject().put("id", "grant_1").put("type", "approval_request").put("requestKind", "permission").put("prompt", "Allow this agent to write?").put("reason", reason)
                    .put("options", JSONArray(listOf("accept" to "Approve", "decline" to "Decline").map { (decision, label) -> JSONObject().put("decision", decision).put("label", label) })),
            )
    }

    private fun Beta25TestScreen.assertCall(arguments: String, isCut: Boolean) {
        assertTrue("${texts()}", settleUntil { has("github.create_issue") })
        assertTrue("${texts()}", texts().containsAll(listOf("Blocked call, line 7", arguments, "Approve", "Decline")))
        assertEquals("${texts()}", isCut, has(ARGUMENTS_CUT))
        assertFalse("${texts()}", has(CUT))
    }

    @Test
    fun theCallOfAScriptIsShownWithItsArguments() {
        for ((arguments, isCut) in listOf("title: Bug" to false, "title: Bug, body: The build… (truncated)" to true, "title: Bug, body: The build... (truncated)" to true)) {
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(scriptCall(arguments))
            card(client()) { assertCall(arguments, isCut) }
            ThreadLogFactsStore.clearAllForTests()
            botChat { assertCall(arguments, isCut) }
        }
    }

    /** The computer can use the id of a request again. Its turn and its item then tell the two apart. */
    private val older = arrayOf(item(1, prompt = "git push --force"), request(2, prompt = "git push --force"))
    private val olderAnswer = line(3, "request.resolved").put("requestId", "req-1").put("outcome", "accept")
    private fun Beta25TestScreen.assertOnlyTheNewer() {
        assertWhole()
        assertFalse("${texts()}", texts().any { "git push" in it })
    }

    @Test
    fun aNewerRequestWithTheSameIdTakesThePlaceOfTheOlder() {
        for (answered in listOf(false, true)) {
            val before = if (answered) older + olderAnswer else older
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(*before)
            val client = client()
            live(item(6, run = "run-2"), request(7, run = "run-2"))
            card(client) { assertOnlyTheNewer() }
            ThreadLogFactsStore.clearAllForTests()
            pages.clear()
            page(*before, item(6, run = "run-2"), request(7, run = "run-2"))
            card(client()) { assertOnlyTheNewer() }
        }
    }

    @Test
    fun aCheckpointWithTheSameIdTakesThePlaceOfTheOlder() {
        page(*older)
        val client = client()
        val open = request(7, run = "run-2").put("item", item(6, run = "run-2").getJSONObject("item"))
        live(line(9, "checkpoint").put("fold", JSONObject().put("openRequests", JSONArray().put(open))))
        card(client) { assertOnlyTheNewer() }
    }

    /** The page was written before the newer request, which came live while the page was on its way. Both rows have the id of the request. */
    @Test
    fun aLatePageDoesNotBringBackAnOlderRequestWithTheSameId() {
        for (before in listOf(older, older + olderAnswer)) for (keepsOlder in listOf(false, true)) {
            ThreadLogFactsStore.clearAllForTests()
            val shown = parsed(item(6, run = "run-2"), request(7, run = "run-2")).items
            val base = ThreadDetailSnapshot(threadId = thread, title = "", environmentName = "", modelLabel = "", isStreaming = false, items = shown)
            val late = ThreadPageState.Arrival(isSaved = false, isStale = true, keepsOlder = keepsOlder, knownBefore = 3, isCardRunning = false, nowMs = 0)
            val rows = ThreadPageState.of(parsed(*before), base, late, "thr-1").items.mapNotNull { it.approval }
            assertEquals("answered: ${before.size > 2}, older rows stay: $keepsOlder", listOf(command to true), rows.map { it.request?.detail to it.isOpen })
        }
    }

    /** Only the list of a checkpoint names the newer request, as when its own line is too large for a page. */
    @Test
    fun anOlderPageDoesNotBringBackAnOlderRequestWithTheSameId() {
        val open = request(7, run = "run-2").put("item", item(6, run = "run-2").getJSONObject("item"))
        page(line(9, "checkpoint").put("fold", JSONObject().put("openRequests", JSONArray().put(open))), hasMore = true)
        page(*older)
        val client = client()
        scope.launch { client.loadOlderThreadHistory(thread) }
        idle()
        assertTrue("the older page was read", bridge.sentRpcs.count { it.method == "read_page" } > 1)
        card(client) { assertOnlyTheNewer() }
    }

    /** The same for the lines that a long absence left out. */
    @Test
    fun missedLinesDoNotBringBackAnOlderRequestWithTheSameId() {
        val open = request(7, run = "run-2").put("item", item(6, run = "run-2").getJSONObject("item"))
        page(line(9, "checkpoint").put("fold", JSONObject().put("openRequests", JSONArray().put(open))))
        val client = client()
        val said = line(3, "input.accepted").put("inputId", "in-3").put("mode", "followup").put("from", JSONObject().put("kind", "user")).put("text", "Missed")
        // The shared core takes only lines that the phone asked for.
        bridge.emitInboundFrame(
            "env-1", "sock-1",
            JSONObject().put("type", "thread_caught_up").put("threadId", "thr-1").put("cursor", JSONObject().put("epoch", "e").put("seq", 9))
                .put(
                    "replayGap",
                    JSONObject().put("fromSeq", 1).put("toSeq", 5).put("omittedCount", 5).put("cursor", JSONObject().put("epoch", "e").put("seq", 5)),
                ).toString(),
        )
        idle()
        val asked = client.runtime.frames.replayGapState("env-1", "thr-1")?.inFlightReqId ?: "without the shared core"
        bridge.emitInboundFrame(
            "env-1", "sock-1",
            JSONObject().put("type", "history_backfill").put("reqId", asked).put("threadId", "thr-1").put("hasMore", false).put("lines", JSONArray(older.toList() + said)).toString(),
        )
        idle()
        assertTrue("the lines were taken", client.observeThread(thread).value!!.items.any { it.body == "Missed" })
        card(client) { assertOnlyTheNewer() }
    }

    @Test
    fun aFreshPageTakesNoTextFromAnOlderRequestWithTheSameId() {
        val shown = parsed(*older).items
        val fresh = parsed(request(7, run = "run-2"))
        val approval = ThreadPageMerge.items(fresh, shown, fresh.items.mapTo(HashSet()) { it.id }, "thr-1") { false }.mapNotNull { it.approval }.single()
        assertEquals(command.take(200).trim() to true, approval.request?.detail to approval.request?.isTextCut)
    }

    private companion object {
        const val ARGUMENTS_CUT = "The arguments are cut short. The call may hold more than what is shown here."
        const val CUT = "This text may be incomplete. You can approve it once the whole request is shown."
        const val LOAD = "Load the whole request"
    }
}
