package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.StateFlow
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.UUID
import java.util.WeakHashMap
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.liveview.LiveViewHostRpc

/**
 * Shared base implementing all 16 `PAR-07` [ThreadControlOperationsClient] methods once over
 * [ThreadControlWireCodec], eliminating duplicated RPC wiring between [LiveInboxAndThreadsActions]
 * and [LiveViewRpcThreadControlAdapter].
 */
internal abstract class ThreadControlOperationsBase : ThreadControlOperationsClient {

    protected abstract fun resolveScoped(threadId: String): HostScopedThreadId

    protected abstract suspend fun dispatchControlRpc(
        scoped: HostScopedThreadId,
        method: String,
        params: JSONObject,
    ): CoreActionResult

    protected abstract suspend fun dispatchTurnItemRpc(
        scoped: HostScopedThreadId,
        params: JSONObject,
    ): CoreValueResult<JSONObject>

    protected abstract suspend fun dispatchMachineInterestRpc(
        environmentId: String?,
        machineNodeId: String,
        params: JSONObject,
    ): CoreActionResult

    private suspend inline fun dispatchThreadControl(
        threadId: String,
        method: String,
        buildParams: (rawThreadId: String) -> JSONObject?,
    ): CoreActionResult {
        val scoped = resolveScoped(threadId)
        val params = buildParams(scoped.threadId)
            ?: return CoreActionResult.Rejected("Invalid $method parameters.")
        return dispatchControlRpc(scoped, method, params)
    }

    override suspend fun goalControl(threadId: String, action: GoalControlAction): CoreActionResult =
        dispatchThreadControl(threadId, "goal_control") { ThreadControlWireCodec.goalControlParams(it, action) }

    override suspend fun persistenceControl(
        threadId: String,
        action: PersistenceControlAction,
        expectedRunId: String,
    ): CoreActionResult = dispatchThreadControl(threadId, "persistence_control") {
        ThreadControlWireCodec.persistenceControlParams(it, action, expectedRunId)
    }

    override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?): CoreActionResult {
        val targetRaw = resolveScoped(targetThreadId).threadId
        return dispatchThreadControl(threadId, "merge_back") {
            ThreadControlWireCodec.mergeBackParams(it, targetRaw, runId)
        }
    }

    override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode): CoreActionResult =
        dispatchThreadControl(threadId, "restore_thread_workspace") {
            ThreadControlWireCodec.restoreThreadWorkspaceParams(it, mode)
        }

    override suspend fun changeThreadWorkspace(
        threadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String>,
        expectedBranch: NullableGuard<String>,
    ): CoreActionResult = dispatchThreadControl(threadId, "change_thread_workspace") {
        ThreadControlWireCodec.changeThreadWorkspaceParams(it, workspaceStrategy, expectedWorktreePath, expectedBranch)
    }

    override suspend fun reorderQueuedInputs(
        threadId: String,
        inputIds: List<String>,
        expectedQueueRevision: Long?,
    ): CoreActionResult = dispatchThreadControl(threadId, "reorder_queued") {
        ThreadControlWireCodec.reorderQueuedParams(it, inputIds, expectedQueueRevision)
    }

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult =
        dispatchThreadControl(threadId, "promote_to_steer") {
            ThreadControlWireCodec.promoteToSteerParams(it, inputId)
        }

    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): CoreActionResult =
        dispatchThreadControl(threadId, "stop_held_turn") {
            ThreadControlWireCodec.stopHeldTurnParams(it, nativeTurnId)
        }

    override suspend fun revertCheckpoint(
        threadId: String,
        restoreFiles: Boolean,
        turn: Int?,
        undo: Boolean,
    ): CoreActionResult = dispatchThreadControl(threadId, "revert_checkpoint") {
        ThreadControlWireCodec.revertCheckpointParams(it, restoreFiles, turn, undo)
    }

    override suspend fun approveWorktreeScript(
        threadId: String,
        expectedRunId: String,
        expectedDigest: String,
    ): CoreActionResult = dispatchThreadControl(threadId, "approve_worktree_script") {
        ThreadControlWireCodec.approveWorktreeScriptParams(it, expectedRunId, expectedDigest)
    }

    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult =
        CoreActionResult.Unavailable("Raw item resync frame requires an attached live transport.")

    override suspend fun editQueuedInput(
        threadId: String,
        inputId: String,
        text: String,
        expectedQueueRevision: Long?,
    ): CoreActionResult = dispatchThreadControl(threadId, "edit_queued") {
        ThreadControlWireCodec.editQueuedParams(it, inputId, text, expectedQueueRevision)
    }

    override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?): CoreActionResult =
        dispatchThreadControl(threadId, "resume_queue") {
            ThreadControlWireCodec.resumeQueueParams(it, expectedQueueRevision)
        }

    override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>): CoreActionResult =
        dispatchThreadControl(threadId, "stop_agents") {
            ThreadControlWireCodec.stopAgentsParams(it, targets)
        }

    override suspend fun getTurnItem(
        threadId: String,
        itemId: String,
        runId: String?,
    ): CoreValueResult<JSONObject> {
        val scoped = resolveScoped(threadId)
        val params = ThreadControlWireCodec.getTurnItemParams(scoped.threadId, itemId, runId)
            ?: return CoreValueResult.Failure("Invalid get_turn_item parameters.")
        return dispatchTurnItemRpc(scoped, params)
    }

    override suspend fun setMachineInterest(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
    ): CoreActionResult {
        val params = ThreadControlWireCodec.setMachineInterestParams(machineNodeId, machineName, level)
            ?: return CoreActionResult.Rejected("Invalid set_machine_interest parameters.")
        return dispatchMachineInterestRpc(environmentId, machineNodeId, params)
    }
}

