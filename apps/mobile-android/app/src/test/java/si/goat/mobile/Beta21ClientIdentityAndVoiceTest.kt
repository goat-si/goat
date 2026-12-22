package si.goat.mobile

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RustDeviceStreamBinaryFrame
import si.goat.mobile.core.ffi.RustDeviceStreamInput
import si.goat.mobile.core.ffi.RustDeviceStreamListener
import si.goat.mobile.core.ffi.RustDeviceStreamSessionBinding
import si.goat.mobile.core.ffi.RustDeviceStreamSessionState
import si.goat.mobile.core.ffi.RustDeviceStreamSessionStats
import si.goat.mobile.core.ffi.RustLiveVoiceAudioChunk
import si.goat.mobile.core.ffi.RustLiveVoiceTransportStats
import si.goat.mobile.core.ffi.RustLiveVoiceV2TransportBinding
import si.goat.mobile.core.ffi.RustLiveVoiceV2TransportListener
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.rpc.isLiveBacked
import si.goat.mobile.core.rpc.sidePenSocketRequest
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.MissingMigratedPhoneKeyException
import si.goat.mobile.core.transport.PairingHostPersistence
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.bots.chat.rememberGoatBotLiveVoiceEntry
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.terminal.openTerminalTuiForClient
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.liveview.devicepreview.DeviceLiveAccess
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.overlay.LiveDevicePreviewSource
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.wave11fDictationTranscriber
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.features.media.studio.ResolvedVideoSource
import si.goat.mobile.features.media.studio.VideoViewResourceHolder
import si.goat.mobile.features.media.studio.resolveStreamingVideoSource
import si.goat.mobile.features.voice.live.FfiLiveVoiceEnvelope
import si.goat.mobile.features.voice.live.HostBackedLiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2ErrorCode
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveV2ServerPayload
import si.goat.mobile.features.voice.live.LiveV2StartRequest
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.LiveVoiceV2Codec
import si.goat.mobile.features.voice.live.LiveVoiceV2Error
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.RustLiveVoiceState
import si.goat.mobile.features.voice.live.hostLiveVoiceWireClient
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceEntry
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Audit B22 P0-1 / P0-2 / A-1 / A-2: every live-only surface must resolve through the client the
 * production app really binds (`GoatNativeApplication.coreClient`):
 * [HotShellOverlayGoatCoreClient] -> [CutoverGatedGoatCoreClient] -> [LiveGoatCoreClient].
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21ClientIdentityAndVoiceTest {
    private val scopes = mutableListOf<CoroutineScope>()

    @After
    fun tearDown() {
        scopes.forEach { it.cancel() }
        shadowOf(Looper.getMainLooper()).idle()
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    private fun pairedHost(phoneKeyRef: String? = null) = PersistedPairedHost(
        environmentId = ENV, label = "Mac Studio", nodeId = "node-mac-1", remoteNoisePubB64 = REMOTE_PUB,
        deviceId = "phone-1", relays = listOf(RELAY), direct = emptyList(),
        routeKind = ConnectionRouteKind.PEN_RELAY, phoneKeyRef = phoneKeyRef,
    )

    /** The production wrapper chain over a paired, attached host. */
    private inner class ProdChain(
        val penTransport: Any = Any(),
        dispatcher: CoroutineDispatcher = Dispatchers.Unconfined,
        cutover: CutoverMigrationState = CutoverMigrationState.NoLegacyData,
        host: PersistedPairedHost = pairedHost(),
        bridge: NativeClientBridge = UniFFINativeClientBridge.createForTest(
            WaveWireAndroid1Test.FakeNativeClientHandle(penTransportObj = penTransport),
        ),
    ) {
        val httpRequests = CopyOnWriteArrayList<Pair<String, String>>()
        val cutoverState = MutableStateFlow(cutover)
        val live: LiveGoatCoreClient by lazy {
            LiveGoatCoreClient(
                penChannel = PenChannel.RELEASE,
                bridge = bridge,
                secretStore = InMemorySecretStore().apply {
                    putString(LiveGoatCoreClientPairing.KEY_PHONE_NOISE_KEY, PHONE_KEY)
                    putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, PairingHostPersistence.encodePersistedHosts(listOf(host)))
                },
                ioDispatcher = dispatcher,
                penHttpExecute = { request, _ -> respond(request) },
            ).also(::attach)
        }
        private val scope = CoroutineScope(SupervisorJob() + dispatcher).also(scopes::add)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE, cutoverState = cutoverState, underlyingProvider = { live },
            scope = scope, ioDispatcher = dispatcher,
        )
        val overlay = HotShellOverlayGoatCoreClient(
            gated = gated, cutoverState = cutoverState, hotShellWorkspace = MutableStateFlow(null),
            scope = scope, dispatcher = dispatcher,
        )

        fun attach(client: LiveGoatCoreClient = live) {
            client.runtime.attachedSockets[ENV] = LiveGoatCoreClientRuntime.AttachedSocket(ENV, "sock-main", 1L)
            client.runtime.activeEnvironmentId = ENV
        }

        private fun respond(request: JSONObject): JSONObject {
            val path = request.getString("path")
            httpRequests += request.optString("method") to path
            val body = when (path) {
                "/api/speech/live/v2/sessions" -> STARTED_JSON
                "/api/device/state" -> DEVICE_STATE_JSON
                else -> "{}"
            }
            request.optString("sinkPath").takeIf { it.isNotEmpty() }?.let { File(it).writeText(body) }
            return JSONObject().put("status", 200).put("body", body)
        }
    }

    // ---- P0-1: Wave 11F services + dictation ----

    @Test
    fun p01_unwrapReturnsTheLiveClientOnlyOnceStartupAllowsIt() {
        val chain = ProdChain(cutover = CutoverMigrationState.Running)
        assertNull("startup still gates the live client", chain.overlay.unwrapLiveCoreClient())
        assertTrue(chain.overlay.isLiveBacked())
        chain.cutoverState.value = CutoverMigrationState.NoLegacyData
        assertSame(chain.live, chain.overlay.unwrapLiveCoreClient())
        assertSame(chain.live, chain.gated.unwrapLiveCoreClient())
        assertSame(chain.live, chain.live.unwrapLiveCoreClient())
        for (other in listOf(UnboundGoatCoreClient(), PreviewGoatCoreClient())) {
            assertNull(other.unwrapLiveCoreClient())
            assertTrue(!other.isLiveBacked())
        }
    }

    @Test
    fun p01_prodWrapperChainResolvesWave11fServicesAndDictation() {
        val chain = ProdChain()
        val services = wave11fServicesFor(chain.overlay)
        assertNotSame("Prod wrapper chain must not fall back to None", Wave11FServices.None, services)
        assertNotNull("remote browser", services.remoteBrowserSource)
        assertNotNull("device preview", services.devicePreviewSource)
        assertNotNull("history search", services.thread?.historySearch)
        assertNotNull("computer use Stop", services.thread?.computerUseStop)
        assertNotNull("dictation", wave11fDictationTranscriber(chain.overlay, services))
        assertSame("one instance per client", services, wave11fServicesFor(chain.overlay))
    }

    @Test
    fun p01_servicesResolvedBeforeCutoverSettlesStillReceiveLiveFramesAfterwards() {
        // The thread screen caches its services on first composition, which can precede cutover.
        val bridge = FakeNativeClientBridge()
        val chain = ProdChain(cutover = CutoverMigrationState.Running, bridge = bridge)
        val services = wave11fServicesFor(chain.overlay)
        assertNotSame(Wave11FServices.None, services)
        assertNotNull(wave11fDictationTranscriber(chain.overlay, services))
        val tabs = services.thread!!.browserTabs(ENV, "thr-1")

        chain.cutoverState.value = CutoverMigrationState.NoLegacyData
        bridge.emitInboundFrame(ENV, "sock-main", """{"type":"browser_tab_owner","threadId":"thr-1","tabId":"tab-1"}""")
        assertEquals(listOf("tab-1"), tabs.value.map { it.tabId })
    }

    // ---- A-1: Open TUI ----

    @Test
    fun a1_openTuiReachesTheHostThroughTheProdWrapperChain() = runBlocking {
        val bridge = FakeNativeClientBridge().apply {
            rpcResponder = { _ ->
                true to """{"terminal":{"terminalId":"tui-1","threadId":"thr-1","title":"TUI","cwd":"/w","cols":100,"rows":32,"status":"running"}}"""
            }
        }
        val chain = ProdChain(bridge = bridge)
        val res = openTerminalTuiForClient(chain.overlay, "$ENV::thr-1")
        assertTrue("Open TUI must reach the host, got: $res", res is CoreValueResult.Success)
        assertEquals("tui-1", (res as CoreValueResult.Success).value.sessionId)
        assertEquals("terminal_open_tui", bridge.sentRpcs.last().method)
    }

    // ---- A-2: device video stream + Media Studio video ----

    @Test
    fun a2_deviceVideoOpensAPenBinaryStreamWithProductionDefaults() = runTest {
        val chain = ProdChain(dispatcher = StandardTestDispatcher(testScheduler))
        chain.attach()
        runCurrent()
        val transports = mutableListOf<Any?>()
        val binding = FakeDeviceStreamBinding()
        // No open-options provider: production constructs the source without one.
        val source = LiveDevicePreviewSource(
            coreClient = chain.overlay,
            streamSessionFactory = { raw, _ -> transports += raw; binding },
        )
        val vm = DevicePreviewViewModel(client = source.client, threadId = "$ENV::thr-1")
        vm.setLiveAccess(DeviceLiveAccess.VIEW)
        val handle = source.connect("$ENV::thr-1", vm)
        try {
            runCurrent()
            assertEquals("Rust stream session must use the live Pen transport", listOf(chain.penTransport), transports)
            assertPenDial(binding.opened.single(), binding.wsPath())
        } finally {
            handle.close()
            runCurrent()
        }
    }

    @Test
    fun a2_mediaStudioVideoResolvesTheLoopbackProxyThroughTheProdWrapperChain() = runBlocking {
        val chain = ProdChain()
        chain.attach()
        val penHttp = LivePenHttp.withMediaProxyHooksForTest(
            channel = PenChannel.RELEASE,
            hostFor = { id -> pairedHost().takeIf { id == ENV } },
            identityFor = { PenPhoneIdentityRecord("node", "pub", "sign", PHONE_KEY) },
            socketFor = { id -> "sock-main".takeIf { id == ENV } },
            ioDispatcher = Dispatchers.Unconfined,
            registerProxyRoute = { "http://127.0.0.1:42100/m/tok/r1/clip.mp4" },
            unregisterProxyRoute = {},
        )
        val holder = VideoViewResourceHolder()
        val res = resolveStreamingVideoSource("/api/media-gen/file/clip", ENV, chain.overlay, holder)
        assertTrue("Media Studio video must resolve, got: $res", res.getOrNull() is ResolvedVideoSource.ProxyUri)
        holder.releaseAll()
        assertNotNull(penHttp)
    }

    @Test
    fun a2_deviceVideoStaysOnHttpFramesWhenNoPenSocketCanReachTheHost() = runTest {
        val chain = ProdChain(dispatcher = StandardTestDispatcher(testScheduler))
        chain.attach()
        runCurrent()
        var sessions = 0
        val source = LiveDevicePreviewSource(chain.overlay, streamSessionFactory = { _, _ -> sessions++; FakeDeviceStreamBinding() })
        // The thread's machine is only reachable through a hub, so it has no socket of its own.
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-behind-hub::thr-1")
        vm.setLiveAccess(DeviceLiveAccess.VIEW)
        val handle = source.connect("env-behind-hub::thr-1", vm)
        try {
            runCurrent()
            assertEquals(0, sessions)
        } finally {
            handle.close()
            runCurrent()
        }
    }

    // ---- P0-2: Live Voice ----

    @Test
    fun p02_liveVoiceOpensTheStartedSessionOverTheLivePenTransport() = runBlocking {
        val chain = ProdChain()
        chain.attach()
        val transports = mutableListOf<Triple<Any?, String, Int>>()
        val binding = FakeLiveVoiceBinding()
        val wire = hostLiveVoiceWireClient(chain.overlay, ENV) { raw, env, hz -> transports += Triple(raw, env, hz); binding }

        val started = wire.startSession(START_REQUEST).getOrThrow()
        val connection = wire.openSessionSocket(started.sessionId).getOrThrow()

        assertEquals(listOf(Triple(chain.penTransport, ENV, 24_000)), transports)
        assertPenDial(binding.options!!, "/ws/speech/live/v2/sess_b21")
        assertEquals("thread:thr-1", binding.targetRef)
        assertEquals("Rust needs the host's exact response", STARTED_JSON, binding.startedJson)
        assertTrue(connection.sendAudio(ByteArray(640)))
        assertEquals(1, binding.uplinkChunks)
        connection.close(1000, "done")
    }

    @Test
    fun p02_liveVoiceReportsWhyTheSocketCannotOpen() = runBlocking {
        val offline = ProdChain().apply { attach() }
        val wire = hostLiveVoiceWireClient(offline.overlay, ENV) { _, _, _ -> error("must not dial") }
        val started = wire.startSession(START_REQUEST).getOrThrow()
        offline.live.runtime.attachedSockets.clear()
        val dropped = wire.openSessionSocket(started.sessionId).exceptionOrNull() as LiveVoiceV2Error
        assertEquals(LiveV2ErrorCode.HOST_OFFLINE, dropped.code)
        assertTrue("a dropped host may come back", dropped.recoverable)

        // Restored from the RN app, but its migrated key is gone: fail closed, never use another key.
        val keyless = ProdChain(host = pairedHost(phoneKeyRef = "")).apply { attach() }
        val keylessWire = hostLiveVoiceWireClient(keyless.overlay, ENV) { _, _, _ -> error("must not dial") }
        assertTrue(keylessWire.startSession(START_REQUEST).isFailure)
        assertTrue(keyless.httpRequests.isEmpty())
        assertThrows(MissingMigratedPhoneKeyException::class.java) {
            keyless.live.sidePenSocketRequest(ENV, "/ws/speech/live/v2/sess_b21", "live-voice-v2")
        }

        // A session this client did not start has no bootstrap.
        val unknown = hostLiveVoiceWireClient(ProdChain().apply { attach() }.overlay, ENV).openSessionSocket("sess_other")
        assertEquals(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, (unknown.exceptionOrNull() as LiveVoiceV2Error).code)
    }

    @Test
    fun p02_longCallsKeepShowingTheNewestCaptions() = runBlocking {
        val chain = ProdChain().apply { attach() }
        val binding = FakeLiveVoiceBinding()
        val wire = hostLiveVoiceWireClient(chain.overlay, ENV) { _, _, _ -> binding }
        val started = wire.startSession(START_REQUEST).getOrThrow()
        val connection = wire.openSessionSocket(started.sessionId).getOrThrow()

        // Rust keeps up to 256 turns, newest last; one caption snapshot carries 64.
        val turns = JSONArray()
        for (n in 1..70) {
            turns.put(JSONObject().put("turnId", "t-$n").put("segmentId", "s-$n").put("role", "user").put("text", "line $n").put("rev", 1).put("finalized", true))
        }
        binding.snapshotJson = JSONObject().put("transcriptTurns", turns).toString()
        binding.listener!!.onEvent(FfiLiveVoiceEnvelope(1, 2L, RustLiveVoiceState.LISTENING, "{}"))

        val frame = connection.incomingFrames.first() as LiveVoiceWsFrame.Text
        val payload = LiveVoiceV2Codec.decodeServerFrame(frame.payload, started.toBinding())!!.payload as LiveV2ServerPayload.Snapshot
        assertEquals((7..70).map { "line $it" }, payload.snapshot.recentFinals.map { it.caption.text })
        connection.close(1000, "done")
    }

    private suspend fun openVoiceSocketError(wire: LiveVoiceV2WireClient): LiveVoiceV2Error {
        val started = wire.startSession(START_REQUEST).getOrThrow()
        return wire.openSessionSocket(started.sessionId).exceptionOrNull() as LiveVoiceV2Error
    }

    @Test
    fun p02_threadAndBotVoiceEntriesBootstrapThePenSocketInsteadOfFailingUnavailable() {
        val chain = ProdChain()
        chain.attach()
        var threadWire: LiveVoiceV2WireClient? = null
        var botWire: LiveVoiceV2WireClient? = null
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            activity.get().setContent {
                threadWire = wireOf(rememberThreadLiveVoiceEntry(chain.overlay, ENV, "thr-1", "Thread"))
                botWire = wireOf(rememberGoatBotLiveVoiceEntry(chain.overlay, ENV, "thr-1", "bot-1", "Bot"))
            }
            shadowOf(Looper.getMainLooper()).idle()
            // JVM tests have no native library, so the only step left to fail is the Rust handle itself.
            for (wire in listOf(threadWire!!, botWire!!)) {
                assertEquals("Rust LiveVoiceV2TransportHandle unavailable.", runBlocking { openVoiceSocketError(wire) }.detail)
            }
        } finally {
            activity.pause().stop().destroy()
        }
    }

    private fun wireOf(entry: LiveVoiceCallEntry?): LiveVoiceV2WireClient {
        val controller = entry!!.createController(CoroutineScope(Dispatchers.Main.immediate))
        return (controller as HostBackedLiveVoiceSessionController).wireClient
    }

    private fun assertPenDial(options: PenOpenSocketRequest, wsPath: String) {
        assertEquals("node-mac-1", options.nodeId)
        assertEquals(REMOTE_PUB, options.remoteNoisePubB64)
        assertEquals(PHONE_KEY, options.localNoiseKeyB64)
        assertEquals(listOf(RELAY), options.relays)
        assertEquals("goat2", options.service)
        assertEquals(wsPath, options.wsPath)
        assertTrue("must not reuse the main socket", options.socketId != "sock-main")
    }

    private class FakeDeviceStreamBinding : RustDeviceStreamSessionBinding {
        val opened = mutableListOf<PenOpenSocketRequest>()
        private var state = RustDeviceStreamSessionState.IDLE
        override fun wsPath() = "/ws/device-stream?device=sim-1&hostId=local&platform=ios"
        override fun open(options: PenOpenSocketRequest, listener: RustDeviceStreamListener) {
            opened += options
            state = RustDeviceStreamSessionState.STREAMING
            listener.onOpen("RELAY")
        }
        override fun setAccessMode(mode: RustLiveViewAccessMode) = Unit
        override fun setPrivacyCurtain(curtain: RustPrivacyCurtainState) = Unit
        override fun sendInput(input: RustDeviceStreamInput) = Unit
        override fun encodeInputJson(input: RustDeviceStreamInput) = "{}"
        override fun ingestBinaryFrame(data: ByteArray): RustDeviceStreamBinaryFrame? = null
        override fun ingestTextFrame(text: String) = Unit
        override fun closeStream(reason: String): Boolean {
            state = RustDeviceStreamSessionState.CLOSED
            return true
        }
        override fun stats() = RustDeviceStreamSessionStats(
            state = state, framesReceived = 0L, bytesReceived = 0L, invalidFramesDropped = 0L, inputsSent = 0L,
            lastSeq = 0L, width = 390, height = 844, inputReady = true, privacyCurtain = RustPrivacyCurtainState.Clear,
        )
    }

    private class FakeLiveVoiceBinding : RustLiveVoiceV2TransportBinding {
        var options: PenOpenSocketRequest? = null
        var targetRef: String? = null
        var startedJson: String? = null
        var uplinkChunks = 0
        var listener: RustLiveVoiceV2TransportListener? = null
        var snapshotJson = "{}"
        private val envelope = FfiLiveVoiceEnvelope(1, 1L, RustLiveVoiceState.LISTENING, "{}")
        override fun openSession(
            options: PenOpenSocketRequest, targetRef: String, startedJson: String, listener: RustLiveVoiceV2TransportListener,
        ): FfiLiveVoiceEnvelope {
            this.options = options; this.targetRef = targetRef; this.startedJson = startedJson
            this.listener = listener
            listener.onOpen("RELAY")
            return envelope
        }
        override fun sendPcm16Uplink(pcm16: ByteArray): Int = ++uplinkChunks
        override fun triggerBargeIn(reason: String?) = envelope
        override fun sendTypedInput(text: String) = envelope
        override fun decideApproval(requestId: String, approve: Boolean) = envelope
        override fun cancelJob(jobId: String) = envelope
        override fun sendControlJson(controlJson: String) = Unit
        override fun setMuted(muted: Boolean) = envelope
        override fun onAppBackgrounded() = envelope
        override fun endSession(reason: String?) = envelope
        override fun ingestDownlinkPcm16(pcm16: ByteArray): RustLiveVoiceAudioChunk? = null
        override fun ingestServerFrame(rawJson: String, nowMs: Long) = envelope
        override fun snapshotJson() = envelope.copy(payloadJson = snapshotJson)
        override fun stats() = RustLiveVoiceTransportStats(
            state = RustLiveVoiceState.LISTENING, revision = 1L, socketOpen = true, sampleRateHz = 24_000,
            uplinkFramesSent = 0L, uplinkBytesSent = 0L, downlinkFramesReceived = 0L, downlinkBytesReceived = 0L,
            downlinkFramesDroppedCut = 0L, controlsSent = 0L, bargeInCount = 0L,
        )
    }

    private companion object {
        const val ENV = "env-hub"
        const val RELAY = "wss://relay.example.test"
        const val PHONE_KEY = "phone-noise-key"
        const val REMOTE_PUB = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
        val START_REQUEST = LiveV2StartRequest(
            targetRef = "thread:thr-1",
            media = LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000),
        )
        val STARTED_JSON = """
            {"sessionId":"sess_b21","epoch":"ep-1","scopeRevision":1,"expiresAt":1893456000000,
             "acceptedFeatures":{"canType":true,"canSaveSummary":false,"workScopes":[],"playbackFeedback":true,"observations":[]},
             "media":{"kind":"gemini_pcm","format":"${LiveV2AudioFormat.PCM16.wireValue}","sampleRateHz":24000}}
        """.trimIndent()
        val DEVICE_STATE_JSON = """
            {"hosts":[{"id":"local","label":"Mac"}],
             "devices":[{"hostId":"local","id":"sim-1","platform":"ios","name":"iPhone 17","physical":false}],
             "sessions":[{"threadId":"thr-1","hostId":"local","deviceId":"sim-1","platform":"ios"}]}
        """.trimIndent()
    }
}
