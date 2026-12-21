package si.goat.mobile.features.threads.detail

import org.json.JSONObject
import java.util.UUID
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ToolCallStatus

/** Canonical stage IDs (`packages/contracts/src/worktreeSetup.ts:15-22`). */
enum class WorktreeSetupStageId(val wireId: String, val defaultLabel: String) {
    FETCH("fetch", "Fetch base branch"),
    CHECKOUT("checkout", "Check out files"),
    SUBMODULES("submodules", "Init submodules"),
    SETUP_SCRIPT("setup-script", "Run setup script"),
    AGENT("agent", "Start agent"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupStageId? =
            entries.firstOrNull { it.wireId.equals(raw.trim(), ignoreCase = true) }
    }
}

enum class WorktreeSetupStageStatus(val wireValue: String) {
    PENDING("pending"),
    RUNNING("running"),
    DONE("done"),
    SKIPPED("skipped"),
    WARNING("warning"),
    FAILED("failed"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupStageStatus =
            entries.firstOrNull { it.wireValue.equals(raw.trim(), ignoreCase = true) } ?: PENDING
    }
}

enum class WorktreeSetupPhase(val wireValue: String) {
    RUNNING("running"),
    DONE("done"),
    FAILED("failed"),
    CANCELLED("cancelled"),
    ;

    companion object {
        fun fromWire(raw: String): WorktreeSetupPhase =
            entries.firstOrNull { it.wireValue.equals(raw.trim(), ignoreCase = true) } ?: RUNNING
    }
}

data class WorktreeSetupScriptInfo(
    val name: String,
    val command: String = "",
    val terminalId: String = "",
)

data class WorktreeSetupStage(
    val id: WorktreeSetupStageId,
    val status: WorktreeSetupStageStatus,
    val startedAtMs: Long? = null,
    val endedAtMs: Long? = null,
    val percent: Int? = null,
    val detail: String? = null,
    val tail: List<String> = emptyList(),
)

data class WorktreeSetupSnapshot(
    val threadId: String,
    val phase: WorktreeSetupPhase,
    val startedAtMs: Long?,
    val endedAtMs: Long?,
    val branch: String?,
    val baseRef: String?,
    val worktreePath: String?,
    val setupScript: WorktreeSetupScriptInfo?,
    val stages: List<WorktreeSetupStage>,
    val error: String?,
    val sequence: Int,
)

internal val PREPARING_STAGES: List<WorktreeSetupStage> = listOf(
    WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.SUBMODULES, WorktreeSetupStageStatus.PENDING),
    WorktreeSetupStage(WorktreeSetupStageId.SETUP_SCRIPT, WorktreeSetupStageStatus.PENDING),
)

/** Port of `apps/mobile/src/features/threads/worktree-setup-state.ts:resolveWorktreeSetupSnapshot`. */
fun resolveWorktreeSetupSnapshot(
    threadId: String?,
    latest: WorktreeSetupSnapshot?,
    held: WorktreeSetupSnapshot?,
): WorktreeSetupSnapshot? {
    val current = latest?.takeIf { it.threadId == threadId }
    val previous = held?.takeIf { it.threadId == threadId }
    return if (current != null && (previous == null || current.sequence >= previous.sequence)) {
        current
    } else {
        previous
    }
}

/** Port of `packages/client-runtime/src/worktreeSetup.ts:worktreeSetupAgentStarted`. */
fun worktreeSetupAgentStarted(snapshot: WorktreeSetupSnapshot): Boolean =
    snapshot.stages.any { it.id == WorktreeSetupStageId.AGENT && it.status == WorktreeSetupStageStatus.DONE }

/** Port of `apps/mobile/src/features/threads/worktree-setup-card.tsx:worktreeSetupHandedOff`. */
fun worktreeSetupHandedOff(snapshot: WorktreeSetupSnapshot, turnStarted: Boolean): Boolean =
    turnStarted && worktreeSetupAgentStarted(snapshot)

fun worktreeSetupWentWrong(snapshot: WorktreeSetupSnapshot): Boolean =
    snapshot.phase == WorktreeSetupPhase.FAILED ||
        snapshot.phase == WorktreeSetupPhase.CANCELLED ||
        (snapshot.phase == WorktreeSetupPhase.DONE &&
            snapshot.stages.any { it.id == WorktreeSetupStageId.SETUP_SCRIPT && it.status == WorktreeSetupStageStatus.FAILED })