internal object ThreadControlOperationsRegistry {
    private val lock = Any()
    private val byInboxFlow = WeakHashMap<StateFlow<InboxQueueSnapshot>, WeakReference<LiveInboxAndThreadsActions>>()

    fun register(inboxFlow: StateFlow<InboxQueueSnapshot>, actions: LiveInboxAndThreadsActions) {
        synchronized(lock) { byInboxFlow[inboxFlow] = WeakReference(actions) }
    }

    fun lookup(inboxFlow: StateFlow<InboxQueueSnapshot>): LiveInboxAndThreadsActions? = synchronized(lock) {
        byInboxFlow[inboxFlow]?.get()
    }
}

/**
 * Resolves the live [ThreadControlOperationsClient] for any [GoatCoreClient] without reflection:
 * direct implementation -> registered [LiveInboxAndThreadsActions] -> fleet-aware [LiveViewHostRpc] adapter.
 */
fun resolveThreadControlOperationsClient(coreClient: GoatCoreClient): ThreadControlOperationsClient? {
    if (coreClient is ThreadControlOperationsClient) return coreClient
    if (coreClient is InboxQueueClient) {
        ThreadControlOperationsRegistry.lookup(coreClient.inboxQueue)?.let { return it }
    }
    if (coreClient is LiveViewHostRpc) {
        return LiveViewRpcThreadControlAdapter(coreClient, coreClient)
    }
    return null
}

private class LiveViewRpcThreadControlAdapter(
    private val coreClient: GoatCoreClient,
    private val rpc: LiveViewHostRpc,
) : ThreadControlOperationsBase() {

    private fun resolveTransportAndMachine(targetEnvId: String?): Pair<String?, JSONObject?> {
        val cleanTarget = targetEnvId?.trim()?.takeIf { it.isNotEmpty() } ?: return null to null
        val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == cleanTarget }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank()) {
            val hostName = catalogEnv.label.takeIf { it.isNotBlank() }
                ?: coreClient.workspace.value.hosts.firstOrNull { it.id == cleanTarget }?.name
                ?: cleanTarget
            val machineRef = JSONObject()
                .put("nodeId", cleanTarget)
                .put("name", hostName.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }.trim().ifEmpty { cleanTarget }.take(256))
            return fleet.transportEnvironmentId to machineRef
        }
        return cleanTarget to null
    }

    private fun attachMachineRef(targetEnvId: String?, params: JSONObject): Pair<String?, JSONObject> {
        val (transportEnv, machineRef) = resolveTransportAndMachine(targetEnvId)
        val wireParams = if (machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return transportEnv to wireParams
    }

    private fun CoreValueResult<String>.toActionResult(): CoreActionResult = when (this) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> if (isUnavailable) CoreActionResult.Unavailable(message) else CoreActionResult.Rejected(message)
    }

    override fun resolveScoped(threadId: String): HostScopedThreadId = HostScopedThreadId.parse(threadId)

    override suspend fun dispatchControlRpc(
        scoped: HostScopedThreadId,
        method: String,
        params: JSONObject,
    ): CoreActionResult {
        val (transportEnv, wireParams) = attachMachineRef(scoped.environmentId.ifBlank { null }, params)
        return rpc.performLiveViewRpc(transportEnv, method, wireParams, "crq-${UUID.randomUUID()}").toActionResult()
    }

    override suspend fun dispatchTurnItemRpc(
        scoped: HostScopedThreadId,
        params: JSONObject,
    ): CoreValueResult<JSONObject> {
        val (transportEnv, wireParams) = attachMachineRef(scoped.environmentId.ifBlank { null }, params)
        return when (val res = rpc.performLiveViewRpc(transportEnv, "get_turn_item", wireParams, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> runCatching { CoreValueResult.Success(JSONObject(res.value)) }
                .getOrElse { CoreValueResult.Failure("Malformed get_turn_item response.") }
        }
    }

    override suspend fun dispatchMachineInterestRpc(
        environmentId: String?,
        machineNodeId: String,
        params: JSONObject,
    ): CoreActionResult {
        // Always route `set_machine_interest` to the relaying hub for `machineNodeId` when present.
        val resolvedHub = resolveTransportAndMachine(machineNodeId).first
            ?.takeUnless { it == machineNodeId }
            ?: environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: resolveTransportAndMachine(environmentId).first
        return rpc.performLiveViewRpc(resolvedHub, "set_machine_interest", params, "crq-${UUID.randomUUID()}").toActionResult()
    }
}
