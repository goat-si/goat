package si.goat.mobile.core

import kotlinx.coroutines.CancellationException
import si.goat.mobile.cutover.SecureSecretStore

/** Storage exceptions may quote preference keys or encrypted values. Never retain their causes. */
internal class HostStorageFailure : IllegalStateException("Could not access saved computers.")

internal inline fun <T> hostStorage(action: () -> T): T = try {
    action()
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: Exception) {
    throw HostStorageFailure()
}

internal fun SecureSecretStore.saveHostValue(key: String, value: String) {
    if (!hostStorage { putString(key, value) }) throw HostStorageFailure()
}
