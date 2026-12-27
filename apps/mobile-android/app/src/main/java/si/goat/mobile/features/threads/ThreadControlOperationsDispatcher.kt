package si.goat.mobile.features.threads

import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.UUID
import java.util.WeakHashMap
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActionsQueueBackfill
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.rpc.RoutedRpcParamsOutcome
import si.goat.mobile.core.rpc.ThreadQueueSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.liveview.LiveViewHostRpc

/** One hook trust or enablement mutation in a `codex_hooks` update batch (`codex_hooks.rs:146`). */
data class CodexHookStateUpdateSpec(val hookId: String, val trustedHash: String? = null, val enabled: Boolean? = null)

/** Closed-schema `request` payload for `ClientFrame::CodexHooks` (`codex_hooks.rs:169`). */
sealed interface CodexHooksRequestSpec {
    val instanceId: String?; val cwd: String?; val threadId: String?
    data class List(
        override val instanceId: String? = null, override val cwd: String? = null,
        override val threadId: String? = null, val forceRefresh: Boolean? = null,
    ) : CodexHooksRequestSpec
    data class Update(
        override val instanceId: String? = null, override val cwd: String? = null,
        override val threadId: String? = null, val updates: kotlin.collections.List<CodexHookStateUpdateSpec>,
    ) : CodexHooksRequestSpec
}

/** Strict `oneOf` target for `ClientFrame::RemoveWorktree` (`client_frame_machines.rs:269`). */
sealed interface WorktreeRemoveTarget {
    data class Path(val path: String) : WorktreeRemoveTarget
    data class Thread(val threadId: String) : WorktreeRemoveTarget
}

/** Parsed answer from `checkpoint_restore` / `checkpoint_redo`. */
data class CheckpointRestoreResult(
    val status: String, val planHash: String?, val redoId: String?,
    val created: Int, val modified: Int, val deleted: Int, val raw: JSONObject,
)

