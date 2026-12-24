package si.goat.mobile.features.voice.live

import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.Flow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWave19BinaryWsAndPushUniFfi
import si.goat.mobile.core.ffi.RustLiveVoiceV2TransportBinding

data class LiveVoiceHttpResponse(
    val status: Int,
    val body: ByteArray,
    val contentType: String? = null,
)

interface LiveVoiceHttpTransport {
    suspend fun request(method: String, path: String, contentType: String? = null, body: ByteArray? = null): LiveVoiceHttpResponse
}

sealed interface LiveVoiceWsFrame {
    data class Text(val payload: String) : LiveVoiceWsFrame
    data class BinaryAudio(val pcm16Bytes: ByteArray) : LiveVoiceWsFrame
    data class Closed(val code: Int, val reason: String) : LiveVoiceWsFrame
}

interface LiveVoiceWebSocketConnection {
    /** False when this connection cannot bring the host's work cards, so nothing may wait for an answer on one. */
    val showsWork: Boolean get() = true
    val incomingFrames: Flow<LiveVoiceWsFrame>
    suspend fun sendText(payload: String): Boolean
    suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean
    suspend fun close(code: Int = 1000, reason: String = "client_stop")
}

interface LiveVoiceWebSocketTransport {
    suspend fun connect(path: String): LiveVoiceWebSocketConnection
}

