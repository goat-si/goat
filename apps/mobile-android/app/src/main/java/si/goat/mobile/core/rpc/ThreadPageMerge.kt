package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore

/** Puts a fresh newest page over the rows a thread already shows, when the two touch. */
internal object ThreadPageMerge {
    /**
     * Newest first. The page decides about the lines it covers. Around it stay the older rows, and what is newer than the page: a
     * line that arrived while the page was on its way, or a row that still runs and so has no place in the log yet.
     */
    fun items(page: ParsedThreadPage, shown: List<ThreadFeedItem>, freshIds: Set<String>, isStreaming: Boolean, threadId: String): List<ThreadFeedItem> {
        val rest = shown.filterNot { it.id in freshIds }
        val oldest = page.oldestSeq ?: page.minSeq
        val newer = rest.filter { row -> row.seq?.takeIf { it > 0L }?.let { it > page.maxSeq } ?: (isStreaming && row.isRunning()) }
        val older = rest.filter { row -> (row.seq ?: 0L) in 1L until oldest }
        val rows = (newer + page.items + older).toMutableList()
        // An older request can be answered on the new page.
        ThreadLogFactsStore.outcomesFor(threadId).resolutions.forEach { LiveGoatCoreClientFeedParser.applyRequestResolution(it, rows) }
        return rows
    }

    /** Newest first: rows that came live after the page was asked for, when the thread had [knownBefore] as its newest line. */
    fun arrivedMeanwhile(page: ParsedThreadPage, shown: List<ThreadFeedItem>, freshIds: Set<String>, knownBefore: Long): List<ThreadFeedItem> =
        shown.filter { row -> (row.seq ?: 0L) > maxOf(page.maxSeq, knownBefore) && row.id !in freshIds }

    /** Oldest first. A turn that began before the page keeps its start, and only the last one can still run. */
    fun runs(page: List<ThreadRunBoundary>, shown: List<ThreadRunBoundary>, isStreaming: Boolean, nowMs: Long): List<ThreadRunBoundary> {
        val known = shown.associateBy { it.runId }
        val onPage = page.map { it.copy(startedAtEpochMs = it.startedAtEpochMs ?: known[it.runId]?.startedAtEpochMs) }
        val pageIds = page.mapTo(HashSet()) { it.runId }
        val before = shown.filterNot { it.runId in pageIds }
        return before.mapIndexed { index, run ->
            val stillRuns = isStreaming && onPage.isEmpty() && index == before.lastIndex
            if (run.finishedAtEpochMs != null || stillRuns) run else run.copy(finishedAtEpochMs = nowMs)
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
            )
        }
        val sorted = byId.values.sortedBy { it.startedAtEpochMs ?: it.finishedAtEpochMs ?: Long.MAX_VALUE }
        return sorted.mapIndexed { index, run ->
            val next = sorted.getOrNull(index + 1)
            if (run.finishedAtEpochMs != null || (next == null && isStreaming)) run
            else run.copy(finishedAtEpochMs = next?.startedAtEpochMs ?: nowMs)
        }
    }

    private fun ThreadFeedItem.isRunning() = isStreaming || toolCall?.status == ToolCallStatus.RUNNING
}
