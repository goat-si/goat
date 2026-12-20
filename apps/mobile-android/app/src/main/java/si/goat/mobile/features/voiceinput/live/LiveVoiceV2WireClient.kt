package si.goat.mobile.features.voiceinput.live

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

    private fun decodeFeatures(obj: JSONObject): LiveV2Features? {
        val canType = obj.opt("canType") as? Boolean ?: return null
        val canSaveSummary = obj.opt("canSaveSummary") as? Boolean ?: return null
        val playbackFeedback = obj.opt("playbackFeedback") as? Boolean ?: return null
        val scopesArr = obj.optJSONArray("workScopes") ?: return null
        val obsArr = obj.optJSONArray("observations") ?: return null
        if (scopesArr.length() > LIVE_V2_MAX_CARDS || obsArr.length() > LIVE_V2_MAX_CARDS) return null

        val scopes = ArrayList<LiveV2Scope>(scopesArr.length())
        for (i in 0 until scopesArr.length()) {
            scopes += LiveV2Scope.fromWire(scopesArr.optStringOrNull(i)) ?: return null
        }
        val observations = ArrayList<LiveV2Observation>(obsArr.length())
        for (i in 0 until obsArr.length()) {
            observations += LiveV2Observation.fromWire(obsArr.optStringOrNull(i)) ?: return null
        }
        return LiveV2Features(
            canType = canType,
            canSaveSummary = canSaveSummary,
            workScopes = scopes,
            playbackFeedback = playbackFeedback,
            observations = observations,
        )
    }

    fun decodeCapabilities(raw: String): LiveV2Capabilities? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = try {
            JSONObject(raw)
        } catch (_: JSONException) {
            return null
        }
        val features = decodeFeatures(json) ?: return null
        val transportsArr = json.optJSONArray("transports") ?: return null
        val providersArr = json.optJSONArray("providers") ?: return null
        if (transportsArr.length() > LIVE_V2_MAX_CARDS || providersArr.length() > LIVE_V2_MAX_CARDS) return null

        val transports = ArrayList<LiveV2Transport>(transportsArr.length())
        for (i in 0 until transportsArr.length()) {
            transports += LiveV2Transport.fromWire(transportsArr.optStringOrNull(i)) ?: return null
        }
        val providers = ArrayList<LiveV2Provider>(providersArr.length())
        for (i in 0 until providersArr.length()) {
            providers += LiveV2Provider.fromWire(providersArr.optStringOrNull(i)) ?: return null
        }
        val unavailable = if (json.has("unavailableReason") && !json.isNull("unavailableReason")) {
            LiveV2ErrorCode.fromWire(json.optStringOrNull("unavailableReason")) ?: return null
        } else {
            null
        }
        return LiveV2Capabilities(
            features = features,
            transports = transports,
            providers = providers,
            unavailableReason = unavailable,
        )
    }

    fun encodeStartRequest(request: LiveV2StartRequest): String? {
        val targetRef = validId(request.targetRef) ?: return null
        val mediaJson = JSONObject()
        when (val media = request.media) {
            is LiveV2Offer.CodexWebrtc -> {
                if (media.offer.isBlank() || !withinCodePoints(media.offer, LIVE_V2_MAX_SDP)) return null
                mediaJson.put("kind", LiveV2Transport.CODEX_WEBRTC.wireValue)
                mediaJson.put("offer", media.offer)
            }
            is LiveV2Offer.OpenaiWebrtc -> {
                if (media.offer.isBlank() || !withinCodePoints(media.offer, LIVE_V2_MAX_SDP)) return null
                mediaJson.put("kind", LiveV2Transport.OPENAI_WEBRTC.wireValue)
                mediaJson.put("offer", media.offer)
            }
            is LiveV2Offer.GeminiPcm -> {
                if (media.sampleRateHz <= 0) return null
                mediaJson.put("kind", LiveV2Transport.GEMINI_PCM.wireValue)
                mediaJson.put("format", media.format.wireValue)
                mediaJson.put("sampleRateHz", media.sampleRateHz)
            }
            is LiveV2Offer.LocalStt -> {
                if (media.sampleRateHz <= 0) return null
                mediaJson.put("kind", LiveV2Transport.LOCAL_STT.wireValue)
                mediaJson.put("format", media.format.wireValue)
                mediaJson.put("sampleRateHz", media.sampleRateHz)
            }
        }
        val root = JSONObject()
            .put("targetRef", targetRef)
            .put("media", mediaJson)
        request.model?.let { model ->
            val valid = validId(model) ?: return null
            root.put("model", valid)
        }
        request.voice?.let { voice ->
            val valid = validId(voice) ?: return null
            root.put("voice", valid)
        }
        request.locale?.let { locale ->
            val valid = validId(locale) ?: return null
            root.put("locale", valid)
        }
        val encoded = root.toString()
        return encoded.takeIf { fitsUtf8Bytes(it, LIVE_V2_SERVER_MAX_BYTES) }
    }

    fun decodeStartedSession(raw: String): LiveV2StartedSession? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = try {
            JSONObject(raw)
        } catch (_: JSONException) {
            return null
        }
        val sessionId = json.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null
        val epoch = validId(json.optStringOrNull("epoch")) ?: return null
        val scopeRevision = optU32(json, "scopeRevision") ?: return null
        val acceptedJson = json.optJSONObject("acceptedFeatures") ?: return null
        val acceptedFeatures = decodeFeatures(acceptedJson) ?: return null
        val expiresAt = optStrictLong(json, "expiresAt") ?: return null
        if (expiresAt <= 0L || expiresAt > MAX_SAFE_WIRE_INT) return null

        val mediaJson = json.optJSONObject("media") ?: return null
        val media = when (mediaJson.optStringOrNull("kind")) {
            LiveV2Transport.CODEX_WEBRTC.wireValue -> {
                val answer = mediaJson.optStringOrNull("answer").orEmpty()
                if (answer.isBlank() || !withinCodePoints(answer, LIVE_V2_MAX_SDP)) return null
                LiveV2Media.CodexWebrtc(answer)
            }
            LiveV2Transport.OPENAI_WEBRTC.wireValue -> {
                val answer = mediaJson.optStringOrNull("answer").orEmpty()
                if (answer.isBlank() || !withinCodePoints(answer, LIVE_V2_MAX_SDP)) return null
                LiveV2Media.OpenaiWebrtc(answer)
            }
            LiveV2Transport.GEMINI_PCM.wireValue -> {
                val fmt = LiveV2AudioFormat.fromWire(mediaJson.optStringOrNull("format")) ?: return null
                val hz = optStrictInt(mediaJson, "sampleRateHz") ?: return null
                if (hz <= 0) return null
                LiveV2Media.GeminiPcm(fmt, hz)
            }
            LiveV2Transport.LOCAL_STT.wireValue -> {
                val fmt = LiveV2AudioFormat.fromWire(mediaJson.optStringOrNull("format")) ?: return null
                val hz = optStrictInt(mediaJson, "sampleRateHz") ?: return null
                if (hz <= 0) return null
                LiveV2Media.LocalStt(fmt, hz)
            }
            else -> return null
        }

        return LiveV2StartedSession(
            sessionId = sessionId,
            epoch = epoch,
            scopeRevision = scopeRevision,
            acceptedFeatures = acceptedFeatures,
            media = media,
            expiresAt = expiresAt,
        )
    }

    private fun decodeCaption(obj: JSONObject, requireText: Boolean): LiveV2Caption? {
        val turnId = validId(obj.optStringOrNull("turnId")) ?: return null
        val segmentId = validId(obj.optStringOrNull("segmentId")) ?: return null
        val utteranceId = validId(obj.optStringOrNull("utteranceId")) ?: return null
        val role = LiveV2Role.fromWire(obj.optStringOrNull("role")) ?: return null
        val op = LiveV2CaptionOp.fromWire(obj.optStringOrNull("op")) ?: return null
        val rev = optU32(obj, "rev") ?: return null

        // Contract invariants (crates/goat2-contracts/src/live_voice_v2.rs validate_payload)
        if (op == LiveV2CaptionOp.INTERRUPT && role != LiveV2Role.ASSISTANT) return null
        val hasText = obj.has("text") && !obj.isNull("text")
        val text = if (hasText) {
            val rawText = obj.optStringOrNull("text") ?: return null
            validText(rawText) ?: return null
        } else {
            null
        }
        if ((requireText || op == LiveV2CaptionOp.APPEND || op == LiveV2CaptionOp.REPLACE) && text == null) {
            return null
        }

        val outputGeneration = if (obj.has("outputGeneration") && !obj.isNull("outputGeneration")) {
            validId(obj.optStringOrNull("outputGeneration")) ?: return null
        } else {
            null
        }
        val reason = if (obj.has("reason") && !obj.isNull("reason")) {
            validId(obj.optStringOrNull("reason")) ?: return null
        } else {
            null
        }
        val heardMs = if (obj.has("heardMs") && !obj.isNull("heardMs")) {
            optU32(obj, "heardMs") ?: return null
        } else {
            null
        }
        val heardChars = if (obj.has("heardChars") && !obj.isNull("heardChars")) {
            optU32(obj, "heardChars") ?: return null
        } else {
            null
        }
        val clientEventId = if (obj.has("clientEventId") && !obj.isNull("clientEventId")) {
            validId(obj.optStringOrNull("clientEventId")) ?: return null
        } else {
            null
        }

        return LiveV2Caption(
            turnId = turnId,
            segmentId = segmentId,
            utteranceId = utteranceId,
            role = role,
            op = op,
            rev = rev,
            text = text,
            outputGeneration = outputGeneration,
            reason = reason,
            heardMs = heardMs,
            heardChars = heardChars,
            clientEventId = clientEventId,
        )
    }

    private fun decodeSnapshotSegments(arr: JSONArray?): List<LiveV2SnapshotSegment>? {
        if (arr == null || arr.length() > LIVE_V2_MAX_CARDS) return null
        val list = ArrayList<LiveV2SnapshotSegment>(arr.length())
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: return null
            val firstSeq = optU32(item, "firstSeq") ?: return null
            val capObj = item.optJSONObject("caption") ?: return null
            val cap = decodeCaption(capObj, requireText = true) ?: return null
            list += LiveV2SnapshotSegment(firstSeq = firstSeq, caption = cap)
        }
        return list
    }

    fun decodeServerFrame(raw: String, binding: LiveV2Binding): LiveV2ServerFrame? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val json = try {
            JSONObject(raw)
        } catch (_: JSONException) {
            return null
        }
        if (optStrictInt(json, "v") != 2) return null
        if (json.optStringOrNull("sessionId") != binding.sessionId) return null
        if (json.optStringOrNull("epoch") != binding.epoch) return null
        val seq = optU32(json, "seq") ?: return null
        val scopeRevision = optU32(json, "scopeRevision") ?: return null
        val payloadObj = json.optJSONObject("payload") ?: return null

        val payload: LiveV2ServerPayload = when (payloadObj.optStringOrNull("kind")) {
            "caption" -> {
                val caption = decodeCaption(payloadObj, requireText = false) ?: return null
                LiveV2ServerPayload.Caption(caption)
            }
            "phase" -> {
                val turnId = validId(payloadObj.optStringOrNull("turnId")) ?: return null
                val input = LiveV2InputPhase.fromWire(payloadObj.optStringOrNull("input")) ?: return null
                val output = LiveV2OutputPhase.fromWire(payloadObj.optStringOrNull("output")) ?: return null
                val outputGen = if (payloadObj.has("outputGeneration") && !payloadObj.isNull("outputGeneration")) {
                    validId(payloadObj.optStringOrNull("outputGeneration")) ?: return null
                } else {
                    null
                }
                val reason = if (payloadObj.has("reason") && !payloadObj.isNull("reason")) {
                    validId(payloadObj.optStringOrNull("reason")) ?: return null
                } else {
                    null
                }
                LiveV2ServerPayload.Phase(LiveV2Phase(turnId, input, output, outputGen, reason))
            }
            "snapshot" -> {
                val throughSeq = optU32(payloadObj, "throughSeq") ?: return null
                val active = decodeSnapshotSegments(payloadObj.optJSONArray("activeSegments")) ?: return null
                val finals = decodeSnapshotSegments(payloadObj.optJSONArray("recentFinals")) ?: return null
                val gensArr = payloadObj.optJSONArray("generations") ?: return null
                if (gensArr.length() > LIVE_V2_MAX_CARDS) return null
                val gens = ArrayList<LiveV2GenerationState>(gensArr.length())
                for (i in 0 until gensArr.length()) {
                    val g = gensArr.optJSONObject(i) ?: return null
                    val turnId = validId(g.optStringOrNull("turnId")) ?: return null
                    val outGen = validId(g.optStringOrNull("outputGeneration")) ?: return null
                    val cut = g.opt("cut") as? Boolean ?: return null
                    gens += LiveV2GenerationState(turnId, outGen, cut)
                }
                LiveV2ServerPayload.Snapshot(LiveV2Snapshot(throughSeq, active, finals, gens))
            }
            "work" -> {
                val jobId = validId(payloadObj.optStringOrNull("jobId")) ?: return null
                val revision = optU32(payloadObj, "revision") ?: return null
                val state = validId(payloadObj.optStringOrNull("state")) ?: return null
                val targetRef = validId(payloadObj.optStringOrNull("targetRef")) ?: return null
                val title = validText(payloadObj.optStringOrNull("title"))?.takeIf { it.isNotBlank() } ?: return null
                val summary = if (payloadObj.has("summary") && !payloadObj.isNull("summary")) {
                    validText(payloadObj.optStringOrNull("summary")) ?: return null
                } else {
                    null
                }
                LiveV2ServerPayload.Work(LiveV2WorkNotice(jobId, revision, state, targetRef, title, summary))
            }
            "error", "closed" -> {
                val code = LiveV2ErrorCode.fromWire(payloadObj.optStringOrNull("code")) ?: return null
                val recoverable = payloadObj.opt("recoverable") as? Boolean ?: return null
                val retryAfterMs = if (payloadObj.has("retryAfterMs") && !payloadObj.isNull("retryAfterMs")) {
                    optU32(payloadObj, "retryAfterMs") ?: return null
                } else {
                    null
                }
                if (payloadObj.optStringOrNull("kind") == "error") {
                    LiveV2ServerPayload.Error(code, recoverable, retryAfterMs)
                } else {
                    LiveV2ServerPayload.Closed(code, recoverable, retryAfterMs)
                }
            }
            else -> return null
        }

        return LiveV2ServerFrame(
            sessionId = binding.sessionId,
            epoch = binding.epoch,
            seq = seq,
            scopeRevision = scopeRevision,
            payload = payload,
        )
    }

    fun encodeClientControl(
        binding: LiveV2Binding,
        control: LiveV2ClientControl,
        clientEventId: String,
    ): String? {
        if (!isValidLiveV2SocketId(binding.sessionId)) return null
        if (validId(binding.epoch) == null || validId(clientEventId) == null) return null
        val (kind, args) = when (control) {
            is LiveV2ClientControl.Interrupt -> {
                val gen = validId(control.outputGeneration) ?: return null
                "interrupt" to JSONObject().put("outputGeneration", gen)
            }
            LiveV2ClientControl.Stop -> "stop" to JSONObject()
            is LiveV2ClientControl.Resync -> {
                if (control.afterSeq !in 0L..MAX_U32) return null
                "resync" to JSONObject().put("afterSeq", control.afterSeq)
            }
            is LiveV2ClientControl.TypedInput -> {
                val trimmed = control.text.trim()
                if (trimmed.isEmpty() || !withinCodePoints(trimmed, LIVE_V2_MAX_TEXT)) return null
                "typed_input" to JSONObject().put("text", trimmed)
            }
            is LiveV2ClientControl.Decide -> {
                val reqId = validId(control.requestId) ?: return null
                "decide" to JSONObject().put("requestId", reqId).put("approve", control.approve)
            }
            is LiveV2ClientControl.CancelJob -> {
                val jobId = validId(control.jobId) ?: return null
                "cancel_job" to JSONObject().put("jobId", jobId)
            }
            is LiveV2ClientControl.Playback -> {
                val gen = validId(control.outputGeneration) ?: return null
                if (control.heardMs !in 0L..MAX_U32) return null
                "playback" to JSONObject().put("outputGeneration", gen).put("heardMs", control.heardMs)
            }
        }
        val frame = JSONObject()
            .put("sessionId", binding.sessionId)
            .put("epoch", binding.epoch)
            .put("scopeRevision", binding.scopeRevision)
            .put("clientEventId", clientEventId)
            .put("kind", kind)
            .put("args", args)
            .toString()
        return frame.takeIf { fitsUtf8Bytes(it, LIVE_V2_CLIENT_MAX_BYTES) }
    }

    fun decodeBargeInResponse(raw: String): LiveV2BargeInResponse? {
        if (!fitsUtf8Bytes(raw, 16 * 1024)) return null
        return try {
            val json = JSONObject(raw)
            val sessionId = json.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null
            val accepted = json.opt("accepted") as? Boolean ?: return null
            val cancelledTurnId = optStrictLong(json, "cancelledTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null
            val activeTurnId = optStrictLong(json, "activeTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null
            val state = validId(json.optStringOrNull("state")) ?: return null
            LiveV2BargeInResponse(
                sessionId = sessionId,
                accepted = accepted,
                cancelledTurnId = cancelledTurnId,
                activeTurnId = activeTurnId,
                state = state,
            )
        } catch (_: JSONException) {
            null
        }
    }

    /**
     * Decodes `/api/speech/live/providers` & key mutation responses while strictly enforcing the
     * host structural invariant `consumerOauthProxyingAllowed == false`.
     */
    fun decodeByokConfigSnapshot(raw: String): Result<LiveVoiceByokConfigSnapshot> {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        }
        val json = try {
            JSONObject(raw)
        } catch (_: JSONException) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
        val oauthAllowed = json.opt("consumerOauthProxyingAllowed") as? Boolean
        if (oauthAllowed != false) {
            return Result.failure(
                LiveVoiceV2Error(
                    code = LiveV2ErrorCode.NOT_ALLOWED,
                    recoverable = false,
                    detail = "Host violated consumer OAuth proxying invariant.",
                ),
            )
        }
        val providersArr = json.optJSONArray("providers")
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val settingsObj = json.optJSONObject("settings")
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))

        val providers = ArrayList<LiveVoiceProviderStatus>(providersArr.length())
        for (i in 0 until providersArr.length()) {
            val pObj = providersArr.optJSONObject(i) ?: continue
            val provider = LiveVoiceByokProvider.fromWireSlug(pObj.optStringOrNull("provider")) ?: continue
            val voicesArr = pObj.optJSONArray("voices")
            val voices = buildList {
                if (voicesArr != null) {
                    for (v in 0 until voicesArr.length()) {
                        val vo = voicesArr.optJSONObject(v) ?: continue
                        val id = vo.optStringOrNull("id")?.trim().orEmpty()
                        val name = vo.optStringOrNull("name")?.trim().orEmpty()
                        if (id.isNotEmpty() && name.isNotEmpty()) {
                            add(LiveVoiceVoiceOption(id, name, vo.optStringOrNull("category")?.ifBlank { null }))
                        }
                    }
                }
            }
            providers += LiveVoiceProviderStatus(
                provider = provider,
                label = pObj.optStringOrNull("label")?.ifBlank { null } ?: provider.displayName,
                hasStoredKey = pObj.optBoolean("hasStoredKey", false),
                keySource = LiveVoiceKeySource.fromWire(pObj.optStringOrNull("keySource")),
                ready = pObj.optBoolean("ready", false),
                supportsRealtime = pObj.optBoolean("supportsRealtime", false),
                supportsStt = pObj.optBoolean("supportsStt", false),
                supportsTts = pObj.optBoolean("supportsTts", false),
                defaultVoice = pObj.optStringOrNull("defaultVoice").orEmpty(),
                voices = voices,
                reason = pObj.optStringOrNull("reason")?.ifBlank { null },
            )
        }

        val settings = LiveVoiceByokSettings(
            hearingProvider = LiveVoiceHearingProvider.fromWire(settingsObj.optStringOrNull("hearingProvider")),
            speakingProvider = LiveVoiceSpeakingProvider.fromWire(settingsObj.optStringOrNull("speakingProvider")),
            voices = readStringMap(settingsObj.optJSONObject("voices")),
            models = readStringMap(settingsObj.optJSONObject("models")),
        )
        return Result.success(
            LiveVoiceByokConfigSnapshot(
                consumerOauthProxyingAllowed = false,
                providers = providers,
                settings = settings,
            ),
        )
    }

    fun encodeByokSettings(settings: LiveVoiceByokSettings): String {
        val voicesObj = JSONObject()
        settings.voices.forEach { (k, v) -> voicesObj.put(k, v) }
        val modelsObj = JSONObject()
        settings.models.forEach { (k, v) -> modelsObj.put(k, v) }
        return JSONObject()
            .put("hearingProvider", settings.hearingProvider.wireValue)
            .put("speakingProvider", settings.speakingProvider.wireValue)
            .put("voices", voicesObj)
            .put("models", modelsObj)
            .toString()
    }

    fun decodeVoiceOptions(raw: String): List<LiveVoiceVoiceOption> {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return emptyList()
        val arr = try {
            JSONArray(raw)
        } catch (_: JSONException) {
            return emptyList()
        }
        return buildList {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optStringOrNull("id")?.trim().orEmpty()
                val name = obj.optStringOrNull("name")?.trim().orEmpty()
                if (id.isNotEmpty() && name.isNotEmpty()) {
                    add(LiveVoiceVoiceOption(id, name, obj.optStringOrNull("category")?.ifBlank { null }))
                }
            }
        }
    }

    private fun readStringMap(obj: JSONObject?): Map<String, String> {
        if (obj == null) return emptyMap()
        val out = linkedMapOf<String, String>()
        val iter = obj.keys()
        while (iter.hasNext()) {
            val k = iter.next()
            val v = obj.optStringOrNull(k)?.trim().orEmpty()
            if (v.isNotEmpty()) out[k] = v
        }
        return out
    }
}

