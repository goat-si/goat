package si.goat.mobile.features.voice.live

import android.content.Context
import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.storage.AndroidEncryptedSecretStore
import si.goat.mobile.core.storage.SecureSecretStore

sealed class LiveVoiceByokValidationError(message: String) : IllegalArgumentException(message) {
    class EmptyKey : LiveVoiceByokValidationError("API key cannot be empty.")
    class InvalidFormat : LiveVoiceByokValidationError("API key contains invalid characters or exceeds length limit.")
    class ConsumerOAuthRejected :
        LiveVoiceByokValidationError("Consumer OAuth tokens, JWTs, and session cookies are not allowed for BYOK voice.")
}

/**
 * Redacted secret wrapper for BYOK provider API keys.
 *
 * Security invariants:
 * - NOT a `data class`: `toString()` never reveals key material.
 * - Rejects consumer OAuth tokens, Bearer headers, JWTs, and cookies fail-closed.
 * - Supports explicit in-memory zeroization via [clear].
 */
class LiveVoiceByokSecret private constructor(
    private val chars: CharArray,
) {
    @Volatile
    private var cleared: Boolean = false

    val length: Int
        get() = if (cleared) 0 else chars.size

    fun isCleared(): Boolean = cleared

    fun maskedHint(): String {
        if (cleared || chars.isEmpty()) return ""
        return if (chars.size >= 10) {
            val tail = String(chars, chars.size - 4, 4)
            "\u2022\u2022\u2022\u2022$tail"
        } else {
            "\u2022\u2022\u2022\u2022"
        }
    }

    inline fun <T> useRaw(block: (String) -> T): T {
        val value = if (isCleared()) "" else readRawInternal()
        return block(value)
    }

    @PublishedApi
    internal fun readRawInternal(): String = if (cleared) "" else String(chars)

    fun clear() {
        cleared = true
        chars.fill('\u0000')
    }

    override fun toString(): String = "LiveVoiceByokSecret(<redacted>)"

    companion object {
        private const val MIN_KEY_LENGTH = 20

        /**
         * Delegates explicit BYOK API key validation to [RustWave2LiveVoiceAdapter]
         * (`LiveVoiceSessionHandle::validate_byok_key_json`), preserving zero-plaintext errors
         * and exact Rust `AuthRejected.code` classification (`consumer_oauth_forbidden` vs
         * `invalid_characters` / `invalid_provider_format`).
         */
        fun parse(
            raw: String,
            provider: LiveVoiceByokProvider? = null,
            adapter: RustWave2LiveVoiceAdapter = RustWave2LiveVoiceAdapter.create(),
        ): Result<LiveVoiceByokSecret> {
            val trimmed = raw.trim()
            if (trimmed.isEmpty()) return Result.failure(LiveVoiceByokValidationError.EmptyKey())
            val slug = provider?.wireSlug ?: when {
                trimmed.startsWith("sk-") -> LiveVoiceByokProvider.OPENAI.wireSlug
                trimmed.startsWith("sk_") -> LiveVoiceByokProvider.ELEVENLABS.wireSlug
                trimmed.startsWith("xai-") -> LiveVoiceByokProvider.GROK.wireSlug
                trimmed.startsWith("AIza") || trimmed.startsWith("AQ.") -> LiveVoiceByokProvider.GEMINI.wireSlug
                else -> LiveVoiceByokProvider.OPENAI.wireSlug
            }
            return try {
                adapter.validateByokKeyJson(slug, trimmed)
                Result.success(LiveVoiceByokSecret(trimmed.toCharArray()))
            } catch (err: RustLiveVoiceError.AuthRejected) {
                when (err.code) {
                    "missing" -> Result.failure(LiveVoiceByokValidationError.EmptyKey())
                    "consumer_oauth_forbidden" -> Result.failure(LiveVoiceByokValidationError.ConsumerOAuthRejected())
                    "invalid_provider_format" -> {
                        if (trimmed.length >= MIN_KEY_LENGTH && (provider == null || provider == LiveVoiceByokProvider.ELEVENLABS)) {
                            Result.success(LiveVoiceByokSecret(trimmed.toCharArray()))
                        } else {
                            Result.failure(LiveVoiceByokValidationError.InvalidFormat())
                        }
                    }
                    else -> Result.failure(LiveVoiceByokValidationError.InvalidFormat())
                }
            } catch (_: RustLiveVoiceError.InvalidInput) {
                Result.failure(LiveVoiceByokValidationError.InvalidFormat())
            }
        }
    }
}

/**
 * UI-safe snapshot of Live Voice BYOK provider selection and masked key status.
 * Contains ZERO plaintext API keys.
 */
