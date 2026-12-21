package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.AttachmentKind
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
import si.goat.mobile.features.threads.detail.AUTOMATION_AUTHOR_LABEL
import si.goat.mobile.features.threads.detail.FileChangeTurnItemParser
import si.goat.mobile.features.threads.detail.SCHEDULED_TASK_REVISION_PREFIX
import si.goat.mobile.features.threads.detail.StandingInstructionsParser
import si.goat.mobile.features.threads.detail.ThreadGateScriptMatcher
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.threads.detail.ThreadRequestWireParser
import si.goat.mobile.features.threads.detail.parseTurnThreadCardTargets
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.matchesInlineApp
import si.goat.mobile.features.threads.questionDetails
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.threads.toolResult
import si.goat.mobile.features.threads.turnArtifact

/**
 * Turn-item and flat-line parsers extracted from [LiveGoatCoreClientFeedParser] to keep every
 * Kotlin file well under 600 lines while preserving `N13-303` (`runId`, raw epoch timestamps,
 * `reasoning`, and non-shell tool items) and `N13-205` (`dismissible` on asks).
 */
internal object LiveGoatCoreClientItemParser {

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
        val parsed = when (bodyType) {
            "user_message" -> {
                val msgId = item.optNonNullString("messageId").trim().ifEmpty { id }
                val text = item.optNonNullString("text")
                val files = item.messageAttachments()
                val attribution = ThreadRequestWireParser.resolveUserAttribution(item, msgId, text)
                val isStandingInstructionsLaunch = StandingInstructionsParser.split(text).block != null &&
                    item.optNonNullString("senderThreadId").trim().isEmpty() &&
                    ThreadRemoteReportsParser.parse(text) == null
                val isHuman = isHumanUserMessageItem(item, msgId, id, inputHumanByInputId) || isStandingInstructionsLaunch
                if (attribution.isAutomation && !ThreadGateScriptMatcher.matches(text) && !isStandingInstructionsLaunch) {
                    val readAt = resolveUserReadAtMs(item, msgId, id, runId, readAtMsByInputId, runStartMsById)
                    ThreadFeedItem(
                        attachments = files, id = msgId, kind = ThreadMessageKind.USER,
                        authorLabel = AUTOMATION_AUTHOR_LABEL, body = attribution.displayText,
                        timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                        readAtEpochMs = readAt, deliverySenderLabel = attribution.taskTitle,
                        revision = attribution.scheduledTaskId?.let { "$SCHEDULED_TASK_REVISION_PREFIX$it" },
                    )
                } else if (!isHuman) {
                    val trimmed = text.trimStart()
                    val senderThr = item.optNonNullString("senderThreadId").trim()
                    val createdBy = item.optNonNullString("createdBy").trim().lowercase()
                    val creationSource = item.optNonNullString("creationSource").trim().lowercase()
                    val isDeliveryCard = !trimmed.startsWith("<goat_skill") &&
                        (text.isNotBlank() || files.isNotEmpty()) && (
                            senderThr.isNotEmpty() || attribution.isAgent ||
                                createdBy == "agent" || createdBy == "system" || creationSource == "mcp" ||
                                ThreadRemoteReportsParser.parse(text) != null ||
                                ThreadInternalDeliveryClassifier.classify(text, isSystemRole = true) != null
                            )
                    if (!isDeliveryCard) return null
                    ThreadFeedItem(
                        attachments = files, id = msgId, kind = ThreadMessageKind.SYSTEM, authorLabel = "System",
                        body = text, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                        isInternalDelivery = true,
                        deliverySenderLabel = senderThr.takeIf { it.isNotEmpty() }
                            ?.let(ThreadRemoteReportsParser::shortThreadIdLabel) ?: attribution.agentSenderLabel,
                        deliverySenderThreadId = senderThr.takeIf { it.isNotEmpty() },
                    )
                } else if (text.isBlank() && files.isEmpty()) {
                    null
                } else {
                    val readAt = resolveUserReadAtMs(item, msgId, id, runId, readAtMsByInputId, runStartMsById)
                    ThreadFeedItem(
                        attachments = files, id = msgId, kind = ThreadMessageKind.USER, authorLabel = "You",
                        body = text, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs,
                        readAtEpochMs = readAt,
                    )
                }
            }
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
                    (!streaming && files.isEmpty() && Beta18NoReplySuppression.isSuppressedSettledAssistant(text))
                ) null else ThreadFeedItem(
                    attachments = files, id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant",
                    body = text, timestampLabel = timestampLabel, isStreaming = streaming,
                    runId = runId, createdAtEpochMs = tsMs, phase = phase,
                )
            }
            "proposed_plan" -> {
                val md = item.optNonNullString("markdown")
                if (md.isBlank()) null else ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Plan",
                    body = md, timestampLabel = timestampLabel, isStreaming = item.optBoolean("streaming", false),
                    runId = runId, createdAtEpochMs = tsMs,
                    revision = item.optNonNullString("planId").trim().ifEmpty { null },
                )
            }
            "secret_request", "human_handoff" ->
                ThreadRequestWireParser.parseSpecialRequestFeedItem(item, id, timestampLabel, runId, tsMs, itemSeq)
            "reasoning" -> {
                val text = item.optNonNullString("text").trim()
                if (text.isEmpty()) null else ThreadFeedItem(
                    id = id,
                    kind = ThreadMessageKind.TOOL,
                    authorLabel = "Reasoning",
                    body = "",
                    timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "reasoning",
                        commandOrPath = "",
                        summary = LiveGoatCoreClientFeedParser.plainLine(text).take(120).ifEmpty { "Reasoning" },
                        outputPreview = text,
                        status = if (item.optBoolean("streaming", false)) ToolCallStatus.RUNNING else ToolCallStatus.SUCCEEDED,
                        durationLabel = durationLabel,
                        itemType = "reasoning",
                    ),
                    runId = runId,
                    createdAtEpochMs = tsMs,
                    isReasoning = true,
                )
            }
            "command_execution" -> Beta18TurnItemHelpers.parseCommandExecutionItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "subagent" -> parseSubagentItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "error" -> parseErrorItem(item, id, timestampLabel, durationLabel, runId, tsMs)
            "file_change" -> FileChangeTurnItemParser.parseFileChangeItem(
                item = item, id = id, timestampLabel = timestampLabel, runId = runId, tsMs = tsMs,
            )
            "dynamic_tool" -> Beta18TurnItemHelpers.parseDynamicToolItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "web_search" -> Beta18TurnItemHelpers.parseWebSearchItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "file_search" -> Beta18TurnItemHelpers.parseFileSearchItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "thread_created" -> Beta18TurnItemHelpers.parseThreadCreatedItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "checkpoint" -> Beta18TurnItemHelpers.parseCheckpointItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "todo_list" -> {
                parseOtherToolItem(item, bodyType, id, timestampLabel, durationLabel, runId, tsMs)
            }
            "start_hold", "held_turn" -> {
                val nativeTurnId = item.optNonNullString("nativeTurnId").trim()
                    .ifEmpty { item.optNonNullString("turnId").trim() }
                if (nativeTurnId.isEmpty()) null else ThreadFeedItem(
                    id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Held turn", body = "",
                    timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = bodyType, commandOrPath = nativeTurnId,
                        summary = item.optNonNullString("reason").trim().ifEmpty { "unowned_turn" },
                        outputPreview = "", status = ToolCallStatus.RUNNING, durationLabel = durationLabel, itemType = bodyType,
                    ),
                    runId = runId, createdAtEpochMs = tsMs, revision = "heldTurn:$nativeTurnId",
                )
            }
            "system_notice" -> {
                val msg = item.optNonNullString("message").trim()
                    .ifEmpty { item.optNonNullString("text").trim() }
                if (msg.isEmpty()) null else ThreadFeedItem(
                    id = id,
                    kind = ThreadMessageKind.SYSTEM,
                    authorLabel = "System",
                    body = msg,
                    timestampLabel = timestampLabel,
                    runId = runId,
                    createdAtEpochMs = tsMs,
                )
            }
            "workspace_preparation" -> {
                val error = item.optNonNullString("error").trim()
                val log = item.optNonNullString("log").trim()
                val reason = item.optNonNullString("reason").trim()
                val failed = error.isNotEmpty() || item.optNonNullString("status").lowercase() in setOf("failed", "error")
                val summary = error.ifEmpty { reason.ifEmpty { "Workspace preparation" } }
                ThreadFeedItem(
                    id = id,
                    kind = ThreadMessageKind.TOOL,
                    authorLabel = "Workspace",
                    body = "",
                    timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "workspace_preparation",
                        commandOrPath = reason,
                        summary = summary,
                        outputPreview = log.ifEmpty { error },
                        status = if (failed) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED,
                        durationLabel = durationLabel,
                        itemType = "workspace_preparation",
                        isSevereError = failed,
                        errorLog = log.ifEmpty { null },
                    ),
                    runId = runId,
                    createdAtEpochMs = tsMs,
                )
            }
            "compaction" -> {
                val beforeTokens = item.optLong("beforeTokenCount", -1L)
                val afterTokens = item.optLong("afterTokenCount", -1L)
                val body = item.optNonNullString("summary").trim().ifEmpty {
                    if (beforeTokens > 0L && afterTokens >= 0L) "Conversation compacted ($beforeTokens -> $afterTokens tokens)"
                    else "Conversation compacted"
                }
                ThreadFeedItem(id = id, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = body, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs)
            }
            "handoff" -> {
                val target = item.optNonNullString("toModel").trim().ifEmpty { item.optNonNullString("toProviderInstanceId").trim().ifEmpty { "another model" } }
                val body = item.optNonNullString("summary").trim().ifEmpty {
                    if (item.optNonNullString("handoffStatus").trim().equals("failed", ignoreCase = true)) "Context handoff to $target failed"
                    else "Handed off context to $target"
                }
                ThreadFeedItem(id = id, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = body, timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs)
            }
            "screen_cell" -> Beta18TurnItemHelpers.parseScreenCellItem(
                item = item, id = id, timestampLabel = timestampLabel,
                durationLabel = durationLabel, runId = runId, tsMs = tsMs,
            )
            "approval_request" -> {
                val reqKind = item.optNonNullString("requestKind").trim().lowercase()
                val reqId = hostRequestIdByItemId[id] ?: item.optNonNullString("requestId").ifBlank { id }
                val prompt = item.optNonNullString("prompt")
                    .ifBlank { item.optNonNullString("reason").ifBlank { "Approval requested" } }
                if (reqKind == "codex-hooks") {
                    ThreadFeedItem(
                        id = reqId,
                        kind = ThreadMessageKind.SYSTEM,
                        authorLabel = "System",
                        body = prompt,
                        timestampLabel = timestampLabel,
                        runId = runId,
                        createdAtEpochMs = tsMs,
                    )
                } else {
                    ThreadFeedItem(
                        id = reqId,
                        kind = ThreadMessageKind.APPROVAL,
                        authorLabel = "Approval",
                        body = prompt,
                        timestampLabel = timestampLabel,
                        approval = InlineApprovalPayload(
                            approvalId = reqId,
                            title = "Approval requested",
                            command = prompt,
                            riskLabel = item.optNonNullString("requestKind").ifBlank { "Review required" },
                            decisionState = InlineDecisionState.PENDING,
                            request = item.approvalDetails(reqId, prompt),
                        ),
                        runId = runId,
                        createdAtEpochMs = tsMs,
                    )
                }
            }
            "user_input_request" -> {
                val reqId = hostRequestIdByItemId[id] ?: item.optNonNullString("requestId").ifBlank { id }
                val q0 = item.optJSONArray("questions")?.optJSONObject(0)
                val questionId = q0?.optNonNullString("id")?.trim()?.ifEmpty { null } ?: reqId
                val question = q0?.optNonNullString("question")?.ifBlank { "Input requested" } ?: "Input requested"
                val allowCustom = q0?.optBoolean("allowCustomAnswer", true) ?: true
                val dismissible = item.optBoolean("dismissible", false)
                val opts = extractAskOptions(q0?.optJSONArray("options"))
                ThreadFeedItem(
                    id = reqId,
                    kind = ThreadMessageKind.ASK,
                    authorLabel = "Question",
                    body = question,
                    timestampLabel = timestampLabel,
                    ask = InlineAskPayload(
                        askId = reqId,
                        question = question,
                        options = opts,
                        selectedAnswer = null,
                        questionId = questionId,
                        allowCustomAnswer = allowCustom,
                        dismissible = dismissible,
                        questions = item.questionDetails(),
                        capability = item.responseCapability(),
                    ),
                    runId = runId,
                    createdAtEpochMs = tsMs,
                )
            }
            else -> null
        }
        return parsed?.copy(seq = itemSeq)
    }

    private fun parseOtherToolItem(
        item: JSONObject,
        bodyType: String,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val toolName = when (bodyType) {
            "dynamic_tool" -> item.optNonNullString("toolName").ifBlank { "tool" }
            else -> bodyType
        }
        val summary = when (bodyType) {
            "web_search" -> item.optJSONArray("patterns")?.optString(0, "").orEmpty().ifBlank { "Web search" }
            "file_search" -> item.optNonNullString("pattern").ifBlank { "File search" }
            "dynamic_tool" -> item.optNonNullString("toolSummary").ifBlank { toolName }
            "todo_list" -> item.optNonNullString("explanation").ifBlank { "Updated plan" }
            "checkpoint" -> "Checkpoint"
            "thread_created" -> "Started thread ${item.optNonNullString("targetThreadId")}".trim()
            else -> toolName
        }
        val outputMeta = if (bodyType == "dynamic_tool") item.optJSONObject("outputMeta") else null
        val outputPreview = when (bodyType) {
            "dynamic_tool" -> if (item.has("output") && !item.isNull("output")) {
                item.opt("output")?.toString().orEmpty().take(400)
            } else {
                outputMeta?.optJSONObject("settle")?.optNonNullString("reason").orEmpty()
                    .ifBlank { outputMeta?.optJSONObject("htmlRender")?.optNonNullString("title").orEmpty() }
                    .ifBlank { outputMeta?.optJSONObject("screenRun")?.optNonNullString("title").orEmpty() }
                    .take(400)
            }
            else -> ""
        }
        val status = when (item.optNonNullString("status").lowercase()) {
            "running", "pending" -> ToolCallStatus.RUNNING
            "failed", "error" -> ToolCallStatus.FAILED
            else -> ToolCallStatus.SUCCEEDED
        }
        val isCompletedDynamic = bodyType == "dynamic_tool" &&
            item.optNonNullString("status").lowercase() in setOf("", "completed", "succeeded")
        val result = if (isCompletedDynamic) {
            toolResult(item.opt("output"))
        } else null
        val metaArtifact = if (isCompletedDynamic) extractOutputMetaArtifact(outputMeta) else null
        val resultArtifact = result.turnArtifact(toolName, item.optJSONObject("input"))
        val artifacts = listOfNotNull(resultArtifact, metaArtifact).distinctBy { it.artifactId }
        val hasInlineApp = result?.matchesInlineApp(toolName) == true ||
            (isCompletedDynamic && outputMeta?.matchesInlineApp(toolName) == true)
        val checkpointTurn = if (bodyType == "checkpoint") {
            item.optInt("turn", -1).takeIf { it >= 0 } ?: item.optInt("turnCount", -1).takeIf { it >= 0 }
        } else null
        return ThreadFeedItem(
            id = id,
            artifacts = artifacts,
            hasInlineApp = hasInlineApp,
            revision = checkpointTurn?.let { "checkpointTurn:$it" } ?: item.optNonNullString("revision").takeIf { it.isNotEmpty() },
            kind = ThreadMessageKind.TOOL,
            authorLabel = toolName,
            body = "",
            timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = toolName,
                commandOrPath = item.optNonNullString("pattern"),
                summary = summary,
                outputPreview = outputPreview,
                status = status,
                durationLabel = durationLabel,
                itemType = bodyType,
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
            threadCardTargets = parseTurnThreadCardTargets(item, bodyType),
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
        val rawStatus = item.optNonNullString("status").lowercase()
        val status = when (rawStatus) {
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
            startedMs != null && completedMs != null && completedMs > startedMs ->
                LiveGoatCoreClientFeedParser.formatWorkLogDurationMs(completedMs - startedMs)
            durationLabel.isNotEmpty() -> durationLabel
            else -> ""
        }
        val provider = item.optNonNullString("driver").ifBlank {
            item.optNonNullString("providerInstanceId").ifBlank { null }
        }
        val modelLabel = item.optNonNullString("model").ifBlank {
            item.optJSONObject("modelSelection")?.optNonNullString("model").orEmpty().ifBlank { null }
        }
        val detail = item.optNonNullString("result").trim()
            .ifEmpty { item.optNonNullString("progress").trim() }
            .ifEmpty { null }
        val remoteObj = item.optJSONObject("remote")
        val childThreadId = item.optNonNullString("childThreadId").trim().ifEmpty { null }
            ?: remoteObj?.optNonNullString("threadId")?.trim()?.ifEmpty { null }
        val isProviderNative = item.optNonNullString("origin").trim().equals("provider_native", ignoreCase = true)
        val remoteHost = remoteObj?.optNonNullString("host")?.trim()?.ifEmpty { null }
        val workflow = item.optJSONObject("workflow")?.optNonNullString("name")?.trim()?.ifEmpty { null }
        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.SUBAGENT,
            authorLabel = title,
            body = "",
            timestampLabel = timestampLabel,
            subagent = SubagentCallPayload(
                subagentId = subagentId, title = title, status = status, providerId = provider,
                modelLabel = modelLabel, detail = detail, durationLabel = computedDuration,
                startedAtEpochMs = startedMs, completedAtEpochMs = completedMs,
                childThreadId = childThreadId, isProviderNative = isProviderNative,
                remoteHost = remoteHost, workflow = workflow,
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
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
        val failureClass = failure?.optNonNullString("class").orEmpty().lowercase()
            .ifEmpty { item.optNonNullString("errorClass").trim().lowercase() }
        val message = failure?.optNonNullString("message").orEmpty().trim()
            .ifEmpty { item.optNonNullString("message").trim() }
            .ifEmpty { item.optNonNullString("text").trim() }
        val log = failure?.optNonNullString("log").orEmpty().trim().ifEmpty { null }
        val resetAt = item.optNonNullString("resetAt").trim()
            .ifEmpty { failure?.optNonNullString("resetAt")?.trim().orEmpty() }
            .ifEmpty { null }
        val errorCode = item.optNonNullString("errorCode").trim()
            .ifEmpty { failure?.optNonNullString("code")?.trim().orEmpty() }
            .ifEmpty { null }
        val isUsageLimit = failureClass == "usage_limit" ||
            errorCode == "chatgpt_usage_limit" ||
            errorCode == "chatgpt_workspace_usage_limit"
        val isFailed = item.optNonNullString("status").lowercase() in setOf("", "failed", "error")
        if (message.isEmpty() && log == null && !isUsageLimit) return null
        val summary = if (isUsageLimit) "Usage limit reached." else message.lineSequence().firstOrNull().orEmpty().ifEmpty { "Error" }
        val detailMessage = when {
            isUsageLimit -> message.takeIf { it.isNotEmpty() && it != summary }
            message.isNotEmpty() && message != summary ->
                message.lineSequence().drop(1).joinToString("\n").trim().ifEmpty { null }
            else -> null
        }
        TurnItemRichMetadataStore.recordErrorMeta(
            ErrorRowMeta(
                itemId = id,
                title = summary,
                message = detailMessage,
                errorLog = log,
                timeLabel = timestampLabel.takeIf { it.isNotBlank() },
                usageLimit = isUsageLimit,
            ),
        )
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Error", body = "", timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "error", commandOrPath = "", summary = summary, outputPreview = message,
                status = ToolCallStatus.FAILED, durationLabel = durationLabel, itemType = "error",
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
                    obj.optNonNullString("requestId").ifBlank {
                        if (seq > 0L) "seq-$seq" else "item-$index"
                    }
                }
            }
        }
        val explicitRole = obj.optNonNullString("role").trim().lowercase()
        val rawType = obj.optNonNullString("type").trim().lowercase()
        ThreadRequestWireParser.parseSpecialRequestFeedItem(obj, id, timestampLabel, runId, tsMs, itemSeq)?.let {
            return it
        }
        val rawKind = (rawType.ifBlank { obj.optNonNullString("kind") })
            .ifBlank { explicitRole.ifBlank { "assistant" } }
            .lowercase()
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
            val isDelivery = !rawBodyCheck.trimStart().startsWith("<goat_skill") &&
                rawBodyCheck.isNotBlank() && (
                    flatSenderThr.isNotEmpty() || flatAttribution?.isAgent == true ||
                        cb == "agent" || cb == "system" || cs == "mcp" ||
                        ThreadRemoteReportsParser.parse(rawBodyCheck) != null ||
                        ThreadInternalDeliveryClassifier.classify(rawBodyCheck, isSystemRole = true) != null
                    )
            if (!isDelivery) return null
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
            obj.optNonNullString("body").ifBlank {
                obj.optNonNullString("content").ifBlank { obj.optNonNullString("summary") }
            }
        }
        if (body.isBlank() && kind != ThreadMessageKind.TOOL && kind != ThreadMessageKind.APPROVAL && kind != ThreadMessageKind.ASK) {
            return null
        }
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
                askId = reqId,
                question = obj.optNonNullString("question").ifBlank { body },
                options = LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("options")),
                selectedAnswer = obj.optNonNullString("answer").ifBlank { null },
                questionId = obj.optNonNullString("questionId").ifBlank { reqId },
                allowCustomAnswer = obj.optBoolean("allowCustomAnswer", true),
                dismissible = obj.optBoolean("dismissible", false),
            )
        } else null
        val readAt = if (kind == ThreadMessageKind.USER) {
            val inputId = obj.optNonNullString("inputId").trim().ifEmpty { id }
            resolveUserReadAtMs(obj, inputId, id, runId, readAtMsByInputId, emptyMap())
        } else null
        return ThreadFeedItem(
            id = id, kind = kind, authorLabel = author, body = body, timestampLabel = timestampLabel,
            isStreaming = obj.optBoolean("isStreaming", false), toolCall = toolCall, approval = approval,
            ask = ask, attachments = obj.messageAttachments(), runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
            readAtEpochMs = readAt,
            isInternalDelivery = nonHumanInput,
            deliverySenderLabel = flatSenderThr.takeIf { nonHumanInput && it.isNotEmpty() }
                ?.let(ThreadRemoteReportsParser::shortThreadIdLabel)
                ?: if (nonHumanInput) flatAttribution?.agentSenderLabel else null,
            deliverySenderThreadId = flatSenderThr.takeIf { nonHumanInput && it.isNotEmpty() },
        )
    }

    fun extractAskOptions(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i)
                val label = o?.optNonNullString("label")?.trim()
                    ?.ifEmpty { o.optNonNullString("value").trim() }
                    ?.ifEmpty { o.optNonNullString("id").trim() }
                    ?: arr.optString(i, "").trim()
                if (label.isNotEmpty()) add(label)
            }
        }
    }

    private fun resolveDurationLabel(
        item: JSONObject,
        runId: String?,
        tsMs: Long?,
        runStartMsById: Map<String, Long>,
    ): String {
        val explicitMs = item.optLong("durationMs", -1L)
        val deltaMs = when {
            explicitMs >= 0L -> explicitMs
            runId != null && tsMs != null && runStartMsById.containsKey(runId) ->
                (tsMs - runStartMsById[runId]!!).takeIf { it > 0L }
            else -> null
        } ?: return ""
        return LiveGoatCoreClientFeedParser.formatDurationMs(deltaMs)
    }

    private fun resolveUserReadAtMs(
        obj: JSONObject,
        msgId: String,
        id: String,
        runId: String?,
        readAtMsByInputId: Map<String, Long>,
        runStartMsById: Map<String, Long>,
    ): Long? {
        LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("readAt"))?.takeIf { it > 0L }?.let { return it }
        obj.optLong("readAtMs", 0L).takeIf { it > 0L }?.let { return it }
        readAtMsByInputId[msgId]?.takeIf { it > 0L }?.let { return it }
        readAtMsByInputId[id]?.takeIf { it > 0L }?.let { return it }
        val status = obj.optNonNullString("status").trim().lowercase()
        val intent = obj.optNonNullString("inputIntent").trim().lowercase()
        if (status == "pending" || status == "queued" || intent == "queued_turn") return null
        return runId?.let { runStartMsById[it] }?.takeIf { it > 0L }
    }

    fun isHumanInputAccepted(obj: JSONObject): Boolean {
        val text = obj.optNonNullString("text").trimStart()
        if (text.startsWith("<remote_reports>")) return false
        if (obj.optNonNullString("senderThreadId").trim().isNotEmpty()) return false
        val fromKind = obj.optJSONObject("from")?.optNonNullString("kind")?.trim()?.lowercase().orEmpty()
        val createdBy = obj.optNonNullString("createdBy").trim().lowercase()
        val creationSource = obj.optNonNullString("creationSource").trim().lowercase()
        val legacySource = obj.optNonNullString("source").trim().lowercase()
        val nonHumanCreator = createdBy.isNotEmpty() && createdBy !in HUMAN_CREATORS
        val inputAttr = obj.optNonNullString("inputAttribution").trim().lowercase()
        val nonHumanAttr = inputAttr.isNotEmpty() && inputAttr !in HUMAN_CREATORS
        val nonHumanFrom = fromKind.isNotEmpty() && fromKind !in HUMAN_INPUT_FROM_KINDS
        val nonHumanCreationSource = creationSource.isNotEmpty() &&
            (creationSource in NON_HUMAN_CREATION_SOURCES ||
                (creationSource !in HUMAN_CREATION_SOURCES && creationSource !in HUMAN_INPUT_FROM_KINDS))
        val nonHumanLegacy = legacySource.isNotEmpty() &&
            legacySource !in HUMAN_INPUT_FROM_KINDS && legacySource !in HUMAN_CREATION_SOURCES
        if (nonHumanCreator || nonHumanAttr || nonHumanFrom || nonHumanCreationSource || nonHumanLegacy) return false
        if (createdBy == "user" && creationSource != "provider") return true
        return !ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)
    }

    fun isHumanUserMessageItem(
        item: JSONObject,
        msgId: String,
        id: String,
        inputHumanByInputId: Map<String, Boolean>,
    ): Boolean {
        val text = item.optNonNullString("text").trimStart()
        if (text.startsWith("<remote_reports>")) return false
        if (item.optNonNullString("senderThreadId").trim().isNotEmpty()) return false
        val createdBy = item.optNonNullString("createdBy").trim().lowercase()
        if (createdBy.isNotEmpty() && createdBy !in HUMAN_CREATORS) return false
        val inputAttr = item.optNonNullString("inputAttribution").trim().lowercase()
        if (inputAttr.isNotEmpty() && inputAttr !in HUMAN_CREATORS) return false
        val creationSource = item.optNonNullString("creationSource").trim().lowercase()
        if (creationSource.isNotEmpty()) {
            if (creationSource in NON_HUMAN_CREATION_SOURCES) return false
            if (creationSource !in HUMAN_CREATION_SOURCES && creationSource !in HUMAN_INPUT_FROM_KINDS) return false
            if (creationSource == "provider") {
                if (text.startsWith("<goat_skill") || ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)) return false
            }
        }
        val inherited = inputHumanByInputId[msgId] ?: inputHumanByInputId[id]
        if (inherited == false) return false
        if (createdBy == "user" && creationSource != "provider") return true
        return !ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)
    }

    private fun extractOutputMetaArtifact(outputMeta: JSONObject?): TurnArtifactTarget? {
        val art = outputMeta?.optJSONObject("artifact") ?: return null
        val id = art.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        val version = art.optInt("version", 0).takeIf { it > 0 }
        val title = art.optNonNullString("title").trim().ifEmpty { null }
        return TurnArtifactTarget(id, id, title, version)
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private val HUMAN_CREATORS = setOf("user", "person", "human")
    private val HUMAN_INPUT_FROM_KINDS = setOf("user", "person", "human", "slack", "discord", "telegram", "sidecar")
    // Rust `CreationSource`: web | mobile | server | provider | mcp (`crates/goat2-contracts/src/turn_item/types.rs:66-72`)
    private val HUMAN_CREATION_SOURCES = setOf("web", "mobile", "server", "provider")
    private val NON_HUMAN_CREATION_SOURCES = setOf("mcp", "system", "routine", "cron", "watchdog", "child", "agent")
}

private fun JSONObject.messageAttachments(): List<ComposerAttachment> =
    ThreadRequestWireParser.parseMessageAttachments(this)