/** Parsed answer from `locate_thread` (`CommandValue.threadLocation`). */
data class ThreadLocationResult(val threadId: String, val machineNodeId: String?, val machineName: String?, val raw: JSONObject)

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

    private fun validId(raw: String?, maxLen: Int = MAX_ID_LEN): String? =
        raw?.trim()?.takeIf { it.isNotEmpty() && it.length <= maxLen && it.none { c -> c.isISOControl() || c.isWhitespace() } }

    private fun validPath(raw: String?): String? =
        raw?.trim()?.takeIf { it.isNotEmpty() && it.length <= MAX_PATH_LEN && it.none(Char::isISOControl) }

    private fun rawThread(threadId: String?): String? = validId(threadId?.let { HostScopedThreadId.parse(it).threadId })
    private fun JSONObject?.optNonBlank(key: String): String? =
        if (this != null && has(key) && !isNull(key)) optString(key, "").ifBlank { null } else null

    fun checkpointRestoreParams(rawThreadId: String, checkpointId: String, dryRun: Boolean, expectedPlanHash: String? = null): JSONObject? {
        val tid = rawThread(rawThreadId) ?: return null
        val cid = checkpointId.trim().takeIf(CHECKPOINT_ID_REGEX::matches) ?: return null
        val cleanHash = expectedPlanHash?.trim()?.ifEmpty { null }
        if ((!dryRun && cleanHash == null) || (cleanHash != null && !PLAN_HASH_REGEX.matches(cleanHash))) return null
        return JSONObject().put("threadId", tid).put("checkpointId", cid).put("dryRun", dryRun).apply { cleanHash?.let { put("expectedPlanHash", it) } }
    }

    fun checkpointRedoParams(rawThreadId: String, redoId: String): JSONObject? {
        val tid = rawThread(rawThreadId) ?: return null
        val rid = redoId.trim().takeIf(REDO_ID_REGEX::matches) ?: return null
        return JSONObject().put("threadId", tid).put("redoId", rid)
    }

    fun codexHooksParams(request: CodexHooksRequestSpec, isRemotePeer: Boolean = false): JSONObject? {
        val cleanInst = if (request.instanceId != null) (validId(request.instanceId) ?: return null) else null
        val cleanTid = if (request.threadId != null) (rawThread(request.threadId) ?: return null) else null
        val cleanCwd = if (request.cwd != null && !(isRemotePeer && cleanTid == null)) (validPath(request.cwd) ?: return null) else null
        val reqObj = JSONObject().apply {
            cleanInst?.let { put("instanceId", it) }; cleanCwd?.let { put("cwd", it) }; cleanTid?.let { put("threadId", it) }
        }
        when (request) {
            is CodexHooksRequestSpec.List -> { reqObj.put("op", "list"); request.forceRefresh?.let { reqObj.put("forceRefresh", it) } }
            is CodexHooksRequestSpec.Update -> {
                if (request.updates.isEmpty() || request.updates.size > MAX_HOOK_UPDATES) return null
                reqObj.put("op", "update")
                val arr = JSONArray()
                for (u in request.updates) {
                    val hid = validId(u.hookId, MAX_HOOK_ID_LEN) ?: return null
                    val hash = if (u.trustedHash != null) {
                        u.trustedHash.trim().takeIf { it.isNotEmpty() && it.length <= MAX_HOOK_HASH_LEN && it.none(Char::isISOControl) } ?: return null
                    } else null
                    if (hash == null && u.enabled == null) return null
                    arr.put(JSONObject().put("hookId", hid).apply { hash?.let { put("trustedHash", it) }; u.enabled?.let { put("enabled", it) } })
                }
                reqObj.put("updates", arr)
            }
        }
        return JSONObject().put("request", reqObj)
    }

    fun cancelProjectCloneParams(cloneId: String): JSONObject? = validId(cloneId)?.let { JSONObject().put("cloneId", it) }

    fun removeWorktreeParams(
        target: WorktreeRemoveTarget, force: Boolean? = null, deleteBranch: Boolean? = null, deleteUnsavedBranch: Boolean? = null,
    ): JSONObject? = when (target) {
        is WorktreeRemoveTarget.Path -> validPath(target.path)?.let { JSONObject().put("path", it) }
        is WorktreeRemoveTarget.Thread -> rawThread(target.threadId)?.let { JSONObject().put("threadId", it) }
    }?.apply { force?.let { put("force", it) }; deleteBranch?.let { put("deleteBranch", it) }; deleteUnsavedBranch?.let { put("deleteUnsavedBranch", it) } }

    fun openMachineParams(machineNodeId: String, machineName: String): JSONObject? {
        val nodeId = validId(machineNodeId)?.takeIf(MACHINE_NODE_ID_REGEX::matches) ?: return null
        val safeName = MobileWireFfi.sanitizeDisplayName(machineName) ?: nodeId
        return JSONObject().put("machine", JSONObject().put("nodeId", nodeId).put("name", safeName))
    }

    fun locateThreadParams(rawThreadId: String): JSONObject? = rawThread(rawThreadId)?.let { JSONObject().put("threadId", it) }

    fun runStorageCleanupParams(background: Boolean, isRemotePeer: Boolean): JSONObject =
        JSONObject().apply { if (background || isRemotePeer) put("background", true) }

    fun parseCheckpointRestoreResult(root: JSONObject): CheckpointRestoreResult {
        val ans = root.optJSONObject("answer") ?: root
        val plan = ans.optJSONObject("plan")
        return CheckpointRestoreResult(
            ans.optNonBlank("status") ?: "unknown", plan.optNonBlank("planHash") ?: ans.optNonBlank("planHash"),
            ans.optNonBlank("redoId"), plan?.optJSONArray("created")?.length() ?: ans.optInt("created", 0),
            plan?.optJSONArray("modified")?.length() ?: ans.optInt("modified", 0),
            plan?.optJSONArray("deleted")?.length() ?: ans.optInt("deleted", 0), ans,
        )
    }

    fun parseThreadLocationResult(root: JSONObject, fallbackThreadId: String): ThreadLocationResult {
        val loc = root.optJSONObject("threadLocation") ?: root.optJSONObject("value")?.optJSONObject("threadLocation") ?: root
        val machine = loc.optJSONObject("machine")
        return ThreadLocationResult(
            loc.optNonBlank("threadId") ?: fallbackThreadId,
            machine.optNonBlank("nodeId") ?: loc.optNonBlank("nodeId"),
            machine.optNonBlank("name"), loc,
        )
    }
}

