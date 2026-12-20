package si.goat.mobile

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.core.transport.PenChannel

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LiveThreadModelTest {
    @Test
    fun observedModelFollowsCardsEventsAndProviderUpdatesWithoutAnInventedDefault() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        fun emit(frame: String) = bridge.emitInboundFrame("a", "s", frame)
        emit("""{"type":"phone_hello","environmentId":"a"}""")
        val detail = client.observeThread("a::t")
        assertEquals("", detail.value!!.composerSelection.modelId)
        assertEquals("Choose model", detail.value!!.modelLabel)
        emit("""{"type":"card_changed","card":{"id":"t","engine":{"modelSelection":{"instanceId":"real","model":"m","options":[{"id":"reasoningEffort","value":"high"}]}}}}""")
        assertEquals("m", detail.value!!.composerSelection.modelId)
        assertEquals("High", detail.value!!.composerSelection.effort)
        emit("""{"type":"providers","providers":[{"instanceId":"real","models":[{"id":"m","name":"Actual"}]}]}""")
        assertEquals("Actual", detail.value!!.modelLabel)
        assertEquals("m", detail.value!!.availableModels.single().id)
        emit("""{"type":"thread_event","threadId":"t","line":{"seq":12,"type":"thread.changed","modelSelection":{"instanceId":"other","model":"different"}}}""")
        assertEquals("different", detail.value!!.composerSelection.modelId)
        emit("""{"type":"thread_event","threadId":"t","line":{"seq":11,"type":"thread.changed","modelSelection":{"instanceId":"old","model":"old"}}}""")
        assertEquals("different", detail.value!!.composerSelection.modelId)
        assertTrue(client.updateComposerSelection("a::t", ComposerSelection("invented", "Anything")) is CoreActionResult.Rejected)
        assertFalse(bridge.sentRpcs.any { it.method == "change_thread" })
        assertEquals("different", detail.value!!.modelLabel)
        emit("""{"type":"card_changed","card":{"id":"t","appliedSeq":10,"engine":{"modelSelection":{"instanceId":"old","model":"old"}}}}""")
        assertEquals("different", detail.value!!.modelLabel)
        emit("""{"type":"providers","providers":[{"instanceId":"a","models":[{"id":"shared"}]},{"instanceId":"b","models":[{"id":"shared"}]}]}""")
        assertTrue(client.sendMessageWithOptions("a::t", "hello", ComposerSelection("shared", "Ambiguous"), emptyList()) is CoreActionResult.Rejected)
        assertTrue(bridge.sentRpcs.none { it.method == "send_input" })
    }

    @Test
    fun outboxRestoresExplicitModelBeforeSendAndStopsOnRefusal() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { (it.method != "change_thread") to "{}" }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame("a", "s", """{"type":"phone_hello","environmentId":"a"}""")
        bridge.emitInboundFrame("a", "s", """{"type":"providers","providers":[{"instanceId":"real","models":[{"id":"m"}]}]}""")
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = "a",
                socketId = "s",
                connected = false,
                attachmentEpoch = 1L,
                closeCode = 1006,
                revision = 1L,
            ),
        )
        val selection = ComposerSelection("m", "Actual", "Low", "Plan")
        assertTrue(client.sendMessageWithOptions("a::t", "hello", selection, emptyList()) is CoreActionResult.QueuedOffline)
        bridge.emitInboundFrame("a", "s2", """{"type":"phone_hello","environmentId":"a"}""")
        val changes = bridge.sentRpcs.filter { it.method == "change_thread" }
        assertEquals(1, changes.size)
        assertEquals("real", JSONObject(changes.single().paramsJson).getJSONObject("modelSelection").getString("instanceId"))
        assertFalse(bridge.sentRpcs.any { it.method == "send_input" })
        val failed = bridge.listOutboxEntries("a").single()
        assertEquals(OutboxStatus.FAILED, failed.status)
        bridge.rpcResponder = { true to "{}" }
        assertEquals(CoreActionResult.Accepted, client.retryOutboxItem("a::t", failed.entryId))
        assertEquals(listOf("change_thread", "send_input"), bridge.sentRpcs.takeLast(2).map { it.method })
        assertFalse(bridge.sentRpcs.last().paramsJson.contains("modelSelection"))
        assertTrue(bridge.listOutboxEntries("a").isEmpty())
    }
}
