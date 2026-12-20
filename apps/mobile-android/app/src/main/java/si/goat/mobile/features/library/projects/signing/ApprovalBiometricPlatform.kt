package si.goat.mobile.features.library.projects.signing

import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.SharedPreferences
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.hardware.fingerprint.FingerprintManager
import android.os.Build
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import androidx.core.content.ContextCompat
import java.security.KeyStore
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine
import si.goat.mobile.features.library.projects.ApprovalSigningException

/**
 * Storage seam for the wrapped Ed25519 approval seed and public key.
 * Preserves RN's exact SharedPreferences name and keys (`GoatApprovalSigningCore.kt:218,300`).
 */
interface ApprovalMaterialStore {
    fun getWrappedSeed(): String?
    fun getSignPub(): String?
    fun saveMaterial(wrappedSeed: String, signPub: String): Boolean
    fun clear()
}

/** Result of initializing the AES-GCM decrypt cipher against AndroidKeyStore. */
sealed interface DecryptCipherInit {
    data class Ready(val cipher: Cipher) : DecryptCipherInit
    data class PermanentlyInvalidated(val cause: Throwable? = null) : DecryptCipherInit
}

/**
 * Platform seam over AndroidKeyStore + platform `android.hardware.biometrics.BiometricPrompt`
 * (API 28+, no `androidx.biometric`). Keeps the signing state machine testable on the JVM.
 */
interface ApprovalKeystoreBridge {
    fun sdkInt(): Int
    fun isStrongBiometricAvailable(): Boolean
    fun hasKey(): Boolean
    fun loadOrCreateKey(createIfMissing: Boolean): SecretKey?
    fun deleteKey()
    fun initEncryptCipher(key: SecretKey): Cipher
    fun initDecryptCipher(key: SecretKey, iv: ByteArray): DecryptCipherInit
    suspend fun authenticate(title: String, subtitle: String, cipher: Cipher): Result<Cipher>
}

/**
 * Maps platform `android.hardware.biometrics.BiometricPrompt.BIOMETRIC_ERROR_*` integers to RN's
 * error codes (`native/android/libs/goat-platform-core/.../GoatApprovalSigningCore.kt:116-127`).
 */
internal fun mapPlatformBiometricErrorCode(errorCode: Int): String = when (errorCode) {
    PLATFORM_ERROR_CANCELED,
    PLATFORM_ERROR_USER_CANCELED,
    PLATFORM_ERROR_NEGATIVE_BUTTON -> "ERR_BIOMETRIC_CANCELLED"
    PLATFORM_ERROR_HW_UNAVAILABLE,
    PLATFORM_ERROR_LOCKOUT,
    PLATFORM_ERROR_LOCKOUT_PERMANENT,
    PLATFORM_ERROR_NO_BIOMETRICS,
    PLATFORM_ERROR_HW_NOT_PRESENT,
    PLATFORM_ERROR_NO_DEVICE_CREDENTIAL -> "ERR_BIOMETRIC_UNAVAILABLE"
    else -> "ERR_BIOMETRIC_FAILED"
}

internal const val PLATFORM_ERROR_HW_UNAVAILABLE = 1
internal const val PLATFORM_ERROR_CANCELED = 5
internal const val PLATFORM_ERROR_LOCKOUT = 7
internal const val PLATFORM_ERROR_LOCKOUT_PERMANENT = 9
internal const val PLATFORM_ERROR_USER_CANCELED = 10
internal const val PLATFORM_ERROR_NO_BIOMETRICS = 11
internal const val PLATFORM_ERROR_HW_NOT_PRESENT = 12
internal const val PLATFORM_ERROR_NEGATIVE_BUTTON = 13
internal const val PLATFORM_ERROR_NO_DEVICE_CREDENTIAL = 14