object LiveVoiceV2Codec {
    private fun validId(v: String?): String? = v?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_ID) }
    private fun validText(v: String?, max: Int = LIVE_V2_MAX_TEXT): String? = v?.takeIf { withinCodePoints(it, max) }
    private fun optLong(o: JSONObject, k: String): Long? =
        if (!o.has(k) || o.isNull(k)) null else when (val r = o.opt(k)) { is Int -> r.toLong(); is Long -> r; else -> null }
    private fun optInt(o: JSONObject, k: String): Int? = optLong(o, k)?.takeIf { it in Int.MIN_VALUE..Int.MAX_VALUE }?.toInt()
    private fun optU32(o: JSONObject, k: String): Long? = optLong(o, k)?.takeIf { it in 0L..MAX_U32 }
    private inline fun optValidId(o: JSONObject, k: String, bad: () -> Nothing): String? =
        if (!o.has(k) || o.isNull(k)) null else validId(o.optStringOrNull(k)) ?: bad()
    private inline fun optValidU32(o: JSONObject, k: String, bad: () -> Nothing): Long? =
        if (!o.has(k) || o.isNull(k)) null else optU32(o, k) ?: bad()

    private fun decodeVoices(arr: JSONArray?): List<LiveVoiceVoiceOption> = buildList {
        if (arr == null) return@buildList
        for (i in 0 until arr.length()) {
            val v = arr.optJSONObject(i) ?: continue
            val id = v.optStringOrNull("id")?.trim().orEmpty()
            val name = v.optStringOrNull("name")?.trim().orEmpty()
            if (id.isNotEmpty() && name.isNotEmpty()) add(LiveVoiceVoiceOption(id, name, v.optStringOrNull("category")?.ifBlank { null }))
        }
    }

    private fun decodeFeatures(o: JSONObject): LiveV2Features? {
        val canType = o.opt("canType") as? Boolean ?: return null
        val canSave = o.opt("canSaveSummary") as? Boolean ?: return null
        val playback = o.opt("playbackFeedback") as? Boolean ?: return null
        val scopesArr = o.optJSONArray("workScopes")?.takeIf { it.length() <= LIVE_V2_MAX_CARDS } ?: return null
        val obsArr = o.optJSONArray("observations")?.takeIf { it.length() <= LIVE_V2_MAX_CARDS } ?: return null
        val scopes = List(scopesArr.length()) { LiveV2Scope.fromWire(scopesArr.optStringOrNull(it)) ?: return null }
        val obs = List(obsArr.length()) { LiveV2Observation.fromWire(obsArr.optStringOrNull(it)) ?: return null }
        return LiveV2Features(canType, canSave, scopes, playback, obs)
    }

    fun decodeCapabilities(raw: String): LiveV2Capabilities? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val j = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val features = decodeFeatures(j) ?: return null
        val tArr = j.optJSONArray("transports")?.takeIf { it.length() <= LIVE_V2_MAX_CARDS } ?: return null
        val pArr = j.optJSONArray("providers")?.takeIf { it.length() <= LIVE_V2_MAX_CARDS } ?: return null
        val transports = List(tArr.length()) { LiveV2Transport.fromWire(tArr.optStringOrNull(it)) ?: return null }
        val providers = List(pArr.length()) { LiveV2Provider.fromWire(pArr.optStringOrNull(it)) ?: return null }
        val unavail = if (j.has("unavailableReason") && !j.isNull("unavailableReason")) LiveV2ErrorCode.fromWire(j.optStringOrNull("unavailableReason")) ?: return null else null
        return LiveV2Capabilities(features, transports, providers, unavail)
    }

    fun encodeStartRequest(request: LiveV2StartRequest): String? {
        val targetRef = validId(request.targetRef) ?: return null
        val media = when (val m = request.media) {
            is LiveV2Offer.CodexWebrtc -> m.offer.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }
                ?.let { JSONObject().put("kind", LiveV2Transport.CODEX_WEBRTC.wireValue).put("offer", it) } ?: return null
            is LiveV2Offer.OpenaiWebrtc -> m.offer.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }
                ?.let { JSONObject().put("kind", LiveV2Transport.OPENAI_WEBRTC.wireValue).put("offer", it) } ?: return null
            is LiveV2Offer.GeminiPcm -> if (m.sampleRateHz <= 0) return null else JSONObject().put("kind", LiveV2Transport.GEMINI_PCM.wireValue).put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
            is LiveV2Offer.XaiPcm -> if (m.sampleRateHz <= 0) return null else JSONObject().put("kind", LiveV2Transport.XAI_PCM.wireValue).put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
            is LiveV2Offer.LocalStt -> if (m.sampleRateHz <= 0) return null else JSONObject().put("kind", LiveV2Transport.LOCAL_STT.wireValue).put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
        }
        val root = JSONObject().put("targetRef", targetRef).put("media", media)
        request.model?.let { root.put("model", validId(it) ?: return null) }
        request.voice?.let { root.put("voice", validId(it) ?: return null) }
        request.locale?.let { root.put("locale", validId(it) ?: return null) }
        return root.toString().takeIf { fitsUtf8Bytes(it, LIVE_V2_SERVER_MAX_BYTES) }
    }

    fun decodeStartedSession(raw: String): LiveV2StartedSession? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val j = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val sid = j.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null
        val epoch = validId(j.optStringOrNull("epoch")) ?: return null
        val scopeRev = optU32(j, "scopeRevision") ?: return null
        val accepted = j.optJSONObject("acceptedFeatures")?.let(::decodeFeatures) ?: return null
        val expiresAt = optLong(j, "expiresAt")?.takeIf { it in 1L..MAX_SAFE_WIRE_INT } ?: return null
        val mj = j.optJSONObject("media") ?: return null
        fun pcm(): Pair<LiveV2AudioFormat, Int>? {
            val fmt = LiveV2AudioFormat.fromWire(mj.optStringOrNull("format")) ?: return null
            val hz = optInt(mj, "sampleRateHz")?.takeIf { it > 0 } ?: return null
            return fmt to hz
        }
        val media = when (mj.optStringOrNull("kind")) {
            LiveV2Transport.CODEX_WEBRTC.wireValue -> mj.optStringOrNull("answer")?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }?.let(LiveV2Media::CodexWebrtc) ?: return null
            LiveV2Transport.OPENAI_WEBRTC.wireValue -> mj.optStringOrNull("answer")?.takeIf { it.isNotBlank() && withinCodePoints(it, LIVE_V2_MAX_SDP) }?.let(LiveV2Media::OpenaiWebrtc) ?: return null
            LiveV2Transport.GEMINI_PCM.wireValue -> pcm()?.let { LiveV2Media.GeminiPcm(it.first, it.second) } ?: return null
            LiveV2Transport.XAI_PCM.wireValue -> pcm()?.let { LiveV2Media.XaiPcm(it.first, it.second) } ?: return null
            LiveV2Transport.LOCAL_STT.wireValue -> pcm()?.let { LiveV2Media.LocalStt(it.first, it.second) } ?: return null
            else -> return null
        }
        return LiveV2StartedSession(sid, epoch, scopeRev, accepted, media, expiresAt)
    }

    private fun decodeCaption(o: JSONObject, requireText: Boolean): LiveV2Caption? {
        val role = LiveV2Role.fromWire(o.optStringOrNull("role")) ?: return null
        val op = LiveV2CaptionOp.fromWire(o.optStringOrNull("op")) ?: return null
        if (op == LiveV2CaptionOp.INTERRUPT && role != LiveV2Role.ASSISTANT) return null
        val text = if (o.has("text") && !o.isNull("text")) validText(o.optStringOrNull("text")) ?: return null else null
        if ((requireText || op == LiveV2CaptionOp.APPEND || op == LiveV2CaptionOp.REPLACE) && text == null) return null
        return LiveV2Caption(
            turnId = validId(o.optStringOrNull("turnId")) ?: return null,
            segmentId = validId(o.optStringOrNull("segmentId")) ?: return null,
            utteranceId = validId(o.optStringOrNull("utteranceId")) ?: return null,
            role = role, op = op, rev = optU32(o, "rev") ?: return null, text = text,
            outputGeneration = optValidId(o, "outputGeneration") { return null },
            reason = optValidId(o, "reason") { return null },
            heardMs = optValidU32(o, "heardMs") { return null },
            heardChars = optValidU32(o, "heardChars") { return null },
            clientEventId = optValidId(o, "clientEventId") { return null },
        )
    }

    private fun decodeSegments(arr: JSONArray?): List<LiveV2SnapshotSegment>? =
        arr?.takeIf { it.length() <= LIVE_V2_MAX_CARDS }?.let { a ->
            List(a.length()) { i ->
                val o = a.optJSONObject(i) ?: return null
                LiveV2SnapshotSegment(optU32(o, "firstSeq") ?: return null, o.optJSONObject("caption")?.let { decodeCaption(it, true) } ?: return null)
            }
        }

    private fun decodeWork(o: JSONObject): LiveV2WorkNotice? {
        val summary = if (o.has("summary") && !o.isNull("summary")) validText(o.optStringOrNull("summary")) ?: return null else null
        val links = o.optJSONArray("links")
        val actions = o.optJSONArray("actions")
        if ((links?.length() ?: 0) > LIVE_V2_MAX_CARDS || (actions?.length() ?: 0) > LIVE_V2_MAX_CARDS) return null
        val threads = (0 until (links?.length() ?: 0)).mapNotNull { i ->
            links?.optJSONObject(i)?.takeIf { it.optStringOrNull("kind") == "thread" }
        }
        return LiveV2WorkNotice(
            jobId = validId(o.optStringOrNull("jobId")) ?: return null,
            revision = optU32(o, "revision") ?: return null,
            state = LiveV2WorkState.fromWire(validId(o.optStringOrNull("state")) ?: return null),
            targetRef = validId(o.optStringOrNull("targetRef")) ?: return null,
            title = validText(o.optStringOrNull("title"))?.takeIf { it.isNotBlank() } ?: return null,
            activity = LiveV2Activity.fromWire(o.optStringOrNull("activity")),
            summary = summary,
            threadLabel = threads.firstNotNullOfOrNull { validText(it.optStringOrNull("label"))?.takeIf(String::isNotBlank) },
            threadId = threads.firstNotNullOfOrNull { validId(it.optStringOrNull("targetRef"))?.let(::liveVoiceThreadId) },
            requestId = optValidId(o, "requestId") { return null },
            canApprove = (0 until (actions?.length() ?: 0)).any { actions?.optStringOrNull(it) == "approve" },
        )
    }

    /** One unreadable job must not cost the snapshot that restores the conversation. */
    private fun decodeJobs(arr: JSONArray?): List<LiveV2WorkNotice> =
        (0 until (arr?.length() ?: 0)).mapNotNull { i -> arr?.optJSONObject(i)?.let(::decodeWork) }.takeLast(LIVE_V2_MAX_CARDS)

    fun decodeServerFrame(raw: String, binding: LiveV2Binding): LiveV2ServerFrame? {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return null
        val j = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        if (optInt(j, "v") != 2 || j.optStringOrNull("sessionId") != binding.sessionId || j.optStringOrNull("epoch") != binding.epoch) return null
        val seq = optU32(j, "seq") ?: return null
        val scopeRev = optU32(j, "scopeRevision") ?: return null
        val p = j.optJSONObject("payload") ?: return null
        val payload: LiveV2ServerPayload = when (val kind = p.optStringOrNull("kind")) {
            "caption" -> LiveV2ServerPayload.Caption(decodeCaption(p, false) ?: return null)
            "phase" -> LiveV2ServerPayload.Phase(
                LiveV2Phase(
                    validId(p.optStringOrNull("turnId")) ?: return null,
                    LiveV2InputPhase.fromWire(p.optStringOrNull("input")) ?: return null,
                    LiveV2OutputPhase.fromWire(p.optStringOrNull("output")) ?: return null,
                    optValidId(p, "outputGeneration") { return null },
                    optValidId(p, "reason") { return null },
                ),
            )
            "snapshot" -> {
                val gensArr = p.optJSONArray("generations")?.takeIf { it.length() <= LIVE_V2_MAX_CARDS } ?: return null
                val gens = List(gensArr.length()) { i ->
                    val g = gensArr.optJSONObject(i) ?: return null
                    LiveV2GenerationState(validId(g.optStringOrNull("turnId")) ?: return null, validId(g.optStringOrNull("outputGeneration")) ?: return null, g.opt("cut") as? Boolean ?: return null)
                }
                LiveV2ServerPayload.Snapshot(LiveV2Snapshot(optU32(p, "throughSeq") ?: return null, decodeSegments(p.optJSONArray("activeSegments")) ?: return null, decodeSegments(p.optJSONArray("recentFinals")) ?: return null, gens, decodeJobs(p.optJSONArray("jobs"))))
            }
            "work" -> LiveV2ServerPayload.Work(decodeWork(p) ?: return null)
            "error", "closed" -> {
                val code = LiveV2ErrorCode.fromWire(p.optStringOrNull("code")) ?: return null
                val rec = p.opt("recoverable") as? Boolean ?: return null
                val retry = optValidU32(p, "retryAfterMs") { return null }
                if (kind == "error") LiveV2ServerPayload.Error(code, rec, retry) else LiveV2ServerPayload.Closed(code, rec, retry)
            }
            else -> return null
        }
        return LiveV2ServerFrame(binding.sessionId, binding.epoch, seq, scopeRev, payload)
    }

    fun encodeClientControl(binding: LiveV2Binding, control: LiveV2ClientControl, clientEventId: String): String? {
        if (!isValidLiveV2SocketId(binding.sessionId) || validId(binding.epoch) == null || validId(clientEventId) == null) return null
        val (kind, args) = when (control) {
            is LiveV2ClientControl.Interrupt -> "interrupt" to JSONObject().put("outputGeneration", validId(control.outputGeneration) ?: return null)
            LiveV2ClientControl.Stop -> "stop" to JSONObject()
            is LiveV2ClientControl.Resync -> if (control.afterSeq in 0L..MAX_U32) "resync" to JSONObject().put("afterSeq", control.afterSeq) else return null
            is LiveV2ClientControl.TypedInput -> control.text.trim().takeIf { it.isNotEmpty() && withinCodePoints(it, LIVE_V2_MAX_TEXT) }
                ?.let { "typed_input" to JSONObject().put("text", it) } ?: return null
            is LiveV2ClientControl.Decide -> "decide" to JSONObject().put("requestId", validId(control.requestId) ?: return null).put("approve", control.approve)
            is LiveV2ClientControl.CancelJob -> "cancel_job" to JSONObject().put("jobId", validId(control.jobId) ?: return null)
            is LiveV2ClientControl.Playback -> if (control.heardMs in 0L..MAX_U32) "playback" to JSONObject().put("outputGeneration", validId(control.outputGeneration) ?: return null).put("heardMs", control.heardMs) else return null
            is LiveV2ClientControl.ProviderEvent -> "provider_event" to (encodeLiveV2ProviderEvent(control.event) ?: return null)
        }
        return JSONObject().put("sessionId", binding.sessionId).put("epoch", binding.epoch).put("scopeRevision", binding.scopeRevision)
            .put("clientEventId", clientEventId).put("kind", kind).put("args", args)
            .toString().takeIf { fitsUtf8Bytes(it, LIVE_V2_CLIENT_MAX_BYTES) }
    }

    fun decodeBargeInResponse(raw: String): LiveV2BargeInResponse? {
        if (!fitsUtf8Bytes(raw, 16 * 1024)) return null
        return runCatching {
            val j = JSONObject(raw)
            LiveV2BargeInResponse(
                j.optStringOrNull("sessionId")?.takeIf(::isValidLiveV2SocketId) ?: return null,
                j.opt("accepted") as? Boolean ?: return null,
                optLong(j, "cancelledTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null,
                optLong(j, "activeTurnId")?.takeIf { it in 0L..MAX_SAFE_WIRE_INT } ?: return null,
                validId(j.optStringOrNull("state")) ?: return null,
            )
        }.getOrNull()
    }

    fun decodeByokConfigSnapshot(raw: String): Result<LiveVoiceByokConfigSnapshot> {
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false))
        val j = runCatching { JSONObject(raw) }.getOrElse { return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false)) }
        if ((j.opt("consumerOauthProxyingAllowed") as? Boolean) != false) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.NOT_ALLOWED, false, detail = "Host violated consumer OAuth proxying invariant."))
        }
        val pArr = j.optJSONArray("providers") ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val sObj = j.optJSONObject("settings") ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val providers = buildList(pArr.length()) {
            for (i in 0 until pArr.length()) {
                val p = pArr.optJSONObject(i) ?: continue
                val prov = LiveVoiceByokProvider.fromWireSlug(p.optStringOrNull("provider")) ?: continue
                add(LiveVoiceProviderStatus(prov, p.optStringOrNull("label")?.ifBlank { null } ?: prov.displayName, p.optBoolean("hasStoredKey", false), LiveVoiceKeySource.fromWire(p.optStringOrNull("keySource")), p.optBoolean("ready", false), p.optBoolean("supportsRealtime", false), p.optBoolean("supportsStt", false), p.optBoolean("supportsTts", false), p.optStringOrNull("defaultVoice").orEmpty(), decodeVoices(p.optJSONArray("voices")), p.optStringOrNull("reason")?.ifBlank { null }))
            }
        }
        val settings = LiveVoiceByokSettings(LiveVoiceHearingProvider.fromWire(sObj.optStringOrNull("hearingProvider")), LiveVoiceSpeakingProvider.fromWire(sObj.optStringOrNull("speakingProvider")), readStringMap(sObj.optJSONObject("voices")), readStringMap(sObj.optJSONObject("models")))
        return Result.success(LiveVoiceByokConfigSnapshot(false, providers, settings))
    }

    fun encodeByokSettings(settings: LiveVoiceByokSettings): String = JSONObject()
        .put("hearingProvider", settings.hearingProvider.wireValue)
        .put("speakingProvider", settings.speakingProvider.wireValue)
        .put("voices", JSONObject().apply { settings.voices.forEach { (k, v) -> put(k, v) } })
        .put("models", JSONObject().apply { settings.models.forEach { (k, v) -> put(k, v) } }).toString()

    fun decodeVoiceOptions(raw: String): List<LiveVoiceVoiceOption> =
        if (!fitsUtf8Bytes(raw, LIVE_V2_SERVER_MAX_BYTES)) emptyList() else runCatching { decodeVoices(JSONArray(raw)) }.getOrDefault(emptyList())

    private fun readStringMap(o: JSONObject?): Map<String, String> = buildMap {
        if (o == null) return@buildMap
        val it = o.keys()
        while (it.hasNext()) { val k = it.next(); o.optStringOrNull(k)?.trim()?.takeIf { s -> s.isNotEmpty() }?.let { v -> put(k, v) } }
    }
}