/** Extended Beta .18 thread/project/machine/storage operations seam (`P1-A5`, `P1-A7`). */
interface ExtendedThreadOperationsClient {
    suspend fun checkpointRestore(threadId: String, checkpointId: String, dryRun: Boolean, expectedPlanHash: String? = null): CoreValueResult<CheckpointRestoreResult>
    suspend fun checkpointRedo(threadId: String, redoId: String): CoreValueResult<CheckpointRestoreResult>
    suspend fun codexHooks(environmentId: String?, request: CodexHooksRequestSpec): CoreValueResult<JSONObject>
    suspend fun cancelProjectClone(environmentId: String?, cloneId: String): CoreActionResult
    suspend fun removeWorktree(
        environmentId: String?, target: WorktreeRemoveTarget,
        force: Boolean? = null, deleteBranch: Boolean? = null, deleteUnsavedBranch: Boolean? = null,
    ): CoreValueResult<JSONObject>
    suspend fun openMachine(environmentId: String?, machineNodeId: String, machineName: String): CoreActionResult
    suspend fun locateThread(environmentId: String?, threadId: String): CoreValueResult<ThreadLocationResult>
    suspend fun runStorageCleanup(environmentId: String?, background: Boolean = false): CoreValueResult<JSONObject>
}

/** Shared base implementing all 16 `PAR-07` [ThreadControlOperationsClient] methods once over [ThreadControlWireCodec]. */
internal abstract class ThreadControlOperationsBase : ThreadControlOperationsClient {
    protected abstract fun resolveScoped(threadId: String): HostScopedThreadId
    protected abstract suspend fun dispatchControlRpc(scoped: HostScopedThreadId, method: String, params: JSONObject): CoreActionResult
    protected abstract suspend fun dispatchTurnItemRpc(scoped: HostScopedThreadId, params: JSONObject): CoreValueResult<JSONObject>
    protected abstract suspend fun dispatchMachineInterestRpc(environmentId: String?, machineNodeId: String, params: JSONObject): CoreActionResult

    private suspend inline fun dispatchThreadControl(threadId: String, method: String, buildParams: (String) -> JSONObject?): CoreActionResult {
        val scoped = resolveScoped(threadId)
        val params = buildParams(scoped.threadId) ?: return CoreActionResult.Rejected("Invalid $method parameters.")
        return dispatchControlRpc(scoped, method, params)
    }

