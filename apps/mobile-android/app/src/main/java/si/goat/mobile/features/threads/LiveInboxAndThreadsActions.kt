package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.UUID
import java.util.WeakHashMap
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.core.models.InboxItemKind
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxQueueKind
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.models.ThreadSummary

/** Wire enum for `ClientFrame::GoalControl.action` (`crates/goat2-contracts/src/goal.rs`). */
enum class GoalControlAction(val wireValue: String) {
    RESUME("resume"),
    PAUSE("pause"),
    CLEAR("clear"),
}

/** Wire enum for `ClientFrame::PersistenceControl.action` (`crates/goat2-contracts/src/model.rs`). */
enum class PersistenceControlAction(val wireValue: String) {
    PAUSE("pause"),
    RESUME("resume"),
}

/** Wire enum for `ClientFrame::RestoreThreadWorkspace.mode` (`crates/goat2-contracts/src/storage_cleanup.rs`). */
enum class WorkspaceRestoreMode(val wireValue: String) {
    RESTORE("restore"),
    FRESH("fresh"),
}

/** Wire enum for `ClientFrame::SetMachineInterest.level` (`crates/goat2-contracts/src/subscribe/cursors.rs`). */
enum class MachineInterestLevel(val wireValue: String) {
    FOCUS("focus"),
    VISIBLE("visible"),
    SUMMARY("summary"),
}

/** Tri-state nullable guard for `change_thread_workspace` (`expectedWorktreePath` / `expectedBranch`). */
sealed interface NullableGuard<out T> {
    data object Unspecified : NullableGuard<Nothing>
    data class Present<T>(val value: T?) : NullableGuard<T>
}

/** Closed-schema `workspaceStrategy` for `change_thread_workspace` (`crates/goat2-contracts/src/workspace.rs`). */
sealed interface ThreadWorkspaceStrategy {
    data class Root(val branch: String? = null) : ThreadWorkspaceStrategy
    data class Worktree(
        val baseRef: String? = null,
        val branch: String? = null,
        val startFromOrigin: Boolean? = null,
    ) : ThreadWorkspaceStrategy
}

/** Closed-schema target entry for `stop_agents` (`crates/goat2-contracts/src/stop_agents.rs`). */
sealed interface StopAgentTargetSpec {
    data class Thread(val threadId: String, val expectedRunId: String) : StopAgentTargetSpec
    data class Native(val driver: String, val subagentId: String, val expectedRunId: String) : StopAgentTargetSpec
}

/**
 * Complete `PAR-07` thread worktree, goal, persistence, checkpoint, agent & queue control RPC seam.
 * Every JSON payload matches the `client_frame` fixtures under `crates/goat2-contracts/tests/fixtures/`.
 */
interface ThreadControlOperationsClient {
    suspend fun goalControl(threadId: String, action: GoalControlAction): CoreActionResult

    suspend fun persistenceControl(
        threadId: String,
        action: PersistenceControlAction,
        expectedRunId: String,
    ): CoreActionResult

    suspend fun mergeBack(
        threadId: String,
        targetThreadId: String,
        runId: String? = null,
    ): CoreActionResult

    suspend fun restoreThreadWorkspace(
        threadId: String,
        mode: WorkspaceRestoreMode,
    ): CoreActionResult

    suspend fun changeThreadWorkspace(
        threadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String> = NullableGuard.Unspecified,
        expectedBranch: NullableGuard<String> = NullableGuard.Unspecified,
    ): CoreActionResult

    suspend fun reorderQueuedInputs(
        threadId: String,
        inputIds: List<String>,
        expectedQueueRevision: Long? = null,
    ): CoreActionResult

    suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult

    suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): CoreActionResult

    suspend fun revertCheckpoint(
        threadId: String,
        restoreFiles: Boolean,
        turn: Int? = null,
        undo: Boolean = false,
    ): CoreActionResult

    suspend fun approveWorktreeScript(
        threadId: String,
        expectedRunId: String,
        expectedDigest: String,
    ): CoreActionResult

    suspend fun resyncItem(
        environmentId: String?,
        subId: String,
        itemId: String,
    ): CoreActionResult

    suspend fun editQueuedInput(
        threadId: String,
        inputId: String,
        text: String,
        expectedQueueRevision: Long? = null,
    ): CoreActionResult

    suspend fun resumeQueue(
        threadId: String,
        expectedQueueRevision: Long? = null,
    ): CoreActionResult

    suspend fun stopAgents(
        threadId: String,
        targets: List<StopAgentTargetSpec>,
    ): CoreActionResult

    suspend fun getTurnItem(
        threadId: String,
        itemId: String,
        runId: String? = null,
    ): CoreValueResult<JSONObject>

    suspend fun setMachineInterest(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
    ): CoreActionResult
}

/**
 * Pure closed-schema JSON payload builders and fail-closed validators for all 16 `PAR-07` wire frames.
 */
object ThreadControlWireCodec {
    private val SHA256_LOWER_HEX = Regex("^[0-9a-f]{64}$")
    private val MACHINE_NODE_ID_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    private const val MAX_ID_LEN: Int = 256
    private const val MAX_STOP_AGENT_TARGETS: Int = 256
    private const val MAX_SAFE_U64: Long = 9_007_199_254_740_991L

