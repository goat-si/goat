package si.goat.mobile

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.*
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.TerminalT1FfiHooks
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustPrivacyCurtainState
import si.goat.mobile.features.liveview.devicepreview.*
import si.goat.mobile.features.liveview.overlay.LiveDevicePreviewSource
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.voice.live.*
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Android Beta .19 FFI Wiring Lane 4 verification suite covering:
 * 1. R-19D `DeviceStreamSessionHandle` & binary codecs (`LiveDevicePreviewSource`, `DevicePreviewLiveInput`)
 * 2. R-19D `LiveVoiceV2TransportHandle` & PCM16/control WS (`VoiceWsTransport`, `VoiceWsFraming`, `LiveVoiceV2WireClient`)
 * 3. R-17B/T1 Terminal Binary PTY negotiation, frame decoding & input (`LiveThreadsTerminalsStore`)
 * 4. Strict hygiene & ratchet parity (`<800L`, 0 reflection, 0 `java.util.Base64`) across all 6 owned files.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta19FfiWire4BinaryWsVoicePtyTest {

    @After
    fun resetStaticHooks() {
        DevicePreviewLiveInput.ffiHooks = DeviceStreamFfiHooks()
    }

    private fun locateRepoRoot(): File {
        var cur: File? = File(System.getProperty("user.dir") ?: ".").canonicalFile
        while (cur != null) {
            if (File(cur, "apps/mobile-android/app/build.gradle.kts").isFile) return cur
            cur = cur.parentFile
        }
        error("Could not locate repo root from ${System.getProperty("user.dir")}")
    }

    private fun sampleOpenOptions(wsPath: String): PenOpenSocketRequest = PenOpenSocketRequest(
        socketId = "sock-r19d-1",
        generation = 1L,
        nodeId = "node-mac-1",
        remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        localNoiseKeyB64 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=",
        localSignKeyB64 = "",
        relays = listOf("wss://relay.example.test"),
        fallbackRelays = emptyList(),
        direct = emptyList(),
        wsPath = wsPath,
    )

    private class FakeDeviceStreamBinding(
        private val path: String,
    ) : RustDeviceStreamSessionBinding {
        var openedOptions: PenOpenSocketRequest? = null
        var listener: RustDeviceStreamListener? = null
        var state: RustDeviceStreamSessionState = RustDeviceStreamSessionState.IDLE
        var sendError: Throwable? = null
        val sentInputs = mutableListOf<RustDeviceStreamInput>()
        val closedReasons = mutableListOf<String>()
        var handleClosedCount = 0

        override fun wsPath(): String = path

        override fun open(options: PenOpenSocketRequest, listener: RustDeviceStreamListener) {
            openedOptions = options
            this.listener = listener
            state = RustDeviceStreamSessionState.STREAMING
            listener.onOpen("DIRECT")
            listener.onInputReady(true)
        }

        override fun setAccessMode(mode: RustLiveViewAccessMode) = Unit
        override fun setPrivacyCurtain(curtain: RustPrivacyCurtainState) = Unit

        override fun sendInput(input: RustDeviceStreamInput) {
            sendError?.let { throw it }
            sentInputs += input
        }

        override fun encodeInputJson(input: RustDeviceStreamInput): String = "{}"
        override fun ingestBinaryFrame(data: ByteArray): RustDeviceStreamBinaryFrame? = null
        override fun ingestTextFrame(text: String) = Unit

        override fun closeStream(reason: String): Boolean {
            closedReasons += reason
            state = RustDeviceStreamSessionState.CLOSED
            return true
        }

        override fun stats(): RustDeviceStreamSessionStats = RustDeviceStreamSessionStats(
            state = state, framesReceived = 0L, bytesReceived = 0L, invalidFramesDropped = 0L,
            inputsSent = sentInputs.size.toLong(), lastSeq = 0L, width = 390, height = 844,
            inputReady = state == RustDeviceStreamSessionState.STREAMING, privacyCurtain = RustPrivacyCurtainState.Clear,
        )

        override fun close() {
            handleClosedCount++
        }
    }

    private class FakeDeviceRpcClient(
        override val liveViewDispatcher: CoroutineDispatcher,
        private val stateJson: String,
    ) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        val rpcCalls = mutableListOf<Triple<String?, String, JSONObject>>()
        val httpBytesCalls = mutableListOf<Pair<String?, String>>()
        val httpPosts = mutableListOf<Triple<String?, String, String>>()

        override suspend fun performLiveViewRpc(
            environmentId: String?,
            method: String,
            params: JSONObject,
            clientRequestId: String?,
        ): CoreValueResult<String> {
            rpcCalls += Triple(environmentId, method, JSONObject(params.toString()))
            return CoreValueResult.Success("""{"ok":true}""")
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> =
            CoreValueResult.Success(stateJson)

        override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> {
            httpPosts += Triple(environmentId, path, bodyJson)
            return CoreValueResult.Success("""{"ok":true}""")
        }

        override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> {
            httpBytesCalls += environmentId to path
            return CoreValueResult.Failure("should not poll http while binary stream is open", isUnavailable = true)
        }
    }

    private class FakeLiveVoiceTransportBinding : RustLiveVoiceV2TransportBinding {
        var openedOptions: PenOpenSocketRequest? = null
        var openedTargetRef: String? = null
        var openedStartedJson: String? = null
        var listener: RustLiveVoiceV2TransportListener? = null
        var openError: Throwable? = null
        val sentPcm = mutableListOf<ByteArray>()
        val sentControls = mutableListOf<String>()
        val endedReasons = mutableListOf<String?>()
        var mutedState = false
        var bargeInCount = 0L
        var closedCount = 0

        private fun env(state: RustLiveVoiceState, payload: String = "{}") = FfiLiveVoiceEnvelope(1, 1L, state, payload)

        override fun openSession(
            options: PenOpenSocketRequest,
            targetRef: String,
            startedJson: String,
            listener: RustLiveVoiceV2TransportListener,
        ): FfiLiveVoiceEnvelope {
            openError?.let { throw it }
            openedOptions = options
            openedTargetRef = targetRef
            openedStartedJson = startedJson
            this.listener = listener
            listener.onOpen("DIRECT")
            return env(RustLiveVoiceState.LISTENING, """{"state":"listening"}""")
        }

        override fun sendPcm16Uplink(pcm16: ByteArray): Int {
            if (mutedState) return 0
            sentPcm += pcm16.copyOf()
            return 1
        }

        override fun triggerBargeIn(reason: String?): FfiLiveVoiceEnvelope {
            bargeInCount++
            listener?.onBargeInCut("gen-1")
            return env(RustLiveVoiceState.INTERRUPTED, """{"state":"interrupted"}""")
        }

        override fun sendTypedInput(text: String): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.THINKING)
        override fun decideApproval(requestId: String, approve: Boolean): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.LISTENING)
        override fun cancelJob(jobId: String): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.LISTENING)
        override fun sendControlJson(controlJson: String) { sentControls += controlJson }

        override fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope {
            mutedState = muted
            return env(RustLiveVoiceState.LISTENING, """{"muted":$muted}""")
        }

        override fun onAppBackgrounded(): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.ENDED)

        override fun endSession(reason: String?): FfiLiveVoiceEnvelope {
            endedReasons += reason
            return env(RustLiveVoiceState.ENDED)
        }

        override fun ingestDownlinkPcm16(pcm16: ByteArray): RustLiveVoiceAudioChunk? = null
        override fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.LISTENING)
        override fun snapshotJson(): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.LISTENING)

        override fun stats(): RustLiveVoiceTransportStats = RustLiveVoiceTransportStats(
            state = RustLiveVoiceState.LISTENING, revision = 1L, socketOpen = closedCount == 0,
            sampleRateHz = 16_000, uplinkFramesSent = sentPcm.size.toLong(),
            uplinkBytesSent = sentPcm.sumOf { it.size.toLong() },
            downlinkFramesReceived = 0L, downlinkBytesReceived = 0L, downlinkFramesDroppedCut = 0L,
            controlsSent = sentControls.size.toLong(), bargeInCount = bargeInCount,
        )

        override fun close() { closedCount++ }
    }

    // ---- 1. R-19D DevicePreviewLiveInput FFI Delegation & Contract Parity ----

    @Test
    fun devicePreviewLiveInput_delegatesCodecsAndDimensionsToRustFfiFirstWithExactStubParity() {
        val encodedCalls = mutableListOf<RustDeviceStreamInput>()
        val decodedCalls = AtomicInteger(0)
        DevicePreviewLiveInput.ffiHooks = DeviceStreamFfiHooks(
            isRoute = { it.startsWith("/ws/device-stream") },
            isBinaryFrame = { it.size >= 2 && it[0] == 'D'.code.toByte() && it[1] == '1'.code.toByte() },
            decodeFrame = { data ->
                decodedCalls.incrementAndGet()
                RustDeviceStreamBinaryFrame(7L, 1179, 2556, 1234L, RustDeviceStreamImageFormat.WEBP, true, data)
            },
            encodeInputJson = { input ->
                encodedCalls += input
                when (input) {
                    is RustDeviceStreamInput.Tap -> """{"type":"tap","x":5000,"y":2500,"ffi":true}"""
                    is RustDeviceStreamInput.Key -> """{"type":"pressKey","key":"${input.key}","ffi":true}"""
                    RustDeviceStreamInput.ReleaseHid -> """{"type":"releaseHid","ffi":true}"""
                    else -> null
                }
            },
            normalizeWsPath = { d, h, p -> "/ws/device-stream?device=$d&hostId=$h&platform=$p" },
        )

        assertTrue(DevicePreviewLiveInput.isDeviceStreamRoute("/ws/device-stream?device=sim-1"))
        assertTrue(DevicePreviewLiveInput.isDeviceStreamBinaryFrame(byteArrayOf('D'.code.toByte(), '1'.code.toByte(), 1)))
        assertEquals(
            "/ws/device-stream?device=sim-1&hostId=local&platform=ios",
            DevicePreviewLiveInput.normalizeDeviceStreamWsPath("sim-1", "local", "ios"),
        )
        val tapJson = DevicePreviewLiveInput.encodePhoneRelayInput(DeviceInput.Tap(0.5, 0.25))!!
        assertTrue("encodePhoneRelayInput must delegate to Rust FFI when available", tapJson.getBoolean("ffi"))
        assertEquals(5000, tapJson.getInt("x"))
        assertTrue(DevicePreviewLiveInput.encodePhoneRelayKeyInput("Enter")!!.getBoolean("ffi"))
        assertTrue(DevicePreviewLiveInput.encodePhoneRelayReleaseHid().getBoolean("ffi"))
        assertEquals(3, encodedCalls.size)

        // Rust FFI decodes WebP/D1 dimensions natively without manual Kotlin parsing
        assertEquals(1179 to 2556, DevicePreviewLiveInput.parsePreviewImageDimensions(byteArrayOf(1, 2, 3)))
        assertEquals(1, decodedCalls.get())
    }

    // ---- 2. R-19D LiveDevicePreviewSource DeviceStreamSessionHandle Wiring ----

    @Test
    fun liveDevicePreviewSource_streamsBinaryFramesRoutesInputViaRustHandleAndSurfacesErrorsHonestly() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val stateJson = """
            {"hosts":[{"id":"local","label":"Mac"}],
             "devices":[{"hostId":"local","id":"sim-1","platform":"ios","name":"iPhone 17","physical":false}],
             "sessions":[{"threadId":"thr-1","hostId":"local","deviceId":"sim-1","platform":"ios"}]}
        """.trimIndent()
        val rpcClient = FakeDeviceRpcClient(dispatcher, stateJson)
        val fakeBinding = FakeDeviceStreamBinding("/ws/device-stream?device=sim-1&hostId=local&platform=ios")
        val source = LiveDevicePreviewSource(
            coreClient = rpcClient,
            streamSessionFactory = { _, _ -> fakeBinding },
            penStreamOpenOptionsProvider = { _, wsPath -> sampleOpenOptions(wsPath) },
        )
        val vm = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-1")
        val handle = source.connect("env-1::thr-1", vm)
        try {
            runCurrent()
            assertEquals("/ws/device-stream?device=sim-1&hostId=local&platform=ios", fakeBinding.openedOptions?.wsPath)
            assertTrue("HTTP screenshot polling must pause while R-19D binary WS is streaming", rpcClient.httpBytesCalls.isEmpty())

            // Deliver zero-copy binary image frame via RustDeviceStreamListener
            val framePayload = byteArrayOf(1, 2, 3, 4, 5)
            fakeBinding.listener!!.onImageFrame(
                RustDeviceStreamBinaryFrame(1L, 390, 844, 100L, RustDeviceStreamImageFormat.JPEG, true, framePayload),
            )
            assertArrayEquals(framePayload, vm.uiState.value.frame)
            assertEquals(390, vm.uiState.value.frameWidth)
            assertEquals(844, vm.uiState.value.frameHeight)

            // Interactive inputs route directly through RustDeviceStreamSessionBinding (0 phoneInput RPCs!)
            val key = DevicePreviewKey("local", "sim-1")
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.25))
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.HOME))
            source.client.sendKey(key, "Enter", isDown = true)
            source.client.sendText(key, "hello")
            source.client.releaseHid(key)
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.ROTATE))

            assertTrue("Binary WS inputs must not duplicate device_settings RPCs", rpcClient.rpcCalls.isEmpty())
            assertTrue("Binary WS rotate must not post HTTP /api/device/action", rpcClient.httpPosts.isEmpty())
            assertEquals(6, fakeBinding.sentInputs.size)
            assertTrue(fakeBinding.sentInputs[0] is RustDeviceStreamInput.Tap)
            assertEquals(RustDeviceStreamInput.Button(RustDeviceStreamButton.HOME), fakeBinding.sentInputs[1])
            assertTrue(fakeBinding.sentInputs[2] is RustDeviceStreamInput.Key)
            assertTrue(fakeBinding.sentInputs[3] is RustDeviceStreamInput.Text)
            assertEquals(RustDeviceStreamInput.ReleaseHid, fakeBinding.sentInputs[4])
            assertEquals(RustDeviceStreamInput.SetOrientation("landscape_left"), fakeBinding.sentInputs[5])
            assertEquals(DeviceOrientation.LANDSCAPE_LEFT, vm.uiState.value.orientation)

            // Control event updates orientation from host stream
            fakeBinding.listener!!.onControlEvent("""{"orientation":"landscape_right"}""")
            assertEquals(DeviceOrientation.LANDSCAPE_RIGHT, vm.uiState.value.orientation)

            // Negative case: privacy-curtain error while streaming surfaces honestly & rolls back orientation!
            fakeBinding.sendError = IllegalStateException("privacy curtain engaged")
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.ROTATE))
            assertEquals("Failed rotate must not advance orientation", DeviceOrientation.LANDSCAPE_RIGHT, vm.uiState.value.orientation)
            val errNotice = (vm.uiState.value.errorMessage as? Wave11FText.Raw)?.text
            assertEquals("privacy curtain engaged", errNotice)
        } finally {
            handle.close()
        }
        assertTrue(fakeBinding.closedReasons.contains("client_closed"))
        assertTrue(fakeBinding.handleClosedCount >= 1)
    }

    // ---- 3. R-19D LiveVoiceV2TransportHandle Wiring, Backpressure & Fail-Closed Errors ----

    @Test
    fun rustPenVoiceWsTransport_streamsPcm16ControlsHandles100DownlinkChunksAndFailsClosed() = runTest {
        val fakeBinding = FakeLiveVoiceTransportBinding()
        val bargeInCuts = mutableListOf<String?>()
        val relayHost = HostConnectionSummary(
            id = "env-relay", name = "Relay Mac", routeKind = ConnectionRouteKind.PEN_RELAY,
            endpointSummary = "https://relay.pen.goat.si", isActive = true, isOnline = true,
        )
        val baseClient = UnboundGoatCoreClient()
        val coreClient = object : GoatCoreClient by baseClient {
            override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(baseClient.workspace.value.copy(hosts = listOf(relayHost)))
        }

        val bootstrap = RustLiveVoiceSessionBootstrap(
            openOptions = sampleOpenOptions("/ws/speech/live/v2/sess_r19d"),
            targetRef = "thread:thr-1",
            startedJson = """{"sessionId":"sess_r19d","epoch":"ep-1"}""",
            sampleRateHz = 16_000,
            onBargeInCut = { bargeInCuts += it },
        )
        val transport = HostVoiceWsTransport(
            coreClient = coreClient,
            environmentId = "env-relay",
            rustBootstrapProvider = { bootstrap },
            rustTransportFactory = { _, envId, hz ->
                assertEquals("env-relay", envId)
                assertEquals(16_000, hz)
                fakeBinding
            },
        )

        // Path traversal fails closed before opening Rust transport
        val badPathErr = runCatching { transport.connect("/ws/speech/live/v2/../escape") }.exceptionOrNull() as? LiveVoiceV2Error
        assertEquals(LiveV2ErrorCode.INVALID_FRAME, badPathErr?.code)

        // Valid Pen Relay session opens directly via R-19D RustLiveVoiceV2TransportBinding!
        val conn = transport.connect("/ws/speech/live/v2/sess_r19d") as RustLiveVoiceV2WsConnection
        assertEquals("/ws/speech/live/v2/sess_r19d", fakeBinding.openedOptions?.wsPath)
        assertEquals("thread:thr-1", fakeBinding.openedTargetRef)

        val pcm = ByteArray(320) { (it and 0x7F).toByte() }
        assertTrue(conn.sendAudio(pcm))
        assertFalse("Odd-byte PCM16 must be rejected", conn.sendAudio(ByteArray(3)))
        assertTrue(conn.sendText("""{"kind":"stop"}"""))
        assertEquals(1, fakeBinding.sentPcm.size)
        assertEquals(listOf("""{"kind":"stop"}"""), fakeBinding.sentControls)

        // Verify >64 consecutive downlink chunks flow cleanly without starving pendingAudio counter!
        val totalChunks = 80
        repeat(totalChunks) { idx ->
            fakeBinding.listener!!.onAudioDownlink(RustLiveVoiceAudioChunk(byteArrayOf(idx.toByte(), 0x10), 16_000, "gen-1", idx.toLong() + 1L))
        }
        fakeBinding.listener!!.onEvent(FfiLiveVoiceEnvelope(1, 2L, RustLiveVoiceState.SPEAKING, """{"kind":"phase"}"""))
        conn.triggerBargeIn("user_speech")
        assertEquals(listOf("gen-1"), bargeInCuts)

        // Collect 64 buffered chunks + event, then emit 20 more chunks to prove counter decrements on consume
        val firstBatch = conn.incomingFrames.take(65).toList()
        assertEquals(64, firstBatch.filterIsInstance<LiveVoiceWsFrame.BinaryAudio>().size)
        assertEquals(1, firstBatch.filterIsInstance<LiveVoiceWsFrame.Text>().size)

        repeat(20) { idx ->
            fakeBinding.listener!!.onAudioDownlink(RustLiveVoiceAudioChunk(byteArrayOf(0x22, idx.toByte()), 16_000, "gen-2", 100L + idx))
        }
        conn.close(1000, "client_stop")
        conn.close(1000, "duplicate_ignored")
        val secondBatch = conn.incomingFrames.toList()
        assertEquals(20, secondBatch.filterIsInstance<LiveVoiceWsFrame.BinaryAudio>().size)
        assertEquals(1, secondBatch.filterIsInstance<LiveVoiceWsFrame.Closed>().size)
        assertEquals(1, fakeBinding.closedCount)
        assertEquals(listOf("client_stop"), fakeBinding.endedReasons)

        // Negative case: openSession RustLiveVoiceError closes handle (zero leak!) and maps to INVALID_FRAME
        val failingBinding = FakeLiveVoiceTransportBinding().apply {
            openError = RustLiveVoiceError.InvalidInput("ws_path", "mismatch")
        }
        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?) =
                    LiveVoiceHttpResponse(200, "{}".toByteArray())
            },
            webSocket = transport,
        )
        val openFailed = wireClient.openRustTransportSession(null, "env-relay", "sess_r19d", bootstrap) { _, _, _ -> failingBinding }
        assertTrue(openFailed.isFailure)
        assertEquals(LiveV2ErrorCode.INVALID_FRAME, (openFailed.exceptionOrNull() as LiveVoiceV2Error).code)
        assertEquals("Failed openSession must close Rust handle without leaking", 1, failingBinding.closedCount)
    }

    // ---- 4. R-17B/T1 Terminal Binary PTY Negotiation, Decode & Input Dispatch ----

    @Test
    fun liveThreadsTerminalsStore_negotiatesT1DecodesBinaryPtyAndDispatchesInput() = runTest {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost(
            environmentId = "env-1", label = "Mac", nodeId = "node-1",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-1", relays = listOf("wss://relay.example.test"), direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val rt = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Connected("env-1", "Mac", "Pen Relay"), "Mac", "G", 0, emptyList(), emptyList(), emptyList(), emptyList(), emptyList())),
            pairingFlow = MutableStateFlow(PairingState.Ready),
            threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(),
            hostLookup = { if (it == "env-1") host else null },
            allHostsProvider = { listOf(host) },
            ioDispatcher = UnconfinedTestDispatcher(testScheduler),
            clockMs = { 10_000L },
        )
        rt.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-pty-1", 1L)

        val capOffers = mutableListOf<String>()
        val directInputs = mutableListOf<String>()
        var granted = false
        val fakePen = Any()
        val hooks = TerminalT1FfiHooks(
            offerCapabilities = { pen, sock, reqId, zstd, sb, t1 ->
                assertEquals(fakePen, pen); assertEquals("sock-pty-1", sock); assertTrue(zstd); assertFalse(sb); assertTrue(t1)
                capOffers += reqId
                granted = true
                true
            },
            isGranted = { pen, sock -> pen === fakePen && sock == "sock-pty-1" && granted },
            isBinaryFrame = { it.size >= 2 && it[0] == 'T'.code.toByte() && it[1] == '1'.code.toByte() },
            decodeBinaryFrame = { data ->
                RustTerminalBinaryOutputFrame(
                    subId = "sub-1", terminalId = "term-t1", epoch = 3L, position = 42L,
                    gap = false, reset = false, data = data.copyOfRange(2, data.size),
                )
            },
            decodeJsonFallback = { _ ->
                RustTerminalBinaryOutputFrame(
                    subId = "sub-1", terminalId = "term-t1", epoch = 3L, position = 55L,
                    gap = false, reset = false, data = "fallback line\n".toByteArray(),
                )
            },
            encodeInputFrame = { tid, data, _, _, _ -> """{"type":"terminal_input","terminalId":"$tid","data":"$data"}""" },
            sendInput = { pen, sock, tid, data, _, _, _ ->
                if (pen === fakePen && sock == "sock-pty-1") { directInputs += "$tid:$data"; true } else false
            },
        )
        val store = LiveThreadsTerminalsStore(rt, t1Hooks = hooks, rawPenTransportProvider = { fakePen })

        // 1. Negotiate T1 once per socket (idempotent second call)
        assertTrue(store.negotiateTerminalBinary("env-1"))
        assertTrue(store.negotiateTerminalBinary("env-1"))
        assertEquals(1, capOffers.size)
        assertTrue(store.isTerminalBinaryGranted("env-1"))

        // 2. Non-T1 binary bytes fail closed; valid T1 binary frame feeds LiveTerminalFrameState + roster
        assertNull(store.handleInboundTerminalBinaryFrame("env-1", byteArrayOf(0x00, 0x01)))
        val t1Frame = byteArrayOf('T'.code.toByte(), '1'.code.toByte()) + "hello from T1\n".toByteArray()
        val decoded = store.handleInboundTerminalBinaryFrame("env-1", t1Frame)
        assertNotNull(decoded)
        assertEquals(3L, decoded!!.epoch)
        assertEquals(42L, decoded.position)

        val session = rt.frames.terminalState.getSession("term-t1")
        assertNotNull(session)
        assertEquals(3L, session!!.cursor.epoch)
        assertEquals(42L, session.cursor.byteOffset)
        assertEquals(listOf("hello from T1"), session.outputLines.map { it.text })
        assertTrue(store.threadsTerminals.value.any { it.sessionId == "term-t1" })

        // 3. JSON fallback output also decodes via Rust FFI into LiveTerminalFrameState
        assertNotNull(store.handleInboundTerminalOutputJsonFallback("env-1", """{"type":"terminal_output"}"""))
        assertEquals(55L, rt.frames.terminalState.getSession("term-t1")!!.cursor.byteOffset)

        // 4. Terminal input prefers direct Rust PenTransportManager; rejects empty data fail-closed
        assertTrue(store.sendTerminalInputT1("env-1", "term-t1", "ls\n"))
        assertFalse(store.sendTerminalInputT1("env-1", "term-t1", ""))
        assertEquals(listOf("term-t1:ls\n"), directInputs)

        // 5. Disconnect clears per-socket offer cache so reconnect renegotiates cleanly
        store.onEnvironmentDisconnected("env-1")
        assertTrue(store.negotiateTerminalBinary("env-1"))
        assertEquals(2, capOffers.size)
    }

    // ---- 5. Hygiene & Ratchet Guardrail for All 6 Owned Production Files ----

    @Test
    fun allSixOwnedProductionFilesRespectSizeZeroReflectionZeroBase64AndWireWave19Ffi() {
        val repoRoot = locateRepoRoot()
        val mainRoot = File(repoRoot, "apps/mobile-android/app/src/main/java/si/goat/mobile")
        val ownedFiles = listOf(
            "features/liveview/overlay/LiveDevicePreviewSource.kt",
            "features/liveview/devicepreview/DevicePreviewLiveInput.kt",
            "features/voice/live/VoiceWsTransport.kt",
            "features/voice/live/VoiceWsFraming.kt",
            "features/voice/live/LiveVoiceV2WireClient.kt",
            "features/devtools/LiveThreadsTerminalsStore.kt",
        )
        for (rel in ownedFiles) {
            val file = File(mainRoot, rel)
            assertTrue("Missing owned file: $rel", file.isFile)
            val text = file.readText()
            val lineCount = text.lines().size
            assertTrue("$rel has $lineCount lines (must be strictly < 800)", lineCount < 800)
            assertFalse("$rel must not use Class.forName", text.contains("Class.forName"))
            assertFalse("$rel must not use java.lang.reflect", text.contains("java.lang.reflect"))
            assertFalse("$rel must not use java.util.Base64", text.contains("java.util.Base64"))
            assertTrue("$rel must wire DirectWave19BinaryWsAndPushUniFfi", text.contains("DirectWave19BinaryWsAndPushUniFfi"))
        }
    }
}
