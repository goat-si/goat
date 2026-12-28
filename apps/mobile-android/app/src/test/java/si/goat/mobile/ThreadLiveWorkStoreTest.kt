package si.goat.mobile

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.RustLiveWork
import si.goat.mobile.core.ffi.RustLiveWorkReader
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientFrames
import si.goat.mobile.core.rpc.LiveThreadWorkStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadLiveWorkStoreTest {
    private class RecordingReader : RustLiveWorkReader {
        private var subscription: String? = null
        private var shown = emptyList<RustLiveWork>()
        override fun subscribed(subId: String) { subscription = subId; shown = emptyList() }
        override fun applyFrameJson(frameJson: String): Boolean {
            if (subscription == null || JSONObject(frameJson).getString("subId") != subscription) return false
            shown = listOf(RustLiveWork("task-1", false, "Review", null, null, null, null, null))
            return true
        }
        override fun items() = shown
        override fun hiddenCount() = 0
    }

    private val caughtUp = """{"type":"thread_caught_up","subId":"sub","threadId":"thread","lastSeq":1}"""
    private val frame = """{"type":"thread_live_work","subId":"sub","threadId":"thread","work":{"revision":1,"items":[],"total":0}}"""

    @Test
    fun theWorkAfterCatchUpIsShownUntilTheNextCatchUp() {
        val store = LiveThreadWorkStore { RecordingReader() }
        val frames = LiveGoatCoreClientFrames(
            workspaceFlow = MutableStateFlow(
                WorkspaceSnapshot(CoreConnectionState.Disconnected, null, "G", 0, emptyList(), emptyList(), emptyList(), emptyList()),
            ),
            threadFlows = ConcurrentHashMap(), streamingDeltaFlows = ConcurrentHashMap(),
            latestSeqByThread = ConcurrentHashMap(), isConnected = { true }, clockMs = { 1_000L },
            defaultThreadSnapshot = { ThreadDetailSnapshot(it, it, "Mac", "Claude", false, emptyList()) },
        ).also { it.threadWork = store }
        val receive = { json: String -> frames.handleInboundFrame("env", "socket", json) }
        val shown = { store.work.value.values.flatMap { it.items }.map { it.taskId } }
        receive(frame)
        assertEquals("No subscription yet", emptyList<String>(), shown())
        receive(caughtUp)
        receive(frame)
        assertEquals(listOf("task-1"), shown())
        receive(caughtUp)
        assertEquals("The host sends nothing when nothing runs", emptyList<String>(), shown())
    }

    @Test
    fun aLostConnectionClearsOnlyItsOwnThreads() {
        val store = LiveThreadWorkStore { RecordingReader() }
        for (env in listOf("env", "other")) {
            store.caughtUp(env, "$env::thread", JSONObject(caughtUp))
            store.apply("$env::thread", frame)
        }
        store.disconnected("env")
        assertEquals(setOf("other::thread"), store.work.value.keys)
        assertTrue(store.work.value.getValue("other::thread").items.isNotEmpty())
    }
}