    private fun validId(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_ID_LEN) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() }) return null
        return trimmed
    }

    private fun validQueueRevision(rev: Long?): Boolean = rev == null || rev in 0L..MAX_SAFE_U64

    fun goalControlParams(rawThreadId: String, action: GoalControlAction): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        return JSONObject()
            .put("threadId", tid)
            .put("action", action.wireValue)
    }

    fun persistenceControlParams(
        rawThreadId: String,
        action: PersistenceControlAction,
        expectedRunId: String,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val runId = validId(expectedRunId) ?: return null
        return JSONObject()
            .put("threadId", tid)
            .put("action", action.wireValue)
            .put("expectedRunId", runId)
    }

    fun mergeBackParams(
        rawThreadId: String,
        rawTargetThreadId: String,
        runId: String? = null,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val target = validId(rawTargetThreadId) ?: return null
        val cleanRun = if (runId != null) (validId(runId) ?: return null) else null
        return JSONObject()
            .put("threadId", tid)
            .put("targetThreadId", target)
            .apply { cleanRun?.let { put("runId", it) } }
    }

    fun restoreThreadWorkspaceParams(
        rawThreadId: String,
        mode: WorkspaceRestoreMode,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        return JSONObject()
            .put("threadId", tid)
            .put("mode", mode.wireValue)
    }

    fun changeThreadWorkspaceParams(
        rawThreadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String> = NullableGuard.Unspecified,
        expectedBranch: NullableGuard<String> = NullableGuard.Unspecified,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val strategyObj = when (workspaceStrategy) {
            is ThreadWorkspaceStrategy.Root -> JSONObject().put("type", "root").apply {
                workspaceStrategy.branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
            }
            is ThreadWorkspaceStrategy.Worktree -> JSONObject().put("type", "worktree").apply {
                workspaceStrategy.baseRef?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRef", it) }
                workspaceStrategy.branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
                workspaceStrategy.startFromOrigin?.let { put("startFromOrigin", it) }
            }
        }
        return JSONObject()
            .put("threadId", tid)
            .put("workspaceStrategy", strategyObj)
            .apply {
                when (expectedWorktreePath) {
                    NullableGuard.Unspecified -> Unit
                    is NullableGuard.Present -> put("expectedWorktreePath", expectedWorktreePath.value ?: JSONObject.NULL)
                }
                when (expectedBranch) {
                    NullableGuard.Unspecified -> Unit
                    is NullableGuard.Present -> put("expectedBranch", expectedBranch.value ?: JSONObject.NULL)
                }
            }
    }

    fun reorderQueuedParams(
        rawThreadId: String,
        inputIds: List<String>,
        expectedQueueRevision: Long? = null,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        if (!validQueueRevision(expectedQueueRevision)) return null
        val cleanIds = ArrayList<String>(inputIds.size)
        for (id in inputIds) {
            cleanIds.add(validId(id) ?: return null)
        }
        return JSONObject()
            .put("threadId", tid)
            .put("inputIds", JSONArray(cleanIds))
            .apply { expectedQueueRevision?.let { put("expectedQueueRevision", it) } }
    }

    fun promoteToSteerParams(rawThreadId: String, inputId: String): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val iid = validId(inputId) ?: return null
        return JSONObject()
            .put("threadId", tid)
            .put("inputId", iid)
    }

    fun stopHeldTurnParams(rawThreadId: String, nativeTurnId: String): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val turnId = validId(nativeTurnId) ?: return null
        return JSONObject()
            .put("threadId", tid)
            .put("nativeTurnId", turnId)
    }

    fun revertCheckpointParams(
        rawThreadId: String,
        restoreFiles: Boolean,
        turn: Int? = null,
        undo: Boolean = false,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        if (undo && turn != null) return null
        if (!undo && (turn == null || turn < 0)) return null
        return JSONObject()
            .put("threadId", tid)
            .put("restoreFiles", restoreFiles)
            .apply {
                if (undo) {
                    put("undo", true)
                } else if (turn != null) {
                    put("turn", turn)
                }
            }
    }

    fun approveWorktreeScriptParams(
        rawThreadId: String,
        expectedRunId: String,
        expectedDigest: String,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val runId = validId(expectedRunId) ?: return null
        val digest = expectedDigest.trim()
        if (!SHA256_LOWER_HEX.matches(digest)) return null
        return JSONObject()
            .put("threadId", tid)
            .put("expectedRunId", runId)
            .put("expectedDigest", digest)
    }

    fun resyncItemFrame(subId: String, itemId: String): JSONObject? {
        val cleanSub = validId(subId) ?: return null
        val cleanItem = validId(itemId) ?: return null
        return JSONObject()
            .put("type", "resync_item")
            .put("subId", cleanSub)
            .put("itemId", cleanItem)
    }

    fun editQueuedParams(
        rawThreadId: String,
        inputId: String,
        text: String,
        expectedQueueRevision: Long? = null,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val iid = validId(inputId) ?: return null
        val cleanText = text.trim()
        if (cleanText.isEmpty()) return null
        if (!validQueueRevision(expectedQueueRevision)) return null
        return JSONObject()
            .put("threadId", tid)
            .put("inputId", iid)
            .put("text", cleanText)
            .apply { expectedQueueRevision?.let { put("expectedQueueRevision", it) } }
    }

    fun resumeQueueParams(
        rawThreadId: String,
        expectedQueueRevision: Long? = null,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        if (!validQueueRevision(expectedQueueRevision)) return null
        return JSONObject()
            .put("threadId", tid)
            .apply { expectedQueueRevision?.let { put("expectedQueueRevision", it) } }
    }

    fun stopAgentsParams(rawThreadId: String, targets: List<StopAgentTargetSpec>): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        if (targets.isEmpty() || targets.size > MAX_STOP_AGENT_TARGETS) return null
        val seen = HashSet<String>(targets.size)
        val arr = JSONArray()
        for (target in targets) {
            when (target) {
                is StopAgentTargetSpec.Thread -> {
                    val childId = validId(HostScopedThreadId.parse(target.threadId).threadId) ?: return null
                    val runId = validId(target.expectedRunId) ?: return null
                    if (!seen.add("thread:$childId")) return null
                    arr.put(
                        JSONObject()
                            .put("kind", "thread")
                            .put("threadId", childId)
                            .put("expectedRunId", runId),
                    )
                }
                is StopAgentTargetSpec.Native -> {
                    val driver = validId(target.driver) ?: return null
                    val subagentId = validId(target.subagentId) ?: return null
                    val runId = validId(target.expectedRunId) ?: return null
                    if (!seen.add("native:$driver:$subagentId")) return null
                    arr.put(
                        JSONObject()
                            .put("kind", "native")
                            .put("driver", driver)
                            .put("subagentId", subagentId)
                            .put("expectedRunId", runId),
                    )
                }
            }
        }
        return JSONObject()
            .put("threadId", tid)
            .put("targets", arr)
    }

    fun getTurnItemParams(
        rawThreadId: String,
        itemId: String,
        runId: String? = null,
    ): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        val iid = validId(itemId) ?: return null
        val cleanRun = if (runId != null) (validId(runId) ?: return null) else null
        return JSONObject()
            .put("threadId", tid)
            .put("itemId", iid)
            .apply { cleanRun?.let { put("runId", it) } }
    }

    fun setMachineInterestParams(
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
    ): JSONObject? {
        val nodeId = validId(machineNodeId) ?: return null
        if (!MACHINE_NODE_ID_REGEX.matches(nodeId)) return null
        val sanitizedName = machineName
            .filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }
            .trim()
            .ifEmpty { nodeId }
            .take(MAX_ID_LEN)
        return JSONObject()
            .put("machine", JSONObject().put("nodeId", nodeId).put("name", sanitizedName))
            .put("level", level.wireValue)
    }
}

