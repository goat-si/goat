package si.goat.mobile.features.voice.live

import java.net.URI
import java.util.Locale
import org.json.JSONArray
import org.json.JSONObject

enum class RustLiveVoiceState { IDLE, CONNECTING, LISTENING, THINKING, SPEAKING, INTERRUPTED, RECONNECTING, ENDED, FAILED }
data class FfiLiveVoiceEnvelope(val schemaVersion: Int, val revision: Long, val state: RustLiveVoiceState, val payloadJson: String)

sealed class RustLiveVoiceError(message: String) : IllegalStateException(message) {
    class InvalidInput(val field: String, val reason: String) : RustLiveVoiceError("invalid live voice input `$field`: $reason")
    class AuthRejected(val code: String, val reason: String) : RustLiveVoiceError("BYOK auth rejected ($code): $reason")
    class InvalidTransition(val from: String, val event: String, val reason: String) : RustLiveVoiceError("invalid transition from $from on `$event`: $reason")
    class ProtocolError(val code: String, val reason: String) : RustLiveVoiceError("live voice protocol error ($code): $reason")
}

/**
 * Zero-reflection, R8-safe Wave-2 adapter mirroring Rust UniFFI `LiveVoiceSessionHandle`
 * (`origin/goat2_rust_wave2_base:crates/goat2-client-ffi/src/domains_parity_ffi/live_voice.rs`).
 */
interface RustWave2LiveVoiceAdapter {
    fun schemaVersion(): Int
    fun state(): RustLiveVoiceState
    fun revision(): Long
    fun snapshotJson(): FfiLiveVoiceEnvelope
    fun byokProviderCatalogJson(): FfiLiveVoiceEnvelope
    fun validateByokKeyJson(provider: String, rawApiKey: String): FfiLiveVoiceEnvelope
    fun validateProviderUrlJson(provider: String, url: String): FfiLiveVoiceEnvelope
    fun buildByokRequestJson(requestJson: String): FfiLiveVoiceEnvelope
    fun buildVoiceHttpRequestJson(requestJson: String): FfiLiveVoiceEnvelope
    fun parseVoiceHttpResponseJson(kind: String, statusCode: Int, bodyJson: String): FfiLiveVoiceEnvelope
    fun dispatchEventJson(eventJson: String): FfiLiveVoiceEnvelope
    fun triggerBargeIn(reason: String? = null): FfiLiveVoiceEnvelope
    fun onAppBackgrounded(): FfiLiveVoiceEnvelope
    fun onAppInactive(): FfiLiveVoiceEnvelope
    fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope
    fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope
    fun endSession(reason: String? = null): FfiLiveVoiceEnvelope

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val CONSUMER_OAUTH_PROXYING_ALLOWED: Boolean = false

        // BETA7_DIRECT_UNIFFI_BIND: bind to expo.modules.goatpenrs.core.LiveVoiceSessionHandle(environmentId)
        @Volatile
        var factory: (String) -> RustWave2LiveVoiceAdapter = { LocalWave2LiveVoiceAdapter(it) }
        fun create(environmentId: String = "default"): RustWave2LiveVoiceAdapter = factory(environmentId)
    }
}

private data class ByokProviderSpec(val slug: String, val label: String, val officialHost: String, val authHeaderName: String, val usesBearerPrefix: Boolean)

private class LocalWave2LiveVoiceAdapter(private val environmentId: String) : RustWave2LiveVoiceAdapter {
    private val lock = Any()
    private var currentState = RustLiveVoiceState.IDLE
    private var currentRevision = 0L
    private var sessionId: String? = null
    private var targetRef: String? = null
    private var activeProvider: String? = null
    private var micActive = false
    private var muted = false
    private var activeOutputGeneration: String? = null
    private var lastSeq = 0L

    override fun schemaVersion(): Int = 1
    override fun state(): RustLiveVoiceState = synchronized(lock) { currentState }
    override fun revision(): Long = synchronized(lock) { currentRevision }
    private fun envLocked(payload: JSONObject) = FfiLiveVoiceEnvelope(1, currentRevision, currentState, payload.put("schemaVersion", 1).toString())
    private fun parseProvider(raw: String) = PROVIDER_SPECS[raw.trim().lowercase(Locale.ROOT)] ?: throw RustLiveVoiceError.InvalidInput("provider", "unknown BYOK provider")

    override fun snapshotJson(): FfiLiveVoiceEnvelope = synchronized(lock) {
        envLocked(
            JSONObject().put("environmentId", environmentId).put("state", currentState.name.lowercase(Locale.ROOT))
                .put("revision", currentRevision).put("micActive", micActive).put("muted", muted).put("lastSeq", lastSeq)
                .apply {
                    sessionId?.let { put("sessionId", it) }; targetRef?.let { put("targetRef", it) }
                    activeProvider?.let { put("provider", it) }; activeOutputGeneration?.let { put("activeOutputGeneration", it) }
                },
        )
    }

