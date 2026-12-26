package si.goat.mobile.features.bots

import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.beginsWith
import si.goat.mobile.features.threads.shownAnswer
import si.goat.mobile.features.threads.optionAt
import si.goat.mobile.features.threads.answerValue
import si.goat.mobile.features.threads.asRequest
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.features.bots.chat.GoatBotActiveWorkItem
import si.goat.mobile.features.bots.chat.GoatBotApprovalKind
import si.goat.mobile.features.bots.chat.GoatBotApprovalOption
import si.goat.mobile.features.bots.chat.GoatBotApprovalRequest
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotDecisionNotes
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotMemoryNote
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotPeekStep
import si.goat.mobile.features.bots.chat.GoatBotPeekStepKind
import si.goat.mobile.features.bots.chat.GoatBotPeerMessages
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefing
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraft
import si.goat.mobile.features.bots.chat.GoatBotProactiveDraftChallenge
import si.goat.mobile.features.bots.chat.GoatBotProactiveState
import si.goat.mobile.features.bots.chat.GoatBotProposal
import si.goat.mobile.features.bots.chat.GoatBotProposalStatus
import si.goat.mobile.features.bots.chat.GoatBotReplyText
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.bots.chat.GoatBotSessionCleared
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.GoatBotWorkKind
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotUserText
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef
import si.goat.mobile.features.bots.chat.formatBotMessageClock
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import java.time.DayOfWeek
import java.time.Instant
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.BotAnsweredRuns
import si.goat.mobile.core.rpc.HostStatusRecord
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.core.rpc.PoolOwnerRecord
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ProviderApprovalOption
import si.goat.mobile.features.threads.ProviderRequestKind
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.resolveApprovalPresentation
import si.goat.mobile.core.rpc.itemsWithGaps
import si.goat.mobile.core.rpc.isHistoryGapId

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
    val quote: QuotedMessage? = null,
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
    ): BotTargetRoute = LiveGoatBotRouting.resolveRoute(botId, rosterEnvironmentId, runtime)

    fun matchWorkspaceBot(
        bots: List<si.goat.mobile.core.models.BotSummary>,
        botId: String?,
        effectiveEnvId: String?,
    ): si.goat.mobile.core.models.BotSummary? = LiveGoatBotRouting.matchWorkspaceBot(bots, botId, effectiveEnvId)

    /**
     * Strips host-scope (`env::`) and canonical remote wrapper (`goat2-remote:<percentEncodedNodeId>:<rawThreadId>`)
     * into the raw wire thread id (`P1-16`).
     */
    fun stripRawThreadId(raw: String): String = LiveGoatBotRouting.stripRawThreadId(raw)

    fun JSONObject.withRoute(
        route: BotTargetRoute,
        runtime: LiveGoatCoreClientRuntime,
        includeExpectedPoolOwner: Boolean,
    ): JSONObject = with(LiveGoatBotRouting) { withRoute(route, runtime, includeExpectedPoolOwner) }

    fun resolveSelectedModel(
        scopedKey: String?,
        isPrimarySessionThread: Boolean,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        localOverride: ComposerSelection?,
        clearOverride: () -> Unit,
    ): ComposerSelection? = LiveGoatBotModelSelection.resolveSelectedModel(
        scopedKey = scopedKey,
        isPrimarySessionThread = isPrimarySessionThread,
        profile = profile,
        availableModels = availableModels,
        runtime = runtime,
        pendingOverride = localOverride?.let {
            PendingBotModelOverride(
                selection = it,
                generation = 0L,
                createdAtMs = runtime.clockMs(),
                baselineProfileJson = null,
                baselineThreadModelSignature = null,
                isPrimarySessionThread = isPrimarySessionThread,
                scopedThreadKey = scopedKey,
            )
        },
        clearOverride = { clearOverride() },
        envIdForDescriptors = scopedKey?.let { HostScopedThreadId.parse(it).environmentId.ifBlank { null } },
        fallbackEnvId = null,
    )

    fun mapApprovalPayload(payload: InlineApprovalPayload): GoatBotApprovalRequest {
        val request = payload.request
        val kind = when (payload.requestKind.lowercase()) {
            "file-read", "file_read" -> GoatBotApprovalKind.FILE_READ
            "file-change", "file_change" -> GoatBotApprovalKind.FILE_CHANGE
            "app-access", "app_access" -> GoatBotApprovalKind.APP_ACCESS
            "app-permission", "app_permission" -> GoatBotApprovalKind.APP_PERMISSION
            "sign-in", "sign_in" -> GoatBotApprovalKind.SIGN_IN
            "computer-use-paused", "computer_use_paused" -> GoatBotApprovalKind.COMPUTER_USE_PAUSED
            "computer-use-permission", "computer_use_permission" -> GoatBotApprovalKind.COMPUTER_USE_PERMISSION
            "computer-use", "computer_use" -> GoatBotApprovalKind.COMPUTER_USE
            // The item of the turn says it, and a request that came without one does not.
            else -> request?.takeUnless { it.isItemMissing || it.kind == ProviderRequestKind.PERMISSION }?.let { botKind(it.kind) } ?: GoatBotApprovalKind.COMMAND
        }
        val detail = request?.detail?.takeIf(String::isNotBlank) ?: payload.command.ifBlank { payload.riskLabel }
        return GoatBotApprovalRequest(
            requestId = payload.approvalId,
            kind = kind,
            // The start of a command is no name for it. The card then says what kind of request it is.
            appName = payload.title.takeUnless { payload.itemId != null && it.length < detail.length && detail.startsWith(it.trim()) } ?: request?.appName.orEmpty(),
            detail = detail,
            reason = payload.reason ?: request?.reason.orEmpty(),
            options = approvalChoices(request?.let(::offeredOptions), request?.isTextCut == true),
            requiresBiometric = true,
            isTextCut = request?.isTextCut == true,
            canLoadWhole = request?.canLoadWhole == true,
        )
    }

    private fun botKind(kind: ProviderRequestKind) = when (kind) {
        ProviderRequestKind.COMMAND -> GoatBotApprovalKind.COMMAND
        ProviderRequestKind.FILE_READ -> GoatBotApprovalKind.FILE_READ
        ProviderRequestKind.FILE_CHANGE -> GoatBotApprovalKind.FILE_CHANGE
        ProviderRequestKind.MCP_ELICITATION -> GoatBotApprovalKind.APP_ACCESS
        ProviderRequestKind.PERMISSION -> GoatBotApprovalKind.APP_PERMISSION
    }

    fun findOpenApproval(
        scopedKey: String?,
        requestId: String,
        runtime: LiveGoatCoreClientRuntime,
    ): GoatBotApprovalRequest? {
        val snap = scopedKey?.let { runtime.threadFlows[it]?.value } ?: return null
        for (item in snap.items) {
            val appr = item.approval ?: continue
            if (appr.approvalId == requestId && appr.isOpen) {
                return mapApprovalPayload(appr)
            }
        }
        val pending = snap.pendingApprovals.firstOrNull { it.requestId == requestId } ?: return null
        return mapPendingApproval(pending)
    }

    /** The host's own answers, or for an app the bot wants to control those the thread's card offers (GP-11). */
    private fun offeredOptions(pending: PendingApproval): List<ProviderApprovalOption>? =
        pending.options?.takeIf { it.isNotEmpty() } ?: pending.takeIf { it.computerUseApp != null }?.let { resolveApprovalPresentation(it).options }

    private fun mapPendingApproval(pending: PendingApproval): GoatBotApprovalRequest {
        val summary = pending.detail?.takeIf { it.isNotBlank() }
            ?: pending.reason?.takeIf { it.isNotBlank() }
            ?: pending.appName?.takeIf { it.isNotBlank() }
            ?: "Approval needed"
        return GoatBotApprovalRequest(
            requestId = pending.requestId,
            kind = botKind(pending.kind),
            appName = pending.appName?.takeIf { it.isNotBlank() } ?: summary,
            detail = summary,
            reason = pending.reason.orEmpty(),
            options = approvalChoices(offeredOptions(pending), pending.isTextCut),
            requiresBiometric = true,
            isTextCut = pending.isTextCut,
            canLoadWhole = pending.canLoadWhole,
        )
    }

    /** The request's own choices. One that lists none may not allow a session grant, so it gets the two plain answers. */
    private fun approvalChoices(offered: List<ProviderApprovalOption>?, isTextCut: Boolean): List<GoatBotApprovalOption> =
        (offered?.map { opt ->
            val outcome = when (opt.decision) {
                ProviderApprovalDecision.ACCEPT -> "accept"
                ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
                ProviderApprovalDecision.ACCEPT_ALWAYS -> "acceptAlways"
                ProviderApprovalDecision.DECLINE -> "decline"
                ProviderApprovalDecision.CANCEL -> "cancel"
            }
            GoatBotApprovalOption(
                id = outcome,
                label = opt.label,
                approves = opt.decision == ProviderApprovalDecision.ACCEPT ||
                    opt.decision == ProviderApprovalDecision.ACCEPT_FOR_SESSION || opt.decision == ProviderApprovalDecision.ACCEPT_ALWAYS,
            )
        }?.takeIf { it.isNotEmpty() } ?: listOf(
            GoatBotApprovalOption("accept", "Allow once", true),
            GoatBotApprovalOption("decline", "Decline", false),
        )).let { all -> if (isTextCut) all.filterNot { it.approves }.ifEmpty { listOf(GoatBotApprovalOption("decline", "Decline", false)) } else all }

    /**
     * Whether a message is the bot speaking to the person: not a note to itself between its work, and not the end of a turn it
     * already answered. One the host also sent stays, because it stands for that line too.
     */
    private fun isForPerson(item: ThreadFeedItem, rawTid: String?): Boolean {
        val isNote = item.phase == ThreadFeedAnswerPhase.COMMENTARY
        if (!isNote && (rawTid == null || !BotAnsweredRuns.hides(rawTid, item.runId, item.id))) return true
        return rawTid != null && BotAnsweredRuns.wasTold(rawTid, item.runId, item.body)
    }

    fun projectEntries(
        scopedKey: String?,
        rawTid: String?,
        runtime: LiveGoatCoreClientRuntime,
        optimisticMessages: MutableList<OptimisticBotMessage>,
        proposals: List<GoatBotProposal> = emptyList(),
    ): List<GoatBotEntry> {
        val threadSnap = scopedKey?.let { runtime.threadFlows[it]?.value }
        val hostItems = threadSnap?.itemsWithGaps()?.asReversed().orEmpty()
        val projected = ArrayList<GoatBotEntry>(hostItems.size + proposals.size + 4)
        val seenApprovalIds = HashSet<String>()
        val seenArtifactIds = HashSet<String>()
        val workResults = LiveGoatBotWorkResults(rawTid?.let(ThreadLogNotes::childReports).orEmpty()) { childId ->
            runtime.workspaceFlow.value.threads.firstOrNull { HostScopedThreadId.parse(it.id).threadId == childId }?.title
        }
        val chatEnvironmentId = scopedKey?.let { HostScopedThreadId.parse(it).environmentId }
        val asks = hostItems.mapNotNull { it.ask }
        var lastTs = 0L
        for (item in hostItems) {
            val ts = item.createdAtEpochMs ?: (lastTs + 1L)
            if (ts > lastTs) lastTs = ts
            when (item.kind) {
                ThreadMessageKind.USER -> {
                    if (ThreadRemoteReportsParser.parse(item.body) != null) continue
                    val userAtts = item.attachments.map(LiveGoatBotParityCalls::userAttachment)
                    if (item.body.isNotBlank() || userAtts.isNotEmpty()) {
                        val readAtMs = item.readAtEpochMs?.takeIf { it > 0L }
                        projected.add(
                            GoatBotEntry.User(
                                id = item.id,
                                text = item.body,
                                createdAtMillis = ts,
                                delivery = if (readAtMs != null) GoatBotDelivery.READ else GoatBotDelivery.SENT,
                                readTimeLabel = readAtMs?.let { formatBotMessageClock(it) }?.takeIf { it.isNotBlank() },
                                attachments = userAtts,
                                quote = item.quote,
                                hostMessageId = item.hostMessageId,
                            ),
                        )
                    }
                }
                ThreadMessageKind.ASSISTANT -> {
                    val result = workResults.of(item, ts)
                    if (result != null) {
                        projected.add(GoatBotEntry.WorkResult(item.id, ts, listOf(result)))
                    } else if (isForPerson(item, rawTid)) {
                        GoatBotReplyText.shown(item.body)?.let { shown ->
                            projected.add(GoatBotEntry.Bot(item.id, shown, ts, tone = GoatBotBotTone.REPLY, proactive = item.source == "proactive", hostMessageId = item.hostMessageId))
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
                ThreadMessageKind.ASK -> {
                    val ask = item.ask
                    val text = ask?.let { it.wholeText.ifBlank { it.question } }?.ifBlank { item.body } ?: item.body
                    val options = ask?.options.orEmpty()
                    val request = ask?.asRequest()
                    // The message above the form has the context already, and the words of a single question.
                    val form = request?.takeIf { it.questions.size > 1 || it.questions.first().run { options.isEmpty() || multiSelect } }?.let { asked ->
                        val only = asked.questions.singleOrNull()?.takeIf { beginsWith(text, it.question.trim()) }
                        asked.copy(context = null, questions = if (only != null) listOf(only.copy(question = "")) else asked.questions)
                    }
                    val answer = ask?.shownAnswer()
                    if (text.isNotBlank() || options.isNotEmpty()) {
                        projected.add(
                            GoatBotEntry.Bot(
                                id = item.id,
                                text = text,
                                createdAtMillis = ts,
                                tone = GoatBotBotTone.QUESTION,
                                options = options,
                                optionValues = options.indices.map { ask?.optionAt(it)?.answerValue() ?: options[it] },
                                form = form,
                                answerIndex = answer?.row,
                                askId = ask?.askId,
                                questionId = ask?.questionId,
                                answeredText = answer?.text?.takeIf { answer.row == null },
                                isOwnAnswer = answer?.isOwnWords != false,
                                closing = ask?.closing,
                                isTextCut = ask?.isTextCut == true,
                                allowsOwnAnswer = request?.questions?.first()?.allowCustomAnswer != false,
                                isAwaited = request?.responseCapability != RequestResponseCapability.NOT_RESUMABLE,
                                isRequestHere = request?.isItemOnly != true,
                                questionKey = ask?.takeIf { it.isItemOnly || it.itemOnlyId != null }?.itemId?.let { itemId -> item.runId?.let { "question:$it:$itemId" } },
                            ),
                        )
                    }
                }
                ThreadMessageKind.APPROVAL -> {
                    val approval = item.approval
                    if (approval != null && approval.isOpen && seenApprovalIds.add(approval.approvalId)) {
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
                    if (isHistoryGapId(item.id)) {
                        projected.add(GoatBotEntry.Event(item.id, item.body, ts, isNotice = true))
                        continue
                    }
                    if (item.source == "fixed" && item.stallNotice == null && item.body.isNotBlank()) {
                        // A webhook post or another line the computer wrote for the person. It exists nowhere else.
                        projected.add(GoatBotEntry.Event(item.id, item.body, ts, isNotice = true))
                        continue
                    } else if (GoatBotSessionCleared.isSessionClearedEntryId(item.id)) {
                        projected.add(
                            GoatBotEntry.Event(
                                id = item.id,
                                text = item.body.ifBlank { GoatBotSessionCleared.dividerLabel(item.id) },
                                createdAtMillis = ts,
                            ),
                        )
                        continue
                    }
                    val peer = GoatBotPeerMessages.entryOf(
                        item, ts, scopedKey, runtime.workspaceFlow.value, runtime.frames.threadsListMetadata.value, chatEnvironmentId,
                    )
                    if (peer != null) {
                        projected.add(peer)
                    } else if (item.body.isNotBlank()) {
                        val classified = ThreadInternalDeliveryClassifier.classify(item)
                        val hidden = ThreadRemoteReportsParser.parse(item.body) != null ||
                            (classified != null && classified.kind != ThreadInternalDeliveryKind.DECISION) ||
                            (item.isInternalDelivery && classified?.kind != ThreadInternalDeliveryKind.DECISION)
                        if (classified?.kind == ThreadInternalDeliveryKind.DECISION) {
                            if (!hidden) GoatBotDecisionNotes.entryOf(item.id, item.body, ts, asks)?.let(projected::add)
                        } else if (!hidden) {
                            val raw = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body)
                            if (raw.isNotBlank()) projected.add(GoatBotEntry.Event(item.id, raw, ts))
                        }
                    }
                }
                ThreadMessageKind.TOOL -> {
                    LiveGoatBotParityCalls.htmlRenderEntry(item, ts)?.let(projected::add)
                    val tool = item.toolCall
                    if (tool != null) {
                        if (tool.isSevereError) {
                            projected.add(LiveGoatBotFailures.entry(item, tool, ts))
                        } else if (tool.additions != null || tool.deletions != null || tool.commandOrPath.isNotBlank() ||
                            // Whatever runs is work, also without a path. Reasoning is not a tool (mobileBotLiveStatus.ts NON_TOOL_ITEM_TYPES).
                            (tool.status == ToolCallStatus.RUNNING && !item.isReasoning)
                        ) {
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
        val streamingDelta = scopedKey?.takeUnless { rawTid != null && BotAnsweredRuns.isLiveRunAnswered(rawTid) }
            ?.let { runtime.streamingDeltaFlows[it]?.value }
            ?.let { GoatBotReplyText.shown(it, streaming = true) }
        val waiting = scopedKey?.let { LiveGoatBotOutbox.waiting(it, threadSnap) }.orEmpty()
        LiveGoatBotOutbox.project(projected, waiting, maxOf(lastTs + 1L, runtime.clockMs()))
        reconcileOptimisticMessages(projected, optimisticMessages)
        // Last and newest, so a waiting message never takes the place of the reply that is being written.
        if (streamingDelta != null && rawTid != null) {
            projected.add(
                GoatBotEntry.Bot(
                    id = "streaming-$rawTid",
                    text = streamingDelta,
                    createdAtMillis = maxOf(projected.maxOfOrNull { it.createdAtMillis } ?: 0L, runtime.clockMs()) + 1L,
                    tone = GoatBotBotTone.REPLY,
                ),
            )
        }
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

    fun buildActiveWork(
        workTasks: List<GoatBotWorkTask>,
        workspaceThreads: List<si.goat.mobile.core.models.ThreadSummary>,
        botKey: String,
        activeRawThreadId: String?,
        effectiveEnvId: String?,
    ): List<GoatBotActiveWorkItem> = LiveGoatBotActiveWorkAndRoutines.buildActiveWork(
        workTasks, workspaceThreads, botKey, activeRawThreadId, effectiveEnvId,
    )

    fun activeWorkSignature(
        workspaceThreads: List<si.goat.mobile.core.models.ThreadSummary>,
        botKey: String,
        activeRawThreadId: String?,
        effectiveEnvId: String?,
    ): List<String> = LiveGoatBotActiveWorkAndRoutines.activeWorkSignature(
        workspaceThreads, botKey, activeRawThreadId, effectiveEnvId,
    )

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
                    // waiting_reset resumes by itself when the usage limit resets, so nobody has to answer it.
                    "waiting", "waiting_user", "needs_you", "blocked" -> GoatBotWorkSection.WAITING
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
                        state = stateStr.takeIf { it.isNotEmpty() && t.string("statusLabel") == null },
                        statusLabel = statusLabel,
                        lastActivityLabel = t.string("lastActivityLabel") ?: t.string("since").orEmpty(),
                        startedLabel = t.string("startedLabel"),
                        unread = t.optBoolean("unread", false),
                        pinned = t.optBoolean("pinned", false),
                        done = done,
                        attemptLabel = attemptLabel,
                        workKind = when (t.string("workKind")) {
                            "coding" -> GoatBotWorkKind.CODING
                            "general", "chore" -> GoatBotWorkKind.CHORE
                            else -> null
                        },
                        remoteHosts = remoteHosts,
                        threads = threads,
                        ownThread = threads.firstOrNull(),
                        activityPreview = activityPreview,
                        summary = t.string("summary"),
                        snoozed = t.optBoolean("snoozed", false) || stateStr == "snoozed",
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
                    add(GoatBotPeekActivityItem.Message(key = obj.string("key") ?: "msg-$i", text = GoatBotUserText.shown(text, isExcerpt = true)))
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

    fun parseRoutines(
        rawJson: String,
        sessionAdapter: RustWave2BotSessionAdapter = RustWave2BotSessionAdapter.create(),
        environmentId: String = "default",
    ): List<GoatBotRoutine> = LiveGoatBotActiveWorkAndRoutines.overlayRawRoutineErrors(
        rawJson,
        RustWave2BotSessionAdapter.decodeRoutinesEnvelope(sessionAdapter.ingestRoutinesJson(environmentId, rawJson)),
    )

    internal fun parseRoutineSchedule(obj: JSONObject?): GoatBotRoutineSchedule =
        RustWave2BotSessionAdapter.decodeRoutineSchedule(obj)

    fun parseProposals(rawJson: String): List<GoatBotProposal> = LiveGoatBotProactiveParsers.parseProposals(rawJson)

    fun parseProactiveResult(rawJson: String, current: GoatBotProactiveState): GoatBotProactiveState =
        LiveGoatBotProactiveParsers.parseProactiveResult(rawJson, current)

    fun parseProactiveDraftChallenge(rawJson: String): GoatBotProactiveDraftChallenge? =
        LiveGoatBotProactiveParsers.parseProactiveDraftChallenge(rawJson)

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
                            quote = opt.quote,
                            hostMessageId = opt.serverInputId ?: opt.clientRequestId,
                        ),
                    )
                }
            }
        }
    }
}
