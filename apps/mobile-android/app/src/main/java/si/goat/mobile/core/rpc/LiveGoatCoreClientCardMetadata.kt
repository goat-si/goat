package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadHistoryArchive
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadPrLinkKind
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadHostRoute

internal data class ProjectCardPageRecord(
    val environmentId: String,
    val projectId: String?,
    val nodeId: String?,
    val before: String?,
    val totalCount: Int,
    val remaining: Int,
    val parentThreadId: String? = null,
    val isListPage: Boolean = false,
)

/**
 * Projects `goat2-contracts` `ThreadCard` wire fields into [ThreadListItemMetadata] for
 * [ThreadsListClient] (Settled, Snoozed, Woke, Branch, Worktree, PR, Fork, Subagent, Remote).
 */
internal object LiveGoatCoreClientCardMetadata {

    fun parseCardMetadata(
        transportEnvironmentId: String,
        scopedId: String,
        cardEnvId: String,
        projectNames: Map<String, String>,
        projectRootsById: Map<String, String>,
        obj: JSONObject,
        nowMs: Long,
        localNodeIdToEnvId: Map<String, String> = emptyMap(),
    ): ThreadListItemMetadata {
        val rawStatus = obj.optNonNullString("status").lowercase()
        val needsYouKind = obj.optJSONObject("needsYou")?.optNonNullString("kind")?.lowercase().orEmpty()
        val hasActiveRun = obj.optNonNullString("activeRunId").isNotBlank()
        val status = when {
            needsYouKind == "approval" -> ThreadListStatus.APPROVAL
            needsYouKind == "question" || needsYouKind == "decision" -> ThreadListStatus.INPUT
            needsYouKind == "handoff" || needsYouKind == "secret" || needsYouKind == "signin" || needsYouKind == "resend" ->
                ThreadListStatus.REQUEST
            needsYouKind == "usage_limit" -> ThreadListStatus.LIMITED
            rawStatus == "needs_you" -> ThreadListStatus.REQUEST
            hasActiveRun || rawStatus == "running" || rawStatus == "working" -> ThreadListStatus.WORKING
            rawStatus == "queued" -> ThreadListStatus.WAITING
            rawStatus == "failed" -> ThreadListStatus.FAILED
            else -> ThreadListStatus.READY
        }

        val settledAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("settledAt"))
        val unsettledAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("unsettledAt"))
        val settledOverride = obj.optNonNullString("settledOverride").lowercase()
        val isSettled = when (settledOverride) {
            "settled" -> true
            "active", "unsettled" -> false
            else -> settledAtMs != null && (unsettledAtMs == null || settledAtMs >= unsettledAtMs)
        }

        val snoozedUntilMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("snoozedUntil"))
        val snoozedLabel = snoozedUntilMs?.let { formatShortWake(it, nowMs) }
        val wokeAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("wokeAt"))
        val unread = obj.optBoolean("unread", false)

        val engineObj = obj.optJSONObject("engine")
        val modelSelObj = engineObj?.optJSONObject("modelSelection")
        val providerId = engineObj?.optNonNullString("providerInstanceId")?.ifBlank { null }
            ?: modelSelObj?.optNonNullString("provider")?.ifBlank { null }
            ?: modelSelObj?.optNonNullString("instanceId")?.ifBlank { null }
            ?: engineObj?.optNonNullString("provider")?.ifBlank { null }
            ?: engineObj?.optNonNullString("instanceId")?.ifBlank { null }
            ?: modelSelObj?.optNonNullString("model")?.ifBlank { null }
            ?: engineObj?.optNonNullString("model")?.ifBlank { null }

        val projectId = obj.optNonNullString("projectId").trim()
        val workspaceObj = obj.optJSONObject("workspace")
        val checkoutRoot = obj.optJSONObject("checkout")?.optNonNullString("mainRoot")?.trim()?.ifEmpty { null }
        val projectRoot = projectRootsById[projectId]?.takeIf { it.isNotBlank() }
            ?: checkoutRoot
            ?: workspaceObj?.optNonNullString("root")?.ifBlank { null }
            ?: obj.optNonNullString("workspaceRoot").ifBlank { null }
        val worktreePath = workspaceObj?.optNonNullString("worktreePath")?.ifBlank { null }
        val branchName = workspaceObj?.optNonNullString("branch")?.ifBlank { null }

        val remoteMachine = obj.optJSONObject("machine")
        val isRemote = remoteMachine != null && cardEnvId != transportEnvironmentId
        val remoteName = remoteMachine?.optNonNullString("name")?.ifBlank { null }
        val remoteNodeId = remoteMachine?.optNonNullString("nodeId")?.trim()?.ifEmpty { null }
        if (isRemote && remoteNodeId != null) {
            ThreadHostAccessStore.recordRoute(cardEnvId, ThreadHostRoute(transportEnvironmentId, remoteNodeId, remoteName))
        }
        val hostAccess = ThreadHostAccessStore.snapshot.value.accessFor(cardEnvId)

        val kindRaw = obj.optNonNullString("kind").trim().lowercase()
        val lineageObj = obj.optJSONObject("lineage")
        val lineageRelationship = lineageObj?.optNonNullString("relationshipToParent")?.trim()?.lowercase()?.ifEmpty { null }
            ?: if (kindRaw == "subagent") "subagent" else null
        val isSubagent = kindRaw == "subagent" || lineageRelationship == "subagent"
        val hasOrganizedParentKey = obj.has("organizedParentThreadId")
        val organizedParentId = if (hasOrganizedParentKey && !obj.isNull("organizedParentThreadId")) {
            obj.optNonNullString("organizedParentThreadId").trim().ifEmpty { null }
        } else {
            null
        }
        val launchedByDetached = hasOrganizedParentKey && organizedParentId == null
        val launchedBy = obj.optJSONObject("launchedBy")
        val parentObj = obj.optJSONObject("parent")
        val directParentThreadId = parentObj?.optNonNullString("threadId")?.trim()?.ifEmpty { null }
            ?: lineageObj?.optNonNullString("parentThreadId")?.trim()?.ifEmpty { null }
        val launchedKind = launchedBy?.optNonNullString("kind")?.lowercase().orEmpty()
        val launchedVia = launchedBy?.optNonNullString("via")?.lowercase().orEmpty()
        val launchedWorkKind = launchedBy?.optNonNullString("workKind")?.trim()?.lowercase()?.ifEmpty { null }
        val rawLaunchedThreadId = launchedBy?.optNonNullString("threadId")?.trim()?.ifEmpty { null }
        val rawLaunchedEnv = launchedBy?.optNonNullString("environmentId")?.trim()?.ifEmpty { null }
        val canonicalLaunchedEnv = if (rawLaunchedThreadId != null) {
            LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawLaunchedEnv, localNodeIdToEnvId) ?: cardEnvId
        } else {
            null
        }
        val botWorkKind = obj.optNonNullString("botWorkKind").trim().lowercase().ifEmpty { null }
        // Matches `crates/goat2-contracts/src/card.rs:119` (`ThreadKind::Bot => "bot"`) &
        // `packages/client-runtime/src/goat2/shellProjection.ts:393`, with legacy `botSession`
        // fallback only when canonical `kind` is absent.
        val isBotSession = when {
            kindRaw == "bot" -> true
            kindRaw.isNotEmpty() -> false
            else -> obj.optBoolean("botSession", false)
        }
        val sideChatOfThreadId = obj.optNonNullString("sideChatOf").trim().ifEmpty { null }
        val isRemoteDelegatedChild = !hasOrganizedParentKey &&
            !isSubagent &&
            (launchedKind.isEmpty() || launchedKind == "launch") &&
            launchedVia == "delegate_task" &&
            rawLaunchedEnv != null
        val launchedFolds = (launchedKind.isEmpty() || launchedKind == "launch") &&
            (launchedVia != "delegate_task" || rawLaunchedEnv != null)
        val launchedByThreadId = when {
            hasOrganizedParentKey -> organizedParentId
            launchedBy != null -> launchedBy.optNonNullString("threadId").trim().takeIf { it.isNotEmpty() && launchedFolds }
            else -> parentObj?.optNonNullString("threadId")?.trim()?.ifEmpty { null }
        }
        val launchedByEnvId = when {
            launchedByThreadId == null -> null
            hasOrganizedParentKey -> cardEnvId
            launchedBy != null -> LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawLaunchedEnv, localNodeIdToEnvId)
                ?: cardEnvId
            else -> LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
                parentObj?.optNonNullString("environmentId")?.trim()?.ifEmpty { null },
                localNodeIdToEnvId,
            ) ?: cardEnvId
        }

        val prsArr = obj.optJSONArray("pullRequests")
        val firstPr = prsArr?.optJSONObject(0)
        val prRepo = firstPr?.optNonNullString("repository").orEmpty()
        val prUrl = firstPr?.optNonNullString("url")?.ifBlank { null }
        val prCount = prsArr?.length() ?: 0

        val isArchived = obj.optNonNullString("archivedAt").isNotBlank()
        val activeRunStartedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("activeRunStartedAt"))
        val hasAuthoredPromptKey = obj.has("latestUserAuthoredMessageAt")
        val promptedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(
            if (hasAuthoredPromptKey) obj.optNonNullString("latestUserAuthoredMessageAt")
            else obj.optNonNullString("latestUserMessageAt"),
        )
        val createdAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("createdAt"))
        val lastPromptEpochMs = when {
            promptedMs != null && createdAtMs != null -> maxOf(promptedMs, createdAtMs)
            promptedMs != null -> promptedMs
            createdAtMs != null -> createdAtMs
            else -> null
        }
        val workingDurationLabel = if (hasActiveRun && activeRunStartedMs != null && activeRunStartedMs > 0L) {
            LiveGoatCoreClientFeedParser.formatDurationMs((nowMs - activeRunStartedMs).coerceAtLeast(0L)).ifBlank { null }
        } else {
            null
        }
        val hasWorkspace = !projectRoot.isNullOrBlank() || obj.optNonNullString("effectiveCwd").isNotBlank()

        return ThreadListItemMetadata(
            threadId = scopedId,
            environmentId = cardEnvId,
            status = status,
            isSettled = isSettled,
            isWorkingShelfCandidate = status == ThreadListStatus.WORKING || status == ThreadListStatus.WAITING,
            snoozedUntilEpochMs = snoozedUntilMs,
            snoozedUntilLabel = snoozedLabel,
            wokeAtEpochMs = wokeAtMs,
            hasUnseenCompletion = unread,
            canOperate = hostAccess?.canOperate != false,
            operateScopePending = hostAccess?.canOperate == null,
            providerId = providerId,
            projectId = projectId,
            projectWorkspaceRoot = projectRoot,
            originLabel = projectNames[projectId],
            historyArchive = if (isArchived) ThreadHistoryArchive.ARCHIVED else null,
            worktreePath = worktreePath,
            lastError = obj.optNonNullString("latestRunReason").takeIf { status == ThreadListStatus.FAILED && it.isNotBlank() },
            launchedByThreadId = launchedByThreadId,
            launchedByEnvironmentId = launchedByEnvId,
            hasQueuedMessages = obj.optBoolean("queueHeld", false),
            prKind = if (prCount > 1) ThreadPrLinkKind.STACK else ThreadPrLinkKind.PULL_REQUEST,
            prOthersCount = (prCount - 1).coerceAtLeast(0),
            prStackLayers = prCount.coerceAtLeast(1),
            prRepository = prRepo,
            prUrl = prUrl,
            settledEpochMs = settledAtMs,
            isSubagent = isSubagent,
            isCodingBotWork = botWorkKind == "coding",
            isBotSession = isBotSession,
            botWorkKind = botWorkKind,
            launchedByKind = launchedKind.ifEmpty { null },
            launchedByVia = launchedVia.ifEmpty { null },
            launchedByWorkKind = launchedWorkKind,
            rawLaunchedByThreadId = rawLaunchedThreadId,
            rawLaunchedByEnvironmentId = canonicalLaunchedEnv,
            sideChatOfThreadId = sideChatOfThreadId,
            hasActiveRun = hasActiveRun,
            isSideChat = sideChatOfThreadId != null,
            workingDurationLabel = workingDurationLabel,
            isRemoteMachine = isRemote,
            remoteMachineName = remoteName,
            settlementSupported = true,
            snoozeSupported = true,
            canSnooze = canSnoozeCard(rawStatus, needsYouKind, isFenced = !obj.isNull("fenced")),
            pinningSupported = true,
            pinReorderSupported = true,
            activeReorderSupported = false,
            autoSettleOptOutSupported = true,
            autoSettleDisabled = obj.optNonNullString("autoSettleDisabledAt").isNotBlank(),
            remoteThreadCommandsSupported = hostAccess?.remoteThreadCommands != false,
            titleRegenerationSupported = true,
            // RN canMarkThreadUnread and threadCanArchive: a read thread that finished a run and is not running.
            canMarkUnread = !unread && obj.optNonNullString("latestRunCompletedAt").isNotBlank() &&
                !hasActiveRun && rawStatus != "running" && rawStatus != "working",
            canTurnIntoProject = projectId.isBlank() && hasWorkspace,
            canArchive = !isArchived,
            branchName = branchName,
            canFork = true,
            canForkIntoWorktree = hasWorkspace,
            pinOrderKey = obj.optNonNullString("pinOrderKey").ifBlank { null },
            lastPromptEpochMs = lastPromptEpochMs,
            createdAtEpochMs = createdAtMs,
            unsettledEpochMs = unsettledAtMs,
            hasParsedPromptTimestamp = true,
            launchedByDetached = launchedByDetached,
            isRemoteDelegatedChild = isRemoteDelegatedChild,
            directParentThreadId = directParentThreadId,
            lineageRelationship = lineageRelationship,
            isWorkerKind = kindRaw == "worker",
        )
    }

    /**
     * RN `canSnooze` (`packages/client-runtime/src/state/threadSettled.ts:129-157`) over the card's own fields: a
     * request other than a question, or a run that has not started yet, would wake the thread at once. The kinds
     * follow `requestKind` in `goat2/shellProjection.ts:113-125`. A fenced card shows no live request.
     */
    private fun canSnoozeCard(rawStatus: String, needsYouKind: String, isFenced: Boolean): Boolean =
        isFenced || (rawStatus != "queued" && needsYouKind !in SNOOZE_BLOCKING_REQUESTS)

    private val SNOOZE_BLOCKING_REQUESTS = setOf("approval", "secret", "handoff", "signin")

    fun parseCardPages(
        environmentId: String,
        root: JSONObject,
        isListPage: Boolean = false,
    ): List<ProjectCardPageRecord> {
        val arr = root.optJSONArray("pages") ?: return emptyList()
        val frameNodeId = root.optNonNullString("nodeId").ifBlank { null }
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val p = arr.optJSONObject(i) ?: continue
                add(
                    ProjectCardPageRecord(
                        environmentId = environmentId,
                        projectId = p.optNonNullString("projectId").ifBlank { null },
                        nodeId = p.optNonNullString("nodeId").ifBlank { frameNodeId },
                        before = p.optNonNullString("before").ifBlank { null },
                        totalCount = p.optInt("totalCount", 0).coerceAtLeast(0),
                        remaining = p.optInt("remaining", 0).coerceAtLeast(0),
                        parentThreadId = p.optNonNullString("parentThreadId").ifBlank { null },
                        isListPage = isListPage,
                    ),
                )
            }
        }
    }

    fun dropRemoteFromCardCursor(rawCursorJson: String, remoteNodeId: String): String {
        val obj = runCatching { JSONObject(rawCursorJson) }.getOrNull() ?: return rawCursorJson
        val remotes = obj.optJSONArray("remotes") ?: return rawCursorJson
        val kept = JSONArray()
        for (i in 0 until remotes.length()) {
            val entry = remotes.optJSONObject(i) ?: continue
            if (entry.optString("nodeId") != remoteNodeId) kept.put(entry)
        }
        if (kept.length() == 0) {
            obj.remove("remotes")
        } else {
            obj.put("remotes", kept)
        }
        return obj.toString()
    }

    private fun formatShortWake(wakeMs: Long, nowMs: Long): String {
        val minutes = ((wakeMs - nowMs) / 60_000L).coerceAtLeast(1L)
        return when {
            minutes < 60L -> "${minutes}m"
            minutes < 24L * 60L -> "${(minutes + 59L) / 60L}h"
            else -> "${(minutes + 24L * 60L - 1L) / (24L * 60L)}d"
        }
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
