package si.goat.mobile.features.devtools.files

import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource

/** Where the open workspace lives: the machine that answers, the folder, and the thread when it is one's own. */
internal data class LiveFilesTarget(
    val environmentId: String?,
    val transportEnvId: String?,
    val machineRef: JSONObject?,
    val cwd: String,
    val rawThreadId: String?,
)

/** Finds [LiveFilesTarget] for the thread, project or folder a Files screen was opened with. */
internal class LiveFilesTargets(
    private val client: () -> GoatCoreClient,
    private val threadId: String?,
    private val environmentId: String?,
    private val projectId: String?,
    private val explicitCwd: String?,
    private val machineId: String?,
) {
    fun resolve(): LiveFilesTarget {
        val parsed = threadId?.let { HostScopedThreadId.parse(it) }
        val rawTid = parsed?.threadId?.takeIf { it.isNotBlank() }
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: parsed?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: client().workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: client().workspace.value.hosts.firstOrNull()?.id
        val cwd = resolveAbsoluteCwd(targetEnv, rawTid)
        val (transportEnv, machineRef) = resolveTransportAndMachine(targetEnv, machineId)
        return LiveFilesTarget(targetEnv, transportEnv, machineRef, cwd, rawTid)
    }

    private fun resolveAbsoluteCwd(targetEnv: String?, rawTid: String?): String {
        val explicit = explicitCwd?.trim().orEmpty()
        if (explicit.isNotEmpty() && explicit != ".") return explicit
        if (!rawTid.isNullOrBlank()) {
            val scoped = if (!targetEnv.isNullOrBlank()) HostScopedThreadId.format(targetEnv, rawTid) else rawTid
            val thread = client().workspace.value.threads.firstOrNull { row ->
                row.id == scoped || row.id == threadId ||
                    ((targetEnv.isNullOrBlank() || row.environmentId == targetEnv) &&
                        HostScopedThreadId.parse(row.id, row.environmentId).threadId == rawTid)
            }
            thread?.threadCwd?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            thread?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        val libProjects = (client() as? GoatLibraryClient)?.libraryProjects?.value.orEmpty()
        if (!projectId.isNullOrBlank()) {
            libProjects.firstOrNull { it.projectId == projectId && (targetEnv.isNullOrBlank() || it.environmentId == targetEnv) }
                ?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
            client().newTaskCatalog.value.projects
                .firstOrNull { it.id == projectId && (targetEnv.isNullOrBlank() || it.environmentId == targetEnv) }
                ?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }?.let { return it }
        }
        if (!targetEnv.isNullOrBlank()) {
            val envProjects = libProjects.filter { it.environmentId == targetEnv && it.workspaceRoot.isNotBlank() }
            if (envProjects.size == 1) return envProjects.first().workspaceRoot.trim()
            val catalogEnvProjects = client().newTaskCatalog.value.projects
                .filter { it.environmentId == targetEnv && it.workspaceRoot.isNotBlank() }
            if (catalogEnvProjects.size == 1) return catalogEnvProjects.first().workspaceRoot.trim()
        }
        return "."
    }

    private fun resolveTransportAndMachine(targetEnv: String?, explicitMachineId: String?): Pair<String?, JSONObject?> {
        val target = explicitMachineId?.trim()?.takeIf { it.isNotEmpty() }
            ?: targetEnv?.trim()?.takeIf { it.isNotEmpty() }
            ?: return null to null
        val catalogEnv = client().newTaskCatalog.value.environments.firstOrNull { it.environmentId == target }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank() && fleet.transportEnvironmentId != target) {
            return fleet.transportEnvironmentId to JSONObject().put("nodeId", target).put("name", catalogEnv.label.ifBlank { target })
        }
        val remoteMachinesMap = (client() as? GoatRemoteMachinesSource)?.remoteMachines?.value.orEmpty()
        val peerDisplayName = remoteMachinesMap[target]
        if (!peerDisplayName.isNullOrBlank()) {
            val transportHub = (client() as? FleetHubClient)?.fleetHubId?.value
                ?.takeIf { it.isNotBlank() && it != target && it !in remoteMachinesMap }
                ?: client().workspace.value.hosts.firstOrNull { it.isActive && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
                ?: client().workspace.value.hosts.firstOrNull { it.isOnline && it.id != target && !remoteMachinesMap.containsKey(it.id) }?.id
            return transportHub to JSONObject().put("nodeId", target).put("name", peerDisplayName)
        }
        if (!explicitMachineId.isNullOrBlank() && !targetEnv.isNullOrBlank() && explicitMachineId != targetEnv) {
            val label = client().workspace.value.hosts.firstOrNull { it.id == explicitMachineId }?.name ?: explicitMachineId
            return targetEnv to JSONObject().put("nodeId", explicitMachineId).put("name", label)
        }
        return (targetEnv?.takeIf { it.isNotBlank() } ?: target) to null
    }
}
