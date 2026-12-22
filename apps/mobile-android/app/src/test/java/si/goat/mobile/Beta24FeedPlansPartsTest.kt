package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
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
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.FeedInnerCallStatus
import si.goat.mobile.core.rpc.FeedRowFacts
import si.goat.mobile.core.rpc.FeedRowFactsParser
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.core.rpc.FeedRunEnd
import si.goat.mobile.core.rpc.GoatToolNames
import si.goat.mobile.core.rpc.InheritedHistoryParser
import si.goat.mobile.core.rpc.InheritedHistoryStore
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.ProviderRetryWording
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.detail.SubagentStep
import si.goat.mobile.features.threads.detail.SubagentTranscript
import si.goat.mobile.features.threads.detail.ThreadFeedExtrasController
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderDetector
import si.goat.mobile.features.threads.detail.ThreadPlanDecision
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The parts behind [Beta24FeedPlansTest], with the cases a screen test does not reach. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta24FeedPlansPartsTest {
    @After
    fun forget() {
        FeedRowFactsStore.clearForTests()
        InheritedHistoryStore.clearForTests()
    }

    // ---- Tool names ----

    @Test
    fun everyProviderSpellingOfAToolHasOneName() {
        for (name in listOf("goat_thread_read", "mcp__goat__goat_thread_read", "mcp__goat-direct__goat_thread_read", "goat.goat_thread_read", "Run mcp_goat_goat_thread_read?")) {
            assertEquals(name, "Read a GOAT thread", GoatToolNames.displayName(name))
        }
    }

    @Test
    fun aCallNamesTheToolItsPathNames() {
        fun name(input: String) = GoatToolNames.displayName("mcp__goat__goat_call", JSONObject(input))
        assertEquals("Read a GOAT thread", name("""{"path":"thread.read"}"""))
        assertEquals("Read a GOAT thread", name("""{"resource":"thread","verb":"read"}"""))
        assertEquals("Cut arguments still name it", "Read a GOAT thread", name("""{"truncated":true,"summary":"{\"path\":\"thread.read\",\"args\":{\"thr"}"""))
        assertEquals("Run code mode", name("""{"path":"code.run"}"""))
        assertEquals("A capability without a name of its own", "Memory sync status", name("""{"path":"memory.sync_status"}"""))
        assertEquals("Call a GOAT capability", GoatToolNames.displayName("goat_call"))
    }

    @Test
    fun otherToolsKeepTheirNames() {
        for (name in listOf("Bash", "mcp__linear__create_issue", "read_file", "", null)) assertNull(name, GoatToolNames.displayName(name))
    }

    @Test
    fun aRenderedPageIsStillFound() {
        fun activity(item: String): ThreadFeedActivity {
            val call = requireNotNull(LiveGoatCoreClientFeedParser.parseThreadPage("""{"lines":[{"seq":1,"type":"item.completed","runId":"r","item":$item}]}""").items.single().toolCall)
            return ThreadFeedActivity(
                "h1:tool", 0L, "r", kind = ThreadFeedItemKind.DYNAMIC_TOOL, lifecycle = ThreadFeedLifecycle.COMPLETED,
                label = call.summary, callText = call.commandOrPath, detail = call.outputPreview,
            )
        }
        val direct = activity("""{"id":"h1","type":"dynamic_tool","status":"completed","toolName":"mcp__goat__html_render","input":{"title":"Chart"}}""")
        assertNotNull(ThreadHtmlRenderDetector.detect(direct))
        val called = activity("""{"id":"h1","type":"dynamic_tool","status":"completed","toolName":"goat_call","input":{"path":"html.render"},"outputMeta":{"htmlRender":{"title":"Chart"}}}""")
        assertNotNull(ThreadHtmlRenderDetector.detect(called))
        assertEquals("Its row still reads as words", "Render an HTML page", FeedRowFactsStore.of("h1")?.toolLabel)
    }

    // ---- Provider retries ----

    @Test
    fun aRetryIsWordedByItsState() {
        fun label(status: String, max: String = "null", delay: String = "null", limit: Boolean = false) = ProviderRetryWording.of(
            JSONObject("""{"status":"$status","retry":{"attempt":2,"maxAttempts":$max,"retryDelayMs":$delay}}"""), "Overloaded", limit,
        )!!
        assertEquals("Retrying provider (2/10)", label("running", "10").label)
        assertEquals("Overloaded Retrying in 1.5s.", label("running", delay = "1500").detail)
        assertEquals("Overloaded Retrying in 2s.", label("running", delay = "2000").detail)
        assertEquals("Provider recovered (2 retries)", label("completed", delay = "2000").label)
        assertEquals("Overloaded", label("completed", delay = "2000").detail)
        assertEquals("Provider error after 2/10 retries", label("failed", "10").label)
        assertEquals("Usage limit reached after 2 retries", label("failed", limit = true).label)
        assertEquals("Provider retry stopped (2)", label("cancelled").label)
        assertNull(ProviderRetryWording.of(JSONObject("""{"status":"failed"}"""), "Overloaded", false))
    }

    // ---- Code Mode ----

    @Test
    fun innerCallsSayWhatTheyWereAbout() {
        val calls = FeedRowFactsParser.innerCalls(JSONObject("""{"innerCalls":[
            {"path":"thread.read","status":"completed","argsSummary":"{\"threadId\":\"thr_2c33188d9bc5aa00ff\"}"},
            {"path":"thread.search","status":"needs_human","argsSummary":"{\"query\":\"leak\"}"},
            {"path":"pull_request.read","status":"error","argsSummary":"{\"url\":\"https://github.com/o/r/pull/12\",\"body\":\"cut"},
            {"path":"thread.wait","status":"aborted"},{"status":"completed"}]}"""))!!
        assertEquals(4, calls.total)
        assertEquals(listOf("thr_2c33188d\u2026", "\u201Cleak\u201D", "#12", null), calls.calls.map { it.target })
        assertEquals(
            listOf(FeedInnerCallStatus.COMPLETED, FeedInnerCallStatus.NEEDS_PERSON, FeedInnerCallStatus.FAILED, FeedInnerCallStatus.STOPPED),
            calls.calls.map { it.status },
        )
        assertNull(FeedRowFactsParser.innerCalls(JSONObject("""{"innerCalls":[]}""")))
        assertNull(FeedRowFactsParser.innerCalls(null))
    }

    // ---- Subagent transcripts ----

    @Test
    fun outputsGoToTheToolsThatMadeThem() {
        val transcript = SubagentTranscript.of(JSONObject("""{"turnItem":{"prompt":"Go","result":"Done"},"subagentActivity":{"truncated":true,"steps":[
            {"kind":"model","text":"Reading","tools":["read_file","grep"]},
            {"kind":"tool_output","text":"two","tools":["grep"],"error":true},{"kind":"tool_output","text":"one"},
            {"kind":"tool_output","text":"stray"},{"kind":"input","text":"Look again"},{"kind":"model","text":"Done"}]}}"""))
        assertTrue(transcript.isTruncated)
        assertEquals(
            listOf(
                SubagentStep.Reply("Reading", false), SubagentStep.Tool("Read file", "one", false), SubagentStep.Tool("Grep", "two", true),
                SubagentStep.Tool(null, "stray", false), SubagentStep.Instruction("Look again"),
            ),
            transcript.steps,
        )
        assertEquals("The result is not said twice", "Done", transcript.result)
    }

    // ---- Forks ----

    @Test
    fun anAncestorsPartsKeepTheirOrder() {
        fun message(seq: Int, id: String) = """{"seq":$seq,"type":"item.completed","runId":"r-$id","at":"2026-12-20T09:00:00Z","item":{"id":"$id","type":"assistant_message","status":"completed","text":"$id"}}"""
        fun part(source: String, cursor: String, vararg lines: String) =
            JSONObject("""{"status":"resolved","segments":[{"threadId":"$source","epoch":"e","through":9,"contextLines":[],"lines":[${lines.joinToString()}]}]$cursor}""")
        val newest = InheritedHistoryParser.parse(part("parent", ""","nextCursor":{"v":1,"through":4}""", message(5, "p5"), message(6, "p6")))
        assertTrue(newest.hasMore)
        val all = InheritedHistoryParser.join(newest, InheritedHistoryParser.parse(part("grandparent", "", message(8, "g8"), message(9, "g9"))))
        assertEquals("Newest first, whatever each thread counted", listOf("p6", "p5", "g9", "g8"), all.items.map { it.id })
        assertEquals("grandparent", all.sourceByItemId["g8"])
        assertFalse(all.hasMore)
        assertTrue(InheritedHistoryParser.parse(JSONObject("""{"status":"pending","segments":[]}""")).hasMore)
        assertTrue(InheritedHistoryParser.parse(JSONObject("""{"status":"incomplete","segments":[]}""")).isIncomplete)
    }

    @Test
    fun aSubscriptionThatStartsOverKeepsTheOlderParts() {
        fun part(vararg ids: String) = JSONObject("""{"status":"resolved","segments":[{"threadId":"p","epoch":"e","through":9,"contextLines":[],"lines":[${ids.withIndex().joinToString { (i, id) ->
            """{"seq":${i + 1},"type":"item.completed","item":{"id":"$id","type":"assistant_message","text":"$id"}}"""
        }}]}]}""")
        InheritedHistoryStore.receiveFirst("t", part("c", "d")) { _, _ -> }
        InheritedHistoryStore.receiveOlder("t", part("a", "b"))
        InheritedHistoryStore.receiveFirst("t", part("c", "d")) { _, _ -> }
        assertEquals(listOf("d", "c", "b", "a"), InheritedHistoryStore.of("t")!!.items.map { it.id })
        InheritedHistoryStore.receiveFirst("t", part("x")) { _, _ -> }
        assertEquals("Another conversation replaces it", listOf("x"), InheritedHistoryStore.of("t")!!.items.map { it.id })
    }

    // ---- Facts in memory ----

    @Test
    fun rowsWithNothingToSayTakeNoPlaceInMemory() {
        FeedRowFactsStore.record(FeedRowFacts("end", runEnd = FeedRunEnd.INTERRUPTED))
        repeat(5_000) { FeedRowFactsStore.record(FeedRowFacts("item-$it")) }
        assertEquals(FeedRunEnd.INTERRUPTED, FeedRowFactsStore.of("end")?.runEnd)
        FeedRowFactsStore.record(FeedRowFacts("end"))
        assertNull("The item changed and says nothing any more", FeedRowFactsStore.of("end"))
    }

    // ---- Plan decisions ----

    @Test
    fun aPlanTakesOneAnswerAndARefusalGivesItBack() = runTest(UnconfinedTestDispatcher()) {
        val extras = ThreadFeedExtrasController("t", PreviewGoatCoreClient(), backgroundScope, { _, _ -> CoreActionResult.Accepted }, {})
        val answer = CompletableDeferred<CoreActionResult>()
        val first = async { extras.decidePlan("plan", ThreadPlanDecision.APPROVED) { answer.await() } }
        runCurrent()
        assertEquals(ThreadPlanDecision.SENDING, extras.state.value.planDecisions["plan"])
        assertTrue(extras.decidePlan("plan", ThreadPlanDecision.APPROVED) { error("Sent twice") } is CoreActionResult.Rejected)
        answer.complete(CoreActionResult.Rejected("No"))
        first.await()
        assertNull(extras.state.value.planDecisions["plan"])
        extras.decidePlan("plan", ThreadPlanDecision.REVISED) { CoreActionResult.Accepted }
        assertEquals(ThreadPlanDecision.REVISED, extras.state.value.planDecisions["plan"])
    }
}
