package si.goat.mobile

import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.webkit.WebView
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.richcontent.livehtml.LIVE_VISUAL_ANDROID_BRIDGE_NAME
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadPendingJumps

/**
 * Android Beta .24 lane A4 (audit 2524, "Conversation feed and plan cards"). Every test here uses only what the app offered
 * before the change, with the host's own log lines, so each one also runs, and fails, on the code before it.
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta24feedplans"])
class Beta24FeedPlansTest : Beta22ThreadSteerSyncHarness() {
    @Before
    fun forgetRows() = TurnItemRichMetadataStore.clearForTests()

    @After
    fun forgetJumps() = ThreadPendingJumps.requests.value.forEach { (thread, message) -> ThreadPendingJumps.finish(thread, message) }

    // ---- FR-02: a failed workspace preparation ----

    @Test
    fun aFailedPreparationIsRetried() {
        val client = host(started("p1"), preparation("p1", """"error":"git fetch failed","canRetry":true,"reason":"fetch""""))
        mounted(client) {
            assertNotNull("The reason shows", findContaining("git fetch failed"))
            assertNull("Only an unapproved setup script can be skipped", find("Continue without setup"))
            relaid()
            assertTrue("Retry stands under what failed", find("Retry")!!.boundsInRoot.top > find("Workspace preparation failed")!!.boundsInRoot.top)
            click("Retry")
            val (_, params) = client.calls.single { it.first == "retry_thread" }
            assertEquals(rawThread, params.getString("threadId"))
            assertFalse(params.has("skipSetup"))
            assertNull("One tap is one retry", find("Retry"))
        }
    }

    @Test
    fun anUnapprovedSetupScriptCanBeSkipped() {
        val client = host(preparation("p1", """"error":"Setup needs approval","canRetry":true,"reason":"setup_script","setupScriptApproval":{"digest":"${"a".repeat(64)}"}"""))
        mounted(client) {
            click("Continue without setup")
            val (_, params) = client.calls.single { it.first == "retry_thread" }
            assertTrue(params.getBoolean("skipSetup"))
            assertEquals("p1", params.getString("expectedRunId"))
        }
    }

    @Test
    fun aRefusedRetryCanBeTriedAgain() {
        val client = host(preparation("p1", """"error":"git fetch failed","canRetry":true,"reason":"fetch""""), answer = { null })
        mounted(client) {
            click("Retry")
            assertNotNull(find("Retry"))
            click("Retry")
            assertEquals(2, client.calls.count { it.first == "retry_thread" })
        }
    }

    @Test
    fun aPreparationThatWorkedLaterOffersNothing() {
        val client = host(
            preparation("p1", """"error":"git fetch failed","canRetry":true,"reason":"fetch""""), started("r1"), reply("r1", "a1", "Ready now"),
        )
        mounted(client) {
            assertNotNull(findContaining("Ready now"))
            assertNull(find("Retry"))
            assertNull("The run answered it", findContaining("git fetch failed"))
        }
    }

    // ---- BT-03, BT-05: pages and cards answer into the thread ----

    @Test
    fun aLiveVisualSendsItsFollowUp() {
        val client = host(started("r1"), reply("r1", "a1", "```live-html\n<button>Explain</button>\n```"), finished("r1"))
        mounted(client) {
            idle()
            followUp("Explain the spike")
            assertEquals(listOf("Explain the spike"), client.sent)
        }
    }

    @Test
    fun aFollowUpWaitsInTheComposerWhileTheThreadAsksSomething() {
        val client = host(
            started("r1"), reply("r1", "a1", "```live-html\n<button>Explain</button>\n```"),
            line("request.opened", """"runId":"r1","requestId":"q1","kind":"approval","summary":"Run ls""""),
        )
        val drafts = ThreadDraftStore(persistence = null)
        mounted(client, drafts) {
            idle()
            followUp("Explain the spike")
            assertEquals(emptyList<String>(), client.sent)
            assertTrue(listOf(rawThread, key).any { "Explain the spike" in drafts.get(it).toString() })
            assertNotNull("The button says where its words went. ${shown()}", findContaining("Added to your draft"))
        }
    }

    @Test
    fun aGeneratedCardSendsItsAnswer() {
        val card = """{"version":1,"cardId":"c1","intents":{"send":{"kind":"send_prompt","promptTemplate":"Deploy it"},"propose":{"kind":"run_command_proposal","commandTemplate":"pnpm test"}},""" +
            """"root":{"type":"stack","id":"root","children":[{"type":"button","id":"b1","label":"Deploy","intentId":"send"},{"type":"button","id":"b2","label":"Propose","intentId":"propose"}]}}"""
        val client = host(started("r1"), reply("r1", "a1", "```genui\n$card\n```"), finished("r1"))
        mounted(client) {
            click("Deploy")
            assertEquals(listOf("Deploy it"), client.sent)
            click("Propose")
            assertTrue("The command waits in the composer", fields().any { it.config.getOrNull(SemanticsProperties.EditableText)?.text == "pnpm test" })
            assertEquals("A proposal is not sent", 1, client.sent.size)
        }
    }

    // ---- BT-04: plans ----

    @Test
    fun onlyTheNewestPlanCanBeAnswered() {
        val client = host(started("r1"), plan("r1", "plan-1", "# First plan"), finished("r1"), said("u2", "Change it"), started("r2"), plan("r2", "plan-2", "# Second plan"), finished("r2"))
        mounted(client) {
            assertNotNull(find("First plan"))
            assertNotNull(find("Second plan"))
            assertEquals("One plan is open", 1, shown().count { it == "Approve & Proceed" })
            assertEquals(1, shown().count { it == "Revise / Reject" })
            click("Approve & Proceed")
            assertEquals(1, client.sent.size)
            assertEquals("It was answered", 0, shown().count { it == "Approve & Proceed" })
        }
    }

    @Test
    fun aPlanThePersonAnsweredInWordsIsClosed() {
        val client = host(started("r1"), plan("r1", "plan-1", "# First plan"), finished("r1"), said("u2", "Go on"), started("r2"), reply("r2", "a2", "Done"), finished("r2"))
        mounted(client) {
            assertNotNull(find("First plan"))
            assertNull(find("Approve & Proceed"))
            assertNull(find("Revise / Reject"))
            assertNotNull("It can still be saved", find("Save to workspace"))
        }
    }

    // ---- FR-01: how a run ended ----

    @Test
    fun aFailedRunSaysWhy() = mounted(host(said("u1", "Go"), started("r1"), reply("r1", "a1", "Working on it"), finished("r1", "failed", "The agent process ended (exit 137)."))) {
        assertNotNull(find("The run failed."))
        assertNotNull(findContaining("exit 137"))
    }

    @Test
    fun aStoppedRunSaysSo() = mounted(host(said("u1", "Go"), started("r1"), command("r1", "c1"), finished("r1", "interrupted", "Memory limit reached."))) {
        assertNotNull(find("Run interrupted"))
        assertNotNull(findContaining("Memory limit reached."))
    }

    @Test
    fun anErrorTheAgentReportedIsNotSaidTwice() = mounted(host(
        said("u1", "Go"), started("r1"), item("r1", "e1", "error", """"status":"failed","failure":{"class":"unknown","message":"Bad gateway"}"""), finished("r1", "failed", "Bad gateway"),
    )) {
        assertNotNull(find("Bad gateway"))
        assertNull(find("The run failed."))
    }

    @Test
    fun aFailureAfterARecoveredRetryStillSaysWhy() = mounted(host(
        said("u1", "Go"), started("r1"),
        item("r1", "e1", "error", """"status":"completed","failure":{"class":"unknown","message":"529 overloaded"},"retry":{"attempt":1,"maxAttempts":5,"retryDelayMs":null}"""),
        finished("r1", "failed", "Out of memory"),
    )) {
        assertNotNull(shown().toString(), find("The run failed."))
        assertNotNull(findContaining("Out of memory"))
    }

    // ---- FR-15: provider retries ----

    @Test
    fun aRetryThatWorkedReadsAsRecovered() = mounted(host(
        started("r1"),
        item("r1", "e1", "error", """"status":"completed","failure":{"class":"unknown","message":"529 overloaded"},"retry":{"attempt":2,"maxAttempts":null,"retryDelayMs":null}"""),
    )) {
        assertNotNull(find("Provider recovered (2 retries)"))
        assertNull(find("529 overloaded"))
    }

    // ---- FR-03, FR-04: GOAT tools and Code Mode ----

    @Test
    fun aGoatToolReadsAsWords() = mounted(host(
        started("r1"),
        item("r1", "t1", "dynamic_tool", """"status":"completed","toolName":"mcp__goat__goat_call","input":{"path":"thread.read","args":{"threadId":"t"}},"output":"ok""""),
    )) {
        assertNotNull(shown().toString(), find("Read a GOAT thread"))
        assertNull(findContaining("mcp__goat"))
    }

    @Test
    fun theCallsOfACodeModeCellAreListed() = mounted(host(
        started("r1"),
        item(
            "r1", "t1", "dynamic_tool",
            """"status":"completed","toolName":"mcp__goat__goat_run","input":{"code":"x"},"outputOmitted":true,"outputMeta":{"innerCallsTotal":3,"innerCalls":[
                {"path":"thread.read","status":"completed","durationMs":1200,"argsSummary":"{\"threadId\":\"thr_1\"}"},
                {"path":"pull_request.read","status":"failed","errorCode":"not_found","argsSummary":"{\"number\":4848}"}]}""",
        ),
    )) {
        tap("Run code mode")
        assertNotNull(shown().toString(), find("Read a GOAT thread"))
        assertNotNull(find("#4848"))
        assertNotNull(find("not_found"))
        assertNotNull(find("Failed"))
        assertNotNull(find("Showing 2 of 3 calls"))
    }

    // ---- FR-05: a provider's own subagent ----

    @Test
    fun aProviderSubagentOpensItsWork() {
        val answer = """{"turnItem":{"id":"s1","type":"subagent","prompt":"Look for leaks","result":"Found one leak"},"subagentActivity":{"truncated":false,"steps":[
            {"kind":"input","text":"Look for leaks"},{"kind":"model","text":"Reading the cache first","tools":["read_file"]},{"kind":"tool_output","text":"class Cache"}]}}"""
        val client = host(
            started("r1"),
            item("r1", "s1", "subagent", """"status":"completed","subagentId":"sub-1","origin":"provider_native","title":"Leak hunt","prompt":"Look for leaks","result":"Found one leak""""),
            answer = { if (it == "get_turn_item") answer else "{}" },
        )
        mounted(client) {
            tap("Leak hunt")
            assertEquals("s1", client.calls.single { it.first == "get_turn_item" }.second.getString("itemId"))
            assertNotNull(shown().toString(), findContaining("Look for leaks"))
            assertNotNull(findContaining("Reading the cache first"))
            tap("Read file")
            assertNotNull(findContaining("class Cache"))
        }
    }

    // ---- FR-09: plan steps ----

    @Test
    fun aPlanRowOpensItsSteps() = mounted(host(
        started("r1"),
        item("r1", "l1", "todo_list", """"status":"completed","planId":"p","explanation":"Next steps","steps":[{"id":"1","text":"Read the parser","status":"completed"},{"id":"2","text":"Write the test","status":"running"}]"""),
        finished("r1"), started("r2"), reply("r2", "a2", "Done"), finished("r2"),
    )) {
        if (find("Next steps") == null) tap(shown().first { it.startsWith("Worked") })
        tap("Next steps")
        assertNotNull(shown().toString(), find("Read the parser"))
        assertNotNull(find("Write the test"))
    }

    // ---- FR-07: Find ----

    @Test
    fun findOpensTheTurnThatHidesAMatch() {
        val client = host(
            said("u1", "Go"), started("r1"), reply("r1", "a1", "The needle is here. " + "Some more words. ".repeat(20) + "Far end.", phase = "commentary"), command("r1", "c1"),
            reply("r1", "a2", "All done", phase = "final_answer"), finished("r1"),
        )
        mounted(client) {
            assertNull("The turn is folded", findContaining("needle"))
            tap("Thread actions")
            tap("Find in thread")
            type("needle")
            // The bar quotes the words around a match, so the far end shows only in the message itself.
            // Find waits for the typing to stop on the real clock, which the looper does not move.
            val deadline = System.nanoTime() + 10_000_000_000
            while (findContaining("Far end.") == null && System.nanoTime() < deadline) {
                // discipline-allow: test-fixed-sleep one step of a poll with a deadline; the typing delay runs on the real clock
                Thread.sleep(50)
                relaid()
            }
            assertNotNull("The fold opened: ${shown()}", findContaining("Far end."))
        }
    }

    // ---- RP-01: a fork ----

    @Test
    fun aForkShowsTheConversationItWasMadeFrom() = live { bridge, client, controller ->
        val subscription = bridge.sentSubscriptions.last { it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD }
        assertTrue("The host leaves it out unless asked", JSONObject(subscription.paramsJson!!).optBoolean("includeInherited"))
        bridge.frame(caughtUp(inherited(41..42, cursor = """{"v":1,"threadId":"$fork","epoch":"e","lineageHash":"h","segment":0,"through":40}""")))
        runCurrent()
        assertEquals(listOf("Old 41", "Old 42", "New 1"), controller.texts())
        assertFalse("The turn before the fork is over", controller.uiState.value.rows.any { it is ThreadFeedRow.Working })
        assertTrue("There is more above", controller.uiState.value.hasMoreHistory)

        controller.loadOlderHistory()
        runCurrent()
        val read = bridge.sentRpcs.last { it.method == "read_page" }
        val params = JSONObject(read.paramsJson)
        assertTrue(params.getBoolean("includeInherited"))
        assertEquals(40, params.getJSONObject("inheritedCursor").getInt("through"))
        bridge.answer(read, """{"threadId":"$fork","lines":[],"hasMore":false,"inheritedHistory":${inherited(39..40)}}""")
        runCurrent()
        assertEquals(listOf("Old 39", "Old 40", "Old 41", "Old 42", "New 1"), controller.texts())
        assertFalse(controller.uiState.value.hasMoreHistory)
    }

    @Test
    fun anInheritedMessageForksTheThreadItRanIn() = live("thr-fork-2") { bridge, _, controller ->
        bridge.frame(caughtUp(inherited(41..42)))
        runCurrent()
        controller.fork("old-42") {}
        runCurrent()
        assertEquals("thr-source", JSONObject(bridge.sentRpcs.last { it.method == "fork_thread" }.paramsJson).getString("threadId"))
        controller.fork("r1") {}
        runCurrent()
        assertEquals(fork, JSONObject(bridge.sentRpcs.last { it.method == "fork_thread" }.paramsJson).getString("threadId"))
    }

    // ---- Fixtures: the host's log lines ----

    private var seq = 0L
    private fun at() = "2026-12-20T09:%02d:%02dZ".format(seq / 60, seq % 60)
    private fun line(type: String, rest: String): String { seq += 1; return """{"seq":$seq,"type":"$type","at":"${at()}",$rest}""" }
    private fun started(run: String) = line("run.started", """"runId":"$run","inputIds":[]""")
    private fun finished(run: String, outcome: String = "completed", reason: String? = null) =
        line("run.finished", """"runId":"$run","outcome":"$outcome"${reason?.let { ""","reason":"$it"""" }.orEmpty()}""")
    private fun item(run: String, id: String, type: String, rest: String) = line("item.completed", """"runId":"$run","item":{"id":"$id","type":"$type",$rest}""")
    private fun reply(run: String, id: String, text: String, phase: String? = null) =
        item(run, id, "assistant_message", """"status":"completed","text":${JSONObject.quote(text)}${phase?.let { ""","phase":"$it"""" }.orEmpty()}""")
    private fun plan(run: String, id: String, markdown: String) = item(run, id, "proposed_plan", """"status":"completed","planId":"$id","markdown":"$markdown"""")
    private fun command(run: String, id: String) = item(run, id, "command_execution", """"status":"completed","input":"ls","output":"a","exitCode":0""")
    private fun preparation(run: String, rest: String) = item(run, "prep-$run", "workspace_preparation", """"status":"failed","log":null,$rest""")
    private fun said(id: String, text: String) = line("input.accepted", """"inputId":"$id","from":{"kind":"user"},"text":"$text"""")

    private fun host(vararg lines: String, answer: suspend (String) -> String? = { "{}" }): HostClient {
        val page = LiveGoatCoreClientFeedParser.parseThreadPage("""{"threadId":"$rawThread","hasMore":false,"lines":[${lines.joinToString()}]}""")
        return HostClient(snapshot().copy(items = page.items, runBoundaries = page.runBoundaries, isStreaming = page.hasOpenRun), answer = answer)
    }

    /** Robolectric draws no frame by itself, so rows that come or go need a layout. */
    private fun Screen.relaid() = repeat(4) {
        idle()
        composeRoots().forEach { it.measureAndLayoutForTest() }
    }

    /** Clicks in any window. A menu is a window of its own. */
    private fun Screen.tap(text: String) {
        var node: SemanticsNode? = requireNotNull(everything().firstOrNull { text in labels(it) }) { "No '$text' in ${everything().flatMap(::labels)}" }
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        requireNotNull(node) { "'$text' is not clickable" }.config[SemanticsActions.OnClick].action?.invoke()
        relaid()
    }

    private fun labels(node: SemanticsNode) = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    /** Presses a button of the live visual that asks for a follow-up. */
    private fun Screen.followUp(prompt: String) {
        val web = requireNotNull(webView()) { "The visual has no page" }
        val now = SystemClock.uptimeMillis()
        web.dispatchTouchEvent(MotionEvent.obtain(now, now, MotionEvent.ACTION_UP, 1f, 1f, 0))
        val secret = requireNotNull(Regex("[0-9a-f]{32}").find(shadowOf(web).lastLoadDataWithBaseURL.data)).value
        val bridge = shadowOf(web).getJavascriptInterface(LIVE_VISUAL_ANDROID_BRIDGE_NAME)
        bridge.javaClass.getDeclaredMethod("postMessage", String::class.java).apply { isAccessible = true }
            .invoke(bridge, """{"secret":"$secret","type":"goat/follow-up","prompt":"$prompt","title":"Latency"}""")
        idle()
    }

    private fun webView(): WebView? {
        fun find(view: View?): WebView? = when (view) {
            is WebView -> view
            is ViewGroup -> (0 until view.childCount).firstNotNullOfOrNull { find(view.getChildAt(it)) }
            else -> null
        }
        return WindowInspector.getGlobalWindowViews().firstNotNullOfOrNull(::find)
    }

    /** Types into the field nearest to the top: Find sits above the composer. */
    private fun type(text: String) {
        fields().minBy { it.boundsInRoot.top }.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
    }

    private fun fields() = everything().filter { it.config.getOrNull(SemanticsActions.SetText) != null }

    private fun everything(): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return composeRoots().flatMap { walk(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun composeRoots(): List<RootForTest> {
        val roots = mutableListOf<RootForTest>()
        fun collect(view: View) {
            if (view is RootForTest) roots += view
            if (view is ViewGroup) for (i in 0 until view.childCount) collect(view.getChildAt(i))
        }
        WindowInspector.getGlobalWindowViews().forEach(::collect)
        return roots
    }

    private fun live(thread: String = "thr-fork-1", block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient, ThreadFeedController) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        fork = thread
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val key = HostScopedThreadId.format(HUB, fork)
        client.observeThread(key)
        runCurrent()
        val first = bridge.sentRpcs.last { it.method == "read_page" }
        bridge.answer(first, """{"threadId":"$fork","hasMore":false,"lines":[
            {"seq":1,"type":"run.started","runId":"r1","inputIds":[],"at":"2026-12-20T10:00:00Z"},${message(2, "r1", "New 1")},
            {"seq":3,"type":"run.finished","runId":"r1","outcome":"completed","at":"2026-12-20T10:01:00Z"}]}""")
        runCurrent()
        block(bridge, client, ThreadFeedController(key, client, backgroundScope).also { runCurrent() })
    }

    private fun message(seq: Int, run: String, text: String) =
        """{"seq":$seq,"type":"item.completed","runId":"$run","at":"2026-12-20T09:00:00Z","item":{"id":"${text.replace(' ', '-')}","type":"assistant_message","status":"completed","phase":"final_answer","text":"$text"}}"""

    /** One run for each message. The last one was still going when the fork was made. */
    private fun inherited(seqs: IntRange, cursor: String? = null) = """{"status":"resolved","segments":[{"threadId":"thr-source","epoch":"e","through":${seqs.last},"contextLines":[
        ${seqs.joinToString { """{"seq":${it - 30},"type":"run.started","runId":"old-$it","inputIds":[],"at":"2026-12-20T08:59:00Z"}""" }}],
        "lines":[${seqs.joinToString { message(it, "old-$it", "Old $it") }}]}]${cursor?.let { ""","nextCursor":$it""" }.orEmpty()}}"""

    private fun caughtUp(inherited: String) =
        """{"type":"thread_caught_up","threadId":"$fork","cursor":{"epoch":"e","seq":3},"inheritedHistory":$inherited}"""

    private fun ThreadFeedController.texts() = uiState.value.rows.mapNotNull { (it as? ThreadFeedRow.Message)?.message?.item?.body }
    private fun FakeNativeClientBridge.frame(json: String) = emitInboundFrame(HUB, "", json)
    private fun FakeNativeClientBridge.answer(request: FakeNativeClientBridge.SentRpc, json: String) = emitChange(NativeClientChange(
        kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = HUB, requestId = request.requestId, method = request.method,
        ok = true, resultJson = json, revision = 1_000L + sentRpcs.size,
    ))

    /** Another fork for each test: what one inherited stays in memory. */
    private var fork = ""
}
