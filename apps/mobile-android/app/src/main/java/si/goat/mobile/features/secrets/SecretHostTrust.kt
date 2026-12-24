package si.goat.mobile.features.secrets

import si.goat.mobile.core.storage.SecureSecretStore

/** What this phone remembers about each host between requests, in the encrypted store. It never holds a secret value. */
class SecretHostTrust(private val store: SecureSecretStore) {
    /** A host that once offered sealing and then stops looks the same as someone in between hiding the offer. */
    fun hasOfferedSealing(hostId: String): Boolean = store.contains(sealingKey(hostId))

    fun rememberSealing(hostId: String) {
        if (!hasOfferedSealing(hostId)) store.putString(sealingKey(hostId), "1")
    }

    private fun sealingKey(hostId: String) = "secretVault.sealingOffered.v1.$hostId"
}
