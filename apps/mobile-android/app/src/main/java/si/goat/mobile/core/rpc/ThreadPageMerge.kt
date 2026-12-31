package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.isAnotherRequestThan
import si.goat.mobile.features.threads.joinedRequest

/** Puts a fresh newest page over the rows a thread already shows, when the two touch. */
internal object ThreadPageMerge {
    private const val COPY_ID_PREFIX = "notified-"

    /** The provider may repeat a person's pasted report on a different page from its accepted input. */
    fun withReportUploads(rows: List<ThreadFeedItem>, otherPage: List<ThreadFeedItem>): List<ThreadFeedItem> {
        if (rows.none { it.isInternalDelivery && it.body.trimStart().startsWith("<remote_reports>") }) return rows
        val uploads = otherPage.filter { it.kind == ThreadMessageKind.USER && it.attachments.isNotEmpty() }.associateBy { it.id }
        return if (uploads.isEmpty()) rows else rows.map { row -> withReportUpload(row, uploads[row.id]) }
    }

    fun withReportUpload(row: ThreadFeedItem, original: ThreadFeedItem?): ThreadFeedItem {
        if (original?.kind != ThreadMessageKind.USER || !row.isInternalDelivery || row.recordedSenderThreadId != null ||
            original.attachments.isEmpty() || row.id != original.id || row.body != original.body || !row.body.trimStart().startsWith("<remote_reports>")
        ) return row
        return original.copy(seq = row.seq, runId = row.runId ?: original.runId, readAtEpochMs = row.readAtEpochMs ?: original.readAtEpochMs)
    }

    /**
     * Newest first. The page decides about the lines it covers. Around it stay the older rows, and what is newer than the page: a
     * line that arrived while the page was on its way, or a row that [stays] because it still runs and has no place in the log yet.
     */
    fun items(
        page: ParsedThreadPage, shown: List<ThreadFeedItem>, freshIds: Set<String>, threadId: String, stays: (ThreadFeedItem) -> Boolean,
    ): List<ThreadFeedItem> {
        val rest = shown.filterNot { it.id in freshIds }
        val oldest = page.oldestSeq ?: page.minSeq
        val newer = rest.filter { row -> row.seq?.takeIf { it > 0L }?.let { it > page.maxSeq } ?: stays(row) }
        val older = rest.filter { row -> (row.seq ?: 0L) in 1L until oldest }
        val rows = withoutCopies(newer + withKnownText(page.items, shown) + older).withoutAskedAnew(threadId).toMutableList()
        // An older request can be answered on the new page.
        ThreadLogFactsStore.outcomesFor(threadId).resolutions.forEach { LiveGoatCoreClientFeedParser.applyRequestResolution(it, rows) }
        return rows
    }

    /**
     * The page without a request whose id a newer one has. The newer one is in the log, or its row in [shown] came live after the page was
     * written. An answered request goes too: its row would take the place of the newer one.
     */
    fun withoutOlderRequests(page: ParsedThreadPage, shown: List<ThreadFeedItem>, threadId: String): ParsedThreadPage {
        val live = shown.filter { (it.approval != null || it.ask != null) && (it.seq ?: 0L) > page.maxSeq }.associateBy { it.id }
        val rows = page.items.withoutAskedAnew(threadId).filterNot { row -> live[row.id]?.isAnotherRequestThan(row) == true }
        return if (rows.size == page.items.size) page else page.copy(items = rows)
    }

    /** A page can begin between the item of an approval and its request. The text that a row showed already stays. */
    private fun withKnownText(page: List<ThreadFeedItem>, shown: List<ThreadFeedItem>): List<ThreadFeedItem> {
        if (page.none { it.approval?.request?.canLoadWhole == true }) return page
        val known = shown.filter { it.approval?.request?.canLoadWhole == false }.associateBy { it.approval?.approvalId }
        return page.map { row ->
            val approval = row.approval?.takeIf { it.request?.canLoadWhole == true } ?: return@map row
            val text = known[approval.approvalId]?.takeUnless { it.isAnotherRequestThan(row) }?.approval ?: return@map row
            row.copy(approval = approval.copy(request = approval.joinedRequest(text)))
        }
    }

    /**
     * The computer logs the reply of a turn and then a copy of it for the person ("user.notified"). On one page the copy is left out. On two
     * pages each has an id of its own, so the two are found by their turn and their words.
     */
    fun withoutCopies(rows: List<ThreadFeedItem>): List<ThreadFeedItem> {
        fun ThreadFeedItem.isReply() = kind == ThreadMessageKind.ASSISTANT && !isStreaming && runId != null && body.isNotBlank()
        fun ThreadFeedItem.isCopy() = id.startsWith(COPY_ID_PREFIX) && isReply()
        val turns = rows.mapNotNullTo(HashSet()) { row -> row.runId.takeIf { row.isCopy() } }
        if (turns.isEmpty()) return rows
        val replies = rows.mapNotNullTo(HashSet()) { row -> (row.runId to row.body.trim()).takeIf { row.runId in turns && row.isReply() && !row.isCopy() } }
        return if (replies.isEmpty()) rows else rows.filterNot { it.isCopy() && (it.runId to it.body.trim()) in replies }
    }

