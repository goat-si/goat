package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.InlineDecisionState
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/**
 * Lines of the log that are not here yet, between rows that are: after line [after] and before line [before]. With [isStuck] they could not be
 * read, and nobody tries any more until somebody asks.
 */
data class ThreadHistoryGap(val after: Long, val before: Long, val isStuck: Boolean = false)

private const val GAP_ID_PREFIX = "history-gap:"

/** What the row of a gap holds. The screen says it in the language of the person, and a feed leaves out a row without text. */
internal const val HISTORY_GAP_STUCK = "stuck"
private const val HISTORY_GAP_LOADING = "loading"

/** Stands where lines are missing until they arrive. */
internal fun isHistoryGapId(id: String): Boolean = id.startsWith(GAP_ID_PREFIX)

/** What is still missing once the lines [first] to [last] are here. */
internal fun List<ThreadHistoryGap>.without(first: Long, last: Long): List<ThreadHistoryGap> {
    if (none { first < it.before && last > it.after }) return this
    return flatMap { gap ->
        if (first >= gap.before || last <= gap.after) return@flatMap listOf(gap)
        listOfNotNull(
            ThreadHistoryGap(gap.after, first).takeIf { first > gap.after + 1 },
            ThreadHistoryGap(last, gap.before).takeIf { last < gap.before - 1 },
        )
    }
}

internal fun List<ThreadHistoryGap>.withGap(after: Long, before: Long): List<ThreadHistoryGap> =
    if (before <= after + 1) this else without(after + 1, before - 1) + ThreadHistoryGap(after, before)

/**
 * The rows newest first, with one more wherever lines are missing between two of them. The missing lines can have answered a request
 * that is further up, so a request there only asks while the computer still lists it as open.
 */
internal fun ThreadDetailSnapshot.itemsWithGaps(): List<ThreadFeedItem> {
    if (gaps.isEmpty()) return items
    val open = pendingApprovals.mapTo(HashSet()) { it.requestId }.also { ids -> pendingUserInputs.mapTo(ids) { it.requestId } }
    val missing = gaps.sortedByDescending { it.before }
    val rows = ArrayList<ThreadFeedItem>(items.size + missing.size)
    var next = 0
    var sawNewer = false
    for (item in items) {
        val seq = item.seq ?: 0L
        while (seq > 0L && next < missing.size && seq <= missing[next].after) {
            if (sawNewer) rows += gapRow(missing[next], item)
            next += 1
        }
        if (seq > 0L) sawNewer = true
        if (next == 0 || !item.asks() || (item.approval?.approvalId ?: item.ask?.askId) in open) rows += item
    }
    return rows
}

private fun ThreadFeedItem.asks() = approval?.decisionState == InlineDecisionState.PENDING || (ask != null && ask.selectedAnswer == null)

private fun gapRow(gap: ThreadHistoryGap, above: ThreadFeedItem) = ThreadFeedItem(
    id = GAP_ID_PREFIX + gap.after, kind = ThreadMessageKind.SYSTEM, authorLabel = "", body = if (gap.isStuck) HISTORY_GAP_STUCK else HISTORY_GAP_LOADING, timestampLabel = "",
    createdAtEpochMs = above.createdAtEpochMs,
)
