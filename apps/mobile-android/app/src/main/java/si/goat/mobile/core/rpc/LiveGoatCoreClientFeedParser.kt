package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectMobileWireUniFfi
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.InlineApprovalPayload
import si.goat.mobile.features.threads.InlineAskPayload
import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.RequestResponseCapability
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadNotifiedWork
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.WorkStallNoticePayload
import si.goat.mobile.features.threads.asRequest
import si.goat.mobile.features.threads.detail.ThreadHeldInputsParser
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.usageLimitContext
import si.goat.mobile.features.threads.detail.withDelivery
import si.goat.mobile.features.threads.isAnotherRequestThan
import si.goat.mobile.features.threads.joinedRequest
import si.goat.mobile.features.threads.openedApproval
import si.goat.mobile.features.threads.questionDetails
import si.goat.mobile.features.threads.responseCapability

/**
 * Thread log-line parser for `read_page` and live `thread_event` / `thread_event_batch` frames,
 * wired to Rust R-17C `DirectMobileWireUniFfi.projectThreadPageJson` and R-19C assistant
 * suppression with full headless `uniffiStub` parity.
 */
internal object LiveGoatCoreClientFeedParser {
    @Volatile internal var projectThreadPageOverride: ((String, String?) -> String?)? = null

    private const val PAGE_PROJECT_OPTIONS_JSON = """{"order":"newest_first","includeWorkItems":true,"suppressPlaceholders":true}"""

    /** Calls Rust R-17C `wire_project_thread_page_json` (returns null on headless `uniffiStub`). */
    internal fun projectThreadPageViaRust(rawJson: String, optionsJson: String? = PAGE_PROJECT_OPTIONS_JSON): JSONObject? {
        val raw = projectThreadPageOverride?.invoke(rawJson, optionsJson)
            ?: DirectMobileWireUniFfi.projectThreadPageJson(rawJson, optionsJson)
            ?: return null
        return runCatching { JSONObject(raw) }.getOrNull()
    }

