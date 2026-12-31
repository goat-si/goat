package si.goat.mobile.testsupport

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.features.library.projects.ApprovalCodec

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

internal fun pairedHostStore(environmentId: String, label: String = environmentId) = LinkedSecretStore().apply {
    val host = JSONObject().put("environmentId", environmentId).put("label", label).put("nodeId", "node-$environmentId")
        .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
        .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray())
    putString(LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS, JSONArray().put(host).toString())
}
