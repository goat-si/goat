package si.goat.mobile.features.voice.live

import java.util.UUID
import kotlinx.coroutines.flow.Flow
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

data class LiveVoiceHttpResponse(
    val status: Int,
    val body: ByteArray,
    val contentType: String? = null,
)

interface LiveVoiceHttpTransport {
    suspend fun request(
        method: String,
        path: String,
        contentType: String? = null,
        body: ByteArray? = null,
    ): LiveVoiceHttpResponse
}

sealed interface LiveVoiceWsFrame {
    data class Text(val payload: String) : LiveVoiceWsFrame
    data class BinaryAudio(val pcm16Bytes: ByteArray) : LiveVoiceWsFrame
    data class Closed(val code: Int, val reason: String) : LiveVoiceWsFrame
}

interface LiveVoiceWebSocketConnection {
    val incomingFrames: Flow<LiveVoiceWsFrame>
    suspend fun sendText(payload: String): Boolean
    suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean
    suspend fun close(code: Int = 1000, reason: String = "client_stop")
}

interface LiveVoiceWebSocketTransport {
    suspend fun connect(path: String): LiveVoiceWebSocketConnection
}

object LiveVoiceV2Codec {

    private fun validId(value: String?): String? =
        value?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_ID) }

    private fun validText(value: String?, max: Int = LIVE_V2_MAX_TEXT): String? =
        value?.takeIf { withinCodePoints(it, max) }

    private fun optStrictLong(obj: JSONObject, key: String): Long? {
        if (!obj.has(key) || obj.isNull(key)) return null
        return when (val raw = obj.opt(key)) {
            is Int -> raw.toLong()
            is Long -> raw
            else -> null
        }
    }

    private fun optStrictInt(obj: JSONObject, key: String): Int? {
        val value = optStrictLong(obj, key) ?: return null
        return value.takeIf { it in Int.MIN_VALUE.toLong()..Int.MAX_VALUE.toLong() }?.toInt()
    }

    private fun optU32(obj: JSONObject, key: String): Long? =
        optStrictLong(obj, key)?.takeIf { it in 0L..MAX_U32 }

    private inline fun optValidId(obj: JSONObject, key: String, onInvalid: () -> Nothing): String? {
        if (!obj.has(key) || obj.isNull(key)) return null
        return validId(obj.optStringOrNull(key)) ?: onInvalid()
    }

    private inline fun optValidU32(obj: JSONObject, key: String, onInvalid: () -> Nothing): Long? {
        if (!obj.has(key) || obj.isNull(key)) return null
        return optU32(obj, key) ?: onInvalid()
    }

    private fun decodeVoicesArray(arr: JSONArray?): List<LiveVoiceVoiceOption> = buildList {
        if (arr == null) return@buildList
        for (i in 0 until arr.length()) {
            val vo = arr.optJSONObject(i) ?: continue
            val id = vo.optStringOrNull("id")?.trim().orEmpty()
            val name = vo.optStringOrNull("name")?.trim().orEmpty()
            if (id.isNotEmpty() && name.isNotEmpty()) {
                add(LiveVoiceVoiceOption(id, name, vo.optStringOrNull("category")?.ifBlank { null }))
            }
        }
    }

    private fun decodeFeatures(obj: JSONObject): LiveV2Features? {
        val canType = obj.opt("canType") as? Boolean ?: return null
        val canSaveSummary = obj.opt("canSaveSummary") as? Boolean ?: return null
        val playbackFeedback = obj.opt("playbackFeedback") as? Boolean ?: return null
        val scopesArr = obj.optJSONArray("workScopes") ?: return null
        val obsArr = obj.optJSONArray("observations") ?: return null
        if (scopesArr.length() > LIVE_V2_MAX_CARDS || obsArr.length() > LIVE_V2_MAX_CARDS) return null
        val scopes = List(scopesArr.length()) { LiveV2Scope.fromWire(scopesArr.optStringOrNull(it)) ?: return null }
        val observations = List(obsArr.length()) { LiveV2Observation.fromWire(obsArr.optStringOrNull(it)) ?: return null }
        return LiveV2Features(canType, canSaveSummary, scopes, playbackFeedback, observations)
    }

    fun decodeCapabilities(raw: String): LiveV2Capabilities? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val features = decodeFeatures(json) ?: return null
        val transportsArr = json.optJSONArray("transports") ?: return null
        val providersArr = json.optJSONArray("providers") ?: return null
        if (transportsArr.length() > LIVE_V2_MAX_CARDS || providersArr.length() > LIVE_V2_MAX_CARDS) return null
        val transports = List(transportsArr.length()) { LiveV2Transport.fromWire(transportsArr.optStringOrNull(it)) ?: return null }
        val providers = List(providersArr.length()) { LiveV2Provider.fromWire(providersArr.optStringOrNull(it)) ?: return null }
        val unavailable = if (json.has("unavailableReason") && !json.isNull("unavailableReason")) {
            LiveV2ErrorCode.fromWire(json.optStringOrNull("unavailableReason")) ?: return null
        } else null
        return LiveV2Capabilities(features, transports, providers, unavailable)
    }

    fun encodeStartRequest(request: LiveV2StartRequest): String? {
        val targetRef = validId(request.targetRef) ?: return null
        val mediaJson = JSONObject()
        when (val media = request.media) {
            is LiveV2Offer.CodexWebrtc -> {
                if (media.offer.isBlank() || !withinCodePoints(media.offer, LIVE_V2_MAX_SDP)) return null
                mediaJson.put("kind", LiveV2Transport.CODEX_WEBRTC.wireValue).put("offer", media.offer)
            }
            is LiveV2Offer.OpenaiWebrtc -> {
                if (media.offer.isBlank() || !withinCodePoints(media.offer, LIVE_V2_MAX_SDP)) return null
                mediaJson.put("kind", LiveV2Transport.OPENAI_WEBRTC.wireValue).put("offer", media.offer)
            }
            is LiveV2Offer.GeminiPcm -> {
                if (media.sampleRateHz <= 0) return null
                mediaJson.put("kind", LiveV2Transport.GEMINI_PCM.wireValue).put("format", media.format.wireValue).put("sampleRateHz", media.sampleRateHz)
            }
            is LiveV2Offer.XaiPcm -> {
                if (media.sampleRateHz <= 0) return null
                mediaJson.put("kind", LiveV2Transport.XAI_PCM.wireValue).put("format", media.format.wireValue).put("sampleRateHz", media.sampleRateHz)
            }
            is LiveV2Offer.LocalStt -> {
                if (media.sampleRateHz <= 0) return null
                mediaJson.put("kind", LiveV2Transport.LOCAL_STT.wireValue).put("format", media.format.wireValue).put("sampleRateHz", media.sampleRateHz)
            }
        }
        val root = JSONObject().put("targetRef", targetRef).put("media", mediaJson)
        request.model?.let { root.put("model", validId(it) ?: return null) }
        request.voice?.let { root.put("voice", validId(it) ?: return null) }
        request.locale?.let { root.put("locale", validId(it) ?: return null) }
        return root.toString().takeIf { fitsUtf8Bytes(it, LIVE_V2_SERVER_MAX_BYTES) }
    }

    fun decodeStartedSession(raw: String): LiveV2StartedSession? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val sessionId = json.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null
        val epoch = validId(json.optStringOrNull("epoch")) ?: return null
        val scopeRevision = optU32(json, "scopeRevision") ?: return null
        val acceptedFeatures = json.optJSONObject("acceptedFeatures")?.let(::decodeFeatures) ?: return null
        val expiresAt = optStrictLong(json, "expiresAt")?.takeIf { it in 1L..MAX_SAFE_WIRE_INT } ?: return null
        val mediaJson = json.optJSONObject("media") ?: return null
        val media = when (mediaJson.optStringOrNull("kind")) {
            LiveV2Transport.CODEX_WEBRTC.wireValue -> mediaJson.optStringOrNull("answer")?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }?.let(LiveV2Media::CodexWebrtc) ?: return null
            LiveV2Transport.OPENAI_WEBRTC.wireValue -> mediaJson.optStringOrNull("answer")?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }?.let(LiveV2Media::OpenaiWebrtc) ?: return null
            LiveV2Transport.GEMINI_PCM.wireValue -> {
                val fmt = LiveV2AudioFormat.fromWire(mediaJson.optStringOrNull("format")) ?: return null
                val hz = optStrictInt(mediaJson, "sampleRateHz")?.takeIf { it > 0 } ?: return null
                LiveV2Media.GeminiPcm(fmt, hz)
            }
            LiveV2Transport.XAI_PCM.wireValue -> {
                val fmt = LiveV2AudioFormat.fromWire(mediaJson.optStringOrNull("format")) ?: return null
                val hz = optStrictInt(mediaJson, "sampleRateHz")?.takeIf { it > 0 } ?: return null
                LiveV2Media.XaiPcm(fmt, hz)
            }
            LiveV2Transport.LOCAL_STT.wireValue -> {
                val fmt = LiveV2AudioFormat.fromWire(mediaJson.optStringOrNull("format")) ?: return null
                val hz = optStrictInt(mediaJson, "sampleRateHz")?.takeIf { it > 0 } ?: return null
                LiveV2Media.LocalStt(fmt, hz)
            }
            else -> return null
        }
        return LiveV2StartedSession(sessionId, epoch, scopeRevision, acceptedFeatures, media, expiresAt)
    }

    private fun decodeCaption(obj: JSONObject, requireText: Boolean): LiveV2Caption? {
        val turnId = validId(obj.optStringOrNull("turnId")) ?: return null
        val segmentId = validId(obj.optStringOrNull("segmentId")) ?: return null
        val utteranceId = validId(obj.optStringOrNull("utteranceId")) ?: return null
        val role = LiveV2Role.fromWire(obj.optStringOrNull("role")) ?: return null
        val op = LiveV2CaptionOp.fromWire(obj.optStringOrNull("op")) ?: return null
        val rev = optU32(obj, "rev") ?: return null
        if (op == LiveV2CaptionOp.INTERRUPT && role != LiveV2Role.ASSISTANT) return null
        val text = if (obj.has("text") && !obj.isNull("text")) validText(obj.optStringOrNull("text")) ?: return null else null
        if ((requireText || op == LiveV2CaptionOp.APPEND || op == LiveV2CaptionOp.REPLACE) && text == null) return null
        return LiveV2Caption(
            turnId = turnId, segmentId = segmentId, utteranceId = utteranceId, role = role, op = op, rev = rev, text = text,
            outputGeneration = optValidId(obj, "outputGeneration") { return null },
            reason = optValidId(obj, "reason") { return null },
            heardMs = optValidU32(obj, "heardMs") { return null },
            heardChars = optValidU32(obj, "heardChars") { return null },
            clientEventId = optValidId(obj, "clientEventId") { return null },
        )
    }

    private fun decodeSnapshotSegments(arr: JSONArray?): List<LiveV2SnapshotSegment>? {
        if (arr == null || arr.length() > LIVE_V2_MAX_CARDS) return null
        return List(arr.length()) { i ->
            val item = arr.optJSONObject(i) ?: return null
            val firstSeq = optU32(item, "firstSeq") ?: return null
            val cap = item.optJSONObject("caption")?.let { decodeCaption(it, requireText = true) } ?: return null
            LiveV2SnapshotSegment(firstSeq, cap)
        }
    }

    fun decodeServerFrame(raw: String, binding: LiveV2Binding): LiveV2ServerFrame? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        if (optStrictInt(json, "v") != 2 || json.optStringOrNull("sessionId") != binding.sessionId || json.optStringOrNull("epoch") != binding.epoch) return null
        val seq = optU32(json, "seq") ?: return null
        val scopeRevision = optU32(json, "scopeRevision") ?: return null
        val payloadObj = json.optJSONObject("payload") ?: return null
        val payload: LiveV2ServerPayload = when (val kind = payloadObj.optStringOrNull("kind")) {
            "caption" -> LiveV2ServerPayload.Caption(decodeCaption(payloadObj, requireText = false) ?: return null)
            "phase" -> LiveV2ServerPayload.Phase(
                LiveV2Phase(
                    turnId = validId(payloadObj.optStringOrNull("turnId")) ?: return null,
                    input = LiveV2InputPhase.fromWire(payloadObj.optStringOrNull("input")) ?: return null,
                    output = LiveV2OutputPhase.fromWire(payloadObj.optStringOrNull("output")) ?: return null,
                    outputGeneration = optValidId(payloadObj, "outputGeneration") { return null },
                    reason = optValidId(payloadObj, "reason") { return null },
                ),
            )
            "snapshot" -> {
                val throughSeq = optU32(payloadObj, "throughSeq") ?: return null
                val active = decodeSnapshotSegments(payloadObj.optJSONArray("activeSegments")) ?: return null
                val finals = decodeSnapshotSegments(payloadObj.optJSONArray("recentFinals")) ?: return null
                val gensArr = payloadObj.optJSONArray("generations") ?: return null
                if (gensArr.length() > LIVE_V2_MAX_CARDS) return null
                val gens = List(gensArr.length()) { i ->
                    val g = gensArr.optJSONObject(i) ?: return null
                    LiveV2GenerationState(
                        validId(g.optStringOrNull("turnId")) ?: return null,
                        validId(g.optStringOrNull("outputGeneration")) ?: return null,
                        g.opt("cut") as? Boolean ?: return null,
                    )
                }
                LiveV2ServerPayload.Snapshot(LiveV2Snapshot(throughSeq, active, finals, gens))
            }
            "work" -> {
                val summary = if (payloadObj.has("summary") && !payloadObj.isNull("summary")) validText(payloadObj.optStringOrNull("summary")) ?: return null else null
                LiveV2ServerPayload.Work(
                    LiveV2WorkNotice(
                        jobId = validId(payloadObj.optStringOrNull("jobId")) ?: return null,
                        revision = optU32(payloadObj, "revision") ?: return null,
                        state = validId(payloadObj.optStringOrNull("state")) ?: return null,
                        targetRef = validId(payloadObj.optStringOrNull("targetRef")) ?: return null,
                        title = validText(payloadObj.optStringOrNull("title"))?.takeIf { it.isNotBlank() } ?: return null,
                        summary = summary,
                    ),
                )
            }
            "error", "closed" -> {
                val code = LiveV2ErrorCode.fromWire(payloadObj.optStringOrNull("code")) ?: return null
                val recoverable = payloadObj.opt("recoverable") as? Boolean ?: return null
                val retryAfterMs = optValidU32(payloadObj, "retryAfterMs") { return null }
                if (kind == "error") LiveV2ServerPayload.Error(code, recoverable, retryAfterMs)
                else LiveV2ServerPayload.Closed(code, recoverable, retryAfterMs)
            }
            else -> return null
        }
        return LiveV2ServerFrame(binding.sessionId, binding.epoch, seq, scopeRevision, payload)
    }

    fun encodeClientControl(binding: LiveV2Binding, control: LiveV2ClientControl, clientEventId: String): String? {
        if (!isValidLiveV2SocketId(binding.sessionId) || validId(binding.epoch) == null || validId(clientEventId) == null) return null
        val (kind, args) = when (control) {
            is LiveV2ClientControl.Interrupt -> "interrupt" to JSONObject().put("outputGeneration", validId(control.outputGeneration) ?: return null)
            LiveV2ClientControl.Stop -> "stop" to JSONObject()
            is LiveV2ClientControl.Resync -> if (control.afterSeq in 0L..MAX_U32) "resync" to JSONObject().put("afterSeq", control.afterSeq) else return null
            is LiveV2ClientControl.TypedInput -> {
                val trimmed = control.text.trim()
                if (trimmed.isEmpty() || !withinCodePoints(trimmed, LIVE_V2_MAX_TEXT)) return null
                "typed_input" to JSONObject().put("text", trimmed)
            }
            is LiveV2ClientControl.Decide -> "decide" to JSONObject().put("requestId", validId(control.requestId) ?: return null).put("approve", control.approve)
            is LiveV2ClientControl.CancelJob -> "cancel_job" to JSONObject().put("jobId", validId(control.jobId) ?: return null)
            is LiveV2ClientControl.Playback -> {
                if (control.heardMs !in 0L..MAX_U32) return null
                "playback" to JSONObject().put("outputGeneration", validId(control.outputGeneration) ?: return null).put("heardMs", control.heardMs)
            }
        }
        return JSONObject()
            .put("sessionId", binding.sessionId).put("epoch", binding.epoch).put("scopeRevision", binding.scopeRevision)
            .put("clientEventId", clientEventId).put("kind", kind).put("args", args)
            .toString().takeIf { fitsUtf8Bytes(it, LIVE_V2_CLIENT_MAX_BYTES) }
    }

    fun decodeBargeInResponse(raw: String): LiveV2BargeInResponse? {
        if (!fitsUtf8Bytes(raw, 16 * 1024)) return null
        return runCatching {
            val json = JSONObject(raw)
            LiveV2BargeInResponse(
                sessionId = json.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null,
                accepted = json.opt("accepted") as? Boolean ?: return null,
                cancelledTurnId = optStrictLong(json, "cancelledTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null,
                activeTurnId = optStrictLong(json, "activeTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null,
                state = validId(json.optStringOrNull("state")) ?: return null,
            )
        }.getOrNull()
    }

    fun decodeByokConfigSnapshot(raw: String): Result<LiveVoiceByokConfigSnapshot> {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        val json = runCatching { JSONObject(raw) }.getOrElse { return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false)) }
        if ((json.opt("consumerOauthProxyingAllowed") as? Boolean) != false) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, recoverable = false, detail = "Host violated consumer OAuth proxying invariant."))
        }
        val providersArr = json.optJSONArray("providers") ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val settingsObj = json.optJSONObject("settings") ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val providers = buildList(providersArr.length()) {
            for (i in 0 until providersArr.length()) {
                val pObj = providersArr.optJSONObject(i) ?: continue
                val provider = LiveVoiceByokProvider.fromWireSlug(pObj.optStringOrNull("provider")) ?: continue
                add(
                    LiveVoiceProviderStatus(
                        provider = provider,
                        label = pObj.optStringOrNull("label")?.ifBlank { null } ?: provider.displayName,
                        hasStoredKey = pObj.optBoolean("hasStoredKey", false),
                        keySource = LiveVoiceKeySource.fromWire(pObj.optStringOrNull("keySource")),
                        ready = pObj.optBoolean("ready", false),
                        supportsRealtime = pObj.optBoolean("supportsRealtime", false),
                        supportsStt = pObj.optBoolean("supportsStt", false),
                        supportsTts = pObj.optBoolean("supportsTts", false),
                        defaultVoice = pObj.optStringOrNull("defaultVoice").orEmpty(),
                        voices = decodeVoicesArray(pObj.optJSONArray("voices")),
                        reason = pObj.optStringOrNull("reason")?.ifBlank { null },
                    ),
                )
            }
        }
        val settings = LiveVoiceByokSettings(
            hearingProvider = LiveVoiceHearingProvider.fromWire(settingsObj.optStringOrNull("hearingProvider")),
            speakingProvider = LiveVoiceSpeakingProvider.fromWire(settingsObj.optStringOrNull("speakingProvider")),
            voices = readStringMap(settingsObj.optJSONObject("voices")),
            models = readStringMap(settingsObj.optJSONObject("models")),
        )
        return Result.success(LiveVoiceByokConfigSnapshot(false, providers, settings))
    }

    fun encodeByokSettings(settings: LiveVoiceByokSettings): String = JSONObject()
        .put("hearingProvider", settings.hearingProvider.wireValue)
        .put("speakingProvider", settings.speakingProvider.wireValue)
        .put("voices", JSONObject().apply { settings.voices.forEach { (k, v) -> put(k, v) } })
        .put("models", JSONObject().apply { settings.models.forEach { (k, v) -> put(k, v) } })
        .toString()

    fun decodeVoiceOptions(raw: String): List<LiveVoiceVoiceOption> =
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) emptyList()
        else runCatching { decodeVoicesArray(JSONArray(raw)) }.getOrDefault(emptyList())

    private fun readStringMap(obj: JSONObject?): Map<String, String> = buildMap {
        if (obj == null) return@buildMap
        val iter = obj.keys()
        while (iter.hasNext()) {
            val k = iter.next()
            obj.optStringOrNull(k)?.trim()?.takeIf { it.isNotEmpty() }?.let { put(k, it) }
        }
    }
}