/** Parses a canonical `WorktreeSetupSnapshot` JSON payload. */
fun parseWorktreeSetupSnapshot(obj: JSONObject): WorktreeSetupSnapshot? {
    val threadId = obj.optString("threadId", "").trim()
    if (threadId.isEmpty()) return null
    val stagesArr = obj.optJSONArray("stages")
    val stages = buildList {
        if (stagesArr != null) {
            for (i in 0 until stagesArr.length()) {
                val s = stagesArr.optJSONObject(i) ?: continue
                val id = WorktreeSetupStageId.fromWire(s.optString("id", "")) ?: continue
                val tailArr = s.optJSONArray("tail")
                val tail = buildList {
                    if (tailArr != null) {
                        for (k in 0 until tailArr.length()) add(tailArr.optString(k, ""))
                    }
                }
                add(
                    WorktreeSetupStage(
                        id = id,
                        status = WorktreeSetupStageStatus.fromWire(s.optString("status", "")),
                        startedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(s.optString("startedAt", "")),
                        endedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(s.optString("endedAt", "")),
                        percent = if (s.has("percent") && !s.isNull("percent")) s.optInt("percent") else null,
                        detail = if (s.isNull("detail")) null else s.optString("detail", "").ifBlank { null },
                        tail = tail,
                    ),
                )
            }
        }
    }
    val scriptObj = obj.optJSONObject("setupScript")
    val script = scriptObj?.let {
        WorktreeSetupScriptInfo(
            name = it.optString("name", "").ifBlank { "Setup script" },
            command = it.optString("command", ""),
            terminalId = it.optString("terminalId", ""),
        )
    }
    return WorktreeSetupSnapshot(
        threadId = threadId,
        phase = WorktreeSetupPhase.fromWire(obj.optString("phase", "running")),
        startedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optString("startedAt", "")),
        endedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optString("endedAt", "")),
        branch = if (obj.isNull("branch")) null else obj.optString("branch", "").ifBlank { null },
        baseRef = if (obj.isNull("baseRef")) null else obj.optString("baseRef", "").ifBlank { null },
        worktreePath = if (obj.isNull("worktreePath")) null else obj.optString("worktreePath", "").ifBlank { null },
        setupScript = script,
        stages = stages.ifEmpty { PREPARING_STAGES },
        error = if (obj.isNull("error")) null else obj.optString("error", "").ifBlank { null },
        sequence = obj.optInt("sequence", 0).coerceAtLeast(0),
    )
}

/** Port of `packages/client-runtime/src/worktreeSetup.ts:resolveVisibleWorktreeSetup`. */
fun resolveVisibleWorktreeSetup(
    live: WorktreeSetupSnapshot?,
    recorded: WorktreeSetupSnapshot?,
    turnStarted: Boolean,
    followUpSent: Boolean,
): WorktreeSetupSnapshot? {
    val snapshot = if (live != null && (recorded == null || live.sequence >= recorded.sequence)) {
        live
    } else {
        recorded
    } ?: return null
    if (snapshot.phase == WorktreeSetupPhase.RUNNING) return snapshot
    if (followUpSent) return null
    if (snapshot.phase != WorktreeSetupPhase.DONE) return snapshot
    if (!turnStarted) return snapshot
    return if (snapshot.stages.any { it.status == WorktreeSetupStageStatus.FAILED }) snapshot else null
}

