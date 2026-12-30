package si.goat.mobile.core.auth

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.pairing.pairing.AccountMachine
import java.net.URI
import java.net.URLDecoder

internal data class CloudMemberMeta(
    val nodeId: String,
    val name: String,
    val noisePub: String,
    val relays: List<String>,
    val direct: List<String>,
    val revoked: Boolean = false,
)

internal object CloudAuthMemberCodec {
    const val CLOUD_META_SCHEMA_VERSION: Int = 2

    fun parseAccountMembers(
        arr: JSONArray?,
        honorExplicitOffline: Boolean = true,
    ): Pair<List<AccountMachine>, List<CloudMemberMeta>> {
        val len = arr?.length() ?: 0
        val machines = ArrayList<AccountMachine>(len)
        val metas = ArrayList<CloudMemberMeta>(len)
        for (i in 0 until len) {
            val o = arr?.optJSONObject(i) ?: continue
            val nodeId = o.optString("nodeId", "").trim().ifEmpty { continue }
            val name = o.optString("name", nodeId).trim().ifEmpty { nodeId }
            val revoked = o.optBoolean("revoked", o.has("revokedAt") && !o.isNull("revokedAt"))
            val online = if (revoked) {
                false
            } else if (honorExplicitOffline && o.has("online") && !o.isNull("online")) {
                o.optBoolean("online", true)
            } else {
                true
            }
            machines += AccountMachine(nodeId, name, online, revoked)
            metas += CloudMemberMeta(
                nodeId = nodeId,
                name = name,
                noisePub = o.optString("noisePub", "").trim(),
                relays = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("relays")),
                direct = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("direct")),
                revoked = revoked,
            )
        }
        return machines to metas
    }

    fun callbackMatchesActiveState(callbackUrl: String, expectedState: String): Boolean {
        val rawQuery = runCatching { URI(callbackUrl).rawQuery }.getOrNull().orEmpty()
        for (pair in rawQuery.split('&')) {
            val eq = pair.indexOf('=')
            val key = runCatching { URLDecoder.decode(if (eq >= 0) pair.substring(0, eq) else pair, "UTF-8") }.getOrNull()
            if (key == "state") {
                val value = runCatching { URLDecoder.decode(if (eq >= 0) pair.substring(eq + 1) else "", "UTF-8") }.getOrNull().orEmpty()
                return MobileOAuthContract.constantTimeEqual(value, expectedState)
            }
        }
        return false
    }
}

/**
 * The computers the signed-in account added to this phone, by environment id. The pairing list does not say how a
 * computer got there, and only these leave with the account. A list that cannot be read is empty, so nothing is removed.
 */
internal class LiveAccountComputers(private val secretStore: SecureSecretStore?) {
    @Synchronized
    fun ids(): Set<String> = runCatching {
        val saved = JSONArray(secretStore?.getString(KEY)?.ifBlank { null } ?: return emptySet())
        (0 until saved.length()).mapNotNullTo(LinkedHashSet()) { saved.optString(it).ifBlank { null } }
    }.getOrDefault(emptySet())

    @Synchronized
    fun add(environmentId: String) = save(ids() + environmentId)

    @Synchronized
    fun remove(environmentId: String) {
        val known = ids()
        if (environmentId in known) save(known - environmentId)
    }

    private fun save(ids: Set<String>) {
        runCatching { if (ids.isEmpty()) secretStore?.remove(KEY) else secretStore?.putString(KEY, JSONArray(ids.toList()).toString()) }
    }

    private companion object {
        const val KEY = "goat.cloud.account.computers.v1"
    }
}

internal object UnavailableCloudAuth {
    fun open(): Nothing = throw FfiCloudAuthException.SecretStoreFailed()
}
