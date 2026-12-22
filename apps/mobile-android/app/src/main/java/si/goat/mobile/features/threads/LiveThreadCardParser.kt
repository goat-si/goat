package si.goat.mobile.features.threads

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.string

/**
 * Pure `ThreadCard` JSON parser extracted from [LiveGoatCoreClientFrames] to keep every Kotlin
 * file compact. Decodes live status (`Working`/`Waiting`/`NeedsYou`/`Failed`/`Ready`),
 * `activeRunStartedAt`, `settledAt`/`snoozedUntil`, `parent.threadId`, cross-machine `launchedBy`,
 * `organizedParentThreadId`, and `children.{total, running, needsYou, failed}` rollups.
 */
internal object LiveThreadCardParser {

    fun parseThreadCard(
        environmentId: String,
        defaultEnvName: String,
        projectNames: Map<String, String>,
        obj: JSONObject,
        nowMs: Long,
        localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): Pair<ThreadSummary, String?>? {
        val rawId = obj.optNonNullString("id").trim()
        if (rawId.isEmpty()) return null
        val remoteMachine = obj.optJSONObject("machine")
        val rawRemoteNodeId = remoteMachine?.optNonNullString("nodeId").orEmpty().trim().takeIf { it.isNotEmpty() }
        val envId = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawRemoteNodeId, localNodeIdToEnvId)
            ?: environmentId
        val envName = if (envId == environmentId) {
            defaultEnvName
        } else {
            remoteMachine?.optNonNullString("name").orEmpty().trim().ifEmpty { defaultEnvName }
        }
        val title = obj.optNonNullString("title").trim().ifEmpty { "Untitled thread" }
        val workspaceObj = obj.optJSONObject("workspace")
        val workspaceMode = workspaceObj?.optNonNullString("mode")?.trim()?.lowercase().orEmpty()
        val workspacePreparation = workspaceObj?.optNonNullString("preparation")?.trim()?.lowercase().orEmpty()
        val workspaceRootField = workspaceObj?.optNonNullString("root")?.trim()?.ifEmpty { null }
        val worktreePathField = workspaceObj?.optNonNullString("worktreePath")?.trim()?.ifEmpty { null }
        val checkoutMainRoot = obj.optJSONObject("checkout")?.optNonNullString("mainRoot")?.trim()?.ifEmpty { null }
        val engineCwd = obj.optJSONObject("engine")?.optNonNullString("cwd")?.trim()?.ifEmpty { null }
        val topEffectiveCwd = obj.optNonNullString("effectiveCwd").trim().ifEmpty { null }
        val legacyCwd = obj.optNonNullString("cwd").trim().ifEmpty { null }
        val legacyWorkspaceRoot = obj.optNonNullString("workspaceRoot").trim().ifEmpty { null }
        val legacyWorktreePath = obj.optNonNullString("worktreePath").trim().ifEmpty { null }

        // Matches `ThreadCard::resolved_cwd` in `crates/goat2-contracts/src/card.rs:1221-1255`:
        // a preparing, failed, or pathless worktree never falls back to `workspace.root` or `engine.cwd`.
        val isWorktreeMode = workspaceMode == "worktree"
        val isWorktreeUnready = isWorktreeMode &&
            (workspacePreparation == "preparing" || workspacePreparation == "failed")
        val resolvedThreadCwd = when {
            isWorktreeUnready -> null
            isWorktreeMode -> worktreePathField ?: legacyWorktreePath ?: topEffectiveCwd
            else -> worktreePathField
                ?: topEffectiveCwd
                ?: workspaceRootField
                ?: engineCwd
                ?: legacyWorktreePath
                ?: legacyCwd
        }
        val resolvedWorkspaceRoot = workspaceRootField
            ?: checkoutMainRoot
            ?: legacyWorkspaceRoot
            ?: resolvedThreadCwd
            ?: engineCwd
            ?: legacyCwd
        val canOpenTerminal = resolveCanOpenTerminal(
            obj = obj,
            isWorktreeMode = isWorktreeMode,
            isWorktreeUnready = isWorktreeUnready,
            resolvedThreadCwd = resolvedThreadCwd,
            resolvedWorkspaceRoot = resolvedWorkspaceRoot,
        )

