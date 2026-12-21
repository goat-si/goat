package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.WorkStallNoticePayload
import si.goat.mobile.features.threads.approvalDetails
import si.goat.mobile.features.threads.questionDetails
import si.goat.mobile.features.threads.responseCapability

/**
 * Thread log-line parser for `read_page` and live `thread_event` / `thread_event_batch` frames.
 *
 * - Produces [ThreadFeedItem] lists **newest-first** (`items[0]` at the bottom of Compose
 *   `LazyColumn(reverseLayout = true)`, `N13-301`).
 * - Preserves `runId`, raw epoch timestamps, `run.started` / `run.finished` boundaries,
 *   `reasoning`, and all tool item types for `'Worked for'` run folds (`N13-303`).
 * - Applies `request.resolved` identically to BOTH approvals and inline asks (`N13-311`), and
 *   surfaces `questionId`, `allowCustomAnswer`, and `dismissible` on [InlineAskPayload] (`N13-205`).
 */
internal object LiveGoatCoreClientFeedParser {

    fun parseThreadPage(rawJson: String): ParsedThreadPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
            ?: return ParsedThreadPage(emptyList(), 0L)
        val pageObj = root.optJSONObject("page")
        Beta18TurnItemHelpers.recordFoldedTurns(root, pageObj)
        val hasMore = when {
            root.has("hasMore") -> root.optBoolean("hasMore", false)
            pageObj != null && pageObj.has("hasMore") -> pageObj.optBoolean("hasMore", false)
            else -> false
        }
        val array = root.optJSONArray("lines")
            ?: root.optJSONArray("items")
            ?: pageObj?.optJSONArray("lines")
            ?: pageObj?.optJSONArray("items")
            ?: root.optJSONArray("messages")
            ?: return ParsedThreadPage(emptyList(), 0L, hasMore = false, oldestSeq = null)

        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val coveredInputIds = HashSet<String>()
        val suppressedInputIds = HashSet<String>()
        val inputHumanByInputId = LinkedHashMap<String, Boolean>()
        val readAtMsByInputId = LinkedHashMap<String, Long>()
        val runStartMsById = LinkedHashMap<String, Long>()
        val runFinishMsById = LinkedHashMap<String, Long>()
        val openRunIds = LinkedHashSet<String>()
        var sawRunLifecycle = false

        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val tag = obj.optNonNullString("type").lowercase()
            val tsMs = extractTimestampMs(obj)
            when {
                tag == "input.accepted" -> {
                    val inputId = obj.optNonNullString("inputId").trim()
                        .ifEmpty { obj.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) {
                        inputHumanByInputId[inputId] = LiveGoatCoreClientItemParser.isHumanInputAccepted(obj)
                    }
                }
                tag == "run.started" -> {
                    sawRunLifecycle = true
                    val rid = obj.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) {
                        openRunIds.add(rid)
                        if (tsMs != null && !runStartMsById.containsKey(rid)) {
                            runStartMsById[rid] = tsMs
                        }
                    }
                    if (tsMs != null && tsMs > 0L) {
                        val inputIds = obj.optJSONArray("inputIds")
                        if (inputIds != null) {
                            for (k in 0 until inputIds.length()) {
                                val iid = inputIds.optString(k, "").trim()
                                if (iid.isNotEmpty() && !readAtMsByInputId.containsKey(iid)) {
                                    readAtMsByInputId[iid] = tsMs
                                }
                            }
                        }
                    }
                }
                tag == "run.finished" -> {
                    sawRunLifecycle = true
                    val rid = obj.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) {
                        openRunIds.remove(rid)
                        if (tsMs != null) {
                            runFinishMsById[rid] = tsMs
                        }
                    } else {
                        openRunIds.clear()
                    }
                }
                tag == "request.opened" -> {
                    val reqId = obj.optNonNullString("requestId").trim()
                    val itemId = obj.optNonNullString("itemId").trim()
                    if (reqId.isNotEmpty() && itemId.isNotEmpty()) hostRequestIdByItemId[itemId] = reqId
                }
                tag == "input.delivered" -> {
                    val inputId = obj.optNonNullString("inputId").trim()
                        .ifEmpty { obj.optNonNullString("id").trim() }
                    val outcome = obj.optNonNullString("outcome")
                    if (inputId.isNotEmpty()) {
                        if (outcome.equals("refused", ignoreCase = true)) {
                            suppressedInputIds.add(inputId)
                        } else if (outcome.equals("accepted", ignoreCase = true) && tsMs != null && tsMs > 0L) {
                            readAtMsByInputId.putIfAbsent(inputId, tsMs)
                        }
                    }
                }
                tag == "input.steer_read" -> {
                    val inputId = obj.optNonNullString("inputId").trim()
                        .ifEmpty { obj.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty() && tsMs != null && tsMs > 0L) {
                        readAtMsByInputId.putIfAbsent(inputId, tsMs)
                    }
                }
                tag == "input.cancelled" || tag == "input.dropped" ||
                    (tag == "input.changed" && obj.optBoolean("cancelled", false)) -> {
                    val inputId = obj.optNonNullString("inputId").trim()
                        .ifEmpty { obj.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) suppressedInputIds.add(inputId)
                }
                tag == "item.completed" -> {
                    val nested = obj.optJSONObject("item")
                    if (nested != null && nested.optNonNullString("type").equals("user_message", ignoreCase = true)) {
                        nested.optNonNullString("messageId").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                        nested.optNonNullString("id").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                    }
                }
            }
        }

        val result = ArrayList<ThreadFeedItem>(array.length())
        var maxSeq = 0L
        var minSeq = Long.MAX_VALUE
        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val seq = obj.optLong("seq", 0L)
            if (seq > maxSeq) maxSeq = seq
            if (seq in 1L until minSeq) minSeq = seq
            val tag = obj.optNonNullString("type").lowercase()
            if (tag == "input.accepted") {
                val inputId = obj.optNonNullString("inputId").trim()
                    .ifEmpty { obj.optNonNullString("id").trim() }
                if (inputId.isNotEmpty() && (inputId in coveredInputIds || inputId in suppressedInputIds)) continue
            }
            if (tag == "request.resolved") {
                applyRequestResolution(obj, result)
                continue
            }
            parseLogLine(obj, i, hostRequestIdByItemId, runStartMsById, inputHumanByInputId, readAtMsByInputId)?.let {
                insertOrDeduplicateDecisionItem(it, result, prepend = false)
            }
        }
        val runIds = LinkedHashSet<String>().apply {
            addAll(runStartMsById.keys)
            addAll(runFinishMsById.keys)
        }
        val boundaries = runIds.map { rid ->
            ThreadRunBoundary(
                runId = rid,
                startedAtEpochMs = runStartMsById[rid],
                finishedAtEpochMs = runFinishMsById[rid],
            )
        }
        // Sort strictly in chronological `seq` order, then reverse into newest-first order
        // for Compose LazyColumn(reverseLayout = true).
        val orderedNewestFirst = mergeFeedItemsNewestFirst(
            existingNewestFirst = emptyList(),
            incomingChronological = result,
            evictStreamingPlaceholders = !openRunIds.isNotEmpty(),
        )
        val foldProjection = si.goat.mobile.features.threads.detail.ThreadHeldInputsParser.parsePageFoldAndResends(array)
        val resolvedMinSeq = if (minSeq < Long.MAX_VALUE) minSeq else 0L
        return ParsedThreadPage(
            items = orderedNewestFirst,
            maxSeq = maxSeq,
            minSeq = resolvedMinSeq,
            hasMore = hasMore,
            runBoundaries = boundaries,
            sawRunLifecycle = sawRunLifecycle,
            hasOpenRun = openRunIds.isNotEmpty(),
            oldestSeq = resolvedMinSeq.takeIf { it > 0L },
            pendingResends = foldProjection.pendingResends,
            foldApprovals = foldProjection.pendingApprovals,
            foldUserInputs = foldProjection.pendingUserInputs,
        )
    }

    /**
     * Merges [incomingChronological] into [existingNewestFirst] (index 0 = newest at bottom of
     * `LazyColumn(reverseLayout = true)`), deduplicating decision/message IDs, optionally evicting
     * stale synthetic streaming placeholders (`stream-*` / unfinalized `isStreaming` items), and
     * preserving strict descending `seq` order so older messages never render below newer ones.
     */
    fun mergeFeedItemsNewestFirst(
        existingNewestFirst: List<ThreadFeedItem>,
        incomingChronological: List<ThreadFeedItem>,
        evictStreamingPlaceholders: Boolean = false,
    ): List<ThreadFeedItem> {
        val working = existingNewestFirst.asReversed().toMutableList()
        if (evictStreamingPlaceholders) {
            working.removeAll { it.id.startsWith("stream-") }
            for (i in working.indices) {
                if (working[i].isStreaming) working[i] = working[i].copy(isStreaming = false)
            }
        }
        for (item in incomingChronological) {
            if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming) {
                working.removeAll { it.id.startsWith("stream-") && it.id != item.id }
            }
            insertOrDeduplicateDecisionItem(item, working, prepend = false)
        }
        // Stable topological sort by seq when seq values are present, keeping relative arrival
        // order for items without a server seq (e.g. local/fixture entries).
        val indexed = working.withIndex().toList()
        val hasAnySeq = indexed.any { (it.value.seq ?: 0L) > 0L }
        val sortedChronological = if (!hasAnySeq) {
            working
        } else {
            val anchoredSeq = LongArray(indexed.size)
            var lastKnown = 0L
            for (i in indexed.indices) {
                val s = indexed[i].value.seq ?: 0L
                if (s > 0L) {
                    lastKnown = s
                    anchoredSeq[i] = s
                } else {
                    anchoredSeq[i] = lastKnown
                }
            }
            indexed.sortedWith(
                compareBy<IndexedValue<ThreadFeedItem>> { anchoredSeq[it.index] }
                    .thenBy { it.value.seq ?: Long.MAX_VALUE }
                    .thenBy { it.index },
            ).map { it.value }
        }
        return sortedChronological.asReversed()
    }

    fun applyRequestResolution(obj: JSONObject, target: MutableList<ThreadFeedItem>) {
        val reqId = obj.optNonNullString("requestId").trim()
        if (reqId.isEmpty()) return
        val outcome = obj.optNonNullString("outcome").lowercase()
        for (j in target.indices) {
            val existing = target[j]
            if (existing.approval?.approvalId == reqId) {
                val decision = when (outcome) {
                    "accept", "acceptforsession", "acceptalways", "approved", "saved", "resend" -> InlineDecisionState.APPROVED
                    "decline", "denied", "expired", "cancelled", "cancel", "withdrawn", "dropped" -> InlineDecisionState.DENIED
                    else -> existing.approval.decisionState
                }
                target[j] = existing.copy(approval = existing.approval.copy(decisionState = decision))
            }
            if (existing.ask?.askId == reqId) {
                val answerText = formatResolvedAnswer(obj, outcome, existing.ask)
                if (answerText != null) {
                    target[j] = existing.copy(ask = existing.ask.copy(selectedAnswer = answerText))
                }
            }
        }
    }

    fun formatResolvedAnswer(obj: JSONObject, outcome: String, ask: InlineAskPayload? = null): String? {
        val answersObj = obj.optJSONObject("answers")
        if (answersObj != null && answersObj.length() > 0) {
            val parts = buildList {
                val keys = answersObj.keys()
                while (keys.hasNext()) {
                    val key = keys.next()
                    val values = answersObj.optJSONArray(key)
                    val v = if (values == null) answersObj.optNonNullString(key).trim() else {
                        (0 until values.length()).map { values.optString(it) }.joinToString(", ")
                    }
                    if (v.isNotEmpty()) add(v)
                }
            }
            if (parts.isNotEmpty()) return parts.joinToString(", ")
        }
        val text = obj.optNonNullString("text").trim()
        if (text.isNotEmpty()) return text
        val optionId = obj.optNonNullString("optionId").trim()
        if (optionId.isNotEmpty()) {
            val mappedLabel = ask?.optionIdToLabel?.get(optionId)
                ?: ask?.questions?.asSequence()?.flatMap { it.options.asSequence() }
                    ?.firstOrNull { it.value == optionId || it.label == optionId }?.label
            return mappedLabel?.takeIf { it.isNotBlank() } ?: optionId
        }
        return when (outcome) {
            "cancel", "cancelled", "withdrawn", "expired", "dismissed" -> "Dismissed"
            "saved" -> "Saved"
            "resend" -> "Resent"
            "dropped" -> "Dropped"
            "answered", "decided" -> "Answered"
            else -> null
        }
    }

    fun insertOrDeduplicateDecisionItem(
        item: ThreadFeedItem,
        target: MutableList<ThreadFeedItem>,
        prepend: Boolean,
    ) {
        val apprId = item.approval?.approvalId
        if (apprId != null) {
            val idx = target.indexOfFirst { it.approval?.approvalId == apprId }
            if (idx >= 0) {
                val existing = target[idx]
                val nextAppr = item.approval
                val existingAppr = existing.approval
                val mergedAppr = InlineApprovalPayload(
                    approvalId = apprId,
                    request = nextAppr.request ?: existingAppr?.request,
                    title = existingAppr?.title?.takeIf { it.isNotBlank() && it != "Approval requested" } ?: nextAppr.title,
                    command = if ((existingAppr?.command?.length ?: 0) >= nextAppr.command.length) {
                        existingAppr?.command ?: nextAppr.command
                    } else {
                        nextAppr.command
                    },
                    riskLabel = existingAppr?.riskLabel ?: nextAppr.riskLabel,
                    decisionState = if (nextAppr.decisionState != InlineDecisionState.PENDING) {
                        nextAppr.decisionState
                    } else {
                        existingAppr?.decisionState ?: InlineDecisionState.PENDING
                    },
                )
                target[idx] = existing.copy(
                    body = if (existing.body.length >= item.body.length) existing.body else item.body,
                    approval = mergedAppr,
                    runId = existing.runId ?: item.runId,
                    createdAtEpochMs = existing.createdAtEpochMs ?: item.createdAtEpochMs,
                )
                return
            }
        }
        val askId = item.ask?.askId
        if (askId != null) {
            val idx = target.indexOfFirst { it.ask?.askId == askId }
            if (idx >= 0) {
                val existing = target[idx]
                val existingAsk = existing.ask
                val nextAsk = item.ask
                val mergedAsk = InlineAskPayload(
                    askId = askId,
                    questions = nextAsk.questions.ifEmpty { existingAsk?.questions.orEmpty() },
                    capability = if (existingAsk?.capability == RequestResponseCapability.NOT_RESUMABLE) {
                        existingAsk.capability
                    } else nextAsk.capability,
                    question = if (nextAsk.question.length > (existingAsk?.question?.length ?: 0) &&
                        nextAsk.question != "Input requested"
                    ) {
                        nextAsk.question
                    } else {
                        existingAsk?.question ?: nextAsk.question
                    },
                    options = if (nextAsk.options.size >= (existingAsk?.options?.size ?: 0)) {
                        nextAsk.options
                    } else {
                        existingAsk?.options.orEmpty()
                    },
                    selectedAnswer = nextAsk.selectedAnswer ?: existingAsk?.selectedAnswer,
                    questionId = nextAsk.questionId.takeIf { it.isNotBlank() && it != askId }
                        ?: existingAsk?.questionId
                        ?: askId,
                    allowCustomAnswer = existingAsk?.allowCustomAnswer ?: nextAsk.allowCustomAnswer,
                    dismissible = (existingAsk?.dismissible == true) || nextAsk.dismissible,
                    optionIdToLabel = existingAsk?.optionIdToLabel.orEmpty() + nextAsk.optionIdToLabel,
                )
                target[idx] = existing.copy(
                    body = if (existing.body.length >= item.body.length) existing.body else item.body,
                    ask = mergedAsk,
                    runId = existing.runId ?: item.runId,
                    createdAtEpochMs = existing.createdAtEpochMs ?: item.createdAtEpochMs,
                )
                return
            }
        }
        // Deduplicate mirrored `user.notified(result)` against `item.completed(assistant_message)` in the same run.
        if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming && item.body.isNotBlank()) {
            val normBody = item.body.trim()
            val mirrorIdx = target.indexOfLast { existing ->
                existing.kind == ThreadMessageKind.ASSISTANT &&
                    !existing.isStreaming &&
                    existing.id != item.id &&
                    existing.runId != null &&
                    existing.runId == item.runId &&
                    existing.body.trim() == normBody &&
                    (existing.id.startsWith("notified-") || item.id.startsWith("notified-"))
            }
            if (mirrorIdx >= 0) {
                val existing = target[mirrorIdx]
                if (existing.id.startsWith("notified-") && !item.id.startsWith("notified-")) {
                    target[mirrorIdx] = item
                }
                return
            }
        }
        val sameIdIdx = target.indexOfLast { it.id == item.id }
        if (sameIdIdx >= 0) {
            val preservedReadAt = item.readAtEpochMs ?: target[sameIdIdx].readAtEpochMs
            target[sameIdIdx] = if (preservedReadAt != item.readAtEpochMs) item.copy(readAtEpochMs = preservedReadAt) else item
        } else if (prepend) {
            target.add(0, item)
        } else {
            target.add(item)
        }
    }

    fun parseLogLine(
        obj: JSONObject,
        index: Int,
        hostRequestIdByItemId: Map<String, String> = emptyMap(),
        runStartMsById: Map<String, Long> = emptyMap(),
        inputHumanByInputId: Map<String, Boolean> = emptyMap(),
        readAtMsByInputId: Map<String, Long> = emptyMap(),
    ): ThreadFeedItem? {
        val lineType = obj.optNonNullString("type").lowercase()
        if (lineType in IGNORED_LOG_LINE_TYPES || lineType == "run.started" || lineType == "run.finished") {
            return null
        }
        val seq = obj.optLong("seq", 0L)
        val tsMs = extractTimestampMs(obj)
        val runId = obj.optNonNullString("runId").trim().ifEmpty { null }
        val timestampLabel = obj.optNonNullString("timestampLabel").ifBlank {
            if (tsMs != null && tsMs > 0L) LiveGoatCoreClientProjections.formatRelativeTime(tsMs) else "now"
        }
        if (lineType == "session.cleared") {
            val reason = obj.optNonNullString("reason").trim().lowercase()
            val explicitId = obj.optNonNullString("id").trim()
            val clearedId = when {
                explicitId.startsWith("session_cleared:") -> explicitId
                reason == "bot_session_reset" -> if (seq > 0L) "session_cleared:bot_session_reset:$seq" else "session_cleared:bot_session_reset:$index"
                else -> if (seq > 0L) "session_cleared:$seq" else "session_cleared:$index"
            }
            val label = if (clearedId.startsWith("session_cleared:bot_session_reset:")) {
                "Bot session reset"
            } else {
                "Context cleared"
            }
            return ThreadFeedItem(
                id = clearedId,
                kind = ThreadMessageKind.SYSTEM,
                authorLabel = "System",
                body = label,
                timestampLabel = timestampLabel,
                runId = runId,
                createdAtEpochMs = tsMs,
                seq = seq.takeIf { it > 0L },
            )
        }
        if (lineType == "user.notified") {
            val notifyKind = obj.optNonNullString("kind").trim().lowercase()
            val text = obj.optNonNullString("text").trim()
            val stallObj = obj.optJSONObject("stall")
            if (stallObj == null && (text.isEmpty() || Beta18NoReplySuppression.isSuppressedSettledAssistant(text))) {
                return null
            }
            val itemId = obj.optNonNullString("id").ifBlank {
                if (seq > 0L) "notified-seq-$seq" else "notified-$index"
            }
            if (notifyKind == "notice" || stallObj != null) {
                val stallPayload = stallObj?.let { s ->
                    val stallTid = s.optNonNullString("threadId").trim()
                    if (stallTid.isNotEmpty()) {
                        WorkStallNoticePayload(
                            threadId = stallTid,
                            runId = s.optNonNullString("runId").trim().ifEmpty { null },
                            lastActivityAt = s.optNonNullString("lastActivityAt").trim().ifEmpty { null },
                        )
                    } else null
                }
                return ThreadFeedItem(
                    id = itemId,
                    kind = ThreadMessageKind.SYSTEM,
                    authorLabel = "System",
                    body = text.ifEmpty { "Worker stalled" },
                    timestampLabel = timestampLabel,
                    runId = runId,
                    createdAtEpochMs = tsMs,
                    seq = seq.takeIf { it > 0L },
                    stallNotice = stallPayload,
                )
            }
            return ThreadFeedItem(
                id = itemId,
                kind = ThreadMessageKind.ASSISTANT,
                authorLabel = "Assistant",
                body = text,
                timestampLabel = timestampLabel,
                runId = runId,
                createdAtEpochMs = tsMs,
                seq = seq.takeIf { it > 0L },
                isNotificationAck = notifyKind == "ack",
            )
        }
        if (lineType == "item.completed") {
            val itemObj = obj.optJSONObject("item") ?: return null
            return LiveGoatCoreClientItemParser.parseCompletedTurnItem(
                item = itemObj, seq = seq, index = index, timestampLabel = timestampLabel,
                runId = runId, tsMs = tsMs, hostRequestIdByItemId = hostRequestIdByItemId,
                runStartMsById = runStartMsById, inputHumanByInputId = inputHumanByInputId,
                readAtMsByInputId = readAtMsByInputId,
            )
        }
        if (lineType == "request.opened") {
            val reqId = obj.optNonNullString("requestId").ifBlank { if (seq > 0L) "seq-$seq" else "req-$index" }
            val reqKind = obj.optNonNullString("kind").ifBlank { "approval" }.lowercase()
            val summary = obj.optNonNullString("summary").trim()
            val context = obj.optNonNullString("context").trim()
            val nestedItem = obj.optJSONObject("item")
            return when (reqKind) {
                "secret" -> {
                    val secretObj = obj.optJSONObject("secret") ?: nestedItem?.optJSONObject("secret")
                    val label = secretObj?.optNonNullString("label").orEmpty().trim()
                    val reason = secretObj?.optNonNullString("reason").orEmpty().trim()
                    ThreadFeedItem(
                        id = reqId,
                        kind = ThreadMessageKind.SYSTEM,
                        authorLabel = "Secret request",
                        body = summary.ifEmpty { label.ifEmpty { reason.ifEmpty { context.ifEmpty { "Secret requested" } } } },
                        timestampLabel = timestampLabel,
                        runId = runId,
                        createdAtEpochMs = tsMs,
                        seq = seq.takeIf { it > 0L },
                    )
                }
                "handoff" -> {
                    val handoffObj = obj.optJSONObject("handoff") ?: nestedItem?.optJSONObject("handoff")
                    val location = handoffObj?.optNonNullString("location").orEmpty().trim()
                    ThreadFeedItem(
                        id = reqId,
                        kind = ThreadMessageKind.SYSTEM,
                        authorLabel = "Handoff",
                        body = summary.ifEmpty { context.ifEmpty { location.ifEmpty { "Handoff requested" } } },
                        timestampLabel = timestampLabel,
                        runId = runId,
                        createdAtEpochMs = tsMs,
                        seq = seq.takeIf { it > 0L },
                    )
                }
                "usage_limit" -> {
                    val msg = summary.ifEmpty { context.ifEmpty { "Usage limit reached." } }
                    ThreadFeedItem(
                        id = reqId,
                        kind = ThreadMessageKind.TOOL,
                        authorLabel = "Error",
                        body = "",
                        timestampLabel = timestampLabel,
                        toolCall = ToolCallPayload(
                            toolName = "error",
                            commandOrPath = "",
                            summary = msg,
                            outputPreview = context.ifEmpty { msg },
                            status = ToolCallStatus.FAILED,
                            durationLabel = "",
                            itemType = "error",
                            isSevereError = true,
                            isUsageLimit = true,
                        ),
                        runId = runId,
                        createdAtEpochMs = tsMs,
                        seq = seq.takeIf { it > 0L },
                    )
                }
                "resend" -> null
                "question", "decision" -> {
                    val q0 = nestedItem?.optJSONArray("questions")?.optJSONObject(0)
                        ?: obj.optJSONArray("questions")?.optJSONObject(0)
                    val questionId = q0?.optNonNullString("id")?.trim()?.ifEmpty { null } ?: reqId
                    val allowCustom = q0?.optBoolean("allowCustomAnswer", true) ?: true
                    val dismissible = obj.optBoolean("dismissible", nestedItem?.optBoolean("dismissible", false) ?: false)
                    val rawOptsArr = obj.optJSONArray("options") ?: q0?.optJSONArray("options")
                    val idToLabel = LinkedHashMap<String, String>()
                    if (rawOptsArr != null) {
                        for (k in 0 until rawOptsArr.length()) {
                            val o = rawOptsArr.optJSONObject(k) ?: continue
                            val oid = o.optNonNullString("id").trim().ifEmpty { o.optNonNullString("value").trim() }
                            val olabel = o.optNonNullString("label").trim().ifEmpty { oid }
                            if (oid.isNotEmpty() && olabel.isNotEmpty()) idToLabel[oid] = olabel
                        }
                    }
                    val opts = LiveGoatCoreClientItemParser.extractAskOptions(rawOptsArr)
                    ThreadFeedItem(
                        id = reqId, kind = ThreadMessageKind.ASK, authorLabel = "Assistant",
                        body = summary.ifEmpty { context }, timestampLabel = timestampLabel,
                        ask = InlineAskPayload(
                            askId = reqId,
                            question = summary.ifEmpty { context.ifEmpty { q0?.optNonNullString("question").orEmpty().ifBlank { "Input requested" } } },
                            options = opts, selectedAnswer = null, questionId = questionId,
                            allowCustomAnswer = allowCustom, dismissible = dismissible,
                            questions = nestedItem?.questionDetails().orEmpty().ifEmpty { obj.questionDetails() },
                            capability = if (obj.has("responseCapability")) obj.responseCapability()
                                else (nestedItem ?: obj).responseCapability(),
                            optionIdToLabel = idToLabel,
                        ),
                        runId = runId, createdAtEpochMs = tsMs, seq = seq.takeIf { it > 0L },
                    )
                }
                else -> {
                    val providerReqKind = (nestedItem ?: obj).optNonNullString("requestKind").trim().lowercase()
                    val prompt = nestedItem?.optNonNullString("prompt").orEmpty().trim()
                    if (providerReqKind == "codex-hooks") {
                        ThreadFeedItem(
                            id = reqId,
                            kind = ThreadMessageKind.SYSTEM,
                            authorLabel = "System",
                            body = summary.ifEmpty { context.ifEmpty { prompt.ifEmpty { "Hooks notice" } } },
                            timestampLabel = timestampLabel,
                            runId = runId,
                            createdAtEpochMs = tsMs,
                            seq = seq.takeIf { it > 0L },
                        )
                    } else {
                        ThreadFeedItem(
                            id = reqId, kind = ThreadMessageKind.APPROVAL, authorLabel = "Assistant",
                            body = summary.ifEmpty { context }, timestampLabel = timestampLabel,
                            approval = InlineApprovalPayload(
                                approvalId = reqId, title = summary.ifEmpty { "Approval requested" },
                                command = context.ifEmpty { prompt.ifEmpty { summary } },
                                riskLabel = providerReqKind.ifEmpty { "Review required" },
                                decisionState = InlineDecisionState.PENDING,
                                request = (nestedItem ?: obj).approvalDetails(reqId, context.ifEmpty { prompt.ifEmpty { summary } }),
                            ),
                            runId = runId, createdAtEpochMs = tsMs, seq = seq.takeIf { it > 0L },
                        )
                    }
                }
            }
        }
        return LiveGoatCoreClientItemParser.parseFlatFeedItem(obj, index, timestampLabel, runId, tsMs, readAtMsByInputId)
    }

    /**
     * Reduces markdown and inline HTML to plain words on one line (`N13-306` + P2 thread preview):
     * strips code fences, HTML tags (including truncated trailing tags), closed and truncated
     * markdown links (`[label](url...`), heading/quote/list prefixes, emphasis/code marks, and pipes.
     */
    fun plainLine(markdown: String): String {
        if (markdown.isBlank()) return ""
        return markdown
            .replace(CODE_FENCE_REGEX, " ")
            .replace(HTML_BLOCK_TAG_REGEX, " ")
            .replace(HTML_TAG_REGEX, "")
            .replace(UNCLOSED_HTML_TAG_REGEX, "")
            .replace("&nbsp;", " ")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace(LINK_IMAGE_REGEX, "$1")
            .replace(UNCLOSED_LINK_IMAGE_REGEX, "$1")
            .replace(BLOCK_PREFIX_REGEX, "")
            .replace(EMPHASIS_CODE_REGEX, "")
            .replace('|', ' ')
            .replace(WHITESPACE_REGEX, " ")
            .trim()
    }

    fun extractTimestampMs(obj: JSONObject): Long? {
        val rfc = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("at"))
        if (rfc != null && rfc > 0L) return rfc
        val created = obj.optLong("createdAtMs", 0L)
        if (created > 0L) return created
        val updated = obj.optLong("updatedAtMs", 0L)
        return if (updated > 0L) updated else null
    }

    internal fun formatDurationMs(durationMs: Long): String {
        if (durationMs <= 0L) return ""
        if (durationMs < 1_000L) return "${durationMs}ms"
        val totalSeconds = durationMs / 1_000L
        if (totalSeconds < 60L) return "${totalSeconds}s"
        val minutes = totalSeconds / 60L
        val remSeconds = totalSeconds % 60L
        return if (remSeconds == 0L) "${minutes}m" else "${minutes}m ${remSeconds}s"
    }

    /**
     * RN-parity worklog/fold duration formatter (`packages/goat2-client/src/shared/orchestrationTiming.ts:51`):
     * milliseconds below 1s, tenths of a second (`1.1s`..`9.9s`, clamping `9_950..9_999ms` to `10s`)
     * below 10s, whole seconds below 60s, and `Xm Ys` for minutes.
     */
    internal fun formatWorkLogDurationMs(durationMs: Long): String {
        if (durationMs <= 0L) return ""
        if (durationMs < 1_000L) return "${durationMs}ms"
        if (durationMs < 10_000L) {
            val tenths = (durationMs + 50L) / 100L
            if (tenths >= 100L) return "10s"
            return "${tenths / 10L}.${tenths % 10L}s"
        }
        val totalSeconds = durationMs / 1_000L
        if (totalSeconds < 60L) return "${totalSeconds}s"
        val minutes = totalSeconds / 60L
        val remSeconds = totalSeconds % 60L
        return if (remSeconds == 0L) "${minutes}m" else "${minutes}m ${remSeconds}s"
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private val CODE_FENCE_REGEX = Regex("```[^\\n]*\\n?")
    private val HTML_BLOCK_TAG_REGEX = Regex(
        "</?(?:div|p|br|li|ul|ol|tr|td|th|table|h[1-6]|section|article|header|footer|blockquote|pre|hr)\\b[^>]*>",
        RegexOption.IGNORE_CASE,
    )
    private val HTML_TAG_REGEX = Regex("</?[a-zA-Z!][^>]*>")
    private val UNCLOSED_HTML_TAG_REGEX = Regex("</?[a-zA-Z!][^>]*$")
    private val LINK_IMAGE_REGEX = Regex("!?\\[([^\\]]*)\\]\\([^)]*\\)")
    private val UNCLOSED_LINK_IMAGE_REGEX = Regex("!?\\[([^\\]]*)\\]\\([^)]*$")
    private val BLOCK_PREFIX_REGEX = Regex("^[ \\t]{0,3}(?:#{1,6}\\s+|>\\s?|[-*+]\\s+|\\d+[.)]\\s+)", RegexOption.MULTILINE)
    private val EMPHASIS_CODE_REGEX = Regex("\\*\\*|__|~~|[*`]")
    private val WHITESPACE_REGEX = Regex("\\s+")

    private val IGNORED_LOG_LINE_TYPES = setOf(
        "thread.created", "thread.changed", "run.accepted",
        "item.started", "item.updated", "item.delta",
        "input.delivered", "input.changed", "input.steering", "input.steer_read",
        "input.cancelled", "input.dropped",
        "checkpoint", "goal.updated", "provider.switched",
        "branch.switched", "child.started", "child.reported",
    )
}
