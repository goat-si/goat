package si.goat.mobile.core.transport

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.SecureSecretStore

/**
 * Durable record for a Pen-paired GOAT 2 host machine persisted inside [SecureSecretStore]
 * (hardware-backed `EncryptedSharedPreferences`, excluded from Android Auto Backup).
 *
 * [phoneKeyRef] is set only for machines restored from the RN app by the cutover hydrator: it names
 * the migrated Noise key the host knows this phone by. Natively paired machines leave it null and
 * dial with the shared identity ([LiveGoatCoreClientPairing.KEY_PHONE_NOISE_KEY]).
 */
internal data class PersistedPairedHost(
    val environmentId: String,
    val label: String,
    val nodeId: String,
    val remoteNoisePubB64: String,
    val deviceId: String,
    val relays: List<String>,
    val direct: List<String>,
    val routeKind: ConnectionRouteKind,
    val phoneKeyRef: String? = null,
    val isEnabled: Boolean = true,
    val manualDirect: List<String> = emptyList(),
)

/**
 * Pure persistence, serialization, endpoint-merge, and error-sanitization helpers used by
 * [LiveGoatCoreClientPairing].
 */
internal object PairingHostPersistence {
    internal fun isTailscaleEndpoint(endpoint: String): Boolean {
        val lower = endpoint.trim().lowercase()
        return lower.startsWith("100.") ||
            lower.startsWith("[fd7a:115c:a1e0:") ||
            lower.startsWith("fd7a:115c:a1e0:") ||
            lower.contains(".ts.net")
    }

    fun computeRouteKind(direct: List<String>): ConnectionRouteKind = when {
        direct.any(::isTailscaleEndpoint) -> ConnectionRouteKind.TAILSCALE
        direct.isNotEmpty() -> ConnectionRouteKind.DIRECT_LAN
        else -> ConnectionRouteKind.PEN_RELAY
    }

    fun parsePersistedHosts(raw: String, defaultRelays: () -> List<String>): List<PersistedPairedHost> {
        val arr = JSONArray(raw)
        return buildList {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val envId = o.optString("environmentId", "").trim()
                val nodeId = o.optString("nodeId", "").trim()
                val remotePub = o.optString("remoteNoisePubB64", "").trim()
                if (envId.isEmpty() || nodeId.isEmpty() || remotePub.isEmpty()) continue
                val direct = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("direct"))
                val manualDirect = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("manualDirect"))
                val relays = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("relays"))
                val route = computeRouteKind(direct)
                add(
                    PersistedPairedHost(
                        environmentId = envId,
                        label = o.optString("label", envId),
                        nodeId = nodeId,
                        remoteNoisePubB64 = remotePub,
                        deviceId = o.optString("deviceId", ""),
                        relays = if (relays.isEmpty() && direct.isNotEmpty()) {
                            emptyList()
                        } else {
                            relays.ifEmpty { defaultRelays() }
                        },
                        direct = direct,
                        routeKind = route,
                        // Absent means natively paired. Present but blank, null or not a string stays
                        // unusable ("") so the machine fails closed and never takes the shared key.
                        phoneKeyRef = if (o.has("phoneKeyRef")) {
                            (o.opt("phoneKeyRef") as? String)?.trim().orEmpty()
                        } else {
                            null
                        },
                        isEnabled = o.optBoolean("isEnabled", true),
                        manualDirect = manualDirect,
                    ),
                )
            }
        }
    }

    fun encodePersistedHosts(snapshot: Collection<PersistedPairedHost>): String {
        val arr = JSONArray()
        for (host in snapshot) {
            arr.put(
                JSONObject().apply {
                    put("environmentId", host.environmentId)
                    put("label", host.label)
                    put("nodeId", host.nodeId)
                    put("remoteNoisePubB64", host.remoteNoisePubB64)
                    put("deviceId", host.deviceId)
                    put("relays", JSONArray(host.relays))
                    put("direct", JSONArray(host.direct))
                    put("isEnabled", host.isEnabled)
                    if (host.manualDirect.isNotEmpty()) put("manualDirect", JSONArray(host.manualDirect))
                    host.phoneKeyRef?.let { put("phoneKeyRef", it) }
                },
            )
        }
        return arr.toString()
    }

    fun mergeDirectEndpoints(
        incoming: List<String>,
        existingDirect: List<String>,
        existingManualDirect: List<String>,
    ): List<String> {
        val seen = HashSet<String>()
        val out = ArrayList<String>(incoming.size + existingDirect.size + existingManualDirect.size)
        for (raw in incoming + existingDirect + existingManualDirect) {
            val clean = raw.trim()
            if (clean.isNotEmpty() && seen.add(clean.lowercase())) out.add(clean)
        }
        return out
    }

    fun sanitizeDeviceName(raw: String?): String {
        val cleaned = raw.orEmpty()
            .filter { ch -> ch.code in 0x20..0x7E || ch.code >= 0xA0 }
            .trim()
            .take(64)
        return cleaned.ifEmpty { "GOAT Android" }
    }

    fun sanitizePairingError(error: Throwable, fallback: String): String {
        val raw = error.message?.trim().orEmpty()
        if (raw.contains("ERR_PEN_UNREGISTERED", ignoreCase = true)) {
            return "GOAT is not running on that computer right now. Open it there, then try again."
        }
        if (raw.contains("ERR_PEN_REFUSED", ignoreCase = true) || raw.contains("4401")) {
            return "Pairing link was refused or already used on the host. Generate a fresh pairing QR and try again."
        }
        if (raw.isEmpty() || raw.length > 160 || raw.contains("noiseKey", ignoreCase = true)) {
            return fallback
        }
        return raw
    }
}
