package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.RustFleetProjectorHandle
import si.goat.mobile.core.ffi.RustFleetProjectorStats

internal data class FleetPeerMachineRecord(
    val hubEnvironmentId: String,
    val nodeId: String,
    val name: String,
    val isOnline: Boolean,
    val routeKind: ConnectionRouteKind,
    val endpointSummary: String,
    val activeThreadCount: Int,
    val attentionCount: Int,
    val isLocalHub: Boolean,
    val penNodeId: String = "",
)

internal data class PoolOwnerRecord(
    val clusterId: String,
    val generation: String,
    val rosterRevision: String,
    val nodeId: String,
    val phase: String,
    val roster: Map<String, String> = emptyMap(),
) {
    val isReady: Boolean
        get() = phase.equals("ready", ignoreCase = true)

    fun toExpectedPoolOwnerJson(): JSONObject = JSONObject()
        .put("clusterId", clusterId)
        .put("generation", generation)
        .put("rosterRevision", rosterRevision)
        .put("nodeId", nodeId)
}

internal data class PoolMainBotRecord(
    val botId: String,
    val nodeId: String,
)

internal data class HostStatusRecord(
    val environmentId: String,
    val contractsVersion: Int,
    val pressureLevel: String,
    val diskLevel: String,
    val admissionBlocked: Boolean,
    val updatedAtMs: Long,
    val poolOwner: PoolOwnerRecord? = null,
    val poolMain: PoolMainBotRecord? = null,
    /** Whether the computer reads `quotedMessage`. Null until its own status says so. */
    val quotedReply: Boolean? = null,
    val sourceSocketId: String? = null,
    val invalidPoolOwner: Boolean = false,
)

/**
 * Decodes real `goat2-contracts` `HostFrame::Fleet`, `FleetSummary`, `FleetDelta`, and
 * `HostStatus` frames (`N13-308`) into peer machine records for [WorkspaceSnapshot.hosts],
 * delegating summary/delta suppression & dirty-machine filtering to Rust `FleetProjectorHandle`
 * (`fleet_ffi.rs`) via [DirectFleetBoardUsageUniFfi].
 */
