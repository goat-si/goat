package si.goat.mobile.features.settings.pages

import org.json.JSONArray
import org.json.JSONObject
import java.net.URLEncoder
import java.util.Locale

/**
 * Live Voice (BYOK) models and JSON codec (RN `LiveVoiceSettingsSection.tsx` & `liveVoiceByokApi.ts`,
 * PR #6862 parity). Plaintext API keys are NEVER persisted on the phone; they are sent write-only
 * over Noise-encrypted Pen HTTP into the paired host's encrypted secrets vault.
 */
enum class LiveVoiceByokProvider(val wire: String, val displayLabel: String) {
    OPENAI("openai", "OpenAI"),
    ELEVENLABS("elevenlabs", "ElevenLabs"),
    GEMINI("gemini", "Gemini"),
    XAI("xai", "Grok"),
    ;

    companion object {
        fun fromWire(raw: String?): LiveVoiceByokProvider? {
            val normalized = raw?.trim()?.lowercase(Locale.US) ?: return null
            return entries.firstOrNull { it.wire == normalized }
        }
    }
}

enum class LiveVoiceHearingProvider(val wire: String, val displayLabel: String) {
    LOCAL("local", "Local"),
    ELEVENLABS("elevenlabs", "ElevenLabs"),
    OPENAI("openai", "OpenAI"),
    GEMINI("gemini", "Gemini"),
    XAI("xai", "Grok"),
    ;

    fun byokProvider(): LiveVoiceByokProvider? = when (this) {
        LOCAL -> null
        ELEVENLABS -> LiveVoiceByokProvider.ELEVENLABS
        OPENAI -> LiveVoiceByokProvider.OPENAI
        GEMINI -> LiveVoiceByokProvider.GEMINI
        XAI -> LiveVoiceByokProvider.XAI
    }

    companion object {
        fun fromWire(raw: String?): LiveVoiceHearingProvider {
            val normalized = raw?.trim()?.lowercase(Locale.US) ?: return LOCAL
            return entries.firstOrNull { it.wire == normalized } ?: LOCAL
        }
    }
}

enum class LiveVoiceSpeakingProvider(val wire: String, val displayLabel: String) {
    AUTO("auto", "Auto"),
    DEVICE("device", "Device"),
    ELEVENLABS("elevenlabs", "ElevenLabs"),
    OPENAI("openai", "OpenAI"),
    GEMINI("gemini", "Gemini"),
    XAI("xai", "Grok"),
    ;

    fun byokProvider(): LiveVoiceByokProvider? = when (this) {
        AUTO, DEVICE -> null
        ELEVENLABS -> LiveVoiceByokProvider.ELEVENLABS
        OPENAI -> LiveVoiceByokProvider.OPENAI
        GEMINI -> LiveVoiceByokProvider.GEMINI
        XAI -> LiveVoiceByokProvider.XAI
    }

    companion object {
        fun fromWire(raw: String?): LiveVoiceSpeakingProvider {
            val normalized = raw?.trim()?.lowercase(Locale.US) ?: return AUTO
            return entries.firstOrNull { it.wire == normalized } ?: AUTO
        }
    }
}

enum class LiveVoiceKeySource(val wire: String, val statusLabel: String) {
    NONE("none", "Not configured"),
    VAULT("vault", "Stored in vault"),
    ENV("env", "From environment"),
    ;

    companion object {
        fun fromWire(raw: String?): LiveVoiceKeySource {
            val normalized = raw?.trim()?.lowercase(Locale.US) ?: return NONE
            return entries.firstOrNull { it.wire == normalized } ?: NONE
        }
    }
}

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
    val supportsRealtime: Boolean = false,
    val supportsStt: Boolean = true,
    val supportsTts: Boolean = true,
    val defaultVoice: String = "",
    val voices: List<LiveVoiceVoiceOption> = emptyList(),
    val reason: String? = null,
)

data class LiveVoiceSettings(
    val hearingProvider: LiveVoiceHearingProvider = LiveVoiceHearingProvider.LOCAL,
    val speakingProvider: LiveVoiceSpeakingProvider = LiveVoiceSpeakingProvider.AUTO,
    val voices: Map<String, String> = emptyMap(),
    val models: Map<String, String> = emptyMap(),
)

data class LiveVoiceByokConfigSnapshot(
    val consumerOauthProxyingAllowed: Boolean = false,
    val providers: List<LiveVoiceProviderStatus> = emptyList(),
    val settings: LiveVoiceSettings = LiveVoiceSettings(),
)

object LiveVoiceByokPaths {
    const val PROVIDERS = "/api/speech/live/providers"
    const val SETTINGS = "/api/speech/live/settings"

    fun providerKey(provider: LiveVoiceByokProvider): String =
        "/api/speech/live/providers/${URLEncoder.encode(provider.wire, "UTF-8")}/key"

    fun providerVoices(provider: LiveVoiceByokProvider): String =
        "/api/speech/live/providers/${URLEncoder.encode(provider.wire, "UTF-8")}/voices"
}

object LiveVoiceByokCodec {
    const val SECTION_TITLE = "Live Voice (BYOK)"
    const val VAULT_FOOTER =
        "API keys are encrypted in your host's secrets vault and never stored on this phone. Configure ElevenLabs, OpenAI, Gemini, or Grok to use Live Voice without ChatGPT sign-in or a local speech model."