        val rawProjectId = obj.optNonNullString("projectId").trim().takeIf { it.isNotEmpty() }
        val resolvedProject = rawProjectId?.let { projectNames[it] }
            ?: obj.optNonNullString("projectName").trim()
                .takeIf { it.isNotEmpty() && !LiveGoatCoreClientProjections.looksLikeUuid(it) }
                ?.let(ThreadProjectLabel::stripManagedBareRepoSuffix)
            ?: ThreadProjectLabel.folderLabel(checkoutMainRoot ?: resolvedWorkspaceRoot ?: resolvedThreadCwd)
            ?: rawProjectId?.takeIf { !LiveGoatCoreClientProjections.looksLikeUuid(it) }
                ?.let(ThreadProjectLabel::stripManagedBareRepoSuffix)
            ?: ""
        val rawStatus = obj.optNonNullString("status").ifBlank { "idle" }.trim().lowercase()
        val activityRunStatus = obj.optNonNullString("activityRunStatus").trim().lowercase()
        val effectiveStatus = activityRunStatus.ifEmpty { rawStatus }
        val needsYouObj = obj.optJSONObject("needsYou")
        val needsYouKind = needsYouObj?.optNonNullString("kind").orEmpty().lowercase()
        val hasNeedsYou = needsYouObj != null ||
            obj.optInt("openAsks", 0) > 0 ||
            rawStatus == "needs_you"
        val isFenced = obj.optJSONObject("fenced") != null
        val startHoldObj = obj.optJSONObject("startHold")
        val hasStartHold = !isFenced && (startHoldObj != null || obj.optBoolean("latestRunStartHeld", false))
        val isFailedStartHold = hasStartHold && isFailedStartHold(startHoldObj)
        val hasProviderWait = obj.optJSONObject("providerWait") != null
        val blockedOnThreadWait = obj.optBoolean("blockedOnThreadWait", false)
        val hasHoldingBackgroundWork = !isFenced &&
            rawStatus != "failed" &&
            (hasHoldingPendingBackgroundTasks(obj) || hasActiveBackgroundProcesses(obj))
        val hasActiveRunStatus = effectiveStatus in ACTIVE_WORKING_STATUSES
        val isRunning = !isFenced && !isFailedStartHold && (
            obj.optNonNullString("activeRunId").isNotBlank() ||
                hasActiveRunStatus ||
                hasHoldingBackgroundWork
            )
        val threadStatus = when {
            needsYouKind == "usage_limit" -> ThreadListStatus.LIMITED
            needsYouKind == "question" -> ThreadListStatus.INPUT
            needsYouKind in setOf("decision", "handoff", "secret", "signin", "resend") -> ThreadListStatus.REQUEST
            hasNeedsYou -> ThreadListStatus.APPROVAL
            isFailedStartHold -> ThreadListStatus.FAILED
            hasStartHold -> ThreadListStatus.WAITING
            isRunning && (hasProviderWait || (effectiveStatus == "running" && blockedOnThreadWait)) -> ThreadListStatus.WAITING
            isRunning -> ThreadListStatus.WORKING
            rawStatus == "failed" ||
                activityRunStatus == "failed" ||
                obj.optNonNullString("latestRunOutcome").equals("failed", ignoreCase = true) ->
                ThreadListStatus.FAILED
            else -> ThreadListStatus.READY
        }
        val activeRunStartedAtMs = if (isRunning || threadStatus == ThreadListStatus.WAITING) {
            LiveGoatCoreClientProjections.parseRfc3339Ms(obj.string("activeRunStartedAt"))
                ?: LiveGoatCoreClientProjections.parseRfc3339Ms(obj.string("activityRunStartedAt"))
                ?: earliestBackgroundWorkStartedAtMs(obj)
        } else {
            null
        }
        val workingDurationLabel = activeRunStartedAtMs?.let { started ->
            LiveGoatCoreClientFeedParser.formatDurationMs((nowMs - started).coerceAtLeast(0L)).ifBlank { null }
        }
        val updatedRaw = obj.optNonNullString("lastActivityAt").ifBlank {
            obj.optNonNullString("updatedAt")
        }
        val updatedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(updatedRaw) ?: nowMs
        val unreadFlag = obj.optBoolean("unread", false)
        val openAsks = obj.optInt("openAsks", 0)
        val unreadCount = maxOf(openAsks, if (unreadFlag) 1 else 0)

