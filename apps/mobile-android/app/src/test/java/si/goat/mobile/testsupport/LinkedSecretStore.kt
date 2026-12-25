package si.goat.mobile.testsupport

import si.goat.mobile.core.storage.SecureSecretStore

internal class LinkedSecretStore : SecureSecretStore {
    private val data = LinkedHashMap<String, String>()
    override fun contains(key: String) = key in data
    override fun getString(key: String) = data[key]
    override fun putString(key: String, value: String): Boolean {
        data[key] = value
        return true
    }
    override fun remove(key: String) = data.remove(key) != null
}
