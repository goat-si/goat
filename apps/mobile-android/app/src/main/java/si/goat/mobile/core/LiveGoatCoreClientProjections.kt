package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

internal data class ParsedThreadPage(
    val items: List<ThreadFeedItem>,
    val maxSeq: Long,
)

/**
 * Pure JSON & Rust-DTO projection helpers translating `M1-INT` shell cards, `ThreadSessionHandle`
 * activity items, `goat2-contracts` HostFrame RPC responses (`Page.lines` / `LogLine`), and Rust
 * `ComposerOutboxHandle` entries into Android UI models.
 */
internal object LiveGoatCoreClientProjections {

    fun projectShellCards(
        cards: List<NativeShellCardRecord>,
        hostsById: Map<String, HostConnectionSummary>,
        nowMs: Long = System.currentTimeMillis(),
    ): List<ThreadSummary> = cards
        .sortedByDescending { it.sortTsMs }
        .map { card ->
            val envName = hostsById[card.environmentId]?.name ?: card.environmentId.ifBlank { "Host" }
            val statusLower = card.status.lowercase()
            ThreadSummary(
                id = HostScopedThreadId.format(card.environmentId, card.threadId),
                title = card.title.ifBlank { "Untitled thread" },
                projectName = card.projectId.takeIf { it.isNotBlank() && !looksLikeUuid(it) }.orEmpty(),
                environmentName = envName,
                updatedRelativeLabel = formatRelativeTime(card.sortTsMs, nowMs),
                unreadCount = card.unreadCount.coerceAtLeast(0),
                needsAttention = statusLower == "needs_you" || statusLower == "approval",
                isRunning = statusLower == "running" || statusLower == "working",
                environmentId = card.environmentId,
                isOwnedByMe = card.owned,
                lastMessagePreview = card.subtitle,
                updatedEpochMs = card.sortTsMs,
            )
        }

    fun projectActivityItems(
        records: List<NativeActivityItemRecord>,
        hostsById: Map<String, HostConnectionSummary>,
        nowMs: Long = System.currentTimeMillis(),
    ): List<InboxItem> = records
        .filter { it.bucket == InboxBucket.NEEDS_YOU && it.requiresAction }
        .sortedByDescending { it.lastActivityAtMs }
        .map { rec ->
            val envName = hostsById[rec.environmentId]?.name ?: rec.environmentId.ifBlank { "Host" }
            InboxItem(
                id = rec.itemId,
                threadId = HostScopedThreadId.format(rec.environmentId, rec.itemId),
                title = rec.title.ifBlank { "Attention needed" },
                summary = "Action required on $envName",
                environmentName = envName,
                kind = rec.kind,
                createdRelativeLabel = formatRelativeTime(rec.lastActivityAtMs, nowMs),
                requiresAction = true,
                bucket = InboxBucket.NEEDS_YOU,
                isRead = !rec.isUnread,
            )
        }