    override suspend fun goalControl(threadId: String, action: GoalControlAction) =
        dispatchThreadControl(threadId, "goal_control") { ThreadControlWireCodec.goalControlParams(it, action) }
    override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String) =
        dispatchThreadControl(threadId, "persistence_control") { ThreadControlWireCodec.persistenceControlParams(it, action, expectedRunId) }
    override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?) =
        resolveScoped(targetThreadId).threadId.let { targetRaw ->
            dispatchThreadControl(threadId, "merge_back") { ThreadControlWireCodec.mergeBackParams(it, targetRaw, runId) }
        }
    override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode) =
        dispatchThreadControl(threadId, "restore_thread_workspace") { ThreadControlWireCodec.restoreThreadWorkspaceParams(it, mode) }
    override suspend fun changeThreadWorkspace(
        threadId: String, workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String>, expectedBranch: NullableGuard<String>,
    ) = dispatchThreadControl(threadId, "change_thread_workspace") {
        ThreadControlWireCodec.changeThreadWorkspaceParams(it, workspaceStrategy, expectedWorktreePath, expectedBranch)
    }
    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) =
        dispatchThreadControl(threadId, "reorder_queued") { ThreadControlWireCodec.reorderQueuedParams(it, inputIds, expectedQueueRevision) }
    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) =
        dispatchThreadControl(threadId, "promote_to_steer") { ThreadControlWireCodec.promoteToSteerParams(it, inputId) }
    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) =
        dispatchThreadControl(threadId, "stop_held_turn") { ThreadControlWireCodec.stopHeldTurnParams(it, nativeTurnId) }
    override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) =
        dispatchThreadControl(threadId, "revert_checkpoint") { ThreadControlWireCodec.revertCheckpointParams(it, restoreFiles, turn, undo) }
    override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) =
        dispatchThreadControl(threadId, "approve_worktree_script") { ThreadControlWireCodec.approveWorktreeScriptParams(it, expectedRunId, expectedDigest) }
    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String): CoreActionResult =
        CoreActionResult.Unavailable("Raw item resync frame requires an attached live transport.")
    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) =
        dispatchThreadControl(threadId, "edit_queued") { ThreadControlWireCodec.editQueuedParams(it, inputId, text, expectedQueueRevision) }
    override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) =
        dispatchThreadControl(threadId, "resume_queue") { ThreadControlWireCodec.resumeQueueParams(it, expectedQueueRevision) }
    override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>) =
        dispatchThreadControl(threadId, "stop_agents") { ThreadControlWireCodec.stopAgentsParams(it, targets) }

    override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> {
        val scoped = resolveScoped(threadId)
        val source = ThreadItemIds.source(scoped.threadId, itemId)
        val params = ThreadControlWireCodec.getTurnItemParams(scoped.threadId, source?.itemId ?: itemId, source?.runId ?: runId)
            ?: return CoreValueResult.Failure("Invalid get_turn_item parameters.")
        return dispatchTurnItemRpc(scoped, params)
    }

    override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: MachineInterestLevel): CoreActionResult {
        val params = ThreadControlWireCodec.setMachineInterestParams(machineNodeId, machineName, level)
            ?: return CoreActionResult.Rejected("Invalid set_machine_interest parameters.")
        return dispatchMachineInterestRpc(environmentId, machineNodeId, params)
    }
}

internal object ThreadControlOperationsRegistry {
    private val lock = Any()
    private val byInboxFlow = WeakHashMap<StateFlow<InboxQueueSnapshot>, WeakReference<LiveInboxAndThreadsActions>>()
    private var newest: WeakReference<LiveInboxAndThreadsActions>? = null
    fun register(inboxFlow: StateFlow<InboxQueueSnapshot>, actions: LiveInboxAndThreadsActions) {
        synchronized(lock) {
            WeakReference(actions).let { byInboxFlow[inboxFlow] = it; newest = it }
        }
    }
    fun newest(): LiveInboxAndThreadsActions? = synchronized(lock) { newest?.get() }
    fun lookup(inboxFlow: StateFlow<InboxQueueSnapshot>): LiveInboxAndThreadsActions? = synchronized(lock) { byInboxFlow[inboxFlow]?.get() }
}

/** Resolves the live [ThreadControlOperationsClient] for any [GoatCoreClient] without reflection. */
fun resolveThreadControlOperationsClient(coreClient: GoatCoreClient): ThreadControlOperationsClient? = when {
    coreClient is ThreadControlOperationsClient -> coreClient
    coreClient is InboxQueueClient -> ThreadControlOperationsRegistry.lookup(coreClient.inboxQueue)
        ?: (coreClient as? LiveViewHostRpc)?.let { LiveViewRpcThreadControlAdapter(coreClient, it) }
    coreClient is LiveViewHostRpc -> LiveViewRpcThreadControlAdapter(coreClient, coreClient)
    else -> null
}