/** Derives a live or failed [WorktreeSetupSnapshot] from thread feed `workspace_preparation` items or `PREPARING` run. */
fun deriveWorktreeSetupFromItems(
    threadId: String,
    items: List<ThreadFeedItem>,
    latestRunStatus: ThreadFeedRunStatus?,
    preparingStartedAtMs: Long? = null,
): WorktreeSetupSnapshot? {
    val prepItem = items.firstOrNull { it.toolCall?.itemType == "workspace_preparation" }
    if (prepItem != null) {
        val call = prepItem.toolCall!!
        if (call.outputPreview.trimStart().startsWith("{")) {
            runCatching { JSONObject(call.outputPreview) }.getOrNull()
                ?.let(::parseWorktreeSetupSnapshot)
                ?.let { return it }
        }
        val isFailed = call.status == ToolCallStatus.FAILED || call.isSevereError
        val isRunning = call.status == ToolCallStatus.RUNNING
        if (!isRunning && !isFailed) return null
        val tailLines = call.errorLog?.lines()?.takeLast(4).orEmpty()
        return WorktreeSetupSnapshot(
            threadId = threadId,
            phase = if (isRunning) WorktreeSetupPhase.RUNNING else WorktreeSetupPhase.FAILED,
            startedAtMs = prepItem.createdAtEpochMs ?: preparingStartedAtMs,
            endedAtMs = if (isRunning) null else prepItem.createdAtEpochMs,
            branch = null,
            baseRef = null,
            worktreePath = null,
            setupScript = WorktreeSetupScriptInfo(name = call.commandOrPath.ifBlank { "Setup script" }),
            stages = listOf(
                WorktreeSetupStage(WorktreeSetupStageId.FETCH, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.CHECKOUT, WorktreeSetupStageStatus.DONE),
                WorktreeSetupStage(WorktreeSetupStageId.SUBMODULES, WorktreeSetupStageStatus.SKIPPED),
                WorktreeSetupStage(
                    id = WorktreeSetupStageId.SETUP_SCRIPT,
                    status = if (isRunning) WorktreeSetupStageStatus.RUNNING else WorktreeSetupStageStatus.FAILED,
                    detail = call.summary.takeIf { it.isNotBlank() },
                    tail = tailLines,
                ),
            ),
            error = if (isFailed) call.summary.ifBlank { call.outputPreview } else null,
            sequence = 1,
        )
    }
    if (latestRunStatus == ThreadFeedRunStatus.PREPARING) {
        return WorktreeSetupSnapshot(
            threadId = threadId,
            phase = WorktreeSetupPhase.RUNNING,
            startedAtMs = preparingStartedAtMs,
            endedAtMs = null,
            branch = null,
            baseRef = null,
            worktreePath = null,
            setupScript = null,
            stages = PREPARING_STAGES,
            error = null,
            sequence = 0,
        )
    }
    return null
}

private fun isUnknownMethodFailure(message: String, errorCode: String?): Boolean {
    val code = errorCode?.trim()?.lowercase().orEmpty()
    if (code == "bad_frame" || code == "unknown_method" || code == "unsupported" || code == "not_implemented") {
        return true
    }
    val lower = message.lowercase()
    return lower.contains("bad_frame") ||
        lower.contains("not a valid ") ||
        lower.contains("unknown") ||
        lower.contains("unsupported") ||
        lower.contains("not_implemented") ||
        lower.contains("invalid_frame") ||
        lower.contains("unrecognized")
}

/**
 * Dispatches `cancel_worktree_setup` RPC (`B18-THR-01`) over [LiveViewHostRpc], falling back to
 * canonical GOAT 2 `stop_thread` (`coreClient.stopThreadRun`) when the host rejects
 * `cancel_worktree_setup` as an unknown/bad frame type (e.g., `bad_frame` / `"not a valid ..."`).
 */
suspend fun cancelWorktreeSetupRpc(
    coreClient: GoatCoreClient,
    environmentId: String?,
    threadId: String,
): CoreActionResult {
    val scoped = HostScopedThreadId.parse(threadId, environmentId.orEmpty())
    val cleanThreadId = scoped.threadId.trim()
    if (cleanThreadId.isEmpty()) return CoreActionResult.Rejected("Thread ID is required to cancel worktree setup.")
    val rpc = coreClient as? LiveViewHostRpc
        ?: return coreClient.stopThreadRun(scoped.compositeId)
    val (transportEnv, machineRef) = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, environmentId)
    val params = JSONObject()
        .put("threadId", cleanThreadId)
        .apply { machineRef?.let { put("machine", it) } }
    return when (
        val res = rpc.performLiveViewRpc(
            environmentId = transportEnv,
            method = "cancel_worktree_setup",
            params = params,
            clientRequestId = "crq-${UUID.randomUUID()}",
        )
    ) {
        is CoreValueResult.Success -> CoreActionResult.Accepted
        is CoreValueResult.Failure -> when {
            isUnknownMethodFailure(res.message, res.errorCode) -> coreClient.stopThreadRun(scoped.compositeId)
            res.isUnavailable -> CoreActionResult.Unavailable(res.message)
            else -> CoreActionResult.Rejected(res.message)
        }
    }
}
