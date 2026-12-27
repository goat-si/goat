package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.withLoggedQuote
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary

/**
 * Adds a part of the log the phone missed to an open thread. The part is older than what runs now, so the running turn, its
 * streaming text, the open request lists and the queue stay as they are. It can be newer than what showed before the phone
 * went away: a command that was still running then finishes here, a request is answered, a queued message is cancelled.
 *
 * [hasOlder] only speaks for the gap this part closes. Older pages from before it may still exist, so it can offer "Load
 * earlier" and never takes it away.
 */
internal fun ThreadDetailSnapshot.withHistory(
    past: List<ThreadFeedItem>, // newest first
    pastRuns: List<ThreadRunBoundary>,
    known: ThreadKnownOutcomes,
    hasOlder: Boolean,
): ThreadDetailSnapshot {
    fun ThreadFeedItem.isWithdrawn() = kind == ThreadMessageKind.USER && id in known.withdrawnInputIds
    val rows = items.asReversed().filterNot { it.isWithdrawn() }.toMutableList()
    for (item in past.asReversed()) {
        if (item.isWithdrawn()) continue
        val shown = rows.firstOrNull { it.isSameRowAs(item) }
        if (shown != null && !item.isLaterThan(shown)) continue
        val next = if (shown?.intent?.isSteer == true && !item.intent.isSteer) item.copy(intent = shown.intent) else item
        LiveGoatCoreClientFeedParser.insertOrDeduplicateDecisionItem(next, rows, prepend = false)
    }
    known.resolutions.forEach { LiveGoatCoreClientFeedParser.applyRequestResolution(it, rows) }
    val runs = mergePastRuns(runBoundaries, pastRuns)
    val endedRuns = runs.filter { it.finishedAtEpochMs != null }.mapTo(HashSet()) { it.runId }
    return copy(
        items = newestFirstBySeq(rows).map { row ->
            val item = row.withDelivery(known.deliveries).withLoggedQuote()
            when {
                item.kind == ThreadMessageKind.USER && item.readAtEpochMs == null ->
                    known.readAtMsByInputId[item.id]?.let { item.copy(readAtEpochMs = it) } ?: item
                // Its turn ended while the phone was away, so nothing more streams into it.
                item.isStreaming && item.runId in endedRuns -> item.copy(isStreaming = false)
                else -> item
            }
        },
        runBoundaries = runs,
        hasMoreHistory = hasMoreHistory || hasOlder,
        hasLoadedHistory = hasLoadedHistory || past.isNotEmpty(),
    )
}

private fun ThreadFeedItem.isSameRowAs(other: ThreadFeedItem): Boolean {
    val request = approval?.approvalId ?: ask?.askId
    return id == other.id || (request != null && request == (other.approval?.approvalId ?: other.ask?.askId))
}

/** A row without a place in the log is one that was still running when it showed. */
private fun ThreadFeedItem.isLaterThan(shown: ThreadFeedItem): Boolean =
    shown.isStreaming || (seq ?: 0L) > (shown.seq ?: 0L)

/** [rows] are oldest first. An item without a place in the log stays after the one before it. */
private fun newestFirstBySeq(rows: List<ThreadFeedItem>): List<ThreadFeedItem> {
    var last = 0L
    return rows.map { item ->
        item.seq?.takeIf { it > 0L }?.let { last = it }
        last to item
    }.sortedWith(compareBy({ it.first }, { it.second.seq?.takeIf { seq -> seq > 0L } ?: Long.MAX_VALUE })).map { it.second }.asReversed()
}

/** Oldest first; the last one is the turn that runs now, so a past run goes in by its time and closes no other. */
private fun mergePastRuns(current: List<ThreadRunBoundary>, past: List<ThreadRunBoundary>): List<ThreadRunBoundary> {
    if (past.isEmpty()) return current
    val byId = current.associateByTo(LinkedHashMap()) { it.runId }
    for (run in past) {
        val known = byId[run.runId]
        byId[run.runId] = if (known == null) run else known.copy(
            startedAtEpochMs = known.startedAtEpochMs ?: run.startedAtEpochMs, finishedAtEpochMs = known.finishedAtEpochMs ?: run.finishedAtEpochMs,
        )
    }
    val known = current.mapTo(HashSet()) { it.runId }
    val runs = byId.values.sortedBy { it.startedAtEpochMs ?: it.finishedAtEpochMs ?: Long.MAX_VALUE }
    // A turn that ended without a line of its own ended when the next one began. Left open it would look like it still runs.
    return runs.mapIndexed { index, run ->
        val next = runs.getOrNull(index + 1)
        if (next == null || run.finishedAtEpochMs != null || run.runId in known) run
        else run.copy(finishedAtEpochMs = next.startedAtEpochMs ?: run.startedAtEpochMs)
    }
}
