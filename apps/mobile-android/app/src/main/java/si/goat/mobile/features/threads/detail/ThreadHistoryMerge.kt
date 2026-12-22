package si.goat.mobile.features.threads.detail

import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary

/**
 * Adds a part of the past to an open thread. These lines are older than what already shows, so they bring messages and
 * finished turns and change nothing about now: not the running turn or its streaming text, not open requests, not the queue.
 *
 * [hasOlder] only speaks for the gap this part closes. Older pages from before it may still exist, so it can offer "Load
 * earlier" and never takes it away.
 */
internal fun ThreadDetailSnapshot.withHistory(
    past: List<ThreadFeedItem>, // newest first
    pastRuns: List<ThreadRunBoundary>,
    resolutions: Collection<JSONObject>,
    deliveries: Map<String, ThreadInputDelivery>,
    hasOlder: Boolean,
): ThreadDetailSnapshot {
    val ids = items.mapTo(HashSet()) { it.id }
    val requests = items.mapNotNullTo(HashSet()) { it.approval?.approvalId ?: it.ask?.askId }
    val added = past.filterNot { it.id in ids || (it.approval?.approvalId ?: it.ask?.askId) in requests }.toMutableList()
    // Its answer can be on a newer part, which arrived first.
    resolutions.forEach { LiveGoatCoreClientFeedParser.applyRequestResolution(it, added) }
    return copy(
        items = if (added.isEmpty()) items else mergeBySeq(items, added).map { it.withDelivery(deliveries) },
        runBoundaries = mergePastRuns(runBoundaries, pastRuns),
        hasMoreHistory = hasMoreHistory || hasOlder,
        hasLoadedHistory = hasLoadedHistory || added.isNotEmpty(),
    )
}

/** Both lists and the result are newest first. An item without a place in the log stays after the one before it. */
private fun mergeBySeq(current: List<ThreadFeedItem>, added: List<ThreadFeedItem>): List<ThreadFeedItem> {
    var last = 0L
    val placed = current.asReversed().map { item ->
        item.seq?.takeIf { it > 0L }?.let { last = it }
        last to item
    }
    return (added.asReversed().map { (it.seq ?: 0L) to it } + placed)
        .sortedWith(compareBy({ it.first }, { it.second.seq ?: Long.MAX_VALUE })).map { it.second }.asReversed()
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
