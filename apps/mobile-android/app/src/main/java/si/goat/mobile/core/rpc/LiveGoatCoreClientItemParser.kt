package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.detail.ThreadScheduledInputs
import si.goat.mobile.features.threads.detail.ThreadItemFactsStore
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWorkflowRunUniFfi
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.RustBotChatCleanViewDecision
import si.goat.mobile.core.ffi.RustBotChatCleanViewInput
import si.goat.mobile.core.ffi.RustBotChatItemKind
import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.detail.AUTOMATION_AUTHOR_LABEL
import si.goat.mobile.features.threads.detail.FileChangeTurnItemParser
import si.goat.mobile.features.threads.detail.SCHEDULED_TASK_REVISION_PREFIX
import si.goat.mobile.features.threads.detail.StandingInstructionsParser
import si.goat.mobile.features.threads.detail.ThreadGateScriptMatcher
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.parseAutoReviewDecision
import si.goat.mobile.features.threads.detail.parseCompactionTurnItem
import si.goat.mobile.features.threads.detail.parseWireInputIntent
import si.goat.mobile.features.threads.questionDetails
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.threads.withGapsOf

/**
 * Turn-item and flat-line parsers wired to Rust R-19C (`classifyInternalDelivery`,
 * `isSuppressedAssistantMessage`, `evaluateBotChatCleanView`) with headless `uniffiStub` parity.
 */
internal object LiveGoatCoreClientItemParser {

    /** Evaluates Bot Chat D3 clean-view suppression for a parsed [ThreadFeedItem] via Rust R-19C. */
    fun evaluateBotChatCleanView(item: ThreadFeedItem, isBotChat: Boolean, senderBot: CrossThreadBot? = null): RustBotChatCleanViewDecision {
        val kind = when (item.kind) {
            ThreadMessageKind.USER -> RustBotChatItemKind.USER_MESSAGE
            ThreadMessageKind.ASSISTANT -> RustBotChatItemKind.ASSISTANT_MESSAGE
            ThreadMessageKind.TOOL -> if (item.toolCall?.itemType == "turn_memory") RustBotChatItemKind.TURN_MEMORY else RustBotChatItemKind.TOOL_CALL
            ThreadMessageKind.SYSTEM, ThreadMessageKind.DIFF, ThreadMessageKind.APPROVAL, ThreadMessageKind.ASK, ThreadMessageKind.SUBAGENT ->
                RustBotChatItemKind.SYSTEM_ROW
        }
        val scheduledTaskId = item.revision?.takeIf { it.startsWith(SCHEDULED_TASK_REVISION_PREFIX) }
            ?.removePrefix(SCHEDULED_TASK_REVISION_PREFIX)?.trim()?.ifEmpty { null }
        val isScheduledAutomation = scheduledTaskId != null ||
            (item.kind == ThreadMessageKind.USER && item.authorLabel == AUTOMATION_AUTHOR_LABEL)
        val createdBy = when {
            isScheduledAutomation -> "automation"
            item.isInternalDelivery -> "system"
            else -> "user"
        }
        return ThreadInternalDeliveryClassifier.evaluateBotChatCleanView(
            RustBotChatCleanViewInput(
                isBotChat = isBotChat,
                itemKind = kind,
                text = item.body.ifBlank { item.toolCall?.summary.orEmpty() },
                streaming = item.isStreaming,
                hasAttachments = item.attachments.isNotEmpty() || item.artifacts.isNotEmpty(),
                toolName = item.toolCall?.toolName,
                messageId = item.id,
                createdBy = createdBy,
                senderThreadId = item.deliverySenderThreadId,
                scheduledTaskId = scheduledTaskId,
                senderBotId = senderBot?.botId,
                senderBotName = senderBot?.name,
            ),
        )
    }

