package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadRunBoundary

/**
 * Which lines of a thread this phone received. The number on a thread's card does not count: a card names lines that are still on
 * the computer.
 */
internal class LiveThreadCoverage {
    /** The lines between [after] and [before] are missing, both not included. */
    class Hole(val after: Long, val before: Long) {
        /** Nobody fills it any more. The next newest page has to. */
        @Volatile var isLeft = false
    }

    private val newest = ConcurrentHashMap<String, Long>()
    private val holes = ConcurrentHashMap<String, Hole>()
    private val awaitingReplay = ConcurrentHashMap.newKeySet<String>()
    private val replayStart = ConcurrentHashMap<String, Long>()
    private val holeLock = Any()
    @Volatile var onHole: ((scopedThreadId: String, hole: Hole) -> Unit)? = null
    /** The first lines of a replay follow what the phone has. Gets the ids of their items. */
    @Volatile var onJoined: ((scopedThreadId: String, itemIds: Set<String>) -> Unit)? = null

    fun newest(scopedId: String): Long = newest[scopedId] ?: 0L

    /** The first line of a replay that came before any page. Everything after it is here. */
    fun replayStart(scopedId: String): Long? = replayStart[scopedId]

    /** The newest line with nothing missing before it. */
    fun newestJoined(scopedId: String): Long = holes[scopedId]?.after ?: newest(scopedId)
    fun isOpen(scopedId: String, hole: Hole): Boolean = holes[scopedId] === hole
    fun close(scopedId: String, hole: Hole): Boolean = holes.remove(scopedId, hole)
    fun isLeft(scopedId: String): Boolean = holes[scopedId]?.isLeft == true

    /** Runs [change] while [hole] is open. A newest page that ends the hole waits for it, and so replaces what it put in. */
    fun whileOpen(scopedId: String, hole: Hole, change: () -> Unit): Boolean = synchronized(holeLock) { isOpen(scopedId, hole).also { if (it) change() } }

    /** The newest page ends every hole: it reaches back over it, or it replaces what was before. */
    fun page(scopedId: String, maxSeq: Long, isFirstConfirmed: Boolean) {
        synchronized(holeLock) { holes.remove(scopedId) }
        replayStart.remove(scopedId)
        if (maxSeq <= 0L) return
        // The numbers of a saved page can come from a log that was written anew since.
        if (isFirstConfirmed) newest[scopedId] = maxSeq else newest.merge(scopedId, maxSeq, ::maxOf)
    }

    /**
     * A subscription starts. Without a cursor the host sends the newest window that fits and does not say what it left out, so its
     * first lines are compared with the page. With one it reports the gap itself.
     */
    fun subscribes(scopedId: String, hasCursor: Boolean) {
        if (hasCursor) awaitingReplay.remove(scopedId) else awaitingReplay.add(scopedId)
    }

    fun caughtUp(scopedId: String) {
        awaitingReplay.remove(scopedId)
    }

    fun forget(scopedId: String) {
        newest.remove(scopedId)
        holes.remove(scopedId)
        awaitingReplay.remove(scopedId)
        replayStart.remove(scopedId)
    }

    /**
     * Takes live or replayed [lines]. The starts and ends of turns up to the newest received line only complete what is known about
     * those turns. A replay comes in several parts, and [apply] ends every open turn when another one starts, so an old turn would
     * end the one that runs now. True when they say that the last turn is over, although newer lines came before.
     */
    fun accept(
        scopedId: String, lines: List<JSONObject>, flow: MutableStateFlow<ThreadDetailSnapshot?>?, nowMs: Long, apply: (List<JSONObject>) -> Unit,
    ): Boolean {
        val known = newest(scopedId)
        val seqs = lines.map { it.optLong("seq", 0L) }.filter { it > 0L }
        val first = seqs.minOrNull()
        val startsReplay = first != null && awaitingReplay.remove(scopedId)
        if (startsReplay && first != null && known == 0L) replayStart[scopedId] = first
        val isFirstReplay = startsReplay && known > 0L
        val hole = if (isFirstReplay && first != null && first > known + 1) Hole(known, first) else null
        if (hole != null) holes[scopedId] = hole
        seqs.maxOrNull()?.let { newest.merge(scopedId, it, ::maxOf) }
        val (old, fresh) = lines.partition { it.optLong("seq", 0L) in 1L..known && it.optString("type").lowercase() in RUN_LINES }
        var isOver = false
        if (old.isNotEmpty()) {
            val runs = runsOf(old)
            // The end of a turn that these lines leave open follows, or the computer says what runs when it is done sending.
            flow?.update { shown ->
                val all = ThreadPageMerge.olderRuns(shown?.runBoundaries ?: return@update null, runs, isStreaming = true, nowMs)
                val works = all.openRun() != null
                isOver = !works
                shown.copy(runBoundaries = all, isStreaming = works, items = if (works) shown.items else shown.items.withoutLiveText())
            }
        }
        if (fresh.isNotEmpty()) apply(fresh)
        if (hole != null) onHole?.invoke(scopedId, hole)
        else if (isFirstReplay) onJoined?.invoke(scopedId, lines.mapNotNullTo(HashSet()) { it.optJSONObject("item")?.optString("id")?.takeIf(String::isNotEmpty) })
        return isOver && flow?.value?.isStreaming == false
    }

    private companion object {
        val RUN_LINES = setOf("run.started", "run.finished")

        fun runsOf(lines: List<JSONObject>): List<ThreadRunBoundary> {
            val runs = LinkedHashMap<String, ThreadRunBoundary>()
            for (line in lines) {
                val id = line.optString("runId").trim().ifEmpty { continue }
                val at = LiveGoatCoreClientFeedParser.extractTimestampMs(line) ?: continue
                val run = runs[id] ?: ThreadRunBoundary(id, null, null)
                runs[id] = if (line.optString("type").equals("run.started", ignoreCase = true)) run.copy(startedAtEpochMs = at) else run.copy(finishedAtEpochMs = at)
            }
            return runs.values.toList()
        }
    }
}
