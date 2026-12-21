package si.goat.mobile.core.push

/**
 * Compile-time stub [FirebaseTokenProvider] used when Firebase Messaging SDK is not linked into
 * `:app` (standalone preview/dev builds and headless CI JVM tests). Zero reflection.
 */
internal object PlatformFirebaseTokenProvider : FirebaseTokenProvider {
    const val IS_FIREBASE_COMPILED: Boolean = false

    override fun fetchToken(onResult: (String?) -> Unit) {
        onResult(null)
    }
}
