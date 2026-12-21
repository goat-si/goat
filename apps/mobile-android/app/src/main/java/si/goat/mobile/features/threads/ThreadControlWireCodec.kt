package si.goat.mobile.features.threads

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult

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
    data class ExistingWorktree(
        val worktreePath: String,
        val branch: String? = null,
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
    private val ABSOLUTE_WORKTREE_PATH_REGEX = Regex("^(?:/|[A-Za-z]:[/\\\\]|\\\\\\\\)[^\\u0000]*$")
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

    private inline fun threadParams(rawThreadId: String, build: JSONObject.() -> Unit): JSONObject? {
        val tid = validId(rawThreadId) ?: return null
        return JSONObject().put("threadId", tid).apply(build)
    }

    fun goalControlParams(rawThreadId: String, action: GoalControlAction): JSONObject? =
        threadParams(rawThreadId) { put("action", action.wireValue) }

    fun persistenceControlParams(
        rawThreadId: String,
        action: PersistenceControlAction,
        expectedRunId: String,
    ): JSONObject? {
        val runId = validId(expectedRunId) ?: return null
        return threadParams(rawThreadId) {
            put("action", action.wireValue)
            put("expectedRunId", runId)
        }
    }

    fun mergeBackParams(
        rawThreadId: String,
        rawTargetThreadId: String,
        runId: String? = null,
    ): JSONObject? {
        val target = validId(rawTargetThreadId) ?: return null
        val cleanRun = if (runId != null) (validId(runId) ?: return null) else null
        return threadParams(rawThreadId) {
            put("targetThreadId", target)
            cleanRun?.let { put("runId", it) }
        }
    }

    fun restoreThreadWorkspaceParams(rawThreadId: String, mode: WorkspaceRestoreMode): JSONObject? =
        threadParams(rawThreadId) { put("mode", mode.wireValue) }

    fun changeThreadWorkspaceParams(
        rawThreadId: String,
        workspaceStrategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: NullableGuard<String> = NullableGuard.Unspecified,
        expectedBranch: NullableGuard<String> = NullableGuard.Unspecified,
    ): JSONObject? {
        val strategyObj = when (workspaceStrategy) {
            is ThreadWorkspaceStrategy.Root -> JSONObject().put("type", "root").apply {
                workspaceStrategy.branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
            }
            is ThreadWorkspaceStrategy.Worktree -> JSONObject().put("type", "worktree").apply {
                workspaceStrategy.baseRef?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRef", it) }
                workspaceStrategy.branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
                workspaceStrategy.startFromOrigin?.let { put("startFromOrigin", it) }
            }
            is ThreadWorkspaceStrategy.ExistingWorktree -> {
                val cleanPath = workspaceStrategy.worktreePath.trim()
                if (cleanPath.isEmpty() || cleanPath.any { it.isISOControl() } || !ABSOLUTE_WORKTREE_PATH_REGEX.matches(cleanPath)) {
                    return null
                }
                JSONObject().put("type", "existing_worktree").put("worktreePath", cleanPath).apply {
                    workspaceStrategy.branch?.trim()?.takeIf { it.isNotEmpty() }?.let { put("branch", it) }
                }
            }
        }
        return threadParams(rawThreadId) {
            put("workspaceStrategy", strategyObj)
            if (expectedWorktreePath is NullableGuard.Present) {
                put("expectedWorktreePath", expectedWorktreePath.value ?: JSONObject.NULL)
            }
            if (expectedBranch is NullableGuard.Present) {
                put("expectedBranch", expectedBranch.value ?: JSONObject.NULL)
            }
        }
    }

    fun reorderQueuedParams(
        rawThreadId: String,
        inputIds: List<String>,
        expectedQueueRevision: Long? = null,
    ): JSONObject? {
        if (!validQueueRevision(expectedQueueRevision)) return null
        val cleanIds = ArrayList<String>(inputIds.size)
        for (id in inputIds) cleanIds.add(validId(id) ?: return null)
        return threadParams(rawThreadId) {
            put("inputIds", JSONArray(cleanIds))
            expectedQueueRevision?.let { put("expectedQueueRevision", it) }
        }
    }

    fun promoteToSteerParams(rawThreadId: String, inputId: String): JSONObject? {
        val iid = validId(inputId) ?: return null
        return threadParams(rawThreadId) { put("inputId", iid) }
    }

    fun stopHeldTurnParams(rawThreadId: String, nativeTurnId: String): JSONObject? {
        val turnId = validId(nativeTurnId) ?: return null
        return threadParams(rawThreadId) { put("nativeTurnId", turnId) }
    }

    fun revertCheckpointParams(
        rawThreadId: String,
        restoreFiles: Boolean,
        turn: Int? = null,
        undo: Boolean = false,
    ): JSONObject? {
        if (undo && turn != null) return null
        if (!undo && (turn == null || turn < 0)) return null
        return threadParams(rawThreadId) {
            put("restoreFiles", restoreFiles)
            if (undo) put("undo", true) else if (turn != null) put("turn", turn)
        }
    }

    fun approveWorktreeScriptParams(
        rawThreadId: String,
        expectedRunId: String,
        expectedDigest: String,
    ): JSONObject? {
        val runId = validId(expectedRunId) ?: return null
        val digest = expectedDigest.trim()
        if (!SHA256_LOWER_HEX.matches(digest)) return null
        return threadParams(rawThreadId) {
            put("expectedRunId", runId)
            put("expectedDigest", digest)
        }
    }

    fun resyncItemFrame(subId: String, itemId: String): JSONObject? {
        val cleanSub = validId(subId) ?: return null
        val cleanItem = validId(itemId) ?: return null
        return JSONObject().put("type", "resync_item").put("subId", cleanSub).put("itemId", cleanItem)
    }

    fun editQueuedParams(
        rawThreadId: String,
        inputId: String,
        text: String,
        expectedQueueRevision: Long? = null,
    ): JSONObject? {
        val iid = validId(inputId) ?: return null
        val cleanText = text.trim()
        if (cleanText.isEmpty() || !validQueueRevision(expectedQueueRevision)) return null
        return threadParams(rawThreadId) {
            put("inputId", iid)
            put("text", cleanText)
            expectedQueueRevision?.let { put("expectedQueueRevision", it) }
        }
    }

    fun resumeQueueParams(rawThreadId: String, expectedQueueRevision: Long? = null): JSONObject? {
        if (!validQueueRevision(expectedQueueRevision)) return null
        return threadParams(rawThreadId) { expectedQueueRevision?.let { put("expectedQueueRevision", it) } }
    }

    fun stopAgentsParams(rawThreadId: String, targets: List<StopAgentTargetSpec>): JSONObject? {
        if (targets.isEmpty() || targets.size > MAX_STOP_AGENT_TARGETS) return null
        val seen = HashSet<String>(targets.size)
        val arr = JSONArray()
        for (target in targets) {
            when (target) {
                is StopAgentTargetSpec.Thread -> {
                    val childId = validId(HostScopedThreadId.parse(target.threadId).threadId) ?: return null
                    val runId = validId(target.expectedRunId) ?: return null
                    if (!seen.add("thread:$childId")) return null
                    arr.put(JSONObject().put("kind", "thread").put("threadId", childId).put("expectedRunId", runId))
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
        return threadParams(rawThreadId) { put("targets", arr) }
    }

    fun getTurnItemParams(rawThreadId: String, itemId: String, runId: String? = null): JSONObject? {
        val iid = validId(itemId) ?: return null
        val cleanRun = if (runId != null) (validId(runId) ?: return null) else null
        return threadParams(rawThreadId) {
            put("itemId", iid)
            cleanRun?.let { put("runId", it) }
        }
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
