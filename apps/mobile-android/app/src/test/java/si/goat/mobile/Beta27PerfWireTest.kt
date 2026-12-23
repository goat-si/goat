package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.withLiveReasoning
import si.goat.mobile.features.bots.botRosterExcerpt
import si.goat.mobile.features.bots.chat.GoatBotCleanView
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.KoreanAddressParticles
import si.goat.mobile.features.liveview.overlay.LiveBrowserTabs
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser

/** Android Beta .27, first slice: what the computer sends, and how often it is drawn while a turn runs. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta27PerfWireTest {
    @After
    fun tearDown() {
        ThreadInternalDeliveryClassifier.resetTestOverrides()
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = null
        ThreadMessageParseCache.clearForTests()
    }

    // ---- Browser tabs ----

    private fun LiveBrowserTabs.tabs(vararg ids: String, sub: String = "s1") =
        ids.forEach { accept(JSONObject().put("type", "browser_tab_owner").put("subId", sub).put("threadId", "t").put("tabId", it)) }

    private fun LiveBrowserTabs.listed(complete: Boolean?, sub: String = "s1") =
        accept(JSONObject().put("type", "browser_tab_owners_caught_up").put("subId", sub).put("threadId", "t").apply { complete?.let { put("tabsComplete", it) } })

    private fun LiveBrowserTabs.open() = state.value.open.map { it.tabId }

    @Test
    fun aSecondListOfOneSubscriptionRemovesTheTabsItLeavesOut() {
        val tabs = LiveBrowserTabs()
        tabs.tabs("a", "b"); tabs.listed(complete = true)
        assertEquals(listOf("a", "b"), tabs.open())
        tabs.tabs("a"); tabs.listed(complete = true)
        assertEquals(listOf("a"), tabs.open())
    }

    @Test
    fun aListThatIsNotCompleteRemovesNothing() {
        for (flag in listOf(null, false)) {
            val tabs = LiveBrowserTabs()
            tabs.tabs("a", "b"); tabs.listed(complete = true)
            tabs.tabs("a", sub = "s2"); tabs.listed(flag, sub = "s2")
            assertEquals("tabsComplete = $flag", listOf("a", "b"), tabs.open())
            // Its names do not count for the list after it.
            tabs.tabs("b", sub = "s2"); tabs.listed(complete = true, sub = "s2")
            assertEquals("tabsComplete = $flag, then true", listOf("b"), tabs.open())
        }
    }

    @Test
    fun onlyTheWordTrueOfTheHostRemovesTabs() {
        for (odd in listOf<Any>("true", 1, JSONObject.NULL)) {
            val tabs = LiveBrowserTabs()
            tabs.tabs("a", "b"); tabs.listed(complete = true)
            tabs.tabs("a")
            tabs.accept(JSONObject().put("type", "browser_tab_owners_caught_up").put("subId", "s1").put("threadId", "t").put("tabsComplete", odd))
            assertEquals("tabsComplete = $odd", listOf("a", "b"), tabs.open())
        }
    }

    @Test
    fun aListEndsAsTheSharedCoreReadIt() {
        for ((read, shown) in listOf(true to listOf("a"), false to listOf("a", "b"), null to listOf("a", "b"))) {
            val tabs = LiveBrowserTabs()
            tabs.tabs("a", "b"); tabs.listed(complete = true); tabs.tabs("a")
            val frames = frames()
            frames.hostFrameRouterOverride = { raw ->
                RustNormalizedHostFrame(
                    kindName = "BROWSER_TAB_OWNERS_CAUGHT_UP", domainName = "BROWSER_OVERLAY", wireType = "browser_tab_owners_caught_up", subId = "s1", reqId = null,
                    machineNodeId = null, machineName = null, threadId = "t", itemId = null, botId = null, boardId = null, terminalId = null, cwd = null, sequence = null,
                    epoch = null, ok = null, count = null, errorCode = null, errorMessage = null, hasReplayGap = false, requiresResync = false, rawJson = raw, tabsComplete = read,
                )
            }
            frames.registerBrowserTabOwnerListener { _, root -> tabs.accept(root) }
            frames.handleInboundFrame("hub", "socket", """{"type":"browser_tab_owners_caught_up","subId":"s1","threadId":"t","tabsComplete":true}""")
            assertEquals("The core read $read", shown, tabs.open())
        }
    }

    // ---- The record behind a request id ----

    private fun frames(scope: CoroutineScope? = null) = LiveGoatCoreClientFrames(
        workspaceFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J", needsYouCount = 0,
                bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
            ),
        ),
        threadFlows = flows, streamingDeltaFlows = ConcurrentHashMap(), latestSeqByThread = ConcurrentHashMap(),
        defaultThreadSnapshot = { empty(it) }, isConnected = { true }, clockMs = { START_MS }, coalesceScope = scope,
    )

    private val flows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()

    private fun empty(id: String) = ThreadDetailSnapshot(id, id, "Mac", "M", false, emptyList())

    private fun inbox(vararg items: JSONObject) = JSONObject().put("type", "inbox").put("items", JSONArray(items.toList())).toString()

    private val ownersItem = JSONObject().put("id", "inb-1").put("status", "open").put("kind", "approval").put("title", "Push")
        .put("pending", JSONObject().put("threadId", "thr").put("requestId", "req-1").put("approval", JSONObject().put("kind", "command").put("prompt", "git push")))
    private val hubsSummary = JSONObject().put("id", "inb-1:remote-node").put("status", "open").put("kind", "approval").put("title", "Push")
        .put("truncated", true).put("machine", JSONObject().put("nodeId", "node-owner").put("name", "Laptop"))
        .put("dock", JSONObject().put("threadId", "thr").put("requestId", "req-1"))

    @Test
    fun aRequestIdLeadsToItsOwnersRecordAndNotToTheHubsSummary() {
        for (order in listOf(listOf("owner", "hub"), listOf("hub", "owner"))) {
            val frames = frames()
            frames.handleInboundFrame("owner", "s", """{"type":"phone_hello","environmentId":"node-owner","label":"Laptop","hello":{"nodeId":"node-owner"}}""")
            order.forEach { frames.handleInboundFrame(it, "s", inbox(if (it == "owner") ownersItem else hubsSummary)) }
            val meta = frames.inboxResolutionMeta("req-1")!!
            assertEquals("$order", "owner", meta.environmentId)
            assertNull("$order", meta.remoteMachineNodeId)
            assertEquals("The hub's card keeps its own record", "hub", frames.inboxResolutionMeta("inb-1:remote-node")!!.environmentId)
            frames.handleInboundFrame("hub", "s", inbox())
            assertEquals("$order, after the hub's card is gone", "owner", frames.inboxResolutionMeta("req-1")!!.environmentId)
            frames.handleInboundFrame("hub", "s", inbox(hubsSummary))
            frames.handleInboundFrame("owner", "s", inbox())
            assertEquals("$order, only the hub still has it", "hub", frames.inboxResolutionMeta("req-1")!!.environmentId)
        }
    }

    // ---- The line of a thought ----

    private fun summaryOf(text: String): String = empty("t").withLiveReasoning("rs", null, text, START_MS).items.single().toolCall!!.summary

    @Test
    fun theLineOfAThoughtStaysTheSameWhereverTheTextIsCut() {
        val words = "The build fails because the lock file is older than the manifest, so the resolver walks every version again. "
        val fillers = listOf(
            "a fence" to "```kotlin\nval x = 1\n```\n", "markup" to "<div class=\"row wide\"></div>\n",
            "a link" to "[docs](https://example.com/a/long/path) ", "emphasis" to "**bold** and `code` ",
        )
        // Text a person sees starts shortly before character 2,000, and the filler lies across it.
        for ((name, filler) in fillers) for (start in 1_700..2_010 step 3) {
            val text = "<br>".repeat(start / 4) + " ".repeat(start % 4) + words.take(start % 150) + filler.repeat(4) + words.repeat(4)
            assertEquals("$name from $start", LiveGoatCoreClientFeedParser.plainLine(text).take(120), summaryOf(text))
        }
        // Only markup before character 2,000: the words come later.
        for ((name, filler) in fillers.take(2)) {
            val text = filler.repeat(2_400 / filler.length) + words.repeat(4)
            assertEquals(name, LiveGoatCoreClientFeedParser.plainLine(text).take(120), summaryOf(text))
        }
        // A fence that opens before character 2,000 and closes after it.
        for (at in 1_990..2_004) {
            val text = "<br>".repeat(at / 4) + " ".repeat(at % 4) + "```kotlin\n" + words.repeat(3) + "\n```\n" + words
            assertEquals("fence at $at", LiveGoatCoreClientFeedParser.plainLine(text).take(120), summaryOf(text))
        }
    }

    @Test
    fun theLineOfAThoughtIsRightAfterEveryPieceOfIt() {
        // The line fills up from the whole text, while a link is only half there.
        val end = "w".repeat(117) + "[docs](https://example.com) more words follow"
        val text = "<br>".repeat(600) + end
        var shown = empty("t")
        for (length in 2_390..text.length) {
            shown = shown.withLiveReasoning("rs", null, text.take(length), START_MS)
            assertEquals("$length", LiveGoatCoreClientFeedParser.plainLine(text.take(length)).take(120).ifEmpty { "Reasoning" }, shown.items.single().toolCall!!.summary)
        }
    }

    @Test
    fun theLineOfAThoughtCostsTheSameForALongText() {
        val line = "**Reading** the `lock` file, then [the docs](https://example.com) and <b>every</b> version of it.\n"
        fun best(length: Int): Long {
            val text = line.repeat(length / line.length + 1).take(length)
            val before = empty("t").withLiveReasoning("rs", null, text, START_MS)
            val after = text + "one more word"
            repeat(200) { before.withLiveReasoning("rs", null, after, START_MS) }
            return (1..60).minOf { System.nanoTime().let { t -> before.withLiveReasoning("rs", null, after, START_MS); System.nanoTime() - t } }
        }
        best(4_000)
        val short = best(4_000)
        val long = best(400_000)
        println("B27 thought line: 4K ${short / 1_000.0} us, 400K ${long / 1_000.0} us")
        // Reading all of it took 100 times as long, 25 ms and more.
        assertTrue("4K takes $short ns, 400K takes $long ns", long < short * 20 + 2_000_000)
    }

    // ---- How often a running turn is drawn ----

    private fun append(id: String, text: String, offset: Int, kind: String) = JSONObject().put("type", "text_append").put("subId", "s").put("threadId", "t")
        .put("itemId", id).put("offset", offset).put("text", text).put("streamKind", kind).toString()

    private fun event(seq: Int, body: String) = """{"type":"thread_event","threadId":"t","line":{"seq":$seq,"at":"2026-12-20T10:00:0${seq % 10}Z",$body}}"""

    private fun streaming(block: suspend TestScope.(LiveGoatCoreClientFrames, MutableList<ThreadDetailSnapshot>) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val frames = frames(backgroundScope)
        frames.handleInboundFrame("hub", "s", event(1, """"type":"run.started","runId":"r1","inputIds":[]"""))
        frames.handleInboundFrame("hub", "s", """{"type":"item_started","threadId":"t","item":{"id":"cmd","runId":"r1","type":"command_execution","command":"cargo test"}}""")
        val drawn = mutableListOf<ThreadDetailSnapshot>()
        flows.getValue("hub::t").onEach { snap -> snap?.let(drawn::add) }.launchIn(backgroundScope)
        drawn.clear()
        block(frames, drawn)
    }

    @Test
    fun aSecondOfThoughtAndOutputIsDrawnAtMostTwentyOneTimes() = streaming { frames, drawn ->
        repeat(1_000) { i ->
            val kind = if (i % 2 == 0) "cmd" to "command_output" else "rs" to "reasoning_text"
            frames.handleInboundFrame("hub", "s", append(kind.first, "x", i / 2, kind.second))
            advanceTimeBy(1)
        }
        println("B27 projections: ${drawn.size} for 1000 pieces in one second")
        assertTrue("${drawn.size} snapshots", drawn.size <= 22) // 21 windows, and the first row of the thought at once.
        advanceTimeBy(100); runCurrent()
        val items = drawn.last().items.associateBy { it.id }
        assertEquals("x".repeat(500), items.getValue("cmd").toolCall!!.outputPreview)
        assertEquals("x".repeat(500), items.getValue("rs").toolCall!!.outputPreview)
    }

    @Test
    fun theFirstPieceShowsAtOnceAndTheLastOneWhenTheTurnEnds() = streaming { frames, drawn ->
        frames.handleInboundFrame("hub", "s", append("cmd", "one ", 0, "command_output"))
        assertEquals("one ", drawn.last().items.single { it.id == "cmd" }.toolCall!!.outputPreview)
        frames.handleInboundFrame("hub", "s", append("cmd", "two", 4, "command_output"))
        frames.handleInboundFrame("hub", "s", event(2, """"type":"run.finished","runId":"r1""""))
        assertEquals("Nothing waits for the clock", "one two", drawn.last().items.single { it.id == "cmd" }.toolCall!!.outputPreview)
        val settled = drawn.last()
        advanceTimeBy(500); runCurrent()
        assertEquals("Nothing comes after the end", settled, drawn.last())
    }

    @Test
    fun aFinishedThoughtIsNotOverwrittenByAPieceThatWaited() = streaming { frames, drawn ->
        frames.handleInboundFrame("hub", "s", append("rs", "Reading", 0, "reasoning_text"))
        frames.handleInboundFrame("hub", "s", append("rs", " the code", 7, "reasoning_text"))
        frames.handleInboundFrame("hub", "s", event(2, """"type":"item.completed","runId":"r1","item":{"id":"rs","type":"reasoning","text":"All of it"}"""))
        advanceTimeBy(500); runCurrent()
        val call = drawn.last().items.single { it.id == "rs" }.toolCall!!
        assertEquals("All of it" to ToolCallStatus.SUCCEEDED, call.outputPreview to call.status)
    }

    @Test
    fun aPieceThatWaitedDoesNotBringBackATurnThatEndedMeanwhile() = streaming { frames, drawn ->
        frames.handleInboundFrame("hub", "s", append("rs", "Reading", 0, "reasoning_text"))
        frames.handleInboundFrame("hub", "s", append("rs", " the code", 7, "reasoning_text"))
        frames.handleInboundFrame("hub", "s", """{"type":"card_changed","card":{"id":"t","title":"T","status":"idle","appliedSeq":9,"updatedAt":"2026-12-20T10:00:05Z"}}""")
        assertEquals("The card ends the turn", false, drawn.last().isStreaming)
        advanceTimeBy(500); runCurrent()
        assertEquals(false, drawn.last().isStreaming)
        assertTrue(drawn.last().runBoundaries.none { it.finishedAtEpochMs == null })
        // A new piece says that the computer goes on, so it shows at once.
        frames.handleInboundFrame("hub", "s", append("rs", " again", 16, "reasoning_text"))
        assertEquals("Reading the code again", drawn.last().items.single { it.id == "rs" }.toolCall!!.outputPreview)
        assertEquals(true, drawn.last().isStreaming)
    }

    // ---- Replies of a bot ----

    @Test
    fun theSharedCoreDecidesWhichReplyOfABotIsSilent() {
        val asked = mutableListOf<Pair<String, Boolean>>()
        ThreadInternalDeliveryClassifier.isSuppressedAssistantOverride = { text, streaming -> asked += text to streaming; text.startsWith("quiet") }
        fun shown(vararg entries: GoatBotEntry) = GoatBotCleanView.filterEntries(entries.toList(), showsTaskSteps = false).map { it.id }
        assertEquals(
            listOf("b"),
            shown(GoatBotEntry.Bot("a", "quiet", 1L), GoatBotEntry.Bot("b", "loud", 2L), GoatBotEntry.Bot("streaming-t", "quiet w", 3L)),
        )
        assertEquals(listOf("quiet" to false, "loud" to false, "quiet w" to true), asked)
        assertNull(botRosterExcerpt("quiet"))
        assertEquals("loud", botRosterExcerpt("loud"))
    }

    @Test
    fun theSharedCoreWritesWhatIsShownOfAReplyAndIsAskedOnceForIt() {
        val asked = mutableListOf<Pair<String, Boolean>>()
        // Words about a tag: the rules of the core keep them, and nothing on this side may cut them again.
        ThreadRemoteReportsParser.sanitizeAssistantReplyOverride = { text, streaming -> asked += text to streaming; "<USER_REQUEST>\nkept: $text" }
        val entries = listOf(GoatBotEntry.Bot("a", "one", 1L), GoatBotEntry.Bot("streaming-t", "two", 2L))
        repeat(3) {
            val shown = GoatBotCleanView.filterEntries(entries, showsTaskSteps = false).map { (it as GoatBotEntry.Bot).text }
            assertEquals(listOf("<USER_REQUEST>\nkept: one", "<USER_REQUEST>\nkept: two"), shown)
        }
        assertEquals(listOf("one" to false, "two" to true), asked)
    }

    // ---- "@name" in Korean ----

    @Test
    fun theShortKoreanEndingsNameABotAsTheLongOnesDo() {
        for (handle in listOf("GOAT에게", "GOAT에겐", "GOAT한텐", "GOAT한테는")) assertEquals(handle, "GOAT", KoreanAddressParticles.strip(handle))
        for (handle in listOf("GOAT에게서", "에겐", "한텐")) assertNull(handle, KoreanAddressParticles.strip(handle))
    }

    private companion object {
        const val START_MS = 1_797_768_000_000L
    }
}