/** The started session as the Rust client core's `session_started` event carries it. */
internal fun liveV2StartedSessionJson(started: LiveV2StartedSession): JSONObject {
    val mediaJson = when (val m = started.media) {
        is LiveV2Media.CodexWebrtc -> JSONObject().put("kind", "codex_webrtc").put("answer", m.answer)
        is LiveV2Media.OpenaiWebrtc -> JSONObject().put("kind", "openai_webrtc").put("answer", m.answer)
        is LiveV2Media.GeminiPcm -> JSONObject().put("kind", "gemini_pcm").put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
        is LiveV2Media.XaiPcm -> JSONObject().put("kind", "xai_pcm").put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
        is LiveV2Media.LocalStt -> JSONObject().put("kind", "local_stt").put("format", m.format.wireValue).put("sampleRateHz", m.sampleRateHz)
    }
    val acceptedJson = JSONObject()
        .put("canType", started.acceptedFeatures.canType)
        .put("canSaveSummary", started.acceptedFeatures.canSaveSummary)
        .put("playbackFeedback", started.acceptedFeatures.playbackFeedback)
        .put("workScopes", JSONArray(started.acceptedFeatures.workScopes.map { it.wireValue }))
        .put("observations", JSONArray(started.acceptedFeatures.observations.map { it.wireValue }))
    return JSONObject()
        .put("sessionId", started.sessionId).put("epoch", started.epoch)
        .put("scopeRevision", started.scopeRevision).put("acceptedFeatures", acceptedJson)
        .put("media", mediaJson).put("expiresAt", started.expiresAt)
}

