package si.goat.mobile

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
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
 * 4. All C-Gate R1 P0/P1/P2/P3 regression proofs + `<800L`/0-reflection/0-Base64 hygiene ratchets.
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
        socketId = "sock-r19d-1", generation = 1L, nodeId = "node-mac-1",
        remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        localNoiseKeyB64 = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=",
        localSignKeyB64 = "", relays = listOf("wss://relay.example.test"),
        fallbackRelays = emptyList(), direct = emptyList(), wsPath = wsPath,
    )

    private class FakeDeviceStreamBinding(
        private val path: String,
        val initialAccessMode: RustLiveViewAccessMode = RustLiveViewAccessMode.CONTROL,
    ) : RustDeviceStreamSessionBinding {
        var openedOptions: PenOpenSocketRequest? = null
        var listener: RustDeviceStreamListener? = null
        var state: RustDeviceStreamSessionState = RustDeviceStreamSessionState.IDLE
        var currentAccessMode: RustLiveViewAccessMode = initialAccessMode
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

        override fun setAccessMode(mode: RustLiveViewAccessMode) { currentAccessMode = mode }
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

        override fun close() { handleClosedCount++ }
    }

    private class FakeDeviceRpcClient(
        override val liveViewDispatcher: CoroutineDispatcher,
        private val stateJson: String,
    ) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        val rpcCalls = mutableListOf<Triple<String?, String, JSONObject>>()
        val httpBytesCalls = mutableListOf<Pair<String?, String>>()
        val httpPosts = mutableListOf<Triple<String?, String, String>>()

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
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
            return CoreValueResult.Success(byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47) to "image/png")
        }
    }

    private class FakeLiveVoiceTransportBinding(
        private val autoOpen: Boolean = true,
    ) : RustLiveVoiceV2TransportBinding {
        var openedOptions: PenOpenSocketRequest? = null
        var openedTargetRef: String? = null
        var openedStartedJson: String? = null
        var listener: RustLiveVoiceV2TransportListener? = null
        var openError: Throwable? = null
        var snapshotPayloadJson: String = """
            {
              "schemaVersion": 1, "environmentId": "env-relay", "revision": 2, "state": "speaking",
              "binding": { "sessionId": "sess_r19d", "epoch": "ep-1", "scopeRevision": 1 },
              "canType": true, "micActive": true, "muted": false, "audioPlaybackActive": true,
              "cutActive": false, "activeTurnId": 2, "activeOutputGeneration": "gen-42",
              "lastSeq": 7, "needsResync": false, "reconnectAttempt": 0, "maxReconnectAttempts": 3,
              "bargeInCount": 0, "openApprovalIds": [],
              "transcriptTurns": [
                {"turnId":"t-1","segmentId":"s-1","utteranceId":"u-1","role":"user","text":"Hi GOAT","rev":3,"finalized":true,"interrupted":false,"updatedAtMs":1000},
                {"turnId":"t-2","segmentId":"s-2","utteranceId":"u-2","role":"assistant","text":"Hello from Rust","rev":5,"outputGeneration":"gen-42","finalized":false,"interrupted":false,"updatedAtMs":1001}
              ],
              "consumerOauthProxyingAllowed": false
            }
        """.trimIndent()
        val sentPcm = mutableListOf<ByteArray>()
        val sentControls = mutableListOf<String>()
        val endedReasons = mutableListOf<String?>()
        var mutedState = false
        var bargeInCount = 0L
        var closedCount = 0

        private fun env(state: RustLiveVoiceState, payload: String = "{}") = FfiLiveVoiceEnvelope(1, 2L, state, payload)

        override fun openSession(
            options: PenOpenSocketRequest, targetRef: String, startedJson: String, listener: RustLiveVoiceV2TransportListener,
        ): FfiLiveVoiceEnvelope {
            openError?.let { throw it }
            openedOptions = options; openedTargetRef = targetRef; openedStartedJson = startedJson
            this.listener = listener
            if (autoOpen) listener.onOpen("DIRECT")
            return env(RustLiveVoiceState.LISTENING, """{"state":"listening"}""")
        }

        override fun sendPcm16Uplink(pcm16: ByteArray): Int {
            if (mutedState) return 0
            sentPcm += pcm16.copyOf()
            return 1
        }

        override fun triggerBargeIn(reason: String?): FfiLiveVoiceEnvelope {
            bargeInCount++
            listener?.onBargeInCut("gen-42")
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
        override fun endSession(reason: String?): FfiLiveVoiceEnvelope { endedReasons += reason; return env(RustLiveVoiceState.ENDED) }
        override fun ingestDownlinkPcm16(pcm16: ByteArray): RustLiveVoiceAudioChunk? = null
        override fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.LISTENING)
        override fun snapshotJson(): FfiLiveVoiceEnvelope = env(RustLiveVoiceState.SPEAKING, snapshotPayloadJson)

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
        assertTrue(tapJson.getBoolean("ffi"))
        assertEquals(5000, tapJson.getInt("x"))
        assertTrue(DevicePreviewLiveInput.encodePhoneRelayKeyInput("Enter")!!.getBoolean("ffi"))
        assertTrue(DevicePreviewLiveInput.encodePhoneRelayReleaseHid().getBoolean("ffi"))
        assertEquals(3, encodedCalls.size)
        assertEquals(1179 to 2556, DevicePreviewLiveInput.parsePreviewImageDimensions(byteArrayOf(1, 2, 3)))
        assertEquals(1, decodedCalls.get())
    }

    // ---- 2. R-19D LiveDevicePreviewSource DeviceStreamSessionHandle + R1 P1/P2 Fixes ----

    @Test
    fun liveDevicePreviewSource_streamsBinaryFramesHonorsAccessModeUnmountsAndStopsRedialStorms() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val stateJson = """
            {"hosts":[{"id":"local","label":"Mac"}],
             "devices":[{"hostId":"local","id":"sim-1","platform":"ios","name":"iPhone 17","physical":false}],
             "sessions":[{"threadId":"thr-1","hostId":"local","deviceId":"sim-1","platform":"ios"}]}
        """.trimIndent()
        val rpcClient = FakeDeviceRpcClient(dispatcher, stateJson)
        val createdBindings = mutableListOf<FakeDeviceStreamBinding>()
        var nowMs = 10_000L
        val source = LiveDevicePreviewSource(
            coreClient = rpcClient,
            clockMs = { nowMs },
            streamSessionFactory = { _, cfg ->
                FakeDeviceStreamBinding("/ws/device-stream?device=sim-1&hostId=local&platform=ios", cfg.accessMode)
                    .also { createdBindings += it }
            },
            penStreamOpenOptionsProvider = { _, wsPath -> sampleOpenOptions(wsPath) },
        )
        val vm1 = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-1")
        val vm2 = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-1")
        vm1.setLiveAccess(DeviceLiveAccess.VIEW)
        val h1 = source.connect("env-1::thr-1", vm1)
        val h2 = source.connect("env-1::thr-1", vm2)
        try {
            runCurrent()
            val fakeBinding = createdBindings.single()
            assertEquals(RustLiveViewAccessMode.VIEW_ONLY, fakeBinding.initialAccessMode)
            assertTrue("HTTP polling must pause while R-19D binary WS is open", rpcClient.httpBytesCalls.isEmpty())

            // Switching access mode updates Rust binding accessMode dynamically (P1 #6)
            vm1.setLiveAccess(DeviceLiveAccess.CONTROL)
            nowMs += HUB_STREAM_POLL_INTERVAL_MS
            advanceTimeBy(HUB_STREAM_POLL_INTERVAL_MS)
            runCurrent()
            assertEquals(RustLiveViewAccessMode.CONTROL, fakeBinding.currentAccessMode)

            // onImageFrame fans out to BOTH mounted VMs (P1 #8)
            val payload = byteArrayOf(1, 2, 3, 4, 5)
            fakeBinding.listener!!.onImageFrame(
                RustDeviceStreamBinaryFrame(1L, 390, 844, 100L, RustDeviceStreamImageFormat.JPEG, true, payload),
            )
            assertArrayEquals(payload, vm1.uiState.value.frame)
            assertArrayEquals(payload, vm2.uiState.value.frame)

            // Interactive inputs route directly through RustDeviceStreamSessionBinding (0 RPCs)
            val key = DevicePreviewKey("local", "sim-1")
            source.client.sendInput(key, DeviceInput.Tap(0.5, 0.25))
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.HOME))
            source.client.sendKey(key, "Enter", isDown = true)
            source.client.sendText(key, "hello")
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.ROTATE))
            assertTrue(rpcClient.rpcCalls.isEmpty())
            assertTrue(rpcClient.httpPosts.isEmpty())
            assertEquals(DeviceOrientation.LANDSCAPE_LEFT, vm1.uiState.value.orientation)

            // Privacy-curtain error surfaces honestly & rolls back orientation; releaseHid does NOT wipe notice (P2 #11)
            fakeBinding.sendError = IllegalStateException("privacy curtain engaged")
            source.client.sendInput(key, DeviceInput.Button(DeviceHardwareButton.ROTATE))
            assertEquals(DeviceOrientation.LANDSCAPE_LEFT, vm1.uiState.value.orientation)
            assertEquals("privacy curtain engaged", (vm1.uiState.value.errorMessage as? Wave11FText.Raw)?.text)
            fakeBinding.sendError = null
            source.client.releaseHid(key)
            assertEquals("releaseHid must NOT wipe active action notice", "privacy curtain engaged", (vm1.uiState.value.errorMessage as? Wave11FText.Raw)?.text)

            // Permanent close (404 / refusalReason) latches binary stream disabled for this generation — NO redial storm! (P1 #7)
            fakeBinding.listener!!.onClose(RustDeviceStreamCloseEvent("sock-r19d-1", 1L, 404, "not_found", false, "unsupported", null))
            assertEquals(1, fakeBinding.handleClosedCount)
            nowMs += 5_000L
            advanceTimeBy(HUB_STREAM_POLL_INTERVAL_MS * 3)
            runCurrent()
            assertEquals("Permanent close must latch binary stream disabled without redial storm", 1, createdBindings.size)
            assertTrue("Should fall back cleanly to HTTP polling after permanent close", rpcClient.httpBytesCalls.isNotEmpty())
        } finally {
            h1.close()
            h2.close()
            runCurrent()
        }

        // Unmounting (liveAccess = OFF) closes active binary stream cleanly (P1 #6)
        createdBindings.clear()
        val vm3 = DevicePreviewViewModel(client = source.client, threadId = "env-1::thr-1")
        val h3 = source.connect("env-1::thr-1", vm3)
        try {
            runCurrent()
            assertEquals(1, createdBindings.size)
            vm3.setLiveAccess(DeviceLiveAccess.OFF)
            nowMs += HUB_STREAM_POLL_INTERVAL_MS * 2
            advanceTimeBy(HUB_STREAM_POLL_INTERVAL_MS * 2)
            runCurrent()
            assertTrue("Unmounting via OFF must close binary stream handle", createdBindings.single().handleClosedCount >= 1)
        } finally {
            h3.close()
            runCurrent()
        }
    }

    // ---- 3. R-19D LiveVoiceV2TransportHandle + R1 P0 #1, P0 #2, P1 #3/#4/#5, P2 #9/#10 Fixes ----

    @Test
    fun rustLiveVoice_projectsTransitionEnvelopesAwaitsAsyncOpenDisposesOnRemoteCloseAndDropsStaleBargeInAudio() = runTest {
        val fakeBinding = FakeLiveVoiceTransportBinding(autoOpen = false)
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
            startedJson = """{"sessionId":"sess_r19d","epoch":"ep-1","scopeRevision":1}""",
            sampleRateHz = 16_000,
            onBargeInCut = { bargeInCuts += it },
        )
        val transport = HostVoiceWsTransport(
            coreClient = coreClient, environmentId = "env-relay",
            rustBootstrapProvider = { bootstrap },
            rustTransportFactory = { _, _, _ -> fakeBinding },
        )

        // P1 #5: connect() MUST await async onOpen before returning!
        val connectDeferred = async { transport.connect("/ws/speech/live/v2/sess_r19d") }
        runCurrent()
        assertFalse("connect() must not return before async onOpen fires", connectDeferred.isCompleted)
        fakeBinding.listener!!.onOpen("DIRECT")
        val conn = connectDeferred.await() as RustLiveVoiceV2WsConnection

        // P0 #2 + R2 P1 #1/#2: Rust LiveVoiceTransitionResult envelopes project to strictly contiguous
        // LiveV2ServerFrame sequences with exact LiveVoiceTranscriptTurn fields (finalized, interrupted, utteranceId, rev)!
        val v2Binding = LiveV2Binding("sess_r19d", "ep-1", 1L)
        fakeBinding.listener!!.onEvent(
            FfiLiveVoiceEnvelope(1, 2L, RustLiveVoiceState.SPEAKING, """{"schemaVersion":1,"revision":2,"state":"speaking","actions":[]}"""),
        )
        // Second event: Rust lastSeq jumps to 12, assistant turn becomes interrupted, plus a third event with no turns and lastSeq jump to 25.
        fakeBinding.snapshotPayloadJson = """
            {
              "schemaVersion": 1, "environmentId": "env-relay", "revision": 3, "state": "interrupted",
              "binding": { "sessionId": "sess_r19d", "epoch": "ep-1", "scopeRevision": 1 },
              "canType": true, "micActive": true, "muted": false, "audioPlaybackActive": false,
              "cutActive": true, "activeTurnId": 2, "activeOutputGeneration": "gen-42",
              "lastSeq": 12, "needsResync": false, "reconnectAttempt": 0, "maxReconnectAttempts": 3,
              "bargeInCount": 1, "openApprovalIds": [],
              "transcriptTurns": [
                {"turnId":"t-1","segmentId":"s-1","utteranceId":"u-1","role":"user","text":"Hi GOAT","rev":3,"finalized":true,"interrupted":false,"updatedAtMs":1000},
                {"turnId":"t-2","segmentId":"s-2","utteranceId":"u-2","role":"assistant","text":"Hello from","rev":6,"outputGeneration":"gen-42","finalized":true,"interrupted":true,"updatedAtMs":1002}
              ],
              "consumerOauthProxyingAllowed": false
            }
        """.trimIndent()
        fakeBinding.listener!!.onEvent(
            FfiLiveVoiceEnvelope(1, 3L, RustLiveVoiceState.INTERRUPTED, """{"schemaVersion":1,"revision":3,"state":"interrupted","actions":[]}"""),
        )
        fakeBinding.snapshotPayloadJson = """
            {
              "schemaVersion": 1, "environmentId": "env-relay", "revision": 4, "state": "listening",
              "binding": { "sessionId": "sess_r19d", "epoch": "ep-1", "scopeRevision": 1 },
              "canType": true, "micActive": true, "muted": false, "audioPlaybackActive": false,
              "cutActive": false, "activeTurnId": 3, "activeOutputGeneration": null,
              "lastSeq": 25, "needsResync": false, "reconnectAttempt": 0, "maxReconnectAttempts": 3,
              "bargeInCount": 1, "openApprovalIds": [], "transcriptTurns": [],
              "consumerOauthProxyingAllowed": false
            }
        """.trimIndent()
        fakeBinding.listener!!.onEvent(
            FfiLiveVoiceEnvelope(1, 4L, RustLiveVoiceState.LISTENING, """{"schemaVersion":1,"revision":4,"state":"listening","actions":[]}"""),
        )

        val projectedFrames = conn.incomingFrames.take(5).toList().filterIsInstance<LiveVoiceWsFrame.Text>()
        assertEquals(5, projectedFrames.size)
        val decoded = projectedFrames.map { frame ->
            LiveVoiceV2Codec.decodeServerFrame(frame.payload, v2Binding).also {
                assertNotNull("Projected frame must decode cleanly: ${frame.payload}", it)
            }!!
        }
        // Strictly contiguous sequence numbers 1..5 regardless of Rust lastSeq jumps (7 -> 12 -> 25)
        assertEquals(listOf(1L, 2L, 3L, 4L, 5L), decoded.map { it.seq })

        val snap1 = (decoded[0].payload as LiveV2ServerPayload.Snapshot).snapshot
        assertEquals(1L, snap1.throughSeq)
        assertEquals(1, snap1.recentFinals.size)
        assertEquals("u-1", snap1.recentFinals[0].caption.utteranceId)
        assertEquals(LiveV2CaptionOp.FINAL, snap1.recentFinals[0].caption.op)
        assertEquals(3L, snap1.recentFinals[0].caption.rev)
        assertEquals(1, snap1.activeSegments.size)
        assertEquals("u-2", snap1.activeSegments[0].caption.utteranceId)
        assertEquals(LiveV2CaptionOp.REPLACE, snap1.activeSegments[0].caption.op)
        assertEquals(5L, snap1.activeSegments[0].caption.rev)
        assertEquals("gen-42", snap1.activeSegments[0].caption.outputGeneration)

        val phase1 = (decoded[1].payload as LiveV2ServerPayload.Phase).phase
        assertEquals(LiveV2OutputPhase.PLAYING, phase1.output)
        assertEquals("gen-42", phase1.outputGeneration)

        // Second snapshot throughSeq (3) is strictly > StateHolder.lastSeq after phase1 (2), so it is NOT dropped!
        val snap2 = (decoded[2].payload as LiveV2ServerPayload.Snapshot).snapshot
        assertEquals(3L, snap2.throughSeq)
        assertTrue("Second snapshot throughSeq must strictly exceed prior phase seq", snap2.throughSeq > decoded[1].seq)
        assertEquals(0, snap2.activeSegments.size)
        assertEquals(2, snap2.recentFinals.size)
        val interruptedCap = snap2.recentFinals[1].caption
        assertEquals("u-2", interruptedCap.utteranceId)
        assertEquals(LiveV2CaptionOp.INTERRUPT, interruptedCap.op)
        assertEquals(6L, interruptedCap.rev)
        assertEquals("gen-42", interruptedCap.outputGeneration)

        val phase2 = (decoded[3].payload as LiveV2ServerPayload.Phase).phase
        assertEquals(LiveV2OutputPhase.CUT, phase2.output)
        val phase3 = (decoded[4].payload as LiveV2ServerPayload.Phase).phase
        assertEquals(LiveV2OutputPhase.IDLE, phase3.output)

        // P2 #9: Barge-in bumps audioEpoch so stale queued audio is dropped while fresh audio emits & pendingAudio stays accurate!
        repeat(10) { idx ->
            fakeBinding.listener!!.onAudioDownlink(RustLiveVoiceAudioChunk(byteArrayOf(0x01, idx.toByte()), 16_000, "gen-42", idx.toLong() + 1L))
        }
        conn.triggerBargeIn("user_speech")
        assertEquals(listOf("gen-42"), bargeInCuts)
        repeat(70) { idx ->
            fakeBinding.listener!!.onAudioDownlink(RustLiveVoiceAudioChunk(byteArrayOf(0x02, idx.toByte()), 16_000, "gen-43", 100L + idx))
        }
        // Remote-initiated close disposes Rust handle ONCE (P1 #4)
        fakeBinding.listener!!.onClose(RustLiveVoiceTransportClose(1000, "done", true, null))
        assertEquals("Remote onClose must dispose Rust binding immediately", 1, fakeBinding.closedCount)
        conn.close(1000, "client_cleanup")
        assertEquals("Subsequent client close must not double-dispose", 1, fakeBinding.closedCount)

        val remaining = conn.incomingFrames.toList()
        val audioAfterBargeIn = remaining.filterIsInstance<LiveVoiceWsFrame.BinaryAudio>()
        assertTrue("Stale pre-barge-in audio (0x01) must be dropped", audioAfterBargeIn.all { it.pcm16Bytes[0] == 0x02.toByte() })
        assertTrue("Post-barge-in audio (0x02) must emit cleanly", audioAfterBargeIn.isNotEmpty())
        assertEquals(1, remaining.filterIsInstance<LiveVoiceWsFrame.Closed>().size)

        // P1 #5: Cancellation during async open rethrows CancellationException and disposes binding!
        val cancelBinding = FakeLiveVoiceTransportBinding(autoOpen = false)
        val cancelTransport = RustPenVoiceWsTransport({ Any() }, "env-relay", { bootstrap }) { _, _, _ -> cancelBinding }
        val cancelJob = async { cancelTransport.connect("/ws/speech/live/v2/sess_r19d") }
        runCurrent()
        cancelJob.cancel(CancellationException("user cancelled"))
        val cancelErr = runCatching { cancelJob.await() }.exceptionOrNull()
        assertTrue("CancellationException must not be swallowed", cancelErr is CancellationException)
        assertEquals("Cancelled open must dispose binding", 1, cancelBinding.closedCount)

        // P2 #10 & P1 #3: Exhaustive RustLiveVoiceError mapping parity
        assertEquals(LiveV2ErrorCode.NOT_ALLOWED, mapRustLiveVoiceError(RustLiveVoiceError.AuthRejected("consumer_oauth_forbidden", "no")).code)
        assertEquals(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, mapRustLiveVoiceError(RustLiveVoiceError.InvalidInput("transport", "standalone")).code)
        assertEquals(LiveV2ErrorCode.INVALID_FRAME, mapRustLiveVoiceError(RustLiveVoiceError.InvalidInput("ws_path", "bad")).code)
        assertEquals(LiveV2ErrorCode.START_FAILED, mapRustLiveVoiceError(RustLiveVoiceError.InvalidTransition("idle", "open", "busy")).code)
        assertEquals(LiveV2ErrorCode.LIMIT, mapRustLiveVoiceError(RustLiveVoiceError.ProtocolError("frame_too_large", "big")).code)
        assertEquals(LiveV2ErrorCode.INVALID_FRAME, mapRustLiveVoiceError(RustLiveVoiceError.ProtocolError("invalid_frame", "bad")).code)
        assertEquals(LiveV2ErrorCode.DISCONNECTED, mapRustLiveVoiceError(RustLiveVoiceError.ProtocolError("open_failed", "io")).code)
    }

    @Test
    fun liveVoiceV2WireClient_passesRequiredRequestPayloadInLiveV2StartAndMapsAdapterErrors() = runTest {
        val recordedCommands = mutableListOf<JSONObject>()
        val delegate = RustWave2LiveVoiceAdapter.create()
        val recordingAdapter = object : RustWave2LiveVoiceAdapter by delegate {
            override fun buildVoiceHttpRequestJson(requestJson: String): FfiLiveVoiceEnvelope {
                val cmd = JSONObject(requestJson)
                recordedCommands += cmd
                if (cmd.optString("kind") == "live_v2_start" && !cmd.has("request")) {
                    throw RustLiveVoiceError.InvalidInput("request", "missing required request field")
                }
                return delegate.buildVoiceHttpRequestJson(requestJson)
            }
        }
        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse =
                    LiveVoiceHttpResponse(
                        200,
                        """{"sessionId":"sess_ok","epoch":"ep_1","scopeRevision":1,"acceptedFeatures":{"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]},"media":{"kind":"gemini_pcm","format":"pcm16","sampleRateHz":16000},"expiresAt":1900000000000}""".toByteArray(),
                    )
            },
            webSocket = object : LiveVoiceWebSocketTransport {
                override suspend fun connect(path: String) = error("unused")
            },
            voiceAdapter = recordingAdapter,
        )

        val started = wireClient.startSession(
            LiveV2StartRequest("thread:thr_1", LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000)),
        )
        assertTrue("startSession must include `request` in VoiceHttpCommand::LiveV2Start (P0 #1)", started.isSuccess)
        val startCmd = recordedCommands.single { it.optString("kind") == "live_v2_start" }
        assertEquals("thread:thr_1", startCmd.getJSONObject("request").getString("targetRef"))
    }

    // ---- 4. R-17B/T1 Terminal Binary PTY + R1 P2 #12 / #13 Fixes ----

    @Test
    fun liveThreadsTerminalsStore_negotiatesT1DecodesBinaryPtyAndFailsClosedOnBadInput() = runTest {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost(
            environmentId = "env-1", label = "Mac", nodeId = "node-1",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-1", relays = listOf("wss://relay.example.test"), direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val rt = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE, bridge = bridge,
            workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Connected("env-1", "Mac", "Pen Relay"), "Mac", "G", 0, emptyList(), emptyList(), emptyList(), emptyList(), emptyList())),
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(), hostLookup = { if (it == "env-1") host else null },
            allHostsProvider = { listOf(host) }, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 10_000L },
        )
        rt.activeEnvironmentId = "env-1"
        rt.attachedSockets["env-1"] = LiveGoatCoreClientRuntime.AttachedSocket("env-1", "sock-pty-1", 1L)

        val capOffers = mutableListOf<String>()
        val directInputs = mutableListOf<String>()
        var rejectSend = false
        var granted = false
        val fakePen = Any()
        val hooks = TerminalT1FfiHooks(
            offerCapabilities = { pen, sock, reqId, zstd, sb, t1 ->
                assertEquals(fakePen, pen); assertEquals("sock-pty-1", sock); assertTrue(zstd); assertFalse(sb); assertTrue(t1)
                capOffers += reqId; granted = true; true
            },
            isGranted = { pen, sock -> pen === fakePen && sock == "sock-pty-1" && granted },
            isBinaryFrame = { it.size >= 2 && it[0] == 'T'.code.toByte() && it[1] == '1'.code.toByte() },
            decodeBinaryFrame = { data ->
                RustTerminalBinaryOutputFrame("sub-1", "term-t1", 3L, 42L, false, false, data.copyOfRange(2, data.size))
            },
            decodeJsonFallback = { _ ->
                RustTerminalBinaryOutputFrame("sub-1", "term-t1", 3L, 55L, false, false, "fallback line\n".toByteArray())
            },
            encodeInputFrame = { tid, data, _, _, _ -> """{"type":"terminal_input","terminalId":"$tid","data":"$data"}""" },
            sendInput = { pen, sock, tid, data, _, _, _ ->
                if (rejectSend) false else if (pen === fakePen && sock == "sock-pty-1") { directInputs += "$tid:$data"; true } else false
            },
        )
        val store = LiveThreadsTerminalsStore(rt, t1Hooks = hooks, rawPenTransportProvider = { fakePen })

        // P2 #12: Dedup keys by attached.environmentId even if caller passes blank environmentId
        assertTrue(store.negotiateTerminalBinary(""))
        assertTrue(store.negotiateTerminalBinary("env-1"))
        assertEquals(1, capOffers.size)
        assertTrue(store.isTerminalBinaryGranted("env-1"))

        assertNull(store.handleInboundTerminalBinaryFrame("env-1", byteArrayOf(0x00, 0x01)))
        val decoded = store.handleInboundTerminalBinaryFrame("env-1", byteArrayOf('T'.code.toByte(), '1'.code.toByte()) + "hello from T1\n".toByteArray())
        assertEquals(42L, decoded!!.position)
        val session = rt.frames.terminalState.getSession("term-t1")!!
        assertEquals(3L, session.cursor.epoch)
        assertEquals(listOf("hello from T1"), session.outputLines.map { it.text })
        assertTrue(store.threadsTerminals.value.any { it.sessionId == "term-t1" })

        assertNotNull(store.handleInboundTerminalOutputJsonFallback("env-1", """{"type":"terminal_output"}"""))
        assertEquals(55L, rt.frames.terminalState.getSession("term-t1")!!.cursor.byteOffset)

        // P2 #13: Partial machine ref fails closed & Rust sendInput rejection does NOT bypass to raw JSON!
        assertFalse(store.sendTerminalInputT1("env-1", "term-t1", "ls\n", machineNodeId = "node-1", machineName = null))
        assertFalse(store.sendTerminalInputT1("env-1", "term-t1", "ls\n", machineNodeId = null, machineName = "Mac"))
        rejectSend = true
        assertFalse(store.sendTerminalInputT1("env-1", "term-t1", "ls\n"))
        assertTrue("Rejected Rust sendInput must not fall through to unvalidated raw text frame", bridge.sentRawTextFrames.isEmpty())
        rejectSend = false
        assertTrue(store.sendTerminalInputT1("env-1", "term-t1", "ls\n"))
        assertEquals(listOf("term-t1:ls\n"), directInputs)

        store.onEnvironmentDisconnected("env-1")
        assertTrue(store.negotiateTerminalBinary("env-1"))
        assertEquals(2, capOffers.size)
    }

    @Test
    fun hostSocketLifecycleOffersCombinedZ1AndT1AndRoutesInboundBinaryFramesToTerminalsStore() = runTest {
        val bridge = FakeNativeClientBridge()
        val host = PersistedPairedHost(
            environmentId = "env-z1t1", label = "Hub", nodeId = "node-z1t1",
            remoteNoisePubB64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            deviceId = "dev-z1t1", relays = listOf("wss://relay.pen.goat.si"), direct = emptyList(),
            routeKind = ConnectionRouteKind.PEN_RELAY,
        )
        val rt = LiveGoatCoreClientRuntime(
            penChannel = PenChannel.RELEASE, bridge = bridge,
            workspaceFlow = MutableStateFlow(WorkspaceSnapshot(CoreConnectionState.Connected("env-z1t1", "Hub", "Pen Relay"), "Hub", "G", 0, emptyList(), emptyList(), emptyList(), emptyList(), emptyList())),
            pairingFlow = MutableStateFlow(PairingState.Ready), threadFlows = ConcurrentHashMap(),
            streamingDeltaFlows = ConcurrentHashMap(), hostLookup = { if (it == "env-z1t1") host else null },
            allHostsProvider = { listOf(host) }, ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { 20_000L },
        )
        rt.activeEnvironmentId = "env-z1t1"
        val attached = LiveGoatCoreClientRuntime.AttachedSocket("env-z1t1", "sock-z1t1", 1L)
        rt.attachedSockets["env-z1t1"] = attached

        val hooks = TerminalT1FfiHooks(
            isBinaryFrame = { it.size >= 2 && it[0] == 'T'.code.toByte() && it[1] == '1'.code.toByte() },
            decodeBinaryFrame = { data ->
                RustTerminalBinaryOutputFrame("sub-bin", "term-bin-1", 4L, 99L, false, false, data.copyOfRange(2, data.size))
            },
        )
        val store = LiveThreadsTerminalsStore(rt, t1Hooks = hooks)
        rt.onInboundBinaryFrame = { envId, payload -> store.handleInboundTerminalBinaryFrame(envId, payload) != null }

        si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(rt, attached)
        val offer = bridge.offeredTransportCapabilities.single()
        assertEquals("sock-z1t1", offer.socketId)
        assertEquals("transport-sock-z1t1", offer.reqId)
        assertTrue("Host attach must offer Z1 zstd", offer.includeZstd)
        assertFalse("Host attach must keep schema binary disabled", offer.includeSchemaBinary)
        assertTrue("Host attach must offer T1 terminal binary", offer.includeTerminalBinary)

        val t1Bytes = byteArrayOf('T'.code.toByte(), '1'.code.toByte()) + "binary-pty-line\n".toByteArray()
        assertTrue(bridge.emitInboundBinaryFrame("env-z1t1", "sock-z1t1", t1Bytes))
        assertEquals(listOf("binary-pty-line"), rt.frames.terminalState.getSession("term-bin-1")!!.outputLines.map { it.text })
        assertFalse("Stale socket binary frame must be rejected", bridge.emitInboundBinaryFrame("env-z1t1", "sock-stale", t1Bytes))

        val decodedTextFrames = mutableListOf<String>()
        val dispatcher = si.goat.mobile.core.ffi.UniFFIPenSocketProxy.Dispatcher(
            environmentId = "env-z1t1",
            callbackExecutor = java.util.concurrent.Executor { it.run() },
            onAttach = { _, _ -> 1L },
            onIngest = { _, _, _, _ -> },
            onSendRaw = { _, _ -> },
            onClosed = { _, _, _, _, _, _ -> },
            onInboundFrame = { _, text -> decodedTextFrames += text },
            onInboundBinaryFrame = { _, bytes -> store.handleInboundTerminalBinaryFrame("env-z1t1", bytes) != null },
        )
        dispatcher.onBinaryFrame("sock-z1t1", t1Bytes)
        assertTrue("Consumed T1 binary frame must not decode as UTF-8 JSON", decodedTextFrames.isEmpty())
        dispatcher.onBinaryFrame("sock-z1t1", """{"type":"pong"}""".toByteArray())
        assertEquals(listOf("""{"type":"pong"}"""), decodedTextFrames)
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