/** Holding, reading and reparenting calls that only the live client can make. */
internal interface ThreadQueueOperationsClient {
    suspend fun setThreadParent(threadId: String, parentThreadId: String?): CoreActionResult
    suspend fun listQueued(threadId: String): CoreValueResult<ThreadQueueSnapshot>
    suspend fun holdQueue(threadId: String, held: Boolean = true, expectedQueueRevision: Long? = null): CoreValueResult<ThreadQueueSnapshot>
}

/**
 * The live runtime behind [coreClient]. The app's two wrappers do not expose it, so they get the newest one the live
 * client registered. Null before the cutover has built a live client, so callers must ask again on each use.
 */
internal fun resolveLiveThreadRuntime(coreClient: GoatCoreClient): LiveGoatCoreClientRuntime? = when (coreClient) {
    is LiveGoatCoreClient -> coreClient.runtime
    is HotShellOverlayGoatCoreClient, is CutoverGatedGoatCoreClient -> ThreadControlOperationsRegistry.newest()?.runtime
    else -> null
}

internal fun resolveThreadQueueOperationsClient(coreClient: GoatCoreClient): ThreadQueueOperationsClient? =
    coreClient as? ThreadQueueOperationsClient
        ?: resolveLiveThreadRuntime(coreClient)?.let(::LiveGoatCoreClientActionsQueueBackfill)

/** Resolves the live [ExtendedThreadOperationsClient] for any [GoatCoreClient] without reflection. */
fun resolveExtendedThreadOperationsClient(coreClient: GoatCoreClient): ExtendedThreadOperationsClient? = when {
    coreClient is ExtendedThreadOperationsClient -> coreClient
    coreClient is LiveViewHostRpc -> LiveViewRpcThreadControlAdapter(coreClient, coreClient)
    else -> null
}

/**
 * Fleet-aware [LiveViewHostRpc] adapter routing all thread-control and extended operations through
 * canonical Rust R-19A `MobileWireFfi.prepareRoutedRpcParams` (auto-`machine`, local-only gating,
 * Pen node ID fail-closed).
 */
