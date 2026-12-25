package si.goat.mobile.features.voice.live

import java.util.Locale
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

// Rust host routes (crates/goat2-host-speech/src/speech/realtime/{v2,mod,byok_http}.rs)
const val LIVE_V2_CAPABILITIES_PATH = "/api/speech/live/v2/capabilities"
const val LIVE_V2_SESSIONS_PATH = "/api/speech/live/v2/sessions"
const val LIVE_V2_WS_PATH_PREFIX = "/ws/speech/live/v2/"
const val LIVE_V1_SESSIONS_PATH = "/api/speech/live/sessions"
const val LIVE_BYOK_PROVIDERS_PATH = "/api/speech/live/providers"
const val LIVE_BYOK_SETTINGS_PATH = "/api/speech/live/settings"
const val LIVE_BYOK_TTS_PATH = "/api/speech/live/tts"

// Contract bounds mirrored from crates/goat2-contracts/src/live_voice_v2.rs
// and crates/goat2-host-speech/src/speech/realtime/{http,gemini}.rs
const val LIVE_V2_CLIENT_MAX_BYTES = 32 * 1024
const val LIVE_V2_SERVER_MAX_BYTES = 256 * 1024
const val LIVE_V2_PCM_CHUNK_MAX_BYTES = LIVE_V2_CLIENT_MAX_BYTES
const val LIVE_V2_MAX_ID = 256
const val LIVE_V2_MAX_TEXT = 8192
const val LIVE_V2_MAX_SDP = 65_536
const val LIVE_V2_MAX_CARDS = 64

internal const val MAX_U32 = 0xFFFF_FFFFL
internal const val MAX_SAFE_WIRE_INT = 9_007_199_254_740_991L
private val SOCKET_ID_REGEX = Regex("^[a-zA-Z0-9_.-]{1,128}$")

fun isValidLiveV2SocketId(value: String): Boolean =
    value != "." && value != ".." && SOCKET_ID_REGEX.matches(value)

fun buildLiveV2TargetRef(threadId: String, botId: String? = null): String? = runCatching {
    val adapter = RustWave2LiveVoiceAdapter.create()
    val req = JSONObject().put("kind", "target_ref").put("threadId", threadId).apply {
        if (botId != null) put("botId", botId)
    }
    JSONObject(adapter.buildVoiceHttpRequestJson(req.toString()).payloadJson).optStringOrNull("targetRef")
}.getOrNull()

internal fun withinCodePoints(value: String, max: Int): Boolean {
    if (value.length <= max) return true
    if (value.length > max * 2) return false
    return value.codePointCount(0, value.length) <= max
}

internal fun fitsUtf8Bytes(raw: String, maxBytes: Int): Boolean {
    if (raw.length > maxBytes) return false
    if (raw.length * 3 <= maxBytes) return true
    return raw.toByteArray(Charsets.UTF_8).size <= maxBytes
}

internal fun JSONObject.optStringOrNull(key: String): String? {
    if (!has(key) || isNull(key)) return null
    return opt(key) as? String
}

internal fun JSONArray.optStringOrNull(index: Int): String? {
    if (index < 0 || index >= length() || isNull(index)) return null
    return opt(index) as? String
}

enum class LiveV2Transport(val wireValue: String) {
    CODEX_WEBRTC("codex_webrtc"),
    OPENAI_WEBRTC("openai_webrtc"),
    GEMINI_PCM("gemini_pcm"),
    XAI_PCM("xai_pcm"),
    LOCAL_STT("local_stt");

