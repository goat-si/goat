package si.goat.mobile.features.threads.detail

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.delay
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientActionsQueueBackfill
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/** The lines a host left out of a resume that was too long to replay: `fromSeq` to `toSeq`, both included. */
internal data class ThreadReplayGap(val fromSeq: Long, val toSeq: Long) {
    companion object {
        fun of(caughtUp: JSONObject): ThreadReplayGap? = caughtUp.optJSONObject("replayGap")?.let { gap ->
            val from = gap.optLong("fromSeq", 0L)
            val to = gap.optLong("toSeq", 0L)
            if (from in 1L..to) ThreadReplayGap(from, to) else null
        }
    }
}

/**
 * Brings the left-out lines in, newest first, under the messages that already show. The thread stays readable and keeps
 * its place while this runs.
 */
internal object ThreadReplayGapFiller {
    private const val PAGE_LIMIT = 200
    private const val MAX_ATTEMPTS = 3
    private val running = ConcurrentHashMap.newKeySet<String>()

    suspend fun fill(runtime: LiveGoatCoreClientRuntime, scopedThreadId: String, gap: ThreadReplayGap) {
        val calls = LiveGoatCoreClientActionsQueueBackfill(runtime)
        fill(scopedThreadId, gap) { from, before ->
            when (val page = calls.backfillHistory(scopedThreadId, from, before, PAGE_LIMIT)) {
                is CoreValueResult.Success -> Page(page.value.minSeq, page.value.hasMore, page.value.nextBeforeSeq)
                is CoreValueResult.Failure -> null
            }
        }
    }

    internal data class Page(val minSeq: Long?, val hasMore: Boolean, val nextBeforeSeq: Long?)

    /** Returns true once every left-out line arrived. */
    internal suspend fun fill(scopedThreadId: String, gap: ThreadReplayGap, load: suspend (fromSeq: Long, beforeSeq: Long) -> Page?): Boolean {
        if (!running.add(scopedThreadId)) return false
        try {
            var before = gap.toSeq + 1
            var failures = 0
            while (before > gap.fromSeq) {
                val page = load(gap.fromSeq, before)
                if (page == null) {
                    failures += 1
                    if (failures >= MAX_ATTEMPTS) return false
                    delay(1_000L * failures)
                    continue
                }
                failures = 0
                if (!page.hasMore) return true
                val next = page.nextBeforeSeq ?: page.minSeq ?: return false
                if (next >= before) return false
                before = next
            }
            return true
        } finally {
            running.remove(scopedThreadId)
        }
    }
}
