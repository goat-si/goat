package si.goat.mobile.features.voiceinput

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.detail.ThreadComposerBar
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioEngine
import si.goat.mobile.features.voice.live.HostLiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.HostVoiceWsTransport
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2Binding
import si.goat.mobile.features.voice.live.LiveV2Capabilities
import si.goat.mobile.features.voice.live.LiveV2ClientControl
import si.goat.mobile.features.voice.live.LiveV2ErrorCode
import si.goat.mobile.features.voice.live.LiveV2Features
import si.goat.mobile.features.voice.live.LiveV2Media
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveV2Provider
import si.goat.mobile.features.voice.live.LiveV2StartRequest
import si.goat.mobile.features.voice.live.LiveV2Transport
import si.goat.mobile.features.voice.live.LiveVoiceAudioFocusController
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceCallTarget
import si.goat.mobile.features.voice.live.LiveVoiceCaptureHardware
import si.goat.mobile.features.voice.live.LiveVoiceEchoCancelerHandle
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransportRegistry
import si.goat.mobile.features.voice.live.LiveVoicePermissionChecker
import si.goat.mobile.features.voice.live.LiveVoicePlaybackHardware
import si.goat.mobile.features.voice.live.LiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2Codec
import si.goat.mobile.features.voice.live.LiveVoiceV2Error
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2UiSnapshot
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.LiveVoiceWsTransportRegistry
import si.goat.mobile.features.voice.live.SocketVoiceWsTransport
import si.goat.mobile.features.voice.live.VoiceWsAuth
import si.goat.mobile.features.voice.live.VoiceWsEndpoint
import si.goat.mobile.features.voice.live.VoiceWsTransport
import si.goat.mobile.features.voice.live.buildVoiceWsUri
import si.goat.mobile.features.voice.live.computePcm16RmsLevel
import si.goat.mobile.features.voice.live.computeWebSocketAcceptKey
import si.goat.mobile.features.voice.live.isValidLiveVoiceV2WsPath
import si.goat.mobile.features.voice.live.negotiateLiveVoiceV2Offer
import si.goat.mobile.features.voice.live.normalizeEndpointBaseUrl
import si.goat.mobile.features.voice.live.resolveLiveVoiceV2Offer
import si.goat.mobile.features.voice.live.shouldShowThreadLiveVoiceTrigger

