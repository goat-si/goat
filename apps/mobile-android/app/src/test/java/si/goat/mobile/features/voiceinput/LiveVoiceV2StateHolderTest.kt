package si.goat.mobile.features.voiceinput

import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.voice.live.LiveVoiceWebRtcPeer
import si.goat.mobile.features.voice.live.LiveMediaEvent
import si.goat.mobile.features.voice.live.LiveMediaCommand
import si.goat.mobile.features.voice.live.LiveV2Transport
import si.goat.mobile.features.voice.live.LiveV2ErrorCode
import si.goat.mobile.features.voice.live.LiveV2Role
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVoiceV2StateHolderTest {

    private class MemorySecretStore : SecureSecretStore {
        private val map = linkedMapOf<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean {
            map.remove(key)
            return true
        }
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private class FakeAudioBridge : LiveVoiceAudioBridge {
        var captureStartedCount = 0
        var lastCaptureSampleRateHz: Int? = null
        var lastPlaybackSampleRateHz: Int? = null
        var captureStoppedCount = 0
        var mutedFlag = false
        var cutPlaybackCount = 0
        var releaseAllCount = 0
        val playedChunks = mutableListOf<ByteArray>()
        var captureCallback: ((ByteArray, Float) -> Unit)? = null

        override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean {
            captureStartedCount++
            lastCaptureSampleRateHz = sampleRateHz
            captureCallback = onPcmChunk
            return true
        }

        override fun configurePlayback(sampleRateHz: Int) {
            lastPlaybackSampleRateHz = sampleRateHz
        }

        override fun setCaptureMuted(muted: Boolean) {
            mutedFlag = muted
        }

        override fun stopCapture() {
            captureStoppedCount++
            captureCallback = null
        }

        override fun playAudioChunk(pcm16Bytes: ByteArray) {
            playedChunks += pcm16Bytes
        }

        override fun cutPlayback() {
            cutPlaybackCount++
        }

        override fun releaseAll() {
            releaseAllCount++
            captureCallback = null
        }
    }

    private class ScriptedSocket : LiveVoiceWebSocketConnection {
        val frames = MutableSharedFlow<LiveVoiceWsFrame>(extraBufferCapacity = 32)
        val sentTexts = mutableListOf<String>()
        val sentAudio = mutableListOf<ByteArray>()
        var closed = false

        override val incomingFrames: Flow<LiveVoiceWsFrame> = frames

        override suspend fun sendText(payload: String): Boolean {
            sentTexts += payload
            return true
        }

        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean {
            sentAudio += pcm16Bytes
            return true
        }

        override suspend fun close(code: Int, reason: String) {
            closed = true
        }
    }

    private class Harness(scope: kotlinx.coroutines.CoroutineScope, private val startSessionStatus: Int = 200) {
        val sockets = mutableListOf<ScriptedSocket>()
        val httpPaths = mutableListOf<String>()
        val audio = FakeAudioBridge()
        private var sessionCounter = 0

        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(
                    method: String,
                    path: String,
                    contentType: String?,
                    body: ByteArray?,
                ): LiveVoiceHttpResponse {
                    httpPaths += "$method $path"
                    return when {
                        path.endsWith("/capabilities") -> LiveVoiceHttpResponse(
                            status = 200,
                            body = """
                                {
                                  "canType": true,
                                  "canSaveSummary": false,
                                  "workScopes": ["thread"],
                                  "playbackFeedback": true,
                                  "observations": [],
                                  "transports": ["gemini_pcm", "local_stt"],
                                  "providers": ["gemini", "local"]
                                }
                            """.trimIndent().toByteArray(),
                        )
                        path.endsWith("/sessions") -> {
                            if (startSessionStatus != 200) {
                                LiveVoiceHttpResponse(
                                    status = startSessionStatus,
                                    body = """{"code":"revoked","message":"Revoked"}""".toByteArray(),
                                )
                            } else {
                                sessionCounter++
                                LiveVoiceHttpResponse(
                                    status = 200,
                                    body = """
                                        {
                                          "sessionId": "sess_$sessionCounter",
                                          "epoch": "ep_$sessionCounter",
                                          "scopeRevision": 1,
                                          "acceptedFeatures": {
                                            "canType": true,
                                            "canSaveSummary": false,
                                            "workScopes": ["thread"],
                                            "playbackFeedback": true,
                                            "observations": []
                                          },
                                          "media": {
                                            "kind": "gemini_pcm",
                                            "format": "pcm16",
                                            "sampleRateHz": 24000
                                          },
                                          "expiresAt": 1900000000000
                                        }
                                    """.trimIndent().toByteArray(),
                                )
                            }
                        }
                        path.endsWith("/barge-in") -> LiveVoiceHttpResponse(
                            status = 200,
                            body = """{"interrupted":true,"turnId":2,"cancelledTurnId":1}""".toByteArray(),
                        )
                        path.endsWith("/stop") -> LiveVoiceHttpResponse(
                            status = 200,
                            body = """{"ok":true}""".toByteArray(),
                        )
                        else -> LiveVoiceHttpResponse(404, "".toByteArray())
                    }
                }
            },
            webSocket = object : LiveVoiceWebSocketTransport {
                override suspend fun connect(path: String): LiveVoiceWebSocketConnection {
                    val sock = ScriptedSocket()
                    sockets += sock
                    return sock
                }
            },
            eventIdGenerator = { "evt-1" },
        )

        val byokStore = LiveVoiceV2ByokStore(MemorySecretStore())
        val holder = LiveVoiceV2StateHolder(
            wireClient = wireClient,
            byokStore = byokStore,
            audioBridge = audio,
            scope = scope,
            maxReconnectAttempts = 2,
            baseReconnectDelayMs = 200L,
            clockMs = { 1_000L },
        )
    }

    @Test
    fun fullDuplexStateTransitionsTranscriptsAndBargeInWorkEndToEnd() = runTest {
        val h = Harness(this)
        try {
        assertEquals(LiveVoiceV2SessionState.IDLE, h.holder.state.value.sessionState)

        h.holder.start(
            targetRef = "thread:thr_1",
            preferred = LiveV2Transport.GEMINI_PCM,
        )
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)
        assertEquals(1, h.audio.captureStartedCount)
        val socket = h.sockets.single()

        // User caption + Thinking phase
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":1,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"user","op":"append","rev":1,"text":"Summarize the diff"}}""",
            ),
        )
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":2,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t1","input":"listening","output":"thinking"}}""",
            ),
        )
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.THINKING, h.holder.state.value.sessionState)
        assertEquals(1, h.holder.state.value.captions.size)
        assertEquals("Summarize the diff", h.holder.state.value.captions.single().text)
        assertEquals(LiveV2Role.USER, h.holder.state.value.captions.single().role)

        // Assistant speaking + binary PCM audio playback
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":3,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t1","input":"listening","output":"playing","outputGeneration":"gen-1"}}""",
            ),
        )
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":4,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s2","utteranceId":"u2","role":"assistant","op":"append","rev":1,"text":"Here is the summary","outputGeneration":"gen-1"}}""",
            ),
        )
        socket.frames.emit(LiveVoiceWsFrame.BinaryAudio(ByteArray(320) { 1 }))
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.SPEAKING, h.holder.state.value.sessionState)
        assertTrue(h.holder.state.value.canBargeIn)
        assertEquals(1, h.audio.playedChunks.size)

        // User triggers barge-in: v2 uses WS Interrupt only (never v1 HTTP /barge-in)
        h.holder.bargeIn()
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)
        assertEquals(1, h.audio.cutPlaybackCount)
        assertTrue(socket.sentTexts.any { it.contains("\"kind\":\"interrupt\"") && it.contains("\"outputGeneration\":\"gen-1\"") })
        assertFalse(h.httpPaths.any { it.contains("/barge-in") })

        // In-flight binary audio and stale PLAYING phase for cut generation gen-1 MUST be suppressed
        socket.frames.emit(LiveVoiceWsFrame.BinaryAudio(ByteArray(320) { 2 }))
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":5,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t1","input":"listening","output":"playing","outputGeneration":"gen-1"}}""",
            ),
        )
        advanceUntilIdle()
        assertEquals(1, h.audio.playedChunks.size)
        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)

        // A distinct new generation gen-2 lifts the cut guard and plays audio
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":6,"scopeRevision":1,"payload":{"kind":"phase","turnId":"t2","input":"listening","output":"playing","outputGeneration":"gen-2"}}""",
            ),
        )
        socket.frames.emit(LiveVoiceWsFrame.BinaryAudio(ByteArray(320) { 3 }))
        advanceUntilIdle()
        assertEquals(LiveVoiceV2SessionState.SPEAKING, h.holder.state.value.sessionState)
        assertEquals(2, h.audio.playedChunks.size)

        // Mute toggles audio capture cleanly without ending session
        h.holder.toggleMute()
        assertTrue(h.holder.state.value.isMuted)
        assertTrue(h.audio.mutedFlag)

        h.holder.stop()
        advanceUntilIdle()
        assertEquals(LiveVoiceV2SessionState.IDLE, h.holder.state.value.sessionState)
        assertTrue(h.audio.releaseAllCount >= 1)
        assertTrue(socket.sentTexts.any { it.contains("\"kind\":\"stop\"") })
        assertFalse(h.httpPaths.any { it.contains("/stop") })
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun sequenceGapTriggersResyncAndSnapshotRestoresTranscript() = runTest {
        val h = Harness(this)
        try {
        h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
        advanceUntilIdle()
        val socket = h.sockets.single()

        // Emit seq 1 then jump to seq 4 (gap!)
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":1,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"user","op":"final","rev":1,"text":"One"}}""",
            ),
        )
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":4,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s2","utteranceId":"u2","role":"assistant","op":"append","rev":1,"text":"Skipped"}}""",
            ),
        )
        advanceUntilIdle()

        assertTrue(socket.sentTexts.any { it.contains("\"kind\":\"resync\"") && it.contains("\"afterSeq\":1") })

        // Snapshot recovers state through seq 4
        socket.frames.emit(
            LiveVoiceWsFrame.Text(
                """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":5,"scopeRevision":1,"payload":{"kind":"snapshot","throughSeq":4,"recentFinals":[{"firstSeq":1,"caption":{"turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"user","op":"final","rev":1,"text":"One"}}],"activeSegments":[{"firstSeq":3,"caption":{"turnId":"t1","segmentId":"s2","utteranceId":"u2","role":"assistant","op":"replace","rev":2,"text":"Recovered reply","outputGeneration":"gen-2"}}],"jobs":[],"generations":[{"turnId":"t1","outputGeneration":"gen-2","cut":false}],"notices":[]}}""",
            ),
        )
        advanceUntilIdle()

        assertEquals(2, h.holder.state.value.captions.size)
        assertEquals("Recovered reply", h.holder.state.value.captions.last().text)
        assertEquals("gen-2", h.holder.state.value.activeOutputGeneration)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun transientDisconnectEntersReconnectingThenRecovers() = runTest {
        val h = Harness(this)
        try {
        h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
        advanceUntilIdle()

        // Simulate abrupt WS close
        h.sockets.first().frames.emit(LiveVoiceWsFrame.Closed(1006, "network_drop"))
        advanceTimeBy(50L)

        assertEquals(LiveVoiceV2SessionState.RECONNECTING, h.holder.state.value.sessionState)
        assertEquals(1, h.holder.state.value.reconnectAttempt)

        // Advance past reconnect backoff
        advanceTimeBy(500L)
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)
        assertEquals(2, h.sockets.size)
        assertEquals("sess_2", h.holder.state.value.sessionId)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun leavingTheAppRestsTheMicrophoneAndKeepsTheSession() = runTest {
        val h = Harness(this)
        try {
        val owner = object : LifecycleOwner {
            val registry = LifecycleRegistry(this)
            override val lifecycle: Lifecycle = registry
        }
        owner.registry.addObserver(h.holder)
        owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_START)

        h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
        advanceUntilIdle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)

        // Move lifecycle to background (ON_STOP)
        owner.registry.handleLifecycleEvent(Lifecycle.Event.ON_STOP)
        advanceUntilIdle()

        assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)
        assertEquals(0, h.audio.releaseAllCount)
        assertFalse(h.sockets.single().closed)
        assertFalse("The mute button shows only the person's own choice", h.holder.state.value.isMuted)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun fatalStartErrorEntersErrorStateAndReleasesAudio() = runTest {
        val h = Harness(this, startSessionStatus = 403)
        try {
            h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
            advanceUntilIdle()

            assertEquals(LiveVoiceV2SessionState.ERROR, h.holder.state.value.sessionState)
            assertEquals(LiveV2ErrorCode.REVOKED, h.holder.state.value.error?.code)
            assertTrue(h.audio.releaseAllCount >= 1)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun captureAudioForwardsWhenUnmutedAndSuppressesWhenMuted() = runTest {
        val h = Harness(this)
        try {
            h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
            advanceUntilIdle()
            val socket = h.sockets.single()

            // Gemini PCM requires 16 kHz uplink capture even when started.media returns 24 kHz downlink
            assertEquals(16_000, h.audio.lastCaptureSampleRateHz)
            assertEquals(24_000, h.audio.lastPlaybackSampleRateHz)

            h.audio.captureCallback!!.invoke(ByteArray(320) { 7 }, 0.6f)
            advanceUntilIdle()
            assertEquals(1, socket.sentAudio.size)
            assertEquals(0.6f, h.holder.state.value.inputLevel, 0.001f)

            h.holder.setMuted(true)
            h.audio.captureCallback!!.invoke(ByteArray(320) { 9 }, 0.8f)
            advanceUntilIdle()
            assertEquals(1, socket.sentAudio.size)
            assertEquals(0f, h.holder.state.value.inputLevel, 0.001f)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun gapAtInitialSeqTriggersResyncAndRecoverableErrorKeepsSessionAlive() = runTest {
        val h = Harness(this)
        try {
            h.holder.start("thread:thr_1", LiveV2Transport.GEMINI_PCM)
            advanceUntilIdle()
            val socket = h.sockets.single()

            // Missing seq=1 (first frame arrives at seq=2) triggers resync(afterSeq=0)
            socket.frames.emit(
                LiveVoiceWsFrame.Text(
                    """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":2,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"assistant","op":"append","rev":1,"text":"Missed seq 1"}}""",
                ),
            )
            advanceUntilIdle()
            assertTrue(socket.sentTexts.any { it.contains("\"kind\":\"resync\"") && it.contains("\"afterSeq\":0") })

            // Snapshot advances to throughSeq=2
            socket.frames.emit(
                LiveVoiceWsFrame.Text(
                    """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":3,"scopeRevision":1,"payload":{"kind":"snapshot","throughSeq":2,"recentFinals":[],"activeSegments":[{"firstSeq":2,"caption":{"turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"assistant","op":"replace","rev":1,"text":"Hello world"}}],"jobs":[],"generations":[],"notices":[]}}""",
                ),
            )
            // Recoverable error frame keeps session alive and advances seq to 3
            socket.frames.emit(
                LiveVoiceWsFrame.Text(
                    """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":3,"scopeRevision":1,"payload":{"kind":"error","code":"provider_error","recoverable":true}}""",
                ),
            )
            // Interrupt with heardChars truncates caption cleanly
            socket.frames.emit(
                LiveVoiceWsFrame.Text(
                    """{"v":2,"sessionId":"sess_1","epoch":"ep_1","seq":4,"scopeRevision":1,"payload":{"kind":"caption","turnId":"t1","segmentId":"s1","utteranceId":"u1","role":"assistant","op":"interrupt","rev":2,"heardChars":5}}""",
                ),
            )
            advanceUntilIdle()

            assertEquals(LiveVoiceV2SessionState.LISTENING, h.holder.state.value.sessionState)
            assertEquals("Hello", h.holder.state.value.captions.single().text)
            assertTrue(h.holder.state.value.captions.single().interrupted)
        } finally {
            h.holder.dispose()
        }
    }

    @Test
    fun webRtcTransportDoesNotStartWsBinaryPcmCapture() = runTest {
        val sockets = mutableListOf<ScriptedSocket>()
        val audio = FakeAudioBridge()
        val wireClient = LiveVoiceV2WireClient(
            http = object : LiveVoiceHttpTransport {
                override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                    return if (path.endsWith("/capabilities")) {
                        LiveVoiceHttpResponse(200, """{"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[],"transports":["codex_webrtc"],"providers":["codex"]}""".toByteArray())
                    } else {
                        LiveVoiceHttpResponse(200, """{"sessionId":"sess_rtc","epoch":"ep_rtc","scopeRevision":1,"acceptedFeatures":{"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]},"media":{"kind":"codex_webrtc","answer":"v=0\r\n"},"expiresAt":1900000000000}""".toByteArray())
                    }
                }
            },
            webSocket = object : LiveVoiceWebSocketTransport {
                override suspend fun connect(path: String): LiveVoiceWebSocketConnection =
                    ScriptedSocket().also { sockets += it }
            },
        )
        val peer = object : LiveVoiceWebRtcPeer {
            override val events: Flow<LiveMediaEvent> = flow {
                emit(LiveMediaEvent.Offer("v=0\r\n"))
                emit(LiveMediaEvent.Connected)
                awaitCancellation()
            }
            override fun send(command: LiveMediaCommand) = Unit
            override fun close() = Unit
        }
        val holder = LiveVoiceV2StateHolder(wireClient, LiveVoiceV2ByokStore(MemorySecretStore()), audio, this, webRtc = { peer })
        try {
            holder.start("thread:thr_1", LiveV2Transport.CODEX_WEBRTC)
            advanceUntilIdle()
            assertEquals(LiveVoiceV2SessionState.LISTENING, holder.state.value.sessionState)
            assertEquals(0, audio.captureStartedCount)
            assertEquals(1, sockets.size)
        } finally {
            holder.dispose()
        }
    }
}