    fun parseThreadPage(rawJson: String): ParsedThreadPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
            ?: return ParsedThreadPage(emptyList(), 0L)
        // HostFrame::Page returns `lines: Vec<LogLine>`; also accept legacy `items`/`messages`.
        val array = root.optJSONArray("lines")
            ?: root.optJSONArray("items")
            ?: root.optJSONObject("page")?.optJSONArray("lines")
            ?: root.optJSONObject("page")?.optJSONArray("items")
            ?: root.optJSONArray("messages")
            ?: return ParsedThreadPage(emptyList(), 0L)
        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val coveredInputIds = HashSet<String>()
        val suppressedInputIds = HashSet<String>()
        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val tag = obj.optString("type", "").lowercase()
            when {
                tag == "request.opened" -> {
                    val reqId = obj.optString("requestId", "").trim()
                    val itemId = obj.optString("itemId", "").trim()
                    if (reqId.isNotEmpty() && itemId.isNotEmpty()) hostRequestIdByItemId[itemId] = reqId
                }
                tag == "input.cancelled" || tag == "input.dropped" ||
                    (tag == "input.changed" && obj.optBoolean("cancelled", false)) ||
                    (tag == "input.delivered" && obj.optString("outcome", "").equals("refused", ignoreCase = true)) -> {
                    val inputId = obj.optString("inputId", "").trim().ifEmpty { obj.optString("id", "").trim() }
                    if (inputId.isNotEmpty()) suppressedInputIds.add(inputId)
                }
                tag == "item.completed" -> {
                    val nested = obj.optJSONObject("item")
                    if (nested != null && nested.optString("type", "").equals("user_message", ignoreCase = true)) {
                        nested.optString("messageId", "").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                        nested.optString("id", "").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                    }
                }
            }
        }
        val result = ArrayList<ThreadFeedItem>(array.length())
        var maxSeq = 0L
        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val seq = obj.optLong("seq", 0L)
            if (seq > maxSeq) maxSeq = seq
            val tag = obj.optString("type", "").lowercase()
            if (tag == "input.accepted") {
                val inputId = obj.optString("inputId", "").trim().ifEmpty { obj.optString("id", "").trim() }
                if (inputId.isNotEmpty() && (inputId in coveredInputIds || inputId in suppressedInputIds)) continue
            }
            if (tag == "request.resolved") {
                applyRequestResolution(obj, result)
                continue
            }
            parseLogLine(obj, i, hostRequestIdByItemId)?.let { appendOrDeduplicateDecisionItem(it, result) }
        }
        return ParsedThreadPage(items = result, maxSeq = maxSeq)
    }

    private fun applyRequestResolution(obj: JSONObject, result: MutableList<ThreadFeedItem>) {
        val reqId = obj.optString("requestId", "").trim()
        if (reqId.isEmpty()) return
        val outcome = obj.optString("outcome", "").lowercase()
        val answerText = formatResolvedAnswer(obj, outcome)
        for (j in result.indices) {
            val existing = result[j]
            if (existing.approval?.approvalId == reqId) {
                val decision = when (outcome) {
                    "accept", "acceptforsession", "acceptalways", "approved" -> InlineDecisionState.APPROVED
                    "decline", "denied", "expired", "cancelled", "cancel" -> InlineDecisionState.DENIED
                    else -> existing.approval.decisionState
                }
                result[j] = existing.copy(approval = existing.approval.copy(decisionState = decision))
            }
            if (existing.ask?.askId == reqId && answerText != null) {
                result[j] = existing.copy(ask = existing.ask.copy(selectedAnswer = answerText))
            }
        }
    }

    private fun formatResolvedAnswer(obj: JSONObject, outcome: String): String? {
        val answersObj = obj.optJSONObject("answers")
        if (answersObj != null && answersObj.length() > 0) {
            val parts = buildList {
                val keys = answersObj.keys()
                while (keys.hasNext()) {
                    val key = keys.next()
                    val v = answersObj.optString(key, "").trim()
                    if (v.isNotEmpty()) add(v)
                }
            }
            if (parts.isNotEmpty()) return parts.joinToString(", ")
        }
        val text = obj.optString("text", "").trim()
        if (text.isNotEmpty()) return text
        return when (outcome) {
            "cancel", "cancelled", "withdrawn", "expired" -> "Dismissed"
            "answered", "decided" -> "Answered"
            else -> null
        }
    }

    fun appendOrDeduplicateDecisionItem(item: ThreadFeedItem, target: MutableList<ThreadFeedItem>) {
        val apprId = item.approval?.approvalId
        if (apprId != null) {
            val idx = target.indexOfFirst { it.approval?.approvalId == apprId }
            if (idx >= 0) {
                val existing = target[idx]
                val nextAppr = item.approval
                val existingAppr = existing.approval
                val mergedAppr = InlineApprovalPayload(
                    approvalId = apprId,
                    title = existingAppr?.title?.takeIf { it.isNotBlank() && it != "Approval requested" } ?: nextAppr.title,
                    command = if ((existingAppr?.command?.length ?: 0) >= nextAppr.command.length) existingAppr?.command ?: nextAppr.command else nextAppr.command,
                    riskLabel = existingAppr?.riskLabel ?: nextAppr.riskLabel,
                    decisionState = if (nextAppr.decisionState != InlineDecisionState.PENDING) nextAppr.decisionState else existingAppr?.decisionState ?: InlineDecisionState.PENDING,
                )
                target[idx] = existing.copy(body = if (existing.body.length >= item.body.length) existing.body else item.body, approval = mergedAppr)
                return
            }
        }
        val askId = item.ask?.askId
        if (askId != null) {
            val idx = target.indexOfFirst { it.ask?.askId == askId }
            if (idx >= 0) { if (item.ask.options.size > (target[idx].ask?.options?.size ?: 0)) target[idx] = item; return }
        }
        val sameIdIdx = target.indexOfLast { it.id == item.id }
        if (sameIdIdx >= 0) target[sameIdIdx] = item else target.add(item)
    }

    fun parseLogLine(obj: JSONObject, index: Int, hostRequestIdByItemId: Map<String, String> = emptyMap()): ThreadFeedItem? {
        val lineType = obj.optString("type", "").lowercase()
        // Skip pure thread/run lifecycle metadata lines so real GOAT 2 logs never render empty bubbles.
        if (lineType in IGNORED_LOG_LINE_TYPES) return null

        val seq = obj.optLong("seq", 0L)
        val tsMs = parseRfc3339Ms(obj.optString("at", ""))
            ?: obj.optLong("createdAtMs", obj.optLong("updatedAtMs", 0L))
        val timestampLabel = obj.optString("timestampLabel", "").ifBlank {
            if (tsMs > 0L) formatRelativeTime(tsMs) else "now"
        }

        if (lineType == "item.completed") {
            val itemObj = obj.optJSONObject("item") ?: return null
            return parseCompletedTurnItem(itemObj, seq, index, timestampLabel, hostRequestIdByItemId)
        }

        if (lineType == "request.opened") {
            val reqId = obj.optString("requestId", "").ifBlank { if (seq > 0L) "seq-$seq" else "req-$index" }
            val reqKind = obj.optString("kind", "approval").lowercase()
            val summary = obj.optString("summary", "").trim()
            val context = obj.optString("context", "").trim()
            val nestedItem = obj.optJSONObject("item")
            return if (reqKind == "question" || reqKind == "decision") {
                val opts = buildList {
                    val arr = obj.optJSONArray("options")
                    if (arr != null) {
                        for (i in 0 until arr.length()) {
                            val o = arr.optJSONObject(i)
                            val label = o?.optString("label", "")?.trim()?.ifEmpty { o.optString("id", "").trim() }
                                ?: arr.optString(i, "").trim()
                            if (label.isNotEmpty()) add(label)
                        }
                    }
                }
                ThreadFeedItem(
                    id = reqId,
                    kind = ThreadMessageKind.ASK,
                    authorLabel = "Assistant",
                    body = summary.ifEmpty { context },
                    timestampLabel = timestampLabel,
                    ask = InlineAskPayload(
                        askId = reqId,
                        question = summary.ifEmpty { context.ifEmpty { "Input requested" } },
                        options = opts,
                        selectedAnswer = null,
                    ),
                )
            } else {
                val prompt = nestedItem?.optString("prompt", "").orEmpty().trim()
                ThreadFeedItem(
                    id = reqId,
                    kind = ThreadMessageKind.APPROVAL,
                    authorLabel = "Assistant",
                    body = summary.ifEmpty { context },
                    timestampLabel = timestampLabel,
                    approval = InlineApprovalPayload(
                        approvalId = reqId,
                        title = summary.ifEmpty { "Approval requested" },
                        command = context.ifEmpty { prompt.ifEmpty { summary } },
                        riskLabel = "Review required",
                        decisionState = InlineDecisionState.PENDING,
                    ),
                )
            }
        }

        return parseFlatFeedItem(obj, index, timestampLabel)
    }

    private fun parseCompletedTurnItem(
        item: JSONObject,
        seq: Long,
        index: Int,
        timestampLabel: String,
        hostRequestIdByItemId: Map<String, String>,
    ): ThreadFeedItem? {
        val id = item.optString("id", "").ifBlank { if (seq > 0L) "seq-$seq" else "item-$index" }
        val bodyType = item.optString("type", "").lowercase()
        return when (bodyType) {
            "user_message" -> {
                val text = item.optString("text", "")
                val msgId = item.optString("messageId", "").trim().ifEmpty { id }
                if (text.isBlank()) null else ThreadFeedItem(id = msgId, kind = ThreadMessageKind.USER, authorLabel = "You", body = text, timestampLabel = timestampLabel)
            }
            "assistant_message" -> {
                val text = item.optString("text", "")
                if (text.isBlank()) null else ThreadFeedItem(id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant", body = text, timestampLabel = timestampLabel, isStreaming = item.optBoolean("streaming", false))
            }
            "proposed_plan" -> {
                val md = item.optString("markdown", "")
                if (md.isBlank()) null else ThreadFeedItem(id = id, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Plan", body = md, timestampLabel = timestampLabel)
            }
            "command_execution" -> {
                val cmd = item.optString("input", "")
                val out = item.optString("output", "")
                val failed = item.optBoolean("outputIndicatesFailure", false) ||
                    (item.has("exitCode") && !item.isNull("exitCode") && item.optInt("exitCode", 0) != 0)
                ThreadFeedItem(
                    id = id,
                    kind = ThreadMessageKind.TOOL,
                    authorLabel = "Command",
                    body = cmd,
                    timestampLabel = timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "shell",
                        commandOrPath = cmd,
                        summary = cmd.ifBlank { "Command execution" },
                        outputPreview = out,
                        status = if (failed) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED,
                        durationLabel = "",
                    ),
                )
            }
            "file_change" -> {
                val fileName = item.optString("fileName", "file")
                val diff = item.optString("diffStr", "")
                ThreadFeedItem(
                    id = id,
                    kind = ThreadMessageKind.DIFF,
                    authorLabel = fileName,
                    body = diff.ifBlank { fileName },
                    timestampLabel = timestampLabel,
                )
            }
            "approval_request" -> {
                val reqId = hostRequestIdByItemId[id] ?: item.optString("requestId", "").ifBlank { id }
                val prompt = item.optString("prompt", item.optString("reason", "Approval requested"))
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
                        riskLabel = item.optString("requestKind", "Review required"),
                        decisionState = InlineDecisionState.PENDING,
                    ),
                )
            }
            "user_input_request" -> {
                val reqId = hostRequestIdByItemId[id] ?: item.optString("requestId", "").ifBlank { id }
                val q0 = item.optJSONArray("questions")?.optJSONObject(0)
                val question = q0?.optString("question", "Input requested") ?: "Input requested"
                val opts = buildList {
                    val arr = q0?.optJSONArray("options")
                    if (arr != null) {
                        for (i in 0 until arr.length()) {
                            val o = arr.optJSONObject(i)
                            val label = o?.optString("label", "")?.trim()?.ifEmpty { o.optString("value", "").trim() }
                            if (!label.isNullOrEmpty()) add(label)
                        }
                    }
                }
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
                    ),
                )
            }
            "reasoning" -> null
            else -> null
        }
    }

    private fun parseFlatFeedItem(obj: JSONObject, index: Int, timestampLabel: String): ThreadFeedItem? {
        val seq = obj.optLong("seq", 0L)
        val id = obj.optString("id", "").ifBlank {
            obj.optString("itemId", "").ifBlank {
                obj.optString("inputId", "").ifBlank {
                    obj.optString("requestId", "").ifBlank {
                        if (seq > 0L) "seq-$seq" else "item-$index"
                    }
                }
            }
        }
        val rawKind = (obj.optString("type", "").ifBlank { obj.optString("kind", "") })
            .ifBlank { obj.optString("role", "assistant") }
            .lowercase()
        val kind = when {
            rawKind.contains("input") || rawKind.contains("user") -> ThreadMessageKind.USER
            rawKind.contains("tool") -> ThreadMessageKind.TOOL
            rawKind.contains("approval") || rawKind.contains("permission") || rawKind == "request.opened" ->
                ThreadMessageKind.APPROVAL
            rawKind.contains("ask") || rawKind.contains("question") -> ThreadMessageKind.ASK
            rawKind.contains("diff") -> ThreadMessageKind.DIFF
            rawKind.contains("system") -> ThreadMessageKind.SYSTEM
            else -> ThreadMessageKind.ASSISTANT
        }
        val author = obj.optString("author", "").ifBlank {
            when (kind) {
                ThreadMessageKind.USER -> "You"
                ThreadMessageKind.SYSTEM -> "System"
                ThreadMessageKind.TOOL -> obj.optString("toolName", "Tool")
                else -> obj.optString("model", "Assistant")
            }
        }
        val body = obj.optString("text", "").ifBlank {
            obj.optString("body", "").ifBlank {
                obj.optString("content", "").ifBlank { obj.optString("summary", "") }
            }
        }
        if (body.isBlank() && kind != ThreadMessageKind.TOOL && kind != ThreadMessageKind.APPROVAL && kind != ThreadMessageKind.ASK) {
            return null
        }

        val toolCall = if (kind == ThreadMessageKind.TOOL) {
            val statusStr = obj.optString("status", "succeeded").lowercase()
            ToolCallPayload(
                toolName = obj.optString("toolName", "tool"),
                commandOrPath = obj.optString("command", obj.optString("path", "")),
                summary = obj.optString("summary", body),
                outputPreview = obj.optString("output", ""),
                status = when (statusStr) {
                    "running", "in_progress" -> ToolCallStatus.RUNNING
                    "failed", "error" -> ToolCallStatus.FAILED
                    else -> ToolCallStatus.SUCCEEDED
                },
                durationLabel = obj.optString("durationLabel", ""),
            )
        } else {
            null
        }

        val approval = if (kind == ThreadMessageKind.APPROVAL) {
            val decision = when (obj.optString("outcome", obj.optString("decision", "")).lowercase()) {
                "accept", "approve", "approved" -> InlineDecisionState.APPROVED
                "decline", "deny", "denied", "reject" -> InlineDecisionState.DENIED
                else -> InlineDecisionState.PENDING
            }
            InlineApprovalPayload(
                approvalId = obj.optString("requestId", id),
                title = obj.optString("title", "Approval requested"),
                command = obj.optString("command", body),
                riskLabel = obj.optString("risk", "Review required"),
                decisionState = decision,
            )
        } else {
            null
        }

        val ask = if (kind == ThreadMessageKind.ASK) {
            InlineAskPayload(
                askId = obj.optString("requestId", id), question = obj.optString("question", body),
                options = parseStringList(obj.optJSONArray("options")), selectedAnswer = obj.optString("answer", "").ifBlank { null },
            )
        } else null
        return ThreadFeedItem(
            id = id, kind = kind, authorLabel = author, body = body, timestampLabel = timestampLabel,
            isStreaming = obj.optBoolean("isStreaming", false), toolCall = toolCall, approval = approval, ask = ask,
        )
    }

    fun parseBotsList(rawJson: String, environmentName: String): List<BotSummary> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
        val botsArr = root.optJSONArray("bots") ?: root.optJSONObject("result")?.optJSONArray("bots") ?: return emptyList()
        return buildList {
            for (i in 0 until botsArr.length()) {
                val b = botsArr.optJSONObject(i) ?: continue
                if (!b.isNull("archivedAt") && b.optString("archivedAt", "").isNotBlank()) continue
                val id = (if (b.isNull("botId")) "" else b.optString("botId", "")).ifBlank {
                    (if (b.isNull("id")) "" else b.optString("id", "")).ifBlank { "bot-$i" }
                }
                val name = b.optString("name", "").ifBlank { id }
                val rawStatus = b.optString("status", "online").lowercase()
                val status = when {
                    rawStatus.contains("run") || rawStatus.contains("work") -> BotRunStatus.RUNNING
                    rawStatus.contains("attention") || rawStatus.contains("approval") -> BotRunStatus.NEEDS_ATTENTION
                    rawStatus.contains("idle") -> BotRunStatus.IDLE
                    rawStatus.contains("off") -> BotRunStatus.OFFLINE
                    else -> BotRunStatus.ONLINE
                }
                val modelObj = b.optJSONObject("defaultModelSelection")
                val modelLabel = modelObj?.optString("model", "").orEmpty().ifBlank { b.optString("defaultModel", "Auto") }
                val roleSummary = b.optString("purpose", "").ifBlank { b.optString("description", b.optString("role", "")) }
                add(
                    BotSummary(
                        id = id, name = name, environmentName = environmentName, status = status,
                        statusDetail = b.optString("statusDetail", rawStatus.replaceFirstChar { it.uppercaseChar() }),
                        activeThreadCount = b.optInt("activeThreadCount", 0), isOwnedByMe = b.optBoolean("ownedByMe", true),
                        roleSummary = roleSummary, defaultModelLabel = modelLabel,
                    ),
                )
            }
        }
    }

    fun projectOutboxItems(entries: List<NativeOutboxEntryRecord>, environmentId: String, rawThreadId: String): List<OutboxMessageItem> =
        entries
            .filter { it.kind == NativeOutboxKind.THREAD_MESSAGE && it.environmentId == environmentId && it.threadId == rawThreadId }
            .map { entry ->
                val text = runCatching { JSONObject(entry.payloadJson) }.getOrNull()?.optString("text", "") ?: ""
                OutboxMessageItem(
                    id = entry.entryId, threadId = HostScopedThreadId.format(entry.environmentId, entry.threadId),
                    text = text, status = entry.status, errorReason = entry.lastError, createdRelativeLabel = "now",
                )
            }

    fun mapComposerModeToInputMode(rawMode: String): String = when (rawMode.trim().lowercase()) {
        "steer" -> "steer"
        "collect" -> "collect"
        "interrupt" -> "interrupt"
        else -> "followup"
    }

    fun parseSnoozeDurationMs(label: String): Long {
        val clean = label.trim().lowercase()
        val num = Regex("\\d+").find(clean)?.value?.toLongOrNull() ?: 1L
        return when {
            clean.contains("min") || clean.endsWith("m") -> num.coerceIn(1L, 1440L) * 60_000L
            clean.contains("day") || clean.endsWith("d") -> num.coerceIn(1L, 30L) * 86_400_000L
            clean.contains("tomorrow") -> 86_400_000L
            else -> num.coerceIn(1L, 168L) * 3_600_000L
        }
    }

    /** API-24-safe RFC 3339 UTC formatter matching `ClientFrame::SnoozeThread.snoozed_until`. */
    fun formatRfc3339Utc(epochMs: Long): String {
        val fmt = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }
        return fmt.format(Date(epochMs))
    }

    /** API-24-safe RFC 3339 UTC timestamp parser (`2026-12-19T02:48:30.123Z` or `...Z`). */
    fun parseRfc3339Ms(raw: String?): Long? {
        val text = raw?.trim().orEmpty()
        if (text.isEmpty()) return null
        val normalized = text
            .replace(Regex("\\.(\\d{3})\\d+(Z|[+-]\\d\\d:\\d\\d)$"), ".$1$2")
            .replace(Regex("\\.(\\d{1,2})(Z|[+-]\\d\\d:\\d\\d)$")) { m ->
                "." + m.groupValues[1].padEnd(3, '0') + m.groupValues[2]
            }
        val patterns = arrayOf(
            "yyyy-MM-dd'T'HH:mm:ss.SSS'Z'",
            "yyyy-MM-dd'T'HH:mm:ss'Z'",
            "yyyy-MM-dd'T'HH:mm:ss.SSSXXX",
            "yyyy-MM-dd'T'HH:mm:ssXXX",
        )
        for (pattern in patterns) {
            val parsed = runCatching {
                SimpleDateFormat(pattern, Locale.US).apply {
                    timeZone = TimeZone.getTimeZone("UTC")
                    isLenient = false
                }.parse(normalized)?.time
            }.getOrNull()
            if (parsed != null) return parsed
        }
        return null
    }

    private val UUID_REGEX = Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")

    fun looksLikeUuid(value: String): Boolean = UUID_REGEX.matches(value.trim())

    fun lastPathSegment(path: String?): String? {
        val trimmed = path?.trim()?.trimEnd('/', '\\') ?: return null
        if (trimmed.isEmpty()) return null
        val idx = maxOf(trimmed.lastIndexOf('/'), trimmed.lastIndexOf('\\'))
        return (if (idx >= 0) trimmed.substring(idx + 1) else trimmed).takeIf { it.isNotEmpty() }
    }

    private val IGNORED_LOG_LINE_TYPES = setOf(
        "thread.created", "thread.changed", "run.started", "run.accepted", "run.finished",
        "input.delivered", "input.changed", "input.steering", "input.steer_read",
        "input.cancelled", "input.dropped",
        "checkpoint", "goal.updated", "provider.switched", "session.cleared",
        "branch.switched", "child.started", "child.reported",
    )

    fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i, "").trim()
                if (value.isNotEmpty()) add(value)
            }
        }
    }

    fun formatRelativeTime(epochMs: Long, nowMs: Long = System.currentTimeMillis()): String {
        if (epochMs <= 0L) return "now"
        val deltaSec = ((nowMs - epochMs) / 1000L).coerceAtLeast(0L)
        return when {
            deltaSec < 60L -> "now"
            deltaSec < 3600L -> "${deltaSec / 60L}m"
            deltaSec < 86_400L -> "${deltaSec / 3600L}h"
            else -> "${deltaSec / 86_400L}d"
        }
    }
}
