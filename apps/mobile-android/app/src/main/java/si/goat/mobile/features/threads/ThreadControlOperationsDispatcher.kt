package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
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

/** One hook trust or enablement mutation in a `codex_hooks` update batch (`codex_hooks.rs:146`). */
data class CodexHookStateUpdateSpec(
    val hookId: String,
    val trustedHash: String? = null,
    val enabled: Boolean? = null,
)

/** Closed-schema `request` payload for `ClientFrame::CodexHooks` (`codex_hooks.rs:169`). */
sealed interface CodexHooksRequestSpec {
    val instanceId: String?
    val cwd: String?
    val threadId: String?

    data class List(
        override val instanceId: String? = null,
        override val cwd: String? = null,
        override val threadId: String? = null,
        val forceRefresh: Boolean? = null,
    ) : CodexHooksRequestSpec

    data class Update(
        override val instanceId: String? = null,
        override val cwd: String? = null,
        override val threadId: String? = null,
        val updates: kotlin.collections.List<CodexHookStateUpdateSpec>,
    ) : CodexHooksRequestSpec
}

/** Strict `oneOf` target for `ClientFrame::RemoveWorktree` (`client_frame_machines.rs:269`). */
sealed interface WorktreeRemoveTarget {
    data class Path(val path: String) : WorktreeRemoveTarget
    data class Thread(val threadId: String) : WorktreeRemoveTarget
}

/** Parsed answer from `checkpoint_restore` / `checkpoint_redo` (`host_frame/checkpoint_*.json`). */
data class CheckpointRestoreResult(
    val status: String,
    val planHash: String?,
    val redoId: String?,
    val created: Int,
    val modified: Int,
    val deleted: Int,
    val raw: JSONObject,
)

/** Parsed answer from `locate_thread` (`CommandValue.threadLocation`). */
data class ThreadLocationResult(
    val threadId: String,
    val machineNodeId: String?,
    val machineName: String?,
    val raw: JSONObject,
)

/**
 * Pure closed-schema JSON builders & fail-closed validators matching `goat2-contracts` for
 * `checkpoint_restore`, `checkpoint_redo`, `codex_hooks`, `cancel_project_clone`,
 * `remove_worktree`, `open_machine`, `locate_thread`, and `run_storage_cleanup`.
 */
object ThreadControlExtendedOpsCodec {
    private val CHECKPOINT_ID_REGEX = Regex("^turn:(0|[1-9][0-9]{0,8})$")
    private val PLAN_HASH_REGEX = Regex("^[0-9a-f]{64}$")
    private val REDO_ID_REGEX = Regex("^([0-9a-f]{40}|[0-9a-f]{64})$")
    private val MACHINE_NODE_ID_REGEX = Regex("^[A-Za-z0-9][A-Za-z0-9._-]{0,255}$")
    private const val MAX_ID_LEN = 256
    private const val MAX_PATH_LEN = 4096
    private const val MAX_HOOK_ID_LEN = 128
    private const val MAX_HOOK_HASH_LEN = 512
    private const val MAX_HOOK_UPDATES = 512