        val (resolvedParentId, resolvedParentEnv) = resolveParentLink(obj, envId, localNodeIdToEnvId)
        val childrenObj = obj.optJSONObject("children")
        val childrenTotal = childrenObj?.optInt("total", 0)?.coerceAtLeast(0) ?: 0
        val childrenRunning = childrenObj?.optInt("running", 0)?.coerceAtLeast(0) ?: 0
        val childrenNeedsYou = childrenObj?.optInt("needsYou", 0)?.coerceAtLeast(0) ?: 0
        val childrenFailed = childrenObj?.optInt("failed", 0)?.coerceAtLeast(0) ?: 0
        val settledAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("settledAt"))
        val unsettledAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("unsettledAt"))
        val settledOverride = obj.optNonNullString("settledOverride").lowercase()
        val isSettled = when (settledOverride) {
            "settled" -> true
            "active", "unsettled" -> false
            else -> settledAtMs != null && (unsettledAtMs == null || settledAtMs >= unsettledAtMs)
        }
        val snoozedUntilMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("snoozedUntil"))
        val providerId = obj.optJSONObject("engineRef")?.optNonNullString("driver")?.trim()?.ifEmpty { null }
            ?: obj.optJSONObject("engine")?.optNonNullString("providerInstanceId")?.trim()?.ifEmpty { null }

        return ThreadSummary(
            id = HostScopedThreadId.format(envId, rawId),
            title = title,
            projectName = resolvedProject,
            threadCwd = resolvedThreadCwd,
            workspaceRoot = resolvedWorkspaceRoot,
            canOpenTerminal = canOpenTerminal,
            environmentName = envName,
            updatedRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(updatedMs, nowMs),
            unreadCount = unreadCount,
            needsAttention = hasNeedsYou,
            isRunning = isRunning,
            environmentId = envId,
            botId = obj.string("botId"),
            isPinned = obj.optNonNullString("pinnedAt").isNotBlank(),
            isArchived = obj.optNonNullString("archivedAt").isNotBlank(),
            isOwnedByMe = obj.optNonNullString("kind").ifBlank { "user" }.lowercase() != "worker",
            lastMessagePreview = LiveGoatCoreClientProjections.plainLine(obj.optNonNullString("latestAnswerExcerpt")),
            updatedEpochMs = updatedMs,
            activeRunStartedAtMs = activeRunStartedAtMs,
            parentThreadId = resolvedParentId,
            parentEnvironmentId = resolvedParentEnv,
            childrenTotal = childrenTotal,
            childrenRunning = childrenRunning,
            childrenNeedsYou = childrenNeedsYou,
            childrenFailed = childrenFailed,
            threadStatus = threadStatus,
            workingDurationLabel = workingDurationLabel,
            isSettled = isSettled,
            snoozedUntilEpochMs = snoozedUntilMs,
            providerId = providerId,
        ) to rawProjectId
    }

    internal fun resolveParentLink(
        obj: JSONObject,
        cardEnvId: String,
        localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): Pair<String?, String?> {
        if (obj.has("organizedParentThreadId")) {
            if (obj.isNull("organizedParentThreadId")) return null to null
            val organized = obj.optNonNullString("organizedParentThreadId").trim()
            if (organized.isNotEmpty()) {
                return HostScopedThreadId.format(cardEnvId, organized) to cardEnvId
            }
            return null to null
        }
        val launchedBy = obj.optJSONObject("launchedBy")
        if (launchedBy != null) {
            val rawParent = launchedBy.optNonNullString("threadId").trim()
            val kind = launchedBy.optNonNullString("kind").lowercase()
            val via = launchedBy.optNonNullString("via").lowercase()
            val rawParentEnv = launchedBy.optNonNullString("environmentId").trim().takeIf { it.isNotEmpty() }
            val folds = (kind.isEmpty() || kind == "launch") && (via != "delegate_task" || rawParentEnv != null)
            if (rawParent.isNotEmpty() && folds) {
                val parentEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawParentEnv, localNodeIdToEnvId)
                    ?: cardEnvId
                return HostScopedThreadId.format(parentEnv, rawParent) to parentEnv
            }
            return null to null
        }
        val parent = obj.optJSONObject("parent")
        if (parent != null) {
            val rawParent = parent.optNonNullString("threadId").trim()
            if (rawParent.isNotEmpty()) {
                val rawParentEnv = parent.optNonNullString("environmentId").trim().takeIf { it.isNotEmpty() }
                val parentEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawParentEnv, localNodeIdToEnvId)
                    ?: cardEnvId
                return HostScopedThreadId.format(parentEnv, rawParent) to parentEnv
            }
        }
        return null to null
    }

    private fun resolveCanOpenTerminal(
        obj: JSONObject,
        isWorktreeMode: Boolean,
        isWorktreeUnready: Boolean,
        resolvedThreadCwd: String?,
        resolvedWorkspaceRoot: String?,
    ): Boolean {
        if (obj.has("canOpenTerminal") && !obj.isNull("canOpenTerminal")) {
            return obj.optBoolean("canOpenTerminal", false)
        }
        if (obj.has("capabilities") && !obj.isNull("capabilities")) {
            val capsObj = obj.optJSONObject("capabilities")
            if (capsObj != null) {
                if (capsObj.has("canOpenTerminal") && !capsObj.isNull("canOpenTerminal")) {
                    return capsObj.optBoolean("canOpenTerminal", false)
                }
                if (capsObj.has("terminal") && !capsObj.isNull("terminal")) {
                    return capsObj.optBoolean("terminal", false)
                }
                if (capsObj.has("terminals") && !capsObj.isNull("terminals")) {
                    return capsObj.optBoolean("terminals", false)
                }
            }
            val capsArr = obj.optJSONArray("capabilities")
            if (capsArr != null) {
                for (i in 0 until capsArr.length()) {
                    val cap = capsArr.optString(i, "").trim().lowercase()
                    if (cap in TERMINAL_CAPABILITY_NAMES) return true
                }
                return false
            }
        }
        if (isWorktreeUnready) return false
        if (isWorktreeMode) return resolvedThreadCwd != null
        return resolvedThreadCwd != null || resolvedWorkspaceRoot != null
    }

    private fun isFailedStartHold(startHold: JSONObject?): Boolean {
        if (startHold == null) return false
        val state = startHold.optNonNullString("state").trim().lowercase()
        val kind = startHold.optNonNullString("kind").trim().lowercase()
        return state == "failed" || kind == "failed" || startHold.optBoolean("failed", false)
    }

    /** Matches `backgroundWorkHoldsCompletion` in `packages/shared/src/orchestrationV2PendingBackgroundWork.ts:76-94`. */
    private fun hasHoldingPendingBackgroundTasks(obj: JSONObject): Boolean {
        val tasks = obj.optJSONArray("pendingBackgroundTasks") ?: return false
        for (i in 0 until tasks.length()) {
            val task = tasks.optJSONObject(i) ?: continue
            if (task.optBoolean("awaited", false)) return true
            val kind = task.optNonNullString("kind").trim().lowercase()
            if (kind == "subagent" || kind == "background_task") return true
        }
        return false
    }

    private fun hasActiveBackgroundProcesses(obj: JSONObject): Boolean {
        val procs = obj.optJSONArray("activeBackgroundProcesses") ?: return false
        return procs.length() > 0
    }

    private fun earliestBackgroundWorkStartedAtMs(obj: JSONObject): Long? {
        var earliest: Long? = null
        val tasks = obj.optJSONArray("pendingBackgroundTasks")
        if (tasks != null) {
            for (i in 0 until tasks.length()) {
                val started = LiveGoatCoreClientProjections.parseRfc3339Ms(
                    tasks.optJSONObject(i)?.optNonNullString("startedAt").orEmpty(),
                ) ?: continue
                if (earliest == null || started < earliest) earliest = started
            }
        }
        val procs = obj.optJSONArray("activeBackgroundProcesses")
        if (procs != null) {
            for (i in 0 until procs.length()) {
                val started = LiveGoatCoreClientProjections.parseRfc3339Ms(
                    procs.optJSONObject(i)?.optNonNullString("startedAt").orEmpty(),
                ) ?: continue
                if (earliest == null || started < earliest) earliest = started
            }
        }
        return earliest
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    /** Matches `WORKING_STATUSES` in `packages/shared/src/threadLaunchState.ts:27-33` & `threadListPriority.ts:53`. */
    private val ACTIVE_WORKING_STATUSES: Set<String> = setOf(
        "preparing",
        "queued",
        "starting",
        "running",
        "working",
        "waiting",
    )

    private val TERMINAL_CAPABILITY_NAMES: Set<String> = setOf(
        "terminal",
        "terminals",
        "terminal_list",
        "terminal_open",
        "canopenterminal",
        "can_open_terminal",
    )
}
