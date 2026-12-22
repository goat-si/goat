package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** When a steer reached the thread: its first steer line and that line's time on the host. */
internal data class ThreadSteerPlace(val seq: Long, val atMs: Long?)

/** When an item of a turn began: the host's start time, and the last log line the phone held when the item first showed. */
internal data class ThreadItemStart(val startedAtMs: Long? = null, val shownAfterSeq: Long? = null)

/**
 * Where a steer sits among the rows of its turn (port of `packages/contracts-rs/src/steerOrder.ts`). The log writes an item
 * when it finishes, so an answer or a command that was already on screen when the steer was sent is logged after it. Within
 * the steer's turn, everything that began before it stays above it and everything that began after it goes below. The steer
 * itself moves down past the rows that began before it, so nothing crosses a row of another turn on its way up. Messages
 * that had not reached the agent by then keep the order they were sent in, also around one that was queued first.
 *
 * The host's own times decide when both are known, so an order does not change when the thread is opened again. What the
 * phone saw first decides for an item without a start time.
 */
internal object ThreadSteerOrder {
    /** The first steer line of every steered input since the agent last declined it. [facts] are in log order. */
    fun places(facts: Collection<ThreadLogFact>): Map<String, ThreadSteerPlace> {
        val places = HashMap<String, ThreadSteerPlace>()
        for (fact in facts) {
            if (fact.type == "input.delivered" && fact.outcome == "declined") fact.inputIds.forEach(places::remove)
            val ids = when (fact.type) {
                "checkpoint" -> fact.steerInputIds
                "input.accepted", "input.changed" -> if (fact.mode == "steer") fact.inputIds else emptyList()
                "input.steering" -> fact.inputIds
                "input.delivered" -> if (fact.deliveredAs == "steer" && fact.outcome == "accepted") fact.inputIds else emptyList()
                else -> emptyList()
            }
            ids.forEach { places.putIfAbsent(it, ThreadSteerPlace(fact.seq, fact.atMs)) }
        }
        return places
    }

    /** Whether [item] showed before the steer, or null when nothing says so and it stays where it is. */
    private fun showedBefore(item: ThreadFeedItem, start: ThreadItemStart?, steer: ThreadSteerPlace): Boolean? {
        val seq = item.seq?.takeIf { it > 0L }
        if (seq != null && seq < steer.seq) return true
        val startedAt = start?.startedAtMs
        if (startedAt != null && steer.atMs != null) return startedAt < steer.atMs
        start?.shownAfterSeq?.let { return it < steer.seq }
        return if (seq != null) false else null
    }

    /** Whether [row], which is not of the steer's turn, belongs below the steer. */
    private fun followsFromElsewhere(row: ThreadFeedItem, steer: ThreadFeedItem, place: ThreadSteerPlace, runStarts: Map<String, Long>): Boolean {
        val seq = row.seq ?: 0L
        if (row.kind != ThreadMessageKind.USER) return seq > place.seq
        val waiting = row.runId == null || (runStarts[row.runId] ?: 0L) > place.seq
        return waiting && seq > (steer.seq?.takeIf { it > 0L } ?: place.seq)
    }

    /** [items] and the result are newest first. The same list comes back when nothing moves. */
    fun arrange(
        items: List<ThreadFeedItem>,
        places: Map<String, ThreadSteerPlace>,
        starts: Map<String, ThreadItemStart>,
        runStarts: Map<String, Long>,
        activeRunId: String?,
    ): List<ThreadFeedItem> {
        if (places.isEmpty()) return items
        val steers = items.asReversed().filter { it.intent.isSteer && it.id in places }
        if (steers.isEmpty()) return items
        var rows = items.asReversed().toList()
        for (steer in steers) {
            val at = rows.indexOfFirst { it === steer }
            val runId = steer.runId ?: activeRunId ?: continue
            val place = places.getValue(steer.id)
            val before = rows.mapIndexed { index, row ->
                when {
                    index == at || row.runId != runId -> null
                    row.intent.isSteer -> places[row.id]?.let { it.seq < place.seq }
                    else -> showedBefore(row, starts[row.id], place)
                }
            }
            val end = maxOf(at, before.lastIndexOf(true))
            val above = ArrayList<ThreadFeedItem>(rows.size)
            val below = ArrayList<ThreadFeedItem>()
            for (index in 0..end) {
                val row = rows[index]
                val goesBelow = when {
                    row.runId != runId -> index != at && followsFromElsewhere(row, steer, place, runStarts)
                    index < at -> before[index] == false
                    else -> before[index] != true
                }
                if (index != at) (if (goesBelow) below else above).add(row)
            }
            if (end == at && below.isEmpty()) continue
            rows = above + steer + below + rows.subList(end + 1, rows.size)
        }
        return if (rows === items) items else rows.asReversed()
    }
}
