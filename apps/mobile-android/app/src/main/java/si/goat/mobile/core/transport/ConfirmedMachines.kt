package si.goat.mobile.core.transport

import si.goat.mobile.core.ffi.PinProvenance

/** Which paired computers a person confirmed, and what account data may still change about them. The caller holds the lock of the records. */
internal class ConfirmedMachines(private val pins: MachinePinStore?, private val nowMs: () -> Long) {
    fun isConfirmed(host: PersistedPairedHost): Boolean = pins?.find(host.nodeId) != null

    /** A computer is confirmed only by the keys that the camera read from its screen, after pairing with exactly those keys. */
    fun scanned(host: PersistedPairedHost, qr: DecodedPenPairQr, source: PairingSource) {
        if (source != PairingSource.CAMERA || host.nodeId != qr.nodeId || host.remoteNoisePubB64 != qr.serverNoisePubB64) return
        pins?.save(MachinePin(host.machineKeys, PinProvenance.DIRECT_PAIRED, host.label, nowMs()))
    }

    /** False when the pin is still there. */
    fun forget(host: PersistedPairedHost): Boolean = pins?.remove(host.nodeId) != false

    /** The confirmed computer whose keys would change if [nodeId] and [noisePubB64] were saved for [environmentId]. */
    fun replacedBy(hosts: Map<String, PersistedPairedHost>, environmentId: String, nodeId: String, noisePubB64: String): PersistedPairedHost? =
        hosts[environmentId]?.takeIf { isConfirmed(it) && (it.nodeId != nodeId || it.remoteNoisePubB64 != noisePubB64) }
            ?: hosts.values.firstOrNull { it.nodeId == nodeId && it.remoteNoisePubB64 != noisePubB64 && isConfirmed(it) }

    /** Account data may change how a confirmed computer is reached, and never its keys or its name. */
    fun withAccountData(existing: PersistedPairedHost, label: String?, noisePubB64: String?, relays: List<String>, direct: List<String>): PersistedPairedHost {
        val isConfirmed = isConfirmed(existing)
        val accountKey = noisePubB64?.trim().orEmpty()
        if (isConfirmed && accountKey.isNotEmpty() && accountKey != existing.remoteNoisePubB64) return existing
        val mergedDirect = PairingHostPersistence.mergeDirectEndpoints(direct, existing.direct, existing.manualDirect)
        return existing.copy(
            label = label?.trim()?.takeIf { it.isNotEmpty() && !isConfirmed } ?: existing.label,
            remoteNoisePubB64 = accountKey.ifEmpty { existing.remoteNoisePubB64 },
            relays = relays.ifEmpty { existing.relays },
            direct = mergedDirect,
            routeKind = PairingHostPersistence.computeRouteKind(mergedDirect),
        )
    }

    /** The record of a computer that let this phone in through the account. It throws when that would change the keys of a confirmed one. */
    fun admitted(
        hosts: Map<String, PersistedPairedHost>, environmentId: String, nodeId: String, label: String, noisePubB64: String, deviceId: String,
        relays: List<String>, direct: List<String>, defaultRelays: () -> List<String>,
    ): PersistedPairedHost {
        val cleanNode = nodeId.trim()
        val prior = hosts[environmentId] ?: hosts.values.firstOrNull { it.nodeId == cleanNode }
        val savedEnvironmentId = environmentId.trim().ifEmpty { prior?.environmentId ?: cleanNode }
        // Refused as a whole: the new device id must never be saved beside keys that it does not belong to.
        val accountKey = noisePubB64.trim().ifEmpty { prior?.remoteNoisePubB64.orEmpty() }
        if (replacedBy(hosts, savedEnvironmentId, cleanNode.ifEmpty { prior?.nodeId.orEmpty() }, accountKey) != null) {
            throw IllegalStateException(LiveGoatCoreClientPairing.KEYS_CHANGED_REASON)
        }
        val confirmedName = hosts.values.firstOrNull { it.nodeId == cleanNode && isConfirmed(it) }?.label
        val mergedDirect = PairingHostPersistence.mergeDirectEndpoints(direct, prior?.direct.orEmpty(), prior?.manualDirect.orEmpty())
        return PersistedPairedHost(
            environmentId = savedEnvironmentId,
            label = confirmedName ?: label.trim().ifEmpty { prior?.label ?: savedEnvironmentId },
            nodeId = cleanNode.ifEmpty { prior?.nodeId ?: savedEnvironmentId },
            remoteNoisePubB64 = accountKey,
            deviceId = deviceId.trim().ifEmpty { prior?.deviceId.orEmpty() },
            relays = relays.ifEmpty { prior?.relays.orEmpty().ifEmpty(defaultRelays) },
            direct = mergedDirect,
            routeKind = PairingHostPersistence.computeRouteKind(mergedDirect),
            isEnabled = true,
            manualDirect = prior?.manualDirect.orEmpty(),
        )
    }
}