/**
 * Wire client for GOAT 2 Live Voice v2 HTTP + WebSocket endpoints and BYOK vault endpoints.
 */
class LiveVoiceV2WireClient(
    private val http: LiveVoiceHttpTransport,
    private val webSocket: LiveVoiceWebSocketTransport,
    private val eventIdGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    private fun boundedBodyString(body: ByteArray, maxBytes: Int = LIVE_V2_SERVER_MAX_BYTES): String? =
        if (body.size <= maxBytes) body.toString(Charsets.UTF_8) else null

    private fun httpError(response: LiveVoiceHttpResponse): LiveVoiceV2Error {
        val bodyText = boundedBodyString(response.body, 16 * 1024).orEmpty()
        return classifyLiveVoiceHttpError(response.status, bodyText)
    }

    suspend fun fetchCapabilities(): Result<LiveV2Capabilities> {
        val response = runHttp("GET", LIVE_V2_CAPABILITIES_PATH).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        val caps = LiveVoiceV2Codec.decodeCapabilities(bodyText)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        return Result.success(caps)
    }

    suspend fun startSession(request: LiveV2StartRequest): Result<LiveV2StartedSession> {
        val body = LiveVoiceV2Codec.encodeStartRequest(request)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        val response = runHttp("POST", LIVE_V2_SESSIONS_PATH, "application/json", body.toByteArray(Charsets.UTF_8))
            .getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        val started = LiveVoiceV2Codec.decodeStartedSession(bodyText)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        return Result.success(started)
    }

    suspend fun openSessionSocket(sessionId: String): Result<LiveVoiceWebSocketConnection> {
        if (!isValidLiveV2SocketId(sessionId)) {
            return Result.failure(
                LiveVoiceV2Error(
                    code = LiveV2ErrorCode.INVALID_FRAME,
                    recoverable = false,
                    detail = "Invalid Live Voice session identifier.",
                ),
            )
        }
        val path = "$LIVE_V2_WS_PATH_PREFIX$sessionId"
        return try {
            Result.success(webSocket.connect(path))
        } catch (t: Throwable) {
            Result.failure(
                LiveVoiceV2Error(
                    code = LiveV2ErrorCode.DISCONNECTED,
                    recoverable = true,
                    detail = t.message?.take(160) ?: "Failed to open Live Voice WebSocket.",
                ),
            )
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
            if (connection.sendText(encoded)) {
                Result.success(eventId)
            } else {
                Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
            }
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        }
    }

    suspend fun sendAudioChunk(
        connection: LiveVoiceWebSocketConnection,
        pcm16Bytes: ByteArray,
    ): Result<Unit> {
        if (pcm16Bytes.isEmpty() || pcm16Bytes.size % 2 != 0 || pcm16Bytes.size > LIVE_V2_PCM_CHUNK_MAX_BYTES) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        }
        return try {
            if (connection.sendAudio(pcm16Bytes)) {
                Result.success(Unit)
            } else {
                Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
            }
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, recoverable = true))
        }
    }

    /**
     * Legacy Live v1 HTTP barge-in (`POST /api/speech/live/sessions/{session_id}/barge-in`).
     * Live v2 sessions use WebSocket [LiveV2ClientControl.Interrupt] instead.
     */
    suspend fun bargeIn(
        sessionId: String,
        request: LiveV2BargeInRequest = LiveV2BargeInRequest(),
    ): Result<LiveV2BargeInResponse> {
        if (!isValidLiveV2SocketId(sessionId)) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
        val payload = JSONObject().apply {
            request.expectedTurnId?.let { put("expectedTurnId", it) }
            request.reason?.let { put("reason", it) }
        }.toString().toByteArray(Charsets.UTF_8)
        val path = "$LIVE_V1_SESSIONS_PATH/$sessionId/barge-in"
        val response = runHttp("POST", path, "application/json", payload).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body, 16 * 1024)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        val decoded = LiveVoiceV2Codec.decodeBargeInResponse(bodyText)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        return Result.success(decoded)
    }

    /**
     * Legacy Live v1 HTTP stop (`POST /api/speech/live/sessions/{session_id}/stop`).
     * Live v2 sessions use WebSocket [LiveV2ClientControl.Stop] + socket close instead.
     */
    suspend fun stopSession(sessionId: String): Result<Unit> {
        if (!isValidLiveV2SocketId(sessionId)) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
        val path = "$LIVE_V1_SESSIONS_PATH/$sessionId/stop"
        val response = runHttp("POST", path, "application/json", ByteArray(0)).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        return Result.success(Unit)
    }

    suspend fun fetchByokProviders(): Result<LiveVoiceByokConfigSnapshot> {
        val response = runHttp("GET", LIVE_BYOK_PROVIDERS_PATH).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyText)
    }

    /**
     * Write-only key upload to the paired host's encrypted vault (`PUT /api/speech/live/providers/{provider}/key`).
     * Never logs or echoes the secret in exceptions or state.
     */
    suspend fun saveByokProviderKey(
        provider: LiveVoiceByokProvider,
        secret: LiveVoiceByokSecret,
    ): Result<LiveVoiceByokConfigSnapshot> {
        if (secret.isCleared()) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, recoverable = false))
        }
        val payloadBytes = secret.useRaw { raw ->
            JSONObject().put("apiKey", raw).toString().toByteArray(Charsets.UTF_8)
        }
        val response = try {
            runHttp(
                method = "PUT",
                path = "$LIVE_BYOK_PROVIDERS_PATH/${provider.wireSlug}/key",
                contentType = "application/json",
                body = payloadBytes,
            )
        } finally {
            payloadBytes.fill(0)
        }.getOrElse { return Result.failure(it) }

        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyText)
    }

    suspend fun removeByokProviderKey(provider: LiveVoiceByokProvider): Result<LiveVoiceByokConfigSnapshot> {
        val response = runHttp("DELETE", "$LIVE_BYOK_PROVIDERS_PATH/${provider.wireSlug}/key")
            .getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyText)
    }

    suspend fun updateByokSettings(settings: LiveVoiceByokSettings): Result<LiveVoiceByokConfigSnapshot> {
        val payload = LiveVoiceV2Codec.encodeByokSettings(settings).toByteArray(Charsets.UTF_8)
        val response = runHttp("PUT", LIVE_BYOK_SETTINGS_PATH, "application/json", payload)
            .getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyText)
    }

    suspend fun fetchByokVoices(provider: LiveVoiceByokProvider): Result<List<LiveVoiceVoiceOption>> {
        val response = runHttp("GET", "$LIVE_BYOK_PROVIDERS_PATH/${provider.wireSlug}/voices")
            .getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) {
            return Result.failure(httpError(response))
        }
        val bodyText = boundedBodyString(response.body)
            ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, recoverable = false))
        return Result.success(LiveVoiceV2Codec.decodeVoiceOptions(bodyText))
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
