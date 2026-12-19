package si.goat.mobile.core

import si.goat.mobile.cutover.CutoverMachineHydrator
import si.goat.mobile.cutover.SecureSecretStore

/**
 * Raised when a machine restored from the RN app cannot be dialed with its own migrated Noise key
 * (the key is missing, or the stored reference is not a Pen key reference). The message names the
 * machine and carries no key material or key reference. Text matches iOS
 * `LiveGoatCoreClientPairing.loadPhoneIdentity(for:)`.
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
        val loaded = bridge.identityFromNoiseKey(key)
        return synchronized(lock) { identitiesByRef.getOrPut(phoneKeyRef) { loaded } }
    }
}