    companion object {
        fun fromWire(value: String?): LiveV2Transport? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2Provider(val wireValue: String) {
    CODEX("codex"),
    OPENAI("openai"),
    GEMINI("gemini"),
    XAI("xai"),
    ELEVENLABS("elevenlabs"),
    LOCAL("local");

    companion object {
        fun fromWire(value: String?): LiveV2Provider? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2Scope(val wireValue: String) {
    THREAD("thread"),
    BOT("bot"),
    PROJECT("project"),
    HOST("host");

    companion object {
        fun fromWire(value: String?): LiveV2Scope? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2Observation(val wireValue: String) {
    SCREEN("screen"),
    BROWSER("browser"),
    THREAD("thread");

    companion object {
        fun fromWire(value: String?): LiveV2Observation? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2AudioFormat(val wireValue: String) {
    PCM16("pcm16");

    companion object {
        fun fromWire(value: String?): LiveV2AudioFormat? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2Role(val wireValue: String) {
    USER("user"),
    ASSISTANT("assistant");

    companion object {
        fun fromWire(value: String?): LiveV2Role? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2CaptionOp(val wireValue: String) {
    APPEND("append"),
    REPLACE("replace"),
    FINAL("final"),
    INTERRUPT("interrupt"),
    DISCARD("discard");

    companion object {
        fun fromWire(value: String?): LiveV2CaptionOp? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2InputPhase(val wireValue: String) {
    LISTENING("listening"),
    SPEECH("speech"),
    MUTED("muted");

    companion object {
        fun fromWire(value: String?): LiveV2InputPhase? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2OutputPhase(val wireValue: String) {
    IDLE("idle"),
    THINKING("thinking"),
    PLAYING("playing"),
    CUT("cut");

    companion object {
        fun fromWire(value: String?): LiveV2OutputPhase? =
            entries.firstOrNull { it.wireValue == value }
    }
}

enum class LiveV2ErrorCode(val wireValue: String) {
    MIC_DENIED("mic_denied"),
    MIC_BUSY("mic_busy"),
    HOST_OFFLINE("host_offline"),
    TRANSPORT_UNAVAILABLE("transport_unavailable"),
    REVOKED("revoked"),
    LIMIT("limit"),
    USER_END("user_end"),
    DISCONNECTED("disconnected"),
    START_FAILED("start_failed"),
    HOST_OUTDATED("host_outdated"),
    NOT_ALLOWED("not_allowed"),
    PROVIDER_ERROR("provider_error"),
    INVALID_FRAME("invalid_frame"),
    SCOPE_CHANGED("scope_changed"),
    OVERLOADED("overloaded");

    companion object {
        fun fromWire(value: String?): LiveV2ErrorCode? =
            entries.firstOrNull { it.wireValue == value }
    }
}

/**
 * Supported BYOK voice providers aligned with `LiveVoiceByokProvider` in
 * `crates/goat2-contracts/src/realtime_voice.rs`.
 */
enum class LiveVoiceByokProvider(
    val wireSlug: String,
    val displayName: String,
) {
    ELEVENLABS("elevenlabs", "ElevenLabs"),
    OPENAI("openai", "OpenAI"),
    GEMINI("gemini", "Gemini"),
    GROK("xai", "Grok (xAI)");

    companion object {
        fun fromWireSlug(value: String?): LiveVoiceByokProvider? {
            val normalized = value?.trim()?.lowercase(Locale.ROOT) ?: return null
            if (normalized == "grok") return GROK
            return entries.firstOrNull { it.wireSlug == normalized }
        }
    }
}

enum class LiveVoiceHearingProvider(val wireValue: String) {
    LOCAL("local"),
    ELEVENLABS("elevenlabs"),
    OPENAI("openai"),
    GEMINI("gemini"),
    GROK("xai");

    companion object {
        fun fromWire(value: String?): LiveVoiceHearingProvider {
            val normalized = value?.trim()?.lowercase(Locale.ROOT)
            if (normalized == "grok") return GROK
            return entries.firstOrNull { it.wireValue == normalized } ?: LOCAL
        }
    }
}

enum class LiveVoiceSpeakingProvider(val wireValue: String) {
    AUTO("auto"),
    DEVICE("device"),
    ELEVENLABS("elevenlabs"),
    OPENAI("openai"),
    GEMINI("gemini"),
    GROK("xai");

    companion object {
        fun fromWire(value: String?): LiveVoiceSpeakingProvider {
            val normalized = value?.trim()?.lowercase(Locale.ROOT)
            if (normalized == "grok") return GROK
            return entries.firstOrNull { it.wireValue == normalized } ?: AUTO
        }
    }
}

enum class LiveVoiceKeySource(val wireValue: String) {
    NONE("none"),
    VAULT("vault"),
    ENV("env");

    companion object {
        fun fromWire(value: String?): LiveVoiceKeySource =
            entries.firstOrNull { it.wireValue == value?.trim()?.lowercase(Locale.ROOT) } ?: NONE
    }
}

data class LiveV2Features(
    val canType: Boolean = false,
    val canSaveSummary: Boolean = false,
    val workScopes: List<LiveV2Scope> = emptyList(),
    val playbackFeedback: Boolean = false,
    val observations: List<LiveV2Observation> = emptyList(),
)

data class LiveV2Capabilities(
    val features: LiveV2Features,
    val transports: List<LiveV2Transport>,
    val providers: List<LiveV2Provider>,
    val unavailableReason: LiveV2ErrorCode? = null,
) {
    val isUsable: Boolean
        get() = unavailableReason == null && transports.isNotEmpty()
}

sealed interface LiveV2Offer {
    /** The rate the microphone is recorded at. Null when the WebView has the microphone. */
    val sampleRateHz: Int? get() = null

    data class CodexWebrtc(val offer: String) : LiveV2Offer
    data class OpenaiWebrtc(val offer: String) : LiveV2Offer
    data class GeminiPcm(val format: LiveV2AudioFormat, override val sampleRateHz: Int) : LiveV2Offer
    data class XaiPcm(val format: LiveV2AudioFormat, override val sampleRateHz: Int) : LiveV2Offer
    data class LocalStt(val format: LiveV2AudioFormat, override val sampleRateHz: Int) : LiveV2Offer
}

sealed interface LiveV2Media {
    data class CodexWebrtc(val answer: String) : LiveV2Media
    data class OpenaiWebrtc(val answer: String) : LiveV2Media
    data class GeminiPcm(val format: LiveV2AudioFormat, val sampleRateHz: Int) : LiveV2Media
    data class XaiPcm(val format: LiveV2AudioFormat, val sampleRateHz: Int) : LiveV2Media
    data class LocalStt(val format: LiveV2AudioFormat, val sampleRateHz: Int) : LiveV2Media
}

data class LiveV2StartRequest(
    val targetRef: String,
    val media: LiveV2Offer,
    val model: String? = null,
    val voice: String? = null,
    val locale: String? = null,
)

data class LiveV2Binding(
    val sessionId: String,
    val epoch: String,
    val scopeRevision: Long,
)

data class LiveV2StartedSession(
    val sessionId: String,
    val epoch: String,
    val scopeRevision: Long,
    val acceptedFeatures: LiveV2Features,
    val media: LiveV2Media,
    val expiresAt: Long,
) {
    fun toBinding(): LiveV2Binding = LiveV2Binding(sessionId, epoch, scopeRevision)
}

data class LiveV2Caption(
    val turnId: String,
    val segmentId: String,
    val utteranceId: String,
    val role: LiveV2Role,
    val op: LiveV2CaptionOp,
    val rev: Long,
    val text: String? = null,
    val outputGeneration: String? = null,
    val reason: String? = null,
    val heardMs: Long? = null,
    val heardChars: Long? = null,
    val clientEventId: String? = null,
)

data class LiveV2Phase(
    val turnId: String,
    val input: LiveV2InputPhase,
    val output: LiveV2OutputPhase,
    val outputGeneration: String? = null,
    val reason: String? = null,
)

data class LiveV2SnapshotSegment(
    val firstSeq: Long,
    val caption: LiveV2Caption,
)

data class LiveV2GenerationState(
    val turnId: String,
    val outputGeneration: String,
    val cut: Boolean,
)

data class LiveV2Snapshot(
    val throughSeq: Long,
    val activeSegments: List<LiveV2SnapshotSegment>,
    val recentFinals: List<LiveV2SnapshotSegment>,
    val generations: List<LiveV2GenerationState>,
    val jobs: List<LiveV2WorkNotice> = emptyList(),
)

/** What a work item does. A value this app does not know yet reads as [TOOL]. */
enum class LiveV2Activity(val wireValue: String) {
    THREAD_SEARCH("thread_search"),
    THREAD_READ("thread_read"),
    THREAD_SEND("thread_send"),
    THREAD_DISPATCH("thread_dispatch"),
    MCP_CALL("mcp_call"),
    COMPUTER_USE("computer_use"),
    BROWSER("browser"),
    MEMORY("memory"),
    NOTICE("notice"),
    TOOL("tool");

    companion object {
        fun fromWire(value: String?): LiveV2Activity =
            entries.firstOrNull { it.wireValue == value } ?: TOOL
    }
}

/** A state this app does not know yet reads as [UNKNOWN], which can never be approved. */
enum class LiveV2WorkState(val wireValue: String) {
    PROPOSED("proposed"),
    NEEDS_CONFIRMATION("needs_confirmation"),
    ACCEPTED("accepted"),
    RUNNING("running"),
    NEEDS_INPUT("needs_input"),
    SUCCEEDED("succeeded"),
    FAILED("failed"),
    DECLINED("declined"),
    EXPIRED("expired"),
    CANCELLED("cancelled"),
    UNKNOWN("unknown");

    companion object {
        fun fromWire(value: String): LiveV2WorkState =
            entries.firstOrNull { it.wireValue == value } ?: UNKNOWN
    }
}

/** One `LiveV2Work` item of `crates/goat2-contracts/src/live_voice_v2.rs`. */
data class LiveV2WorkNotice(
    val jobId: String,
    val revision: Long,
    val state: LiveV2WorkState,
    val targetRef: String,
    val title: String,
    val activity: LiveV2Activity = LiveV2Activity.TOOL,
    val summary: String? = null,
    /** The label of the thread this work belongs to, when the host names one. */
    val threadLabel: String? = null,
    /** The id of that thread on the call's computer. A bot's chat has no thread page, so it has none here. */
    val threadId: String? = null,
    val requestId: String? = null,
    val canApprove: Boolean = false,
)

/** The thread in a "thread:<id>" reference. Null for a bot's chat ("bot:<bot>:thread:<id>") and anything else. */
internal fun liveVoiceThreadId(targetRef: String): String? =
    targetRef.takeIf { it.startsWith("thread:") }?.removePrefix("thread:")?.trim()?.takeIf { it.isNotEmpty() }

sealed interface LiveV2ServerPayload {
    data class Caption(val caption: LiveV2Caption) : LiveV2ServerPayload
    data class Phase(val phase: LiveV2Phase) : LiveV2ServerPayload
    data class Snapshot(val snapshot: LiveV2Snapshot) : LiveV2ServerPayload
    data class Work(val work: LiveV2WorkNotice) : LiveV2ServerPayload
    data class Error(
        val code: LiveV2ErrorCode,
        val recoverable: Boolean,
        val retryAfterMs: Long? = null,
    ) : LiveV2ServerPayload

    data class Closed(
        val code: LiveV2ErrorCode,
        val recoverable: Boolean,
        val retryAfterMs: Long? = null,
    ) : LiveV2ServerPayload
}

data class LiveV2ServerFrame(
    val sessionId: String,
    val epoch: String,
    val seq: Long,
    val scopeRevision: Long,
    val payload: LiveV2ServerPayload,
)

sealed interface LiveV2ClientControl {
    data class Interrupt(val outputGeneration: String) : LiveV2ClientControl
    data object Stop : LiveV2ClientControl
    data class Resync(val afterSeq: Long) : LiveV2ClientControl
    data class TypedInput(val text: String) : LiveV2ClientControl
    data class Decide(val requestId: String, val approve: Boolean) : LiveV2ClientControl
    data class CancelJob(val jobId: String) : LiveV2ClientControl
    data class Playback(val outputGeneration: String, val heardMs: Long) : LiveV2ClientControl

    /** What the provider told this phone directly. The host records it. */
    data class ProviderEvent(val event: LiveV2ProviderEvent) : LiveV2ClientControl
}

data class LiveV2BargeInRequest(
    val expectedTurnId: Long? = null,
    val reason: String? = "user_interrupt",
)

data class LiveV2BargeInResponse(
    val sessionId: String,
    val accepted: Boolean,
    val cancelledTurnId: Long,
    val activeTurnId: Long,
    val state: String,
)

data class LiveVoiceVoiceOption(
    val id: String,
    val name: String,
    val category: String? = null,
)

data class LiveVoiceProviderStatus(
    val provider: LiveVoiceByokProvider,
    val label: String,
    val hasStoredKey: Boolean,
    val keySource: LiveVoiceKeySource,
    val ready: Boolean,
    val supportsRealtime: Boolean,
    val supportsStt: Boolean,
    val supportsTts: Boolean,
    val defaultVoice: String,
    val voices: List<LiveVoiceVoiceOption> = emptyList(),
    val reason: String? = null,
)

data class LiveVoiceByokSettings(
    val hearingProvider: LiveVoiceHearingProvider = LiveVoiceHearingProvider.LOCAL,
    val speakingProvider: LiveVoiceSpeakingProvider = LiveVoiceSpeakingProvider.AUTO,
    val voices: Map<String, String> = emptyMap(),
    val models: Map<String, String> = emptyMap(),
)

data class LiveVoiceByokConfigSnapshot(
    val consumerOauthProxyingAllowed: Boolean,
    val providers: List<LiveVoiceProviderStatus>,
    val settings: LiveVoiceByokSettings,
)

/**
 * Full-duplex Live Voice v2 session lifecycle state machine.
 */
enum class LiveVoiceV2SessionState {
    IDLE,
    CONNECTING,
    LISTENING,
    THINKING,
    SPEAKING,
    RECONNECTING,
    ERROR,
}

data class LiveVoiceV2CaptionItem(
    val turnId: String,
    val segmentId: String,
    val utteranceId: String,
    val role: LiveV2Role,
    val text: String,
    val isFinal: Boolean,
    val interrupted: Boolean,
    val rev: Long,
    val firstSeq: Long,
)

data class LiveVoiceV2UiSnapshot(
    val sessionState: LiveVoiceV2SessionState = LiveVoiceV2SessionState.IDLE,
    val sessionId: String? = null,
    val targetRef: String? = null,
    /** Nothing the person says is heard. They muted the call, or another app has the audio. */
    val isMuted: Boolean = false,
    /** Their own choice. Only this one outlives the other app. */
    val isMutedByPerson: Boolean = false,
    /** Replies are not played while true. Captions keep arriving. */
    val isSpeakerMuted: Boolean = false,
    val inputLevel: Float = 0f,
    val captions: List<LiveVoiceV2CaptionItem> = emptyList(),
    val workCards: List<LiveVoiceWorkCard> = emptyList(),
    val activeOutputGeneration: String? = null,
    val reconnectAttempt: Int = 0,
    val capabilities: LiveV2Capabilities? = null,
    /** The voice service this call really uses. Null until one is picked. */
    val transport: LiveV2Transport? = null,
    val byok: LiveVoiceByokUiState = LiveVoiceByokUiState(),
    val error: LiveVoiceV2Error? = null,
    /** This session's voice service also takes typed words. */
    val canType: Boolean = false,
    /** Null until the audio starts. */
    val audioRoute: LiveVoiceAudioRoute? = null,
    /** The microphone was muted because the headset went away. */
    val headsetLost: Boolean = false,
    /** The session's own card and speaker actions, so every overlay mount can answer an approval. */
    val actions: LiveVoiceCallActions? = null,
) {
    val canBargeIn: Boolean
        get() = sessionState == LiveVoiceV2SessionState.SPEAKING

    val isActive: Boolean
        get() = sessionState != LiveVoiceV2SessionState.IDLE &&
            sessionState != LiveVoiceV2SessionState.ERROR

    /** An open question the person has not answered yet. */
    val needsYou: Boolean
        get() = isActive && workCards.any { it.isOpenRequest }

    val runningWork: List<LiveVoiceWorkCard>
        get() = if (isActive) workCards.filter { it.isRunning } else emptyList()
}

interface LiveVoiceCallActions {
    fun decide(requestId: String, approve: Boolean)
    fun toggleSpeaker()

    /** Plays through the loudspeaker, or through the headset or earpiece. */
    fun setSpeakerOn(on: Boolean) = Unit

    /** Sends typed words as one turn of the person. [onSent] says whether they left the phone. */
    fun typeReply(text: String, onSent: (Boolean) -> Unit) = onSent(false)
}

class LiveVoiceV2Error(
    val code: LiveV2ErrorCode,
    val recoverable: Boolean,
    val httpStatus: Int? = null,
    val retryAfterMs: Long? = null,
    val detail: String = defaultErrorDetail(code),
    /** The computer only offers calls over WebRTC (ChatGPT sign-in or an OpenAI key), and this phone's WebView cannot make them. */
    val needsWebRtc: Boolean = false,
) : Exception(detail) {
    override fun toString(): String =
        "LiveVoiceV2Error(code=${code.wireValue}, recoverable=$recoverable, httpStatus=$httpStatus)"

    companion object {
        fun defaultErrorDetail(code: LiveV2ErrorCode): String = when (code) {
            LiveV2ErrorCode.MIC_DENIED -> "Microphone permission is required for Live Voice."
            LiveV2ErrorCode.MIC_BUSY -> "Microphone is currently in use by another app."
            LiveV2ErrorCode.HOST_OFFLINE -> "Paired host is offline."
            LiveV2ErrorCode.TRANSPORT_UNAVAILABLE -> "Live Voice transport is unavailable on this host."
            LiveV2ErrorCode.REVOKED -> "Paired device access was revoked."
            LiveV2ErrorCode.LIMIT -> "Live Voice payload or session limit exceeded."
            LiveV2ErrorCode.USER_END -> "Session ended."
            LiveV2ErrorCode.DISCONNECTED -> "Live Voice connection was interrupted."
            LiveV2ErrorCode.START_FAILED -> "Could not start Live Voice session."
            LiveV2ErrorCode.HOST_OUTDATED -> "Update your paired GOAT host to use Live Voice v2."
            LiveV2ErrorCode.NOT_ALLOWED -> "Live Voice action is not permitted."
            LiveV2ErrorCode.PROVIDER_ERROR -> "Voice provider returned an error."
            LiveV2ErrorCode.INVALID_FRAME -> "Received an invalid Live Voice frame."
            LiveV2ErrorCode.SCOPE_CHANGED -> "Thread or bot scope changed."
            LiveV2ErrorCode.OVERLOADED -> "Host speech service is busy. Try again shortly."
        }
    }
}

fun classifyLiveVoiceHttpError(status: Int, body: String): LiveVoiceV2Error {
    var parsedCode: LiveV2ErrorCode? = null
    var parsedMessage: String? = null
    var parsedRecoverable: Boolean? = null
    var retryAfterMs: Long? = null
    if (body.isNotBlank() && fitsUtf8Bytes(body, 16 * 1024)) {
        try {
            val json = JSONObject(body)
            parsedCode = LiveV2ErrorCode.fromWire(json.optStringOrNull("code")?.ifBlank { null })
            parsedRecoverable = json.opt("recoverable") as? Boolean
            val msg = json.optStringOrNull("message")?.trim().orEmpty()
            if (msg.isNotEmpty() && msg.length <= 240) {
                parsedMessage = msg
            }
            if (json.has("retryAfterMs") && !json.isNull("retryAfterMs")) {
                val rawRetry = json.opt("retryAfterMs")
                val r = when (rawRetry) {
                    is Int -> rawRetry.toLong()
                    is Long -> rawRetry
                    else -> -1L
                }
                if (r in 0L..MAX_U32) retryAfterMs = r
            }
        } catch (_: JSONException) {
            // Ignore malformed error body; classify from status code below.
        }
    }

    val resolvedCode = parsedCode ?: when (status) {
        401, 403 -> LiveV2ErrorCode.NOT_ALLOWED
        404, 405, 501 -> LiveV2ErrorCode.HOST_OUTDATED
        413 -> LiveV2ErrorCode.LIMIT
        429 -> LiveV2ErrorCode.OVERLOADED
        502, 503, 504 -> LiveV2ErrorCode.HOST_OFFLINE
        else -> LiveV2ErrorCode.START_FAILED
    }
    val recoverable = parsedRecoverable ?: when (resolvedCode) {
        LiveV2ErrorCode.HOST_OFFLINE,
        LiveV2ErrorCode.DISCONNECTED,
        LiveV2ErrorCode.OVERLOADED,
        LiveV2ErrorCode.PROVIDER_ERROR -> true
        else -> false
    }
    return LiveVoiceV2Error(
        code = resolvedCode,
        recoverable = recoverable,
        httpStatus = status,
        retryAfterMs = retryAfterMs,
        detail = parsedMessage ?: LiveVoiceV2Error.defaultErrorDetail(resolvedCode),
    )
}
