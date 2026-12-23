package si.goat.mobile.features.threads.list

import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * Keeps a bot's coding thread in the bots fold for a moment after its run ends, so the line, its count and its dots do
 * not blink between two turns (RN `threadListBotsFoldAtom.ts:7-50`, web `useBotCodingFoldKeys.ts`). Used by one projection at a time.
 */
internal class ThreadsBotsFoldHold {
    /** The bot threads that ran last time, or since when they no longer do. */
    private val endedAt = HashMap<String, Long?>()

    /** How long after the last [observe] the first kept thread leaves, or null when none is kept. */
    var nextReleaseMs: Long? = null
        private set

    /** Set while the list was hidden: a run that ended meanwhile is over, not between two turns. */
    @Volatile
    private var isStale = false

    fun forget() {
        isStale = true
    }

    /** The threads to keep now. */
    fun observe(threads: List<ThreadSummary>, metadata: Map<String, ThreadListItemMetadata>, nowEpochMs: Long): Set<String> {
        if (isStale) {
            isStale = false
            endedAt.clear()
        }
        val coding = threads.filter { !it.isArchived && ThreadsBotVisibility.isBotCoding(metadata[it.id]) }
        val (running, idle) = coding.partition { ThreadsBotVisibility.isRunning(it, metadata[it.id]) }
        val idleIds = idle.mapTo(HashSet()) { it.id }
        endedAt.keys.retainAll { it in idleIds }
        for (id in endedAt.keys.toList()) {
            val since = endedAt[id] ?: nowEpochMs.also { endedAt[id] = it }
            // Also when the clock was set back.
            if (nowEpochMs - since !in 0 until HOLD_MS) endedAt.remove(id)
        }
        val held = endedAt.keys.toSet()
        nextReleaseMs = endedAt.values.filterNotNull().minOrNull()?.let { it + HOLD_MS - nowEpochMs }
        running.forEach { endedAt[it.id] = null }
        return held
    }

    companion object {
        const val HOLD_MS = 2_500L
    }
}