/**
 * Wire client for GOAT 2 Live Voice v2 HTTP + WebSocket endpoints and BYOK vault endpoints.
 */
class LiveVoiceV2WireClient(
    private val http: LiveVoiceHttpTransport,
    private val webSocket: LiveVoiceWebSocketTransport,
    private val eventIdGenerator: () -> String = { UUID.randomUUID().toString() },
    private val voiceAdapter: RustWave2LiveVoiceAdapter = RustWave2LiveVoiceAdapter.create(),
) {
    private fun boundedBodyString(body: ByteArray, maxBytes: Int = LIVE_V2_SERVER_MAX_BYTES): String? =
        if (body.size <= maxBytes) body.toString(Charsets.UTF_8) else null

    private fun httpError(response: LiveVoiceHttpResponse): LiveVoiceV2Error =
        classifyLiveVoiceHttpError(response.status, boundedBodyString(response.body, 16 * 1024).orEmpty())

    private suspend fun <T> requestAndDecode(
        method: String,
        path: String,
        contentType: String? = null,
        body: ByteArray? = null,
        maxBytes: Int = LIVE_V2_SERVER_MAX_BYTES,
        decode: (String) -> Result<T>,
    ): Result<T> {
        val response = runHttp(method, path, contentType, body).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) return Result.failure(httpError(response))
        val bodyText = boundedBodyString(response.body, maxBytes)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return decode(bodyText)
    }

    private fun byokPath(kind: String, provider: LiveVoiceByokProvider? = null): String {
        val req = JSONObject().put("kind", kind).apply { provider?.let { put("provider", it.wireSlug) } }
        val env = JSONObject(voiceAdapter.buildByokRequestJson(req.toString()).payloadJson)
        return env.getJSONObject("request").getString("path")
    }

    suspend fun fetchCapabilities(): Result<LiveV2Capabilities> = requestAndDecode("GET", LIVE_V2_CAPABILITIES_PATH) { text ->
        LiveVoiceV2Codec.decodeCapabilities(text)?.let { Result.success(it) }
            ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
    }

    suspend fun startSession(request: LiveV2StartRequest): Result<LiveV2StartedSession> {
        val body = LiveVoiceV2Codec.encodeStartRequest(request)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        return requestAndDecode("POST", LIVE_V2_SESSIONS_PATH, "application/json", body.toByteArray(Charsets.UTF_8)) { text ->
            LiveVoiceV2Codec.decodeStartedSession(text)?.let { Result.success(it) }
                ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
    }

    suspend fun openSessionSocket(sessionId: String): Result<LiveVoiceWebSocketConnection> {
        if (!isValidLiveV2SocketId(sessionId)) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false, detail = "Invalid Live Voice session identifier."))
        }
        return try {
            Result.success(webSocket.connect("$LIVE_V2_WS_PATH_PREFIX$sessionId"))
        } catch (c: kotlinx.coroutines.CancellationException) {
            throw c
        } catch (err: LiveVoiceV2Error) {
            Result.failure(err)
        } catch (t: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true, detail = t.message?.take(160) ?: "Failed to open Live Voice WebSocket."))
        }
    }

    suspend fun sendControl(
        connection: LiveVoiceWebSocketConnection,
        binding: LiveV2Binding,
        control: LiveV2ClientControl,
    ): Result<String> {
        val eventId = eventIdGenerator()
        val encoded = LiveVoiceV2Codec.encodeClientControl(binding, control, eventId)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        return try {
            if (connection.sendText(encoded)) Result.success(eventId)
            else Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        }
    }

    suspend fun sendAudioChunk(connection: LiveVoiceWebSocketConnection, pcm16Bytes: ByteArray): Result<Unit> {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0 || pcm16Bytes.size > LIVE_V2_PCM_CHUNK_MAX_BYTES) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        }
        return try {
            if (connection.sendAudio(pcm16Bytes)) Result.success(Unit)
            else Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        }
    }

    suspend fun bargeIn(
        sessionId: String,
        request: LiveV2BargeInRequest = LiveV2BargeInRequest(),
    ): Result<LiveV2BargeInResponse> {
        if (!isValidLiveV2SocketId(sessionId)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val payload = JSONObject().apply {
            request.expectedTurnId?.let { put("expectedTurnId", it) }
            request.reason?.let { put("reason", it) }
        }.toString().toByteArray(Charsets.UTF_8)
        return requestAndDecode("POST", "$LIVE_V1_SESSIONS_PATH/$sessionId/barge-in", "application/json", payload, 16 * 1024) { text ->
            LiveVoiceV2Codec.decodeBargeInResponse(text)?.let { Result.success(it) }
                ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
    }

    suspend fun stopSession(sessionId: String): Result<Unit> {
        if (!isValidLiveV2SocketId(sessionId)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val response = runHttp("POST", "$LIVE_V1_SESSIONS_PATH/$sessionId/stop", "application/json", ByteArray(0)).getOrElse { return Result.failure(it) }
        return if (response.status in 200..299) Result.success(Unit) else Result.failure(httpError(response))
    }

    suspend fun fetchByokProviders(): Result<LiveVoiceByokConfigSnapshot> =
        requestAndDecode("GET", byokPath("providers"), decode = LiveVoiceV2Codec::decodeByokConfigSnapshot)

    suspend fun saveByokProviderKey(
        provider: LiveVoiceByokProvider,
        secret: LiveVoiceByokSecret,
    ): Result<LiveVoiceByokConfigSnapshot> {
        if (secret.isCleared()) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val payloadBytes = secret.useRaw { raw -> JSONObject().put("apiKey", raw).toString().toByteArray(Charsets.UTF_8) }
        val response = try {
            runHttp("PUT", "$LIVE_BYOK_PROVIDERS_PATH/${provider.wireSlug}/key", "application/json", payloadBytes)
        } finally {
            payloadBytes.fill(0)
        }.getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) return Result.failure(httpError(response))
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyText)
    }

    suspend fun removeByokProviderKey(provider: LiveVoiceByokProvider): Result<LiveVoiceByokConfigSnapshot> =
        requestAndDecode("DELETE", byokPath("key_delete", provider), decode = LiveVoiceV2Codec::decodeByokConfigSnapshot)

    suspend fun updateByokSettings(settings: LiveVoiceByokSettings): Result<LiveVoiceByokConfigSnapshot> =
        requestAndDecode(
            "PUT",
            LIVE_BYOK_SETTINGS_PATH,
            "application/json",
            LiveVoiceV2Codec.encodeByokSettings(settings).toByteArray(Charsets.UTF_8),
            decode = LiveVoiceV2Codec::decodeByokConfigSnapshot,
        )

    suspend fun fetchByokVoices(provider: LiveVoiceByokProvider): Result<List<LiveVoiceVoiceOption>> =
        requestAndDecode("GET", byokPath("voices", provider)) { text ->
            Result.success(LiveVoiceV2Codec.decodeVoiceOptions(text))
        }

    private suspend fun runHttp(
        method: String,
        path: String,
        contentType: String? = null,
        body: ByteArray? = null,
    ): Result<LiveVoiceHttpResponse> = try {
        Result.success(http.request(method, path, contentType, body))
    } catch (_: Throwable) {
        Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, recoverable = true))
    }
}
