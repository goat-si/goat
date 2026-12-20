package si.goat.mobile.core.storage

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind

/**
 * Durable record for a paired GOAT 2 host machine persisted in [SecureSecretStore] under
 * [CutoverPairedMachineStore.KEY_PAIRED_HOSTS] (`goat.native.paired-hosts.v1`).
 *
 * Schema is wire-compatible with `LiveGoatCoreClientPairing` (`environmentId`, `label`, `nodeId`,
 * `remoteNoisePubB64`, `deviceId`, `relays`, `direct`) plus optional `routeKind` and per-machine
 * `phoneKeyRef` (`goat.pen.key.<publicKey>` or `goat.mobile.cloud.noiseKey.v1`) carried over from
 * migrated RN installations so the host recognizes the same phone identity with zero re-pairing.
 */
data class CutoverPairedMachineRecord(
    val environmentId: String,
    val label: String,
    val nodeId: String,
    val remoteNoisePubB64: String,
    val deviceId: String,
    val relays: List<String>,
    val direct: List<String>,
    val routeKind: ConnectionRouteKind,
    val phoneKeyRef: String? = null,
)

enum class PairedMachinesKeyState {
    PRESENT,
    ABSENT,
}

enum class PersistIfAbsentResult {
    PERSISTED,
    ALREADY_INITIALIZED,
    WRITE_FAILED,
}

/**
 * Thread-safe persistence wrapper over [SecureSecretStore] for native paired machines and migrated
 * RN Noise private keys (Android counterpart to iOS `NativePairedMachineStore.swift`).
 *
 * Security invariants:
 * - Insert-only [savePairedMachinesIfAbsent] never overwrites an existing native key (even `"[]"`
 *   after the user explicitly removes all machines in the native app) and reports
 *   [PersistIfAbsentResult.WRITE_FAILED] whenever durable persistence fails.
 * - Every `phoneKeyRef` read or load enforces [CutoverMachineHydrator.isValidPhoneKeyRef] so an
 *   arbitrary secret key in `goat2_native_secure_prefs` can never be read as a Pen Noise key.
 */
