package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.WorkspaceRestoreMode
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient

/**
 * UI-layer coordinator in `ui/features/thread` for all 16 `PAR-07` thread worktree, goal,
 * persistence, checkpoint, agent & queue control RPCs, backed by [ThreadControlOperationsClient].
 */
class ThreadControlCoordinator(
    private val threadKey: String,
    private val environmentId: String,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val onFeedback: (String) -> Unit,
) {
    private val ops: ThreadControlOperationsClient? = resolveThreadControlOperationsClient(coreClient)

    val isAvailable: Boolean
        get() = ops != null

    internal val resolvedThreadKey: String
        get() = scopedThreadKey()

    fun goalControl(action: GoalControlAction) = launchAction("Could not update goal.") { client ->
        client.goalControl(threadKey, action)
    }

    fun persistenceControl(action: PersistenceControlAction, expectedRunId: String) =
        launchAction("Could not update persistence mode.") { client ->
            client.persistenceControl(threadKey, action, expectedRunId)
        }

    fun mergeBack(targetThreadId: String, runId: String? = null) =
        launchAction("Could not merge back thread.") { client ->
            client.mergeBack(threadKey, targetThreadId, runId)
        }

    fun restoreThreadWorkspace(mode: WorkspaceRestoreMode = WorkspaceRestoreMode.RESTORE) =
        launchAction("Could not restore thread workspace.") { client ->
            client.restoreThreadWorkspace(threadKey, mode)
        }

    fun changeThreadWorkspace(
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String> = NullableGuard.Unspecified,
        expectedBranch: NullableGuard<String> = NullableGuard.Unspecified,
    ) = launchAction("Could not change thread workspace.") { client ->
        client.changeThreadWorkspace(threadKey, strategy, expectedWorktreePath, expectedBranch)
    }

    fun editQueuedInput(inputId: String, text: String, expectedQueueRevision: Long? = null) =
        launchAction("Could not edit queued message.") { client ->
            val rev = expectedQueueRevision ?: si.goat.mobile.features.threads.ServerQueueAndHoldStore.queueRevisionFor(resolvedThreadKey)
            client.editQueuedInput(threadKey, inputId, text, rev)
        }

    fun reorderQueuedInputs(inputIds: List<String>, expectedQueueRevision: Long? = null) =
        launchAction("Could not reorder queued messages.") { client ->
            val rev = expectedQueueRevision ?: si.goat.mobile.features.threads.ServerQueueAndHoldStore.queueRevisionFor(resolvedThreadKey)
            client.reorderQueuedInputs(threadKey, inputIds, rev)
        }

    fun moveQueuedInputUp(allQueuedIds: List<String>, inputId: String, expectedQueueRevision: Long? = null) {
        val idx = allQueuedIds.indexOf(inputId)
        if (idx <= 0) return
        val reordered = allQueuedIds.toMutableList()
        reordered[idx] = reordered[idx - 1]
        reordered[idx - 1] = inputId
        reorderQueuedInputs(reordered, expectedQueueRevision)
    }

    fun moveQueuedInputDown(allQueuedIds: List<String>, inputId: String, expectedQueueRevision: Long? = null) {
        val idx = allQueuedIds.indexOf(inputId)
        if (idx < 0 || idx >= allQueuedIds.lastIndex) return
        val reordered = allQueuedIds.toMutableList()
        reordered[idx] = reordered[idx + 1]
        reordered[idx + 1] = inputId
        reorderQueuedInputs(reordered, expectedQueueRevision)
    }

    private val _steerRefusals = MutableStateFlow<Map<String, String>>(emptyMap())

    /** Why "Steer now" was refused, by queued message. Shown under that message. */
    val steerRefusals: StateFlow<Map<String, String>> = _steerRefusals.asStateFlow()

    fun promoteQueuedToSteer(inputId: String) {
        _steerRefusals.update { it - inputId }
        launchAction("Could not steer queued message.", onFailure = { reason -> _steerRefusals.update { it + (inputId to reason) } }) { client ->
            client.promoteQueuedToSteer(threadKey, inputId)
        }
    }

    fun resumeQueue(expectedQueueRevision: Long? = null) =
        launchAction("Could not resume queued messages.") { client ->
            val rev = expectedQueueRevision ?: si.goat.mobile.features.threads.ServerQueueAndHoldStore.queueRevisionFor(resolvedThreadKey)
            client.resumeQueue(threadKey, rev)
        }

    fun stopHeldTurn(nativeTurnId: String) =
        launchAction("Could not stop held turn.") { client ->
            client.stopHeldTurn(threadKey, nativeTurnId)
        }

    fun revertCheckpoint(restoreFiles: Boolean = true, turn: Int? = null, undo: Boolean = false) =
        launchAction("Could not revert checkpoint.") { client ->
            client.revertCheckpoint(threadKey, restoreFiles = restoreFiles, turn = turn, undo = undo)
        }

    fun approveWorktreeScript(expectedRunId: String, expectedDigest: String) =
        launchAction("Could not approve worktree script.") { client ->
            client.approveWorktreeScript(threadKey, expectedRunId, expectedDigest)
        }

    fun resyncItem(subId: String, itemId: String) =
        launchAction("Could not resync stream item.") { client ->
            client.resyncItem(environmentId.ifBlank { null }, subId, itemId)
        }

    fun stopAgents(targets: List<StopAgentTargetSpec>) =
        launchAction("Could not stop selected agents.") { client ->
            client.stopAgents(threadKey, targets)
        }

    private fun scopedThreadKey(): String {
        val parsed = HostScopedThreadId.parse(threadKey)
        return if (parsed.environmentId.isNotBlank() || environmentId.isBlank()) {
            threadKey
        } else {
            HostScopedThreadId.format(environmentId, parsed.threadId)
        }
    }

    suspend fun fetchTurnItemResult(itemId: String, runId: String? = null): CoreValueResult<JSONObject> {
        val client = ops ?: return CoreValueResult.Failure("Turn item lookup unavailable.", isUnavailable = true)
        return try {
            client.getTurnItem(scopedThreadKey(), itemId, runId)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            val category = error::class.simpleName ?: "ActionError"
            CoreValueResult.Failure("Could not load turn item ($category).")
        }
    }

    fun fetchTurnItem(
        itemId: String,
        runId: String? = null,
        onError: ((String) -> Unit)? = null,
        onFinally: (() -> Unit)? = null,
        onLoaded: (JSONObject) -> Unit,
    ) {
        if (ops == null) {
            onError?.invoke("Turn item lookup unavailable.")
            onFinally?.invoke()
            return
        }
        scope.launch {
            try {
                when (val res = fetchTurnItemResult(itemId, runId)) {
                    is CoreValueResult.Success -> onLoaded(res.value)
                    is CoreValueResult.Failure -> {
                        if (onError != null) onError.invoke(res.message) else onFeedback(res.message)
                    }
                }
            } finally {
                onFinally?.invoke()
            }
        }
    }

    fun setMachineInterest(
        hubEnvironmentId: String?,
        machineNodeId: String,
        machineName: String,
        level: MachineInterestLevel,
        survivingScope: Boolean = false,
    ) {
        val client = ops ?: return
        if (machineNodeId.isBlank()) return
        val dispatchScope = if (survivingScope) detachedInterestScope else scope
        dispatchScope.launch {
            runCatching {
                client.setMachineInterest(
                    hubEnvironmentId?.ifBlank { null } ?: environmentId.ifBlank { null },
                    machineNodeId,
                    machineName,
                    level,
                )
            }
        }
    }

    companion object {
        private val detachedInterestScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

        /**
         * Returns true only for host-acknowledged server queue `inputId`s, filtering out local
         * offline SQLite outbox rows (`outbox-*`, `approval-*`) which the host queue does not know.
         */
        fun isServerQueuedInputId(id: String): Boolean {
            val clean = id.trim()
            return clean.isNotEmpty() &&
                !clean.startsWith("outbox-") &&
                !clean.startsWith("approval-")
        }
    }

    private fun launchAction(
        fallbackMessage: String,
        onFailure: (String) -> Unit = onFeedback,
        block: suspend (ThreadControlOperationsClient) -> CoreActionResult,
    ) {
        val client = ops ?: run {
            onFailure("This host does not support this thread action.")
            return
        }
        scope.launch {
            try {
                when (val result = block(client)) {
                    CoreActionResult.Accepted -> Unit
                    is CoreActionResult.QueuedOffline -> onFailure(result.message)
                    is CoreActionResult.Unavailable -> onFailure(result.reason)
                    is CoreActionResult.Rejected -> onFailure(ComposerCopy.formatBlockerError(result.message, result.reason))
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "ActionError"
                onFailure("$fallbackMessage ($category)")
            }
        }
    }
}