    fun parseCompletedTurnItem(
        item: JSONObject,
        seq: Long,
        index: Int,
        timestampLabel: String,
        runId: String?,
        tsMs: Long?,
        hostRequestIdByItemId: Map<String, String>,
        runStartMsById: Map<String, Long>,
        inputHumanByInputId: Map<String, Boolean> = emptyMap(),
        readAtMsByInputId: Map<String, Long> = emptyMap(),
    ): ThreadFeedItem? {
        val id = item.optNonNullString("id").ifBlank { if (seq > 0L) "seq-$seq" else "item-$index" }
        val bodyType = item.optNonNullString("type").lowercase()
        val durationLabel = resolveDurationLabel(item, runId, tsMs, runStartMsById)
        val itemSeq = seq.takeIf { it > 0L }
        // Without an id of its own the item only has a number, which other threads use as well.
        if (item.optNonNullString("id").isNotBlank()) ThreadItemFactsStore.record(id, item)
        val parsed = when (bodyType) {
            "user_message" -> parseUserMessageItem(item, id, timestampLabel, runId, tsMs, inputHumanByInputId, readAtMsByInputId, runStartMsById)
            "assistant_message" -> {
                val text = item.optNonNullString("text")
                val files = item.messageAttachments()
                val streaming = item.optBoolean("streaming", false)
                val phase = when (item.optNonNullString("phase").trim().lowercase()) {
                    "commentary", "partial_answer" -> ThreadFeedAnswerPhase.COMMENTARY
                    "final_answer" -> ThreadFeedAnswerPhase.FINAL_ANSWER
                    else -> null
                }
                if ((text.isBlank() && files.isEmpty()) ||
                    (!streaming && files.isEmpty() && ThreadInternalDeliveryClassifier.isSuppressedAssistantMessage(text, streaming = false))
                ) null else ThreadFeedItem(
                    attachments = files, id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant",
                    body = text, timestampLabel = timestampLabel, isStreaming = streaming,
                    runId = runId, createdAtEpochMs = tsMs, phase = phase,
                )
            }
            "proposed_plan" -> item.optNonNullString("markdown").takeIf(String::isNotBlank)?.let { md ->
                ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Plan", body = md,
                    timestampLabel = timestampLabel, isStreaming = item.optBoolean("streaming", false),
                    runId = runId, createdAtEpochMs = tsMs, revision = item.optNonNullString("planId").trim().ifEmpty { null },
                )
            }
            "secret_request", "human_handoff" ->
                ThreadRequestWireParser.parseSpecialRequestFeedItem(item, id, timestampLabel, runId, tsMs, itemSeq)
            "reasoning" -> item.optNonNullString("text").trim().takeIf(String::isNotEmpty)?.let { text ->
                ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Reasoning", body = "", timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "reasoning", commandOrPath = "",
                        summary = LiveGoatCoreClientFeedParser.thoughtLine(text).ifEmpty { "Reasoning" },
                        outputPreview = text,
                        status = if (item.optBoolean("streaming", false)) ToolCallStatus.RUNNING else ToolCallStatus.SUCCEEDED,
                        durationLabel = durationLabel, itemType = "reasoning",
                    ),
                    runId = runId, createdAtEpochMs = tsMs, isReasoning = true,
                )
            }
            "command_execution" -> Beta18TurnItemHelpers.parseCommandExecutionItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "subagent" -> parseSubagentItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "error" -> parseErrorItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "file_change" -> FileChangeTurnItemParser.parseFileChangeItem(item, id, timestampLabel, runId, tsMs)
            "dynamic_tool" -> Beta18TurnItemHelpers.parseDynamicToolItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "web_search" -> Beta18TurnItemHelpers.parseWebSearchItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "file_search" -> Beta18TurnItemHelpers.parseFileSearchItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "thread_created" -> Beta18TurnItemHelpers.parseThreadCreatedItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "checkpoint" -> Beta18TurnItemHelpers.parseCheckpointItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "todo_list" -> parseTodoListItem(item, id, itemSeq, timestampLabel, durationLabel, runId, tsMs)
            "start_hold", "held_turn" -> {
                val nativeTurnId = item.optNonNullString("nativeTurnId").trim().ifEmpty { item.optNonNullString("turnId").trim() }
                if (nativeTurnId.isEmpty()) null else ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Held turn", body = "", timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = bodyType, commandOrPath = nativeTurnId,
                        summary = item.optNonNullString("reason").trim().ifEmpty { "unowned_turn" },
                        outputPreview = "", status = ToolCallStatus.RUNNING, durationLabel = durationLabel, itemType = bodyType,
                    ),
                    runId = runId, createdAtEpochMs = tsMs, revision = "heldTurn:$nativeTurnId",
                )
            }
            "system_notice" -> item.optNonNullString("message").trim().ifEmpty { item.optNonNullString("text").trim() }
                .takeIf(String::isNotEmpty)?.let { msg ->
                    ThreadFeedItem(id = id, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = msg, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs)
                }
            "workspace_preparation" -> {
                val error = item.optNonNullString("error").trim()
                val log = item.optNonNullString("log").trim()
                val reason = item.optNonNullString("reason").trim()
                val failed = error.isNotEmpty() || item.optNonNullString("status").lowercase() in setOf("failed", "error")
                if (failed) {
                    FeedRowFactsStore.record(FeedRowFacts(id, preparation = FeedRowFactsParser.preparation(item, runId)))
                    TurnItemRichMetadataStore.recordErrorMeta(ErrorRowMeta(id, "Workspace preparation failed", error.ifEmpty { null }, log.ifEmpty { null }, timestampLabel.ifBlank { null }, false))
                }
                ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Workspace", body = "", timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "workspace_preparation", commandOrPath = reason, summary = error.ifEmpty { reason.ifEmpty { "Workspace preparation" } },
                        outputPreview = log.ifEmpty { error }, status = if (failed) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED,
                        durationLabel = durationLabel, itemType = "workspace_preparation", isSevereError = failed, errorLog = log.ifEmpty { null },
                    ),
                    runId = runId, createdAtEpochMs = tsMs,
                )
            }
            "compaction" -> parseCompactionTurnItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "handoff" -> {
                val target = item.optNonNullString("toModel").trim().ifEmpty { item.optNonNullString("toProviderInstanceId").trim().ifEmpty { "another model" } }
                val body = item.optNonNullString("summary").trim().ifEmpty {
                    if (item.optNonNullString("handoffStatus").trim().equals("failed", ignoreCase = true)) "Context handoff to $target failed"
                    else "Handed off context to $target"
                }
                ThreadFeedItem(id = id, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = body, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs)
            }
            "screen_cell" -> Beta18TurnItemHelpers.parseScreenCellItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "approval_request" -> {
                val reqKind = item.optNonNullString("requestKind").trim().lowercase()
                val reqId = hostRequestIdByItemId[id] ?: item.optNonNullString("requestId").ifBlank { id }
                val prompt = item.optNonNullString("prompt").ifBlank { item.optNonNullString("reason").ifBlank { "Approval requested" } }
                if (reqKind == "codex-hooks") {
                    ThreadFeedItem(id = reqId, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = prompt, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs)
                } else {
                    ThreadFeedItem(
                        id = reqId, kind = ThreadMessageKind.APPROVAL, authorLabel = "Approval", body = prompt, timestampLabel = timestampLabel,
                        approval = InlineApprovalPayload(
                            approvalId = reqId, title = "Approval requested", command = prompt,
                            riskLabel = item.optNonNullString("requestKind").ifBlank { "Review required" },
                            decisionState = InlineDecisionState.PENDING,
                            request = item.approvalDetails(reqId, prompt).withGapsOf(item),
                            itemId = id, isItemOnly = id !in hostRequestIdByItemId,
                        ),
                        runId = runId, createdAtEpochMs = tsMs,
                    )
                }
            }
            "user_input_request" -> {
                val reqId = hostRequestIdByItemId[id] ?: item.optNonNullString("requestId").ifBlank { id }
                val q0 = item.optJSONArray("questions")?.optJSONObject(0)
                val question = q0?.optNonNullString("question")?.ifBlank { "Input requested" } ?: "Input requested"
                ThreadFeedItem(
                    id = reqId, kind = ThreadMessageKind.ASK, authorLabel = "Question", body = question, timestampLabel = timestampLabel,
                    ask = InlineAskPayload(
                        askId = reqId, question = question, options = extractAskOptions(q0?.optJSONArray("options")),
                        selectedAnswer = null, questionId = q0?.optNonNullString("id")?.trim()?.ifEmpty { null } ?: reqId,
                        allowCustomAnswer = q0?.optBoolean("allowCustomAnswer", true) ?: true,
                        dismissible = item.optBoolean("dismissible", false),
                        questions = item.questionDetails(), capability = item.responseCapability(), itemId = id,
                        isItemOnly = id !in hostRequestIdByItemId, isSummaryOnly = q0?.optNonNullString("id").isNullOrBlank(),
                    ),
                    runId = runId, createdAtEpochMs = tsMs,
                )
            }
            else -> null
        }
        parseAutoReviewDecision(item)?.let { decision ->
            FeedRowFactsStore.recordAutoReview(id, decision)
        }
        val interrupted = item.optNonNullString("status").trim().lowercase() in setOf("interrupted", "cancelled")
        return parsed?.copy(seq = itemSeq, wasInterrupted = interrupted, hostMessageId = if (parsed.isMessage) item.hostId("messageId", "id") else null)
    }

    private fun parseUserMessageItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        runId: String?,
        tsMs: Long?,
        inputHumanByInputId: Map<String, Boolean>,
        readAtMsByInputId: Map<String, Long>,
        runStartMsById: Map<String, Long>,
    ): ThreadFeedItem? {
        val msgId = item.optNonNullString("messageId").trim().ifEmpty { id }
        val text = QuotedReplies.withoutPromptBlock(item.optNonNullString("text"))
        val files = item.messageAttachments()
        val attribution = ThreadRequestWireParser.resolveUserAttribution(item, msgId, text)
        val isStandingInstructionsLaunch = StandingInstructionsParser.split(text).block != null &&
            item.optNonNullString("senderThreadId").trim().isEmpty() &&
            ThreadRemoteReportsParser.parse(text) == null
        val isHuman = isHumanUserMessageItem(item, msgId, id, inputHumanByInputId) || isStandingInstructionsLaunch
        return when {
            attribution.isAutomation && !ThreadGateScriptMatcher.matches(text) && !isStandingInstructionsLaunch -> ThreadFeedItem(
                attachments = files, id = msgId, kind = ThreadMessageKind.USER, authorLabel = AUTOMATION_AUTHOR_LABEL,
                body = attribution.displayText, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                readAtEpochMs = resolveUserReadAtMs(item, msgId, id, runId, readAtMsByInputId, runStartMsById),
                deliverySenderLabel = attribution.taskTitle,
                revision = attribution.scheduledTaskId?.let { "$SCHEDULED_TASK_REVISION_PREFIX$it" },
            )
            !isHuman -> {
                val senderThr = item.optNonNullString("senderThreadId").trim()
                val cb = item.optNonNullString("createdBy").trim().lowercase()
                val cs = item.optNonNullString("creationSource").trim().lowercase()
                val rustClassified = DirectWave19RoutingAndDeliveryUniFfi.classifyInternalDelivery(
                    RustInternalDeliveryInput(
                        text = text, messageId = msgId, createdBy = cb.ifEmpty { null },
                        senderThreadId = senderThr.ifEmpty { null }, creationSource = cs.ifEmpty { null },
                    ),
                )
                val isDeliveryCard = !text.trimStart().startsWith("<goat_skill") &&
                    (text.isNotBlank() || files.isNotEmpty()) && (
                        rustClassified != null || senderThr.isNotEmpty() || attribution.isAgent ||
                            cb == "agent" || cb == "system" || cs == "mcp" ||
                            ThreadRemoteReportsParser.parse(text) != null ||
                            ThreadInternalDeliveryClassifier.classify(text, isSystemRole = true) != null
                        )
                if (!isDeliveryCard) null else ThreadFeedItem(
                    attachments = files, id = msgId, kind = ThreadMessageKind.SYSTEM, authorLabel = "System",
                    body = text, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                    isInternalDelivery = true,
                    deliverySenderLabel = rustClassified?.senderLabel
                        ?: senderThr.takeIf(String::isNotEmpty)?.let(ThreadRemoteReportsParser::shortThreadIdLabel)
                        ?: attribution.agentSenderLabel,
                    deliverySenderThreadId = rustClassified?.senderThreadId ?: senderThr.takeIf(String::isNotEmpty),
                    recordedSenderThreadId = senderThr.takeIf(String::isNotEmpty),
                )
            }
            text.isBlank() && files.isEmpty() -> null
            else -> ThreadFeedItem(
                attachments = files, id = msgId, kind = ThreadMessageKind.USER, authorLabel = "You",
                body = text, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                readAtEpochMs = resolveUserReadAtMs(item, msgId, id, runId, readAtMsByInputId, runStartMsById),
                intent = parseWireInputIntent(item.optNonNullString("inputIntent")),
            ).withQuote(QuotedReplies.of(item) ?: LoggedQuotes.of(msgId) ?: LoggedQuotes.of(id))
        }
    }

    private val ThreadFeedItem.isMessage: Boolean get() = kind == ThreadMessageKind.USER || kind == ThreadMessageKind.ASSISTANT

    /** The first of [keys] the line has. An id this phone makes up for a row is not one the computer knows. */
    private fun JSONObject.hostId(vararg keys: String): String? = keys.firstNotNullOfOrNull { optNonNullString(it).trim().ifEmpty { null } }

    private fun parseTodoListItem(
        item: JSONObject,
        id: String,
        seq: Long?,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val steps = FeedRowFactsParser.planSteps(item.optJSONArray("steps"))
        val explanation = item.optNonNullString("explanation").trim().ifEmpty { null }
        FeedRowFactsStore.recordPlanSteps(id, steps = steps, explanation = explanation, seq = seq)
        return ThreadFeedItem(
            id = id,
            revision = item.optNonNullString("revision").takeIf(String::isNotEmpty),
            kind = ThreadMessageKind.TOOL,
            authorLabel = "todo_list",
            body = "",
            timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "todo_list",
                commandOrPath = item.optNonNullString("pattern"),
                summary = explanation ?: "Updated plan",
                // The steps as text, for the clipboard. The row draws them with their state.
                outputPreview = steps.joinToString("\n") { "${if (it.status == FeedPlanStepStatus.COMPLETED) "[x]" else "[ ]"} ${it.text}" },
                status = when (item.optNonNullString("status").lowercase()) {
                    "running", "pending" -> ToolCallStatus.RUNNING
                    "failed", "error" -> ToolCallStatus.FAILED
                    else -> ToolCallStatus.SUCCEEDED
                },
                durationLabel = durationLabel,
                itemType = "todo_list",
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
        )
    }

    private fun parseSubagentItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val subagentId = item.optNonNullString("subagentId").ifBlank { id }
        val title = item.optNonNullString("title").trim()
            .ifEmpty { item.optNonNullString("prompt").trim().lineSequence().firstOrNull().orEmpty().take(80) }
            .ifEmpty { "Subagent" }
        val status = when (item.optNonNullString("status").lowercase()) {
            "pending" -> SubagentRunStatus.PENDING
            "running", "in_progress", "working" -> SubagentRunStatus.RUNNING
            "waiting" -> SubagentRunStatus.WAITING
            "idle" -> SubagentRunStatus.IDLE
            "failed", "error" -> SubagentRunStatus.FAILED
            "cancelled", "canceled" -> SubagentRunStatus.CANCELLED
            "interrupted" -> SubagentRunStatus.INTERRUPTED
            else -> SubagentRunStatus.COMPLETED
        }
        val startedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(item.optNonNullString("startedAt"))
            ?: item.optLong("startedAtMs", 0L).takeIf { it > 0L }
        val completedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(item.optNonNullString("completedAt"))
            ?: item.optLong("completedAtMs", 0L).takeIf { it > 0L }
        val computedDuration = when {
            startedMs != null && completedMs != null && completedMs > startedMs -> LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(completedMs - startedMs)
            durationLabel.isNotEmpty() -> durationLabel
            else -> ""
        }
        val remoteObj = item.optJSONObject("remote")
        FeedRowFactsStore.recordSubagent(subagentId, FeedSubagentFacts(
            id, runId, item.optNonNullString("prompt").trim(), item.optNonNullString("result").trim(),
        ))
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.SUBAGENT, authorLabel = title, body = "", timestampLabel = timestampLabel,
            subagent = SubagentCallPayload(
                subagentId = subagentId, title = title, status = status,
                providerId = item.optNonNullString("driver").ifBlank { item.optNonNullString("providerInstanceId").ifBlank { null } },
                modelLabel = item.optNonNullString("model").ifBlank { item.optJSONObject("modelSelection")?.optNonNullString("model").orEmpty().ifBlank { null } },
                detail = item.optNonNullString("result").trim().ifEmpty { item.optNonNullString("progress").trim() }.ifEmpty { null },
                durationLabel = computedDuration, startedAtEpochMs = startedMs, completedAtEpochMs = completedMs,
                childThreadId = item.optNonNullString("childThreadId").trim().ifEmpty { null } ?: remoteObj?.optNonNullString("threadId")?.trim()?.ifEmpty { null },
                isProviderNative = item.optNonNullString("origin").trim().equals("provider_native", ignoreCase = true),
                remoteHost = remoteObj?.optNonNullString("host")?.trim()?.ifEmpty { null },
                workflow = item.optJSONObject("workflow")?.optNonNullString("name")?.trim()?.ifEmpty { null },
                workflowRun = item.optJSONObject("workflow")?.let { DirectWorkflowRunUniFfi.itemView(item.toString()) },
            ),
            runId = runId, createdAtEpochMs = tsMs,
        )
    }

    private fun parseErrorItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem? {
        val failure = item.optJSONObject("failure")
        val failureClass = failure?.optNonNullString("class").orEmpty().lowercase().ifEmpty { item.optNonNullString("errorClass").trim().lowercase() }
        val message = failure?.optNonNullString("message").orEmpty().trim().ifEmpty { item.optNonNullString("message").trim() }.ifEmpty { item.optNonNullString("text").trim() }
        val log = failure?.optNonNullString("log").orEmpty().trim().ifEmpty { null }
        val resetAt = item.optNonNullString("resetAt").trim().ifEmpty { failure?.optNonNullString("resetAt")?.trim().orEmpty() }.ifEmpty { null }
        val errorCode = item.optNonNullString("errorCode").trim().ifEmpty { failure?.optNonNullString("code")?.trim().orEmpty() }.ifEmpty { null }
        val isUsageLimit = failureClass == "usage_limit" || errorCode == "chatgpt_usage_limit" || errorCode == "chatgpt_workspace_usage_limit"
        val isFailed = item.optNonNullString("status").lowercase() in setOf("", "failed", "error")
        if (message.isEmpty() && log == null && !isUsageLimit) return null
        val retry = ProviderRetryWording.of(item, message, isUsageLimit)
        val summary = retry?.label ?: if (isUsageLimit) "Usage limit reached." else message.lineSequence().firstOrNull().orEmpty().ifEmpty { "Error" }
        FeedRowFactsStore.record(FeedRowFacts(id, isRetrying = retry?.isRunning == true))
        val detailMessage = when {
            retry != null -> retry.detail.ifEmpty { null }
            isUsageLimit -> message.takeIf { it.isNotEmpty() && it != summary }
            message.isNotEmpty() && message != summary -> message.lineSequence().drop(1).joinToString("\n").trim().ifEmpty { null }
            else -> null
        }
        TurnItemRichMetadataStore.recordErrorMeta(ErrorRowMeta(id, summary, detailMessage, log, timestampLabel.takeIf(String::isNotBlank), isUsageLimit))
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Error", body = "", timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "error", commandOrPath = "", summary = summary, outputPreview = retry?.detail ?: message,
                status = if (isFailed || retry == null) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED, durationLabel = durationLabel, itemType = "error",
                isSevereError = isFailed, isUsageLimit = isUsageLimit, errorLog = log,
            ),
            runId = runId, createdAtEpochMs = tsMs,
            revision = if (isUsageLimit) ThreadRequestWireParser.encodeUsageLimitRevision(resetAt, errorCode) else null,
        )
    }

    fun parseFlatFeedItem(
        obj: JSONObject,
        index: Int,
        timestampLabel: String,
        runId: String?,
        tsMs: Long?,
        readAtMsByInputId: Map<String, Long> = emptyMap(),
    ): ThreadFeedItem? {
        val seq = obj.optLong("seq", 0L)
        val itemSeq = seq.takeIf { it > 0L }
        val id = obj.optNonNullString("id").ifBlank {
            obj.optNonNullString("itemId").ifBlank {
                obj.optNonNullString("inputId").ifBlank {
                    obj.optNonNullString("requestId").ifBlank { if (seq > 0L) "seq-$seq" else "item-$index" }
                }
            }
        }
        val explicitRole = obj.optNonNullString("role").trim().lowercase()
        val rawType = obj.optNonNullString("type").trim().lowercase()
        ThreadRequestWireParser.parseSpecialRequestFeedItem(obj, id, timestampLabel, runId, tsMs, itemSeq)?.let { return it }
        ThreadWakeTrigger.feedItem(obj, id, timestampLabel, runId, tsMs, itemSeq)?.let { return it }
        val rawKind = (rawType.ifBlank { obj.optNonNullString("kind") }).ifBlank { explicitRole.ifBlank { "assistant" } }.lowercase()
        val rawBodyCheck = obj.optNonNullString("text")
        val flatAttribution = if (rawType == "input.accepted" || explicitRole == "user" || rawKind.contains("user")) {
            ThreadRequestWireParser.resolveUserAttribution(obj, id, rawBodyCheck)
        } else null
        if (flatAttribution?.isAutomation == true && !ThreadGateScriptMatcher.matches(rawBodyCheck)) {
            val inputId = obj.optNonNullString("inputId").trim().ifEmpty { id }
            return ThreadFeedItem(
                id = id, kind = ThreadMessageKind.USER, authorLabel = AUTOMATION_AUTHOR_LABEL,
                body = flatAttribution.displayText, timestampLabel = timestampLabel,
                attachments = obj.messageAttachments(), runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                readAtEpochMs = resolveUserReadAtMs(obj, inputId, id, runId, readAtMsByInputId, emptyMap()),
                deliverySenderLabel = flatAttribution.taskTitle,
                revision = flatAttribution.scheduledTaskId?.let { "$SCHEDULED_TASK_REVISION_PREFIX$it" },
            )
        }
        val nonHumanInput = rawType == "input.accepted" && !isHumanInputAccepted(obj)
        val flatSenderThr = obj.optNonNullString("senderThreadId").trim()
        if (nonHumanInput) {
            val cb = obj.optNonNullString("createdBy").trim().lowercase()
            val cs = obj.optNonNullString("creationSource").trim().lowercase()
            val isDelivery = !rawBodyCheck.trimStart().startsWith("<goat_skill") && rawBodyCheck.isNotBlank() && (
                flatSenderThr.isNotEmpty() || flatAttribution?.isAgent == true || cb == "agent" || cb == "system" || cs == "mcp" ||
                    ThreadRemoteReportsParser.parse(rawBodyCheck) != null ||
                    ThreadInternalDeliveryClassifier.classify(rawBodyCheck, isSystemRole = true) != null
                )
            if (!isDelivery) return if (ThreadScheduledInputs.isScheduled(obj)) scheduledPrompt(obj, id, timestampLabel, runId, tsMs, itemSeq, readAtMsByInputId) else null
        }
        val kind = when {
            nonHumanInput -> ThreadMessageKind.SYSTEM
            explicitRole == "assistant" || explicitRole == "model" || explicitRole == "plan" -> ThreadMessageKind.ASSISTANT
            explicitRole == "system" -> ThreadMessageKind.SYSTEM
            explicitRole == "tool" -> ThreadMessageKind.TOOL
            explicitRole == "user" -> ThreadMessageKind.USER
            rawKind.contains("assistant") -> ThreadMessageKind.ASSISTANT
            rawKind.contains("approval") || rawKind.contains("permission") || rawKind == "request.opened" -> ThreadMessageKind.APPROVAL
            rawKind.contains("ask") || rawKind.contains("question") || rawKind == "user_input_request" -> ThreadMessageKind.ASK
            rawKind.contains("tool") -> ThreadMessageKind.TOOL
            rawKind.contains("diff") -> ThreadMessageKind.DIFF
            rawKind.contains("system") -> ThreadMessageKind.SYSTEM
            rawKind.contains("input") || rawKind.contains("user") -> ThreadMessageKind.USER
            else -> ThreadMessageKind.ASSISTANT
        }
        val author = obj.optNonNullString("author").ifBlank {
            when (kind) {
                ThreadMessageKind.USER -> "You"
                ThreadMessageKind.SYSTEM -> "System"
                ThreadMessageKind.TOOL -> obj.optNonNullString("toolName").ifBlank { "Tool" }
                else -> obj.optNonNullString("model").ifBlank { "Assistant" }
            }
        }
        val body = obj.optNonNullString("text").ifBlank {
            obj.optNonNullString("body").ifBlank { obj.optNonNullString("content").ifBlank { obj.optNonNullString("summary") } }
        }
        val files = obj.messageAttachments()
        if (body.isBlank() && !(kind == ThreadMessageKind.USER && files.isNotEmpty()) &&
            kind != ThreadMessageKind.TOOL && kind != ThreadMessageKind.APPROVAL && kind != ThreadMessageKind.ASK
        ) return null
        val toolCall = if (kind == ThreadMessageKind.TOOL) {
            val statusStr = obj.optNonNullString("status").ifBlank { "succeeded" }.lowercase()
            ToolCallPayload(
                toolName = obj.optNonNullString("toolName").ifBlank { "tool" },
                commandOrPath = obj.optNonNullString("command").ifBlank { obj.optNonNullString("path") },
                summary = obj.optNonNullString("summary").ifBlank { body },
                outputPreview = obj.optNonNullString("output"),
                status = when (statusStr) {
                    "running", "in_progress" -> ToolCallStatus.RUNNING
                    "failed", "error" -> ToolCallStatus.FAILED
                    else -> ToolCallStatus.SUCCEEDED
                },
                durationLabel = obj.optNonNullString("durationLabel"),
            )
        } else null
        val approval = if (kind == ThreadMessageKind.APPROVAL) {
            val decision = when (obj.optNonNullString("outcome").ifBlank { obj.optNonNullString("decision") }.lowercase()) {
                "accept", "approve", "approved" -> InlineDecisionState.APPROVED
                "decline", "deny", "denied", "reject" -> InlineDecisionState.DENIED
                else -> InlineDecisionState.PENDING
            }
            InlineApprovalPayload(
                approvalId = obj.optNonNullString("requestId").ifBlank { id },
                title = obj.optNonNullString("title").ifBlank { "Approval requested" },
                command = obj.optNonNullString("command").ifBlank { body },
                riskLabel = obj.optNonNullString("risk").ifBlank { "Review required" },
                decisionState = decision,
            )
        } else null
        val ask = if (kind == ThreadMessageKind.ASK) {
            val reqId = obj.optNonNullString("requestId").ifBlank { id }
            InlineAskPayload(
                askId = reqId, question = obj.optNonNullString("question").ifBlank { body },
                options = LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("options")),
                selectedAnswer = obj.optNonNullString("answer").ifBlank { null },
                questionId = obj.optNonNullString("questionId").ifBlank { reqId }, isSummaryOnly = obj.optNonNullString("questionId").isBlank(),
                allowCustomAnswer = obj.optBoolean("allowCustomAnswer", true),
                dismissible = obj.optBoolean("dismissible", false),
            )
        } else null
        val readAt = if (kind == ThreadMessageKind.USER) {
            resolveUserReadAtMs(obj, obj.optNonNullString("inputId").trim().ifEmpty { id }, id, runId, readAtMsByInputId, emptyMap())
        } else null
        return ThreadFeedItem(
            id = id, kind = kind, authorLabel = author, body = body, timestampLabel = timestampLabel,
            isStreaming = obj.optBoolean("isStreaming", false), toolCall = toolCall, approval = approval,
            ask = ask, attachments = files, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
            readAtEpochMs = readAt, isInternalDelivery = nonHumanInput,
            deliverySenderLabel = flatSenderThr.takeIf { nonHumanInput && it.isNotEmpty() }?.let(ThreadRemoteReportsParser::shortThreadIdLabel)
                ?: if (nonHumanInput) flatAttribution?.agentSenderLabel else null,
            deliverySenderThreadId = flatSenderThr.takeIf { nonHumanInput && it.isNotEmpty() },
            recordedSenderThreadId = flatSenderThr.takeIf { nonHumanInput && it.isNotEmpty() },
        ).let { row ->
            val named = if (row.isMessage) row.copy(hostMessageId = obj.hostId("inputId", "messageId", "id", "itemId")) else row
            if (kind == ThreadMessageKind.USER) named.withQuote(QuotedReplies.of(obj)) else named
        }
    }

    fun extractAskOptions(arr: JSONArray?): List<String> =
        if (arr == null) emptyList() else buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i)
                val label = o?.optNonNullString("label")?.trim()
                    ?.ifEmpty { o.optNonNullString("value").trim() }
                    ?.ifEmpty { o.optNonNullString("id").trim() }
                    ?: arr.optString(i, "").trim()
                if (label.isNotEmpty()) add(label)
            }
        }

    /** The computer logs what a schedule sends as its own input and names no task, only the firing. */
    private fun scheduledPrompt(
        obj: JSONObject, id: String, timestampLabel: String, runId: String?, tsMs: Long?, itemSeq: Long?, readAtMsByInputId: Map<String, Long>,
    ): ThreadFeedItem? {
        val text = obj.optNonNullString("text").trim()
        val files = obj.messageAttachments()
        if (text.isEmpty() && files.isEmpty()) return null
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.USER, authorLabel = AUTOMATION_AUTHOR_LABEL, body = text, timestampLabel = timestampLabel,
            attachments = files, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
            readAtEpochMs = resolveUserReadAtMs(obj, id, id, runId, readAtMsByInputId, emptyMap()),
        )
    }

    private fun resolveDurationLabel(item: JSONObject, runId: String?, tsMs: Long?, runStartMsById: Map<String, Long>): String {
        val explicitMs = item.optLong("durationMs", -1L)
        val deltaMs = when {
            explicitMs >= 0L -> explicitMs
            runId != null && tsMs != null && runStartMsById.containsKey(runId) -> (tsMs - runStartMsById[runId]!!).takeIf { it > 0L }
            else -> null
        } ?: return ""
        return LiveGoatCoreClientFeedParser.formatDurationMs(deltaMs)
    }

    private fun resolveUserReadAtMs(
        obj: JSONObject, msgId: String, id: String, runId: String?, readAtMsByInputId: Map<String, Long>, runStartMsById: Map<String, Long>,
    ): Long? {
        LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("readAt"))?.takeIf { it > 0L }?.let { return it }
        obj.optLong("readAtMs", 0L).takeIf { it > 0L }?.let { return it }
        readAtMsByInputId[msgId]?.takeIf { it > 0L }?.let { return it }
        readAtMsByInputId[id]?.takeIf { it > 0L }?.let { return it }
        if (obj.optNonNullString("status").trim().lowercase() in setOf("pending", "queued") ||
            obj.optNonNullString("inputIntent").trim().lowercase() == "queued_turn"
        ) return null
        return runId?.let { runStartMsById[it] }?.takeIf { it > 0L }
    }

    private fun isHumanTurnPayload(obj: JSONObject, checkLegacyFields: Boolean, inheritedHuman: Boolean? = null): Boolean {
        val text = obj.optNonNullString("text").trimStart()
        if (obj.optNonNullString("senderThreadId").trim().isNotEmpty()) return false
        val report = text.startsWith("<remote_reports>")
        if (report && obj.optJSONArray("attachments").let { it == null || it.length() == 0 }) return false
        val createdBy = obj.optNonNullString("createdBy").trim().lowercase()
        val inputAttr = obj.optNonNullString("inputAttribution").trim().lowercase()
        val creationSource = obj.optNonNullString("creationSource").trim().lowercase()
        if (createdBy.isNotEmpty() && createdBy !in HUMAN_CREATORS) return false
        if (inputAttr.isNotEmpty() && inputAttr !in HUMAN_CREATORS) return false
        if (creationSource.isNotEmpty()) {
            if (creationSource in NON_HUMAN_CREATION_SOURCES || (creationSource !in HUMAN_CREATION_SOURCES && creationSource !in HUMAN_INPUT_FROM_KINDS)) return false
            if (!checkLegacyFields && creationSource == "provider") {
                if (report) return inheritedHuman == true
                if (text.startsWith("<goat_skill") || ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)) return false
            }
        }
        if (checkLegacyFields) {
            val fromKind = obj.optJSONObject("from")?.optNonNullString("kind")?.trim()?.lowercase().orEmpty()
            // A queued input of the fold names its sender in `source.kind` (log.rs QueuedInput); older lines wrote a plain word.
            val legacySource = (obj.optJSONObject("source")?.optNonNullString("kind") ?: obj.optNonNullString("source")).trim().lowercase()
            if (fromKind.isNotEmpty() && fromKind !in HUMAN_INPUT_FROM_KINDS) return false
            if (legacySource.isNotEmpty() && legacySource !in HUMAN_INPUT_FROM_KINDS && legacySource !in HUMAN_CREATION_SOURCES) return false
            if (report && (fromKind in HUMAN_INPUT_FROM_KINDS || legacySource in HUMAN_INPUT_FROM_KINDS)) return true
        } else if (inheritedHuman == false) return false
        // The host logs origin.report as a child input. A person can paste the same frame with their own files.
        if (report) return inheritedHuman == true || (createdBy == "user" && (creationSource == "mobile" || creationSource == "web"))
        if (createdBy == "user" && creationSource != "provider") return true
        return !ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)
    }

    fun isHumanInputAccepted(obj: JSONObject): Boolean = isHumanTurnPayload(obj, checkLegacyFields = true)

    fun isHumanUserMessageItem(item: JSONObject, msgId: String, id: String, inputHumanByInputId: Map<String, Boolean>): Boolean =
        isHumanTurnPayload(item, checkLegacyFields = false, inheritedHuman = inputHumanByInputId[msgId] ?: inputHumanByInputId[id])

    private val HUMAN_CREATORS = setOf("user", "person", "human")
    private val HUMAN_INPUT_FROM_KINDS = setOf("user", "person", "human", "slack", "discord", "telegram", "sidecar")
    private val HUMAN_CREATION_SOURCES = setOf("web", "mobile", "server", "provider")
    private val NON_HUMAN_CREATION_SOURCES = setOf("mcp", "system", "routine", "cron", "watchdog", "child", "agent")
}

private fun JSONObject.messageAttachments(): List<ComposerAttachment> =
    ThreadRequestWireParser.parseMessageAttachments(this)
