package si.goat.mobile.features.secrets

import si.goat.mobile.core.storage.SecureSecretStore

/** What this phone remembers about each host between requests, in the encrypted store. It never holds a secret value. */
class SecretHostTrust(private val store: SecureSecretStore) {
    /** A host that once offered sealing and then stops looks the same as someone in between hiding the offer. */
    fun hasOfferedSealing(hostId: String): Boolean = isRemembered(hostId) ?: true

    fun rememberSealing(hostId: String) {
        if (isRemembered(hostId) != true) runCatching { store.putString(sealingKey(hostId), "1") }
    }

    /** Null when the store cannot be read. The host then counts as one that offered sealing, so no hidden offer goes unnoticed. */
    private fun isRemembered(hostId: String): Boolean? = runCatching { store.contains(sealingKey(hostId)) }.getOrNull()

    private fun sealingKey(hostId: String) = "secretVault.sealingOffered.v1.$hostId"
}
