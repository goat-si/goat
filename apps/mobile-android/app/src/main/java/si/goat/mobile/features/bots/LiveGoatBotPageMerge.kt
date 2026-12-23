package si.goat.mobile.features.bots

import si.goat.mobile.core.rpc.ParsedThreadPage
import si.goat.mobile.core.rpc.ThreadPageMerge
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallStatus

/**
 * What an open bot chat keeps when a page of its log arrives. The chat is followed before the page is asked for, so by the
 * time the page comes, live lines can already say more than it does.
 */
internal object LiveGoatBotPageMerge {
    /** [isDisputed] when the page says that the last run is on and a live line, or a guess of this phone, that it ended. */
    class Runs(val boundaries: List<ThreadRunBoundary>, val isStreaming: Boolean, val isDisputed: Boolean = false)

    /**
     * The runs after the newest page. It decides up to its own last line. When that is behind [liveNewest], the newest line
     * that came live, a run that ended since stays ended and one that started since stays open.
     *
     * The phone also assumes ends, for example when a replay repeats the start of a run. [endedBefore] are the ends it had when
     * it asked, given only when the page has every line the phone had by then. Such a page lacks no end that was received.
     */
    fun runs(page: ParsedThreadPage, shown: ThreadDetailSnapshot, liveNewest: Long, endedBefore: Set<String>, nowMs: Long): Runs {
        val onPage = page.runBoundaries.ifEmpty { shown.runBoundaries }
        if (!page.sawRunLifecycle) return Runs(onPage, shown.isStreaming)
        if (liveNewest <= page.maxSeq || shown.runBoundaries.isEmpty()) return Runs(onPage, page.hasOpenRun)
        val ends = page.runBoundaries.associate { it.runId to it.finishedAtEpochMs }
        val live = shown.runBoundaries.map { run ->
            val end = ends[run.runId]
            when {
                // The log has the end, so it is no guess that a late piece of text could take back.
                end != null -> run.copy(finishedAtEpochMs = end, isEndGuessed = false)
                run.runId in ends && run.runId in endedBefore -> run.copy(finishedAtEpochMs = null, isEndGuessed = false)
                else -> run
            }
        }
        // Sorted by their start. Only the last one can still be open.
        val runs = ThreadPageMerge.olderRuns(page.runBoundaries, live, isStreaming = true, nowMs = nowMs)
        val last = runs.last()
        if (last.finishedAtEpochMs == null) return Runs(runs, isStreaming = true)
        val isDisputed = last.runId in ends && ends[last.runId] == null
        return Runs(runs, isStreaming = isDisputed && shown.isStreaming, isDisputed = isDisputed)
    }

    /** The runs after an older page. It completes what is known and leaves the run of today alone. */
    fun runsWithOlder(page: ParsedThreadPage, shown: ThreadDetailSnapshot, nowMs: Long): Runs {
        val isOpen = shown.isStreaming || shown.runBoundaries.any { it.finishedAtEpochMs == null }
        return Runs(ThreadPageMerge.olderRuns(shown.runBoundaries, page.runBoundaries, isOpen, nowMs), shown.isStreaming)
    }

    /**
     * Oldest first: the rows newer than the newest page, and those that still run and so have no line in the log yet.
     * [savedSeqs] names the rows that came from this phone's own copy. Their numbers can be from a log that was written anew
     * since, so they never count as newer.
     */
    fun newerRows(page: ParsedThreadPage, shown: List<ThreadFeedItem>, savedSeqs: Map<String, Long?>, runs: Runs): List<ThreadFeedItem> {
        val onPage = page.items.mapTo(HashSet()) { it.id }
        val mayRun = runs.boundaries.lastOrNull()?.runId?.takeIf { runs.isDisputed }
        val ended = runs.boundaries.mapNotNullTo(HashSet()) { run -> run.runId.takeIf { run.finishedAtEpochMs != null && it != mayRun } }
        return shown.asReversed().filter { row ->
            val seq = row.seq ?: 0L
            if (seq > 0L) seq > page.maxSeq && savedSeqs[row.id] != seq
            else (runs.isStreaming || runs.isDisputed) && row.isAtWork() && row.id !in onPage && (row.runId == null || row.runId !in ended)
        }
    }

    /** Also an answer that is still written while a later one already shows as the live one, as in ThreadPageState. */
    private fun ThreadFeedItem.isAtWork() = isStreaming || toolCall?.status == ToolCallStatus.RUNNING || subagent?.status?.isActive == true ||
        (kind == ThreadMessageKind.ASSISTANT && runId != null)
}