    override fun byokProviderCatalogJson(): FfiLiveVoiceEnvelope = synchronized(lock) {
        val arr = JSONArray().apply {
            CANONICAL_PROVIDERS.forEach { s ->
                put(JSONObject().put("provider", s.slug).put("label", s.label).put("officialHost", s.officialHost).put("authHeaderName", s.authHeaderName).put("usesBearerPrefix", s.usesBearerPrefix))
            }
        }
        envLocked(JSONObject().put("consumerOauthProxyingAllowed", false).put("providers", arr))
    }

    override fun validateByokKeyJson(provider: String, rawApiKey: String): FfiLiveVoiceEnvelope {
        val spec = parseProvider(provider)
        val trimmed = rawApiKey.trim()
        if (trimmed.isEmpty()) throw RustLiveVoiceError.InvalidInput("apiKey", "empty")
        val lower = trimmed.lowercase(Locale.ROOT)
        val validChars = trimmed.length <= MAX_KEY_LEN && trimmed.all { c -> c.code in 0x21..0x7E && c !in ";=:\"'" }
        if (!validChars) {
            if (listOf("bearer ", "session", "oauth", "cookie").any(lower::contains)) {
                throw RustLiveVoiceError.AuthRejected("consumer_oauth_rejected", "consumer OAuth/session tokens are not allowed")
            }
            throw RustLiveVoiceError.InvalidInput("apiKey", "invalid format")
        }
        if (FORBIDDEN_OAUTH_PREFIXES.any(lower::startsWith) || (spec.slug != "gemini" && lower.startsWith("aq."))) {
            throw RustLiveVoiceError.AuthRejected("consumer_oauth_rejected", "consumer OAuth/JWT tokens are not allowed")
        }
        if (trimmed.length < MIN_KEY_LEN) throw RustLiveVoiceError.InvalidInput("apiKey", "too short")
        return synchronized(lock) {
            envLocked(
                JSONObject().put("valid", true).put("provider", spec.slug).put("label", spec.label)
                    .put("officialHost", spec.officialHost).put("authHeaderName", spec.authHeaderName)
                    .put("usesBearerPrefix", spec.usesBearerPrefix).put("consumerOauthProxyingAllowed", false),
            )
        }
    }

    override fun validateProviderUrlJson(provider: String, url: String): FfiLiveVoiceEnvelope {
        val spec = parseProvider(provider)
        val uri = runCatching { URI(url.trim()) }.getOrNull() ?: throw RustLiveVoiceError.InvalidInput("url", "malformed URI")
        val scheme = uri.scheme?.lowercase(Locale.ROOT).orEmpty()
        if (scheme != "https" && scheme != "wss") throw RustLiveVoiceError.AuthRejected("insecure_scheme", "provider URL must use https or wss")
        if (uri.rawUserInfo != null) throw RustLiveVoiceError.AuthRejected("userinfo_rejected", "provider URL must not embed credentials")
        if (uri.host?.lowercase(Locale.ROOT).orEmpty() != spec.officialHost) throw RustLiveVoiceError.AuthRejected("untrusted_host", "host does not match pinned official provider host")
        return synchronized(lock) { envLocked(JSONObject().put("valid", true).put("provider", spec.slug).put("officialHost", spec.officialHost).put("normalizedUrl", uri.toString())) }
    }

    override fun buildByokRequestJson(requestJson: String): FfiLiveVoiceEnvelope {
        val cmd = JSONObject(requestJson)
        val payload = when (cmd.optString("kind").trim()) {
            "providers" -> JSONObject().put("request", JSONObject().put("method", "GET").put("path", LIVE_BYOK_PROVIDERS_PATH))
            "settings_put" -> JSONObject().put("request", JSONObject().put("method", "PUT").put("path", LIVE_BYOK_SETTINGS_PATH).put("bodyJson", (cmd.optJSONObject("settings") ?: JSONObject()).toString()))
            "key_put" -> {
                val spec = parseProvider(cmd.optString("provider"))
                val rawKey = cmd.optString("apiKey").also { validateByokKeyJson(spec.slug, it) }
                JSONObject().put("containsSecret", true).put("request", JSONObject().put("method", "PUT").put("path", "$LIVE_BYOK_PROVIDERS_PATH/${spec.slug}/key").put("bodyJson", JSONObject().put("apiKey", rawKey).toString()))
            }
            "key_delete" -> parseProvider(cmd.optString("provider")).let { JSONObject().put("request", JSONObject().put("method", "DELETE").put("path", "$LIVE_BYOK_PROVIDERS_PATH/${it.slug}/key")) }
            "voices" -> parseProvider(cmd.optString("provider")).let { JSONObject().put("request", JSONObject().put("method", "GET").put("path", "$LIVE_BYOK_PROVIDERS_PATH/${it.slug}/voices")) }
            else -> throw RustLiveVoiceError.InvalidInput("kind", "unsupported BYOK request command")
        }
        return synchronized(lock) { envLocked(payload) }
    }