internal class SharedPrefsApprovalMaterialStore(
    private val context: Context,
) : ApprovalMaterialStore {
    private fun prefs(): SharedPreferences =
        context.getSharedPreferences(AndroidBiometricApprovalSigner.PREFS, Context.MODE_PRIVATE)

    override fun getWrappedSeed(): String? = prefs().getString(AndroidBiometricApprovalSigner.PREF_WRAPPED_SEED, null)

    override fun getSignPub(): String? = prefs().getString(AndroidBiometricApprovalSigner.PREF_SIGN_PUB, null)

    override fun saveMaterial(wrappedSeed: String, signPub: String): Boolean = prefs()
        .edit()
        .putString(AndroidBiometricApprovalSigner.PREF_WRAPPED_SEED, wrappedSeed)
        .putString(AndroidBiometricApprovalSigner.PREF_SIGN_PUB, signPub)
        .commit()

    override fun clear() {
        prefs().edit().clear().commit()
    }
}

/**
 * Production Android Keystore + platform BiometricPrompt bridge (API 28+).
 *
 * - API 30+: `BiometricManager.canAuthenticate(BIOMETRIC_STRONG)` + `setUserAuthenticationParameters(0, AUTH_BIOMETRIC_STRONG)`.
 * - API 29: `BiometricManager.canAuthenticate()` + `setUserAuthenticationValidityDurationSeconds(-1)`.
 * - API 28: `FingerprintManager.isHardwareDetected && hasEnrolledFingerprints()` + `setUserAuthenticationValidityDurationSeconds(-1)`.
 * - API < 28: fails closed as unavailable.
 *
 * RN truth: `native/android/libs/goat-platform-core/.../GoatApprovalSigningCore.kt:46-69,129-183,268-275`.
 */