private object ThreadControlOperationsRegistry {
    private val lock = Any()
    private val byInboxFlow = WeakHashMap<StateFlow<InboxQueueSnapshot>, WeakReference<LiveInboxAndThreadsActions>>()

    fun register(inboxFlow: StateFlow<InboxQueueSnapshot>, actions: LiveInboxAndThreadsActions) {
        synchronized(lock) {
            byInboxFlow[inboxFlow] = WeakReference(actions)
        }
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
) : ThreadControlOperationsClient {

    /**
     * Resolves `(transportEnvironmentId, optionalMachineRef)` for fleet-relayed peers via
     * [GoatCoreClient.newTaskCatalog] and [GoatCoreClient.workspace] so [CutoverGatedGoatCoreClient]
     * routes remote peer RPCs cleanly through the relaying hub with `machine: { nodeId, name }`.
     */
    private fun resolveTransportAndMachine(targetEnvId: String?): Pair<String?, JSONObject?> {
        val cleanTarget = targetEnvId?.trim()?.takeIf { it.isNotEmpty() } ?: return null to null
        val catalogEnv = coreClient.newTaskCatalog.value.environments
            .firstOrNull { it.environmentId == cleanTarget }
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

    private suspend fun dispatch(threadId: String, method: String, params: JSONObject?): CoreActionResult {
        if (params == null) return CoreActionResult.Rejected("Invalid parameters for $method.")
        val scoped = HostScopedThreadId.parse(threadId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val wireParams = if (machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return when (
            val res = rpc.performLiveViewRpc(
                transportEnv,
                method,
                wireParams,
                "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
        }
    }

    override suspend fun goalControl(threadId: String, action: GoalControlAction): CoreActionResult =
        dispatch(threadId, "goal_control", ThreadControlWireCodec.goalControlParams(HostScopedThreadId.parse(threadId).threadId, action))

    override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String): CoreActionResult =
        dispatch(threadId, "persistence_control", ThreadControlWireCodec.persistenceControlParams(HostScopedThreadId.parse(threadId).threadId, action, expectedRunId))

    override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?): CoreActionResult =
        dispatch(
            threadId,
            "merge_back",
            ThreadControlWireCodec.mergeBackParams(
                HostScopedThreadId.parse(threadId).threadId,
                HostScopedThreadId.parse(targetThreadId).threadId,
                runId,
            ),
        )

    override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode): CoreActionResult =
        dispatch(threadId, "restore_thread_workspace", ThreadControlWireCodec.restoreThreadWorkspaceParams(HostScopedThreadId.parse(threadId).threadId, mode))

    override suspend fun changeThreadWorkspace(
        threadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String>,
        expectedBranch: NullableGuard<String>,
    ): CoreActionResult = dispatch(
        threadId,
        "change_thread_workspace",
        ThreadControlWireCodec.changeThreadWorkspaceParams(
            HostScopedThreadId.parse(threadId).threadId,
            workspaceStrategy,
            expectedWorktreePath,
            expectedBranch,
        ),
    )

    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?): CoreActionResult =
        dispatch(threadId, "reorder_queued", ThreadControlWireCodec.reorderQueuedParams(HostScopedThreadId.parse(threadId).threadId, inputIds, expectedQueueRevision))

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult =
        dispatch(threadId, "promote_to_steer", ThreadControlWireCodec.promoteToSteerParams(HostScopedThreadId.parse(threadId).threadId, inputId))

    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): CoreActionResult =
        dispatch(threadId, "stop_held_turn", ThreadControlWireCodec.stopHeldTurnParams(HostScopedThreadId.parse(threadId).threadId, nativeTurnId))

