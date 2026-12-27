package si.goat.mobile.features.threads.list

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.features.inbox.InboxUnreadableThreadsStore
import si.goat.mobile.features.settings.machines.cloudagents.CloudAgentsRules
import si.goat.mobile.features.settings.projectoverview.servers.ProjectServersRules
import si.goat.mobile.features.threads.ThreadListItemMetadata

/** The scope that lets this phone change threads (RN `AuthOrchestrationOperateScope`). */
private const val OPERATE_SCOPE = "orchestration:operate"

/**
 * What a paired host said this phone may do there. Null means the host has not said yet.
 *
 * - [canOperate]: `phone_hello.scopes`. A hello without scopes is an older pairing, which may operate.
 * - [softDeleteReceipts]: `host_status.softDeleteReceipts`. False means a delete is permanent.
 * - [remoteThreadCommands]: `host_status.remoteThreadCommands`. The host forwards pin, settle, snooze and
 *   rename to the machine that owns a thread (RN `remoteThreadCommandsCapability`).
 * - [runsCloudAgents]: the host starts cloud agents with its own accounts, as the shared core reads `host_status`.
 * - [runsProjectServers]: the host keeps local servers for projects, as the shared core reads `host_status`.
 * - [markReadMany]: `host_status.markReadMany`. One command marks many threads of one machine read.
 * - [remoteDeleteArchive]: `host_status.remoteDeleteArchive`. The host forwards archive and delete there too.
 */
internal data class ThreadHostAccess(
    val canOperate: Boolean? = null,
    val softDeleteReceipts: Boolean? = null,
    val remoteThreadCommands: Boolean? = null,
    val remoteDeleteArchive: Boolean = false,
    val runsCloudAgents: Boolean = false,
    val runsProjectServers: Boolean = false,
    val markReadMany: Boolean = false,
    /** `phone_hello.hello.capabilities`: the host moves threads between projects for a phone, here and on computers behind it. */
    val movesToProject: Boolean = false,
    /** `phone_hello.hello`: set when this app and the host speak no common version of the phone wire. */
    val protocolMismatch: HostProtocolMismatch? = null,
)

/** How a machine without its own connection is reached: the paired host, and the machine's id and name there. */
internal data class ThreadHostRoute(
    val transportEnvironmentId: String,
    val machineNodeId: String,
    val machineName: String?,
)

internal data class ThreadHostAccessSnapshot(
    val byEnvironment: Map<String, ThreadHostAccess> = emptyMap(),
    /** The ways to reach a machine, one for each paired host that relays it. */
    val routes: Map<String, List<ThreadHostRoute>> = emptyMap(),
) {
    /** The access that applies to a thread on [environmentId]: its own host's, else the relaying host's that allows most. */
    fun accessFor(environmentId: String): ThreadHostAccess? =
        byEnvironment[environmentId] ?: routesTo(environmentId).firstNotNullOfOrNull { byEnvironment[it.transportEnvironmentId] }

    /** The routes to a machine, starting with the paired host that allows most there. */
    fun routesTo(environmentId: String): List<ThreadHostRoute> =
        routes[environmentId].orEmpty().sortedByDescending { route ->
            val access = byEnvironment[route.transportEnvironmentId]
            when {
                access?.canOperate == true -> if (access.remoteThreadCommands == true) 3 else 2
                access?.canOperate == null -> 1
                else -> 0
            }
        }

    fun routeThrough(transportEnvironmentId: String?, environmentId: String): ThreadHostRoute? =
        routes[environmentId]?.firstOrNull { it.transportEnvironmentId == transportEnvironmentId }
}

/**
 * Keeps the access facts from `phone_hello` and `host_status` that the thread list needs
 * (RN `state/session.ts` scopes, `packages/goat2-client/src/hostStatusFlags.ts`).
 */
internal object ThreadHostAccessStore {
    private val _snapshot = MutableStateFlow(ThreadHostAccessSnapshot())
    val snapshot: StateFlow<ThreadHostAccessSnapshot> = _snapshot.asStateFlow()

    fun acceptFrame(environmentId: String, frame: JSONObject) {
        // A status relayed for another machine says nothing about the paired host.
        if (environmentId.isBlank() || !frame.isNull("machine")) return
        when (frame.optString("type")) {
            // A new session starts with unknown status flags until its own host_status arrives.
            "phone_hello" -> {
                HostListFrames.ensureRegistered()
                put(environmentId) {
                    ThreadHostAccess(
                        canOperate = readOperateScope(frame), movesToProject = announces(frame, SET_PROJECT_CAPABILITY),
                        protocolMismatch = HostProtocolMismatch.of(frame),
                    )
                }
            }
            "host_status" -> put(environmentId) { current ->
                current.copy(
                    softDeleteReceipts = frame.opt("softDeleteReceipts") as? Boolean,
                    remoteThreadCommands = frame.opt("remoteThreadCommands") == true,
                    remoteDeleteArchive = frame.opt("remoteDeleteArchive") == true,
                    markReadMany = frame.opt("markReadMany") == true,
                    runsCloudAgents = CloudAgentsRules.core.isAvailable(frame.toString()),
                    runsProjectServers = ProjectServersRules.core.isAvailable(frame.toString()),
                )
            }
        }
    }

    fun recordRoute(environmentId: String, route: ThreadHostRoute) {
        if (_snapshot.value.routeThrough(route.transportEnvironmentId, environmentId) == route) return
        _snapshot.update { state ->
            val others = state.routes[environmentId].orEmpty().filter { it.transportEnvironmentId != route.transportEnvironmentId }
            state.copy(routes = state.routes + (environmentId to others + route))
        }
    }

    fun clearForTesting() {
        _snapshot.value = ThreadHostAccessSnapshot()
        HostSnoozePresetsStore.clearForTesting()
        InboxUnreadableThreadsStore.clearForTesting()
    }

    private fun put(environmentId: String, change: (ThreadHostAccess) -> ThreadHostAccess) {
        _snapshot.update { state ->
            val next = change(state.byEnvironment[environmentId] ?: ThreadHostAccess())
            state.copy(byEnvironment = state.byEnvironment + (environmentId to next))
        }
    }

    private fun announces(hello: JSONObject, capability: String): Boolean {
        val named = hello.optJSONObject("hello")?.optJSONArray("capabilities") ?: return false
        return (0 until named.length()).any { named.optString(it).trim() == capability }
    }

    private fun readOperateScope(hello: JSONObject): Boolean {
        if (hello.isNull("scopes")) return true
        val scopes = hello.optJSONArray("scopes") ?: return false
        return (0 until scopes.length()).any { scopes.optString(it) == OPERATE_SCOPE }
    }
}

/**
 * Applies the host's current answer to a row. A card can be parsed before its host has said hello, so the row
 * reads the access again here. Rows that did not come from a host connection keep their own values.
 */
internal fun ThreadListItemMetadata.withHostAccess(access: ThreadHostAccess?): ThreadListItemMetadata = when {
    access != null -> copy(
        canOperate = access.canOperate == true,
        operateScopePending = access.canOperate == null,
        remoteThreadCommandsSupported = access.remoteThreadCommands == true,
    )
    operateScopePending -> copy(canOperate = false, remoteThreadCommandsSupported = false)
    else -> this
}