    fun parseThreadPage(rawJson: String): ParsedThreadPage {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return ParsedThreadPage(emptyList(), 0L)
        val rustProjected = projectThreadPageViaRust(rawJson)
        val pageObj = root.optJSONObject("page")
        Beta18TurnItemHelpers.recordFoldedTurns(root, pageObj)
        val rustCursors = rustProjected?.optJSONObject("cursors")
        val rustMeta = rustProjected?.optJSONObject("metadata")
        rustMeta?.optJSONObject("todoList")?.let { todoObj ->
            val todoId = todoObj.optNonNullString("itemId").trim()
            val todoSteps = FeedRowFactsParser.planSteps(todoObj.optJSONArray("steps"))
            if (todoId.isNotEmpty() && todoSteps.isNotEmpty()) {
                val todoSeq = todoObj.optLong("seq", -1L).takeIf { it > 0L }
                val todoExplanation = todoObj.optNonNullString("explanation").trim().ifEmpty { null }
                FeedRowFactsStore.recordPlanSteps(todoId, todoSteps, todoExplanation, todoSeq)
            }
        }
        val explicitHasMore: Boolean? = when {
            pageObj != null && pageObj.has("hasMore") && !pageObj.isNull("hasMore") -> pageObj.optBoolean("hasMore", false)
            root.has("hasMore") && !root.isNull("hasMore") -> root.optBoolean("hasMore", false)
            else -> null
        }
        val hasInheritedHistory = root.has("inheritedHistory") || pageObj?.has("inheritedHistory") == true
        val lineArray = root.optJSONArray("lines")
            ?: root.optJSONArray("items")
            ?: pageObj?.optJSONArray("lines")
            ?: pageObj?.optJSONArray("items")
            ?: root.optJSONArray("messages")
            ?: run {
                val emptyMinSeq = rustCursors?.optLong("minSeq", 0L)?.coerceAtLeast(0L) ?: 0L
                val emptyHasMore = when {
                    rustProjected != null && rustProjected.has("hasMore") && (emptyMinSeq > 0L || hasInheritedHistory) ->
                        rustProjected.optBoolean("hasMore", false)
                    explicitHasMore == false -> false
                    explicitHasMore == true -> emptyMinSeq == 0L || emptyMinSeq > 1L
                    else -> emptyMinSeq > 1L
                }
                return ParsedThreadPage(
                    items = emptyList(),
                    maxSeq = rustCursors?.optLong("maxSeq", 0L)?.coerceAtLeast(0L) ?: 0L,
                    minSeq = emptyMinSeq,
                    hasMore = emptyHasMore,
                    oldestSeq = rustCursors?.optLong("oldestSeq", 0L)?.takeIf { it > 0L },
                )
            }

        val threadId = ThreadLogFactsStore.threadIdOf(root, lineArray)
        val array = ThreadItemIds.withRowIds(threadId, lineArray)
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
            val inputId = obj.optNonNullString("inputId").trim().ifEmpty { obj.optNonNullString("id").trim() }
            when (tag) {
                "input.accepted" -> if (inputId.isNotEmpty()) inputHumanByInputId[inputId] = LiveGoatCoreClientItemParser.isHumanInputAccepted(obj)
                "run.started" -> {
                    sawRunLifecycle = true
                    val rid = obj.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) {
                        openRunIds.add(rid)
                        if (tsMs != null && !runStartMsById.containsKey(rid)) runStartMsById[rid] = tsMs
                    }
                    if (tsMs != null && tsMs > 0L) {
                        obj.optJSONArray("inputIds")?.let { ids ->
                            for (k in 0 until ids.length()) ids.optString(k, "").trim().takeIf(String::isNotEmpty)?.let { readAtMsByInputId.putIfAbsent(it, tsMs) }
                        }
                    }
                }
                "run.finished" -> {
                    sawRunLifecycle = true
                    val rid = obj.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) { openRunIds.remove(rid); if (tsMs != null) runFinishMsById[rid] = tsMs }
                    else openRunIds.clear()
                }
                "request.opened" -> {
                    val reqId = obj.optNonNullString("requestId").trim()
                    val itemId = obj.optNonNullString("itemId").trim()
                    if (reqId.isNotEmpty() && itemId.isNotEmpty()) hostRequestIdByItemId[itemId] = reqId
                }
                "input.delivered" -> if (inputId.isNotEmpty()) {
                    val outcome = obj.optNonNullString("outcome")
                    if (outcome.equals("refused", ignoreCase = true)) suppressedInputIds.add(inputId)
                    else if (outcome.equals("accepted", ignoreCase = true) && tsMs != null && tsMs > 0L) readAtMsByInputId.putIfAbsent(inputId, tsMs)
                }
                "input.steer_read" -> if (inputId.isNotEmpty() && tsMs != null && tsMs > 0L) readAtMsByInputId.putIfAbsent(inputId, tsMs)
                "input.cancelled", "input.dropped" -> if (inputId.isNotEmpty()) suppressedInputIds.add(inputId)
                "input.changed" -> if (obj.optBoolean("cancelled", false) && inputId.isNotEmpty()) suppressedInputIds.add(inputId)
                "item.completed" -> {
                    val nested = obj.optJSONObject("item")
                    if (nested != null && nested.optNonNullString("type").equals("user_message", ignoreCase = true)) {
                        nested.optNonNullString("messageId").trim().takeIf(String::isNotEmpty)?.let(coveredInputIds::add)
                        nested.optNonNullString("id").trim().takeIf(String::isNotEmpty)?.let(coveredInputIds::add)
                    }
                }
            }
        }

        val lines = (0 until array.length()).mapNotNull(array::optJSONObject)
        ThreadLogNotes.record(threadId, lines, isPage = true)
        val deliveries = ThreadLogFactsStore.record(threadId, lines)
        ThreadLogFactsStore.outcomesFor(threadId).let { known ->
            suppressedInputIds += known.withdrawnInputIds
            known.readAtMsByInputId.forEach(readAtMsByInputId::putIfAbsent)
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
                val inputId = obj.optNonNullString("inputId").trim().ifEmpty { obj.optNonNullString("id").trim() }
                if (inputId.isNotEmpty() && (inputId in coveredInputIds || inputId in suppressedInputIds)) continue
            }
            if (tag == "request.resolved") { applyRequestResolution(obj, result); continue }
            parseLogLine(obj, i, hostRequestIdByItemId, runStartMsById, inputHumanByInputId, readAtMsByInputId)?.let {
                insertOrDeduplicateDecisionItem(it.withDelivery(deliveries), result, prepend = false)
            }
        }

        val rustBoundaries = rustMeta?.optJSONArray("runBoundaries")?.let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val b = arr.optJSONObject(i) ?: continue
                    val rid = b.optNonNullString("runId").trim().ifEmpty { continue }
                    val startMs = if (b.has("startedAtMs") && !b.isNull("startedAtMs")) b.optLong("startedAtMs") else null
                    val finishMs = if (b.has("finishedAtMs") && !b.isNull("finishedAtMs")) b.optLong("finishedAtMs") else null
                    add(ThreadRunBoundary(rid, startMs, finishMs))
                }
            }
        }?.takeIf { it.isNotEmpty() }

        val boundaries = rustBoundaries ?: LinkedHashSet<String>().apply { addAll(runStartMsById.keys); addAll(runFinishMsById.keys) }
            .map { rid -> ThreadRunBoundary(rid, runStartMsById[rid], runFinishMsById[rid]) }
        val effectiveHasOpenRun = rustMeta?.takeIf { it.has("hasOpenRun") }?.optBoolean("hasOpenRun") ?: openRunIds.isNotEmpty()
        val effectiveSawLifecycle = rustMeta?.takeIf { it.has("sawRunLifecycle") }?.optBoolean("sawRunLifecycle") ?: sawRunLifecycle
        val orderedNewestFirst = mergeFeedItemsNewestFirst(emptyList(), result, evictStreamingPlaceholders = !effectiveHasOpenRun)
        val foldProjection = ThreadHeldInputsParser.parsePageFoldAndResends(array)
        val resolvedMinSeq = rustCursors?.takeIf { it.has("minSeq") && !it.isNull("minSeq") }?.optLong("minSeq", 0L)?.takeIf { it > 0L }
            ?: if (minSeq < Long.MAX_VALUE) minSeq else 0L
        val resolvedMaxSeq = rustCursors?.takeIf { it.has("maxSeq") && !it.isNull("maxSeq") }?.optLong("maxSeq", 0L)?.takeIf { it > 0L }
            ?: maxSeq
        val resolvedOldestSeq = rustCursors?.takeIf { it.has("oldestSeq") && !it.isNull("oldestSeq") }?.optLong("oldestSeq", 0L)?.takeIf { it > 0L }
            ?: resolvedMinSeq.takeIf { it > 0L }
        val hasMore = when {
            rustProjected != null && rustProjected.has("hasMore") && (resolvedMinSeq > 0L || hasInheritedHistory) ->
                rustProjected.optBoolean("hasMore", false)
            explicitHasMore == false -> false
            explicitHasMore == true -> resolvedMinSeq == 0L || resolvedMinSeq > 1L
            else -> resolvedMinSeq > 1L
        }
        return ParsedThreadPage(
            items = orderedNewestFirst,
            maxSeq = resolvedMaxSeq,
            minSeq = resolvedMinSeq,
            hasMore = hasMore,
            runBoundaries = boundaries,
            sawRunLifecycle = effectiveSawLifecycle,
            hasOpenRun = effectiveHasOpenRun,
            oldestSeq = resolvedOldestSeq,
            pendingResends = foldProjection.pendingResends,
            foldApprovals = foldProjection.pendingApprovals,
            foldUserInputs = foldProjection.pendingUserInputs,
        )
    }

    fun mergeFeedItemsNewestFirst(
        existingNewestFirst: List<ThreadFeedItem>,
        incomingChronological: List<ThreadFeedItem>,
        evictStreamingPlaceholders: Boolean = false,
    ): List<ThreadFeedItem> {
        val working = existingNewestFirst.asReversed().toMutableList()
        if (evictStreamingPlaceholders) {
            working.removeAll { it.id.startsWith("stream-") }
            for (i in working.indices) if (working[i].isStreaming) working[i] = working[i].copy(isStreaming = false)
        }
        for (item in incomingChronological) {
            if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming) {
                working.removeAll { it.id.startsWith("stream-") && it.id != item.id }
            }
            insertOrDeduplicateDecisionItem(item, working, prepend = false)
        }
        val indexed = RunEndRows.withoutRepeatedErrors(working).withIndex().toList()
        if (indexed.none { (it.value.seq ?: 0L) > 0L }) return indexed.map { it.value }.asReversed()
        val anchoredSeq = LongArray(indexed.size)
        var lastKnown = 0L
        for (i in indexed.indices) {
            val s = indexed[i].value.seq ?: 0L
            if (s > 0L) { lastKnown = s; anchoredSeq[i] = s } else anchoredSeq[i] = lastKnown
        }
        return indexed.sortedWith(
            compareBy<IndexedValue<ThreadFeedItem>> { anchoredSeq[it.index] }
                .thenBy { it.value.seq ?: Long.MAX_VALUE }
                .thenBy { it.index },
        ).map { it.value }.asReversed()
    }

    fun applyRequestResolution(obj: JSONObject, target: MutableList<ThreadFeedItem>) {
        val reqId = obj.optNonNullString("requestId").trim()
        if (reqId.isEmpty()) return
        val outcome = obj.optNonNullString("outcome").lowercase()
        val seq = obj.optLong("seq", 0L)
        for (j in target.indices) {
            val existing = target[j]
            // The answer to an older request that had the same id.
            if (seq > 0L && (existing.seq ?: 0L) > seq) continue
            if (existing.approval?.approvalId == reqId) {
                val decision = when (outcome) {
                    "accept", "acceptforsession", "acceptalways", "approved", "saved", "resend" -> InlineDecisionState.APPROVED
                    "decline", "denied", "expired", "cancelled", "cancel", "withdrawn", "dropped" -> InlineDecisionState.DENIED
                    else -> existing.approval.decisionState
                }
                target[j] = existing.copy(approval = existing.approval.copy(decisionState = decision))
            }
            if (existing.ask?.askId == reqId) {
                // A text that comes with such an outcome says why it was closed. Nobody answered it.
                val isWithdrawn = outcome in WITHDRAWN_OUTCOMES
                val answer = if (isWithdrawn) DISMISSED else formatResolvedAnswer(obj, outcome, existing.ask)
                if (answer != null) target[j] = existing.copy(ask = existing.ask.copy(selectedAnswer = answer, isWithdrawn = isWithdrawn))
            }
        }
    }

    const val DISMISSED = "Dismissed"
    private val WITHDRAWN_OUTCOMES = setOf("cancel", "cancelled", "withdrawn", "expired", "dismissed")

    fun formatResolvedAnswer(obj: JSONObject, outcome: String, ask: InlineAskPayload? = null): String? {
        obj.optJSONObject("answers")?.takeIf { it.length() > 0 }?.let { answersObj ->
            val parts = buildList {
                // In the order of the questions, whatever order the computer wrote them in.
                for (key in ask?.questions.orEmpty().map { it.id }.filter(answersObj::has) + answersObj.keys().asSequence().filter { key -> ask?.questions.orEmpty().none { it.id == key } }) {
                    val values = answersObj.optJSONArray(key)
                    val v = if (values == null) answersObj.optNonNullString(key).trim()
                    else (0 until values.length()).joinToString(", ") { values.optString(it) }
                    if (v.isNotEmpty()) add(v)
                }
            }
            if (parts.isNotEmpty()) return parts.joinToString(", ")
            if (ask?.questions.orEmpty().any { question -> question.options.any { it.value == "" } }) return ""
        }
        obj.optNonNullString("text").trim().takeIf(String::isNotEmpty)?.let { return it }
        obj.optNonNullString("optionId").trim().takeIf(String::isNotEmpty)?.let { optionId ->
            val mappedLabel = ask?.optionIdToLabel?.get(optionId)
                ?.takeIf { label -> ask.optionIdToLabel.values.count { it == label } == 1 }
                ?: ask?.questions?.asSequence()?.flatMap { it.options.asSequence() }
                    ?.firstOrNull { it.value == optionId || it.label == optionId }?.label
            return mappedLabel?.takeIf(String::isNotBlank) ?: optionId
        }
        return when (outcome) {
            in WITHDRAWN_OUTCOMES -> DISMISSED
            "saved" -> "Saved"
            "resend" -> "Resent"
            "dropped" -> "Dropped"
            "answered", "decided" -> "Answered"
            else -> null
        }
    }

    /**
     * The item of a question and its request come apart while a turn runs, in any order. Items are counted anew in every turn, so without the
     * turn of both only the same words join them. An answer to the wrong request is worse than two cards.
     */
    private fun ThreadFeedItem.asksSameAs(other: ThreadFeedItem): Boolean {
        val mine = ask ?: return false
        val theirs = other.ask ?: return false
        val itemId = mine.itemId?.removeSuffix("@$runId")
        if (itemId == null || itemId != theirs.itemId?.removeSuffix("@${other.runId}") || (!mine.isItemOnly && !theirs.isItemOnly)) return false
        if (runId != null && other.runId != null) return runId == other.runId
        fun InlineAskPayload.words() = asRequest().questions.map { question -> question.question.trim() to question.options.map { it.label.trim() to it.value } }
        return mine.selectedAnswer == null && theirs.selectedAnswer == null && mine.words() == theirs.words()
    }

    /** The item of an approval and its request, in any order. Only the turn and the item together name it: every turn counts its items anew. */
    private fun ThreadFeedItem.approvesSameAs(other: ThreadFeedItem): Boolean {
        val mine = approval ?: return false
        val theirs = other.approval ?: return false
        if (!mine.isItemOnly && !theirs.isItemOnly || runId == null || runId != other.runId) return false
        return mine.itemId != null && mine.itemId.removeSuffix("@$runId") == theirs.itemId?.removeSuffix("@$runId")
    }

    /** Another request can have the id of [item]. The older one of the two goes, and this is false when that is [item]. */
    private fun MutableList<ThreadFeedItem>.makeRoomFor(item: ThreadFeedItem, prepend: Boolean, hasItsId: (ThreadFeedItem) -> Boolean): Boolean {
        val at = indexOfFirst { hasItsId(it) && it.isAnotherRequestThan(item) }
        if (at < 0) return true
        if (prepend || (item.seq ?: 0L) in 1L until (this[at].seq ?: 0L)) return false
        removeAt(at)
        return true
    }

    fun insertOrDeduplicateDecisionItem(item: ThreadFeedItem, target: MutableList<ThreadFeedItem>, prepend: Boolean) {
        item.approval?.approvalId?.let { apprId ->
            if (!target.makeRoomFor(item, prepend) { it.approval?.approvalId == apprId }) return
            val idx = target.indexOfFirst { it.approval?.approvalId == apprId || it.approvesSameAs(item) }
            if (idx >= 0) {
                val existing = target[idx]
                val existingAppr = existing.approval
                val nextAppr = item.approval
                // The id of the request, never the one of the item that stood for it.
                val requestId = existingAppr?.takeIf { !it.isItemOnly }?.approvalId ?: apprId
                val mergedAppr = InlineApprovalPayload(
                    approvalId = requestId,
                    itemId = nextAppr.itemId ?: existingAppr?.itemId,
                    isItemOnly = nextAppr.isItemOnly && existingAppr?.isItemOnly != false,
                    request = (existingAppr?.joinedRequest(nextAppr) ?: nextAppr.request)?.copy(requestId = requestId),
                    title = existingAppr?.title?.takeIf { it.isNotBlank() && it != "Approval requested" } ?: nextAppr.title,
                    command = if ((existingAppr?.command?.length ?: 0) >= nextAppr.command.length) existingAppr?.command ?: nextAppr.command else nextAppr.command,
                    riskLabel = existingAppr?.riskLabel ?: nextAppr.riskLabel,
                    decisionState = if (nextAppr.decisionState != InlineDecisionState.PENDING) nextAppr.decisionState else existingAppr?.decisionState ?: InlineDecisionState.PENDING,
                )
                target[idx] = existing.copy(
                    id = if (existing.id == existingAppr?.approvalId) requestId else existing.id,
                    body = if (existing.body.length >= item.body.length) existing.body else item.body,
                    approval = mergedAppr,
                    runId = existing.runId ?: item.runId,
                    createdAtEpochMs = existing.createdAtEpochMs ?: item.createdAtEpochMs,
                )
                return
            }
        }
        item.ask?.askId?.let { askId ->
            if (!target.makeRoomFor(item, prepend) { it.ask?.askId == askId }) return
            val idx = target.indexOfFirst { it.ask?.askId == askId || it.asksSameAs(item) }
            if (idx >= 0) {
                val existing = target[idx]
                val existingAsk = existing.ask
                val nextAsk = item.ask
                // The id of the request, never the one of the item that stood for it.
                val requestId = existingAsk?.takeIf { !it.isItemOnly }?.askId ?: askId
                val mergedAsk = InlineAskPayload(
                    askId = requestId,
                    itemId = existingAsk?.itemId ?: nextAsk.itemId,
                    isItemOnly = nextAsk.isItemOnly && existingAsk?.isItemOnly != false,
                    itemOnlyId = nextAsk.itemOnlyId ?: existingAsk?.itemOnlyId ?: existingAsk?.askId?.takeIf { existingAsk.isItemOnly && !nextAsk.isItemOnly },
                    isSummaryOnly = nextAsk.isSummaryOnly && existingAsk?.isSummaryOnly != false,
                    questions = nextAsk.questions.ifEmpty { existingAsk?.questions.orEmpty() },
                    capability = if (existingAsk?.capability == RequestResponseCapability.NOT_RESUMABLE) existingAsk.capability else nextAsk.capability,
                    question = if (nextAsk.question.length > (existingAsk?.question?.length ?: 0) && nextAsk.question != "Input requested") nextAsk.question else existingAsk?.question ?: nextAsk.question,
                    options = if (nextAsk.options.size >= (existingAsk?.options?.size ?: 0)) nextAsk.options else existingAsk?.options.orEmpty(),
                    selectedAnswer = nextAsk.selectedAnswer ?: existingAsk?.selectedAnswer,
                    isWithdrawn = if (nextAsk.selectedAnswer != null) nextAsk.isWithdrawn else existingAsk?.isWithdrawn == true,
                    questionId = nextAsk.questionId.takeIf { it.isNotBlank() && it != askId && it != requestId } ?: existingAsk?.questionId ?: askId,
                    allowCustomAnswer = (existingAsk?.takeIf { it.questions.isNotEmpty() || nextAsk.questions.isEmpty() } ?: nextAsk).allowCustomAnswer,
                    dismissible = (existingAsk?.dismissible == true) || nextAsk.dismissible,
                    optionIdToLabel = existingAsk?.optionIdToLabel.orEmpty() + nextAsk.optionIdToLabel,
                    isDecision = nextAsk.isDecision || existingAsk?.isDecision == true,
                )
                target[idx] = existing.copy(
                    id = if (existing.id == existingAsk?.askId) requestId else existing.id,
                    body = if (existing.body.length >= item.body.length) existing.body else item.body,
                    ask = mergedAsk,
                    runId = existing.runId ?: item.runId,
                    createdAtEpochMs = existing.createdAtEpochMs ?: item.createdAtEpochMs,
                )
                return
            }
        }
        if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming && item.body.isNotBlank()) {
            val normBody = item.body.trim()
            val mirrorIdx = target.indexOfLast { existing ->
                existing.kind == ThreadMessageKind.ASSISTANT && !existing.isStreaming && existing.id != item.id &&
                    existing.runId != null && existing.runId == item.runId && existing.body.trim() == normBody &&
                    (existing.id.startsWith("notified-") || item.id.startsWith("notified-"))
            }
            if (mirrorIdx >= 0) {
                if (target[mirrorIdx].id.startsWith("notified-") && !item.id.startsWith("notified-")) target[mirrorIdx] = item
                return
            }
        }
        val sameIdIdx = target.indexOfLast { it.id == item.id }
        if (sameIdIdx >= 0) {
            val existing = target[sameIdIdx]
            // Older paginated history or lower seq must not regress a newer item (e.g., `todo_list` across reloads).
            val incomingOlder = prepend || (item.seq != null && existing.seq != null && item.seq < existing.seq)
            if (incomingOlder) {
                target[sameIdIdx] = ThreadPageMerge.withReportUpload(existing, item)
                return
            }
            val newer = ThreadPageMerge.withReportUpload(item, existing)
            val preservedReadAt = newer.readAtEpochMs ?: existing.readAtEpochMs
            target[sameIdIdx] = if (preservedReadAt != newer.readAtEpochMs) newer.copy(readAtEpochMs = preservedReadAt) else newer
        } else if (prepend) target.add(0, item) else target.add(item)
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
        if (lineType in IGNORED_LOG_LINE_TYPES || lineType == "run.started") return null
        val seq = obj.optLong("seq", 0L)
        val itemSeq = seq.takeIf { it > 0L }
        val tsMs = extractTimestampMs(obj)
        val runId = obj.optNonNullString("runId").trim().ifEmpty { null }
        val timestampLabel = obj.optNonNullString("timestampLabel").ifBlank {
            if (tsMs != null && tsMs > 0L) LiveGoatCoreClientProjections.formatRelativeTime(tsMs) else "now"
        }
        return when (lineType) {
            "run.finished" -> RunEndRows.of(obj, itemSeq, timestampLabel, tsMs)
            "session.cleared" -> {
                val explicitId = obj.optNonNullString("id").trim()
                val clearedId = when {
                    explicitId.startsWith("session_cleared:") -> explicitId
                    obj.optNonNullString("reason").trim().equals("bot_session_reset", ignoreCase = true) ->
                        "session_cleared:bot_session_reset:${if (seq > 0L) seq else index}"
                    else -> "session_cleared:${if (seq > 0L) seq else index}"
                }
                ThreadFeedItem(
                    id = clearedId, kind = ThreadMessageKind.SYSTEM, authorLabel = "System",
                    body = if (clearedId.startsWith("session_cleared:bot_session_reset:")) "Bot session reset" else "Context cleared",
                    timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                )
            }
            "user.notified" -> {
                val notifyKind = obj.optNonNullString("kind").trim().lowercase()
                val text = obj.optNonNullString("text").trim()
                val stallObj = obj.optJSONObject("stall")
                if (stallObj == null && (text.isEmpty() || ThreadInternalDeliveryClassifier.isSuppressedAssistantMessage(text, streaming = false))) {
                    null
                } else {
                    val itemId = obj.optNonNullString("id").ifBlank { if (seq > 0L) "notified-seq-$seq" else "notified-$index" }
                    val source = obj.optNonNullString("source").trim().lowercase().ifEmpty { null }
                    if (notifyKind == "notice" || stallObj != null) {
                        val stallPayload = stallObj?.optNonNullString("threadId")?.trim()?.takeIf(String::isNotEmpty)?.let { tid ->
                            WorkStallNoticePayload(tid, stallObj.optNonNullString("runId").trim().ifEmpty { null }, stallObj.optNonNullString("lastActivityAt").trim().ifEmpty { null })
                        }
                        ThreadFeedItem(itemId, ThreadMessageKind.SYSTEM, "System", text.ifEmpty { "Worker stalled" }, timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq, stallNotice = stallPayload, source = source)
                    } else {
                        ThreadFeedItem(
                            itemId, ThreadMessageKind.ASSISTANT, "Assistant", text, timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                            isNotificationAck = notifyKind == "ack", source = source, work = obj.optJSONObject("work")?.let(::notifiedWork),
                            hostMessageId = if (seq > 0L) "notify:$seq" else null,
                        )
                    }
                }
            }
            "item.completed" -> obj.optJSONObject("item")?.let { itemObj ->
                LiveGoatCoreClientItemParser.parseCompletedTurnItem(
                    itemObj, seq, index, timestampLabel, runId, tsMs, hostRequestIdByItemId, runStartMsById, inputHumanByInputId, readAtMsByInputId,
                )
            }
            "request.opened" -> parseRequestOpenedLine(obj, seq, itemSeq, index, timestampLabel, runId, tsMs)
            else -> LiveGoatCoreClientItemParser.parseFlatFeedItem(obj, index, timestampLabel, runId, tsMs, readAtMsByInputId)
        }
    }

    private fun notifiedWork(work: JSONObject): ThreadNotifiedWork? {
        fun text(key: String) = work.optNonNullString(key).trim().ifEmpty { null }
        val kind = text("kind") ?: return null
        return ThreadNotifiedWork(kind, text("title").orEmpty(), text("state").orEmpty(), text("threadId"), text("runId"), text("taskId"))
    }

    private fun parseRequestOpenedLine(
        obj: JSONObject, seq: Long, itemSeq: Long?, index: Int, timestampLabel: String, runId: String?, tsMs: Long?,
    ): ThreadFeedItem? {
        val reqId = obj.optNonNullString("requestId").ifBlank { if (seq > 0L) "seq-$seq" else "req-$index" }
        val reqKind = obj.optNonNullString("kind").ifBlank { "approval" }.lowercase()
        val summary = obj.optNonNullString("summary").trim()
        val context = obj.optNonNullString("context").trim()
        val nestedItem = obj.optJSONObject("item")
        return when (reqKind) {
            "secret" -> {
                val s = obj.optJSONObject("secret") ?: nestedItem?.optJSONObject("secret")
                si.goat.mobile.features.secrets.SecretRequestFactsStore.remember(obj.optNonNullString("requestId"), s)
                val body = summary.ifEmpty { s?.optNonNullString("label").orEmpty().trim().ifEmpty { s?.optNonNullString("reason").orEmpty().trim() }.ifEmpty { context.ifEmpty { "Secret requested" } } }
                ThreadFeedItem(reqId, ThreadMessageKind.SYSTEM, "Secret request", body, timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq)
            }
            "handoff" -> {
                val loc = (obj.optJSONObject("handoff") ?: nestedItem?.optJSONObject("handoff"))?.optNonNullString("location").orEmpty().trim()
                ThreadFeedItem(reqId, ThreadMessageKind.SYSTEM, "Handoff", summary.ifEmpty { context.ifEmpty { loc.ifEmpty { "Handoff requested" } } }, timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq)
            }
            "usage_limit" -> {
                val said = usageLimitContext(context)
                val msg = summary.ifEmpty { said.ifEmpty { "Usage limit reached." } }
                ThreadFeedItem(
                    reqId, ThreadMessageKind.TOOL, "Error", "", timestampLabel,
                    toolCall = ToolCallPayload(
                        toolName = "error", commandOrPath = "", summary = msg, outputPreview = said.ifEmpty { msg },
                        status = ToolCallStatus.FAILED, durationLabel = "", itemType = "error", isSevereError = true, isUsageLimit = true,
                    ),
                    runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                )
            }
            "resend" -> null
            "question", "decision" -> {
                val q0 = nestedItem?.optJSONArray("questions")?.optJSONObject(0) ?: (obj.optJSONArray("questions") ?: obj.optJSONArray("restartQuestions"))?.optJSONObject(0)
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
                ThreadFeedItem(
                    id = reqId, kind = ThreadMessageKind.ASK, authorLabel = "Assistant", body = summary.ifEmpty { context }, timestampLabel = timestampLabel,
                    ask = InlineAskPayload(
                        askId = reqId,
                        question = summary.ifEmpty { context.ifEmpty { q0?.optNonNullString("question").orEmpty().ifBlank { "Input requested" } } },
                        options = LiveGoatCoreClientItemParser.extractAskOptions(rawOptsArr),
                        selectedAnswer = null,
                        questionId = q0?.optNonNullString("id")?.trim()?.ifEmpty { null } ?: reqId,
                        allowCustomAnswer = q0?.optBoolean("allowCustomAnswer", true) ?: true,
                        dismissible = obj.optBoolean("dismissible", nestedItem?.optBoolean("dismissible", false) ?: false),
                        questions = nestedItem?.questionDetails().orEmpty().ifEmpty { obj.questionDetails() },
                        capability = if (obj.has("responseCapability")) obj.responseCapability() else (nestedItem ?: obj).responseCapability(),
                        optionIdToLabel = idToLabel,
                        isDecision = reqKind == "decision",
                        itemId = obj.optNonNullString("itemId").trim().ifEmpty { null },
                        isSummaryOnly = q0?.optNonNullString("id").isNullOrBlank(),
                    ),
                    runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                )
            }
            else -> {
                val providerReqKind = (nestedItem ?: obj).optNonNullString("requestKind").trim().lowercase()
                val prompt = nestedItem?.optNonNullString("prompt").orEmpty().trim()
                if (providerReqKind == "codex-hooks") {
                    ThreadFeedItem(reqId, ThreadMessageKind.SYSTEM, "System", summary.ifEmpty { context.ifEmpty { prompt.ifEmpty { "Hooks notice" } } }, timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = itemSeq)
                } else {
                    val cmd = context.ifEmpty { prompt.ifEmpty { summary } }
                    ThreadFeedItem(
                        id = reqId, kind = ThreadMessageKind.APPROVAL, authorLabel = "Assistant", body = summary.ifEmpty { context }, timestampLabel = timestampLabel,
                        approval = InlineApprovalPayload(
                            approvalId = reqId, title = summary.ifEmpty { "Approval requested" }, command = cmd,
                            riskLabel = providerReqKind.ifEmpty { "Review required" }, decisionState = InlineDecisionState.PENDING,
                            requestKind = if (reqKind == "signin") "sign-in" else "permission",
                            request = obj.openedApproval(reqId), itemId = obj.optNonNullString("itemId").trim().ifEmpty { null },
                        ),
                        runId = runId, createdAtEpochMs = tsMs, seq = itemSeq,
                    )
                }
            }
        }
    }

    /** Reduces markdown and inline HTML to plain words on one line (`N13-306`). */
    fun plainLine(markdown: String): String {
        if (markdown.isBlank()) return ""
        return InlineMarkScanner.strip(markdown)
            .replace(CODE_FENCE_REGEX, " ")
            .replace(HTML_BLOCK_TAG_REGEX, " ")
            .replace(HTML_TAG_REGEX, "")
            .replace(UNCLOSED_HTML_TAG_REGEX, "")
            .replace("&nbsp;", " ").replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
            .replace(LINK_IMAGE_REGEX, "$1").replace(UNCLOSED_LINK_IMAGE_REGEX, "$1")
            .replace(BLOCK_PREFIX_REGEX, "").replace(EMPHASIS_CODE_REGEX, "")
            .replace('|', ' ').replace(WHITESPACE_REGEX, " ").trim()
    }

    /**
     * The line that stands for a thought: the first [THOUGHT_LINE_CHARS] characters of [plainLine]. Every piece of a running thought asks for
     * it, so only the start of a long [text] is read, and only once. When that gives too little, for example because it is all markup, the
     * whole text is read.
     */
    fun thoughtLine(text: String): String {
        if (text.length > THOUGHT_HEAD_CHARS) {
            lastThought?.let { (head, line) -> if (text.startsWith(head)) return line }
            val head = text.substring(0, THOUGHT_HEAD_CHARS)
            // An open "[" can be a link whose end was cut off.
            val open = head.lastIndexOf('[')
            val line = plainLine(if (open > head.lastIndexOf(']')) head.substring(0, open) else head)
            if (line.length >= THOUGHT_LINE_CHARS + THOUGHT_CUT_CHARS) return line.take(THOUGHT_LINE_CHARS).also { lastThought = head to it }
        }
        return plainLine(text).take(THOUGHT_LINE_CHARS)
    }

    fun extractTimestampMs(obj: JSONObject): Long? {
        LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("at"))?.takeIf { it > 0L }?.let { return it }
        obj.optLong("createdAtMs", 0L).takeIf { it > 0L }?.let { return it }
        return obj.optLong("updatedAtMs", 0L).takeIf { it > 0L }
    }

    internal fun formatDurationMs(durationMs: Long): String = when {
        durationMs <= 0L -> ""
        durationMs < 1_000L -> "${durationMs}ms"
        durationMs < 60_000L -> "${durationMs / 1_000L}s"
        else -> {
            val s = durationMs / 1_000L
            if (s % 60L == 0L) "${s / 60L}m" else "${s / 60L}m ${s % 60L}s"
        }
    }

    /** RN-parity worklog/fold duration formatter (`packages/goat2-client/src/shared/orchestrationTiming.ts:51`). */
    internal fun formatWorkLogDurationMs(durationMs: Long): String = when {
        durationMs <= 0L -> ""
        durationMs < 1_000L -> "${durationMs}ms"
        durationMs < 10_000L -> {
            val tenths = (durationMs + 50L) / 100L
            if (tenths >= 100L) "10s" else "${tenths / 10L}.${tenths % 10L}s"
        }
        else -> formatDurationMs(durationMs)
    }

    private const val THOUGHT_LINE_CHARS = 120
    private const val THOUGHT_HEAD_CHARS = 2_000
    /** The longest start of a tag, an entity or a heading that shows as text when the rest is cut off. */
    private const val THOUGHT_CUT_CHARS = 8
    /** The start of the thought that was read last, and its line. */
    @Volatile private var lastThought: Pair<String, String>? = null
    private val CODE_FENCE_REGEX = Regex("```[^\\n]*\\n?")
    private val HTML_BLOCK_TAG_REGEX = Regex("</?(?:div|p|br|li|ul|ol|tr|td|th|table|h[1-6]|section|article|header|footer|blockquote|pre|hr)\\b[^>]*>", RegexOption.IGNORE_CASE)
    private val HTML_TAG_REGEX = Regex("</?[a-zA-Z!][^>]*>")
    private val UNCLOSED_HTML_TAG_REGEX = Regex("</?[a-zA-Z!][^>]*$")
    private val LINK_IMAGE_REGEX = Regex("!?\\[([^\\]]*)\\]\\([^)]*\\)")
    private val UNCLOSED_LINK_IMAGE_REGEX = Regex("!?\\[([^\\]]*)\\]\\([^)]*$")
    private val BLOCK_PREFIX_REGEX = Regex("^[ \\t]{0,3}(?:#{1,6}\\s+|>\\s?|[-*+]\\s+|\\d+[.)]\\s+)", RegexOption.MULTILINE)
    private val EMPHASIS_CODE_REGEX = Regex("\\*\\*|__|~~|[*`]")
    private val WHITESPACE_REGEX = Regex("\\s+")
    private val IGNORED_LOG_LINE_TYPES = setOf(
        "thread.created", "thread.changed", "run.accepted", "item.started", "item.updated", "item.delta",
        "input.delivered", "input.changed", "input.steering", "input.steer_read", "input.cancelled", "input.dropped",
        "checkpoint", "goal.updated", "provider.switched", "branch.switched", "child.started", "child.reported",
    )
}