internal class AndroidKeystoreBiometricBridge(
    private val context: Context,
) : ApprovalKeystoreBridge {
    override fun sdkInt(): Int = Build.VERSION.SDK_INT

    @Suppress("DEPRECATION")
    @SuppressLint("MissingPermission")
    override fun isStrongBiometricAvailable(): Boolean {
        val sdk = sdkInt()
        if (sdk < Build.VERSION_CODES.P) return false
        return try {
            when {
                sdk >= Build.VERSION_CODES.R -> {
                    val manager = context.getSystemService(BiometricManager::class.java) ?: return false
                    manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
                        BiometricManager.BIOMETRIC_SUCCESS
                }
                sdk == Build.VERSION_CODES.Q -> {
                    val manager = context.getSystemService(BiometricManager::class.java) ?: return false
                    manager.canAuthenticate() == BiometricManager.BIOMETRIC_SUCCESS
                }
                else -> {
                    val manager = context.getSystemService(FingerprintManager::class.java) ?: return false
                    manager.isHardwareDetected && manager.hasEnrolledFingerprints()
                }
            }
        } catch (_: SecurityException) {
            false
        } catch (_: Exception) {
            false
        }
    }

    override fun hasKey(): Boolean = loadOrCreateKey(createIfMissing = false) != null

    @Suppress("DEPRECATION")
    override fun loadOrCreateKey(createIfMissing: Boolean): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        val existing = ks.getKey(AndroidBiometricApprovalSigner.KEY_ALIAS, null) as? SecretKey
        if (existing != null || !createIfMissing) return existing
        val sdk = sdkInt()
        if (sdk < Build.VERSION_CODES.P) return null
        val specBuilder = KeyGenParameterSpec.Builder(
            AndroidBiometricApprovalSigner.KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
        if (sdk >= Build.VERSION_CODES.R) {
            specBuilder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            specBuilder.setUserAuthenticationValidityDurationSeconds(-1)
        }
        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        keyGen.init(specBuilder.build())
        return keyGen.generateKey()
    }

    override fun deleteKey() {
        runCatching {
            val ks = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
            if (ks.containsAlias(AndroidBiometricApprovalSigner.KEY_ALIAS)) {
                ks.deleteEntry(AndroidBiometricApprovalSigner.KEY_ALIAS)
            }
        }
    }

    override fun initEncryptCipher(key: SecretKey): Cipher =
        Cipher.getInstance(CIPHER_TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, key) }

    override fun initDecryptCipher(key: SecretKey, iv: ByteArray): DecryptCipherInit {
        val cipher = Cipher.getInstance(CIPHER_TRANSFORMATION)
        return try {
            cipher.init(
                Cipher.DECRYPT_MODE,
                key,
                GCMParameterSpec(AndroidBiometricApprovalSigner.GCM_TAG_BITS, iv),
            )
            DecryptCipherInit.Ready(cipher)
        } catch (e: KeyPermanentlyInvalidatedException) {
            DecryptCipherInit.PermanentlyInvalidated(e)
        }
    }

    @SuppressLint("MissingPermission")
    override suspend fun authenticate(title: String, subtitle: String, cipher: Cipher): Result<Cipher> {
        val sdk = sdkInt()
        if (sdk < Build.VERSION_CODES.P) {
            return Result.failure(
                ApprovalSigningException(
                    "ERR_BIOMETRIC_UNAVAILABLE",
                    "Strong biometric authentication is unavailable on this device.",
                ),
            )
        }
        val activity = context as? Activity
        if (activity != null && (activity.isFinishing || activity.isDestroyed)) {
            return Result.failure(
                ApprovalSigningException("ERR_BIOMETRIC_UNAVAILABLE", "Foreground activity is unavailable"),
            )
        }
        return suspendCancellableCoroutine { continuation ->
            val settled = AtomicBoolean(false)
            val signal = CancellationSignal()
            continuation.invokeOnCancellation { signal.cancel() }

            fun complete(result: Result<Cipher>) {
                if (settled.compareAndSet(false, true) && continuation.isActive) {
                    continuation.resume(result)
                }
            }

            val executor = ContextCompat.getMainExecutor(context)
            executor.execute {
                if (activity != null && (activity.isFinishing || activity.isDestroyed)) {
                    complete(
                        Result.failure(
                            ApprovalSigningException(
                                "ERR_BIOMETRIC_UNAVAILABLE",
                                "Foreground activity is unavailable",
                            ),
                        ),
                    )
                    return@execute
                }
                try {
                    val builder = BiometricPrompt.Builder(context)
                        .setTitle(title)
                        .setSubtitle(subtitle)
                        .setNegativeButton("Cancel", executor) { _, _ ->
                            complete(
                                Result.failure(
                                    ApprovalSigningException("ERR_BIOMETRIC_CANCELLED", "Cancel"),
                                ),
                            )
                        }
                    if (sdk >= Build.VERSION_CODES.R) {
                        builder.setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
                    }
                    val authCallback = object : BiometricPrompt.AuthenticationCallback() {
                        override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                            complete(
                                Result.failure(
                                    ApprovalSigningException(
                                        mapPlatformBiometricErrorCode(errorCode),
                                        errString.toString(),
                                    ),
                                ),
                            )
                        }

                        override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                            val authedCipher = result.cryptoObject?.cipher
                            if (authedCipher == null) {
                                complete(
                                    Result.failure(
                                        ApprovalSigningException(
                                            "ERR_BIOMETRIC_FAILED",
                                            "Biometric authentication did not unlock cipher",
                                        ),
                                    ),
                                )
                            } else {
                                complete(Result.success(authedCipher))
                            }
                        }
                    }
                    builder.build().authenticate(
                        BiometricPrompt.CryptoObject(cipher),
                        signal,
                        executor,
                        authCallback,
                    )
                } catch (e: SecurityException) {
                    complete(
                        Result.failure(
                            ApprovalSigningException(
                                "ERR_BIOMETRIC_UNAVAILABLE",
                                e.message ?: "Strong biometric authentication is unavailable on this device.",
                            ),
                        ),
                    )
                } catch (e: Exception) {
                    complete(
                        Result.failure(
                            ApprovalSigningException(
                                "ERR_BIOMETRIC_FAILED",
                                e.message ?: "Biometric operation failed",
                            ),
                        ),
                    )
                }
            }
        }
    }

    private companion object {
        const val KEYSTORE_PROVIDER = "AndroidKeyStore"
        const val CIPHER_TRANSFORMATION = "AES/GCM/NoPadding"
    }
}