private class LiveViewRpcThreadControlAdapter(
    private val coreClient: GoatCoreClient,
    private val rpc: LiveViewHostRpc,
) : ThreadControlOperationsBase(), ExtendedThreadOperationsClient {

    private data class ResolvedRoute(val transportEnv: String?, val targetNodeId: String?, val machineName: String?, val isRemote: Boolean)

    private fun resolveRoute(targetEnvId: String?): ResolvedRoute {
        val cleanTarget = targetEnvId?.trim()?.ifEmpty { null } ?: return ResolvedRoute(null, null, null, false)
        val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == cleanTarget }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank()) {
            val name = MobileWireFfi.sanitizeDisplayName(
                catalogEnv.label.ifBlank { coreClient.workspace.value.hosts.firstOrNull { it.id == cleanTarget }?.name },
            ) ?: cleanTarget
            return ResolvedRoute(fleet.transportEnvironmentId, cleanTarget, name, fleet.transportEnvironmentId != cleanTarget)
        }
        return ResolvedRoute(cleanTarget, cleanTarget, null, false)
    }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun CoreValueResult<String>.toActionResult(): CoreActionResult = when (this) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> if (isUnavailable) CoreActionResult.Unavailable(message) else CoreActionResult.Rejected(message, reason = errorCode)
    }

    private suspend fun <T> dispatchRoutedJson(
        targetEnvId: String?,
        method: String,
        params: JSONObject,
        includeCid: Boolean = true,
        malformedMessage: String? = null,
        parse: (JSONObject) -> T,
    ): CoreValueResult<T> {
        val route = resolveRoute(targetEnvId)
        val cid = if (includeCid) freshCid() else null
        val wireParams = if (route.targetNodeId != null && route.transportEnv != null) {
            when (
                val prep = MobileWireFfi.prepareRoutedRpcParams(
                    method, params, route.targetNodeId, route.machineName, route.transportEnv, cid,
                )
            ) {
                is RoutedRpcParamsOutcome.Allowed -> prep.wireParams
                is RoutedRpcParamsOutcome.Rejected -> return CoreValueResult.Failure(
                    prep.reason, isUnavailable = prep.code == "local_ui_only" || prep.code == "unavailable", errorCode = prep.code,
                )
            }
        } else {
            MobileWireFfi.validateCommonParams(params)?.let {
                return CoreValueResult.Failure(it.reason, errorCode = it.code)
            }
            if (params.has("machine") && params.isNull("machine")) {
                return CoreValueResult.Failure("params.machine must be a { nodeId, name } object.", errorCode = "invalid_request")
            }
            params
        }
        return when (val res = rpc.performLiveViewRpc(route.transportEnv, method, wireParams, cid)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val parsed = runCatching { JSONObject(res.value) }.getOrNull()
                if (parsed == null && malformedMessage != null) CoreValueResult.Failure(malformedMessage)
                else CoreValueResult.Success(parse(parsed ?: JSONObject()))
            }
        }
    }

    override fun resolveScoped(threadId: String): HostScopedThreadId = HostScopedThreadId.parse(threadId)

    override suspend fun dispatchControlRpc(scoped: HostScopedThreadId, method: String, params: JSONObject): CoreActionResult =
        when (val res = dispatchRoutedJson(scoped.environmentId.ifBlank { null }, method, params) { it }) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message, reason = res.errorCode)
        }

    override suspend fun dispatchTurnItemRpc(scoped: HostScopedThreadId, params: JSONObject): CoreValueResult<JSONObject> =
        dispatchRoutedJson(scoped.environmentId.ifBlank { null }, "get_turn_item", params, malformedMessage = "Malformed get_turn_item response.") { it }

    override suspend fun dispatchMachineInterestRpc(environmentId: String?, machineNodeId: String, params: JSONObject): CoreActionResult {
        val resolvedHub = resolveRoute(machineNodeId).transportEnv?.takeUnless { it == machineNodeId }
            ?: environmentId?.trim()?.ifEmpty { null } ?: resolveRoute(environmentId).transportEnv
        return rpc.performLiveViewRpc(resolvedHub, "set_machine_interest", params, freshCid()).toActionResult()
    }

    override suspend fun checkpointRestore(
        threadId: String, checkpointId: String, dryRun: Boolean, expectedPlanHash: String?,
    ): CoreValueResult<CheckpointRestoreResult> {
        val scoped = resolveScoped(threadId)
        val params = ThreadControlExtendedOpsCodec.checkpointRestoreParams(scoped.threadId, checkpointId, dryRun, expectedPlanHash)
            ?: return CoreValueResult.Failure("Invalid checkpoint_restore parameters.", errorCode = "invalid_request")
        return dispatchRoutedJson(scoped.environmentId.ifBlank { null }, "checkpoint_restore", params, includeCid = false) {
            ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(it)
        }
    }

    override suspend fun checkpointRedo(threadId: String, redoId: String): CoreValueResult<CheckpointRestoreResult> {
        val scoped = resolveScoped(threadId)
        val params = ThreadControlExtendedOpsCodec.checkpointRedoParams(scoped.threadId, redoId)
            ?: return CoreValueResult.Failure("Invalid checkpoint_redo parameters.", errorCode = "invalid_request")
        return dispatchRoutedJson(scoped.environmentId.ifBlank { null }, "checkpoint_redo", params, includeCid = false) {
            ThreadControlExtendedOpsCodec.parseCheckpointRestoreResult(it)
        }
    }

    override suspend fun codexHooks(environmentId: String?, request: CodexHooksRequestSpec): CoreValueResult<JSONObject> {
        val targetEnv = request.threadId?.trim()?.takeIf { it.isNotEmpty() }
            ?.let { HostScopedThreadId.parse(it).environmentId.trim().ifEmpty { null } } ?: environmentId
        val params = ThreadControlExtendedOpsCodec.codexHooksParams(request, isRemotePeer = resolveRoute(targetEnv).isRemote)
            ?: return CoreValueResult.Failure("Invalid codex_hooks parameters.", errorCode = "invalid_request")
        return dispatchRoutedJson(targetEnv, "codex_hooks", params) { it }
    }

    override suspend fun cancelProjectClone(environmentId: String?, cloneId: String): CoreActionResult {
        val params = ThreadControlExtendedOpsCodec.cancelProjectCloneParams(cloneId)
            ?: return CoreActionResult.Rejected("Invalid cancel_project_clone parameters.")
        return when (val res = dispatchRoutedJson(environmentId, "cancel_project_clone", params) { it }) {
            is CoreValueResult.Success -> CoreActionResult.Accepted
            is CoreValueResult.Failure -> if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message, reason = res.errorCode)
        }
    }

    override suspend fun removeWorktree(
        environmentId: String?, target: WorktreeRemoveTarget, force: Boolean?, deleteBranch: Boolean?, deleteUnsavedBranch: Boolean?,
    ): CoreValueResult<JSONObject> {
        val effectiveEnv = when (target) {
            is WorktreeRemoveTarget.Thread -> HostScopedThreadId.parse(target.threadId).environmentId.ifBlank { environmentId.orEmpty() }.ifBlank { null }
            is WorktreeRemoveTarget.Path -> environmentId
        }
        if (target is WorktreeRemoveTarget.Path && resolveRoute(effectiveEnv).isRemote) {
            return CoreValueResult.Failure("remove_worktree by path is only valid on a direct local host.", isUnavailable = true, errorCode = "invalid_request")
        }
        val params = ThreadControlExtendedOpsCodec.removeWorktreeParams(target, force, deleteBranch, deleteUnsavedBranch)
            ?: return CoreValueResult.Failure("Invalid remove_worktree parameters.", errorCode = "invalid_request")
        return dispatchRoutedJson(effectiveEnv, "remove_worktree", params) { it }
    }

    override suspend fun openMachine(environmentId: String?, machineNodeId: String, machineName: String): CoreActionResult {
        val params = ThreadControlExtendedOpsCodec.openMachineParams(machineNodeId, machineName)
            ?: return CoreActionResult.Rejected("Invalid open_machine parameters.")
        val nodeRoute = resolveRoute(machineNodeId)
        val resolvedHub = if (nodeRoute.isRemote && !nodeRoute.transportEnv.isNullOrBlank()) nodeRoute.transportEnv
        else resolveRoute(environmentId).transportEnv ?: nodeRoute.transportEnv
        return rpc.performLiveViewRpc(resolvedHub, "open_machine", params, freshCid()).toActionResult()
    }

    override suspend fun locateThread(environmentId: String?, threadId: String): CoreValueResult<ThreadLocationResult> {
        val scoped = resolveScoped(threadId)
        val params = ThreadControlExtendedOpsCodec.locateThreadParams(scoped.threadId)
            ?: return CoreValueResult.Failure("Invalid locate_thread parameters.", errorCode = "invalid_request")
        val targetEnv = environmentId?.trim()?.ifEmpty { null } ?: scoped.environmentId.ifBlank { null }
        val transportEnv = resolveRoute(targetEnv).transportEnv
        return when (val res = rpc.performLiveViewRpc(transportEnv, "locate_thread", params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(
                ThreadControlExtendedOpsCodec.parseThreadLocationResult(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject(), scoped.threadId),
            )
        }
    }

    override suspend fun runStorageCleanup(environmentId: String?, background: Boolean): CoreValueResult<JSONObject> =
        dispatchRoutedJson(environmentId, "run_storage_cleanup", ThreadControlExtendedOpsCodec.runStorageCleanupParams(background, resolveRoute(environmentId).isRemote)) { it }
}
