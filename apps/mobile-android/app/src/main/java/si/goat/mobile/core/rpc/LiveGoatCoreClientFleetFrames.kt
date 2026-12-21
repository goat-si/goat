package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind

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
)

/**
 * Decodes real `goat2-contracts` `HostFrame::Fleet`, `FleetSummary`, `FleetDelta`, and
 * `HostStatus` frames (`N13-308`) into peer machine records for [WorkspaceSnapshot.hosts].
 */
internal class LiveGoatCoreClientFleetState(
    private val clockMs: () -> Long,
) {
    private val lock = Any()
    private val machinesByHubEnv = LinkedHashMap<String, LinkedHashMap<String, FleetPeerMachineRecord>>()
    private val hostStatusByEnv = LinkedHashMap<String, HostStatusRecord>()

    fun clearEnvironment(environmentId: String) {
        synchronized(lock) {
            machinesByHubEnv.remove(environmentId)
            hostStatusByEnv.remove(environmentId)
        }
    }

    fun markHubDisconnected(environmentId: String) {
        synchronized(lock) {
            val map = machinesByHubEnv[environmentId] ?: return
            for ((nodeId, rec) in map.entries.toList()) {
                map[nodeId] = rec.copy(isOnline = false, routeKind = ConnectionRouteKind.OFFLINE)
            }
        }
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
            val rec = parseFleetMachine(environmentId, entry) ?: continue
            parsed[rec.nodeId] = rec
        }
        synchronized(lock) {
            machinesByHubEnv[environmentId] = parsed
        }
        return true
    }

    fun handleFleetSummaryFrame(environmentId: String, root: JSONObject): Boolean {
        val machinesArr = root.optJSONArray("machines") ?: return false
        val parsed = LinkedHashMap<String, FleetPeerMachineRecord>(machinesArr.length())
        for (i in 0 until machinesArr.length()) {
            val entry = machinesArr.optJSONObject(i) ?: continue
            val rec = parseFleetMachineSummary(environmentId, entry) ?: continue
            parsed[rec.nodeId] = rec
        }
        synchronized(lock) {
            machinesByHubEnv[environmentId] = parsed
        }
        return true
    }

    fun handleFleetDeltaFrame(environmentId: String, root: JSONObject): Boolean {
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
                    val rec = parseFleetMachineSummary(environmentId, entry)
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

    fun handleHostStatusFrame(environmentId: String, root: JSONObject): Boolean {
        val contractsVersion = root.optInt("contractsVersion", 0)
        val pressureObj = root.optJSONObject("pressure")
        val diskObj = root.optJSONObject("disk")
        val admissionObj = root.optJSONObject("admission")
        val pressureLevel = pressureObj?.optNonNullString("level")
            ?.ifBlank { root.optNonNullString("pressure") }
            .orEmpty()
            .ifBlank { "nominal" }
        val diskLevel = diskObj?.optNonNullString("level")
            ?.ifBlank { root.optNonNullString("disk") }
            .orEmpty()
            .ifBlank { "nominal" }
        val admissionBlocked = admissionObj?.optBoolean("blocked", false)
            ?: admissionObj?.optNonNullString("mode")?.equals("reject", ignoreCase = true)
            ?: false
        val poolOwner = parsePoolOwner(root.optJSONObject("poolOwner"))
        val poolMain = parsePoolMain(root.optJSONObject("poolMain"))
        synchronized(lock) {
            hostStatusByEnv[environmentId] = HostStatusRecord(
                environmentId = environmentId,
                contractsVersion = contractsVersion,
                pressureLevel = pressureLevel,
                diskLevel = diskLevel,
                admissionBlocked = admissionBlocked,
                updatedAtMs = clockMs(),
                poolOwner = poolOwner,
                poolMain = poolMain,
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
        val phase = obj.optNonNullString("phase").trim().ifEmpty { "preparing" }
        val rosterObj = obj.optJSONObject("roster")
        val roster = LinkedHashMap<String, String>()
        if (rosterObj != null) {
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
            phase = phase,
            roster = roster,
        )
    }

    private fun parsePoolMain(obj: JSONObject?): PoolMainBotRecord? {
        if (obj == null) return null
        val botId = obj.optNonNullString("botId").trim().ifEmpty { return null }
        val nodeId = obj.optNonNullString("nodeId").trim().ifEmpty { return null }
        return PoolMainBotRecord(botId = botId, nodeId = nodeId)
    }

    private fun parseFleetMachine(hubEnvironmentId: String, entry: JSONObject): FleetPeerMachineRecord? {
        val statusObj = entry.optJSONObject("status") ?: return null
        if (statusObj.optBoolean("hidden", false)) return null
        if (statusObj.has("enabled") && !statusObj.isNull("enabled") && !statusObj.optBoolean("enabled", true)) {
            return null
        }
        val machineObj = statusObj.optJSONObject("machine") ?: return null
        val nodeId = machineObj.optNonNullString("nodeId").trim()
        if (nodeId.isEmpty()) return null
        val name = machineObj.optNonNullString("name").trim().ifEmpty { nodeId }
        val state = statusObj.optNonNullString("state").trim().lowercase()
        val isOnline = state == "online"
        val penNodeId = entry.optNonNullString("penNodeId").trim()
        val hasLink = statusObj.optJSONObject("link") != null
        val pathRaw = statusObj.optNonNullString("path").trim().lowercase()
        val isLocalHub = (penNodeId.isEmpty() && !hasLink && (pathRaw == "local" || nodeId == hubEnvironmentId || pathRaw.isEmpty()))

        val directRoute = statusObj.optJSONObject("directRoute")
        val directEndpoint = directRoute?.optNonNullString("address").orEmpty().trim()
            .ifEmpty { directRoute?.optNonNullString("url").orEmpty().trim() }
        val routeKind = when {
            !isOnline -> ConnectionRouteKind.OFFLINE
            directEndpoint.startsWith("100.") -> ConnectionRouteKind.TAILSCALE
            pathRaw == "direct" || directEndpoint.isNotEmpty() -> ConnectionRouteKind.DIRECT_LAN
            else -> ConnectionRouteKind.PEN_RELAY
        }
        val workObj = entry.optJSONObject("work")
        val running = workObj?.optInt("running", 0)?.coerceAtLeast(0) ?: 0
        val attention = workObj?.optInt("attention", 0)?.coerceAtLeast(0) ?: 0

        return FleetPeerMachineRecord(
            hubEnvironmentId = hubEnvironmentId,
            nodeId = nodeId,
            name = name,
            isOnline = isOnline,
            routeKind = routeKind,
            endpointSummary = directEndpoint.ifEmpty { if (isOnline) routeKind.label else "Offline" },
            activeThreadCount = running,
            attentionCount = attention,
            isLocalHub = isLocalHub,
            penNodeId = penNodeId,
        )
    }

    private fun parseFleetMachineSummary(hubEnvironmentId: String, entry: JSONObject): FleetPeerMachineRecord? {
        if (entry.optBoolean("hidden", false)) return null
        if (entry.has("enabled") && !entry.isNull("enabled") && !entry.optBoolean("enabled", true)) {
            return null
        }
        val machineObj = entry.optJSONObject("machine")
        val nodeId = (machineObj?.optNonNullString("nodeId") ?: entry.optNonNullString("nodeId")).trim()
        if (nodeId.isEmpty()) return null
        val name = (machineObj?.optNonNullString("name") ?: entry.optNonNullString("name")).trim().ifEmpty { nodeId }
        val state = entry.optNonNullString("state").trim().lowercase()
        val isOnline = state == "online" || entry.optBoolean("online", false)
        val pathRaw = entry.optNonNullString("path").trim().lowercase()
        val isLocalHub = entry.optBoolean("isLocal", false) ||
            entry.optBoolean("self", false) ||
            pathRaw == "local" ||
            nodeId == hubEnvironmentId
        val workObj = entry.optJSONObject("work")
        val running = workObj?.optInt("running", 0) ?: entry.optInt("running", 0)
        val attention = workObj?.optInt("attention", 0)
            ?: if (entry.has("waiting")) entry.optInt("waiting", 0) else entry.optInt("attention", 0)
        val routeKind = when {
            !isOnline -> ConnectionRouteKind.OFFLINE
            pathRaw == "direct" -> ConnectionRouteKind.DIRECT_LAN
            else -> ConnectionRouteKind.PEN_RELAY
        }
        return FleetPeerMachineRecord(
            hubEnvironmentId = hubEnvironmentId,
            nodeId = nodeId,
            name = name,
            isOnline = isOnline,
            routeKind = routeKind,
            endpointSummary = if (isOnline) routeKind.label else "Offline",
            activeThreadCount = running.coerceAtLeast(0),
            attentionCount = attention.coerceAtLeast(0),
            isLocalHub = isLocalHub,
        )
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
