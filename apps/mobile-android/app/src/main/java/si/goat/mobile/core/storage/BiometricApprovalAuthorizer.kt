package si.goat.mobile.core.storage

import android.os.Build
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.suspendCancellableCoroutine
import java.lang.ref.WeakReference
import kotlin.coroutines.resume

/**
 * Biometric / device-credential authorization seam for destructive host approvals, mirroring iOS
 * `BiometricApprovalAuthorizer` (`LocalAuthentication`) and M2-A `GoatApprovalSigningCore`.
 */
sealed interface BiometricAuthorizationResult {
    data object Authorized : BiometricAuthorizationResult
    data class Cancelled(val reason: String) : BiometricAuthorizationResult
    data class Unavailable(val reason: String) : BiometricAuthorizationResult
}

interface BiometricApprovalAuthorizer {
    suspend fun authorize(
        title: String,
        subtitle: String,
    ): BiometricAuthorizationResult
}

/**
 * Production Android `BiometricPrompt` authorizer.
 *
 * Constructs and invokes [BiometricPrompt] strictly on the main executor (`ContextCompat.getMainExecutor`),
 * guards against inactive continuations, and cancels the system prompt on coroutine cancellation.
 */
class AndroidBiometricApprovalAuthorizer(
    activity: FragmentActivity,
) : BiometricApprovalAuthorizer {

    private val activityRef = WeakReference(activity)

    override suspend fun authorize(title: String, subtitle: String) = authorize(title, subtitle, null)

    /** Android may cut the title and the subtitle to one line. The [description] can take several. */
    suspend fun authorize(
        title: String,
        subtitle: String,
        description: String?,
    ): BiometricAuthorizationResult {
        val activity = activityRef.get()
            ?: return BiometricAuthorizationResult.Unavailable("Activity is no longer available for biometric confirmation.")

        // BIOMETRIC_STRONG | DEVICE_CREDENTIAL throws IllegalArgumentException on Android API 24-29.
        val authenticators = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            BiometricManager.Authenticators.BIOMETRIC_STRONG or
                BiometricManager.Authenticators.DEVICE_CREDENTIAL
        } else {
            BiometricManager.Authenticators.BIOMETRIC_WEAK or
                BiometricManager.Authenticators.DEVICE_CREDENTIAL
        }
        val canAuth = BiometricManager.from(activity).canAuthenticate(authenticators)
        if (canAuth != BiometricManager.BIOMETRIC_SUCCESS) {
            return BiometricAuthorizationResult.Unavailable(
                "Biometric or device credential authentication is not enrolled on this device.",
            )
        }

        val executor = ContextCompat.getMainExecutor(activity)
        val promptInfo = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setDescription(description)
            .setAllowedAuthenticators(authenticators)
            .build()

        return suspendCancellableCoroutine { continuation ->
            var activePrompt: BiometricPrompt? = null
            continuation.invokeOnCancellation {
                executor.execute { activePrompt?.cancelAuthentication() }
            }
            executor.execute {
                if (!continuation.isActive) return@execute
                val currentActivity = activityRef.get()
                if (currentActivity == null || currentActivity.isFinishing || currentActivity.isDestroyed) {
                    continuation.resume(
                        BiometricAuthorizationResult.Unavailable("Activity closed before authentication began."),
                    )
                    return@execute
                }
                val callback = object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        if (continuation.isActive) {
                            continuation.resume(BiometricAuthorizationResult.Authorized)
                        }
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        if (!continuation.isActive) return
                        val isCancel = errorCode == BiometricPrompt.ERROR_USER_CANCELED ||
                            errorCode == BiometricPrompt.ERROR_NEGATIVE_BUTTON ||
                            errorCode == BiometricPrompt.ERROR_CANCELED
                        continuation.resume(
                            if (isCancel) {
                                BiometricAuthorizationResult.Cancelled(errString.toString())
                            } else {
                                BiometricAuthorizationResult.Unavailable(errString.toString())
                            },
                        )
                    }
                }
                val prompt = BiometricPrompt(currentActivity, executor, callback)
                activePrompt = prompt
                prompt.authenticate(promptInfo)
            }
        }
    }
}