    override fun buildVoiceHttpRequestJson(requestJson: String): FfiLiveVoiceEnvelope {
        val cmd = JSONObject(requestJson)
        val payload = when (cmd.optString("kind").trim()) {
            "live_v2_capabilities" -> JSONObject().put("request", JSONObject().put("method", "GET").put("path", LIVE_V2_CAPABILITIES_PATH))
            "live_v2_start" -> JSONObject().put("request", JSONObject().put("method", "POST").put("path", LIVE_V2_SESSIONS_PATH).put("bodyJson", (cmd.optJSONObject("request") ?: JSONObject()).toString()))
            "voice_prewarm" -> JSONObject().put("request", JSONObject().put("method", "POST").put("path", "/api/voice/prewarm"))
            "voice_transcribe" -> JSONObject().put("request", JSONObject().put("method", "POST").put("path", "/api/voice/transcribe"))
            "normalize_route" -> {
                val p = cmd.optString("path").trim()
                val norm = when {
                    p.startsWith("/api/voice/live-v2/") -> "/api/speech/live/v2/" + p.removePrefix("/api/voice/live-v2/")
                    p.startsWith("/api/speech/live/") || p.startsWith("/api/voice/") -> p
                    else -> throw RustLiveVoiceError.InvalidInput("path", "unsupported voice route path")
                }
                JSONObject().put("path", norm)
            }
            "target_ref" -> {
                val ref = computeTargetRef(cmd.optString("threadId", ""), cmd.optStringOrNull("botId"))
                    ?: throw RustLiveVoiceError.InvalidInput("target_ref", "invalid threadId or botId")
                JSONObject().put("targetRef", ref)
            }
            else -> throw RustLiveVoiceError.InvalidInput("kind", "unsupported voice HTTP command")
        }
        return synchronized(lock) { envLocked(payload) }
    }

    override fun parseVoiceHttpResponseJson(kind: String, statusCode: Int, bodyJson: String): FfiLiveVoiceEnvelope {
        if (statusCode !in 200..299) throw RustLiveVoiceError.ProtocolError("http_$statusCode", "HTTP status $statusCode")
        val root = runCatching { JSONObject(bodyJson) }.getOrElse { throw RustLiveVoiceError.ProtocolError("invalid_json", "malformed JSON") }
        val payload = when (kind.trim()) {
            "voice_prewarm" -> JSONObject().put("prewarm", JSONObject().put("ok", root.optBoolean("ok", true)).put("ready", root.optBoolean("ready", false)))
            "voice_transcribe" -> JSONObject().put("transcript", JSONObject().put("text", root.optString("text", "").trim()))
            "live_v2_capabilities" -> LiveVoiceV2Codec.decodeCapabilities(bodyJson)?.let { JSONObject().put("usable", it.isUsable).put("capabilities", root) } ?: throw RustLiveVoiceError.ProtocolError("invalid_capabilities", "invalid capabilities")
            "live_v2_started" -> { LiveVoiceV2Codec.decodeStartedSession(bodyJson) ?: throw RustLiveVoiceError.ProtocolError("invalid_started", "invalid started"); JSONObject().put("started", root) }
            "byok_config_snapshot" -> { LiveVoiceV2Codec.decodeByokConfigSnapshot(bodyJson).getOrElse { throw RustLiveVoiceError.ProtocolError("invalid_byok_snapshot", "invalid snapshot") }; JSONObject().put("snapshot", root) }
            "byok_provider_voices" -> JSONObject().put("voices", root.optJSONArray("voices") ?: JSONArray())
            else -> throw RustLiveVoiceError.InvalidInput("kind", "unsupported response kind")
        }
        return synchronized(lock) { envLocked(payload) }
    }

    override fun dispatchEventJson(eventJson: String): FfiLiveVoiceEnvelope {
        val ev = JSONObject(eventJson)
        val type = ev.optString("type").trim()
        return synchronized(lock) {
            val actions = JSONArray()
            when (type) {
                "begin_connect" -> { targetRef = ev.optStringOrNull("targetRef") ?: targetRef; activeProvider = ev.optStringOrNull("provider") ?: activeProvider; currentState = RustLiveVoiceState.CONNECTING }
                "session_started" -> { sessionId = ev.optJSONObject("started")?.optStringOrNull("sessionId") ?: sessionId; lastSeq = 0L }
                "media_connected" -> { micActive = true; currentState = RustLiveVoiceState.LISTENING }
                "set_muted" -> muted = ev.optBoolean("muted", false)
                "reconnecting" -> { micActive = false; currentState = RustLiveVoiceState.RECONNECTING; actions.put("teardown_microphone") }
                "failed" -> { micActive = false; activeOutputGeneration = null; currentState = RustLiveVoiceState.FAILED; actions.put("teardown_microphone").put("cut_local_audio") }
                else -> throw RustLiveVoiceError.InvalidInput("type", "unsupported event `$type`")
            }
            currentRevision++
            envLocked(JSONObject().put("state", currentState.name.lowercase(Locale.ROOT)).put("micActive", micActive).put("actions", actions))
        }
    }