internal class LiveGoatCoreClientFleetState(
    private val clockMs: () -> Long,
) {
    private val lock = Any()
    private val machinesByHubEnv = LinkedHashMap<String, LinkedHashMap<String, FleetPeerMachineRecord>>()
    private val hostStatusByEnv = LinkedHashMap<String, HostStatusRecord>()
    private val projectorsByEnv = LinkedHashMap<String, RustFleetProjectorHandle>()
    private val homeNodeByHubEnv = HashMap<String, String>()

    /** The node id of the fleet's Home (Hub) machine as [environmentId] reports it; null when none is set. */
    fun homeNodeId(environmentId: String): String? = synchronized(lock) { homeNodeByHubEnv[environmentId] }

    /** Whether [environmentId] has sent its machines. */
    fun hasReportedFleet(environmentId: String): Boolean = synchronized(lock) { environmentId in machinesByHubEnv }

    /** True when the Home machine changed. */
    private fun recordHome(environmentId: String, nodeId: String): Boolean = synchronized(lock) {
        val home = nodeId.trim().ifEmpty { null }
        val previous = if (home == null) homeNodeByHubEnv.remove(environmentId) else homeNodeByHubEnv.put(environmentId, home)
        previous != home
    }

    private fun projectorFor(environmentId: String): RustFleetProjectorHandle? = synchronized(lock) {
        projectorsByEnv[environmentId] ?: DirectFleetBoardUsageUniFfi.createFleetProjector()?.also {
            projectorsByEnv[environmentId] = it
        }
    }

    internal fun fleetProjectorStats(environmentId: String): RustFleetProjectorStats? =
        synchronized(lock) { projectorsByEnv[environmentId]?.let { runCatching { it.stats() }.getOrNull() } }

    fun clearEnvironment(environmentId: String) {
        val removed = synchronized(lock) {
            machinesByHubEnv.remove(environmentId)
            homeNodeByHubEnv.remove(environmentId)
            hostStatusByEnv.remove(environmentId)
            projectorsByEnv.remove(environmentId)
        }
        removed?.let {
            runCatching { it.reset() }
            runCatching { it.close() }
        }
    }

    fun markHubDisconnected(environmentId: String) {
        val projector = synchronized(lock) {
            val map = machinesByHubEnv[environmentId]
            if (map != null) {
                for ((nodeId, rec) in map.entries.toList()) {
                    map[nodeId] = rec.copy(isOnline = false, routeKind = ConnectionRouteKind.OFFLINE)
                }
            }
            projectorsByEnv[environmentId]
        }
        projector?.let { runCatching { it.reset() } }
    }

    fun allMachines(): List<FleetPeerMachineRecord> = synchronized(lock) {
        machinesByHubEnv.values.flatMap { it.values }
    }

    /** Finds a fleet peer by its `nodeId` or `penNodeId`, preferring an online hub relay. */
    fun relayHubForMachine(machineId: String): FleetPeerMachineRecord? {
        val trimmed = machineId.trim()
        if (trimmed.isEmpty()) return null
        return synchronized(lock) {
            val matches = machinesByHubEnv.values.flatMap { it.values }.filter { rec ->
                !rec.isLocalHub && (rec.nodeId == trimmed || (rec.penNodeId.isNotEmpty() && rec.penNodeId == trimmed))
            }
            matches.firstOrNull { it.isOnline } ?: matches.firstOrNull()
        }
    }

    fun hostStatus(environmentId: String): HostStatusRecord? = synchronized(lock) {
        hostStatusByEnv[environmentId]
    }

    fun allHostStatuses(): Map<String, HostStatusRecord> = synchronized(lock) {
        LinkedHashMap(hostStatusByEnv)
    }

    fun findTransportForPoolHub(targetNodeId: String, isConnected: (String) -> Boolean): Pair<String, HostStatusRecord>? =
        synchronized(lock) {
            for ((envId, status) in hostStatusByEnv) {
                if (!isConnected(envId)) continue
                if (status.poolOwner?.nodeId == targetNodeId || status.poolMain?.nodeId == targetNodeId) {
                    return envId to status
                }
            }
            for ((hubEnvId, peers) in machinesByHubEnv) {
                if (!isConnected(hubEnvId)) continue
                if (peers.containsKey(targetNodeId)) {
                    val status = hostStatusByEnv[hubEnvId] ?: HostStatusRecord(
                        environmentId = hubEnvId,
                        contractsVersion = 0,
                        pressureLevel = "nominal",
                        diskLevel = "nominal",
                        admissionBlocked = false,
                        updatedAtMs = clockMs(),
                    )
                    return hubEnvId to status
                }
            }
            null
        }

    fun handleFleetFrame(environmentId: String, root: JSONObject): Boolean {
        val snapshot = root.optJSONObject("snapshot") ?: return false
        val machinesArr = snapshot.optJSONArray("machines") ?: JSONArray()
        val parsed = LinkedHashMap<String, FleetPeerMachineRecord>(machinesArr.length())
        for (i in 0 until machinesArr.length()) {
            val entry = machinesArr.optJSONObject(i) ?: continue
            parseFleetMachineEntry(environmentId, entry, isSnapshotEntry = true)?.let { parsed[it.nodeId] = it }
        }
        synchronized(lock) {
            machinesByHubEnv[environmentId] = parsed
        }
        recordHome(environmentId, snapshot.optJSONObject("home")?.optNonNullString("nodeId").orEmpty())
        return true
    }

    /** Applies a raw `fleet_summary` or `fleet_delta` JSON frame through Rust `FleetProjectorHandle` first. */
    fun handleFleetFrameJson(environmentId: String, rawJson: String): Boolean {
        val effectiveJson = synchronized(lock) {
            val projector = projectorFor(environmentId)
            if (projector != null) {
                val outcome = runCatching { projector.applyFrameJson(rawJson) }.getOrNull()
                if (outcome != null && outcome.handled) {
                    if (outcome.suppressed) return false
                    outcome.filteredJson ?: rawJson
                } else {
                    rawJson
                }
            } else {
                rawJson
            }
        }
        val root = runCatching { JSONObject(effectiveJson) }.getOrNull() ?: return false
        return when (root.optNonNullString("type")) {
            "fleet_summary" -> applyFleetSummaryRoot(environmentId, root)
            "fleet_delta" -> applyFleetDeltaRoot(environmentId, root)
            "fleet" -> handleFleetFrame(environmentId, root)
            else -> false
        }
    }

    fun handleFleetSummaryFrame(environmentId: String, root: JSONObject): Boolean {
        // Read before the projector: it may drop a frame whose machines did not change.
        val homeChanged = recordHome(environmentId, root.optNonNullString("homeNodeId"))
        val effectiveRoot = filterThroughRustProjector(environmentId, root, "fleet_summary") ?: return homeChanged
        return applyFleetSummaryRoot(environmentId, effectiveRoot) || homeChanged
    }

    fun handleFleetDeltaFrame(environmentId: String, root: JSONObject): Boolean {
        // An absent Home did not change, null means it was cleared.
        val homeChanged = root.has("homeNodeId") && recordHome(environmentId, root.optNonNullString("homeNodeId"))
        val effectiveRoot = filterThroughRustProjector(environmentId, root, "fleet_delta") ?: return homeChanged
        return applyFleetDeltaRoot(environmentId, effectiveRoot) || homeChanged
    }

    private fun filterThroughRustProjector(
        environmentId: String,
        root: JSONObject,
        expectedType: String,
    ): JSONObject? {
        val frameJson = if (root.optNonNullString("type") == expectedType) {
            root.toString()
        } else {
            JSONObject(root.toString()).put("type", expectedType).toString()
        }
        val filtered = synchronized(lock) {
            val projector = projectorFor(environmentId) ?: return root
            val outcome = runCatching { projector.applyFrameJson(frameJson) }.getOrNull() ?: return root
            if (!outcome.handled) return root
            if (outcome.suppressed) return null
            outcome.filteredJson ?: return root
        }
        return if (filtered == frameJson) root else runCatching { JSONObject(filtered) }.getOrDefault(root)
    }

    private fun applyFleetSummaryRoot(environmentId: String, root: JSONObject): Boolean {
        val machinesArr = root.optJSONArray("machines") ?: return false
        val parsed = LinkedHashMap<String, FleetPeerMachineRecord>(machinesArr.length())
        for (i in 0 until machinesArr.length()) {
            val entry = machinesArr.optJSONObject(i) ?: continue
            parseFleetMachineEntry(environmentId, entry, isSnapshotEntry = false)?.let { parsed[it.nodeId] = it }
        }
        synchronized(lock) {
            machinesByHubEnv[environmentId] = parsed
        }
        return true
    }

    private fun applyFleetDeltaRoot(environmentId: String, root: JSONObject): Boolean {
        val updated = root.optJSONArray("updated")
        val removed = root.optJSONArray("removed")
        if (updated == null && removed == null) return false
        synchronized(lock) {
            val map = machinesByHubEnv.getOrPut(environmentId) { LinkedHashMap() }
            if (removed != null) {
                for (i in 0 until removed.length()) {
                    val nodeId = if (removed.isNull(i)) "" else removed.optString(i, "").trim()
                    if (nodeId.isNotEmpty()) map.remove(nodeId)
                }
            }
            if (updated != null) {
                for (i in 0 until updated.length()) {
                    val entry = updated.optJSONObject(i) ?: continue
                    val rec = parseFleetMachineEntry(environmentId, entry, isSnapshotEntry = false)
                    if (rec != null) {
                        map[rec.nodeId] = rec
                    } else {
                        val hiddenNodeId = (entry.optJSONObject("machine")?.optNonNullString("nodeId")
                            ?: entry.optNonNullString("nodeId")).trim()
                        if (hiddenNodeId.isNotEmpty()) map.remove(hiddenNodeId)
                    }
                }
            }
        }
        return true
    }

    fun handleHostStatusFrame(environmentId: String, root: JSONObject, socketId: String? = null): Boolean {
        val contractsVersion = root.optInt("contractsVersion", 0)
        val pressureLevel = root.optJSONObject("pressure")?.optNonNullString("level")
            ?.ifBlank { root.optNonNullString("pressure") }.orEmpty().ifBlank { "nominal" }
        val diskLevel = root.optJSONObject("disk")?.optNonNullString("level")
            ?.ifBlank { root.optNonNullString("disk") }.orEmpty().ifBlank { "nominal" }
        val admissionObj = root.optJSONObject("admission")
        val admissionBlocked = admissionObj?.optBoolean("blocked", false)
            ?: admissionObj?.optNonNullString("mode")?.equals("reject", ignoreCase = true)
            ?: false
        val owner = parsePoolOwner(root.optJSONObject("poolOwner"))
        synchronized(lock) {
            hostStatusByEnv[environmentId] = HostStatusRecord(
                environmentId = environmentId,
                sourceSocketId = socketId,
                contractsVersion = contractsVersion,
                pressureLevel = pressureLevel,
                diskLevel = diskLevel,
                admissionBlocked = admissionBlocked,
                updatedAtMs = clockMs(),
                poolOwner = owner,
                invalidPoolOwner = owner == null && root.has("poolOwner"),
                poolMain = parsePoolMain(root.optJSONObject("poolMain")),
                // A status about another machine says nothing about the computer that relayed it.
                quotedReply = if (root.isNull("machine")) root.optBoolean("quotedReply") else hostStatusByEnv[environmentId]?.quotedReply,
            )
        }
        return true
    }

    private fun parsePoolOwner(obj: JSONObject?): PoolOwnerRecord? {
        if (obj == null) return null
        val clusterId = obj.optNonNullString("clusterId").trim().ifEmpty { return null }
        val nodeId = obj.optNonNullString("nodeId").trim().ifEmpty { return null }
        val generation = if (obj.isNull("generation")) "" else obj.opt("generation")?.toString()?.trim().orEmpty()
        val rosterRevision = if (obj.isNull("rosterRevision")) "" else obj.opt("rosterRevision")?.toString()?.trim().orEmpty()
        if (generation.isEmpty() || rosterRevision.isEmpty()) return null
        val roster = LinkedHashMap<String, String>()
        obj.optJSONObject("roster")?.let { rosterObj ->
            val keys = rosterObj.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                val value = rosterObj.optNonNullString(key).trim()
                if (value.isNotEmpty()) roster[key] = value
            }
        }
        return PoolOwnerRecord(
            clusterId = clusterId,
            generation = generation,
            rosterRevision = rosterRevision,
            nodeId = nodeId,
            phase = obj.optNonNullString("phase").trim().ifEmpty { "preparing" },
            roster = roster,
        )
    }

    private fun parsePoolMain(obj: JSONObject?): PoolMainBotRecord? {
        if (obj == null) return null
        val botId = obj.optNonNullString("botId").trim().ifEmpty { return null }
        val nodeId = obj.optNonNullString("nodeId").trim().ifEmpty { return null }
        return PoolMainBotRecord(botId = botId, nodeId = nodeId)
    }

    private fun parseFleetMachineEntry(
        hubEnvironmentId: String,
        entry: JSONObject,
        isSnapshotEntry: Boolean,
    ): FleetPeerMachineRecord? {
        val statusObj = if (isSnapshotEntry) (entry.optJSONObject("status") ?: return null) else entry
        if (statusObj.optBoolean("hidden", false)) return null
        if (statusObj.has("enabled") && !statusObj.isNull("enabled") && !statusObj.optBoolean("enabled", true)) {
            return null
        }
        val machineObj = statusObj.optJSONObject("machine")
        if (isSnapshotEntry && machineObj == null) return null
        val nodeId = (machineObj?.optNonNullString("nodeId") ?: statusObj.optNonNullString("nodeId")).trim()
        if (nodeId.isEmpty()) return null
        val name = (machineObj?.optNonNullString("name") ?: statusObj.optNonNullString("name")).trim().ifEmpty { nodeId }
        val state = statusObj.optNonNullString("state").trim().lowercase()
        val isOnline = state == "online" || (!isSnapshotEntry && statusObj.optBoolean("online", false))
        val penNodeId = if (isSnapshotEntry) entry.optNonNullString("penNodeId").trim() else ""
        val pathRaw = statusObj.optNonNullString("path").trim().lowercase()
        val isLocalHub = if (isSnapshotEntry) {
            penNodeId.isEmpty() && statusObj.optJSONObject("link") == null &&
                (pathRaw == "local" || nodeId == hubEnvironmentId || pathRaw.isEmpty())
        } else {
            statusObj.optBoolean("isLocal", false) || statusObj.optBoolean("self", false) ||
                pathRaw == "local" || nodeId == hubEnvironmentId
        }
        val directRoute = if (isSnapshotEntry) statusObj.optJSONObject("directRoute") else null
        val directEndpoint = directRoute?.optNonNullString("address").orEmpty().trim()
            .ifEmpty { directRoute?.optNonNullString("url").orEmpty().trim() }
        val routeKind = when {
            !isOnline -> ConnectionRouteKind.OFFLINE
            si.goat.mobile.core.transport.PairingHostPersistence.isTailscaleEndpoint(directEndpoint) -> ConnectionRouteKind.TAILSCALE
            pathRaw == "direct" || directEndpoint.isNotEmpty() -> ConnectionRouteKind.DIRECT_LAN
            else -> ConnectionRouteKind.PEN_RELAY
        }
        val workObj = entry.optJSONObject("work")
        val running = workObj?.optInt("running", 0) ?: entry.optInt("running", 0)
        val attention = workObj?.optInt("attention", 0)
            ?: if (entry.has("waiting")) entry.optInt("waiting", 0) else entry.optInt("attention", 0)
        return FleetPeerMachineRecord(
            hubEnvironmentId = hubEnvironmentId,
            nodeId = nodeId,
            name = name,
            isOnline = isOnline,
            routeKind = routeKind,
            endpointSummary = directEndpoint.ifEmpty { if (isOnline) routeKind.label else "Offline" },
            activeThreadCount = running.coerceAtLeast(0),
            attentionCount = attention.coerceAtLeast(0),
            isLocalHub = isLocalHub,
            penNodeId = penNodeId,
        )
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
