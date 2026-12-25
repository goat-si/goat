package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap

/** The rows of a page this phone saved, for as long as the computer has not confirmed them: where they begin, and whether there is more. */
internal class SavedWindow(val oldestSeq: Long?, val hasMore: Boolean, val itemIds: Set<String>)

/**
 * Where the newest page goes among the rows a thread shows. [hole] are the lines between them that nobody has yet, and [gap] is the part of
 * it that has to be marked: rows of a hole that was found before can lie in the middle.
 */
internal class ThreadPagePlacement(
    val keepsOlder: Boolean, val oldestSeq: Long?, val hasMore: Boolean, private val first: Long?, private val last: Long,
    val hole: LiveThreadCoverage.Hole?, private val gap: ThreadHistoryGap?,
) {
    fun gaps(shown: List<ThreadHistoryGap>): List<ThreadHistoryGap> = when {
        !keepsOlder || first == null -> emptyList()
        gap == null -> shown.without(first, last)
        else -> shown.without(first, last).withGap(gap.after, gap.before)
    }
}

/**
 * Decides that for threads and bot chats, and moves the place where older pages begin along with it. What a reader has loaded stays above
 * the newest page, also when the page does not reach it: a turn can write more than a page between two refreshes. Only a log that began
 * anew takes everything away, and [LiveThreadCoverage] knows no line of it then. Called under [LiveGoatCoreClientOutboxSync.pageLock].
 */
internal class ThreadPagePlacer(
    private val coverage: LiveThreadCoverage,
    private val older: LiveThreadOlderPages,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val oldestLoadedSeqByThread: ConcurrentHashMap<String, Long>,
) {
    fun placeNewest(key: String, page: ParsedThreadPage, saved: SavedWindow?): ThreadPagePlacement {
        val joined = coverage.newestJoined(key)
        val received = coverage.newest(key)
        val replayStart = coverage.replayStart(key)
        // A saved page can come from a log that was written anew since. Its higher numbers would hide every new line.
        if (page.maxSeq > 0L) if (saved != null) latestSeqByThread[key] = page.maxSeq else latestSeqByThread.merge(key, page.maxSeq, ::maxOf)
        val first = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
        // Saved rows must share a message with the page.
        val belongs = first != null && if (saved != null) page.items.any { it.id in saved.itemIds } else joined > 0L
        val before = if (!belongs) null else if (saved != null) saved.oldestSeq else oldestLoadedSeqByThread[key] ?: replayStart
        val keepsOlder = before != null && first != null && before < first
        val isMissing = keepsOlder && first != null && saved == null && joined < first - 1
        // The subscription goes on from the last line this phone had, so what is missing in between is on its way. Else it is read as pages.
        val hole = if (isMissing && first != null) LiveThreadCoverage.Hole(joined, first, awaitsReplay = coverage.isResuming(key)) else null
        coverage.page(key, page.maxSeq, isFirstConfirmed = saved != null, hole)
        val oldest = if (keepsOlder) before else first
        val hasMore = if (keepsOlder) saved?.hasMore ?: older.hasMore[key] ?: true else page.hasMore && first != null && first > 1L
        if (oldest != null && oldest > 0L) {
            older.oldestSeq[key] = oldest
            oldestLoadedSeqByThread[key] = oldest
        } else {
            older.oldestSeq.remove(key)
            if (saved != null) oldestLoadedSeqByThread.remove(key)
        }
        older.hasMore[key] = hasMore
        val gap = if (hole != null && first != null && received < first - 1) ThreadHistoryGap(received, first) else null
        return ThreadPagePlacement(keepsOlder, oldest, hasMore, first, page.maxSeq, hole, gap)
    }
}
