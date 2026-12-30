package si.goat.mobile.core.rpc

import si.goat.mobile.core.ffi.DirectThreadReadsUniFfi
import si.goat.mobile.core.ffi.RustThreadNews
import si.goat.mobile.core.ffi.ThreadReadsFfi
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * A thread whose read still waits on this phone shows as read, unless its card goes further. The core is asked once for everything that is
 * published together, because each call into it costs more than its answer.
 */
internal class WaitingReadOverlay(
    private val latestSeqByThread: Map<String, Long>,
    private val rules: ThreadReadsFfi = DirectThreadReadsUniFfi,
    /** How far each waiting read reaches, by scoped thread id. */
    private val readHere: () -> Map<String, Long>,
) {
    /** Cards that are published on their own. */
    fun over(rows: List<Pair<ThreadSummary, ThreadListItemMetadata?>>): List<Pair<ThreadSummary, ThreadListItemMetadata?>> {
        val waiting = readHere()
        val read = readOf(rows.mapNotNull { (card, _) -> card.id.takeIf(waiting::containsKey) }, waiting)
        return if (read.isEmpty()) rows else rows.map { (card, own) -> if (card.id in read) asRead(card) to own?.let(::asRead) else card to own }
    }

    /** The whole list. */
    fun over(
        cards: List<ThreadSummary>, metadata: Map<String, ThreadListItemMetadata>?,
    ): Pair<List<ThreadSummary>, Map<String, ThreadListItemMetadata>?> {
        val waiting = readHere()
        val read = readOf(waiting.keys.toList(), waiting)
        if (read.isEmpty()) return cards to metadata
        return cards.map { if (it.id in read) asRead(it) else it } to
            metadata?.mapValuesTo(LinkedHashMap(metadata.size)) { (id, own) -> if (id in read) asRead(own) else own }
    }

    /** Those of [ids] whose waiting read reaches the end of their card. */
    private fun readOf(ids: List<String>, waiting: Map<String, Long>): Set<String> {
        if (ids.isEmpty()) return emptySet()
        val shown = rules.showUnread(ids.map { RustThreadNews(cardUnread = true, appliedSeq = latestSeqByThread[it] ?: 0L, readHere = waiting[it]) })
        return ids.filterIndexedTo(HashSet()) { index, _ -> !shown[index] }
    }

    private fun asRead(card: ThreadSummary) = card.copy(unreadCount = 0)
    private fun asRead(metadata: ThreadListItemMetadata) = metadata.copy(hasUnseenCompletion = false, wokeAtEpochMs = null)
}