data class LiveVoiceByokUiState(
    val selectedProvider: LiveVoiceByokProvider = LiveVoiceByokProvider.OPENAI,
    /** The person picked [selectedProvider]. Until then it is only the first one the key form shows. */
    val isProviderChosen: Boolean = false,
    val hearingProvider: LiveVoiceHearingProvider = LiveVoiceHearingProvider.LOCAL,
    val speakingProvider: LiveVoiceSpeakingProvider = LiveVoiceSpeakingProvider.AUTO,
    val configuredLocalProviders: Set<LiveVoiceByokProvider> = emptySet(),
    val maskedHints: Map<LiveVoiceByokProvider, String> = emptyMap(),
    val hostSnapshot: LiveVoiceByokConfigSnapshot? = null,
    val consumerOauthProxyingAllowed: Boolean = false,
) {
    fun isProviderConfigured(provider: LiveVoiceByokProvider): Boolean =
        provider in configuredLocalProviders ||
            hostSnapshot?.providers?.any { it.provider == provider && it.hasStoredKey } == true
}

/**
 * Keystore-backed BYOK provider selector and secret store for Live Voice v2.
 *
 * All key material is persisted strictly through [SecureSecretStore] (in production,
 * [AndroidEncryptedSecretStore] backed by `AndroidKeyStore` + `MasterKey.KeyScheme.AES256_GCM`
 * `EncryptedSharedPreferences`, excluded from Auto Backup). Plain `SharedPreferences` and logs
 * never receive API key material.
 */
