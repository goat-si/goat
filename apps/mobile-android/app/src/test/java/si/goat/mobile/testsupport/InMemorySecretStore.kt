package si.goat.mobile.testsupport

import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.storage.SecureSecretStore

internal class InMemorySecretStore : SecureSecretStore {
    internal val map = ConcurrentHashMap<String, String>()
    override fun getString(key: String): String? = map[key]
    override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
    override fun remove(key: String): Boolean = map.remove(key) != null
    override fun contains(key: String): Boolean = map.containsKey(key)
}
