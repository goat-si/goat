package si.goat.mobile.platform

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.security.KeyStore
import java.security.SecureRandom
import java.util.Arrays
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

interface ApprovalSigningCallback<T> {
  fun onSuccess(result: T)
  fun onError(code: String, message: String, cause: Throwable? = null)
}

/**
 * Pure Expo-free QR/device approval signing key service.
 *
 * Uses the exact AndroidKeyStore alias (`si.goat.mobile.approvalSignKey.aes.v1`) and SharedPreferences
 * (`si.goat.mobile.approvalSignKey.prefs.v1`) so existing RN-provisioned keys continue signing across
 * cutover to `apps/mobile-android` without re-provisioning.
 */
class GoatApprovalSigningCore(
  private val ioExecutor: ExecutorService = Executors.newCachedThreadPool(),
) {
  private fun decode(s: String): ByteArray = Base64.decode(s, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun encode(b: ByteArray): String = Base64.encodeToString(b, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)

  private fun approvalPrefs(context: Context?): SharedPreferences? =
    context?.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  fun isStrongBiometricAvailable(context: Context): Boolean =
    BiometricManager.from(context).canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
      BiometricManager.BIOMETRIC_SUCCESS

  private fun loadApprovalKeystoreSecretKey(createIfMissing: Boolean): SecretKey? {
    val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    val existing = ks.getKey(KEY_ALIAS, null) as? SecretKey
    if (existing != null || !createIfMissing) return existing
    val specBuilder = KeyGenParameterSpec.Builder(KEY_ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
      .setKeySize(256)
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setUserAuthenticationRequired(true)
      .setInvalidatedByBiometricEnrollment(true)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      specBuilder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
    } else {
      @Suppress("DEPRECATION")
      specBuilder.setUserAuthenticationValidityDurationSeconds(-1)
    }
    val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
    keyGen.init(specBuilder.build())
    return keyGen.generateKey()
  }

  fun deleteApprovalSigningMaterial(context: Context?) {
    approvalPrefs(context)?.edit()?.clear()?.commit()
    runCatching {
      val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      if (ks.containsAlias(KEY_ALIAS)) ks.deleteEntry(KEY_ALIAS)
    }
  }

  fun getStatusAsync(context: Context?, callback: ApprovalSigningCallback<Map<String, Any>>) {
    ioExecutor.execute {
      try {
        callback.onSuccess(approvalSigningKeyStatus(context))
      } catch (e: Exception) {
        callback.onError("ERR_BIOMETRIC_STATUS", e.message ?: "Failed to read biometric status", e)
      }
    }
  }

  fun resetAsync(context: Context?, callback: ApprovalSigningCallback<Unit>) {
    ioExecutor.execute {
      try {
        deleteApprovalSigningMaterial(context)
        callback.onSuccess(Unit)
      } catch (e: Exception) {
        callback.onError("ERR_BIOMETRIC_RESET", e.message ?: "Failed to reset biometric key", e)
      }
    }
  }

  fun approvalSigningKeyStatus(context: Context?): Map<String, Any> {
    val bioAvailable = context != null && isStrongBiometricAvailable(context)
    val prefs = approvalPrefs(context)
    val wrapped = prefs?.getString("wrappedSeed", null)
    val signPub = prefs?.getString("signPub", null)
    val hasKey = !wrapped.isNullOrEmpty() && !signPub.isNullOrEmpty() &&
      runCatching { loadApprovalKeystoreSecretKey(false) != null }.getOrDefault(false)
    val result = mutableMapOf<String, Any>(
      "provisioned" to hasKey,
      "biometricAvailable" to bioAvailable,
      "biometricProtection" to if (bioAvailable) "android_keystore_biometric_aes" else "unavailable",
    )
    if (hasKey && signPub != null) result["signPub"] = signPub
    return result
  }

  private fun mapBiometricErrorCode(errorCode: Int): String = when (errorCode) {
    BiometricPrompt.ERROR_USER_CANCELED,
    BiometricPrompt.ERROR_NEGATIVE_BUTTON,
    BiometricPrompt.ERROR_CANCELED -> "ERR_BIOMETRIC_CANCELLED"
    BiometricPrompt.ERROR_HW_NOT_PRESENT,
    BiometricPrompt.ERROR_HW_UNAVAILABLE,
    BiometricPrompt.ERROR_NO_BIOMETRICS,
    BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL,
    BiometricPrompt.ERROR_LOCKOUT,
    BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> "ERR_BIOMETRIC_UNAVAILABLE"
    else -> "ERR_BIOMETRIC_FAILED"
  }

  private fun <T> authenticateCryptoObject(
    activity: FragmentActivity,
    title: String,
    subtitle: String,
    cipher: Cipher,
    callback: ApprovalSigningCallback<T>,
    onAuthenticated: (Cipher) -> T,
  ) {
    val settled = AtomicBoolean(false)
    val executor = ContextCompat.getMainExecutor(activity)
    val promptInfo = BiometricPrompt.PromptInfo.Builder()
      .setTitle(title)
      .setSubtitle(subtitle)
      .setNegativeButtonText("Cancel")
      .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
      .build()
    val authCallback = object : BiometricPrompt.AuthenticationCallback() {
      override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
        if (settled.compareAndSet(false, true)) {
          callback.onError(mapBiometricErrorCode(errorCode), errString.toString(), null)
        }
      }

      override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
        val authedCipher = result.cryptoObject?.cipher
        if (authedCipher == null) {
          if (settled.compareAndSet(false, true)) {
            callback.onError("ERR_BIOMETRIC_FAILED", "Biometric authentication did not unlock cipher", null)
          }
          return
        }
        ioExecutor.execute {
          try {
            val value = onAuthenticated(authedCipher)
            if (settled.compareAndSet(false, true)) {
              callback.onSuccess(value)
            }
          } catch (e: Exception) {
            if (settled.compareAndSet(false, true)) {
              callback.onError("ERR_BIOMETRIC_CRYPTO", e.message ?: "Biometric operation failed", e)
            }
          }
        }
      }
    }
    activity.runOnUiThread {
      if (activity.isFinishing || activity.isDestroyed) {
        if (settled.compareAndSet(false, true)) {
          callback.onError("ERR_BIOMETRIC_UNAVAILABLE", "Foreground activity is unavailable", null)
        }
        return@runOnUiThread
      }
      BiometricPrompt(activity, executor, authCallback).authenticate(promptInfo, BiometricPrompt.CryptoObject(cipher))
    }
  }

  fun provisionAsync(
    context: Context?,
    activity: FragmentActivity?,
    reason: String,
    callback: ApprovalSigningCallback<Map<String, Any>>,
  ) {
    ioExecutor.execute {
      if (context == null || activity == null || !isStrongBiometricAvailable(context)) {
        callback.onError(
          "ERR_BIOMETRIC_UNAVAILABLE",
          "Strong biometric authentication is required and must be enrolled on this device.",
          null,
        )
        return@execute
      }
      try {
        deleteApprovalSigningMaterial(context)
        val aesKey = loadApprovalKeystoreSecretKey(true) ?: error("Unable to generate Android Keystore wrapping key")
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, aesKey)
        val subtitle = reason.trim().ifEmpty { "Protect your GOAT 2 approval key with biometrics" }
        authenticateCryptoObject(activity, "GOAT 2 Approval Key", subtitle, cipher, callback) { authedCipher ->
          val seed = ByteArray(32)
          try {
            SecureRandom().nextBytes(seed)
            val pub = Ed25519.publicKeyFromSeed(seed)
            val pubB64 = encode(pub)
            val iv = authedCipher.iv
            val ciphertext = authedCipher.doFinal(seed)
            val packed = ByteArray(iv.size + ciphertext.size)
            System.arraycopy(iv, 0, packed, 0, iv.size)
            System.arraycopy(ciphertext, 0, packed, iv.size, ciphertext.size)
            val prefs = approvalPrefs(context) ?: error("SharedPreferences unavailable")
            val saved = prefs.edit().putString("wrappedSeed", encode(packed)).putString("signPub", pubB64).commit()
            if (!saved) error("Failed to persist wrapped approval key")
            mapOf("signPub" to pubB64, "biometricProtection" to "android_keystore_biometric_aes")
          } finally {
            Arrays.fill(seed, 0.toByte())
          }
        }
      } catch (e: Exception) {
        callback.onError("ERR_BIOMETRIC_PROVISION", e.message ?: "Failed to provision approval key", e)
      }
    }
  }

  fun signTranscriptAsync(
    context: Context?,
    activity: FragmentActivity?,
    transcriptBase64Url: String,
    reason: String,
    callback: ApprovalSigningCallback<Map<String, Any>>,
  ) {
    ioExecutor.execute {
      val transcript = try {
        decode(transcriptBase64Url)
      } catch (e: Exception) {
        callback.onError("ERR_INVALID_TRANSCRIPT", "Invalid base64url transcript", e)
        return@execute
      }
      if (context == null || activity == null || !isStrongBiometricAvailable(context)) {
        callback.onError("ERR_BIOMETRIC_UNAVAILABLE", "Strong biometric authentication is unavailable on this device.", null)
        return@execute
      }
      val wrappedB64 = approvalPrefs(context)?.getString("wrappedSeed", null)
      if (wrappedB64.isNullOrEmpty()) {
        callback.onError("ERR_KEY_NOT_PROVISIONED", "Approval signing key has not been provisioned", null)
        return@execute
      }
      try {
        val packed = decode(wrappedB64)
        if (packed.size <= 12) {
          callback.onError("ERR_KEY_NOT_PROVISIONED", "Stored wrapped approval key is malformed", null)
          return@execute
        }
        val iv = packed.copyOfRange(0, 12)
        val ciphertext = packed.copyOfRange(12, packed.size)
        val aesKey = loadApprovalKeystoreSecretKey(false)
        if (aesKey == null) {
          deleteApprovalSigningMaterial(context)
          callback.onError("ERR_KEY_NOT_PROVISIONED", "Android Keystore key is missing", null)
          return@execute
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        try {
          cipher.init(Cipher.DECRYPT_MODE, aesKey, GCMParameterSpec(128, iv))
        } catch (e: KeyPermanentlyInvalidatedException) {
          deleteApprovalSigningMaterial(context)
          callback.onError("ERR_BIOMETRIC_INVALIDATED", "Biometric enrollment changed; re-bind approval key", e)
          return@execute
        }
        val subtitle = reason.trim().ifEmpty { "Confirm GOAT 2 approval" }
        authenticateCryptoObject(activity, "Confirm GOAT 2 Approval", subtitle, cipher, callback) { authedCipher ->
          val seed = authedCipher.doFinal(ciphertext)
          try {
            val sig = Ed25519.sign(seed, transcript)
            val pub = Ed25519.publicKeyFromSeed(seed)
            mapOf(
              "signature" to encode(sig),
              "signPub" to encode(pub),
              "biometricProtection" to "android_keystore_biometric_aes",
            )
          } finally {
            Arrays.fill(seed, 0.toByte())
          }
        }
      } catch (e: Exception) {
        callback.onError("ERR_SIGN_FAILED", e.message ?: "Failed to sign approval transcript", e)
      }
    }
  }

  companion object {
    /** Exact identifiers preserved from RN GoatApprovalSigning so existing keys keep signing. */
    const val KEY_ALIAS = "si.goat.mobile.approvalSignKey.aes.v1"
    const val PREFS = "si.goat.mobile.approvalSignKey.prefs.v1"
  }
}
