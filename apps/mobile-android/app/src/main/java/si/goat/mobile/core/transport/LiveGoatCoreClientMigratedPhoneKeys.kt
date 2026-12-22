package si.goat.mobile.core.transport

import kotlinx.coroutines.flow.update
import si.goat.mobile.core.storage.CutoverMachineHydrator
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.storage.hostStorage
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord

internal class MissingMigratedPhoneKeyException : IllegalStateException()

/** Read the validated reference on each dial so removal or replacement takes effect immediately. */
internal class MigratedPhoneIdentities(
    private val bridge: NativeClientBridge,
    private val secretStore: SecureSecretStore?,
) {
    fun resolve(phoneKeyRef: String): PenPhoneIdentityRecord {
        if (!CutoverMachineHydrator.isValidPhoneKeyRef(phoneKeyRef)) throw MissingMigratedPhoneKeyException()
        // A keystore that cannot be read right now says nothing about the key: that failure is retried.
        val key = hostStorage { secretStore?.getString(phoneKeyRef) }?.trim().orEmpty()
        if (key.isEmpty()) throw MissingMigratedPhoneKeyException()
        return try {
            bridge.identityFromNoiseKey(key)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            throw MissingMigratedPhoneKeyException()
        }
    }
}

/**
 * Points the header at [host] when it already has a socket, for a switch between connected machines
 * (no new dial, so no connect event would update it).
 */
internal fun LiveGoatCoreClientRuntime.projectConnectedActiveHost(host: PersistedPairedHost): Boolean {
    if (!isConnected(host.environmentId)) return false
    workspaceFlow.update {
        it.copy(
            connectionState = CoreConnectionState.Connected(
                environmentId = host.environmentId,
                environmentName = host.label,
                transportLabel = host.routeKind.label,
                routeKind = host.routeKind,
            ),
            activeEnvironmentName = host.label,
            isOffline = false,
        )
    }
    return true
}

/**
 * A restored machine whose migrated key is unusable can only be fixed by pairing it again: stop
 * automatic retries (a manual reconnect clears this and tries once more) and show [message] for it.
 */
internal fun LiveGoatCoreClientRuntime.markPhoneKeyMissing(host: PersistedPairedHost, message: String) {
    reconnect.markRevoked(host.environmentId)
    if (activeEnvironmentId == host.environmentId) {
        workspaceFlow.update {
            it.copy(
                connectionState = CoreConnectionState.AuthExpired(host.label, message),
                activeEnvironmentName = host.label,
                isOffline = true,
            )
        }
    }
    rebuildHostList()
}