    override fun triggerBargeIn(reason: String?): FfiLiveVoiceEnvelope = synchronized(lock) {
        activeOutputGeneration = null; currentState = RustLiveVoiceState.INTERRUPTED; currentRevision++
        envLocked(JSONObject().put("state", "interrupted").put("actions", JSONArray().put("cut_local_audio")).apply { reason?.let { put("reason", it) } })
    }

    override fun onAppBackgrounded(): FfiLiveVoiceEnvelope = teardownLocked("app_backgrounded")
    override fun onAppInactive(): FfiLiveVoiceEnvelope = teardownLocked("app_inactive")
    override fun endSession(reason: String?): FfiLiveVoiceEnvelope = teardownLocked(reason ?: "user_end")

    private fun teardownLocked(reason: String): FfiLiveVoiceEnvelope = synchronized(lock) {
        micActive = false; activeOutputGeneration = null; sessionId = null; currentState = RustLiveVoiceState.ENDED; currentRevision++
        envLocked(JSONObject().put("state", "ended").put("micActive", false).put("reason", reason).put("actions", JSONArray().put("teardown_microphone").put("cut_local_audio")))
    }

    override fun ingestServerFrame(rawJson: String, nowMs: Long): FfiLiveVoiceEnvelope = synchronized(lock) {
        val frame = JSONObject(rawJson)
        val seq = frame.optLong("seq", lastSeq); if (seq > lastSeq) lastSeq = seq
        val payload = frame.optJSONObject("payload") ?: JSONObject()
        val actions = JSONArray()
        when (payload.optString("kind")) {
            "phase" -> {
                val input = payload.optString("input"); val output = payload.optString("output")
                activeOutputGeneration = if (output == "playing") payload.optStringOrNull("outputGeneration") else null
                if (output == "cut") actions.put("cut_local_audio")
                currentState = when { input == "speech" -> RustLiveVoiceState.LISTENING; output == "playing" -> RustLiveVoiceState.SPEAKING; output == "thinking" -> RustLiveVoiceState.THINKING; else -> RustLiveVoiceState.LISTENING }
            }
            "closed" -> { micActive = false; activeOutputGeneration = null; currentState = RustLiveVoiceState.ENDED; actions.put("teardown_microphone").put("cut_local_audio") }
        }
        currentRevision++
        envLocked(JSONObject().put("state", currentState.name.lowercase(Locale.ROOT)).put("seq", lastSeq).put("actions", actions))
    }

    override fun setMuted(muted: Boolean): FfiLiveVoiceEnvelope = synchronized(lock) {
        this.muted = muted; currentRevision++
        envLocked(JSONObject().put("muted", muted))
    }

    companion object {
        private const val MIN_KEY_LEN = 20
        private const val MAX_KEY_LEN = 512
        private val FORBIDDEN_OAUTH_PREFIXES = listOf("eyj", "sess-", "rt_", "1//", "ya29.", "oauth", "at_", "gho_")
        private val CANONICAL_PROVIDERS = listOf(
            ByokProviderSpec("elevenlabs", "ElevenLabs", "api.elevenlabs.io", "xi-api-key", false),
            ByokProviderSpec("openai", "OpenAI", "api.openai.com", "authorization", true),
            ByokProviderSpec("gemini", "Gemini", "generativelanguage.googleapis.com", "x-goog-api-key", false),
            ByokProviderSpec("xai", "Grok (xAI)", "api.x.ai", "authorization", true),
        )
        private val PROVIDER_SPECS = buildMap { CANONICAL_PROVIDERS.forEach { put(it.slug, it) }; put("grok", CANONICAL_PROVIDERS.last()) }

        private fun computeTargetRef(threadId: String, botId: String?): String? {
            fun valid(p: String) = p.isNotEmpty() && p.trim() == p && !p.contains(':')
            val ref = when {
                botId == null -> if (valid(threadId)) "thread:$threadId" else return null
                !valid(botId) -> return null
                threadId.isEmpty() -> "bot:$botId"
                !valid(threadId) -> return null
                else -> "bot:$botId:thread:$threadId"
            }
            return ref.takeIf { withinCodePoints(it, LIVE_V2_MAX_ID) }
        }
    }
}
