package si.goat.mobile.core.storage

import android.util.Base64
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

internal data class KeyResolution(
    val service: String,
    val logicalKey: String,
    val isPrefixed: Boolean,
    val isDefaultServicePrefix: Boolean,
    val isLegacyT3Alias: Boolean = false,
)

internal data class ParsedSecureStoreEnvelope(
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

internal sealed interface SecureStoreDecryptionResult {
    data class Ok(val plaintext: String) : SecureStoreDecryptionResult
    data class Error(val failure: MigrationFailure) : SecureStoreDecryptionResult
}

internal class LegacyExpoSecureStoreDecryptor(
    private val keyStore: KeyStoreLookup,
) {
    fun decrypt(rawKey: String, envelope: ParsedSecureStoreEnvelope): SecureStoreDecryptionResult =
        when (envelope.scheme) {
            LegacyExpoSecureStoreMigrator.SCHEME_AES -> decryptAesEnvelope(rawKey, envelope)
            LegacyExpoSecureStoreMigrator.SCHEME_HYBRID -> decryptHybridEnvelope(rawKey, envelope)
            else -> SecureStoreDecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.UNSUPPORTED_SCHEME,
                    detail = "Unsupported expo-secure-store scheme.",
                ),
            )
        }

    private fun decryptAesEnvelope(
        rawKey: String,
        envelope: ParsedSecureStoreEnvelope,
    ): SecureStoreDecryptionResult {
        val ciphertext = decodeBase64(envelope.ciphertextB64)
            ?: return SecureStoreDecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid Base64 ciphertext.",
                ),
            )
        val iv = decodeBase64(envelope.ivB64)
            ?: return SecureStoreDecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.INVALID_CRYPTO_PARAMETERS,
                    detail = "Invalid Base64 IV.",
                ),
            )
        if (iv.isEmpty()) {
            return SecureStoreDecryptionResult.Error(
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
        var lastErrorCode: String? = null

        for (alias in candidates) {
            val secretKey = try {
                keyStore.getSecretKey(alias)
            } catch (error: GeneralSecurityException) {
                lastErrorCode = error::class.simpleName ?: "GeneralSecurityException"
                null
            } ?: continue

            foundAnyKey = true
            try {
                val cipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
                cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(envelope.tagLengthBits, iv))
                val plainBytes = cipher.doFinal(ciphertext)
                return SecureStoreDecryptionResult.Ok(String(plainBytes, StandardCharsets.UTF_8))
            } catch (_: AEADBadTagException) {
                lastErrorCode = "AEADBadTagException"
            } catch (error: GeneralSecurityException) {
                lastErrorCode = error::class.simpleName ?: "GeneralSecurityException"
            } catch (error: IllegalArgumentException) {
                lastErrorCode = error::class.simpleName ?: "IllegalArgumentException"
            }
        }

        return SecureStoreDecryptionResult.Error(
            MigrationFailure(
                rawPrefKey = rawKey,
                logicalKey = envelope.logicalKey,
                reason = if (foundAnyKey) {
                    MigrationFailureReason.DECRYPTION_FAILED
                } else {
                    MigrationFailureReason.KEY_NOT_FOUND
                },
                detail = if (foundAnyKey) {
                    "AES-GCM decryption failed ($lastErrorCode)."
                } else {
                    "No matching AndroidKeyStore AES alias found."
                },
            ),
        )
    }

    private fun decryptHybridEnvelope(
        rawKey: String,
        envelope: ParsedSecureStoreEnvelope,
    ): SecureStoreDecryptionResult {
        val encryptedSymKeyB64 = envelope.encryptedSymmetricKeyB64
            ?: return SecureStoreDecryptionResult.Error(
                MigrationFailure(
                    rawPrefKey = rawKey,
                    logicalKey = envelope.logicalKey,
                    reason = MigrationFailureReason.MALFORMED_ENVELOPE,
                    detail = "Hybrid envelope missing wrapped symmetric key ('esk').",
                ),
            )

        val encryptedSymKey = decodeBase64(encryptedSymKeyB64)
        val ciphertext = decodeBase64(envelope.ciphertextB64)
        val iv = decodeBase64(envelope.ivB64)
        if (encryptedSymKey == null || ciphertext == null || iv == null || iv.isEmpty()) {
            return SecureStoreDecryptionResult.Error(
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
        var lastErrorCode: String? = null

        for (alias in rsaCandidates) {
            val privateKey: PrivateKey = try {
                keyStore.getPrivateKey(alias)
            } catch (error: GeneralSecurityException) {
                lastErrorCode = error::class.simpleName ?: "GeneralSecurityException"
                null
            } ?: continue

            foundAnyKey = true
            try {
                val rsaCipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.RSA_TRANSFORMATION)
                rsaCipher.init(Cipher.DECRYPT_MODE, privateKey)
                val rawAesKey = rsaCipher.doFinal(encryptedSymKey)
                val aesKey = SecretKeySpec(rawAesKey, "AES")

                val aesCipher = Cipher.getInstance(LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION)
                aesCipher.init(Cipher.DECRYPT_MODE, aesKey, GCMParameterSpec(envelope.tagLengthBits, iv))
                val plainBytes = aesCipher.doFinal(ciphertext)
                return SecureStoreDecryptionResult.Ok(String(plainBytes, StandardCharsets.UTF_8))
            } catch (_: AEADBadTagException) {
                lastErrorCode = "AEADBadTagException"
            } catch (error: GeneralSecurityException) {
                lastErrorCode = error::class.simpleName ?: "GeneralSecurityException"
            } catch (error: IllegalArgumentException) {
                lastErrorCode = error::class.simpleName ?: "IllegalArgumentException"
            }
        }

        return SecureStoreDecryptionResult.Error(
            MigrationFailure(
                rawPrefKey = rawKey,
                logicalKey = envelope.logicalKey,
                reason = if (foundAnyKey) {
                    MigrationFailureReason.DECRYPTION_FAILED
                } else {
                    MigrationFailureReason.KEY_NOT_FOUND
                },
                detail = if (foundAnyKey) {
                    "Hybrid RSA+AES decryption failed ($lastErrorCode)."
                } else {
                    "No matching AndroidKeyStore RSA alias found."
                },
            ),
        )
    }

    private fun candidateAesAliases(envelope: ParsedSecureStoreEnvelope): List<String> {
        val candidates = LinkedHashSet<String>()
        val authSuffix = if (envelope.requireAuthentication) {
            LegacyExpoSecureStoreMigrator.KEYSTORE_AUTHENTICATED_SUFFIX
        } else {
            LegacyExpoSecureStoreMigrator.KEYSTORE_UNAUTHENTICATED_SUFFIX
        }
        val aesPrefix = LegacyExpoSecureStoreMigrator.AES_GCM_TRANSFORMATION

        envelope.keystoreAlias?.let { alias ->
            val violatesAuthPolicy = envelope.requireAuthentication &&
                alias.endsWith(":${LegacyExpoSecureStoreMigrator.KEYSTORE_UNAUTHENTICATED_SUFFIX}")
            if (!violatesAuthPolicy) {
                if (alias.startsWith("$aesPrefix:")) {
                    candidates.add(alias)
                } else {
                    if (envelope.usesKeystoreSuffix != false) {
                        candidates.add("$aesPrefix:$alias:$authSuffix")
                    }
                    candidates.add("$aesPrefix:$alias")
                    candidates.add(alias)
                }
            }
        }

        val suffixed = "$aesPrefix:${envelope.service}:$authSuffix"
        val unsuffixed = "$aesPrefix:${envelope.service}"
        if (envelope.usesKeystoreSuffix == false) {
            candidates.add(unsuffixed)
            candidates.add(suffixed)
        } else {
            candidates.add(suffixed)
            candidates.add(unsuffixed)
        }

        val defaultService = LegacyExpoSecureStoreMigrator.DEFAULT_KEYCHAIN_SERVICE
        if (envelope.service != defaultService) {
            candidates.add("$aesPrefix:$defaultService:$authSuffix")
            candidates.add("$aesPrefix:$defaultService")
        }

        return candidates.toList()
    }

    private fun candidateRsaAliases(envelope: ParsedSecureStoreEnvelope): List<String> {
        val candidates = LinkedHashSet<String>()
        val authSuffix = if (envelope.requireAuthentication) {
            LegacyExpoSecureStoreMigrator.KEYSTORE_AUTHENTICATED_SUFFIX
        } else {
            LegacyExpoSecureStoreMigrator.KEYSTORE_UNAUTHENTICATED_SUFFIX
        }
        val rsaPrefix = LegacyExpoSecureStoreMigrator.RSA_ALIAS_PREFIX
        val rsaTransform = LegacyExpoSecureStoreMigrator.RSA_TRANSFORMATION

        envelope.keystoreAlias?.let { alias ->
            val violatesAuthPolicy = envelope.requireAuthentication &&
                alias.endsWith(":${LegacyExpoSecureStoreMigrator.KEYSTORE_UNAUTHENTICATED_SUFFIX}")
            if (!violatesAuthPolicy) {
                if (alias.contains(':')) {
                    candidates.add(alias)
                } else {
                    candidates.add("$rsaPrefix:$alias:$authSuffix")
                    candidates.add("$rsaTransform:$alias:$authSuffix")
                    candidates.add("$rsaPrefix:$alias")
                    candidates.add("$rsaTransform:$alias")
                    candidates.add(alias)
                }
            }
        }

        if (envelope.usesKeystoreSuffix == false) {
            candidates.add("$rsaPrefix:${envelope.service}")
            candidates.add("$rsaTransform:${envelope.service}")
            candidates.add("$rsaPrefix:${envelope.service}:$authSuffix")
            candidates.add("$rsaTransform:${envelope.service}:$authSuffix")
        } else {
            candidates.add("$rsaPrefix:${envelope.service}:$authSuffix")
            candidates.add("$rsaTransform:${envelope.service}:$authSuffix")
            candidates.add("$rsaPrefix:${envelope.service}")
            candidates.add("$rsaTransform:${envelope.service}")
        }

        return candidates.toList()
    }

    private fun decodeBase64(encoded: String): ByteArray? =
        try {
            Base64.decode(encoded, Base64.DEFAULT)
        } catch (_: IllegalArgumentException) {
            null
        }
}
