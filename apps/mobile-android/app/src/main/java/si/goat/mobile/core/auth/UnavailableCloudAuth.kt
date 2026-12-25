package si.goat.mobile.core.auth

internal object UnavailableCloudAuth {
    fun open(): Nothing = throw FfiCloudAuthException.SecretStoreFailed()
}
