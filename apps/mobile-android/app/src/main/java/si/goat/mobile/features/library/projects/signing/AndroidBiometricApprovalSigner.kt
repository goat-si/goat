package si.goat.mobile.features.library.projects.signing

import android.content.Context
import java.security.SecureRandom
import java.util.Arrays
import kotlinx.coroutines.CancellationException
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSignerStatus
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.library.projects.SigningProtection

/**
 * Android Keystore biometric AES-256-GCM + Ed25519 approval signer.
 *
 * Mirrors RN's `native/android/libs/goat-platform-core/.../GoatApprovalSigningCore.kt` (lines 37-302):
 * - Same AndroidKeyStore alias (`si.goat.mobile.approvalSignKey.aes.v1`) and SharedPreferences
 *   (`si.goat.mobile.approvalSignKey.prefs.v1`) with `wrappedSeed` (`base64url(iv12 || ciphertext)`)
 *   and `signPub` (`base64url(ed25519Pub32)`).
 * - Platform `android.hardware.biometrics.BiometricPrompt` (API 28+) with `CryptoObject`; fails closed
 *   below API 28.
 * - Key invalidation (`KeyPermanentlyInvalidatedException`) deletes stored material and fails with
 *   `ERR_BIOMETRIC_INVALIDATED`.
 * - Ed25519 seed bytes are zeroed in `finally` immediately after wrapping or signing.
 */
