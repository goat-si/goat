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
            FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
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