    private fun validId(raw: String?, maxLen: Int = MAX_ID_LEN): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > maxLen) return null
        if (trimmed.any { it.isISOControl() || it.isWhitespace() }) return null
        return trimmed
    }

    private fun validPath(raw: String?): String? {
        val trimmed = raw?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.length > MAX_PATH_LEN) return null
        if (trimmed.any { it.isISOControl() }) return null
        return trimmed
    }

    private fun rawThread(threadId: String?): String? =
        validId(threadId?.let { HostScopedThreadId.parse(it).threadId })

    fun checkpointRestoreParams(
        rawThreadId: String,
        checkpointId: String,
        dryRun: Boolean,
        expectedPlanHash: String? = null,
    ): JSONObject? {
        val tid = rawThread(rawThreadId) ?: return null
        val cid = checkpointId.trim()
        if (!CHECKPOINT_ID_REGEX.matches(cid)) return null
        val cleanHash = expectedPlanHash?.trim()?.takeIf { it.isNotEmpty() }
        if (!dryRun && cleanHash == null) return null
        if (cleanHash != null && !PLAN_HASH_REGEX.matches(cleanHash)) return null
        return JSONObject()
            .put("threadId", tid)
            .put("checkpointId", cid)
            .put("dryRun", dryRun)
            .apply { cleanHash?.let { put("expectedPlanHash", it) } }
    }

    fun checkpointRedoParams(rawThreadId: String, redoId: String): JSONObject? {
        val tid = rawThread(rawThreadId) ?: return null
        val rid = redoId.trim()
        if (!REDO_ID_REGEX.matches(rid)) return null
        return JSONObject().put("threadId", tid).put("redoId", rid)
    }

    fun codexHooksParams(request: CodexHooksRequestSpec, isRemotePeer: Boolean = false): JSONObject? {
        val cleanInst = if (request.instanceId != null) (validId(request.instanceId) ?: return null) else null
        val cleanTid = if (request.threadId != null) (rawThread(request.threadId) ?: return null) else null
        val cleanCwd = if (request.cwd != null && !(isRemotePeer && cleanTid == null)) {
            validPath(request.cwd) ?: return null
        } else {
            null
        }
        val reqObj = JSONObject().apply {
            cleanInst?.let { put("instanceId", it) }
            cleanCwd?.let { put("cwd", it) }
            cleanTid?.let { put("threadId", it) }
        }
        when (request) {
            is CodexHooksRequestSpec.List -> {
                reqObj.put("op", "list")
                request.forceRefresh?.let { reqObj.put("forceRefresh", it) }
            }
            is CodexHooksRequestSpec.Update -> {
                if (request.updates.isEmpty() || request.updates.size > MAX_HOOK_UPDATES) return null
                reqObj.put("op", "update")
                val arr = JSONArray()
                for (u in request.updates) {
                    val hid = validId(u.hookId, MAX_HOOK_ID_LEN) ?: return null
                    val hash = if (u.trustedHash != null) {
                        u.trustedHash.trim().takeIf { it.isNotEmpty() && it.length <= MAX_HOOK_HASH_LEN && it.none(Char::isISOControl) }
                            ?: return null
                    } else {
                        null
                    }
                    if (hash == null && u.enabled == null) return null
                    arr.put(
                        JSONObject().put("hookId", hid).apply {
                            hash?.let { put("trustedHash", it) }
                            u.enabled?.let { put("enabled", it) }
                        },
                    )
                }
                reqObj.put("updates", arr)
            }
        }
        return JSONObject().put("request", reqObj)
    }

    fun cancelProjectCloneParams(cloneId: String): JSONObject? {
        val cid = validId(cloneId) ?: return null
        return JSONObject().put("cloneId", cid)
    }

    fun removeWorktreeParams(
        target: WorktreeRemoveTarget,
        force: Boolean? = null,
        deleteBranch: Boolean? = null,
        deleteUnsavedBranch: Boolean? = null,
    ): JSONObject? = when (target) {
        is WorktreeRemoveTarget.Path -> {
            val path = validPath(target.path) ?: return null
            JSONObject().put("path", path)
        }
        is WorktreeRemoveTarget.Thread -> {
            val tid = rawThread(target.threadId) ?: return null
            JSONObject().put("threadId", tid)
        }
    }.apply {
        force?.let { put("force", it) }
        deleteBranch?.let { put("deleteBranch", it) }
        deleteUnsavedBranch?.let { put("deleteUnsavedBranch", it) }
    }

    fun openMachineParams(machineNodeId: String, machineName: String): JSONObject? {
        val nodeId = validId(machineNodeId) ?: return null
        if (!MACHINE_NODE_ID_REGEX.matches(nodeId)) return null
        val safeName = machineName
            .filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }
            .trim()
            .ifEmpty { nodeId }
            .take(MAX_ID_LEN)
        return JSONObject().put("machine", JSONObject().put("nodeId", nodeId).put("name", safeName))
    }

    fun locateThreadParams(rawThreadId: String): JSONObject? {
        val tid = rawThread(rawThreadId) ?: return null
        return JSONObject().put("threadId", tid)
    }

    fun runStorageCleanupParams(background: Boolean, isRemotePeer: Boolean): JSONObject =
        JSONObject().apply { if (background || isRemotePeer) put("background", true) }

    fun parseCheckpointRestoreResult(root: JSONObject): CheckpointRestoreResult {
        val ans = root.optJSONObject("answer") ?: root
        val plan = ans.optJSONObject("plan")
        fun optStr(obj: JSONObject?, key: String): String? =
            if (obj != null && obj.has(key) && !obj.isNull(key)) obj.optString(key, "").ifBlank { null } else null
        return CheckpointRestoreResult(
            status = optStr(ans, "status") ?: "unknown",
            planHash = optStr(plan, "planHash") ?: optStr(ans, "planHash"),
            redoId = optStr(ans, "redoId"),
            created = plan?.optJSONArray("created")?.length() ?: ans.optInt("created", 0),
            modified = plan?.optJSONArray("modified")?.length() ?: ans.optInt("modified", 0),
            deleted = plan?.optJSONArray("deleted")?.length() ?: ans.optInt("deleted", 0),
            raw = ans,
        )
    }

    fun parseThreadLocationResult(root: JSONObject, fallbackThreadId: String): ThreadLocationResult {
        val loc = root.optJSONObject("threadLocation") ?: root.optJSONObject("value")?.optJSONObject("threadLocation") ?: root
        val machine = loc.optJSONObject("machine")
        fun optStr(obj: JSONObject?, key: String): String? =
            if (obj != null && obj.has(key) && !obj.isNull(key)) obj.optString(key, "").ifBlank { null } else null
        return ThreadLocationResult(
            threadId = optStr(loc, "threadId") ?: fallbackThreadId,
            machineNodeId = optStr(machine, "nodeId") ?: optStr(loc, "nodeId"),
            machineName = optStr(machine, "name"),
            raw = loc,
        )
    }
}

