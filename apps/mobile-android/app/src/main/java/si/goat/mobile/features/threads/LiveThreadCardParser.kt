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
        val rawProjectId = obj.optNonNullString("projectId").trim().takeIf { it.isNotEmpty() }
        val workspaceObj = obj.optJSONObject("workspace")
        val checkoutRoot = obj.optJSONObject("checkout")?.optNonNullString("mainRoot")?.trim()?.ifEmpty { null }
        val workspaceRoot = workspaceObj?.optNonNullString("root")?.trim()?.ifEmpty { null }
        val cwdPath = obj.optNonNullString("effectiveCwd").ifBlank { obj.optNonNullString("cwd") }.trim().ifEmpty { null }
        val resolvedProject = rawProjectId?.let { projectNames[it] }
            ?: obj.optNonNullString("projectName").trim()
                .takeIf { it.isNotEmpty() && !LiveGoatCoreClientProjections.looksLikeUuid(it) }
                ?.let(ThreadProjectLabel::stripManagedBareRepoSuffix)
            ?: ThreadProjectLabel.folderLabel(checkoutRoot ?: workspaceRoot ?: cwdPath)
            ?: rawProjectId?.takeIf { !LiveGoatCoreClientProjections.looksLikeUuid(it) }
                ?.let(ThreadProjectLabel::stripManagedBareRepoSuffix)
            ?: ""
        val rawStatus = obj.optNonNullString("status").ifBlank { "idle" }.lowercase()
        val needsYouObj = obj.optJSONObject("needsYou")
        val needsYouKind = needsYouObj?.optNonNullString("kind").orEmpty().lowercase()
        val hasNeedsYou = needsYouObj != null ||
            obj.optInt("openAsks", 0) > 0 ||
            rawStatus == "needs_you"
        val isFenced = obj.optJSONObject("fenced") != null
        val isRunning = !isFenced && (
            obj.optNonNullString("activeRunId").isNotBlank() ||
                rawStatus == "running" ||
                rawStatus == "working"
            )
        val hasProviderWait = obj.optJSONObject("providerWait") != null
        val threadStatus = when {
            needsYouKind == "usage_limit" -> ThreadListStatus.LIMITED
            needsYouKind == "question" -> ThreadListStatus.INPUT
            needsYouKind in setOf("decision", "handoff", "secret", "signin", "resend") -> ThreadListStatus.REQUEST
            hasNeedsYou -> ThreadListStatus.APPROVAL
            isRunning && hasProviderWait -> ThreadListStatus.WAITING
            isRunning -> ThreadListStatus.WORKING
            rawStatus == "failed" || obj.optNonNullString("latestRunOutcome").equals("failed", ignoreCase = true) ->
                ThreadListStatus.FAILED
            else -> ThreadListStatus.READY
        }
        val activeRunStartedAtMs = if (isRunning) {
            LiveGoatCoreClientProjections.parseRfc3339Ms(obj.string("activeRunStartedAt"))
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
            threadCwd = obj.optNonNullString("effectiveCwd").ifBlank { obj.optNonNullString("cwd") }.ifBlank { null },
            workspaceRoot = obj.optNonNullString("workspaceRoot").ifBlank { null },
            canOpenTerminal = obj.optBoolean("canOpenTerminal", false),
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

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
