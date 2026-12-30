package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient

/** Rows of a thread across a new log, a thread that is gone, and an answer that is completed (AN-3, AN-4). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", instrumentedPackages = ["si.goat.mobile.beta26feed"])
class Beta26FeedStabilityTest : Beta23BranchingHarness() {
    private val raw = "thr-stable"
    private val thread = HostScopedThreadId.format(HUB, raw)
    private var revision = 9_000L

    // ---- AN-3: a log that starts over ----

    @Test
    fun an3_rowsStayUntilTheNewLogArrives() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed","epoch":"e2"}""")
        assertEquals("Nothing goes blank", listOf("Line 3", "Line 2", "Line 1"), client.texts())
        assertTrue("They are marked as not confirmed", client.now().outdated != null)
        bridge.frame(event(1, line("n1", "New 1")))
        assertEquals("The new log takes their place", listOf("New 1"), client.texts())
        assertEquals(null, client.now().outdated)
    }

    @Test
    fun an3_aNewLogWithoutLinesEmptiesTheThread() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"epoch_changed","epoch":"e2"}""")
        bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e2","seq":0}}""")
        assertEquals(emptyList<String>(), client.texts())
    }

    @Test
    fun an3_aThreadThatIsGoneLosesItsRowsAtOnce() = open { bridge, client ->
        bridge.frame("""{"type":"thread_reset","threadId":"$raw","reason":"thread_missing"}""")
        assertEquals(emptyList<String>(), client.texts())
    }

    // ---- AN-4: the finished text is in its row before the live text goes ----

    @Test
    fun an4_theAnswerIsNeverShownEmpty() = open { bridge, client ->
        bridge.frame(event(5, """"type":"run.started","runId":"r1","inputIds":[]"""))
        bridge.frame("""{"type":"text_append","subId":"sub-1","threadId":"$raw","itemId":"a-1","offset":0,"text":"Hello there"}""")
        val drawn = mutableListOf<String>()
        fun draw() {
            val row = client.now().items.firstOrNull { it.id == "a-1" } ?: return
            drawn += row.body.ifEmpty { if (row.isStreaming) client.runtime.streamingDeltaFlows.getValue(thread).value else "" }
        }
        client.runtime.threadFlows.getValue(thread).onEach { draw() }.launchIn(backgroundScope)
        client.runtime.streamingDeltaFlows.getValue(thread).onEach { draw() }.launchIn(backgroundScope)
        runCurrent()
        bridge.frame(event(8, """"type":"item.completed","runId":"r1","item":{"id":"a-1","type":"assistant_message","text":"Hello there."}"""))
        runCurrent()
        assertEquals("Hello there.", drawn.last())
        assertTrue("$drawn", drawn.none { it.isEmpty() })
    }

    // ---- Harness ----

    private fun open(block: suspend TestScope.(FakeNativeClientBridge, LiveGoatCoreClient) -> Unit) = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        val client = liveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        client.observeThread(thread)
        runCurrent()
        val read = bridge.sentRpcs.last { it.method == "read_page" }
        bridge.emitChange(NativeClientChange(
            kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = read.environmentId, requestId = read.requestId, method = read.method, ok = true,
            resultJson = """{"threadId":"$raw","hasMore":false,"lines":[${(1..3).joinToString { """{"seq":$it,${line("m-$it", "Line $it")}}""" }}]}""", revision = ++revision,
        ))
        runCurrent()
        bridge.frame("""{"type":"thread_caught_up","threadId":"$raw","cursor":{"epoch":"e","seq":3}}""")
        assertEquals(listOf("Line 3", "Line 2", "Line 1"), client.texts())
        block(bridge, client)
    }

    private fun line(id: String, text: String) =
        """"type":"item.completed","at":"2026-12-20T09:00:00Z","item":{"id":"$id","type":"assistant_message","status":"completed","text":"$text"}"""
    private fun event(seq: Int, body: String) = """{"type":"thread_event","threadId":"$raw","line":{"seq":$seq,"at":"2026-12-20T10:00:00Z",$body}}"""
    private fun FakeNativeClientBridge.frame(json: String) = emitInboundFrame(HUB, "", json)
    private fun LiveGoatCoreClient.now() = requireNotNull(runtime.threadFlows.getValue(thread).value)
    private fun LiveGoatCoreClient.texts() = now().items.map { it.body }
}