    /** The rows with the answers the log has for their requests. The answer can be on another page than the request, or inside a gap. */
    fun withKnownAnswers(rows: List<ThreadFeedItem>, threadId: String): List<ThreadFeedItem> {
        if (rows.none { it.approval != null || it.ask != null }) return rows
        val known = ThreadLogFactsStore.outcomesFor(threadId).resolutions
        if (known.isEmpty()) return rows
        return rows.toMutableList().also { answered -> known.forEach { LiveGoatCoreClientFeedParser.applyRequestResolution(it, answered) } }
    }

    /** Newest first: rows that came live after the page was asked for, when the thread had [knownBefore] as its newest line, and what [stays]. */
    fun arrivedMeanwhile(
        page: ParsedThreadPage, shown: List<ThreadFeedItem>, freshIds: Set<String>, knownBefore: Long, stays: (ThreadFeedItem) -> Boolean,
    ): List<ThreadFeedItem> = shown.filter { row -> row.id !in freshIds && ((row.seq ?: 0L) > maxOf(page.maxSeq, knownBefore) || stays(row)) }

    /** Oldest first. A turn that began before the page keeps its start, and only the last one can still run. */
    fun runs(page: List<ThreadRunBoundary>, shown: List<ThreadRunBoundary>, isStreaming: Boolean, nowMs: Long): List<ThreadRunBoundary> {
        val known = shown.associateBy { it.runId }
        val onPage = page.map { it.copy(startedAtEpochMs = it.startedAtEpochMs ?: known[it.runId]?.startedAtEpochMs) }
        val pageIds = page.mapTo(HashSet()) { it.runId }
        val before = shown.filterNot { it.runId in pageIds }
        return before.mapIndexed { index, run ->
            val stillRuns = isStreaming && onPage.isEmpty() && index == before.lastIndex
            if (run.finishedAtEpochMs != null || stillRuns) run else run.copy(finishedAtEpochMs = nowMs, isEndGuessed = true)
        } + onPage
    }

    /**
     * Completes [shown] with what older lines say about their turns, oldest first. It starts no turn and ends none that runs: only the
     * last turn can still be open, and only while the thread streams.
     */
    fun olderRuns(shown: List<ThreadRunBoundary>, older: List<ThreadRunBoundary>, isStreaming: Boolean, nowMs: Long): List<ThreadRunBoundary> {
        val byId = LinkedHashMap<String, ThreadRunBoundary>()
        shown.forEach { byId[it.runId] = it }
        for (run in older) {
            val known = byId[run.runId]
            byId[run.runId] = if (known == null) run else known.copy(
                startedAtEpochMs = known.startedAtEpochMs ?: run.startedAtEpochMs, finishedAtEpochMs = run.finishedAtEpochMs ?: known.finishedAtEpochMs, // The log knows better than a guess below.
                isEndGuessed = if (run.finishedAtEpochMs != null) run.isEndGuessed else known.isEndGuessed,
            )
        }
        val sorted = byId.values.sortedBy { it.startedAtEpochMs ?: it.finishedAtEpochMs ?: Long.MAX_VALUE }
        return sorted.mapIndexed { index, run ->
            val next = sorted.getOrNull(index + 1)
            if (run.finishedAtEpochMs != null || (next == null && isStreaming)) run
            else run.copy(finishedAtEpochMs = next?.startedAtEpochMs ?: nowMs, isEndGuessed = true)
        }
    }

    /** The turns of a thread after live lines that start or end some. A turn that begins ends the one before it. */
    fun liveRuns(
        existing: List<ThreadRunBoundary>,
        starts: Map<String, Long>,
        finishes: Map<String, Long>,
        closeAllOpen: Boolean,
        nowMs: Long,
    ): List<ThreadRunBoundary> {
        if (starts.isEmpty() && finishes.isEmpty() && !closeAllOpen) return existing
        val byId = LinkedHashMap<String, ThreadRunBoundary>(existing.size + starts.size + finishes.size)
        existing.forEach { byId[it.runId] = it }
        if (starts.isNotEmpty()) {
            byId.entries.toList().forEach { (rid, prev) -> if (rid !in starts && prev.finishedAtEpochMs == null) byId[rid] = prev.copy(finishedAtEpochMs = nowMs, isEndGuessed = true) }
        }
        starts.forEach { (rid, startMs) -> val prev = byId[rid]; byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs ?: startMs, prev?.finishedAtEpochMs?.takeUnless { prev.isEndGuessed }) }
        finishes.forEach { (rid, finishMs) -> val prev = byId[rid]; byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs, finishMs) }
        if (closeAllOpen) {
            byId.entries.toList().forEach { (rid, prev) -> if (prev.finishedAtEpochMs == null && rid !in starts) byId[rid] = prev.copy(finishedAtEpochMs = nowMs) }
        }
        return byId.values.toList()
    }
}
