package si.goat.mobile.features.bots

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalOption
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotMemoryNote
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotPeekStep
import si.goat.mobile.features.bots.chat.GoatBotPeekStepKind
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefing
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraft
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import java.time.DayOfWeek
import java.time.Instant
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.HostStatusRecord
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.core.rpc.PoolOwnerRecord
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallStatus

internal data class BotTargetRoute(
    val transportEnvId: String?,
    val targetNodeId: String?,
    val isRemoteHub: Boolean,
    val expectedPoolOwner: PoolOwnerRecord?,
    val hostStatus: HostStatusRecord?,
) {
    val effectiveEnvId: String? get() = targetNodeId ?: transportEnvId
}

internal data class OptimisticBotMessage(
    val clientRequestId: String,
    val serverInputId: String?,
    val text: String,
    val createdAtMs: Long,
    val attachments: List<GoatBotUserAttachment> = emptyList(),
)

/**
 * Routing, thread-id normalization, model resolution, and transcript/optimistic-send projection
 * helpers for [LiveGoatBotFullService].
 */
internal object LiveGoatBotFullSupport {

    fun resolveRoute(
        botId: String?,
        rosterEnvironmentId: String?,
        runtime: LiveGoatCoreClientRuntime,
    ): BotTargetRoute {
        val requested = rosterEnvironmentId?.takeIf { it.isNotBlank() } ?: runtime.activeEnvironmentId
        val cleanBotId = botId?.trim()?.takeIf { it.isNotEmpty() }
        if (requested != null && runtime.isConnected(requested)) {
            val status = runtime.frames.fleetState.hostStatus(requested)
            val poolOwner = status?.poolOwner
            val poolMain = status?.poolMain
            // P1-16: check `poolOwner.roster` even when `botId` is non-blank!
            val rosterOwnsBot = cleanBotId != null && poolOwner != null && (
                poolOwner.roster.containsKey(cleanBotId) ||
                    (cleanBotId == "goat" && poolMain?.nodeId == poolOwner.nodeId) ||
                    (poolMain != null && poolMain.botId == cleanBotId && poolMain.nodeId == poolOwner.nodeId)
                )
            if (poolOwner != null && poolOwner.nodeId != requested && (cleanBotId == null || rosterOwnsBot)) {
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolOwner.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner.takeIf { it.isReady },
                    hostStatus = status,
                )
            }
            if (poolMain != null && poolMain.nodeId != requested && (cleanBotId == null || cleanBotId == "goat" || cleanBotId == poolMain.botId)) {
                return BotTargetRoute(
                    transportEnvId = requested,
                    targetNodeId = poolMain.nodeId,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner?.takeIf { it.isReady && it.nodeId == poolMain.nodeId },
                    hostStatus = status,
                )
            }
            return BotTargetRoute(
                transportEnvId = requested,
                targetNodeId = requested,
                isRemoteHub = false,
                expectedPoolOwner = poolOwner?.takeIf { it.isReady && it.nodeId == requested },
                hostStatus = status,
            )
        }
        if (requested != null) {
            val relay = runtime.frames.fleetState.findTransportForPoolHub(requested, runtime::isConnected)
            if (relay != null) {
                val (transportEnv, status) = relay
                val poolOwner = status.poolOwner?.takeIf { it.isReady && it.nodeId == requested }
                return BotTargetRoute(
                    transportEnvId = transportEnv,
                    targetNodeId = requested,
                    isRemoteHub = true,
                    expectedPoolOwner = poolOwner,
                    hostStatus = status,
                )
            }
            return BotTargetRoute(
                transportEnvId = requested,
                targetNodeId = requested,
                isRemoteHub = false,
                expectedPoolOwner = null,
                hostStatus = runtime.frames.fleetState.hostStatus(requested),
            )
        }
        val fallbackEnv = runtime.resolveAttachedSocket(null)?.environmentId
        val status = fallbackEnv?.let { runtime.frames.fleetState.hostStatus(it) }
        return BotTargetRoute(
            transportEnvId = fallbackEnv,
            targetNodeId = fallbackEnv,
            isRemoteHub = false,
            expectedPoolOwner = status?.poolOwner?.takeIf { it.isReady && it.nodeId == fallbackEnv },
            hostStatus = status,
        )
    }

    /**
     * Strips host-scope (`env::`) and canonical remote wrapper (`goat2-remote:<percentEncodedNodeId>:<rawThreadId>`)
     * into the raw wire thread id (`P1-16`).
     */
    fun stripRawThreadId(raw: String): String {
        val trimmed = raw.trim()
        val unscoped = HostScopedThreadId.parse(trimmed).threadId
        decodeRemoteMachineThreadId(unscoped)?.let { return it.threadId }
        if (unscoped.startsWith("remote:")) {
            val secondColon = unscoped.indexOf(':', startIndex = "remote:".length)
            if (secondColon > 0 && secondColon + 1 < unscoped.length) {
                return unscoped.substring(secondColon + 1)
            }
        }
        return unscoped
    }

    fun JSONObject.withRoute(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        includeExpectedPoolOwner: Boolean,
    ): JSONObject {
        if (route.isRemoteHub && !route.targetNodeId.isNullOrBlank()) {
            put("machine", runtime.machineRefJson(route.targetNodeId))
        }
        if (includeExpectedPoolOwner && route.expectedPoolOwner != null) {
            put("expectedPoolOwner", route.expectedPoolOwner.toExpectedPoolOwnerJson())
        }
        return this
    }

    fun resolveSelectedModel(
        scopedKey: String?,
        isPrimarySessionThread: Boolean,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        localOverride: ComposerSelection?,
        clearOverride: () -> Unit,
    ): ComposerSelection? {
        val profileModel = parseBotModelSelectionJson(profile?.modelJson)
        if (localOverride != null && profileModel != null &&
            localOverride.modelId == profileModel.modelId &&
            (localOverride.providerInstanceId.isNullOrBlank() || localOverride.providerInstanceId == profileModel.instanceId) &&
            localOverride.effort.equals(profileModel.reasoningEffort, ignoreCase = true)
        ) {
            clearOverride()
        }
        val threadModel = scopedKey?.let { runtime.frames.threadModels.current(it) }
            ?.takeIf { it.modelId.isNotBlank() }
        val profileSelection = profileModel?.let {
            ComposerSelection(
                modelId = it.modelId,
                modelLabel = it.modelId,
                effort = it.reasoningEffort,
                providerInstanceId = it.instanceId,
            )
        }
        val authoritative = if (isPrimarySessionThread) {
            profileSelection ?: threadModel
        } else {
            threadModel ?: profileSelection
        }
        val base = localOverride
            ?: authoritative
            ?: availableModels.firstOrNull()?.let {
                ComposerSelection(
                    modelId = it.id,
                    modelLabel = it.label,
                    effort = it.efforts.firstOrNull().orEmpty(),
                    providerInstanceId = it.providerInstanceId,
                )
            }
            ?: return null
        val matched = availableModels.firstOrNull {
            it.id == base.modelId &&
                (base.providerInstanceId.isNullOrBlank() || it.providerInstanceId == base.providerInstanceId)
        } ?: availableModels.firstOrNull { it.id == base.modelId }
        return base.copy(
            modelLabel = matched?.label?.takeIf { it.isNotBlank() } ?: base.modelLabel.ifBlank { base.modelId },
            providerInstanceId = base.providerInstanceId?.takeIf { it.isNotBlank() } ?: matched?.providerInstanceId,
        )
    }

    fun mapApprovalPayload(payload: InlineApprovalPayload): GoatBotApprovalRequest {
        val kind = when (payload.requestKind.lowercase()) {
            "file-read", "file_read" -> GoatBotApprovalKind.FILE_READ
            "file-change", "file_change" -> GoatBotApprovalKind.FILE_CHANGE
            "app-access", "app_access" -> GoatBotApprovalKind.APP_ACCESS
            "app-permission", "app_permission" -> GoatBotApprovalKind.APP_PERMISSION
            "sign-in", "sign_in" -> GoatBotApprovalKind.SIGN_IN
            "computer-use-paused", "computer_use_paused" -> GoatBotApprovalKind.COMPUTER_USE_PAUSED
            "computer-use-permission", "computer_use_permission" -> GoatBotApprovalKind.COMPUTER_USE_PERMISSION
            "computer-use", "computer_use" -> GoatBotApprovalKind.COMPUTER_USE
            else -> GoatBotApprovalKind.COMMAND
        }
        val options = if (payload.allowsSessionApproval) {
            listOf(
                GoatBotApprovalOption("accept", "Allow once", true),
                GoatBotApprovalOption("acceptForSession", "Allow session", true),
                GoatBotApprovalOption("decline", "Decline", false),
            )
        } else {
            listOf(
                GoatBotApprovalOption("accept", "Allow once", true),
                GoatBotApprovalOption("decline", "Decline", false),
            )
        }
        return GoatBotApprovalRequest(
            requestId = payload.approvalId,
            kind = kind,
            appName = payload.title,
            detail = payload.command.ifBlank { payload.riskLabel },
            reason = payload.reason.orEmpty(),
            options = options,
            requiresBiometric = true,
        )
    }

    fun findOpenApproval(
        scopedKey: String?,
        requestId: String,
        runtime: LiveGoatCoreClientRuntime,
    ): GoatBotApprovalRequest? {
        val snap = scopedKey?.let { runtime.threadFlows[it]?.value } ?: return null
        for (item in snap.items) {
            val appr = item.approval ?: continue
            if (appr.approvalId == requestId && appr.decisionState == InlineDecisionState.PENDING) {
                return mapApprovalPayload(appr)
            }
        }
        val pending = snap.pendingApprovals.firstOrNull { it.requestId == requestId } ?: return null
        return mapPendingApproval(pending)
    }

    private fun mapPendingApproval(pending: PendingApproval): GoatBotApprovalRequest {
        val mappedKind = when (pending.kind) {
            ProviderRequestKind.COMMAND -> GoatBotApprovalKind.COMMAND
            ProviderRequestKind.FILE_READ -> GoatBotApprovalKind.FILE_READ
            ProviderRequestKind.FILE_CHANGE -> GoatBotApprovalKind.FILE_CHANGE
            ProviderRequestKind.MCP_ELICITATION -> GoatBotApprovalKind.APP_ACCESS
            ProviderRequestKind.PERMISSION -> GoatBotApprovalKind.APP_PERMISSION
        }
        val summary = pending.detail?.takeIf { it.isNotBlank() }
            ?: pending.reason?.takeIf { it.isNotBlank() }
            ?: pending.appName?.takeIf { it.isNotBlank() }
            ?: "Approval needed"
        val mappedOptions = pending.options?.map { opt ->
            val outcome = when (opt.decision) {
                ProviderApprovalDecision.ACCEPT -> "accept"
                ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
                ProviderApprovalDecision.DECLINE -> "decline"
                ProviderApprovalDecision.CANCEL -> "cancel"
            }
            GoatBotApprovalOption(
                id = outcome,
                label = opt.label,
                approves = opt.decision == ProviderApprovalDecision.ACCEPT ||
                    opt.decision == ProviderApprovalDecision.ACCEPT_FOR_SESSION,
            )
        }?.takeIf { it.isNotEmpty() } ?: listOf(
            GoatBotApprovalOption("accept", "Allow once", true),
            GoatBotApprovalOption("decline", "Decline", false),
        )
        return GoatBotApprovalRequest(
            requestId = pending.requestId,
            kind = mappedKind,
            appName = pending.appName?.takeIf { it.isNotBlank() } ?: summary,
            detail = summary,
            reason = pending.reason.orEmpty(),
            options = mappedOptions,
            requiresBiometric = true,
        )
    }

    fun projectEntries(
        scopedKey: String?,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        optimisticMessages: MutableList<OptimisticBotMessage>,
        proposals: List<GoatBotProposal> = emptyList(),
    ): List<GoatBotEntry> {
        val threadSnap = scopedKey?.let { runtime.threadFlows[it]?.value }
        val hostItems = threadSnap?.items?.asReversed().orEmpty()
        val projected = ArrayList<GoatBotEntry>(hostItems.size + proposals.size + 4)
        val seenApprovalIds = HashSet<String>()
        val seenArtifactIds = HashSet<String>()
        var lastTs = 0L
        for (item in hostItems) {
            val ts = item.createdAtEpochMs ?: (lastTs + 1L)
            if (ts > lastTs) lastTs = ts
            when (item.kind) {
                ThreadMessageKind.USER -> {
                    val userAtts = item.attachments.map { att ->
                        GoatBotUserAttachment(
                            id = att.id,
                            name = att.name,
                            mimeType = att.mimeType ?: if (att.kind == AttachmentKind.IMAGE) "image/png" else "application/octet-stream",
                            sizeLabel = att.sizeLabel,
                            isImage = att.kind == AttachmentKind.IMAGE ||
                                att.mimeType?.startsWith("image/", ignoreCase = true) == true,
                        )
                    }
                    if (item.body.isNotBlank() || userAtts.isNotEmpty()) {
                        projected.add(
                            GoatBotEntry.User(
                                id = item.id,
                                text = item.body,
                                createdAtMillis = ts,
                                delivery = GoatBotDelivery.SENT,
                                attachments = userAtts,
                            ),
                        )
                    }
                }
                ThreadMessageKind.ASSISTANT -> {
                    if (item.body.isNotBlank()) {
                        projected.add(GoatBotEntry.Bot(item.id, item.body, ts, tone = GoatBotBotTone.REPLY))
                    }
                    for (art in item.artifacts) {
                        if (seenArtifactIds.add(art.artifactId)) {
                            projected.add(
                                GoatBotEntry.Artifact(
                                    id = "artifact-${item.id}-${art.artifactId}",
                                    createdAtMillis = ts,
                                    artifactId = art.artifactId,
                                    title = art.title,
                                    version = art.version,
                                ),
                            )
                        }
                    }
                }
                ThreadMessageKind.ASK -> {
                    val ask = item.ask
                    val text = ask?.question?.ifBlank { item.body } ?: item.body
                    val options = ask?.options.orEmpty()
                    val answerIndex = ask?.selectedAnswer?.let { selected ->
                        options.indexOfFirst { it.equals(selected, ignoreCase = true) }.takeIf { it >= 0 }
                    }
                    if (text.isNotBlank() || options.isNotEmpty()) {
                        projected.add(
                            GoatBotEntry.Bot(
                                id = item.id,
                                text = text,
                                createdAtMillis = ts,
                                tone = GoatBotBotTone.QUESTION,
                                options = options,
                                answerIndex = answerIndex,
                                askId = ask?.askId,
                                questionId = ask?.questionId,
                            ),
                        )
                    }
                }
                ThreadMessageKind.APPROVAL -> {
                    val approval = item.approval
                    if (approval != null && approval.decisionState == InlineDecisionState.PENDING && seenApprovalIds.add(approval.approvalId)) {
                        projected.add(
                            GoatBotEntry.Approval(
                                id = approval.approvalId,
                                createdAtMillis = ts,
                                request = mapApprovalPayload(approval),
                            ),
                        )
                    }
                }
                ThreadMessageKind.SYSTEM -> {
                    if (item.body.isNotBlank()) {
                        projected.add(GoatBotEntry.Event(item.id, item.body, ts))
                    }
                }
                ThreadMessageKind.TOOL -> {
                    val tool = item.toolCall
                    if (tool != null) {
                        if (tool.isSevereError) {
                            val errText = tool.outputPreview.ifBlank { tool.summary }
                            if (errText.isNotBlank()) {
                                projected.add(GoatBotEntry.Bot(item.id, errText, ts, tone = GoatBotBotTone.FAILURE))
                            }
                        } else if (tool.additions != null || tool.deletions != null || tool.commandOrPath.isNotBlank()) {
                            projected.add(
                                GoatBotEntry.WorkLog(
                                    id = "tool-${item.id}",
                                    createdAtMillis = ts,
                                    title = tool.summary.ifBlank { tool.toolName },
                                    detail = tool.commandOrPath.ifBlank { tool.outputPreview },
                                    statusLabel = tool.durationLabel,
                                    isRunning = tool.status == ToolCallStatus.RUNNING,
                                    isFailed = tool.status == ToolCallStatus.FAILED,
                                    isDiff = tool.additions != null || tool.deletions != null,
                                    additions = tool.additions,
                                    deletions = tool.deletions,
                                ),
                            )
                        }
                    }
                    for (art in item.artifacts) {
                        if (seenArtifactIds.add(art.artifactId)) {
                            projected.add(
                                GoatBotEntry.Artifact(
                                    id = "artifact-${item.id}-${art.artifactId}",
                                    createdAtMillis = ts,
                                    artifactId = art.artifactId,
                                    title = art.title,
                                    version = art.version,
                                ),
                            )
                        }
                    }
                }
                ThreadMessageKind.SUBAGENT -> {
                    val sub = item.subagent
                    if (sub != null) {
                        projected.add(
                            GoatBotEntry.WorkLog(
                                id = "subagent-${item.id}",
                                createdAtMillis = ts,
                                title = sub.title.ifBlank { "Subagent" },
                                detail = sub.detail.orEmpty(),
                                statusLabel = sub.status.name.lowercase().replaceFirstChar { it.uppercaseChar() },
                                isRunning = sub.status.isActive,
                                isFailed = sub.status == SubagentRunStatus.FAILED,
                            ),
                        )
                    }
                }
                ThreadMessageKind.DIFF -> {
                    val diff = item.diff
                    if (diff != null) {
                        projected.add(
                            GoatBotEntry.WorkLog(
                                id = "diff-${item.id}",
                                createdAtMillis = ts,
                                title = diff.filePath.ifBlank { "File diff" },
                                isDiff = true,
                                additions = diff.additions,
                                deletions = diff.deletions,
                                diffLines = diff.hunkLines.take(24),
                            ),
                        )
                    }
                }
            }
        }
        // Include any open approvals carried only on snapshot.pendingApprovals.
        for (pending in threadSnap?.pendingApprovals.orEmpty()) {
            if (seenApprovalIds.add(pending.requestId)) {
                lastTs += 1L
                projected.add(
                    GoatBotEntry.Approval(
                        id = pending.requestId,
                        createdAtMillis = lastTs,
                        request = mapPendingApproval(pending),
                    ),
                )
            }
        }
        for (proposal in proposals) {
            lastTs += 1L
            projected.add(
                GoatBotEntry.Proposal(
                    id = "proposal-${proposal.proposalId}",
                    createdAtMillis = lastTs,
                    proposal = proposal,
                ),
            )
        }
        val streamingDelta = scopedKey?.let { runtime.streamingDeltaFlows[it]?.value }?.takeIf { it.isNotBlank() }
        if (streamingDelta != null && rawTid != null) {
            projected.add(
                GoatBotEntry.Bot(
                    id = "streaming-$rawTid",
                    text = streamingDelta,
                    createdAtMillis = maxOf(lastTs + 1L, runtime.clockMs()),
                    tone = GoatBotBotTone.REPLY,
                ),
            )
        }
        reconcileOptimisticMessages(projected, optimisticMessages)
        return projected
    }

    fun parseNotes(rawJson: String): List<GoatBotMemoryNote> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("notes") ?: root.optJSONObject("notes")?.optJSONArray("notes") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val n = arr.optJSONObject(i) ?: continue
                add(
                    GoatBotMemoryNote(
                        id = n.optString("id").ifBlank { "note-${n.optInt("index", i)}" },
                        text = n.optString("text"),
                        dateLabel = n.optString("dateLabel").ifBlank { n.optString("date") },
                    ),
                )
            }
        }
    }

    fun parseWorkTasks(rawJson: String, environmentId: String? = null): List<GoatBotWorkTask> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val botWorkObj = root.optJSONObject("botWork") ?: root.optJSONObject("value")?.optJSONObject("botWork")
        val arr = botWorkObj?.optJSONArray("rows")
            ?: root.optJSONArray("rows")
            ?: root.optJSONArray("tasks")
            ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val t = arr.optJSONObject(i) ?: continue
                val id = t.string("workKey") ?: t.string("taskId") ?: t.string("id") ?: "work-$i"
                val stateStr = t.string("state")?.lowercase().orEmpty()
                val done = t.optBoolean("done", stateStr in setOf("done", "completed", "finished", "failed", "cancelled", "stopped"))
                val section = when (stateStr) {
                    "waiting", "waiting_user", "waiting_reset", "needs_you", "blocked" -> GoatBotWorkSection.WAITING
                    "done", "completed", "finished", "failed", "cancelled", "stopped" -> GoatBotWorkSection.FINISHED
                    else -> if (done) GoatBotWorkSection.FINISHED else GoatBotWorkSection.RUNNING
                }
                val statusLabel = t.string("statusLabel") ?: when (stateStr) {
                    "working", "running" -> "Working"
                    "queued" -> "Queued"
                    "waiting_user", "waiting" -> "Waiting"
                    "waiting_reset" -> "Waiting for reset"
                    "no_progress" -> "Stalled"
                    "done", "completed", "finished" -> "Done"
                    "failed" -> "Failed"
                    "cancelled", "stopped" -> "Stopped"
                    else -> if (done) "Done" else "Running"
                }
                val machineName = t.string("machine")
                val remoteHosts = buildList {
                    machineName?.let(::add)
                    val hostsArr = t.optJSONArray("remoteHosts")
                    if (hostsArr != null) {
                        for (h in 0 until hostsArr.length()) {
                            hostsArr.optString(h).trim().takeIf { it.isNotEmpty() && it !in this }?.let(::add)
                        }
                    }
                }
                val threads = buildList {
                    val threadId = t.string("threadId")
                    if (threadId != null) {
                        add(
                            GoatBotWorkThreadRef(
                                environmentId = environmentId ?: "",
                                threadId = stripRawThreadId(threadId),
                                title = t.string("title"),
                            ),
                        )
                    }
                    val arrThreads = t.optJSONArray("threads")
                    if (arrThreads != null) {
                        for (k in 0 until arrThreads.length()) {
                            val ref = arrThreads.optJSONObject(k) ?: continue
                            val refTid = ref.string("threadId") ?: continue
                            val refEnv = ref.string("environmentId") ?: environmentId.orEmpty()
                            if (none { it.threadId == refTid }) {
                                add(GoatBotWorkThreadRef(refEnv, stripRawThreadId(refTid), ref.string("title")))
                            }
                        }
                    }
                }
                val activityPreview = parsePeekActivity(t.optJSONArray("activityPreview"))
                val delivObj = t.optJSONObject("deliverables")
                val attemptLabel = if (delivObj != null && delivObj.optInt("total", 0) > 0) {
                    "${delivObj.optInt("done", 0)}/${delivObj.optInt("total", 0)} done"
                } else {
                    t.string("attemptLabel")
                }
                add(
                    GoatBotWorkTask(
                        taskId = id,
                        title = t.optString("title", id),
                        section = section,
                        statusLabel = statusLabel,
                        lastActivityLabel = t.string("lastActivityLabel") ?: t.string("since").orEmpty(),
                        startedLabel = t.string("startedLabel"),
                        unread = t.optBoolean("unread", false),
                        pinned = t.optBoolean("pinned", false),
                        done = done,
                        attemptLabel = attemptLabel,
                        remoteHosts = remoteHosts,
                        threads = threads,
                        ownThread = threads.firstOrNull(),
                        activityPreview = activityPreview,
                    ),
                )
            }
        }
    }

    private fun parsePeekActivity(arr: JSONArray?): List<GoatBotPeekActivityItem> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val text = obj.string("text")
                if (text != null) {
                    add(GoatBotPeekActivityItem.Message(key = obj.string("key") ?: "msg-$i", text = text))
                } else if (obj.has("completedSteps") || obj.has("liveStep")) {
                    val stepsArr = obj.optJSONArray("completedSteps") ?: JSONArray()
                    val steps = buildList(stepsArr.length()) {
                        for (s in 0 until stepsArr.length()) {
                            val so = stepsArr.optJSONObject(s) ?: continue
                            val label = so.string("label") ?: continue
                            val kind = when (so.string("kind")?.lowercase()) {
                                "read" -> GoatBotPeekStepKind.READ
                                "edit" -> GoatBotPeekStepKind.EDIT
                                "failed" -> GoatBotPeekStepKind.FAILED
                                else -> GoatBotPeekStepKind.RUN
                            }
                            add(GoatBotPeekStep(key = so.string("key") ?: "step-$s", kind = kind, label = label))
                        }
                    }
                    add(
                        GoatBotPeekActivityItem.WorkFold(
                            key = obj.string("key") ?: "fold-$i",
                            isRunning = obj.optBoolean("isRunning", false),
                            interrupted = obj.optBoolean("interrupted", false),
                            durationLabel = obj.string("durationLabel"),
                            completedSteps = steps,
                        ),
                    )
                }
            }
        }
    }

    fun parseRoutines(rawJson: String): List<GoatBotRoutine> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("scheduledTasks")
            ?: root.optJSONObject("value")?.optJSONArray("scheduledTasks")
            ?: root.optJSONArray("tasks")
            ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val r = arr.optJSONObject(i) ?: continue
                val id = r.string("scheduledTaskId") ?: r.string("id") ?: continue
                val schedule = parseRoutineSchedule(r.optJSONObject("schedule"))
                val lastRunObj = r.optJSONObject("lastRun")
                val lastStatus = r.string("lastRunStatus")?.lowercase()
                    ?: lastRunObj?.string("status")?.lowercase()
                val lastFailed = lastStatus == "failed" || r.optBoolean("lastFailed", false)
                val lastRunLabel = when (lastStatus) {
                    "succeeded" -> "Completed"
                    "failed" -> "Failed"
                    "running" -> "Running"
                    "never", null, "" -> r.string("lastRunLabel")
                    else -> lastStatus.replaceFirstChar { it.uppercaseChar() }
                }
                val nextRunAtMs = parseIsoMillis(r.string("nextRunAt"))
                    ?: r.optLong("nextRunAtMillis", -1L).takeIf { it > 0L }
                val lastRunAtMs = parseIsoMillis(r.string("lastRunAt"))
                    ?: parseIsoMillis(lastRunObj?.string("completedAt"))
                    ?: parseIsoMillis(lastRunObj?.string("requestedAt"))
                    ?: r.optLong("lastRunAtMillis", -1L).takeIf { it > 0L }
                val lastError = r.string("lastRunError") ?: lastRunObj?.string("error") ?: r.string("lastError")
                add(
                    GoatBotRoutine(
                        id = id,
                        title = r.optString("title"),
                        prompt = r.optString("prompt"),
                        enabled = r.optBoolean("enabled", true),
                        schedule = schedule,
                        nextRunAtMillis = nextRunAtMs,
                        lastRunAtMillis = lastRunAtMs,
                        lastRunLabel = lastRunLabel,
                        lastFailed = lastFailed,
                        lastError = lastError,
                        workTrigger = r.string("routineMode") == "work_trigger",
                    ),
                )
            }
        }
    }

    internal fun parseRoutineSchedule(obj: JSONObject?): GoatBotRoutineSchedule {
        if (obj == null) return GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0)
        return when (obj.string("type")?.lowercase()) {
            "webhook", "app_event" -> GoatBotRoutineSchedule.Webhook
            "interval" -> {
                val everyMs = obj.optLong("everyMs", 3_600_000L).coerceAtLeast(60_000L)
                GoatBotRoutineSchedule.Interval(everyMs)
            }
            "fixed_time" -> {
                val timeParts = obj.optString("timeOfDay", "09:00").split(':')
                val hour = timeParts.getOrNull(0)?.toIntOrNull()?.coerceIn(0, 23) ?: 9
                val minute = timeParts.getOrNull(1)?.toIntOrNull()?.coerceIn(0, 59) ?: 0
                val weekdaysArr = obj.optJSONArray("weekdays")
                val weekdays = buildSet {
                    if (weekdaysArr != null) {
                        for (i in 0 until weekdaysArr.length()) {
                            val d = weekdaysArr.optInt(i, -1)
                            // Rust ScheduledTaskSchedule weekdays: 0=Sun, 1=Mon..6=Sat (or 7=Sun).
                            when (d) {
                                0, 7 -> add(DayOfWeek.SUNDAY)
                                1 -> add(DayOfWeek.MONDAY)
                                2 -> add(DayOfWeek.TUESDAY)
                                3 -> add(DayOfWeek.WEDNESDAY)
                                4 -> add(DayOfWeek.THURSDAY)
                                5 -> add(DayOfWeek.FRIDAY)
                                6 -> add(DayOfWeek.SATURDAY)
                            }
                        }
                    }
                }
                GoatBotRoutineSchedule.Calendar(weekdays = weekdays, hour = hour, minute = minute)
            }
            else -> GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0)
        }
    }

    fun parseProposals(rawJson: String): List<GoatBotProposal> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val arr = root.optJSONArray("botProposals")
            ?: root.optJSONObject("value")?.optJSONArray("botProposals")
            ?: root.optJSONArray("proposals")
            ?: root.optJSONObject("botProposals")?.optJSONArray("proposals")
            ?: root.optJSONObject("value")?.optJSONArray("proposals")
            ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val p = arr.optJSONObject(i) ?: continue
                val proposalId = p.string("proposalId") ?: continue
                val status = when (p.string("status")?.lowercase()) {
                    "accepted" -> GoatBotProposalStatus.ACCEPTED
                    "dismissed" -> GoatBotProposalStatus.DISMISSED
                    else -> GoatBotProposalStatus.PENDING
                }
                val expiresMs = parseIsoMillis(p.string("expiresAt"))
                    ?: p.optLong("expiresAtMillis", 0L)
                add(
                    GoatBotProposal(
                        proposalId = proposalId,
                        name = p.optString("name", "Member bot"),
                        purpose = p.string("purpose"),
                        why = p.string("reason") ?: p.string("why").orEmpty(),
                        instructions = p.string("instructions"),
                        status = status,
                        expiresAtMillis = expiresMs,
                    ),
                )
            }
        }
    }

    fun parseProactiveResult(rawJson: String, current: GoatBotProactiveState): GoatBotProactiveState {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return current
        val payload = root.optJSONObject("proactive")
            ?: root.optJSONObject("value")?.optJSONObject("proactive")
            ?: root
        val briefings = payload.optJSONArray("briefings")?.let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val b = arr.optJSONObject(i) ?: continue
                    val id = b.string("id") ?: b.string("briefingId") ?: continue
                    val itemsArr = b.optJSONArray("items") ?: JSONArray()
                    val items = buildList(itemsArr.length()) {
                        for (j in 0 until itemsArr.length()) {
                            val it = itemsArr.optJSONObject(j) ?: continue
                            add(
                                GoatBotProactiveBriefingItem(
                                    id = it.string("id") ?: "item-$j",
                                    title = it.optString("title"),
                                    summary = it.optString("summary"),
                                    source = it.optString("sourceLabel").ifBlank { it.optString("source") },
                                    causeKey = it.string("causeKey"),
                                    draftId = it.string("draftId"),
                                ),
                            )
                        }
                    }
                    val status = b.string("status")?.lowercase().orEmpty()
                    add(
                        GoatBotProactiveBriefing(
                            id = id,
                            title = b.optString("title", "Morning briefing"),
                            summary = b.optString("summary"),
                            createdAtMs = b.optLong("createdAtMs", 0L),
                            read = status == "read" || b.optBoolean("read", false),
                            dismissed = status == "dismissed" || b.optBoolean("dismissed", false),
                            items = items,
                        ),
                    )
                }
            }
        } ?: current.briefings

        val draftsMap = current.drafts.associateBy { it.id }.toMutableMap()
        payload.optJSONArray("drafts")?.let { arr ->
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let(::parseProactiveDraft)?.let { draftsMap[it.id] = it }
            }
        }
        payload.optJSONObject("draft")?.let(::parseProactiveDraft)?.let { draftsMap[it.id] = it }

        val outcome = payload.string("runOutcome") ?: current.lastOutcome
        return GoatBotProactiveState(
            briefings = briefings,
            drafts = draftsMap.values.toList(),
            lastOutcome = outcome,
        )
    }

    fun parseProactiveDraftChallenge(rawJson: String): GoatBotProactiveDraftChallenge? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val payload = root.optJSONObject("proactive")
            ?: root.optJSONObject("value")?.optJSONObject("proactive")
            ?: root
        val obj = payload.optJSONObject("draftChallenge") ?: return null
        val draftId = obj.string("draftId") ?: return null
        val nonce = obj.string("approvalNonce") ?: return null
        val channelId = obj.string("channelId") ?: return null
        return GoatBotProactiveDraftChallenge(
            draftId = draftId,
            approvalNonce = nonce,
            expiresAtMs = obj.optLong("expiresAtMs", 0L),
            channelId = channelId,
            threadTs = obj.string("threadTs"),
        )
    }

    private fun parseProactiveDraft(obj: JSONObject): GoatBotProactiveDraft? {
        val id = obj.string("id") ?: return null
        return GoatBotProactiveDraft(
            id = id,
            briefingId = obj.optString("briefingId"),
            platform = obj.optString("platform", "slack"),
            connectionId = obj.optString("connectionId"),
            channelId = obj.optString("channelId"),
            channelName = obj.optString("channelName"),
            threadTs = obj.string("threadTs"),
            authorLabel = obj.optString("authorLabel"),
            sourceExcerpt = obj.optString("sourceExcerpt"),
            draftText = obj.optString("draftText"),
            status = obj.optString("status", "pending"),
            errorMessage = obj.string("errorMessage"),
            createdAtMs = obj.optLong("createdAtMs", 0L),
        )
    }

    fun parseIsoMillis(iso: String?): Long? {
        val trimmed = iso?.trim().orEmpty()
        if (trimmed.isEmpty()) return null
        return runCatching { Instant.parse(trimmed).toEpochMilli() }.getOrNull()
    }

    fun parseRemoteBots(rawJson: String): List<LiveBotProfile> {
        val arr = runCatching { JSONObject(rawJson).optJSONArray("bots") }.getOrNull() ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                if (!row.isNull("archivedAt")) continue
                parseLiveBotProfile(row)?.let(::add)
            }
        }
    }

    private fun reconcileOptimisticMessages(
        entries: MutableList<GoatBotEntry>,
        optimisticMessages: MutableList<OptimisticBotMessage>,
    ) {
        synchronized(optimisticMessages) {
            if (optimisticMessages.isEmpty()) return
            val hostUsers = entries.filterIsInstance<GoatBotEntry.User>()
            val matchedHostIndices = HashSet<Int>()
            val iter = optimisticMessages.iterator()
            while (iter.hasNext()) {
                val opt = iter.next()
                var matchedIdx = -1
                for (i in hostUsers.indices) {
                    if (i in matchedHostIndices) continue
                    val user = hostUsers[i]
                    if (user.id == opt.clientRequestId ||
                        (opt.serverInputId != null && user.id == opt.serverInputId) ||
                        user.text.trim() == opt.text.trim()
                    ) {
                        matchedIdx = i
                        break
                    }
                }
                if (matchedIdx >= 0) {
                    matchedHostIndices.add(matchedIdx)
                    iter.remove()
                } else {
                    entries.add(
                        GoatBotEntry.User(
                            id = opt.serverInputId ?: opt.clientRequestId,
                            text = opt.text,
                            createdAtMillis = opt.createdAtMs,
                            delivery = GoatBotDelivery.SENT,
                            attachments = opt.attachments,
                        ),
                    )
                }
            }
        }
    }
}
