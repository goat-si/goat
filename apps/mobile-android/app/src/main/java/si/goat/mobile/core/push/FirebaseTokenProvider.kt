package si.goat.mobile.core.push

/**
 * Compile-time abstraction for fetching the live FCM registration token without runtime
 * reflection (`Class.forName` / `java.lang.reflect.Proxy`), keeping `:app` 100% R8-safe.
 */
fun interface FirebaseTokenProvider {
    fun fetchToken(onResult: (String?) -> Unit)
}
