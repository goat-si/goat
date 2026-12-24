package si.goat.mobile.core.transport

import org.json.JSONObject
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.ffi.SecretSealBridge
import si.goat.mobile.core.storage.SecureSecretStore

/** A computer whose keys a person confirmed on this phone. */
data class MachinePin(
    val keys: MachineKeys,
    val provenance: PinProvenance,
    /** The name at the time it was confirmed. Account data may not change it. */
    val name: String,
    val confirmedAtMs: Long,
)

/**
 * The confirmed computers of this phone, one entry per Pen node id, apart from the list of paired computers: that list is written
 * from several places, also from account data. An entry that is missing or cannot be read means that nothing was confirmed.
 */
class MachinePinStore(private val store: SecureSecretStore) {
    fun find(nodeId: String): MachinePin? {
        if (nodeId.isBlank()) return null
        val json = runCatching { store.getString(key(nodeId))?.let(::JSONObject) }.getOrNull() ?: return null
        fun text(name: String) = (json.opt(name) as? String)?.takeIf { it.isNotBlank() }
        return MachinePin(
            keys = MachineKeys(
                environmentId = text("environmentId") ?: return null,
                nodeId = text("nodeId")?.takeIf { it == nodeId } ?: return null,
                noisePubB64 = text("noisePub") ?: return null,
            ),
            provenance = PinProvenance.fromWire(text("provenance")) ?: return null,
            name = text("name").orEmpty(),
            confirmedAtMs = json.optLong("confirmedAtMs", 0L),
        )
    }

    /** Only the camera and the check with six digits may call this. */
    fun save(pin: MachinePin): Boolean {
        if (!pin.keys.isComplete) return false
        val json = JSONObject()
            .put("environmentId", pin.keys.environmentId)
            .put("nodeId", pin.keys.nodeId)
            .put("noisePub", pin.keys.noisePubB64)
            .put("provenance", pin.provenance.wire)
            .put("name", pin.name)
            .put("confirmedAtMs", pin.confirmedAtMs)
        return runCatching { store.putString(key(pin.keys.nodeId), json.toString()) }.getOrDefault(false)
    }

    /** False when the entry is still there. */
    fun remove(nodeId: String): Boolean = runCatching {
        store.remove(key(nodeId))
        !store.contains(key(nodeId))
    }.getOrDefault(false)

    /** The pin of [target], when Rust says that it covers these exact keys and that [hub] is another computer. */
    fun validFor(target: MachineKeys, hub: MachineKeys?, seal: SecretSealBridge): MachinePin? =
        find(target.nodeId)?.takeIf { seal.pinIsValid(it.keys, it.provenance, target, hub) }

    private fun key(nodeId: String) = "goat.native.machine-pin.v1.$nodeId"
}

internal val PersistedPairedHost.machineKeys: MachineKeys get() = MachineKeys(environmentId, nodeId, remoteNoisePubB64)