class AndroidBiometricApprovalSigner internal constructor(
    private val store: ApprovalMaterialStore,
    private val bridge: ApprovalKeystoreBridge,
    private val randomSeed: () -> ByteArray = { ByteArray(32).also(SecureRandom()::nextBytes) },
) : ApprovalSigner {

    constructor(context: Context) : this(
        store = SharedPrefsApprovalMaterialStore(context),
        bridge = AndroidKeystoreBiometricBridge(context),
    )

    override fun status(): ApprovalSignerStatus {
        val bioAvailable = isBiometricReady()
        val wrapped = store.getWrappedSeed()
        val signPub = store.getSignPub()
        val hasKey = !wrapped.isNullOrEmpty() && !signPub.isNullOrEmpty() &&
            runCatching { bridge.hasKey() }.getOrDefault(false)
        return ApprovalSignerStatus(
            provisioned = hasKey,
            biometricAvailable = bioAvailable,
            protection = if (bioAvailable) {
                SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES
            } else {
                SigningProtection.UNAVAILABLE
            },
            signPub = if (hasKey) signPub else null,
        )
    }

    override suspend fun reset(): Result<Unit> = try {
        deleteMaterial()
        Result.success(Unit)
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        Result.failure(
            ApprovalSigningException("ERR_BIOMETRIC_RESET", e.message ?: "Failed to reset biometric key"),
        )
    }

    override suspend fun provision(reason: String): Result<ApprovalSignerStatus> {
        if (!isBiometricReady()) {
            return Result.failure(
                ApprovalSigningException(
                    "ERR_BIOMETRIC_UNAVAILABLE",
                    "Strong biometric authentication is required and must be enrolled on this device.",
                ),
            )
        }
        return try {
            deleteMaterial()
            val aesKey = bridge.loadOrCreateKey(createIfMissing = true)
                ?: return Result.failure(
                    ApprovalSigningException(
                        "ERR_BIOMETRIC_PROVISION",
                        "Unable to generate Android Keystore wrapping key",
                    ),
                )
            val cipher = bridge.initEncryptCipher(aesKey)
            val subtitle = reason.trim().ifEmpty { "Protect your GOAT 2 approval key with biometrics" }
            val authedCipher = bridge.authenticate(PROVISION_TITLE, subtitle, cipher).getOrElse { err ->
                return Result.failure(err)
            }
            val seed = randomSeed()
            require(seed.size == 32) { "Ed25519 seed must be 32 bytes" }
            val pubB64 = try {
                val pub = Ed25519.publicKeyFromSeed(seed)
                val encodedPub = ApprovalCodec.encode(pub)
                val iv = authedCipher.iv
                val ciphertext = authedCipher.doFinal(seed)
                val packed = ByteArray(iv.size + ciphertext.size)
                System.arraycopy(iv, 0, packed, 0, iv.size)
                System.arraycopy(ciphertext, 0, packed, iv.size, ciphertext.size)
                val saved = store.saveMaterial(ApprovalCodec.encode(packed), encodedPub)
                if (!saved) {
                    return Result.failure(
                        ApprovalSigningException("ERR_BIOMETRIC_CRYPTO", "Failed to persist wrapped approval key"),
                    )
                }
                encodedPub
            } finally {
                Arrays.fill(seed, 0.toByte())
            }
            Result.success(
                ApprovalSignerStatus(
                    provisioned = true,
                    biometricAvailable = true,
                    protection = SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES,
                    signPub = pubB64,
                ),
            )
        } catch (e: CancellationException) {
            throw e
        } catch (e: ApprovalSigningException) {
            Result.failure(e)
        } catch (e: Exception) {
            Result.failure(
                ApprovalSigningException("ERR_BIOMETRIC_PROVISION", e.message ?: "Failed to provision approval key"),
            )
        }
    }

    override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> {
        val transcript = try {
            ApprovalCodec.decode(transcriptBase64Url)
        } catch (e: Exception) {
            return Result.failure(
                ApprovalSigningException("ERR_INVALID_TRANSCRIPT", "Invalid base64url transcript"),
            )
        }
        if (!isBiometricReady()) {
            return Result.failure(
                ApprovalSigningException(
                    "ERR_BIOMETRIC_UNAVAILABLE",
                    "Strong biometric authentication is unavailable on this device.",
                ),
            )
        }
        val wrappedB64 = store.getWrappedSeed()
        if (wrappedB64.isNullOrEmpty()) {
            return Result.failure(
                ApprovalSigningException("ERR_KEY_NOT_PROVISIONED", "Approval signing key has not been provisioned"),
            )
        }
        return try {
            val packed = ApprovalCodec.decode(wrappedB64)
            if (packed.size <= GCM_IV_BYTES) {
                return Result.failure(
                    ApprovalSigningException("ERR_KEY_NOT_PROVISIONED", "Stored wrapped approval key is malformed"),
                )
            }
            val iv = packed.copyOfRange(0, GCM_IV_BYTES)
            val ciphertext = packed.copyOfRange(GCM_IV_BYTES, packed.size)
            val aesKey = bridge.loadOrCreateKey(createIfMissing = false)
            if (aesKey == null) {
                deleteMaterial()
                return Result.failure(
                    ApprovalSigningException("ERR_KEY_NOT_PROVISIONED", "Android Keystore key is missing"),
                )
            }
            val cipher = when (val init = bridge.initDecryptCipher(aesKey, iv)) {
                is DecryptCipherInit.Ready -> init.cipher
                is DecryptCipherInit.PermanentlyInvalidated -> {
                    deleteMaterial()
                    return Result.failure(
                        ApprovalSigningException(
                            "ERR_BIOMETRIC_INVALIDATED",
                            "Biometric enrollment changed; re-bind approval key",
                        ),
                    )
                }
            }
            val subtitle = reason.trim().ifEmpty { "Confirm GOAT 2 approval" }
            val authedCipher = bridge.authenticate(SIGN_TITLE, subtitle, cipher).getOrElse { err ->
                return Result.failure(err)
            }
            val seed = authedCipher.doFinal(ciphertext)
            val signature = try {
                ApprovalCodec.encode(Ed25519.sign(seed, transcript))
            } finally {
                Arrays.fill(seed, 0.toByte())
            }
            Result.success(signature)
        } catch (e: CancellationException) {
            throw e
        } catch (e: ApprovalSigningException) {
            Result.failure(e)
        } catch (e: Exception) {
            Result.failure(
                ApprovalSigningException("ERR_SIGN_FAILED", e.message ?: "Failed to sign approval transcript"),
            )
        }
    }

    private fun isBiometricReady(): Boolean =
        bridge.sdkInt() >= MIN_BIOMETRIC_SDK && bridge.isStrongBiometricAvailable()

    private fun deleteMaterial() {
        store.clear()
        bridge.deleteKey()
    }

    companion object {
        /** Exact identifiers preserved from RN `GoatApprovalSigningCore.kt:299-300`. */
        const val KEY_ALIAS = "si.goat.mobile.approvalSignKey.aes.v1"
        const val PREFS = "si.goat.mobile.approvalSignKey.prefs.v1"
        const val PREF_WRAPPED_SEED = "wrappedSeed"
        const val PREF_SIGN_PUB = "signPub"
        const val MIN_BIOMETRIC_SDK = 28
        const val GCM_IV_BYTES = 12
        const val GCM_TAG_BITS = 128
        const val PROVISION_TITLE = "GOAT 2 Approval Key"
        const val SIGN_TITLE = "Confirm GOAT 2 Approval"
    }
}
