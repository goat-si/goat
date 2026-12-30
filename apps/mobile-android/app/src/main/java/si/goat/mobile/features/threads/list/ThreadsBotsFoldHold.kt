package si.goat.mobile.features.threads.list

import si.goat.mobile.core.ffi.DirectThreadListPartitionUniFfi
import si.goat.mobile.core.ffi.RustBotsFoldHold
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * Keeps a bot's coding thread in the bots fold for a moment after its run ends, so the line, its count and its dots do
 * not blink between two turns. The shared core decides who stays (bots_fold.rs). Used by one projection at a time.
 */
internal class ThreadsBotsFoldHold {
    private var kept: List<RustBotsFoldHold> = emptyList()

    /** How long after the last [observe] the first kept thread leaves, or null when none is kept. */
    var nextReleaseMs: Long? = null
        private set

    /** Set while the list was hidden: a run that ended meanwhile is over, not between two turns. */
    @Volatile
    private var isStale = false

    fun forget() {
        isStale = true
    }

    /** Returns the threads that the fold still shows after their run. */
    fun observe(threads: List<ThreadSummary>, metadata: Map<String, ThreadListItemMetadata>, nowEpochMs: Long): Set<String> {
        if (isStale) {
            isStale = false
            kept = emptyList()
        }
        val coding = threads.filter { thread ->
            !thread.isArchived && metadata[thread.id].let { it?.botWorkKind == "coding" || it?.isCodingBotWork == true }
        }
        if (coding.isEmpty()) {
            kept = emptyList()
            nextReleaseMs = null
            return emptySet()
        }
        val listed = coding.mapTo(HashSet()) { it.id }
        val running = DirectThreadListPartitionUniFfi.runningBotThreadIds(coding.map { listThread(it, metadata[it.id]) }, nowEpochMs)
        kept = DirectThreadListPartitionUniFfi.noteBotsFold(kept.filter { it.threadId in listed }, running, nowEpochMs, HOLD_MS)
        val ended = kept.filter { it.untilMs != null }
        nextReleaseMs = ended.minOfOrNull { it.untilMs!! }?.let { it - nowEpochMs }
        return ended.mapTo(LinkedHashSet()) { it.threadId }
    }

    companion object {
        const val HOLD_MS = 2_500L
    }
}