/**
 * Extended Beta .18 thread/project/machine/storage operations seam (`P1-A5`, `P1-A7`).
 */
interface ExtendedThreadOperationsClient {
    suspend fun checkpointRestore(
        threadId: String,
        checkpointId: String,
        dryRun: Boolean,
        expectedPlanHash: String? = null,
    ): CoreValueResult<CheckpointRestoreResult>

    suspend fun checkpointRedo(
        threadId: String,
        redoId: String,
    ): CoreValueResult<CheckpointRestoreResult>

    suspend fun codexHooks(
        environmentId: String?,
        request: CodexHooksRequestSpec,
    ): CoreValueResult<JSONObject>

    suspend fun cancelProjectClone(
        environmentId: String?,
        cloneId: String,
    ): CoreActionResult

    suspend fun removeWorktree(
        environmentId: String?,
        target: WorktreeRemoveTarget,
        force: Boolean? = null,
        deleteBranch: Boolean? = null,
        deleteUnsavedBranch: Boolean? = null,
    ): CoreValueResult<JSONObject>

    suspend fun openMachine(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
    ): CoreActionResult

    suspend fun locateThread(
        environmentId: String?,
        threadId: String,
    ): CoreValueResult<ThreadLocationResult>

    suspend fun runStorageCleanup(
        environmentId: String?,
        background: Boolean = false,
    ): CoreValueResult<JSONObject>
}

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

/**
 * Resolves the live [ExtendedThreadOperationsClient] for any [GoatCoreClient] without reflection.
 */
fun resolveExtendedThreadOperationsClient(coreClient: GoatCoreClient): ExtendedThreadOperationsClient? {
    if (coreClient is ExtendedThreadOperationsClient) return coreClient
    if (coreClient is LiveViewHostRpc) {
        return LiveViewRpcThreadControlAdapter(coreClient, coreClient)
    }
    return null
}

