package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.detail.ThreadPendingResendRequest

/**
 * What a thread shows once its newest page arrived. The page and the live lines come on their own ways, so a page can be older than
 * what the phone has. It then only adds what is missing.
 */
internal class ThreadPageState(
    val items: List<ThreadFeedItem>, val runs: List<ThreadRunBoundary>, val isStreaming: Boolean, val pendingResends: List<ThreadPendingResendRequest>,
    val pendingApprovals: List<PendingApproval>, val pendingUserInputs: List<PendingUserInput>,
) {
    /**
     * [isSaved]: the page comes from this phone. [isStale]: a newer line arrived live. [keepsOlder]: the rows before the page belong to
     * it without a gap. [knownBefore]: the newest line when the page was asked for.
     */
    class Arrival(val isSaved: Boolean, val isStale: Boolean, val keepsOlder: Boolean, val knownBefore: Long, val isCardRunning: Boolean, val nowMs: Long)

    companion object {
        fun of(page: ParsedThreadPage, base: ThreadDetailSnapshot, arrival: Arrival, threadId: String): ThreadPageState {
            val runs = runs(page, base, arrival)
            val isStreaming = runs.openRun() != null || (arrival.isCardRunning && !page.saysIdle && !arrival.isStale) || (arrival.isStale && runs.isEmpty() && base.isStreaming)
            val openIds = runs.filter { it.finishedAtEpochMs == null }.mapTo(HashSet()) { it.runId }
            // What works now has no line in the log yet, so no page can hold it.
            val stays = { row: ThreadFeedItem ->
                isStreaming && row.isUnlogged && (row.runId == null || openIds.isEmpty() || row.runId in openIds) &&
                    (row.isAtWork() || (row.runId != null && row.kind == ThreadMessageKind.ASSISTANT))
            }
            // Two requests with one id have one row id, so the older goes before the rows are compared by it.
            val accepted = ThreadPageMerge.withoutOlderRequests(page, base.items, threadId)
            val fresh = accepted.copy(items = ThreadPageMerge.withReportUploads(accepted.items, base.items))
            val freshIds = fresh.items.mapTo(HashSet()) { it.id }
            val items = if (arrival.keepsOlder) ThreadPageMerge.items(fresh, base.items, freshIds, threadId, stays)
            else ThreadPageMerge.arrivedMeanwhile(fresh, base.items, freshIds, arrival.knownBefore, stays) + fresh.items
            return if (arrival.isStale) {
                ThreadPageState(items, runs, isStreaming, base.pendingResends, base.pendingApprovals, base.pendingUserInputs)
            } else {
                ThreadPageState(items, runs, isStreaming, page.pendingResends, page.foldApprovals, page.foldUserInputs)
            }
        }

        private val ParsedThreadPage.saysIdle: Boolean get() = sawRunLifecycle && !hasOpenRun

        private fun runs(page: ParsedThreadPage, base: ThreadDetailSnapshot, arrival: Arrival): List<ThreadRunBoundary> {
            if (arrival.isStale) return ThreadPageMerge.olderRuns(base.runBoundaries, page.runBoundaries, isStreaming = true, arrival.nowMs)
            // A page without the start or end of a turn does not say whether one runs. What is known from before counts then.
            val open = base.runBoundaries.openRun()?.takeIf { !arrival.isSaved && !page.sawRunLifecycle }
            val runs = when {
                arrival.isSaved && !arrival.isCardRunning -> false // A saved page only knows what ran back then.
                page.saysIdle -> false
                else -> page.hasOpenRun || arrival.isCardRunning || open != null
            }
            val onPage = if (runs) page.runBoundaries else page.runBoundaries.map {
                if (it.finishedAtEpochMs == null) it.copy(finishedAtEpochMs = arrival.nowMs, isEndGuessed = true) else it
            }
            val all = if (arrival.keepsOlder) ThreadPageMerge.runs(onPage, base.runBoundaries, runs, arrival.nowMs)
            else onPage + listOfNotNull(open?.takeIf { shown -> onPage.none { it.runId == shown.runId } })
            if (!runs || all.openRun() != null) return all
            // The turn began before the page.
            val working = page.items.firstNotNullOfOrNull { it.runId }?.takeIf { id -> all.none { it.runId == id } } ?: return all
            return all + ThreadRunBoundary(working)
        }
    }
}
