package si.goat.mobile.core

import kotlinx.coroutines.flow.update
import si.goat.mobile.cutover.CutoverMachineHydrator
import si.goat.mobile.cutover.SecureSecretStore

/**
 * Raised when a machine restored from the RN app cannot be dialed with its own migrated Noise key
 * (the key is missing or cannot be read as a Noise key, or the stored reference is not a Pen key
 * reference). The message names the machine and carries no key material or key reference. Text
 * matches iOS `LiveGoatCoreClientPairing.loadPhoneIdentity(for:)`.
 */
internal class MissingMigratedPhoneKeyException(machineLabel: String) :
    IllegalStateException("Missing migrated phone Noise key for '$machineLabel'.")

/**
 * Loads and caches the phone identities of machines restored from the RN app, keyed by
 * `phoneKeyRef` (`goat.pen.key.<publicKey>` or `goat.mobile.cloud.noiseKey.v1`). Only references
 * that pass [CutoverMachineHydrator.isValidPhoneKeyRef] are read, so an arbitrary secret in the
 * store can never be used as a Noise key.
 */
internal class MigratedPhoneIdentities(
    private val bridge: NativeClientBridge,
    private val secretStore: SecureSecretStore?,
) {
    private val lock = Any()
    private val identitiesByRef = HashMap<String, PenPhoneIdentityRecord>()

    fun resolve(machineLabel: String, phoneKeyRef: String): PenPhoneIdentityRecord {
        if (!CutoverMachineHydrator.isValidPhoneKeyRef(phoneKeyRef)) {
            throw MissingMigratedPhoneKeyException(machineLabel)
        }
        synchronized(lock) { identitiesByRef[phoneKeyRef] }?.let { return it }
        val key = secretStore?.getString(phoneKeyRef)?.trim().orEmpty()
        if (key.isEmpty()) throw MissingMigratedPhoneKeyException(machineLabel)
        // A corrupt key takes the same recovery path; the bridge error may quote the key, so drop it.
        val loaded = try {
            bridge.identityFromNoiseKey(key)
        } catch (_: Exception) {
            throw MissingMigratedPhoneKeyException(machineLabel)
        }
        return synchronized(lock) { identitiesByRef.getOrPut(phoneKeyRef) { loaded } }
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