private class LiveViewRpcThreadControlAdapter(
    private val coreClient: GoatCoreClient,
    private val rpc: LiveViewHostRpc,
) : ThreadControlOperationsBase(), ExtendedThreadOperationsClient {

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
        is CoreValueResult.Failure -> if (isUnavailable) CoreActionResult.Unavailable(message) else CoreActionResult.Rejected(message, reason = errorCode)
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

    override suspend fun checkpointRestore(
        threadId: String,
        checkpointId: String,
        dryRun: Boolean,
        expectedPlanHash: String?,
    ): CoreValueResult<CheckpointRestoreResult> {
        val scoped = resolveScoped(threadId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        if (machineRef != null) {
            return CoreValueResult.Failure("checkpoint_restore is only supported on a direct local host.", isUnavailable = true, errorCode = "local_ui_only")
        }
        val params = ThreadControlExtendedOpsCodec.checkpointRestoreParams(scoped.threadId, checkpointId, dryRun, expectedPlanHash)
            ?: return CoreValueResult.Failure("Invalid checkpoint_restore parameters.", errorCode = "invalid_request")
        return when (val res = rpc.performLiveViewRpc(transportEnv, "checkpoint_restore", params, null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    override suspend fun checkpointRedo(
        threadId: String,
        redoId: String,
    ): CoreValueResult<CheckpointRestoreResult> {
        val scoped = resolveScoped(threadId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        if (machineRef != null) {
            return CoreValueResult.Failure("checkpoint_redo is only supported on a direct local host.", isUnavailable = true, errorCode = "local_ui_only")
        }
        val params = ThreadControlExtendedOpsCodec.checkpointRedoParams(scoped.threadId, redoId)
            ?: return CoreValueResult.Failure("Invalid checkpoint_redo parameters.", errorCode = "invalid_request")
        return when (val res = rpc.performLiveViewRpc(transportEnv, "checkpoint_redo", params, null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
            )
        }
    }

    override suspend fun codexHooks(
        environmentId: String?,
        request: CodexHooksRequestSpec,
    ): CoreValueResult<JSONObject> {
        val scopedThreadEnv = request.threadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { HostScopedThreadId.parse(it).environmentId.trim().takeIf(String::isNotEmpty) }
        val (transportEnv, machineRef) = resolveTransportAndMachine(scopedThreadEnv ?: environmentId)
        val params = ThreadControlExtendedOpsCodec.codexHooksParams(request, isRemotePeer = machineRef != null)
            ?: return CoreValueResult.Failure("Invalid codex_hooks parameters.", errorCode = "invalid_request")
        val wireParams = if (machineRef != null) JSONObject(params.toString()).put("machine", machineRef) else params
        return when (val res = rpc.performLiveViewRpc(transportEnv, "codex_hooks", wireParams, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject())
        }
    }

    override suspend fun cancelProjectClone(environmentId: String?, cloneId: String): CoreActionResult {
        val (transportEnv, machineRef) = resolveTransportAndMachine(environmentId)
        if (machineRef != null) {
            return CoreActionResult.Unavailable("cancel_project_clone is only supported on a direct local host.")
        }
        val params = ThreadControlExtendedOpsCodec.cancelProjectCloneParams(cloneId)
            ?: return CoreActionResult.Rejected("Invalid cancel_project_clone parameters.")
        return rpc.performLiveViewRpc(transportEnv, "cancel_project_clone", params, "crq-${UUID.randomUUID()}").toActionResult()
    }

    override suspend fun removeWorktree(
        environmentId: String?,
        target: WorktreeRemoveTarget,
        force: Boolean?,
        deleteBranch: Boolean?,
        deleteUnsavedBranch: Boolean?,
    ): CoreValueResult<JSONObject> {
        val effectiveEnv = when (target) {
            is WorktreeRemoveTarget.Thread -> HostScopedThreadId.parse(target.threadId).environmentId.ifBlank { environmentId.orEmpty() }.ifBlank { null }
            is WorktreeRemoveTarget.Path -> environmentId
        }
        val (transportEnv, machineRef) = resolveTransportAndMachine(effectiveEnv)
        if (target is WorktreeRemoveTarget.Path && machineRef != null) {
            return CoreValueResult.Failure("remove_worktree by path is only valid on a direct local host.", isUnavailable = true, errorCode = "invalid_request")
        }
        val params = ThreadControlExtendedOpsCodec.removeWorktreeParams(target, force, deleteBranch, deleteUnsavedBranch)
            ?: return CoreValueResult.Failure("Invalid remove_worktree parameters.", errorCode = "invalid_request")
        val wireParams = if (target is WorktreeRemoveTarget.Thread && machineRef != null) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return when (val res = rpc.performLiveViewRpc(transportEnv, "remove_worktree", wireParams, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject())
        }
    }

    override suspend fun openMachine(
        environmentId: String?,
        machineNodeId: String,
        machineName: String,
    ): CoreActionResult {
        val params = ThreadControlExtendedOpsCodec.openMachineParams(machineNodeId, machineName)
            ?: return CoreActionResult.Rejected("Invalid open_machine parameters.")
        val (nodeTransport, nodeMachine) = resolveTransportAndMachine(machineNodeId)
        val resolvedHub = if (nodeMachine != null && !nodeTransport.isNullOrBlank()) {
            nodeTransport
        } else {
            resolveTransportAndMachine(environmentId).first ?: nodeTransport
        }
        return rpc.performLiveViewRpc(resolvedHub, "open_machine", params, "crq-${UUID.randomUUID()}").toActionResult()
    }

    override suspend fun locateThread(
        environmentId: String?,
        threadId: String,
    ): CoreValueResult<ThreadLocationResult> {
        val scoped = resolveScoped(threadId)
        val params = ThreadControlExtendedOpsCodec.locateThreadParams(scoped.threadId)
            ?: return CoreValueResult.Failure("Invalid locate_thread parameters.", errorCode = "invalid_request")
        val targetEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() } ?: scoped.environmentId.ifBlank { null }
        val transportEnv = resolveTransportAndMachine(targetEnv).first
        return when (val res = rpc.performLiveViewRpc(transportEnv, "locate_thread", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                ThreadControlExtendedOpsCodec.parseThreadLocationResult(
                    runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject(),
                    scoped.threadId,
                ),
            )
        }
    }

    override suspend fun runStorageCleanup(
        environmentId: String?,
        background: Boolean,
    ): CoreValueResult<JSONObject> {
        val (transportEnv, machineRef) = resolveTransportAndMachine(environmentId)
        val params = ThreadControlExtendedOpsCodec.runStorageCleanupParams(background, isRemotePeer = machineRef != null).apply {
            machineRef?.let { put("machine", it) }
        }
        return when (val res = rpc.performLiveViewRpc(transportEnv, "run_storage_cleanup", params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject())
        }
    }
}
