package si.goat.mobile.core.push

import com.google.firebase.messaging.FirebaseMessaging

/**
 * Direct compile-time [FirebaseTokenProvider] compiled when Firebase Messaging SDK is linked
 * (`-PgoatEnableFirebaseMessaging=true`). Zero reflection, 100% R8-safe.
 */
internal object PlatformFirebaseTokenProvider : FirebaseTokenProvider {
    const val IS_FIREBASE_COMPILED: Boolean = true

    override fun fetchToken(onResult: (String?) -> Unit) {
        runCatching {
            val messaging = FirebaseMessaging.getInstance()
            // The SDK reads the manifest opt-out once per install, so an install that already let Google Play services
            // draw its pushes keeps doing so until it is told here.
            messaging.setNotificationDelegationEnabled(false)
            messaging.token.addOnCompleteListener { task ->
                if (task.isSuccessful) {
                    onResult(task.result)
                } else {
                    onResult(null)
                }
            }
        }.onFailure {
            onResult(null)
        }
    }
}