/**
 * Focused verification suite for Android Beta .18 P0-C9 (Real Live Voice V2 Audio Engine +
 * Binary/Text WS Transport) and P1-C10 (Thread Detail Live Voice Entry), including all
 * C-Gate R1 security, concurrency, lifecycle, and protocol regression tests.
 */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta18LiveVoiceV2Test {

    private class MemorySecretStore : SecureSecretStore {
        private val map = linkedMapOf<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private class FakeCaptureHardware(
        override val audioSessionId: Int = 77,
        private val chunks: List<ByteArray>,
    ) : LiveVoiceCaptureHardware {
        val started = AtomicBoolean(false)
        val stopped = AtomicBoolean(false)
        val released = AtomicBoolean(false)
        val releaseLatch = CountDownLatch(1)
        private val index = AtomicInteger(0)
        private val stopSignal = CountDownLatch(1)

        override fun startRecording() {
            started.set(true)
        }

        override fun readPcm16(buffer: ByteArray, offset: Int, length: Int): Int {
            val idx = index.getAndIncrement()
            if (idx < chunks.size) {
                val src = chunks[idx]
                val n = minOf(src.size, length)
                System.arraycopy(src, 0, buffer, offset, n)
                return n
            }
            stopSignal.await(2, TimeUnit.SECONDS)
            return -1
        }

        override fun stopRecording() {
            stopped.set(true)
            stopSignal.countDown()
        }

        override fun release() {
            released.set(true)
            stopSignal.countDown()
            releaseLatch.countDown()
        }
    }

    private class FakePlaybackHardware(
        override val sampleRateHz: Int,
        private val onWrite: ((ByteArray) -> Unit)? = null,
    ) : LiveVoicePlaybackHardware {
        val written = CopyOnWriteArrayList<ByteArray>()
        val playCount = AtomicInteger(0)
        val pauseAndFlushCount = AtomicInteger(0)
        val released = AtomicBoolean(false)
        val writeLatch = CountDownLatch(1)
        val flushLatch = CountDownLatch(1)
        val releaseLatch = CountDownLatch(1)

        override fun play() {
            playCount.incrementAndGet()
        }

        override fun writePcm16(pcm16Bytes: ByteArray): Int {
            written += pcm16Bytes.copyOf()
            onWrite?.invoke(pcm16Bytes)
            writeLatch.countDown()
            return pcm16Bytes.size
        }

        override fun pauseAndFlush() {
            pauseAndFlushCount.incrementAndGet()
            flushLatch.countDown()
        }

        override fun release() {
            released.set(true)
            releaseLatch.countDown()
        }
    }

    private class FakeAudioFocus : LiveVoiceAudioFocusController {
        val requestCount = AtomicInteger(0)
        val abandonCount = AtomicInteger(0)
        val abandonLatch = CountDownLatch(1)
        var onFocusLostCallback: ((Boolean) -> Unit)? = null
        var onFocusGainedCallback: (() -> Unit)? = null

        override fun requestFocus(
            onFocusLost: (permanent: Boolean) -> Unit,
            onFocusGained: () -> Unit,
        ): Boolean {
            requestCount.incrementAndGet()
            onFocusLostCallback = onFocusLost
            onFocusGainedCallback = onFocusGained
            return true
        }

        override fun abandonFocus() {
            abandonCount.incrementAndGet()
            abandonLatch.countDown()
        }
    }

    /** Minimal RFC 6455 loopback server matching Rust `speech/live/v2` binary/text framing. */
    private class LoopbackWsServer(
        private val badAcceptKey: Boolean = false,
        private val rejectStatusLine: String? = null,
        private val onSession: (ServerPeer) -> Unit,
    ) : AutoCloseable {
        val server = ServerSocket(0, 8, InetAddress.getByName("127.0.0.1"))
        val port: Int get() = server.localPort
        val capturedRequestLine = AtomicReference<String?>()
        val capturedHeaders = CopyOnWriteArrayList<String>()
        private val closed = AtomicBoolean(false)
        private val worker = Thread({
            while (!closed.get()) {
                val sock = try {
                    server.accept()
                } catch (_: Throwable) {
                    break
                }
                Thread({ handle(sock) }, "ws-test-peer").start()
            }
        }, "ws-test-accept").apply { start() }

        class ServerPeer(
            private val socket: Socket,
            private val input: DataInputStream,
            private val output: BufferedOutputStream,
        ) {
            fun sendUnmaskedFrame(opcode: Int, payload: ByteArray, fin: Boolean = true) {
                val first = ((if (fin) 0x80 else 0x00) or (opcode and 0x0F)).toByte()
                output.write(first.toInt())
                when {
                    payload.size <= 125 -> output.write(payload.size)
                    payload.size <= 0xFFFF -> {
                        output.write(126)
                        output.write((payload.size ushr 8) and 0xFF)
                        output.write(payload.size and 0xFF)
                    }
                    else -> error("test payload too large")
                }
                output.write(payload)
                output.flush()
            }

            fun sendMaskedServerFrame(opcode: Int, payload: ByteArray) {
                output.write(0x80 or (opcode and 0x0F))
                output.write(0x80 or payload.size)
                output.write(byteArrayOf(1, 2, 3, 4))
                output.write(payload)
                output.flush()
            }

            fun readMaskedClientFrame(): Pair<Int, ByteArray> {
                val b0 = input.readUnsignedByte()
                val b1 = input.readUnsignedByte()
                val opcode = b0 and 0x0F
                assertTrue("Client frames must be masked per RFC 6455", (b1 and 0x80) != 0)
                val rawLen = b1 and 0x7F
                val len = when (rawLen) {
                    126 -> input.readUnsignedShort()
                    127 -> input.readLong().toInt()
                    else -> rawLen
                }
                val mask = ByteArray(4).also(input::readFully)
                val data = ByteArray(len).also(input::readFully)
                for (i in data.indices) {
                    data[i] = (data[i].toInt() xor mask[i and 3].toInt()).toByte()
                }
                return opcode to data
            }

            fun closeRaw() = runCatching { socket.close() }
        }

        private fun handle(socket: Socket) {
            try {
                val rawIn = BufferedInputStream(socket.getInputStream())
                val rawOut = BufferedOutputStream(socket.getOutputStream())
                val reqLine = readLine(rawIn) ?: return
                capturedRequestLine.set(reqLine)
                var secKey = ""
                while (true) {
                    val line = readLine(rawIn) ?: break
                    if (line.isEmpty()) break
                    capturedHeaders += line
                    if (line.startsWith("Sec-WebSocket-Key:", ignoreCase = true)) {
                        secKey = line.substringAfter(':').trim()
                    }
                }
                if (rejectStatusLine != null) {
                    val resp = "$rejectStatusLine\r\nContent-Length: 0\r\n\r\n"
                    rawOut.write(resp.toByteArray(Charsets.US_ASCII))
                    rawOut.flush()
                    socket.close()
                    return
                }
                val accept = if (badAcceptKey) "INVALID_ACCEPT==" else computeWebSocketAcceptKey(secKey)
                val upgrade = "HTTP/1.1 101 Switching Protocols\r\n" +
                    "Upgrade: websocket\r\n" +
                    "Connection: keep-alive, Upgrade\r\n" +
                    "Sec-WebSocket-Accept: $accept\r\n\r\n"
                rawOut.write(upgrade.toByteArray(Charsets.US_ASCII))
                rawOut.flush()
                onSession(ServerPeer(socket, DataInputStream(rawIn), rawOut))
            } catch (_: Throwable) {
                runCatching { socket.close() }
            }
        }

        private fun readLine(input: BufferedInputStream): String? {
            val out = ByteArrayOutputStream()
            while (true) {
                val b = input.read()
                if (b == -1) return if (out.size() == 0) null else out.toString(Charsets.US_ASCII.name()).trimEnd('\r')
                if (b == '\n'.code) return out.toString(Charsets.US_ASCII.name()).trimEnd('\r')
                out.write(b)
            }
        }

        override fun close() {
            closed.set(true)
            runCatching { server.close() }
            worker.join(1_000)
        }
    }

    private fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(250))

    private fun collectNodes(root: RootForTest): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return walk(root.semanticsOwner.rootSemanticsNode)
    }

    private fun nodeLabels(root: RootForTest): List<String> = collectNodes(root).flatMap { node ->
        buildList {
            node.config.getOrNull(SemanticsProperties.Text)?.forEach { add(it.text) }
            node.config.getOrNull(SemanticsProperties.ContentDescription)?.forEach { add(it) }
        }
    }

    private fun clickNode(root: RootForTest, label: String) {
        val target = collectNodes(root).first { node ->
            val texts = node.config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty()
            val descs = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            (label in texts || label in descs) && node.config.getOrNull(SemanticsActions.OnClick) != null
        }
        target.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    private fun locateMainJavaRoot(): File {
        val candidates = listOf(
            File("src/main/java"),
            File("app/src/main/java"),
            File("apps/mobile-android/app/src/main/java"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate Android main/java source root from ${File("").absolutePath}")
    }

    private fun pcmToneBytes(amplitude: Short, sampleCount: Int): ByteArray {
        val bytes = ByteArray(sampleCount * 2)
        for (i in 0 until sampleCount) {
            val v = if (i % 2 == 0) amplitude.toInt() else -amplitude.toInt()
            bytes[i * 2] = (v and 0xFF).toByte()
            bytes[i * 2 + 1] = ((v ushr 8) and 0xFF).toByte()
        }
        return bytes
    }

    private fun hostClientWith(host: HostConnectionSummary): GoatCoreClient {
        val baseClient = UnboundGoatCoreClient()
        return object : GoatCoreClient by baseClient {
            override val workspace: StateFlow<WorkspaceSnapshot> = MutableStateFlow(
                baseClient.workspace.value.copy(hosts = listOf(host)),
            )
        }
    }

    @Test
    fun p0c9_botVoiceControlsDoesNotHardcodeUnavailableWsOrNoOpAudioBridge() {
        val source = locateMainJavaRoot()
            .resolve("si/goat/mobile/features/voice/live/LiveVoiceCallEntry.kt")
            .readText()
        assertTrue(source.contains("hostLiveVoiceWireClient(coreClient, environmentId)"))
        assertTrue(source.contains("AndroidLiveVoiceAudioEngine"))
    }

    @Test
    fun p0c9_capabilitiesCodecAndOfferNegotiationSupportRustContractXaiAndElevenLabs() {
        val caps = LiveVoiceV2Codec.decodeCapabilities(
            """
            {
              "canType": true,
              "canSaveSummary": false,
              "workScopes": ["thread", "bot"],
              "playbackFeedback": true,
              "observations": ["thread"],
              "transports": ["codex_webrtc", "gemini_pcm", "xai_pcm", "local_stt"],
              "providers": ["codex", "openai", "gemini", "xai", "elevenlabs", "local"]
            }
            """.trimIndent(),
        )
        assertNotNull(caps)
        assertTrue(LiveV2Transport.XAI_PCM in caps!!.transports)
        assertTrue(LiveV2Provider.XAI in caps.providers)
        assertTrue(LiveV2Provider.ELEVENLABS in caps.providers)

        val xaiOffer = resolveLiveVoiceV2Offer(LiveVoiceByokProvider.GROK)
        assertEquals(LiveV2Offer.XaiPcm(LiveV2AudioFormat.PCM16, 16_000), xaiOffer)
        val encoded = LiveVoiceV2Codec.encodeStartRequest(
            LiveV2StartRequest(targetRef = "thread:thr_1", media = xaiOffer),
        )
        assertTrue(encoded!!.contains("\"kind\":\"xai_pcm\""))

        // Offer negotiation adapts default LocalStt to gemini_pcm when host only offers gemini_pcm
        val geminiOnlyCaps = LiveV2Capabilities(
            features = LiveV2Features(),
            transports = listOf(LiveV2Transport.GEMINI_PCM),
            providers = listOf(LiveV2Provider.GEMINI),
        )
        assertEquals(
            LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000),
            negotiateLiveVoiceV2Offer(LiveV2Offer.LocalStt(LiveV2AudioFormat.PCM16, 16_000), geminiOnlyCaps),
        )
        val webrtcOnlyCaps = LiveV2Capabilities(
            features = LiveV2Features(),
            transports = listOf(LiveV2Transport.CODEX_WEBRTC),
            providers = listOf(LiveV2Provider.CODEX),
        )
        assertNull(negotiateLiveVoiceV2Offer(LiveV2Offer.LocalStt(LiveV2AudioFormat.PCM16, 16_000), webrtcOnlyCaps))

        val started = LiveVoiceV2Codec.decodeStartedSession(
            """
            {
              "sessionId": "sess_xai_1",
              "epoch": "ep_1",
              "scopeRevision": 1,
              "acceptedFeatures": {
                "canType": true,
                "canSaveSummary": false,
                "workScopes": ["thread"],
                "playbackFeedback": true,
                "observations": []
              },
              "media": { "kind": "xai_pcm", "format": "pcm16", "sampleRateHz": 24000 },
              "expiresAt": 1900000000000
            }
            """.trimIndent(),
        )
        assertEquals(LiveV2Media.XaiPcm(LiveV2AudioFormat.PCM16, 24_000), started?.media)
    }

    @Test
    fun p0c9_socketWsTransportHandlesSingleEncodedAuthFramingBinaryPcmPingFragmentationAndClose() = runBlocking {
        val receivedPcm = AtomicReference<ByteArray?>()
        val receivedControl = AtomicReference<String?>()
        val receivedPong = AtomicReference<ByteArray?>()
        val receivedClose = CountDownLatch(1)
        val downlinkPcm = byteArrayOf(0x11, 0x22, 0x33, 0x44, 0x55, 0x66)
        val fragmentedJson = """{"v":2,"sessionId":"live-abc123","epoch":"ep1","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t1","input":"listening","output":"playing","outputGeneration":"gen-1"}}"""

        LoopbackWsServer(onSession = { peer ->
            peer.sendUnmaskedFrame(0x9, byteArrayOf(1, 2, 3, 4))

            val jsonBytes = fragmentedJson.toByteArray(Charsets.UTF_8)
            val split = jsonBytes.size / 2
            peer.sendUnmaskedFrame(0x1, jsonBytes.copyOfRange(0, split), fin = false)
            peer.sendUnmaskedFrame(0x0, jsonBytes.copyOfRange(split, jsonBytes.size), fin = true)
            peer.sendUnmaskedFrame(0x2, downlinkPcm, fin = true)

            // The pong comes from the reader thread, so it may arrive before or after the audio and the control.
            repeat(4) {
                val (op, data) = peer.readMaskedClientFrame()
                when (op) {
                    0xA -> receivedPong.set(data)
                    0x2 -> receivedPcm.set(data)
                    0x1 -> receivedControl.set(data.toString(Charsets.UTF_8))
                    0x8 -> receivedClose.countDown()
                }
            }
            peer.closeRaw()
        }).use { server ->
            val transport = SocketVoiceWsTransport(
                endpoint = VoiceWsEndpoint(
                    baseUrl = "http://127.0.0.1:${server.port}",
                    auth = VoiceWsAuth(bearerToken = "secret-token-123", wsTicket = "a+b/c="),
                ),
            )

            assertFalse(isValidLiveVoiceV2WsPath("/ws/speech/live/v2/../escape"))
            assertTrue(isValidLiveVoiceV2WsPath("/ws/speech/live/v2/live-abc123"))

            val conn = transport.connect("/ws/speech/live/v2/live-abc123")
            val reqLine = server.capturedRequestLine.get().orEmpty()
            // Verify single percent-encoding (no %252B double-encoding!)
            assertTrue(
                "Expected single-encoded ticket=a%2Bb%2Fc%3D, got $reqLine",
                reqLine.contains("GET /ws/speech/live/v2/live-abc123?ticket=a%2Bb%2Fc%3D HTTP/1.1"),
            )
            assertTrue(
                server.capturedHeaders.any { it.equals("Authorization: Bearer secret-token-123", ignoreCase = true) },
            )

            val uplinkPcm = pcmToneBytes(amplitude = 4000, sampleCount = 160)
            assertTrue(conn.sendAudio(uplinkPcm))
            val interruptJson = LiveVoiceV2Codec.encodeClientControl(
                LiveV2Binding("live-abc123", "ep1", 1),
                LiveV2ClientControl.Interrupt("gen-1"),
                "evt-barge-1",
            )!!
            assertTrue(conn.sendText(interruptJson))

            val incoming = mutableListOf<LiveVoiceWsFrame>()
            withTimeout(5_000L) {
                conn.incomingFrames.collect { frame ->
                    incoming += frame
                    if (incoming.size == 2) {
                        conn.close(1000, "client_stop")
                    }
                }
            }

            assertTrue("Expected client CLOSE frame", receivedClose.await(3, TimeUnit.SECONDS))
            assertArrayEquals(byteArrayOf(1, 2, 3, 4), receivedPong.get())
            assertArrayEquals(uplinkPcm, receivedPcm.get())
            assertEquals(interruptJson, receivedControl.get())
            assertEquals(fragmentedJson, incoming.filterIsInstance<LiveVoiceWsFrame.Text>().single().payload)
            assertArrayEquals(downlinkPcm, incoming.filterIsInstance<LiveVoiceWsFrame.BinaryAudio>().single().pcm16Bytes)
        }
    }

    @Test
    fun p0c9_socketWsTransportRejectsBadAcceptMaskedServerFrames1ByteCloseAndClassifies401And404And409() = runBlocking {
        LoopbackWsServer(badAcceptKey = true, onSession = {}).use { badServer ->
            val err = runCatching {
                SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${badServer.port}"))
                    .connect("/ws/speech/live/v2/sess_1")
            }.exceptionOrNull() as? LiveVoiceV2Error
            assertEquals(LiveV2ErrorCode.INVALID_FRAME, err?.code)
        }

        LoopbackWsServer(rejectStatusLine = "HTTP/1.1 401 Unauthorized", onSession = {}).use { s ->
            val err = runCatching {
                SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${s.port}")).connect("/ws/speech/live/v2/sess_1")
            }.exceptionOrNull() as? LiveVoiceV2Error
            assertEquals(LiveV2ErrorCode.NOT_ALLOWED, err?.code)
            assertFalse(err!!.recoverable)
        }

        LoopbackWsServer(rejectStatusLine = "HTTP/1.1 404 Not Found", onSession = {}).use { s ->
            val err = runCatching {
                SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${s.port}")).connect("/ws/speech/live/v2/sess_1")
            }.exceptionOrNull() as? LiveVoiceV2Error
            assertEquals(LiveV2ErrorCode.DISCONNECTED, err?.code)
            assertTrue(err!!.recoverable)
        }

        LoopbackWsServer(rejectStatusLine = "HTTP/1.1 409 Conflict", onSession = {}).use { s ->
            val err = runCatching {
                SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${s.port}")).connect("/ws/speech/live/v2/sess_1")
            }.exceptionOrNull() as? LiveVoiceV2Error
            assertEquals(LiveV2ErrorCode.START_FAILED, err?.code)
            assertFalse(err!!.recoverable)
        }

        // RFC 6455 §5.1: server-masked frame MUST close with 1002
        LoopbackWsServer(onSession = { peer ->
            peer.sendMaskedServerFrame(0x1, "bad".toByteArray())
        }).use { s ->
            val conn = SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${s.port}")).connect("/ws/speech/live/v2/sess_m")
            val closed = withTimeout(3_000L) { conn.incomingFrames.first() } as LiveVoiceWsFrame.Closed
            assertEquals(1002, closed.code)
        }

        // RFC 6455 §5.5.1: 1-byte CLOSE payload MUST close with 1002
        LoopbackWsServer(onSession = { peer ->
            peer.sendUnmaskedFrame(0x8, byteArrayOf(0x03))
        }).use { s ->
            val conn = SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${s.port}")).connect("/ws/speech/live/v2/sess_c")
            val closed = withTimeout(3_000L) { conn.incomingFrames.first() } as LiveVoiceWsFrame.Closed
            assertEquals(1002, closed.code)
        }
    }

    @Test
    fun p0c9_hostWsTransportNeverDialsRelayUrlsEnforcesTlsOnLanAndSupportsR19dDropIn() = runBlocking {
        // Non-loopback bare host:port MUST use wss://; only loopback defaults to ws://
        assertEquals("wss://192.168.1.42:8443", normalizeEndpointBaseUrl("192.168.1.42:8443 · LAN direct"))
        assertEquals("ws://127.0.0.1:4123", normalizeEndpointBaseUrl("127.0.0.1:4123"))
        assertEquals("wss://host.example.com:8443", normalizeEndpointBaseUrl("https://host.example.com:8443"))
        assertNull(normalizeEndpointBaseUrl("Pen Relay"))
        assertNull(normalizeEndpointBaseUrl("Offline"))

        // Cleartext ws:// to non-loopback LAN IP is refused fail-closed
        val lanCleartextErr = runCatching {
            buildVoiceWsUri(VoiceWsEndpoint("ws://192.168.1.42:8443"), "/ws/speech/live/v2/sess_1")
        }.exceptionOrNull()
        assertTrue(lanCleartextErr is IllegalArgumentException)

        // PEN_RELAY host with HTTPS relay URL in endpointSummary MUST fail closed (never dial relay)
        val relayClient = hostClientWith(
            HostConnectionSummary(
                id = "env-relay",
                name = "Relay Mac",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "https://relay.pen.goat.si",
                isActive = true,
                isOnline = true,
            ),
        )
        val relayErr = runCatching {
            HostVoiceWsTransport(relayClient, "env-relay").connect("/ws/speech/live/v2/sess_r19d")
        }.exceptionOrNull() as? LiveVoiceV2Error
        assertEquals(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, relayErr?.code)

        // Direct LAN host without auth credentials fails closed rather than sending unauthenticated WS
        val directNoAuthClient = hostClientWith(
            HostConnectionSummary(
                id = "env-lan",
                name = "LAN Mac",
                routeKind = ConnectionRouteKind.DIRECT_LAN,
                endpointSummary = "192.168.1.42:8443 · LAN direct",
                isActive = true,
                isOnline = true,
            ),
        )
        val noAuthErr = runCatching {
            HostVoiceWsTransport(directNoAuthClient, "env-lan").connect("/ws/speech/live/v2/sess_lan")
        }.exceptionOrNull() as? LiveVoiceV2Error
        assertEquals(LiveV2ErrorCode.TRANSPORT_UNAVAILABLE, noAuthErr?.code)

        // With R-19D provider registered, HostVoiceWsTransport seamlessly delegates!
        val openedPaths = mutableListOf<String>()
        val reg = LiveVoiceWsTransportRegistry.registerProvider { _, envId ->
            if (envId == "env-relay") {
                object : VoiceWsTransport {
                    override suspend fun connect(path: String, authOverride: VoiceWsAuth?): LiveVoiceWebSocketConnection {
                        openedPaths += path
                        return object : LiveVoiceWebSocketConnection {
                            override val incomingFrames: Flow<LiveVoiceWsFrame> = emptyFlow()
                            override suspend fun sendText(payload: String): Boolean = true
                            override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = true
                            override suspend fun close(code: Int, reason: String) = Unit
                        }
                    }
                }
            } else null
        }
        try {
            HostVoiceWsTransport(relayClient, "env-relay").connect("/ws/speech/live/v2/sess_r19d")
            assertEquals(listOf("/ws/speech/live/v2/sess_r19d"), openedPaths)
        } finally {
            reg.close()
        }
    }

    @Test
    fun p0c9_httpTransportNeverRewritesPutOrDeleteToPostAndSupportsMethodRegistry() = runBlocking {
        val postCalls = mutableListOf<String>()
        val fakeRpc = object : LiveViewHostRpc {
            override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: org.json.JSONObject, clientRequestId: String?) =
                CoreValueResult.Failure("unused")
            override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
            override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> {
                postCalls += path
                return CoreValueResult.Success("{}")
            }
        }
        val http = HostLiveVoiceHttpTransport(fakeRpc, "env-1")
        val putResp = http.request("PUT", "/api/speech/live/settings", "application/json", "{}".toByteArray())
        val delResp = http.request("DELETE", "/api/speech/live/providers/openai/key", null, null)
        assertEquals(501, putResp.status)
        assertEquals(501, delResp.status)
        assertTrue("PUT/DELETE must never be rewritten to POST", postCalls.isEmpty())

        // With method-preserving Pen HTTP registered, PUT/DELETE pass through verbatim
        val recordedMethods = mutableListOf<String>()
        val client = UnboundGoatCoreClient()
        val reg = LiveVoiceHttpTransportRegistry.registerProvider { _, _ ->
            object : LiveVoiceHttpTransport {
                override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                    recordedMethods += "$method $path"
                    return LiveVoiceHttpResponse(200, "{}".toByteArray())
                }
            }
        }
        try {
            val regHttp = HostLiveVoiceHttpTransport(fakeRpc, "env-1", client)
            assertEquals(200, regHttp.request("PUT", "/api/speech/live/settings", "application/json", "{}".toByteArray()).status)
            assertEquals(200, regHttp.request("DELETE", "/api/speech/live/providers/openai/key").status)
            assertEquals(
                listOf("PUT /api/speech/live/settings", "DELETE /api/speech/live/providers/openai/key"),
                recordedMethods,
            )
        } finally {
            reg.close()
        }
    }

    @Test
    fun p0c9_audioEngineCaptures16kPcmWithAecSuppressesOnFocusLossFlushesBargeInAndReleasesSafely() = runBlocking {
        val tone = pcmToneBytes(amplitude = 8_000, sampleCount = 320)
        assertTrue(computePcm16RmsLevel(tone) > 0.2f)
        assertEquals(0f, computePcm16RmsLevel(ByteArray(640)), 0.0001f)

        val captureHw = FakeCaptureHardware(audioSessionId = 99, chunks = listOf(tone, tone))
        val aecReleased = AtomicBoolean(false)
        val aecReleaseLatch = CountDownLatch(1)
        val aecSessionId = AtomicInteger(-1)
        val playbackHw = FakePlaybackHardware(sampleRateHz = 24_000)
        val focus = FakeAudioFocus()
        val capturedChunks = CopyOnWriteArrayList<Pair<ByteArray, Float>>()
        val capturedLatch = CountDownLatch(1)

        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission(): Boolean = true
            },
            captureFactory = { rate ->
                assertEquals(16_000, rate)
                captureHw
            },
            echoCancelerFactory = { sessionId ->
                aecSessionId.set(sessionId)
                object : LiveVoiceEchoCancelerHandle {
                    override fun release() {
                        aecReleased.set(true)
                        aecReleaseLatch.countDown()
                    }
                }
            },
            playbackFactory = { rate ->
                assertEquals(24_000, rate)
                playbackHw
            },
            audioFocus = focus,
            ioDispatcher = Dispatchers.IO,
        )

        assertTrue(engine.requestCapturePermission())
        engine.configurePlaybackSuspended(24_000)
        assertTrue(
            engine.startCaptureSuspended(16_000) { bytes, level ->
                capturedChunks += bytes to level
                capturedLatch.countDown()
            },
        )
        assertTrue("Expected PCM16 uplink chunk", capturedLatch.await(3, TimeUnit.SECONDS))
        assertEquals(99, aecSessionId.get())
        assertTrue(focus.requestCount.get() >= 1)

        // Downlink PCM playback
        val downlink = pcmToneBytes(amplitude = 3_000, sampleCount = 240)
        engine.playAudioChunk(downlink)
        assertTrue("Expected AudioTrack write", playbackHw.writeLatch.await(3, TimeUnit.SECONDS))
        assertArrayEquals(downlink, playbackHw.written.first())

        // Barge-in immediately pauses & flushes AudioTrack
        engine.cutPlayback()
        assertTrue("Expected pauseAndFlush on barge-in", playbackHw.flushLatch.await(3, TimeUnit.SECONDS))

        // Focus loss suppresses subsequent playback until AUDIOFOCUS_GAIN
        focus.onFocusLostCallback?.invoke(false)
        val countBeforeSuppressed = playbackHw.written.size
        engine.playAudioChunk(downlink)
        assertEquals("Suppressed chunk must not be written while focus lost", countBeforeSuppressed, playbackHw.written.size)
        focus.onFocusGainedCallback?.invoke()

        // Full release cleans up AudioRecord, AEC, AudioTrack, and abandons AudioFocus off-main
        engine.releaseAll()
        assertTrue(captureHw.releaseLatch.await(3, TimeUnit.SECONDS))
        assertTrue(aecReleaseLatch.await(3, TimeUnit.SECONDS))
        assertTrue(playbackHw.releaseLatch.await(3, TimeUnit.SECONDS))
        assertTrue(focus.abandonLatch.await(3, TimeUnit.SECONDS))
        assertTrue(captureHw.released.get())
        assertTrue(aecReleased.get())
        assertTrue(playbackHw.released.get())
    }

    @Test
    fun p0c9_concurrentCutPlaybackConfigureAndReleaseNeverDeadlock() = runBlocking {
        val focus = FakeAudioFocus()
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission(): Boolean = true
            },
            captureFactory = { FakeCaptureHardware(chunks = emptyList()) },
            echoCancelerFactory = { null },
            playbackFactory = { rate -> FakePlaybackHardware(sampleRateHz = rate) },
            audioFocus = focus,
            ioDispatcher = Dispatchers.IO,
        )
        val chunk = pcmToneBytes(amplitude = 1_500, sampleCount = 160)
        val done = CountDownLatch(2)
        val t1 = Thread {
            repeat(50) {
                engine.playAudioChunk(chunk)
                engine.cutPlayback()
            }
            done.countDown()
        }
        val t2 = Thread {
            repeat(50) { i ->
                engine.configurePlayback(if (i % 2 == 0) 16_000 else 24_000)
                engine.releaseAll()
            }
            done.countDown()
        }
        t1.start()
        t2.start()
        assertTrue("Concurrent cutPlayback/configurePlayback/releaseAll must never deadlock", done.await(5, TimeUnit.SECONDS))
        engine.releaseAll()
    }

    @Test
    fun p0c9_permissionDenialFailsWithMicDeniedWithoutOpeningHardwareOrSession() = runTest {
        val captureOpened = AtomicBoolean(false)
        val httpCalled = AtomicBoolean(false)
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission(): Boolean = false
            },
            captureFactory = {
                captureOpened.set(true)
                null
            },
            echoCancelerFactory = { null },
            playbackFactory = { null },
            audioFocus = FakeAudioFocus(),
            ioDispatcher = StandardTestDispatcher(testScheduler),
        )
        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                    httpCalled.set(true)
                    return LiveVoiceHttpResponse(200, "{}".toByteArray())
                }
            },
            webSocket = SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:1")),
        )
        val holder = LiveVoiceV2StateHolder(
            wireClient = wireClient,
            byokStore = LiveVoiceV2ByokStore(MemorySecretStore()),
            audioBridge = engine,
            scope = this,
        )
        try {
            holder.start("thread:thr_1", LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000))
            advanceUntilIdle()
            assertEquals(LiveVoiceV2SessionState.ERROR, holder.state.value.sessionState)
            assertEquals(LiveV2ErrorCode.MIC_DENIED, holder.state.value.error?.code)
            assertFalse(captureOpened.get())
            assertFalse(httpCalled.get())
        } finally {
            holder.dispose()
        }
    }

    @Test
    fun p0c9_disposeWithCancelledHostScopeStillClosesSocketAndReleasesHardware() = runBlocking {
        val captureHw = FakeCaptureHardware(chunks = listOf(pcmToneBytes(4_000, 320)))
        val aecReleaseLatch = CountDownLatch(1)
        val playbackHw = FakePlaybackHardware(sampleRateHz = 24_000)
        val focus = FakeAudioFocus()
        val serverGotStop = CountDownLatch(1)
        val serverGotClose = CountDownLatch(1)

        LoopbackWsServer(onSession = { peer ->
            peer.sendUnmaskedFrame(
                0x1,
                """{"v":2,"sessionId":"live-e2e-1","epoch":"ep_e2e","seq":1,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t1","input":"listening","output":"playing","outputGeneration":"gen-e2e"}}"""
                    .toByteArray(Charsets.UTF_8),
            )
            peer.sendUnmaskedFrame(0x2, pcmToneBytes(2_500, 240))
            while (true) {
                val (op, data) = runCatching { peer.readMaskedClientFrame() }.getOrNull() ?: break
                if (op == 0x1 && data.toString(Charsets.UTF_8).contains("\"kind\":\"stop\"")) {
                    serverGotStop.countDown()
                }
                if (op == 0x8) {
                    serverGotClose.countDown()
                    break
                }
            }
            peer.closeRaw()
        }).use { server ->
            val engine = AndroidLiveVoiceAudioEngine(
                permissionChecker = object : LiveVoicePermissionChecker {
                    override suspend fun requestRecordAudioPermission(): Boolean = true
                },
                captureFactory = { captureHw },
                echoCancelerFactory = {
                    object : LiveVoiceEchoCancelerHandle {
                        override fun release() {
                            aecReleaseLatch.countDown()
                        }
                    }
                },
                playbackFactory = { playbackHw },
                audioFocus = focus,
                ioDispatcher = Dispatchers.IO,
            )
            val wireClient = LiveVoiceV2WireClient(
                http = object : LiveVoiceHttpTransport {
                    override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse =
                        if (path.endsWith("/capabilities")) {
                            LiveVoiceHttpResponse(
                                200,
                                """{"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[],"transports":["gemini_pcm"],"providers":["gemini"]}""".toByteArray(),
                            )
                        } else {
                            LiveVoiceHttpResponse(
                                200,
                                """{"sessionId":"live-e2e-1","epoch":"ep_e2e","scopeRevision":1,"acceptedFeatures":{"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]},"media":{"kind":"gemini_pcm","format":"pcm16","sampleRateHz":24000},"expiresAt":1900000000000}""".toByteArray(),
                            )
                        }
                },
                webSocket = SocketVoiceWsTransport(VoiceWsEndpoint("ws://127.0.0.1:${server.port}")),
            )
            val composeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
            val holder = LiveVoiceV2StateHolder(wireClient, LiveVoiceV2ByokStore(MemorySecretStore()), engine, composeScope)
            val owner = object : LifecycleOwner {
                val registry = LifecycleRegistry(this)
                override val lifecycle: Lifecycle = registry
            }
            owner.registry.addObserver(holder)
            owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_START)
            try {
                holder.start("thread:thr_e2e", LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000))
                withTimeout(5_000L) {
                    holder.state.first { it.sessionState == LiveVoiceV2SessionState.SPEAKING }
                }
                assertTrue("Downlink PCM must reach AudioTrack", playbackHw.writeLatch.await(3, TimeUnit.SECONDS))

                // Simulate Compose DisposableEffect.onDispose cancelling rememberCoroutineScope immediately
                composeScope.cancel()
                holder.dispose()

                assertTrue("Host must still receive stop control even when Compose scope cancelled", serverGotStop.await(3, TimeUnit.SECONDS))
                assertTrue("Host must still receive RFC 6455 CLOSE frame on dispose()", serverGotClose.await(3, TimeUnit.SECONDS))
                assertTrue(captureHw.releaseLatch.await(3, TimeUnit.SECONDS))
                assertTrue(aecReleaseLatch.await(3, TimeUnit.SECONDS))
                assertTrue(playbackHw.releaseLatch.await(3, TimeUnit.SECONDS))
                assertTrue(focus.abandonLatch.await(3, TimeUnit.SECONDS))
            } finally {
                owner.registry.removeObserver(holder)
                composeScope.cancel()
            }
        }
    }

    @Test
    fun p1c10_threadDetailLiveVoiceTriggerVisibilityCanOperateGatingAndOverlayDismissOnError() {
        assertTrue(shouldShowThreadLiveVoiceTrigger("", false, false, false, true))
        assertTrue(shouldShowThreadLiveVoiceTrigger("   ", false, false, false, true))
        assertFalse(shouldShowThreadLiveVoiceTrigger("hello", false, false, false, true))
        assertFalse(shouldShowThreadLiveVoiceTrigger("", true, false, false, true))
        assertFalse(shouldShowThreadLiveVoiceTrigger("", false, true, false, true))
        assertFalse(shouldShowThreadLiveVoiceTrigger("", false, false, true, true))
        assertFalse(shouldShowThreadLiveVoiceTrigger("", false, false, false, false))

        val threadDetail = locateMainJavaRoot()
            .resolve("si/goat/mobile/features/threads/detail/ThreadComposerSection.kt")
            .readText()
        assertTrue(threadDetail.contains("rememberThreadLiveVoiceEntry"))
        assertTrue(threadDetail.contains("rememberLiveVoiceCallRunning"))
        assertTrue(threadDetail.contains("sendAllowed = feedSlice.canOperateThread"))

        var started = 0
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        lateinit var root: RootForTest
        try {
            // Disabled when sendAllowed = false (canOperateThread == false)
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false) {
                    ThreadComposerBar(
                        state = ThreadUiState(threadId = "thr_1", hasSnapshot = true, draftText = ""),
                        onDraftChange = {},
                        onSend = {},
                        onStop = {},
                        onOpenModelPicker = {},
                        onRemoveAttachment = {},
                        sendAllowed = false,
                        onStartLiveVoice = { started++ },
                    )
                }
            }
            idle()
            val disabledBtn = collectNodes(root).first {
                "Start live voice" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            }
            assertTrue(
                "Trigger must be disabled when canOperateThread/sendAllowed is false",
                disabledBtn.config.getOrNull(SemanticsProperties.Disabled) != null,
            )

            // Enabled when sendAllowed = true and empty draft
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false) {
                    ThreadComposerBar(
                        state = ThreadUiState(threadId = "thr_1", hasSnapshot = true, draftText = ""),
                        onDraftChange = {},
                        onSend = {},
                        onStop = {},
                        onOpenModelPicker = {},
                        onRemoveAttachment = {},
                        sendAllowed = true,
                        onStartLiveVoice = { started++ },
                    )
                }
            }
            idle()
            clickNode(root, "Start live voice")
            assertEquals(1, started)

            // Non-empty draft swaps back to Send message
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false) {
                    ThreadComposerBar(
                        state = ThreadUiState(threadId = "thr_1", hasSnapshot = true, draftText = "Run checks"),
                        onDraftChange = {},
                        onSend = {},
                        onStop = {},
                        onOpenModelPicker = {},
                        onRemoveAttachment = {},
                        onStartLiveVoice = { started++ },
                    )
                }
            }
            idle()
            val typedLabels = nodeLabels(root)
            assertFalse("Start live voice" in typedLabels)
            assertTrue("Send message" in typedLabels)

            // Overlay in ERROR state MUST expose Close live voice button so user is never trapped
            var disposeCalls = 0
            val errorController = object : LiveVoiceSessionController {
                override val snapshot: StateFlow<LiveVoiceV2UiSnapshot> = MutableStateFlow(
                    LiveVoiceV2UiSnapshot(
                        sessionState = LiveVoiceV2SessionState.ERROR,
                        error = LiveVoiceV2Error(LiveV2ErrorCode.MIC_DENIED, recoverable = false),
                    ),
                )
                override fun start() = Unit
                override fun stop() = Unit
                override fun dispose() { disposeCalls++ }
                override fun toggleMute() = Unit
                override fun bargeIn() = Unit
                override fun retry() = Unit
                override fun selectByokProvider(provider: LiveVoiceByokProvider) = Unit
                override fun saveByokKey(provider: LiveVoiceByokProvider, key: String) = Unit
                override fun removeByokKey(provider: LiveVoiceByokProvider) = Unit
            }
            val store = LiveVoiceCallStore()
            store.open(LiveVoiceCallTarget("env-1", "thread:thr_1", "Thread")) { errorController }
            controller.get().setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = true) {
                    LiveVoiceCallHost(store = store)
                }
            }
            idle()
            clickNode(root, "Close live voice")
            assertEquals(1, disposeCalls)
            assertNull(store.call.value)
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }
}
