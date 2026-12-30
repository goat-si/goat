package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel

/** The real client over a scripted bridge, paired with one computer, on the clock of the test. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class Beta34Phone(private val scope: TestScope, val bridge: FakeNativeClientBridge = FakeNativeClientBridge()) {
    /** The answer to every transfer beside the socket. */
    val transfer = CompletableDeferred<JSONObject>()
    private var revision = 0L
    val client = LiveGoatCoreClient(
        penChannel = PenChannel.DEV, bridge = bridge, secretStore = store(), ioDispatcher = UnconfinedTestDispatcher(scope.testScheduler),
        clockMs = { START_MS + scope.testScheduler.currentTime }, penHttpExecute = { _, _ -> transfer.await() },
    )

    fun dials() = bridge.openedManagedSockets.size
    fun lastDial(): String = bridge.openedManagedSockets.last().second.socketId
    fun isClosed(socket: String) = bridge.closedSocketIds.any { it.first == socket }
    fun attached(): String? = client.runtime.attachedSockets[HUB]?.socketId

    private fun state(socket: String, connected: Boolean) {
        revision += 1
        bridge.emitChange(NativeClientChange(
            revision = revision, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = HUB, socketId = socket,
            attachmentEpoch = if (connected) revision else 0L, connected = connected, closeCode = if (connected) null else 1006,
        ))
        scope.runCurrent()
    }

    /** The newest dial opens. */
    fun connect(): String = lastDial().also {
        state(it, connected = true)
        assertEquals("The dial was still wanted", it, attached())
        frame("""{"type":"phone_hello","environmentId":"$HUB","label":"Mac Studio"}""")
    }
    /** [socket] opens, whether or not the app still wants it. */
    fun opens(socket: String) = state(socket, connected = true)
    fun drop(socket: String) = state(socket, connected = false)
    fun refuseDial(code: Int = 1006, refusal: String? = null) {
        bridge.emitCloseDetail(HUB, lastDial(), code, "refused", refusal)
        scope.runCurrent()
    }

    fun frame(json: String) {
        bridge.emitInboundFrame(HUB, attached() ?: return, json)
        scope.runCurrent()
    }

    /** The newest page of [thread] arrives. */
    fun answerThread(thread: String) {
        val request = bridge.sentRpcs.last { it.method == "read_page" }
        val line = """{"seq":1,"type":"item.completed","at":"2026-12-25T04:49:00Z","item":{"id":"m-1","type":"assistant_message","status":"completed","text":"Hi"}}"""
        revision += 1
        bridge.emitChange(NativeClientChange(
            revision = 1_000L + revision, kind = NativeChangeKind.RPC_RESPONSE_RECEIVED, environmentId = HUB, requestId = request.requestId,
            method = request.method, ok = true, resultJson = """{"threadId":"$thread","hasMore":false,"lines":[$line]}""",
        ))
        scope.runCurrent()
    }

    fun reconnect() {
        scope.launch { client.reconnectActiveHost() }
        scope.runCurrent()
    }

    fun leaveFor(ms: Long) {
        client.didEnterBackground()
        scope.advanceTimeBy(ms)
        client.willEnterForeground()
        client.didBecomeActive()
        scope.runCurrent()
    }

    private fun store() = object : SecureSecretStore {
        private val data = HashMap<String, String>()
        init {
            data[LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS] = JSONArray().put(
                JSONObject().put("environmentId", HUB).put("label", "Mac Studio").put("nodeId", "node-$HUB")
                    .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "phone-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString()
        }
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean { data[key] = value; return true }
        override fun remove(key: String) = data.remove(key) != null
        override fun contains(key: String) = key in data
    }

    companion object {
        const val HUB = "env-hub"
        private const val START_MS = 1_798_174_140_000L
    }
}