class CutoverPairedMachineStore(
    private val secretStore: SecureSecretStore,
) {
    private val lock = Any()

    fun pairedMachinesKeyState(): PairedMachinesKeyState = synchronized(lock) {
        if (secretStore.contains(KEY_PAIRED_HOSTS)) {
            PairedMachinesKeyState.PRESENT
        } else {
            PairedMachinesKeyState.ABSENT
        }
    }

    fun loadPairedMachines(): List<CutoverPairedMachineRecord> = synchronized(lock) {
        val raw = secretStore.getString(KEY_PAIRED_HOSTS) ?: return emptyList()
        decodeRecords(raw)
    }

    fun loadActiveMachineId(): String? = synchronized(lock) {
        secretStore.getString(KEY_ACTIVE_HOST_ID)?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun savePairedMachines(machines: List<CutoverPairedMachineRecord>): Boolean = synchronized(lock) {
        secretStore.putString(KEY_PAIRED_HOSTS, encodeRecords(machines))
    }

    fun saveActiveMachineId(environmentId: String?): Boolean = synchronized(lock) {
        val trimmed = environmentId?.trim().orEmpty()
        if (trimmed.isEmpty()) {
            secretStore.remove(KEY_ACTIVE_HOST_ID)
        } else {
            secretStore.putString(KEY_ACTIVE_HOST_ID, trimmed)
        }
    }

    fun savePairedMachinesIfAbsent(machines: List<CutoverPairedMachineRecord>): PersistIfAbsentResult =
        synchronized(lock) {
            if (secretStore.contains(KEY_PAIRED_HOSTS)) {
                return PersistIfAbsentResult.ALREADY_INITIALIZED
            }
            val wrote = secretStore.putString(KEY_PAIRED_HOSTS, encodeRecords(machines))
            if (wrote) PersistIfAbsentResult.PERSISTED else PersistIfAbsentResult.WRITE_FAILED
        }

    fun saveActiveMachineIdIfAbsent(environmentId: String): Boolean = synchronized(lock) {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return false
        if (secretStore.contains(KEY_ACTIVE_HOST_ID)) return false
        secretStore.putString(KEY_ACTIVE_HOST_ID, trimmed)
    }

    fun readMigratedString(key: String): String? = synchronized(lock) {
        secretStore.getString(key)
    }

    /**
     * Loads a migrated Noise private key only when [phoneKeyRef] passes
     * [CutoverMachineHydrator.isValidPhoneKeyRef]. Rejects arbitrary SecureStore keys fail-closed.
     */
    fun loadPhoneNoiseKeyB64(phoneKeyRef: String): String? {
        if (!CutoverMachineHydrator.isValidPhoneKeyRef(phoneKeyRef)) return null
        return synchronized(lock) {
            secretStore.getString(phoneKeyRef)?.trim()?.takeIf { it.isNotEmpty() }
        }
    }

    /**
     * Resolves the Noise private key for [machine]:
     * - When [machine.phoneKeyRef] is non-null, reads strictly from that validated key ref
     *   (never silently falling back to an unrelated key if the migrated key is missing).
     * - When [machine.phoneKeyRef] is null (natively paired machine), falls back to
     *   [KEY_PHONE_NOISE_KEY].
     */
    fun resolvePhoneNoiseKeyB64(machine: CutoverPairedMachineRecord): String? {
        val ref = machine.phoneKeyRef
        if (ref != null) {
            return loadPhoneNoiseKeyB64(ref)
        }
        return synchronized(lock) {
            secretStore.getString(KEY_PHONE_NOISE_KEY)?.trim()?.takeIf { it.isNotEmpty() }
        }
    }

    private fun encodeRecords(machines: List<CutoverPairedMachineRecord>): String {
        val arr = JSONArray()
        for (machine in machines) {
            val obj = JSONObject().apply {
                put("environmentId", machine.environmentId)
                put("label", machine.label)
                put("nodeId", machine.nodeId)
                put("remoteNoisePubB64", machine.remoteNoisePubB64)
                put("deviceId", machine.deviceId)
                put("relays", JSONArray(machine.relays))
                put("direct", JSONArray(machine.direct))
                put("routeKind", machine.routeKind.name)
                val validatedRef = machine.phoneKeyRef?.takeIf(CutoverMachineHydrator::isValidPhoneKeyRef)
                if (validatedRef != null) {
                    put("phoneKeyRef", validatedRef)
                }
            }
            arr.put(obj)
        }
        return arr.toString()
    }

    private fun decodeRecords(raw: String): List<CutoverPairedMachineRecord> = runCatching {
        val arr = JSONArray(raw)
        buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.opt(i) as? JSONObject ?: continue
                val envId = strictNonBlankString(obj, "environmentId") ?: continue
                val nodeId = strictNonBlankString(obj, "nodeId") ?: continue
                val remotePub = strictNonBlankString(obj, "remoteNoisePubB64") ?: continue
                val label = strictNonBlankString(obj, "label") ?: envId
                val deviceId = strictNonBlankString(obj, "deviceId").orEmpty()
                val relays = strictStringArray(obj, "relays").orEmpty()
                val direct = strictStringArray(obj, "direct").orEmpty()
                val rawRoute = strictNonBlankString(obj, "routeKind")
                val routeKind = rawRoute?.let { name ->
                    ConnectionRouteKind.entries.firstOrNull { it.name == name }
                } ?: CutoverMachineHydrator.inferRouteKind(direct)
                val rawPhoneKeyRef = strictNonBlankString(obj, "phoneKeyRef")
                val phoneKeyRef = rawPhoneKeyRef?.takeIf(CutoverMachineHydrator::isValidPhoneKeyRef)
                add(
                    CutoverPairedMachineRecord(
                        environmentId = envId,
                        label = label,
                        nodeId = nodeId,
                        remoteNoisePubB64 = remotePub,
                        deviceId = deviceId,
                        relays = relays,
                        direct = direct,
                        routeKind = routeKind,
                        phoneKeyRef = phoneKeyRef,
                    ),
                )
            }
        }
    }.getOrDefault(emptyList())

    companion object {
        const val KEY_PAIRED_HOSTS: String = "goat.native.paired-hosts.v1"
        const val KEY_ACTIVE_HOST_ID: String = "goat.native.active-host-id.v1"
        const val KEY_PHONE_NOISE_KEY: String = "goat.pen.identity.v1"

        internal fun strictNonBlankString(obj: JSONObject, key: String): String? {
            if (!obj.has(key) || obj.isNull(key)) return null
            val value = obj.opt(key) as? String ?: return null
            return value.trim().takeIf { it.isNotEmpty() }
        }

        internal fun strictStringArray(obj: JSONObject, key: String): List<String>? {
            if (!obj.has(key) || obj.isNull(key)) return null
            val arr = obj.opt(key) as? JSONArray ?: return null
            val out = ArrayList<String>(arr.length())
            for (i in 0 until arr.length()) {
                val elem = arr.opt(i) as? String ?: return null
                out.add(elem)
            }
            return out
        }
    }
}
