package si.goat.mobile.cutover

import android.content.Context
import android.content.SharedPreferences
import android.util.Base64
import org.json.JSONException
import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.PrivateKey
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Lookup abstraction over `AndroidKeyStore` so production code reads hardware-backed keys while
 * unit / Robolectric tests can supply real AES-256 and RSA keys for deterministic verification.
 */
interface KeyStoreLookup {
    fun getSecretKey(alias: String): SecretKey?

    fun getPrivateKey(alias: String): PrivateKey?
}

class AndroidKeyStoreLookup(
    private val providerName: String = ANDROID_KEYSTORE_PROVIDER,
) : KeyStoreLookup {
    private fun loadKeyStore(): KeyStore =
        KeyStore.getInstance(providerName).apply { load(null) }

    override fun getSecretKey(alias: String): SecretKey? {
        val keyStore = loadKeyStore()
        val entry = keyStore.getEntry(alias, null) as? KeyStore.SecretKeyEntry ?: return null
        return entry.secretKey
    }

    override fun getPrivateKey(alias: String): PrivateKey? {
        val keyStore = loadKeyStore()
        val entry = keyStore.getEntry(alias, null) as? KeyStore.PrivateKeyEntry ?: return null
        return entry.privateKey
    }

    companion object {
        const val ANDROID_KEYSTORE_PROVIDER = "AndroidKeyStore"
    }
}

enum class MigrationFailureReason {
    NON_STRING_ENTRY,
    MALFORMED_ENVELOPE,
    UNSUPPORTED_SCHEME,
    INVALID_CRYPTO_PARAMETERS,
    KEY_NOT_FOUND,
    DECRYPTION_FAILED,
    PERSISTENCE_FAILED,
}

data class MigrationFailure(
    val rawPrefKey: String,
    val logicalKey: String,
    val reason: MigrationFailureReason,
    val detail: String,
)

data class MigrationReport(
    val alreadyMigrated: Boolean,
    val markedComplete: Boolean,
    val migratedKeys: List<String>,
    val skippedExistingKeys: List<String>,
    val failures: List<MigrationFailure>,
) {
    val isCleanSuccess: Boolean
        get() = alreadyMigrated || (markedComplete && failures.isEmpty())
}

/**
 * Migrates legacy `expo-secure-store` (~58.0.2 / expo@45be03f) entries from
 * `SharedPreferences("SecureStore", MODE_PRIVATE)` into [SecureSecretStore] without re-pairing.
 *
 * Handles:
 * - Key names `"<service>-<logicalKey>"` (default service `"key_v1"`) and legacy unprefixed
 *   `"<logicalKey>"` (preserving hyphens inside GOAT keys such as `goat.connection-catalog.v1`).
 * - JSON envelopes `{ scheme, usesKeystoreSuffix, keystoreAlias, requireAuthentication, ct, iv, tlen }`
 *   decrypted via `AES/GCM/NoPadding` + `GCMParameterSpec(tlen, Base64.decode(iv))`.
 * - Both suffixed (`AES/GCM/NoPadding:<service>:keystoreUnauthenticated` / `:keystoreAuthenticated`)
 *   and legacy unsuffixed (`AES/GCM/NoPadding:<service>`) AndroidKeyStore aliases.
 * - Legacy `hybrid` (RSA/ECB/PKCS1Padding-wrapped AES key + AES-GCM payload) fallback.
 * - Idempotent completion tracking via [MIGRATION_MARKER_KEY]; legacy `SecureStore` entries are
 *   intentionally left intact for pre-mutation rollback safety (Section 1.3 & 1.4).
 */