    override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean): CoreActionResult =
        dispatch(threadId, "revert_checkpoint", ThreadControlWireCodec.revertCheckpointParams(HostScopedThreadId.parse(threadId).threadId, restoreFiles, turn, undo))

    override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String): CoreActionResult =
        dispatch(threadId, "approve_worktree_script", ThreadControlWireCodec.approveWorktreeScriptParams(HostScopedThreadId.parse(threadId).threadId, expectedRunId, expectedDigest))

    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult =
        CoreActionResult.Unavailable("Raw item resync frame requires an attached live transport.")

    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?): CoreActionResult =
        dispatch(threadId, "edit_queued", ThreadControlWireCodec.editQueuedParams(HostScopedThreadId.parse(threadId).threadId, inputId, text, expectedQueueRevision))

    override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?): CoreActionResult =
        dispatch(threadId, "resume_queue", ThreadControlWireCodec.resumeQueueParams(HostScopedThreadId.parse(threadId).threadId, expectedQueueRevision))

    override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>): CoreActionResult =
        dispatch(threadId, "stop_agents", ThreadControlWireCodec.stopAgentsParams(HostScopedThreadId.parse(threadId).threadId, targets))

    override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> {
        val scoped = HostScopedThreadId.parse(threadId)
        val params = ThreadControlWireCodec.getTurnItemParams(scoped.threadId, itemId, runId)
            ?: return CoreValueResult.Failure("Invalid parameters for get_turn_item.")
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val wireParams = if (machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return when (val res = rpc.performLiveViewRpc(transportEnv, "get_turn_item", wireParams, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> runCatching { CoreValueResult.Success(JSONObject(res.value)) }
                .getOrElse { CoreValueResult.Failure("Malformed get_turn_item response.") }
        }
    }

    override suspend fun setMachineInterest(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
    ): CoreActionResult {
        val params = ThreadControlWireCodec.setMachineInterestParams(machineNodeId, machineName, level)
            ?: return CoreActionResult.Rejected("Invalid parameters for set_machine_interest.")
        // Always route `set_machine_interest` to the relaying hub for `machineNodeId` when present.
        val resolvedHub = resolveTransportAndMachine(machineNodeId).first
            ?.takeUnless { it == machineNodeId }
            ?: environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: resolveTransportAndMachine(environmentId).first
        return when (val res = rpc.performLiveViewRpc(resolvedHub, "set_machine_interest", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
        }
    }
}

/**
 * Live [InboxQueueClient] and [ThreadsListActionsClient] implementation for [LiveGoatCoreClient],
 * routing Decisions, Handoffs, Secrets, Custom Snooze, Rename, Settle, Pin, Archive, Delete, and
 * Fork mutations over canonical GOAT 2 host RPCs.
 */
internal class LiveInboxAndThreadsActions(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
) : InboxQueueClient, ThreadsListActionsClient, ThreadControlOperationsClient {

    private val openedSecretIds = MutableStateFlow<Set<String>>(emptySet())
    private val openedHandoffIds = MutableStateFlow<Set<String>>(emptySet())

    override val inboxQueue: StateFlow<InboxQueueSnapshot> = combine(
        runtime.workspaceFlow,
        openedSecretIds,
        openedHandoffIds,
    ) { snap, openedSecrets, openedHandoffs ->
        val hostsById = snap.hosts.associateBy { it.id }
        val threadTitlesById = snap.threads.associate { it.id to it.title }
        val items = snap.inboxItems.map { item ->
            val meta = runtime.inboxResolutionMeta(item.id)
            val parsed = HostScopedThreadId.parse(item.threadId, meta?.environmentId.orEmpty())
            val transportEnvId = meta?.environmentId?.ifBlank { null } ?: parsed.environmentId.ifBlank { null }
            val targetEnvId = meta?.remoteMachineNodeId?.ifBlank { null } ?: transportEnvId
            val machineId = targetEnvId.orEmpty()
            val machineLabel = meta?.remoteMachineName?.ifBlank { null }
                ?: targetEnvId?.let { hostsById[it]?.name }
                ?: transportEnvId?.let { hostsById[it]?.name }
                ?: snap.activeEnvironmentName.orEmpty()
            val resolvedThreadTitle = meta?.threadTitle?.takeIf { it.isNotBlank() }
                ?: threadTitlesById[item.threadId]?.takeIf { it.isNotBlank() }
                ?: item.title
            val rawKind = meta?.rawKind?.lowercase().orEmpty()
            val kind = when (rawKind) {
                "approval" -> InboxQueueKind.APPROVAL
                "question" -> InboxQueueKind.QUESTION
                "decision", "resend" -> InboxQueueKind.DECISION
                "handoff", "signin" -> InboxQueueKind.HANDOFF
                "secret" -> InboxQueueKind.SECRET
                else -> when (item.kind) {
                    InboxItemKind.APPROVAL -> InboxQueueKind.APPROVAL
                    InboxItemKind.QUESTION -> InboxQueueKind.QUESTION
                    InboxItemKind.DECISION, InboxItemKind.FAILURE, InboxItemKind.MENTION, InboxItemKind.RUN_ACTIVE, InboxItemKind.RUN_DONE ->
                        InboxQueueKind.DECISION
                }
            }
            val handoffActions = when {
                kind != InboxQueueKind.HANDOFF -> emptySet()
                rawKind == "signin" -> setOf(
                    InboxHandoffAction.OPENED,
                    InboxHandoffAction.COMPLETED,
                    InboxHandoffAction.DECLINED,
                    InboxHandoffAction.CANCELLED,
                )
                else -> setOf(
                    InboxHandoffAction.OPENED,
                    InboxHandoffAction.COMPLETED,
                    InboxHandoffAction.CANCELLED,
                )
            }
            val decisionOptions = meta?.options.orEmpty().map { (id, label) ->
                InboxDecisionOption(id = id, label = label, consequence = meta?.optionConsequences?.get(id))
            }
            val secretProviders = if (kind == InboxQueueKind.SECRET) {
                extractOnePasswordSecretProviders(
                    runtime.frames.hostSettingsFor(targetEnvId.orEmpty())
                        ?: runtime.frames.hostSettingsFor(transportEnvId.orEmpty()),
                )
            } else {
                emptyList()
            }
            val secretPrivacyNote = if (kind == InboxQueueKind.SECRET) {
                val hostLabel = machineLabel.ifBlank { "your computer" }
                "Stored encrypted on $hostLabel. Never sent to the model or logs."
            } else {
                null
            }
            val resolvedRequestId = if (meta != null) {
                meta.requestId.takeIf { it.isNotBlank() }
            } else {
                item.id
            }
            InboxQueueItem(
                id = item.id,
                kind = kind,
                machineId = machineId,
                machineLabel = machineLabel,
                threadTitle = resolvedThreadTitle,
                title = item.title,
                environmentId = targetEnvId,
                requestId = resolvedRequestId,
                threadId = meta?.threadId?.ifBlank { null } ?: parsed.threadId.ifBlank { item.threadId },
                detail = item.summary,
                routing = meta?.routing ?: InboxRouting(),
                approvalOptions = meta?.approvalOptions,
                approvalReason = meta?.approvalReason,
                approvalRequestKind = meta?.approvalRequestKind,
                questions = meta?.questions.orEmpty(),
                routedToAgent = meta?.routedToAgent == true,
                canOperate = true,
                responseCapability = meta?.responseCapability ?: InboxResponseCapability.LIVE,
                decisionOptions = decisionOptions,
                decisionRecommended = meta?.recommended,
                handoffActions = handoffActions,
                handoffOpened = item.id in openedHandoffs,
                handoffLocation = meta?.handoffLocation,
                handoffKind = meta?.handoffKind ?: InboxHandoffKind.STEP,
                handoffCanTarget = true,
                secretKind = meta?.secretKind ?: InboxSecretKind.SECRET,
                secretPendingHandoff = kind == InboxQueueKind.SECRET && meta?.secretPendingHandoff == true && item.id !in openedSecrets,
                secretProviders = secretProviders,
                secretPlaceholder = meta?.secretPlaceholder,
                secretCanAnswer = kind == InboxQueueKind.SECRET,
                secretPrivacyNote = secretPrivacyNote,
            )
        }
        InboxQueueSnapshot(items = items, isLoading = snap.isLoading)
    }.stateIn(runtime.scope, SharingStarted.Eagerly, InboxQueueSnapshot())

    init {
        ThreadControlOperationsRegistry.register(inboxQueue, this)
    }

    private fun resolveRefTransportAndMachine(ref: InboxRequestRef): Pair<String?, JSONObject?> {
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val remoteNode = meta?.remoteMachineNodeId
            ?: ref.machineId.takeIf { it.isNotBlank() && it != ref.environmentId }
        return runtime.resolveTransportAndMachine(
            targetEnvironmentId = meta?.environmentId?.ifBlank { null } ?: ref.environmentId.ifBlank { null },
            remoteMachineNodeId = remoteNode,
            remoteMachineName = meta?.remoteMachineName,
        )
    }

    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String): CoreActionResult {
        val normalized = when (decision.trim()) {
            "accept", "acceptForSession", "acceptAlways", "decline", "cancel" -> decision.trim()
            "accept_for_session" -> "acceptForSession"
            "accept_always" -> "acceptAlways"
            "approve", "allow" -> "accept"
            "deny", "reject" -> "decline"
            else -> "decline"
        }
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", normalized)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun answerInboxQuestions(
        ref: InboxRequestRef,
        answers: Map<String, InboxQuestionAnswer>,
    ): CoreActionResult {
        val answersObj = JSONObject()
        val flatText = buildList {
            for ((qid, ans) in answers) {
                when (ans) {
                    is InboxQuestionAnswer.Single -> {
                        answersObj.put(qid, ans.value)
                        add(ans.value)
                    }
                    is InboxQuestionAnswer.Multiple -> {
                        answersObj.put(qid, JSONArray(ans.values))
                        add(ans.values.joinToString(", "))
                    }
                }
            }
        }.joinToString("\n")
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", "answered")
            .put("text", flatText)
            .put("answers", answersObj)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val isResend = meta?.rawKind.equals("resend", ignoreCase = true) || optionId == "resend" || optionId == "dropped"
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .apply {
                if (isResend && (optionId == "resend" || optionId == "dropped")) {
                    put("outcome", optionId)
                } else {
                    put("outcome", "decided")
                    put("optionId", optionId)
                }
                machineRef?.let { put("machine", it) }
            }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction): CoreActionResult {
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val meta = runtime.inboxResolutionMeta(ref.itemId) ?: runtime.inboxResolutionMeta(ref.requestId)
        val rawKind = meta?.rawKind?.lowercase().orEmpty()
        if (action == InboxHandoffAction.OPENED) {
            // Host `handoff_take_over` strictly validates `RequestKind::Handoff` and refuses
            // `RequestKind::Signin`, so opening a signin card only marks it locally.
            if (rawKind == "signin") {
                openedHandoffIds.update { it + ref.itemId }
                return CoreActionResult.Accepted
            }
            val params = JSONObject()
                .put("threadId", ref.threadId)
                .put("requestId", ref.requestId)
                .apply { machineRef?.let { put("machine", it) } }
            val result = actions.rpcToAction(transportEnv, "handoff_take_over", params)
            if (result == CoreActionResult.Accepted) {
                openedHandoffIds.update { it + ref.itemId }
            }
            return result
        }
        val outcome = when (action) {
            InboxHandoffAction.COMPLETED -> "accept"
            InboxHandoffAction.ALLOW_SESSION -> "acceptForSession"
            InboxHandoffAction.ALLOW_ALWAYS -> "acceptAlways"
            // Host `resolve_request` accepts ONLY Accept|Cancel for RequestKind::Handoff (Decline is rejected),
            // whereas RequestKind::Signin accepts Decline.
            InboxHandoffAction.DECLINED -> if (rawKind == "handoff") "cancel" else "decline"
            InboxHandoffAction.CANCELLED -> "cancel"
            InboxHandoffAction.OPENED -> "accept"
        }
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("outcome", outcome)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.resolveRequestOrQueue(transportEnv, ref.threadId, params)
    }

    override suspend fun openInboxSecret(ref: InboxRequestRef): CoreActionResult {
        // GOAT 2 `handoff_take_over` strictly validates `kind == RequestKind::Handoff` and refuses
        // `kind == RequestKind::Secret`. Secret requests are answered directly via
        // `answer_secret_request`, so opening the secret form marks it locally without sending a
        // bogus `handoff_take_over` RPC.
        if (ref.requestId.isBlank() || ref.threadId.isBlank()) {
            return CoreActionResult.Rejected("Secret request context is unavailable.")
        }
        openedSecretIds.update { it + ref.itemId }
        return CoreActionResult.Accepted
    }

    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply): CoreActionResult {
        val answerJson = when (answer.kind) {
            "save" -> JSONObject()
                .put("type", "save")
                .put("secret", answer.fields["secret"].orEmpty())
            "save_login" -> JSONObject().apply {
                put("type", "save_login")
                put("username", answer.fields["username"].orEmpty())
                put("password", answer.fields["password"].orEmpty())
                answer.fields["authenticatorSetupKey"]?.takeIf { it.isNotBlank() }?.let {
                    put("authenticatorSetupKey", it)
                }
            }
            "save_card" -> JSONObject()
                .put("type", "save_card")
                .put("number", answer.fields["number"].orEmpty())
                .put("expiryMonth", answer.fields["expiryMonth"].orEmpty())
                .put("expiryYear", answer.fields["expiryYear"].orEmpty())
                .put("cvc", answer.fields["cvc"].orEmpty())
                .put("name", answer.fields["name"].orEmpty())
            "reference" -> JSONObject()
                .put("type", "reference")
                .put(
                    "reference",
                    JSONObject()
                        .put("provider", answer.fields["provider"].orEmpty())
                        .put("reference", answer.fields["reference"].orEmpty()),
                )
            else -> JSONObject().put("type", "decline")
        }
        val (transportEnv, machineRef) = resolveRefTransportAndMachine(ref)
        val params = JSONObject()
            .put("threadId", ref.threadId)
            .put("requestId", ref.requestId)
            .put("answer", answerJson)
            .apply { machineRef?.let { put("machine", it) } }
        return actions.rpcToAction(transportEnv, "answer_secret_request", params)
    }

    // ---- ThreadsListActionsClient ----

    override suspend fun settleThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "settle_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun unsettleThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "unsettle_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun snoozeThread(
        threadId: String,
        snoozedUntilEpochMs: Long,
        wakeLabel: String?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("snoozedUntil", LiveGoatCoreClientProjections.formatRfc3339Utc(snoozedUntilEpochMs))
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_SNOOZE_THREAD, params)
    }

    override suspend fun unsnoozeThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_UNSNOOZE_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun stopThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_STOP_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("seq", runtime.latestSeqForThread(scoped.compositeId))
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    override suspend fun markThreadUnread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("seq", 0L)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_MARK_READ, params)
    }

    override suspend fun renameThread(threadId: String, title: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("title", title.trim())
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "rename_thread", params)
    }

    override suspend fun deleteThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "delete_thread", JSONObject().put("threadId", scoped.threadId))
    }

    override suspend fun archiveThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("archived", true)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_ARCHIVE_THREAD, params)
    }

    override suspend fun pinThread(threadId: String, restoreOrderKey: String?): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            restoreOrderKey?.let { put("orderKey", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_PIN_THREAD, params)
    }

    override suspend fun unpinThread(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            LiveGoatCoreClient.METHOD_UNPIN_THREAD,
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinnedSiblings = runtime.workspaceFlow.value.threads
            .filter { it.isPinned && it.environmentId == scoped.environmentId }
            .sortedWith(
                compareBy<ThreadSummary> { runtime.frames.pinOrderKeyFor(it.id) ?: "\uFFFF" }
                    .thenByDescending { it.updatedEpochMs },
            )
        val currentIdx = pinnedSiblings.indexOfFirst { it.id == scoped.compositeId }
        val orderKey = when (direction) {
            ThreadMoveDirection.UP -> when {
                currentIdx > 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 2].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx - 1].id),
                )
                currentIdx == 1 -> FractionalOrderKey.between(
                    null,
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[0].id),
                )
                else -> FractionalOrderKey.between(
                    null,
                    pinnedSiblings.firstOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                )
            }
            ThreadMoveDirection.DOWN -> when {
                currentIdx in 0 until pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 1].id),
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[currentIdx + 2].id),
                )
                currentIdx == pinnedSiblings.lastIndex - 1 -> FractionalOrderKey.between(
                    runtime.frames.pinOrderKeyFor(pinnedSiblings[pinnedSiblings.lastIndex].id),
                    null,
                )
                else -> FractionalOrderKey.between(
                    pinnedSiblings.lastOrNull { it.id != scoped.compositeId }?.let { runtime.frames.pinOrderKeyFor(it.id) },
                    null,
                )
            }
        }
        val params = JSONObject().put("threadId", scoped.threadId).put("orderKey", orderKey)
        val result = actions.rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_pinned_thread", params)
        if (result == CoreActionResult.Accepted) {
            runtime.frames.setPinOrderKey(scoped.compositeId, orderKey)
        }
        return result
    }

    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).put("enabled", enabled)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "set_auto_settle", params)
    }

    override suspend fun turnThreadIntoProject(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val summary = runtime.workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }
        val params = JSONObject().apply {
            put("title", summary?.title?.takeIf { it.isNotBlank() } ?: scoped.threadId)
            summary?.threadCwd?.takeIf { it.isNotBlank() }?.let { put("workspaceRoot", it) }
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "create_project", params)
    }

    override suspend fun regenerateThreadTitle(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(
            scoped.environmentId.ifBlank { null },
            "regenerate_thread_title",
            JSONObject().put("threadId", scoped.threadId),
        )
    }

    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (newWorktree) put("worktree", JSONObject().put("includeUncommitted", true))
        }
        val res = runtime.performRoutedRpc(
            scoped.environmentId.ifBlank { null },
            "fork_thread",
            params,
            "crq-${UUID.randomUUID()}",
        )
        return when (res) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val newId = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                val composite = newId.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.format(envId, it) }
                CoreActionResult.Accepted to composite
            }
        }
    }

    override suspend fun discardPendingDraft(draftKey: String): CoreActionResult = CoreActionResult.Accepted

    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? {
        val res = runtime.performRoutedRpc(environmentId, "list_delete_receipts", JSONObject(), "crq-${UUID.randomUUID()}")
        return when (res) {
            is CoreValueResult.Failure -> null
            is CoreValueResult.Success -> true
        }
    }

    // ---- PAR-07: Thread Worktree, Goal & Queue Control RPCs ----

    override suspend fun goalControl(threadId: String, action: GoalControlAction): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.goalControlParams(scoped.threadId, action)
            ?: return CoreActionResult.Rejected("Invalid goal_control parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "goal_control", params)
    }

    override suspend fun persistenceControl(
        threadId: String,
        action: PersistenceControlAction,
        expectedRunId: String,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.persistenceControlParams(scoped.threadId, action, expectedRunId)
            ?: return CoreActionResult.Rejected("Invalid persistence_control parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "persistence_control", params)
    }

    override suspend fun mergeBack(
        threadId: String,
        targetThreadId: String,
        runId: String?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val targetScoped = runtime.resolveScopedThreadId(targetThreadId)
        val params = ThreadControlWireCodec.mergeBackParams(scoped.threadId, targetScoped.threadId, runId)
            ?: return CoreActionResult.Rejected("Invalid merge_back parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "merge_back", params)
    }

    override suspend fun restoreThreadWorkspace(
        threadId: String,
        mode: WorkspaceRestoreMode,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.restoreThreadWorkspaceParams(scoped.threadId, mode)
            ?: return CoreActionResult.Rejected("Invalid restore_thread_workspace parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "restore_thread_workspace", params)
    }

    override suspend fun changeThreadWorkspace(
        threadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String>,
        expectedBranch: NullableGuard<String>,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.changeThreadWorkspaceParams(
            scoped.threadId,
            workspaceStrategy,
            expectedWorktreePath,
            expectedBranch,
        ) ?: return CoreActionResult.Rejected("Invalid change_thread_workspace parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "change_thread_workspace", params)
    }

    override suspend fun reorderQueuedInputs(
        threadId: String,
        inputIds: List<String>,
        expectedQueueRevision: Long?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.reorderQueuedParams(scoped.threadId, inputIds, expectedQueueRevision)
            ?: return CoreActionResult.Rejected("Invalid reorder_queued parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "reorder_queued", params)
    }

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.promoteToSteerParams(scoped.threadId, inputId)
            ?: return CoreActionResult.Rejected("Invalid promote_to_steer parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "promote_to_steer", params)
    }

    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.stopHeldTurnParams(scoped.threadId, nativeTurnId)
            ?: return CoreActionResult.Rejected("Invalid stop_held_turn parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "stop_held_turn", params)
    }

    override suspend fun revertCheckpoint(
        threadId: String,
        restoreFiles: Boolean,
        turn: Int?,
        undo: Boolean,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.revertCheckpointParams(scoped.threadId, restoreFiles, turn, undo)
            ?: return CoreActionResult.Rejected("Invalid revert_checkpoint parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "revert_checkpoint", params)
    }

    override suspend fun approveWorktreeScript(
        threadId: String,
        expectedRunId: String,
        expectedDigest: String,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.approveWorktreeScriptParams(scoped.threadId, expectedRunId, expectedDigest)
            ?: return CoreActionResult.Rejected("Invalid approve_worktree_script parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "approve_worktree_script", params)
    }

    override suspend fun resyncItem(
        environmentId: String?,
        subId: String,
        itemId: String,
    ): CoreActionResult {
        val frame = ThreadControlWireCodec.resyncItemFrame(subId, itemId)
            ?: return CoreActionResult.Rejected("Invalid resync_item parameters.")
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(targetEnv)?.transportEnvironmentId
            ?: runtime.resolveTransportAndMachine(targetEnv).first
            ?: targetEnv
        return if (runtime.sendFireAndForgetFrame(transportEnv, frame)) {
            CoreActionResult.Accepted
        } else {
            CoreActionResult.Unavailable("Host is not connected.")
        }
    }

    override suspend fun editQueuedInput(
        threadId: String,
        inputId: String,
        text: String,
        expectedQueueRevision: Long?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.editQueuedParams(scoped.threadId, inputId, text, expectedQueueRevision)
            ?: return CoreActionResult.Rejected("Invalid edit_queued parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "edit_queued", params)
    }

    override suspend fun resumeQueue(
        threadId: String,
        expectedQueueRevision: Long?,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.resumeQueueParams(scoped.threadId, expectedQueueRevision)
            ?: return CoreActionResult.Rejected("Invalid resume_queue parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "resume_queue", params)
    }

    override suspend fun stopAgents(
        threadId: String,
        targets: List<StopAgentTargetSpec>,
    ): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.stopAgentsParams(scoped.threadId, targets)
            ?: return CoreActionResult.Rejected("Invalid stop_agents parameters.")
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "stop_agents", params)
    }

    override suspend fun getTurnItem(
        threadId: String,
        itemId: String,
        runId: String?,
    ): CoreValueResult<JSONObject> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = ThreadControlWireCodec.getTurnItemParams(scoped.threadId, itemId, runId)
            ?: return CoreValueResult.Failure("Invalid get_turn_item parameters.")
        return when (
            val res = runtime.performRoutedRpc(
                scoped.environmentId.ifBlank { null },
                "get_turn_item",
                params,
                "crq-${UUID.randomUUID()}",
            )
        ) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> runCatching { CoreValueResult.Success(JSONObject(res.value)) }
                .getOrElse { CoreValueResult.Failure("Malformed get_turn_item response.") }
        }
    }

    override suspend fun setMachineInterest(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
    ): CoreActionResult {
        val params = ThreadControlWireCodec.setMachineInterestParams(machineNodeId, machineName, level)
            ?: return CoreActionResult.Rejected("Invalid set_machine_interest parameters.")
        val cleanExplicitEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val transportEnv = runtime.resolveRouteTarget(machineNodeId)?.transportEnvironmentId
            ?: cleanExplicitEnv?.let { runtime.resolveRouteTarget(it)?.transportEnvironmentId ?: it }
            ?: runtime.resolveTransportAndMachine(machineNodeId).first
        return actions.rpcToAction(transportEnv, "set_machine_interest", params)
    }

    private fun extractOnePasswordSecretProviders(settings: JSONObject?): List<InboxSecretProvider> {
        val providersObj = settings?.optJSONObject("secretProviders") ?: return emptyList()
        val result = ArrayList<InboxSecretProvider>()
        val keys = providersObj.keys()
        while (keys.hasNext()) {
            val id = keys.next().trim()
            if (id.isEmpty()) continue
            val entry = providersObj.optJSONObject(id) ?: continue
            if (!entry.optString("kind", "").equals("one_password", ignoreCase = true)) continue
            val label = entry.optString("label", "").trim().ifEmpty { id }
            result.add(InboxSecretProvider(id = id, label = label))
        }
        return result
    }
}