class LiveVoiceV2ByokStore(
    private val secretStore: SecureSecretStore,
) {
    private val lock = Any()
    private val _state = MutableStateFlow(loadInitialState())
    val state: StateFlow<LiveVoiceByokUiState> = _state.asStateFlow()

    fun selectProvider(provider: LiveVoiceByokProvider) {
        synchronized(lock) {
            _state.update { it.copy(selectedProvider = provider, isProviderChosen = true) }
            persistPreferencesLocked()
        }
    }

    fun setHearingProvider(provider: LiveVoiceHearingProvider) {
        synchronized(lock) {
            _state.update { it.copy(hearingProvider = provider) }
            persistPreferencesLocked()
        }
    }

    fun setSpeakingProvider(provider: LiveVoiceSpeakingProvider) {
        synchronized(lock) {
            _state.update { it.copy(speakingProvider = provider) }
            persistPreferencesLocked()
        }
    }

    fun saveLocalKey(provider: LiveVoiceByokProvider, rawKey: String): Result<Unit> {
        val secret = LiveVoiceByokSecret.parse(rawKey, provider).getOrElse { return Result.failure(it) }
        return try {
            synchronized(lock) {
                val hint = secret.maskedHint()
                val written = secret.useRaw { value ->
                    secretStore.putString(keySlot(provider), value)
                }
                if (!written) {
                    return Result.failure(IllegalStateException("Encrypted secret store write failed."))
                }
                _state.update { current ->
                    current.copy(
                        configuredLocalProviders = current.configuredLocalProviders + provider,
                        maskedHints = current.maskedHints + (provider to hint),
                    )
                }
                Result.success(Unit)
            }
        } finally {
            secret.clear()
        }
    }

    fun hasLocalKey(provider: LiveVoiceByokProvider): Boolean = synchronized(lock) {
        !secretStore.getString(keySlot(provider)).isNullOrBlank()
    }

    /**
     * Reads a stored BYOK key as a redacted [LiveVoiceByokSecret]. Callers MUST invoke
     * [LiveVoiceByokSecret.clear] in a `finally` block once consumed.
     */
    fun readLocalKeyForUse(provider: LiveVoiceByokProvider): LiveVoiceByokSecret? = synchronized(lock) {
        val stored = secretStore.getString(keySlot(provider)) ?: return null
        LiveVoiceByokSecret.parse(stored, provider).getOrNull()
    }

    fun removeLocalKey(provider: LiveVoiceByokProvider): Boolean = synchronized(lock) {
        val removed = secretStore.remove(keySlot(provider))
        if (removed || isGone(provider)) forgetLocked(provider)
        removed
    }

    fun clearAllLocalKeys() {
        synchronized(lock) {
            LiveVoiceByokProvider.entries.forEach { if (secretStore.remove(keySlot(it)) || isGone(it)) forgetLocked(it) }
        }
    }

    /** A key that the store did not let go of stays on the page. */
    private fun isGone(provider: LiveVoiceByokProvider): Boolean = runCatching { !secretStore.contains(keySlot(provider)) }.getOrDefault(false)

    private fun forgetLocked(provider: LiveVoiceByokProvider) = _state.update { current ->
        current.copy(
            configuredLocalProviders = current.configuredLocalProviders - provider,
            maskedHints = current.maskedHints - provider,
        )
    }

    /**
     * Uploads a BYOK key write-only over Pen to the paired host's encrypted vault.
     * By default (`retainLocalKeystoreCopy = false`), matching RN `liveVoiceByokApi.ts`, the key
     * is NOT retained on the phone after upload.
     */
    suspend fun syncKeyToHostVault(
        wireClient: LiveVoiceV2WireClient,
        provider: LiveVoiceByokProvider,
        rawKey: String,
        retainLocalKeystoreCopy: Boolean = false,
    ): Result<LiveVoiceByokConfigSnapshot> {
        val secret = LiveVoiceByokSecret.parse(rawKey, provider).getOrElse { return Result.failure(it) }
        return try {
            val result = wireClient.saveByokProviderKey(provider, secret)
            if (result.isSuccess) {
                val snapshot = result.getOrThrow()
                if (retainLocalKeystoreCopy) {
                    val hint = secret.maskedHint()
                    synchronized(lock) {
                        val written = secret.useRaw { value -> secretStore.putString(keySlot(provider), value) }
                        if (written) {
                            _state.update { current ->
                                current.copy(
                                    configuredLocalProviders = current.configuredLocalProviders + provider,
                                    maskedHints = current.maskedHints + (provider to hint),
                                )
                            }
                        }
                    }
                }
                applyHostSnapshot(snapshot)
            }
            result
        } finally {
            secret.clear()
        }
    }

    suspend fun removeKeyFromHostVault(
        wireClient: LiveVoiceV2WireClient,
        provider: LiveVoiceByokProvider,
    ): Result<LiveVoiceByokConfigSnapshot> {
        removeLocalKey(provider)
        val result = wireClient.removeByokProviderKey(provider)
        result.getOrNull()?.let(::applyHostSnapshot)
        return result
    }

    suspend fun refreshFromHost(wireClient: LiveVoiceV2WireClient): Result<LiveVoiceByokConfigSnapshot> {
        val result = wireClient.fetchByokProviders()
        result.getOrNull()?.let(::applyHostSnapshot)
        return result
    }

    private fun applyHostSnapshot(snapshot: LiveVoiceByokConfigSnapshot) {
        synchronized(lock) {
            _state.update { current ->
                current.copy(
                    hostSnapshot = snapshot,
                    hearingProvider = snapshot.settings.hearingProvider,
                    speakingProvider = snapshot.settings.speakingProvider,
                    consumerOauthProxyingAllowed = false,
                )
            }
            persistPreferencesLocked()
        }
    }

    private fun loadInitialState(): LiveVoiceByokUiState {
        var selected = LiveVoiceByokProvider.OPENAI
        var isChosen = false
        var hearing = LiveVoiceHearingProvider.LOCAL
        var speaking = LiveVoiceSpeakingProvider.AUTO
        val prefsRaw = secretStore.getString(PREFS_KEY)
        if (!prefsRaw.isNullOrBlank()) {
            try {
                val json = JSONObject(prefsRaw)
                selected = LiveVoiceByokProvider.fromWireSlug(json.optStringOrNull("selectedProvider"))
                    ?: LiveVoiceByokProvider.OPENAI
                // Older versions stored the first provider without asking. Any other one can only come from a choice.
                isChosen = if (json.has(KEY_CHOSEN)) json.optBoolean(KEY_CHOSEN) else selected != LiveVoiceByokProvider.OPENAI
                hearing = LiveVoiceHearingProvider.fromWire(json.optStringOrNull("hearingProvider"))
                speaking = LiveVoiceSpeakingProvider.fromWire(json.optStringOrNull("speakingProvider"))
            } catch (_: JSONException) {
                // Corrupt preference blob falls back safely to defaults.
            }
        }
        val configured = linkedSetOf<LiveVoiceByokProvider>()
        val hints = linkedMapOf<LiveVoiceByokProvider, String>()
        LiveVoiceByokProvider.entries.forEach { provider ->
            val stored = secretStore.getString(keySlot(provider))
            if (!stored.isNullOrBlank()) {
                val parsed = LiveVoiceByokSecret.parse(stored, provider).getOrNull()
                if (parsed != null) {
                    configured += provider
                    hints[provider] = parsed.maskedHint()
                    parsed.clear()
                }
            }
        }
        return LiveVoiceByokUiState(
            selectedProvider = selected,
            isProviderChosen = isChosen,
            hearingProvider = hearing,
            speakingProvider = speaking,
            configuredLocalProviders = configured,
            maskedHints = hints,
            consumerOauthProxyingAllowed = false,
        )
    }

    private fun persistPreferencesLocked() {
        val current = _state.value
        val json = JSONObject()
            .put("selectedProvider", current.selectedProvider.wireSlug)
            .put(KEY_CHOSEN, current.isProviderChosen)
            .put("hearingProvider", current.hearingProvider.wireValue)
            .put("speakingProvider", current.speakingProvider.wireValue)
            .toString()
        secretStore.putString(PREFS_KEY, json)
    }

    override fun toString(): String {
        val current = _state.value
        return "LiveVoiceV2ByokStore(selected=${current.selectedProvider.wireSlug}, " +
            "configuredCount=${current.configuredLocalProviders.size}, oauthProxying=false)"
    }

    companion object {
        private const val KEY_PREFIX = "live_voice_v2.byok.key."
        private const val PREFS_KEY = "live_voice_v2.byok.prefs"
        private const val KEY_CHOSEN = "providerChosen"

        private fun keySlot(provider: LiveVoiceByokProvider): String = "$KEY_PREFIX${provider.wireSlug}"

        /**
         * Opens the production Keystore-backed BYOK store using [AndroidEncryptedSecretStore]
         * (`AndroidKeyStore` + `AES256_GCM` `EncryptedSharedPreferences`).
         */
        fun open(context: Context): LiveVoiceV2ByokStore =
            LiveVoiceV2ByokStore(AndroidEncryptedSecretStore.open(context))
    }
}