class LegacyExpoSecureStoreMigrator(
    private val legacyPrefs: SharedPreferences,
    private val targetStore: SecureSecretStore,
    private val keyStore: KeyStoreLookup = AndroidKeyStoreLookup(),
) {

    fun migrateIfNeeded(
        force: Boolean = false,
        overwriteExisting: Boolean = false,
    ): MigrationReport {
        if (!force && targetStore.getString(MIGRATION_MARKER_KEY) == MARKER_DONE_VALUE) {
            return MigrationReport(
                alreadyMigrated = true,
                markedComplete = true,
                migratedKeys = emptyList(),
                skippedExistingKeys = emptyList(),
                failures = emptyList(),
            )
        }

        val entries = legacyPrefs.all
        if (entries.isEmpty()) {
            val marked = targetStore.putString(MIGRATION_MARKER_KEY, MARKER_DONE_VALUE)
            return MigrationReport(
                alreadyMigrated = false,
                markedComplete = marked,
                migratedKeys = emptyList(),
                skippedExistingKeys = emptyList(),
                failures = if (marked) {
                    emptyList()
                } else {
                    listOf(
                        MigrationFailure(
                            rawPrefKey = MIGRATION_MARKER_KEY,
                            logicalKey = MIGRATION_MARKER_KEY,
                            reason = MigrationFailureReason.PERSISTENCE_FAILED,
                            detail = "Failed to persist migration completion marker.",
                        ),
                    )
                },
            )
        }

        val migrated = mutableListOf<String>()
        val skipped = mutableListOf<String>()
        val failures = mutableListOf<MigrationFailure>()

        for (rawKey in entries.keys.sorted()) {
            val rawValue = entries[rawKey]
            val preliminaryLogicalKey = stripDefaultServicePrefix(rawKey)

            if (rawValue !is String) {
                failures.add(
                    MigrationFailure(
                        rawPrefKey = rawKey,
                        logicalKey = preliminaryLogicalKey,
                        reason = MigrationFailureReason.NON_STRING_ENTRY,
                        detail = "Expected JSON string envelope in SecureStore.",
                    ),
                )
                continue
            }

            val parsed = parseEnvelope(rawKey, rawValue)
            if (parsed is EnvelopeParseResult.Error) {
                failures.add(parsed.failure)
                continue
            }
            val envelope = (parsed as EnvelopeParseResult.Ok).envelope

            if (!overwriteExisting && targetStore.contains(envelope.logicalKey)) {
                skipped.add(envelope.logicalKey)
                continue
            }

            val decrypted = when (envelope.scheme) {
                SCHEME_AES -> decryptAesEnvelope(rawKey, envelope)
                SCHEME_HYBRID -> decryptHybridEnvelope(rawKey, envelope)
                else -> DecryptionResult.Error(
                    MigrationFailure(
                        rawPrefKey = rawKey,
                        logicalKey = envelope.logicalKey,
                        reason = MigrationFailureReason.UNSUPPORTED_SCHEME,
                        detail = "Unsupported expo-secure-store scheme '${envelope.scheme}'.",
                    ),
                )
            }

            when (decrypted) {
                is DecryptionResult.Ok -> {
                    val saved = targetStore.putString(envelope.logicalKey, decrypted.plaintext)
                    if (saved) {
                        migrated.add(envelope.logicalKey)
                    } else {
                        failures.add(
                            MigrationFailure(
                                rawPrefKey = rawKey,
                                logicalKey = envelope.logicalKey,
                                reason = MigrationFailureReason.PERSISTENCE_FAILED,
                                detail = "Target SecureSecretStore rejected write for '${envelope.logicalKey}'.",
                            ),
                        )
                    }
                }

                is DecryptionResult.Error -> failures.add(decrypted.failure)
            }
        }

        val markedComplete = if (failures.isEmpty()) {
            targetStore.putString(MIGRATION_MARKER_KEY, MARKER_DONE_VALUE)
        } else {
            false
        }

        if (failures.isEmpty() && !markedComplete) {
            failures.add(
                MigrationFailure(
                    rawPrefKey = MIGRATION_MARKER_KEY,
                    logicalKey = MIGRATION_MARKER_KEY,
                    reason = MigrationFailureReason.PERSISTENCE_FAILED,
                    detail = "Failed to persist migration completion marker.",
                ),
            )
        }

        return MigrationReport(
            alreadyMigrated = false,
            markedComplete = markedComplete,
            migratedKeys = migrated,
            skippedExistingKeys = skipped,
            failures = failures,
        )
    }

    private data class ParsedEnvelope(
        val logicalKey: String,
        val service: String,
        val scheme: String,
        val ciphertextB64: String,
        val ivB64: String,
        val tagLengthBits: Int,
        val usesKeystoreSuffix: Boolean?,
        val keystoreAlias: String?,
        val requireAuthentication: Boolean,
        val encryptedSymmetricKeyB64: String?,
    )

    private sealed interface EnvelopeParseResult {
        data class Ok(val envelope: ParsedEnvelope) : EnvelopeParseResult
        data class Error(val failure: MigrationFailure) : EnvelopeParseResult
    }

    private sealed interface DecryptionResult {
        data class Ok(val plaintext: String) : DecryptionResult
        data class Error(val failure: MigrationFailure) : DecryptionResult
    }

    private fun parseEnvelope(rawKey: String, rawJson: String): EnvelopeParseResult {
        val json = try {
            JSONObject(rawJson)
        } catch (error: JSONException) {
            return EnvelopeParseResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = stripDefaultServicePrefix(rawKey),
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Malformed JSON envelope: ${error.message}",
                ),
            )
        }

        val scheme = json.optString("scheme", "").trim().lowercase()
        val ct = json.optString("ct", "")
        val iv = json.optString("iv", "")
        val tlen = json.optInt("tlen", DEFAULT_GCM_TAG_BITS)
        val keystoreAlias = json.optString("keystoreAlias", "").trim().ifEmpty { null }
        val usesKeystoreSuffix = if (json.has("usesKeystoreSuffix") && !json.isNull("usesKeystoreSuffix")) {
            json.optBoolean("usesKeystoreSuffix")
        } else {
            null
        }
        val requireAuthentication = json.optBoolean("requireAuthentication", false)
        val encryptedKey = json.optString("ek", "").ifEmpty {
            json.optString("key", "")
        }.ifEmpty { null }

        val (service, logicalKey) = resolveServiceAndLogicalKey(rawKey, keystoreAlias)

        if (scheme.isEmpty() || ct.isEmpty() || iv.isEmpty()) {
            return EnvelopeParseResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = logicalKey,
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Envelope missing required scheme/ct/iv fields.",
                ),
            )
        }

        if (tlen !in VALID_GCM_TAG_BITS) {
            return EnvelopeParseResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid GCM tag length '$tlen' bits.",
                ),
            )
        }

        return EnvelopeParseResult.Ok(
            ParsedEnvelope(
                logicalKey = logicalKey,
                service = service,
                scheme = scheme,
                ciphertextB64 = ct,
                ivB64 = iv,
                tagLengthBits = tlen,
                usesKeystoreSuffix = usesKeystoreSuffix,
                keystoreAlias = keystoreAlias,
                requireAuthentication = requireAuthentication,
                encryptedSymmetricKeyB64 = encryptedKey,
            ),
        )
    }

    private fun decryptAesEnvelope(rawKey: String, envelope: ParsedEnvelope): DecryptionResult {
        val ciphertext = decodeBase64(envelope.ciphertextB64)
            ?: return DecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid Base64 ciphertext.",
                ),
            )
        val iv = decodeBase64(envelope.ivB64)
            ?: return DecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid Base64 IV.",
                ),
            )
        if (iv.isEmpty()) {
            return DecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Empty AES-GCM IV.",
                ),
            )
        }

        val candidates = candidateAesAliases(envelope)
        var foundAnyKey = false
        var lastCryptoError: String? = null

        for (alias in candidates) {
            val secretKey = try {
                keyStore.getSecretKey(alias)
            } catch (error: GeneralSecurityException) {
                lastCryptoError = error.message
                null
            } ?: continue

            foundAnyKey = true
            try {
                val cipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
                cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(envelope.tagLengthBits, iv))
                val plainBytes = cipher.doFinal(ciphertext)
                return DecryptionResult.Ok(String(plainBytes, StandardCharsets.UTF_8))
            } catch (error: AEADBadTagException) {
                lastCryptoError = "AEADBadTagException for alias '$alias'"
            } catch (error: GeneralSecurityException) {
                lastCryptoError = "${error::class.simpleName} for alias '$alias': ${error.message}"
            } catch (error: IllegalArgumentException) {
                lastCryptoError = "${error::class.simpleName} for alias '$alias': ${error.message}"
            }
        }

        return DecryptionResult.Error(
            MigrationFailure(
                rawPrefKey = rawKey,
                logicalKey = envelope.logicalKey,
                reason = if (foundAnyKey) {
                    MigrationFailureReason.DECRYPTION_FAILED
                } else {
                    MigrationFailureReason.KEY_NOT_FOUND
                },
                detail = lastCryptoError
                    ?: "No AndroidKeyStore AES key found for candidates: ${candidates.joinToString()}",
            ),
        )
    }

    private fun decryptHybridEnvelope(rawKey: String, envelope: ParsedEnvelope): DecryptionResult {
        val encryptedSymKeyB64 = envelope.encryptedSymmetricKeyB64
            ?: return DecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Hybrid envelope missing wrapped symmetric key ('ek'/'key').",
                ),
            )

        val encryptedSymKey = decodeBase64(encryptedSymKeyB64)
        val ciphertext = decodeBase64(envelope.ciphertextB64)
        val iv = decodeBase64(envelope.ivB64)
        if (encryptedSymKey == null || ciphertext == null || iv == null || iv.isEmpty()) {
            return DecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid Base64 parameters in hybrid envelope.",
                ),
            )
        }

        val rsaCandidates = candidateRsaAliases(envelope)
        var foundAnyKey = false
        var lastError: String? = null

        for (alias in rsaCandidates) {
            val privateKey: PrivateKey = try {
                keyStore.getPrivateKey(alias)
            } catch (error: GeneralSecurityException) {
                lastError = error.message
                null
            } ?: continue

            foundAnyKey = true
            try {
                val rsaCipher = Cipher.getInstance(RSA_TRANSFORMATION)
                rsaCipher.init(Cipher.DECRYPT_MODE, privateKey)
                val rawAesKey = rsaCipher.doFinal(encryptedSymKey)
                val aesKey = SecretKeySpec(rawAesKey, "AES")

                val aesCipher = Cipher.getInstance(AES_GCM_TRANSFORMATION)
                aesCipher.init(Cipher.DECRYPT_MODE, aesKey, GCMParameterSpec(envelope.tagLengthBits, iv))
                val plainBytes = aesCipher.doFinal(ciphertext)
                return DecryptionResult.Ok(String(plainBytes, StandardCharsets.UTF_8))
            } catch (error: GeneralSecurityException) {
                lastError = "${error::class.simpleName} for RSA alias '$alias': ${error.message}"
            } catch (error: IllegalArgumentException) {
                lastError = "${error::class.simpleName} for RSA alias '$alias': ${error.message}"
            }
        }

        return DecryptionResult.Error(
            MigrationFailure(
                rawPrefKey = rawKey,
                logicalKey = envelope.logicalKey,
                reason = if (foundAnyKey) {
                    MigrationFailureReason.DECRYPTION_FAILED
                } else {
                    MigrationFailureReason.KEY_NOT_FOUND
                },
                detail = lastError
                    ?: "No AndroidKeyStore RSA key found for candidates: ${rsaCandidates.joinToString()}",
            ),
        )
    }

    private fun candidateAesAliases(envelope: ParsedEnvelope): List<String> {
        val candidates = LinkedHashSet<String>()
        val authSuffix = if (envelope.requireAuthentication) {
            KEYSTORE_AUTHENTICATED_SUFFIX
        } else {
            KEYSTORE_UNAUTHENTICATED_SUFFIX
        }

        // 1. Explicit keystoreAlias recorded by expo-secure-store takes precedence.
        envelope.keystoreAlias?.let { alias ->
            if (alias.startsWith("$AES_GCM_TRANSFORMATION:")) {
                candidates.add(alias)
            } else {
                if (envelope.usesKeystoreSuffix != false) {
                    candidates.add("$AES_GCM_TRANSFORMATION:$alias:$authSuffix")
                }
                candidates.add("$AES_GCM_TRANSFORMATION:$alias")
                candidates.add(alias)
            }
        }

        // 2. Service-derived candidates in preferred order (suffixed vs legacy unsuffixed).
        val suffixedAuth = "$AES_GCM_TRANSFORMATION:${envelope.service}:$authSuffix"
        val suffixedUnauth = "$AES_GCM_TRANSFORMATION:${envelope.service}:$KEYSTORE_UNAUTHENTICATED_SUFFIX"
        val unsuffixed = "$AES_GCM_TRANSFORMATION:${envelope.service}"

        if (envelope.usesKeystoreSuffix == false) {
            candidates.add(unsuffixed)
            candidates.add(suffixedAuth)
            candidates.add(suffixedUnauth)
        } else {
            candidates.add(suffixedAuth)
            candidates.add(suffixedUnauth)
            candidates.add(unsuffixed)
        }

        // 3. Fallback to default service key_v1 if a custom service was inferred.
        if (envelope.service != DEFAULT_KEYCHAIN_SERVICE) {
            candidates.add("$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE:$KEYSTORE_UNAUTHENTICATED_SUFFIX")
            candidates.add("$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE")
        }

        return candidates.toList()
    }

    private fun candidateRsaAliases(envelope: ParsedEnvelope): List<String> {
        val candidates = LinkedHashSet<String>()
        val authSuffix = if (envelope.requireAuthentication) {
            KEYSTORE_AUTHENTICATED_SUFFIX
        } else {
            KEYSTORE_UNAUTHENTICATED_SUFFIX
        }

        envelope.keystoreAlias?.let { alias ->
            if (alias.contains(':')) {
                candidates.add(alias)
            } else {
                candidates.add("$RSA_ALIAS_PREFIX:$alias:$authSuffix")
                candidates.add("$RSA_ALIAS_PREFIX:$alias")
                candidates.add(alias)
            }
        }

        if (envelope.usesKeystoreSuffix == false) {
            candidates.add("$RSA_ALIAS_PREFIX:${envelope.service}")
            candidates.add("$RSA_ALIAS_PREFIX:${envelope.service}:$authSuffix")
        } else {
            candidates.add("$RSA_ALIAS_PREFIX:${envelope.service}:$authSuffix")
            candidates.add("$RSA_ALIAS_PREFIX:${envelope.service}:$KEYSTORE_UNAUTHENTICATED_SUFFIX")
            candidates.add("$RSA_ALIAS_PREFIX:${envelope.service}")
        }

        return candidates.toList()
    }

    private fun decodeBase64(encoded: String): ByteArray? =
        try {
            Base64.decode(encoded, Base64.DEFAULT)
        } catch (_: IllegalArgumentException) {
            null
        }

    companion object {
        const val LEGACY_PREFS_NAME = "SecureStore"
        const val DEFAULT_KEYCHAIN_SERVICE = "key_v1"
        const val MIGRATION_MARKER_KEY = "migrated_from_expo_secure_store_v1"
        const val MARKER_DONE_VALUE = "true"

        const val SCHEME_AES = "aes"
        const val SCHEME_HYBRID = "hybrid"

        const val AES_GCM_TRANSFORMATION = "AES/GCM/NoPadding"
        const val RSA_TRANSFORMATION = "RSA/ECB/PKCS1Padding"
        const val RSA_ALIAS_PREFIX = "RSA/None/PKCS1Padding"
        const val KEYSTORE_UNAUTHENTICATED_SUFFIX = "keystoreUnauthenticated"
        const val KEYSTORE_AUTHENTICATED_SUFFIX = "keystoreAuthenticated"

        const val DEFAULT_SUFFIXED_AES_ALIAS =
            "$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE:$KEYSTORE_UNAUTHENTICATED_SUFFIX"
        const val LEGACY_UNSUFFIXED_AES_ALIAS =
            "$AES_GCM_TRANSFORMATION:$DEFAULT_KEYCHAIN_SERVICE"

        private const val DEFAULT_GCM_TAG_BITS = 128
        private val VALID_GCM_TAG_BITS = setOf(96, 104, 112, 120, 128)

        fun create(
            context: Context,
            targetStore: SecureSecretStore,
            keyStore: KeyStoreLookup = AndroidKeyStoreLookup(),
        ): LegacyExpoSecureStoreMigrator {
            val legacyPrefs = context.applicationContext.getSharedPreferences(
                LEGACY_PREFS_NAME,
                Context.MODE_PRIVATE,
            )
            return LegacyExpoSecureStoreMigrator(legacyPrefs, targetStore, keyStore)
        }

        internal fun stripDefaultServicePrefix(rawKey: String): String {
            val defaultPrefix = "$DEFAULT_KEYCHAIN_SERVICE-"
            return if (rawKey.startsWith(defaultPrefix) && rawKey.length > defaultPrefix.length) {
                rawKey.removePrefix(defaultPrefix)
            } else {
                rawKey
            }
        }

        /**
         * Resolves `(service, logicalKey)` without mis-splitting legacy unprefixed GOAT keys that
         * contain hyphens (for example `goat.connection-catalog.v1`).
         */
        internal fun resolveServiceAndLogicalKey(
            rawKey: String,
            keystoreAlias: String?,
        ): Pair<String, String> {
            val defaultPrefix = "$DEFAULT_KEYCHAIN_SERVICE-"
            if (rawKey.startsWith(defaultPrefix) && rawKey.length > defaultPrefix.length) {
                return DEFAULT_KEYCHAIN_SERVICE to rawKey.removePrefix(defaultPrefix)
            }

            val aliasService = extractServiceFromAlias(keystoreAlias)
            if (aliasService != null) {
                val customPrefix = "$aliasService-"
                if (rawKey.startsWith(customPrefix) && rawKey.length > customPrefix.length) {
                    return aliasService to rawKey.removePrefix(customPrefix)
                }
                return aliasService to rawKey
            }

            return DEFAULT_KEYCHAIN_SERVICE to rawKey
        }

        private fun extractServiceFromAlias(keystoreAlias: String?): String? {
            val raw = keystoreAlias?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val parts = raw.split(':')
            return when {
                parts.size >= 2 && parts[1].isNotBlank() -> parts[1]
                !raw.contains(':') -> raw
                else -> null
            }
        }
    }
}
