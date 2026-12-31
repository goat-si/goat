package si.goat.mobile.features.threads

import org.json.JSONObject
import si.goat.mobile.core.models.CodexThreadLink
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.face.ThreadFaceFacts
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.bots.chat.GoatBotReplyText
import si.goat.mobile.features.threads.detail.CardAutoReviewFacts
import si.goat.mobile.features.threads.detail.isCardAutoReviewActive
import si.goat.mobile.features.threads.detail.parseEngineRefDriver
import si.goat.mobile.features.threads.launched.ExternalJobRef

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
        providerDriversByEnv: (String) -> Map<String, String> = { emptyMap() },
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
        val isFenced = obj.optJSONObject("fenced") != null
        val needsYouObj = if (isFenced) null else obj.optJSONObject("needsYou")
        val needsYouKind = needsYouObj?.optNonNullString("kind").orEmpty().trim().lowercase()
        val needsYouSummary = needsYouObj?.optNonNullString("summary").orEmpty()
        val openAsksRaw = obj.optInt("openAsks", 0)
        val openResends = if (obj.has("openResends") && !obj.isNull("openResends")) obj.optInt("openResends", 1) else 1
        val latestRunOutcome = obj.optNonNullString("latestRunOutcome").trim().lowercase()
        val activeRunId = obj.optNonNullString("activeRunId").trim()
        // Matches `isFailedStartHold` (`packages/goat2-client/src/failedStart.ts:11-28`,
        // `packages/client-runtime/src/goat2/shellProjection.ts:304-312`).
        val isFailedStartHold = !isFenced &&
            needsYouKind == "resend" &&
            needsYouSummary == FAILED_START_SUMMARY &&
            latestRunOutcome == "failed" &&
            activeRunId.isEmpty() &&
            openAsksRaw == 0 &&
            openResends <= 1
        val hasNeedsYou = !isFenced && !isFailedStartHold && (
            needsYouObj != null ||
                openAsksRaw > 0 ||
                rawStatus == "needs_you"
            )
        val startHoldObj = if (isFenced) null else obj.optJSONObject("startHold")
        // Matches `isRunStartHeld` (`threadListPriority.ts:28-33`) & `card.rs:699`: only active while starting/queued.
        val hasStartHold = !isFenced && (
            (effectiveStatus == "starting" && obj.optBoolean("latestRunStartHeld", false)) ||
                (startHoldObj != null && effectiveStatus in START_HOLD_ELIGIBLE_STATUSES)
            )
        val providerWaitObj = if (isFenced) null else obj.optJSONObject("providerWait")
        val hasActiveProviderWait = providerWaitObj != null &&
            !providerWaitObj.optNonNullString("state").trim().equals("exhausted", ignoreCase = true)
        val blockedOnThreadWait = obj.optBoolean("blockedOnThreadWait", false)
        val hasActiveRunStatus = effectiveStatus in ACTIVE_WORKING_STATUSES
        val hasActiveRun = !isFenced && !isFailedStartHold && (activeRunId.isNotEmpty() || hasActiveRunStatus)
        val hasHoldingBackgroundWork = !isFenced &&
            !hasActiveRun &&
            rawStatus != "failed" &&
            activityRunStatus != "failed" &&
            (hasHoldingPendingBackgroundTasks(obj) || hasActiveBackgroundProcesses(obj))
        val isRunning = hasActiveRun
        val threadStatus = when {
            isFenced -> ThreadListStatus.READY
            isFailedStartHold -> ThreadListStatus.FAILED
            needsYouKind == "usage_limit" -> ThreadListStatus.LIMITED
            needsYouKind in setOf("question", "decision", "resend") -> ThreadListStatus.INPUT
            needsYouKind == "approval" -> ThreadListStatus.APPROVAL
            needsYouKind in setOf("handoff", "secret", "signin") -> ThreadListStatus.REQUEST
            hasNeedsYou -> ThreadListStatus.APPROVAL
            hasStartHold -> ThreadListStatus.WAITING
            hasActiveRun && (hasActiveProviderWait || (effectiveStatus == "running" && blockedOnThreadWait)) ->
                ThreadListStatus.WAITING
            hasActiveRun -> ThreadListStatus.WORKING
            hasHoldingBackgroundWork -> ThreadListStatus.WAITING
            rawStatus == "failed" ||
                activityRunStatus == "failed" ||
                latestRunOutcome == "failed" ->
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
        val changedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(updatedRaw)
        val updatedMs = changedAtMs ?: nowMs
        // Reading a time is slow, and only the Bots list needs this one.
        val createdAtMs = if (obj.string("botId") == null) null else LiveGoatCoreClientProjections.parseRfc3339Ms(obj.string("createdAt"))
        val rawExcerpt = obj.optNonNullString("latestAnswerExcerpt")
        val botReply = obj.optNonNullString("kind") == "bot" && rawExcerpt.isNotBlank()
        val excerpt = if (botReply) GoatBotReplyText.shown(rawExcerpt) else rawExcerpt
        val silent = botReply && excerpt == null
        val unreadFlag = obj.optBoolean("unread", false) && (!silent || hasNeedsYou)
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
        val rawInstanceId = obj.optJSONObject("engine")?.optNonNullString("providerInstanceId")?.trim()?.ifEmpty { null }
            ?: obj.optJSONObject("engine")?.optJSONObject("modelSelection")?.optNonNullString("instanceId")?.trim()?.ifEmpty { null }
        val mappedDriver = rawInstanceId?.let { providerDriversByEnv(envId)[it] }
        val providerId = mappedDriver ?: parseEngineRefDriver(obj) ?: rawInstanceId

        return ThreadSummary(
            id = HostScopedThreadId.format(envId, rawId),
            title = title,
            titleSource = obj.string("titleSource"),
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
            lastMessagePreview = LiveGoatCoreClientProjections.plainLine(excerpt.orEmpty()),
            updatedEpochMs = updatedMs,
            cardUpdatedAtMs = obj.string("updatedAt")?.let { if (it == updatedRaw) changedAtMs else LiveGoatCoreClientProjections.parseRfc3339Ms(it) },
            // A card with a creation time and no activity was never used (roster.rs parse_thread_card_summary).
            lastActivityAtMs = if (silent) null else changedAtMs.takeIf { obj.string("lastActivityAt") != null || createdAtMs == null },
            createdAtMs = createdAtMs,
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
            restsWhenIdle = settledOverride != "active" && settledOverride != "unsettled",
            snoozedUntilEpochMs = snoozedUntilMs,
            providerId = providerId,
            codexSessionId = CodexThreadLink.sessionOfEngine(obj.optJSONObject("engineRef")),
            externalJob = obj.optNonNullString("externalJobId").trim().ifEmpty { null }?.let { ExternalJobRef(environmentId, it) },
            face = faceFacts(obj, envId, rawStatus, isFenced || isFailedStartHold, localNodeIdToEnvId),
            autoReviewActive = !isFenced && isCardAutoReviewActive(obj, resolvedDriver = mappedDriver),
        ) to rawProjectId
    }

    /** Re-evaluates `autoReviewActive` (and `providerId`) on cached cards per transport bucket after `providers` arrives. */
    fun refreshAutoReview(
        cardsByEnv: Map<String, LinkedHashMap<String, ThreadSummary>>,
        factsByEnv: Map<String, Map<String, CardAutoReviewFacts>>,
        targetEnvId: String,
        providerDrivers: Map<String, String>,
        onBucketMutated: (String) -> Unit,
    ): Boolean {
        if (providerDrivers.isEmpty()) return false
        var anyChanged = false
        for ((bucketEnv, envCards) in cardsByEnv) {
            val bucketFacts = factsByEnv[bucketEnv] ?: continue
            var bucketChanged = false
            for ((scopedId, summary) in envCards.entries.toList()) {
                if (summary.environmentId != targetEnvId) continue
                val facts = bucketFacts[scopedId] ?: continue
                val mapped = facts.providerInstanceId?.let(providerDrivers::get)
                val nextAuto = facts.resolve(mapped)
                val nextProviderId = mapped ?: summary.providerId
                if (nextAuto != summary.autoReviewActive || nextProviderId != summary.providerId) {
                    envCards[scopedId] = summary.copy(autoReviewActive = nextAuto, providerId = nextProviderId)
                    bucketChanged = true
                }
            }
            if (bucketChanged) { onBucketMutated(bucketEnv); anyChanged = true }
        }
        return anyChanged
    }

    /** The status and times of `wireShellWith` (apps/web/src/sidebar/cardShell.ts:349-458) for the bot's face. */
    private fun faceFacts(
        obj: JSONObject,
        envId: String,
        rawStatus: String,
        isFailedCard: Boolean,
        localNodeIdToEnvId: Map<String, String>,
    ): ThreadFaceFacts {
        // Reading a time is slow and there can be thousands of cards. Only a bot's own conversation needs these.
        val isBotCard = obj.optNonNullString("botId").isNotEmpty()
        fun time(key: String) = if (isBotCard) LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString(key)) else null
        val hasAnswered = obj.optNonNullString("latestAnswerExcerpt").isNotEmpty() || obj.optBoolean("unread", false)
        val outcome = obj.optNonNullString("latestRunOutcome").trim().lowercase()
        val status = when {
            isFailedCard || obj.optJSONObject("workspace")?.optNonNullString("preparation") == "failed" -> ThreadFaceFacts.FAILED
            rawStatus == "needs_you" -> ThreadFaceFacts.WAITING
            rawStatus == ThreadFaceFacts.QUEUED || rawStatus == ThreadFaceFacts.RUNNING || rawStatus == ThreadFaceFacts.FAILED -> rawStatus
            hasAnswered && outcome == "completed" -> ThreadFaceFacts.COMPLETED
            hasAnswered || (outcome.isNotEmpty() && outcome != "completed") -> ThreadFaceFacts.STOPPED
            else -> ThreadFaceFacts.IDLE
        }
        val hasEnded = status == ThreadFaceFacts.FAILED || status == ThreadFaceFacts.COMPLETED || status == ThreadFaceFacts.STOPPED
        val updatedAt = time("updatedAt")
        val createdAt = time("createdAt")
        val owners = listOfNotNull(obj.optJSONObject("parent"), obj.optJSONObject("launchedBy")).mapNotNull { owner ->
            val threadId = owner.optNonNullString("threadId").trim().ifEmpty { return@mapNotNull null }
            val nodeId = owner.optNonNullString("environmentId").trim().ifEmpty { null }
            HostScopedThreadId.format(LiveGoatCoreClientProjections.canonicalizeMachineNodeId(nodeId, localNodeIdToEnvId) ?: envId, threadId)
        }
        return ThreadFaceFacts(
            status = status,
            runCompletedAtMs = if (hasEnded) time("latestRunCompletedAt") ?: updatedAt else null,
            userMessageAtMs = time("latestUserMessageAt") ?: updatedAt.takeIf { createdAt == null },
            createdAtMs = createdAt ?: time("lastActivityAt") ?: updatedAt,
            ownerThreadIds = owners.distinct(),
        )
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

    /** Matches `FAILED_START_SUMMARY` in `packages/goat2-client/src/failedStart.ts:2`. */
    internal const val FAILED_START_SUMMARY: String = "The engine could not start. Retry or drop?"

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

    private val START_HOLD_ELIGIBLE_STATUSES: Set<String> = setOf(
        "preparing",
        "queued",
        "starting",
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