    /**
     * Parses `LiveVoiceByokConfigSnapshot` enforcing the structural security invariant
     * `consumerOauthProxyingAllowed === false` (RN `liveVoiceByokApi.ts:15-24`).
     */
    fun parseSnapshot(raw: String): LiveVoiceByokConfigSnapshot? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        if (!root.has("consumerOauthProxyingAllowed") || root.optBoolean("consumerOauthProxyingAllowed", true)) {
            return null
        }
        val providersArr = root.optJSONArray("providers") ?: return null
        val settingsObj = root.optJSONObject("settings") ?: return null
        val providers = buildList(providersArr.length()) {
            for (i in 0 until providersArr.length()) {
                val p = providersArr.optJSONObject(i) ?: continue
                val slug = LiveVoiceByokProvider.fromWire(p.optString("provider")) ?: continue
                val label = p.optString("label").trim().ifEmpty { slug.displayLabel }
                val voices = parseVoicesArray(p.optJSONArray("voices"))
                val reason = if (p.isNull("reason")) null else p.optString("reason").trim().ifEmpty { null }
                add(
                    LiveVoiceProviderStatus(
                        provider = slug,
                        label = label,
                        hasStoredKey = p.optBoolean("hasStoredKey", false),
                        keySource = LiveVoiceKeySource.fromWire(p.optString("keySource")),
                        ready = p.optBoolean("ready", false),
                        supportsRealtime = p.optBoolean("supportsRealtime", false),
                        supportsStt = p.optBoolean("supportsStt", true),
                        supportsTts = p.optBoolean("supportsTts", true),
                        defaultVoice = p.optString("defaultVoice").trim(),
                        voices = voices,
                        reason = reason,
                    ),
                )
            }
        }
        val settings = LiveVoiceSettings(
            hearingProvider = LiveVoiceHearingProvider.fromWire(settingsObj.optString("hearingProvider")),
            speakingProvider = LiveVoiceSpeakingProvider.fromWire(settingsObj.optString("speakingProvider")),
            voices = parseStringMap(settingsObj.optJSONObject("voices")),
            models = parseStringMap(settingsObj.optJSONObject("models")),
        )
        return LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed = false,
            providers = providers,
            settings = settings,
        )
    }

    fun parseVoices(raw: String): List<LiveVoiceVoiceOption> {
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return emptyList()
        return parseVoicesArray(arr)
    }

    private fun parseVoicesArray(arr: JSONArray?): List<LiveVoiceVoiceOption> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val item = arr.optJSONObject(i) ?: continue
                val id = item.optString("id").trim()
                val name = item.optString("name").trim()
                if (id.isEmpty() || name.isEmpty()) continue
                val category = if (item.isNull("category")) null else item.optString("category").trim().ifEmpty { null }
                add(LiveVoiceVoiceOption(id = id, name = name, category = category))
            }
        }
    }

    private fun parseStringMap(obj: JSONObject?): Map<String, String> {
        if (obj == null) return emptyMap()
        val out = LinkedHashMap<String, String>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val k = keys.next()
            if (obj.isNull(k)) continue
            val v = obj.optString(k).trim()
            if (k.isNotBlank() && v.isNotBlank()) out[k] = v
        }
        return out
    }

    fun encodeSettings(settings: LiveVoiceSettings): JSONObject = JSONObject().apply {
        put("hearingProvider", settings.hearingProvider.wire)
        put("speakingProvider", settings.speakingProvider.wire)
        put("voices", JSONObject().apply {
            for ((k, v) in settings.voices) {
                if (v.isNotBlank()) put(k, v.trim())
            }
        })
        put("models", JSONObject().apply {
            for ((k, v) in settings.models) {
                if (v.isNotBlank()) put(k, v.trim())
            }
        })
    }

    fun previewDefaultSnapshot(): LiveVoiceByokConfigSnapshot = LiveVoiceByokConfigSnapshot(
        consumerOauthProxyingAllowed = false,
        providers = listOf(
            LiveVoiceProviderStatus(
                provider = LiveVoiceByokProvider.ELEVENLABS,
                label = "ElevenLabs",
                hasStoredKey = false,
                keySource = LiveVoiceKeySource.NONE,
                ready = false,
                defaultVoice = "rachel",
                voices = listOf(
                    LiveVoiceVoiceOption("rachel", "Rachel"),
                    LiveVoiceVoiceOption("adam", "Adam"),
                ),
            ),
            LiveVoiceProviderStatus(
                provider = LiveVoiceByokProvider.OPENAI,
                label = "OpenAI",
                hasStoredKey = false,
                keySource = LiveVoiceKeySource.NONE,
                ready = false,
                supportsRealtime = true,
                defaultVoice = "alloy",
                voices = listOf(
                    LiveVoiceVoiceOption("alloy", "Alloy"),
                    LiveVoiceVoiceOption("verse", "Verse"),
                ),
            ),
            LiveVoiceProviderStatus(
                provider = LiveVoiceByokProvider.GEMINI,
                label = "Gemini",
                hasStoredKey = false,
                keySource = LiveVoiceKeySource.NONE,
                ready = false,
                defaultVoice = "kore",
                voices = listOf(LiveVoiceVoiceOption("kore", "Kore")),
            ),
            LiveVoiceProviderStatus(
                provider = LiveVoiceByokProvider.XAI,
                label = "Grok",
                hasStoredKey = false,
                keySource = LiveVoiceKeySource.NONE,
                ready = false,
                defaultVoice = "ara",
                voices = listOf(LiveVoiceVoiceOption("ara", "Ara")),
            ),
        ),
        settings = LiveVoiceSettings(),
    )
}