/** Wire client for GOAT 2 Live Voice v2 HTTP + R-19D binary WebSocket endpoints and BYOK vault endpoints. */
class LiveVoiceV2WireClient(
    private val http: LiveVoiceHttpTransport,
    private val webSocket: LiveVoiceWebSocketTransport,
    private val eventIdGenerator: () -> String = { UUID.randomUUID().toString() },
    private val voiceAdapter: RustWave2LiveVoiceAdapter = RustWave2LiveVoiceAdapter.create(),
) {
    private fun boundedBody(body: ByteArray, max: Int = LIVE_V2_SERVER_MAX_BYTES): String? =
        if (body.size <= max) body.toString(Charsets.UTF_8) else null

    private fun httpError(res: LiveVoiceHttpResponse): LiveVoiceV2Error =
        classifyLiveVoiceHttpError(res.status, boundedBody(res.body, 16 * 1024).orEmpty())

    private fun validateRustHttpResponse(rustResponseKind: String?, status: Int, text: String): LiveVoiceV2Error? {
        if (rustResponseKind == null || !DirectWave19BinaryWsAndPushUniFfi.IS_DIRECT_COMPILED) return null
        return try {
            voiceAdapter.parseVoiceHttpResponseJson(rustResponseKind, status, text)
            null
        } catch (err: RustLiveVoiceError) {
            mapRustLiveVoiceError(err)
        } catch (_: Throwable) {
            LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, status)
        }
    }

    private suspend fun <T> requestAndDecode(
        method: String,
        path: String,
        contentType: String? = null,
        body: ByteArray? = null,
        maxBytes: Int = LIVE_V2_SERVER_MAX_BYTES,
        rustResponseKind: String? = null,
        decode: (String) -> Result<T>,
    ): Result<T> {
        val response = runHttp(method, path, contentType, body).getOrElse { return Result.failure(it) }
        if (response.status !in 200..299) return Result.failure(httpError(response))
        val text = boundedBody(response.body, maxBytes) ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false))
        val decoded = decode(text)
        if (decoded.isFailure) return decoded
        validateRustHttpResponse(rustResponseKind, response.status, text)?.let { return Result.failure(it) }
        return decoded
    }

    private fun byokPath(kind: String, provider: LiveVoiceByokProvider? = null, settings: JSONObject? = null): Result<String> = try {
        val req = JSONObject().put("kind", kind).apply {
            provider?.let { put("provider", it.wireSlug) }
            settings?.let { put("settings", it) }
        }
        Result.success(JSONObject(voiceAdapter.buildByokRequestJson(req.toString()).payloadJson).getJSONObject("request").getString("path"))
    } catch (err: RustLiveVoiceError) {
        Result.failure(mapRustLiveVoiceError(err))
    } catch (_: Throwable) {
        Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
    }

    private fun voicePath(kind: String, requestObj: JSONObject? = null): Result<String> = try {
        val cmd = JSONObject().put("kind", kind).apply { requestObj?.let { put("request", it) } }
        Result.success(JSONObject(voiceAdapter.buildVoiceHttpRequestJson(cmd.toString()).payloadJson).getJSONObject("request").getString("path"))
    } catch (err: RustLiveVoiceError) {
        Result.failure(mapRustLiveVoiceError(err))
    } catch (_: Throwable) {
        Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
    }

    suspend fun fetchCapabilities(): Result<LiveV2Capabilities> {
        val path = voicePath("live_v2_capabilities").getOrElse { return Result.failure(it) }
        return requestAndDecode("GET", path, rustResponseKind = "live_v2_capabilities") { t ->
            LiveVoiceV2Codec.decodeCapabilities(t)?.let { Result.success(it) } ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        }
    }

    suspend fun startSession(request: LiveV2StartRequest): Result<LiveV2StartedSession> {
        val body = LiveVoiceV2Codec.encodeStartRequest(request) ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val path = voicePath("live_v2_start", JSONObject(body)).getOrElse { return Result.failure(it) }
        return requestAndDecode("POST", path, "application/json", body.toByteArray(Charsets.UTF_8), rustResponseKind = "live_v2_started") { t ->
            LiveVoiceV2Codec.decodeStartedSession(t)?.let { Result.success(it) } ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        }
    }

    suspend fun openSessionSocket(sessionId: String): Result<LiveVoiceWebSocketConnection> {
        val path = "$LIVE_V2_WS_PATH_PREFIX$sessionId"
        if (!isValidLiveVoiceV2WsPath(path)) {
            return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false, detail = "Invalid Live Voice session identifier."))
        }
        return try {
            Result.success(webSocket.connect(path))
        } catch (c: CancellationException) {
            throw c
        } catch (err: LiveVoiceV2Error) {
            Result.failure(err)
        } catch (t: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = t.message?.take(160) ?: "Failed to open Live Voice WebSocket."))
        }
    }

    /** Opens an R-19D Rust `LiveVoiceV2TransportHandle` session directly over Pen binary WebSocket. */
    suspend fun openRustTransportSession(
        rawPenTransport: Any?,
        environmentId: String,
        sessionId: String,
        bootstrap: RustLiveVoiceSessionBootstrap,
        transportFactory: (Any?, String, Int) -> RustLiveVoiceV2TransportBinding? =
            DirectWave19BinaryWsAndPushUniFfi::createLiveVoiceV2Transport,
    ): Result<LiveVoiceWebSocketConnection> {
        val path = "$LIVE_V2_WS_PATH_PREFIX$sessionId"
        return try {
            Result.success(RustPenVoiceWsTransport({ rawPenTransport }, environmentId, { bootstrap }, transportFactory).connect(path))
        } catch (c: CancellationException) {
            throw c
        } catch (err: LiveVoiceV2Error) {
            Result.failure(err)
        } catch (t: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true, detail = t.message?.take(160) ?: "Failed to open Rust Live Voice transport."))
        }
    }

    suspend fun sendControl(connection: LiveVoiceWebSocketConnection, binding: LiveV2Binding, control: LiveV2ClientControl): Result<String> {
        val id = eventIdGenerator()
        val encoded = LiveVoiceV2Codec.encodeClientControl(binding, control, id) ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        return try {
            if (connection.sendText(encoded)) Result.success(id) else Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true))
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true))
        }
    }

    suspend fun sendAudioChunk(connection: LiveVoiceWebSocketConnection, pcm16Bytes: ByteArray): Result<Unit> {
        if (!isValidLiveVoicePcm16Chunk(pcm16Bytes)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false))
        return try {
            if (connection.sendAudio(pcm16Bytes)) Result.success(Unit) else Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true))
        } catch (_: Throwable) {
            Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.DISCONNECTED, true))
        }
    }

    suspend fun bargeIn(sessionId: String, request: LiveV2BargeInRequest = LiveV2BargeInRequest()): Result<LiveV2BargeInResponse> {
        if (!isValidLiveV2SocketId(sessionId)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val payload = JSONObject().apply { request.expectedTurnId?.let { put("expectedTurnId", it) }; request.reason?.let { put("reason", it) } }.toString().toByteArray(Charsets.UTF_8)
        return requestAndDecode("POST", "$LIVE_V1_SESSIONS_PATH/$sessionId/barge-in", "application/json", payload, 16 * 1024) { t ->
            LiveVoiceV2Codec.decodeBargeInResponse(t)?.let { Result.success(it) } ?: Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        }
    }

    suspend fun stopSession(sessionId: String): Result<Unit> {
        if (!isValidLiveV2SocketId(sessionId)) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val res = runHttp("POST", "$LIVE_V1_SESSIONS_PATH/$sessionId/stop", "application/json", ByteArray(0)).getOrElse { return Result.failure(it) }
        return if (res.status in 200..299) Result.success(Unit) else Result.failure(httpError(res))
    }

    suspend fun fetchByokProviders(): Result<LiveVoiceByokConfigSnapshot> {
        val path = byokPath("providers").getOrElse { return Result.failure(it) }
        return requestAndDecode("GET", path, rustResponseKind = "byok_config_snapshot", decode = LiveVoiceV2Codec::decodeByokConfigSnapshot)
    }

    suspend fun saveByokProviderKey(provider: LiveVoiceByokProvider, secret: LiveVoiceByokSecret): Result<LiveVoiceByokConfigSnapshot> {
        if (secret.isCleared()) return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.INVALID_FRAME, false))
        val payload = secret.useRaw { JSONObject().put("apiKey", it).toString().toByteArray(Charsets.UTF_8) }
        val res = try { runHttp("PUT", "$LIVE_BYOK_PROVIDERS_PATH/${provider.wireSlug}/key", "application/json", payload) } finally { payload.fill(0) }
            .getOrElse { return Result.failure(it) }
        if (res.status !in 200..299) return Result.failure(httpError(res))
        val text = boundedBody(res.body) ?: return Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.LIMIT, false))
        val decoded = LiveVoiceV2Codec.decodeByokConfigSnapshot(text)
        if (decoded.isFailure) return decoded
        validateRustHttpResponse("byok_config_snapshot", res.status, text)?.let { return Result.failure(it) }
        return decoded
    }

    suspend fun removeByokProviderKey(provider: LiveVoiceByokProvider): Result<LiveVoiceByokConfigSnapshot> {
        val path = byokPath("key_delete", provider).getOrElse { return Result.failure(it) }
        return requestAndDecode("DELETE", path, rustResponseKind = "byok_config_snapshot", decode = LiveVoiceV2Codec::decodeByokConfigSnapshot)
    }

    suspend fun updateByokSettings(settings: LiveVoiceByokSettings): Result<LiveVoiceByokConfigSnapshot> {
        val bodyJson = LiveVoiceV2Codec.encodeByokSettings(settings)
        val path = byokPath("settings_put", settings = JSONObject(bodyJson)).getOrElse { return Result.failure(it) }
        return requestAndDecode("PUT", path, "application/json", bodyJson.toByteArray(Charsets.UTF_8), rustResponseKind = "byok_config_snapshot", decode = LiveVoiceV2Codec::decodeByokConfigSnapshot)
    }

    suspend fun fetchByokVoices(provider: LiveVoiceByokProvider): Result<List<LiveVoiceVoiceOption>> {
        val path = byokPath("voices", provider).getOrElse { return Result.failure(it) }
        return requestAndDecode("GET", path, rustResponseKind = "byok_provider_voices") { Result.success(LiveVoiceV2Codec.decodeVoiceOptions(it)) }
    }

    private suspend fun runHttp(method: String, path: String, contentType: String? = null, body: ByteArray? = null): Result<LiveVoiceHttpResponse> =
        try { Result.success(http.request(method, path, contentType, body)) } catch (_: Throwable) { Result.failure(LiveVoiceV2Error(LiveV2ErrorCode.HOST_OFFLINE, true)) }
}
