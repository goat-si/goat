package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.detail.ThreadWorktreePreparations
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadHistoryArchive
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadPlace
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
        ThreadWorktreePreparations.recordCard(scopedId, obj, nowMs)
        val rawStatus = obj.optNonNullString("status").lowercase()
        val needsYouKind = obj.optJSONObject("needsYou")?.optNonNullString("kind")?.lowercase().orEmpty()
        val hasActiveRun = obj.optNonNullString("activeRunId").isNotBlank()
        val status = cardStatus(obj)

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
            cardSequence = obj.optLong("appliedSeq", 0L),
            status = status,
            isSettled = isSettled,
            groupKey = groupKeyOf(obj),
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
            isBusyOnHost = hasActiveRun || obj.optInt("openAsks", 0) > 0 ||
                obj.optNonNullString("status").trim().lowercase() in setOf("queued", "running", "needs_you"),
            worksInWorktree = worktreePath != null || workspaceObj?.optNonNullString("mode").orEmpty().let { it.isNotEmpty() && it != "local" },
            lastError = obj.optNonNullString("latestRunReason").takeIf { status == ThreadListStatus.FAILED && it.isNotBlank() },
            launchedByThreadId = launchedByThreadId,
            launchedByEnvironmentId = launchedByEnvId,
            organizedParentThreadId = organizedParentId,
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
            // The computer has no command that moves a thread into a new project, so the action would leave an empty project behind.
            canTurnIntoProject = false,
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
            forkedFromThreadId = obj.optJSONObject("forkedFrom")?.optNonNullString("threadId")?.trim()?.ifEmpty { null },
            lineageRelationship = lineageRelationship,
            isWorkerKind = kindRaw == "worker",
            place = placeOf(obj),
        )
    }

    private fun placeOf(card: JSONObject): ThreadPlace {
        val checkout = card.optJSONObject("checkout")
        return ThreadPlace(
            workspaceRoot = card.optJSONObject("workspace")?.optNullableString("root"),
            cwd = card.optJSONObject("engine")?.optNullableString("cwd").orEmpty(),
            hasCheckout = checkout != null,
            mainRoot = checkout?.optNullableString("mainRoot"),
            repositoryKey = card.optNullableString("repositoryKey"),
            rootCommitSha = card.optNullableString("rootCommitSha"),
            latestUserMessageMs = LiveGoatCoreClientProjections.parseRfc3339Ms(card.optNonNullString("latestUserMessageAt")),
        )
    }

    /** The group a host counts this card in (`GroupRef::of` in `crates/goat2-thread-store/src/rollups/group.rs`). */
    internal fun groupKeyOf(card: JSONObject): String {
        if (!card.isNull("organizedParentThreadId")) return "thread:" + card.optString("organizedParentThreadId")
        if (!card.has("organizedParentThreadId")) {
            card.optJSONObject("parent")?.let { return "thread:" + it.optNonNullString("threadId") }
            card.optNullableString("sideChatOf")?.let { return "thread:$it" }
            card.optJSONObject("launchedBy")?.let { launch ->
                val node = launch.optNonNullString("environmentId").trim()
                return "thread:" + launch.optNonNullString("threadId") + if (node.isEmpty()) "" else "@$node"
            }
        }
        return card.optNullableString("botId")?.let { "bot:$it" } ?: card.optNullableString("projectId")?.let { "project:$it" } ?: "other"
    }

    /**
     * The row status of a host card, by the rule both platforms share (`candidate_from_card` in
     * `crates/goat2-client-ffi/src/wire_rich_ffi.rs` and `list_status` in `crates/goat2-client-wire/src/priority.rs`).
     * `wire_resolve_thread_card_status_json` computes the same, but `core/ffi` has no binding for it yet.
     */
    internal fun cardStatus(card: JSONObject): ThreadListStatus {
        if (card.optJSONObject("fenced") != null) return ThreadListStatus.READY
        val needsYou = card.optJSONObject("needsYou")
        val openAsks = card.optInt("openAsks", 0)
        val hasActiveRun = card.word("activeRunId").isNotEmpty()
        // A failed run with a Retry banner is a failure, never a question.
        val failedStart = needsYou?.word("kind") == "resend" && needsYou.optNonNullString("summary").trim() == FAILED_START_SUMMARY &&
            card.word("latestRunOutcome") == "failed" && !hasActiveRun && openAsks == 0 && card.optInt("openResends", 0) <= 1
        val failedBeforeStart = failedStart || card.optJSONObject("workspace")?.word("preparation") == "failed"
        val request = needsYou?.takeIf { !failedStart }?.word("kind")
        val cardStatus = card.word("status")
        val openResends = card.optInt("openResends", 0)
        val subagentRequest = card.word("pendingSubagentRequest")
        val asksForApproval = when (request) {
            null -> openAsks > 0 || !failedBeforeStart && cardStatus == "needs_you"
            "usage_limit" -> openAsks > 0
            // An unknown kind from a newer host still needs an answer.
            else -> request !in INPUT_REQUESTS && request !in ACTION_REQUESTS
        }
        if (asksForApproval || card.optBoolean("hasPendingApprovals") || subagentRequest == "approval") return ThreadListStatus.APPROVAL
        val asksForInput = request in INPUT_REQUESTS || request == "usage_limit" && openResends > 0
        if (asksForInput || card.optBoolean("hasPendingUserInput") || subagentRequest == "user_input") return ThreadListStatus.INPUT
        if (request in ACTION_REQUESTS || card.optInt("pendingGuestMessageCount", 0) > 0) return ThreadListStatus.REQUEST
        if (request == "usage_limit") return ThreadListStatus.LIMITED

        val runtime = card.optJSONObject("runtime")
        val reported = when {
            failedBeforeStart -> "failed"
            else -> card.runStatus("activityRunStatus") ?: card.runStatus("status")?.takeIf { it != "idle" } ?: runtime?.runStatus("status")
        }
        val running = when {
            reported in EXECUTING_RUNS -> reported
            hasActiveRun && !failedBeforeStart && reported != "waiting" -> "running"
            reported != "failed" && backgroundWorkHoldsCompletion(card) -> "idle"
            else -> reported
        }
        val startHold = card.optJSONObject("startHold")?.let { hold ->
            val held = hold.word("runId")
            held.isEmpty() || !hasActiveRun || held == card.word("activeRunId")
        } == true
        val held = startHold || running == "running" && card.optBoolean("blockedOnThreadWait") ||
            running == "starting" && card.optBoolean("latestRunStartHeld")
        val providerWaits = card.optJSONObject("providerWait")?.let { it.word("state") != "exhausted" } == true
        return when (running) {
            "preparing", "queued", "starting", "running", "waiting" -> if (held || providerWaits) ThreadListStatus.WAITING else ThreadListStatus.WORKING
            "idle" -> ThreadListStatus.WAITING
            "failed" ->
                if (runtime?.word("lastErrorClass") == "usage_limit" || cardStatus in USAGE_LIMIT_STATUSES) ThreadListStatus.LIMITED
                else ThreadListStatus.FAILED
            else -> ThreadListStatus.READY
        }
    }

    /** Commands and monitors are often a dev server, so they hold a thread only when the agent awaits them. */
    private fun backgroundWorkHoldsCompletion(card: JSONObject): Boolean =
        card.objects("pendingBackgroundTasks").any { it.optBoolean("awaited") || it.word("kind") in COMPLETION_TASKS } ||
            card.objects("activeBackgroundProcesses").any { it.word("mode") == "completion" } ||
            (card.optJSONObject("children")?.optInt("running", 0) ?: 0) > 0

    private fun JSONObject.word(key: String): String = optNonNullString(key).trim().lowercase()

    private fun JSONObject.objects(key: String): List<JSONObject> {
        val array = optJSONArray(key) ?: return emptyList()
        return (0 until array.length()).mapNotNull(array::optJSONObject)
    }

    /** A value from a newer host reads as absent. */
    private fun JSONObject.runStatus(key: String): String? = when (val value = word(key)) {
        "working" -> "running"
        "needs_you" -> "waiting"
        "error", "limited", "usage_limit" -> "failed"
        in KNOWN_RUNS -> value
        else -> null
    }

    private val EXECUTING_RUNS = setOf("preparing", "queued", "starting", "running")
    private val KNOWN_RUNS = EXECUTING_RUNS + setOf("waiting", "idle", "failed", "completed", "interrupted", "cancelled")
    private val INPUT_REQUESTS = setOf("question", "decision", "resend")
    private val ACTION_REQUESTS = setOf("handoff", "secret", "signin")
    private val USAGE_LIMIT_STATUSES = setOf("limited", "usage_limit")
    private val COMPLETION_TASKS = setOf("subagent", "background_task")

    /** The only summary the host writes for a run whose engine could not start. */
    private const val FAILED_START_SUMMARY = "The engine could not start. Retry or drop?"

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
