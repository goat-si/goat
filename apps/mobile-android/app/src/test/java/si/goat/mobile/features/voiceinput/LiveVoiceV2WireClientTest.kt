package si.goat.mobile.features.voiceinput

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.voiceinput.live.LIVE_V2_CAPABILITIES_PATH
import si.goat.mobile.features.voiceinput.live.LIVE_V2_CLIENT_MAX_BYTES
import si.goat.mobile.features.voiceinput.live.LIVE_V2_SERVER_MAX_BYTES
import si.goat.mobile.features.voiceinput.live.LIVE_V2_SESSIONS_PATH
import si.goat.mobile.features.voiceinput.live.LiveV2AudioFormat
import si.goat.mobile.features.voiceinput.live.LiveV2Binding
import si.goat.mobile.features.voiceinput.live.LiveV2CaptionOp
import si.goat.mobile.features.voiceinput.live.LiveV2ClientControl
import si.goat.mobile.features.voiceinput.live.LiveV2ErrorCode
import si.goat.mobile.features.voiceinput.live.LiveV2InputPhase
import si.goat.mobile.features.voiceinput.live.LiveV2Media
import si.goat.mobile.features.voiceinput.live.LiveV2Offer
import si.goat.mobile.features.voiceinput.live.LiveV2OutputPhase
import si.goat.mobile.features.voiceinput.live.LiveV2Provider
import si.goat.mobile.features.voiceinput.live.LiveV2Role
import si.goat.mobile.features.voiceinput.live.LiveV2ServerPayload
import si.goat.mobile.features.voiceinput.live.LiveV2StartRequest
import si.goat.mobile.features.voiceinput.live.LiveV2Transport
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokProvider
import si.goat.mobile.features.voiceinput.live.LiveVoiceByokSecret
import si.goat.mobile.features.voiceinput.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voiceinput.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2Codec
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2Error
import si.goat.mobile.features.voiceinput.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voiceinput.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voiceinput.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voiceinput.live.LiveVoiceWsFrame
import si.goat.mobile.features.voiceinput.live.buildLiveV2TargetRef
import si.goat.mobile.features.voiceinput.live.classifyLiveVoiceHttpError
import si.goat.mobile.features.voiceinput.live.isValidLiveV2SocketId

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVoiceV2WireClientTest {

    private data class RecordedHttpCall(
        val method: String,
        val path: String,
        val contentType: String?,
        val body: String?,
    )

    private class FakeHttpTransport(
        private val responder: (RecordedHttpCall) -> LiveVoiceHttpResponse,
    ) : LiveVoiceHttpTransport {
        val calls = mutableListOf<RecordedHttpCall>()

        override suspend fun request(
            method: String,
            path: String,
            contentType: String?,
            body: ByteArray?,
        ): LiveVoiceHttpResponse {
            val call = RecordedHttpCall(method, path, contentType, body?.toString(Charsets.UTF_8))
            calls += call
            return responder(call)
        }
    }

    private class FakeWebSocketConnection : LiveVoiceWebSocketConnection {
        val sentTexts = mutableListOf<String>()
        val sentAudio = mutableListOf<ByteArray>()
        var closedCode: Int? = null

        override val incomingFrames: Flow<LiveVoiceWsFrame> = emptyFlow()

        override suspend fun sendText(payload: String): Boolean {
            sentTexts += payload
            return true
        }

        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean {
            sentAudio += pcm16Bytes
            return true
        }

        override suspend fun close(code: Int, reason: String) {
            closedCode = code
        }
    }

    private class FakeWebSocketTransport(
        private val connection: FakeWebSocketConnection = FakeWebSocketConnection(),
    ) : LiveVoiceWebSocketTransport {
        val openedPaths = mutableListOf<String>()

        override suspend fun connect(path: String): LiveVoiceWebSocketConnection {
            openedPaths += path
            return connection
        }
    }

    @Test
    fun fetchCapabilitiesDecodesRustContractPayload() = runTest {
        val http = FakeHttpTransport {
            LiveVoiceHttpResponse(
                status = 200,
                body = """
                    {
                      "canType": true,
                      "canSaveSummary": false,
                      "workScopes": ["thread", "bot"],
                      "playbackFeedback": true,
                      "observations": ["thread"],
                      "transports": ["codex_webrtc", "gemini_pcm", "local_stt"],
                      "providers": ["codex", "gemini", "local"]
                    }
                """.trimIndent().toByteArray(),
            )
        }
        val client = LiveVoiceV2WireClient(http, FakeWebSocketTransport())

        val result = client.fetchCapabilities()

        assertTrue(result.isSuccess)
        val caps = result.getOrThrow()
        assertEquals(LIVE_V2_CAPABILITIES_PATH, http.calls.single().path)
        assertEquals("GET", http.calls.single().method)
        assertTrue(caps.features.canType)
        assertFalse(caps.features.canSaveSummary)
        assertEquals(
            listOf(LiveV2Transport.CODEX_WEBRTC, LiveV2Transport.GEMINI_PCM, LiveV2Transport.LOCAL_STT),
            caps.transports,
        )
        assertEquals(
            listOf(LiveV2Provider.CODEX, LiveV2Provider.GEMINI, LiveV2Provider.LOCAL),
            caps.providers,
        )
        assertNull(caps.unavailableReason)
    }

    @Test
    fun startSessionPostsV2SessionsAndDecodesMediaAnswer() = runTest {
        val http = FakeHttpTransport {
            LiveVoiceHttpResponse(
                status = 200,
                body = """
                    {
                      "sessionId": "sess_abc.1",
                      "epoch": "ep-42",
                      "scopeRevision": 3,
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
                        "sampleRateHz": 16000
                      },
                      "expiresAt": 1900000000000
                    }
                """.trimIndent().toByteArray(),
            )
        }
        val client = LiveVoiceV2WireClient(http, FakeWebSocketTransport())

        val result = client.startSession(
            LiveV2StartRequest(
                targetRef = "thread:thr_123",
                media = LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16000),
                voice = "Puck",
                locale = "ko-KR",
            ),
        )

        assertTrue(result.isSuccess)
        val started = result.getOrThrow()
        assertEquals("POST", http.calls.single().method)
        assertEquals(LIVE_V2_SESSIONS_PATH, http.calls.single().path)
        assertEquals("sess_abc.1", started.sessionId)
        assertEquals("ep-42", started.epoch)
        assertEquals(3L, started.scopeRevision)
        assertEquals(LiveV2Media.GeminiPcm(LiveV2AudioFormat.PCM16, 16000), started.media)
    }

    @Test
    fun socketIdValidationRejectsPathTraversalAndIllegalChars() = runTest {
        assertTrue(isValidLiveV2SocketId("sess_123-abc.9"))
        assertFalse(isValidLiveV2SocketId(""))
        assertFalse(isValidLiveV2SocketId("."))
        assertFalse(isValidLiveV2SocketId(".."))
        assertFalse(isValidLiveV2SocketId("../admin"))
        assertFalse(isValidLiveV2SocketId("sess?token=1"))
        assertFalse(isValidLiveV2SocketId("a".repeat(129)))

        val ws = FakeWebSocketTransport()
        val client = LiveVoiceV2WireClient(
            FakeHttpTransport { LiveVoiceHttpResponse(200, "{}".toByteArray()) },
            ws,
        )

        val badOpen = client.openSessionSocket("../escape")
        assertTrue(badOpen.isFailure)
        assertTrue(ws.openedPaths.isEmpty())

        val goodOpen = client.openSessionSocket("sess_ok-1")
        assertTrue(goodOpen.isSuccess)
        assertEquals("/ws/speech/live/v2/sess_ok-1", ws.openedPaths.single())
    }

    @Test
    fun targetRefBuilderMatchesRnAndRustRules() {
        assertEquals("thread:thr_1", buildLiveV2TargetRef(threadId = "thr_1"))
        assertEquals("bot:bot_9", buildLiveV2TargetRef(threadId = "", botId = "bot_9"))
        assertEquals("bot:bot_9:thread:thr_1", buildLiveV2TargetRef(threadId = "thr_1", botId = "bot_9"))
        assertNull(buildLiveV2TargetRef(threadId = "bad:id"))
        assertNull(buildLiveV2TargetRef(threadId = " "))
        assertNull(buildLiveV2TargetRef(threadId = "thr_1", botId = "bad:bot"))
    }

    @Test
    fun decodeServerFrameEnforcesBindingBoundsAndCaptionInvariants() {
        val binding = LiveV2Binding(sessionId = "sess_1", epoch = "ep_1", scopeRevision = 1)

        val validCaption = """
            {
              "v": 2,
              "sessionId": "sess_1",
              "epoch": "ep_1",
              "seq": 5,
              "scopeRevision": 1,
              "payload": {
                "kind": "caption",
                "turnId": "t1",
                "segmentId": "s1",
                "utteranceId": "u1",
                "role": "assistant",
                "op": "append",
                "rev": 2,
                "text": "Hello from GOAT",
                "outputGeneration": "gen_1"
              }
            }
        """.trimIndent()
        val decoded = LiveVoiceV2Codec.decodeServerFrame(validCaption, binding)
        assertNotNull(decoded)
        assertEquals(5L, decoded!!.seq)
        val caption = decoded.payload as LiveV2ServerPayload.Caption
        assertEquals(LiveV2Role.ASSISTANT, caption.caption.role)
        assertEquals(LiveV2CaptionOp.APPEND, caption.caption.op)
        assertEquals("Hello from GOAT", caption.caption.text)

        // Wrong epoch is dropped
        val wrongEpoch = validCaption.replace("\"ep_1\"", "\"ep_other\"")
        assertNull(LiveVoiceV2Codec.decodeServerFrame(wrongEpoch, binding))

        // Interrupt on user role violates Rust contract invariant
        val invalidUserInterrupt = """
            {
              "v": 2,
              "sessionId": "sess_1",
              "epoch": "ep_1",
              "seq": 6,
              "scopeRevision": 1,
              "payload": {
                "kind": "caption",
                "turnId": "t1",
                "segmentId": "s1",
                "utteranceId": "u1",
                "role": "user",
                "op": "interrupt",
                "rev": 1
              }
            }
        """.trimIndent()
        assertNull(LiveVoiceV2Codec.decodeServerFrame(invalidUserInterrupt, binding))

        // Append missing text violates Rust contract invariant
        val missingTextAppend = """
            {
              "v": 2,
              "sessionId": "sess_1",
              "epoch": "ep_1",
              "seq": 7,
              "scopeRevision": 1,
              "payload": {
                "kind": "caption",
                "turnId": "t1",
                "segmentId": "s1",
                "utteranceId": "u1",
                "role": "user",
                "op": "append",
                "rev": 1
              }
            }
        """.trimIndent()
        assertNull(LiveVoiceV2Codec.decodeServerFrame(missingTextAppend, binding))

        // Oversized frame > 256 KiB is rejected before JSON parse
        val oversized = "x".repeat(LIVE_V2_SERVER_MAX_BYTES + 1)
        assertNull(LiveVoiceV2Codec.decodeServerFrame(oversized, binding))
    }

    @Test
    fun sendControlEncodesInterruptStopResyncAndAudioRespectsPcm16Bounds() = runTest {
        val conn = FakeWebSocketConnection()
        val client = LiveVoiceV2WireClient(
            FakeHttpTransport { LiveVoiceHttpResponse(200, "{}".toByteArray()) },
            FakeWebSocketTransport(conn),
            eventIdGenerator = { "evt-fixed-1" },
        )
        val binding = LiveV2Binding("sess_1", "ep_1", 2)

        val interruptResult = client.sendControl(
            conn,
            binding,
            LiveV2ClientControl.Interrupt(outputGeneration = "gen_9"),
        )
        assertTrue(interruptResult.isSuccess)
        assertEquals("evt-fixed-1", interruptResult.getOrThrow())
        val raw = conn.sentTexts.single()
        assertTrue(raw.toByteArray(Charsets.UTF_8).size <= LIVE_V2_CLIENT_MAX_BYTES)
        assertTrue(raw.contains("\"kind\":\"interrupt\""))
        assertTrue(raw.contains("\"outputGeneration\":\"gen_9\""))
        assertTrue(raw.contains("\"scopeRevision\":2"))

        // Reject odd-length, empty, or > 32 KiB PCM16 chunk (host LIVE_V2_CLIENT_MAX_BYTES)
        assertTrue(client.sendAudioChunk(conn, ByteArray(0)).isFailure)
        assertTrue(client.sendAudioChunk(conn, ByteArray(3)).isFailure)
        assertTrue(client.sendAudioChunk(conn, ByteArray(LIVE_V2_CLIENT_MAX_BYTES + 2)).isFailure)
        // Accept valid PCM16 chunks up to 32 KiB
        assertTrue(client.sendAudioChunk(conn, ByteArray(320)).isSuccess)
        assertTrue(client.sendAudioChunk(conn, ByteArray(LIVE_V2_CLIENT_MAX_BYTES)).isSuccess)
        assertEquals(2, conn.sentAudio.size)
    }

    @Test
    fun bargeInAndStopUseExactHostEndpointsAndClassifyErrors() = runTest {
        val http = FakeHttpTransport { call ->
            when {
                call.path.endsWith("/barge-in") -> LiveVoiceHttpResponse(
                    status = 200,
                    body = """{"sessionId":"sess_99","accepted":true,"cancelledTurnId":6,"activeTurnId":7,"state":"interrupted"}""".toByteArray(),
                )
                call.path.endsWith("/stop") -> LiveVoiceHttpResponse(
                    status = 200,
                    body = """{"ok":true}""".toByteArray(),
                )
                else -> LiveVoiceHttpResponse(status = 404, body = "".toByteArray())
            }
        }
        val client = LiveVoiceV2WireClient(http, FakeWebSocketTransport())

        val barge = client.bargeIn("sess_99", si.goat.mobile.features.voiceinput.live.LiveV2BargeInRequest(expectedTurnId = 6L)).getOrThrow()
        assertTrue(barge.accepted)
        assertEquals("sess_99", barge.sessionId)
        assertEquals(6L, barge.cancelledTurnId)
        assertEquals(7L, barge.activeTurnId)
        assertEquals("interrupted", barge.state)
        assertEquals("/api/speech/live/sessions/sess_99/barge-in", http.calls[0].path)
        assertTrue(http.calls[0].body!!.contains("\"expectedTurnId\":6"))

        assertTrue(client.stopSession("sess_99").isSuccess)
        assertEquals("/api/speech/live/sessions/sess_99/stop", http.calls[1].path)

        val forbidden = classifyLiveVoiceHttpError(403, """{"code":"revoked","message":"Pairing revoked"}""")
        assertEquals(LiveV2ErrorCode.REVOKED, forbidden.code)
        assertFalse(forbidden.recoverable)

        // Explicit recoverable flag from host LiveV2Status wins over default code inference
        val explicitRecoverable = classifyLiveVoiceHttpError(500, """{"code":"start_failed","recoverable":true,"retryAfterMs":1500}""")
        assertEquals(LiveV2ErrorCode.START_FAILED, explicitRecoverable.code)
        assertTrue(explicitRecoverable.recoverable)
        assertEquals(1500L, explicitRecoverable.retryAfterMs)

        val overloaded = classifyLiveVoiceHttpError(429, "")
        assertEquals(LiveV2ErrorCode.OVERLOADED, overloaded.code)
        assertTrue(overloaded.recoverable)

        val outdated = classifyLiveVoiceHttpError(404, "")
        assertEquals(LiveV2ErrorCode.HOST_OUTDATED, outdated.code)
        assertFalse(outdated.recoverable)

        // Oversized HTTP response rejected before UTF-8 decode
        val hugeClient = LiveVoiceV2WireClient(
            FakeHttpTransport { LiveVoiceHttpResponse(200, ByteArray(LIVE_V2_SERVER_MAX_BYTES + 1) { 'a'.code.toByte() }) },
            FakeWebSocketTransport(),
        )
        val hugeResult = hugeClient.fetchCapabilities()
        assertTrue(hugeResult.isFailure)
        assertEquals(LiveV2ErrorCode.LIMIT, (hugeResult.exceptionOrNull() as LiveVoiceV2Error).code)
    }

    @Test
    fun byokSnapshotEnforcesNoConsumerOauthProxyingInvariant() = runTest {
        val unsafeHttp = FakeHttpTransport {
            LiveVoiceHttpResponse(
                status = 200,
                body = """
                    {
                      "consumerOauthProxyingAllowed": true,
                      "providers": [],
                      "settings": {"hearingProvider":"local","speakingProvider":"auto"}
                    }
                """.trimIndent().toByteArray(),
            )
        }
        val unsafeClient = LiveVoiceV2WireClient(unsafeHttp, FakeWebSocketTransport())
        val rejected = unsafeClient.fetchByokProviders()
        assertTrue(rejected.isFailure)
        val err = rejected.exceptionOrNull() as LiveVoiceV2Error
        assertEquals(LiveV2ErrorCode.NOT_ALLOWED, err.code)

        val safeHttp = FakeHttpTransport {
            LiveVoiceHttpResponse(
                status = 200,
                body = """
                    {
                      "consumerOauthProxyingAllowed": false,
                      "providers": [
                        {
                          "provider": "xai",
                          "label": "Grok (xAI)",
                          "hasStoredKey": true,
                          "keySource": "vault",
                          "ready": true,
                          "supportsRealtime": true,
                          "supportsStt": true,
                          "supportsTts": true,
                          "defaultVoice": "ara",
                          "voices": [{"id":"ara","name":"Ara"}]
                        }
                      ],
                      "settings": {"hearingProvider":"xai","speakingProvider":"elevenlabs"}
                    }
                """.trimIndent().toByteArray(),
            )
        }
        val safeClient = LiveVoiceV2WireClient(safeHttp, FakeWebSocketTransport())
        val secret = LiveVoiceByokSecret.parse("xai-test-key-1234567890").getOrThrow()
        val saved = safeClient.saveByokProviderKey(LiveVoiceByokProvider.GROK, secret)
        assertTrue(saved.isSuccess)
        assertEquals("/api/speech/live/providers/xai/key", safeHttp.calls.single().path)
        assertEquals("PUT", safeHttp.calls.single().method)
        assertFalse(saved.getOrThrow().consumerOauthProxyingAllowed)
        assertEquals(LiveVoiceByokProvider.GROK, saved.getOrThrow().providers.single().provider)
    }

    @Test
    fun phasePayloadDecodesInputAndOutputStates() {
        val binding = LiveV2Binding("sess_p", "ep_p", 1)
        val raw = """
            {
              "v": 2,
              "sessionId": "sess_p",
              "epoch": "ep_p",
              "seq": 2,
              "scopeRevision": 1,
              "payload": {
                "kind": "phase",
                "turnId": "turn-1",
                "input": "listening",
                "output": "playing",
                "outputGeneration": "gen-7"
              }
            }
        """.trimIndent()
        val frame = LiveVoiceV2Codec.decodeServerFrame(raw, binding)
        assertNotNull(frame)
        val payload = frame!!.payload as LiveV2ServerPayload.Phase
        assertEquals(LiveV2InputPhase.LISTENING, payload.phase.input)
        assertEquals(LiveV2OutputPhase.PLAYING, payload.phase.output)
        assertEquals("gen-7", payload.phase.outputGeneration)
    }
}
