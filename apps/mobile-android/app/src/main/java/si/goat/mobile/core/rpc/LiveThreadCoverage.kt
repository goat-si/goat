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
    /** The lines between [after] and [before] are missing, both not included. With [awaitsReplay] a subscription brings them. */
    class Hole(val after: Long, val before: Long, val awaitsReplay: Boolean = false) {
        /** Nobody fills it any more, because the thread was left or the lines could not be read. */
        @Volatile var isLeft = false
    }

    private val newest = ConcurrentHashMap<String, Long>()
    private val holes = ConcurrentHashMap<String, Hole>()
    private val awaitingReplay = ConcurrentHashMap.newKeySet<String>()
    private val replayStart = ConcurrentHashMap<String, Long>()
    private val replaying = ConcurrentHashMap.newKeySet<String>()
    private val resuming = ConcurrentHashMap.newKeySet<String>()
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
    fun isOpenAt(scopedId: String, gap: ThreadHistoryGap): Boolean = holes[scopedId]?.let { it.after <= gap.after && it.before >= gap.before } == true
    fun close(scopedId: String, hole: Hole): Boolean = holes.remove(scopedId, hole)
    fun isLeft(scopedId: String): Boolean = holes[scopedId]?.isLeft == true

    /** The missing lines are asked for, unless a subscription brings them. */
    fun startFilling(scopedId: String, hole: Hole) {
        if (!hole.awaitsReplay) onHole?.invoke(scopedId, hole)
    }

    /** The thread is followed again, so somebody wants the lines that were given up. */
    fun continueFilling(scopedId: String) {
        val hole = synchronized(holeLock) { holes[scopedId]?.takeIf { it.isLeft }?.also { it.isLeft = false } } ?: return
        startFilling(scopedId, hole)
    }

    /** Runs [change] while [hole] is open. A newest page that ends the hole waits for it, and so replaces what it put in. */
    fun whileOpen(scopedId: String, hole: Hole, change: () -> Unit): Boolean = synchronized(holeLock) { isOpen(scopedId, hole).also { if (it) change() } }

    /**
     * The subscription goes on from the last line this phone has, and the computer has not said yet that it is done. Everything after
     * that line comes, or it names what it left out. A hole that has to be filled in another way can be older than that line.
     */
    fun isResuming(scopedId: String): Boolean = scopedId in resuming && newest(scopedId) > 0L && holes[scopedId]?.awaitsReplay != false

    /** The newest page ends every hole: it reaches back over it, or it replaces what was before. Only [onItsWay] stays open. */
    fun page(scopedId: String, maxSeq: Long, isFirstConfirmed: Boolean, onItsWay: Hole? = null) {
        synchronized(holeLock) { if (onItsWay == null) holes.remove(scopedId) else holes[scopedId] = onItsWay }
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
        if (hasCursor) {
            awaitingReplay.remove(scopedId)
            resuming.add(scopedId)
        } else {
            awaitingReplay.add(scopedId)
            replayFailed(scopedId)
        }
    }

    /** The hole that is closed by it: the subscription has sent everything that was on its way. */
    fun caughtUp(scopedId: String): Hole? {
        awaitingReplay.remove(scopedId)
        replaying.remove(scopedId)
        resuming.remove(scopedId)
        return synchronized(holeLock) { if (holes[scopedId]?.awaitsReplay == true) holes.remove(scopedId) else null }
    }

    /** No subscription brings the missing lines any more, so they are read as pages. */
    fun replayFailed(scopedId: String) {
        resuming.remove(scopedId)
        val hole = synchronized(holeLock) {
            holes[scopedId]?.takeIf { it.awaitsReplay }?.let { Hole(it.after, it.before) }?.also { holes[scopedId] = it }
        } ?: return
        onHole?.invoke(scopedId, hole)
    }

    /** The computer left lines out, and asking for them did not help. The pages of the thread have them too. */
    fun gapStaysOpen(scopedId: String, after: Long, before: Long) {
        val hole = synchronized(holeLock) {
            val open = holes[scopedId]
            Hole(minOf(after, open?.after ?: after), maxOf(before, open?.before ?: before)).also { holes[scopedId] = it }
        }
        onHole?.invoke(scopedId, hole)
    }

    /** The log begins anew, and its newest window comes over the subscription that is there. */
    fun startsOver(scopedId: String) {
        forget(scopedId)
        awaitingReplay.add(scopedId)
    }

    fun forget(scopedId: String) {
        newest.remove(scopedId)
        holes.remove(scopedId)
        awaitingReplay.remove(scopedId)
        replayStart.remove(scopedId)
        replaying.remove(scopedId)
        resuming.remove(scopedId)
    }

    /** Where the part of a replay without a jump begins. A branched thread sends its first line and then only the newest ones. */
    private fun noteReplay(scopedId: String, seqs: List<Long>, known: Long, isStart: Boolean) {
        if (isStart) replaying.add(scopedId) else if (scopedId !in replaying) return
        var last = known.takeIf { !isStart }
        for (seq in seqs.sorted()) {
            if (last == null || seq > last + 1) replayStart[scopedId] = seq
            last = maxOf(last ?: seq, seq)
        }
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
        noteReplay(scopedId, seqs, known, isStart = startsReplay && known == 0L)
        val isFirstReplay = startsReplay && known > 0L
        val firstNew = seqs.filter { it > known }.minOrNull()
        val gap = if (isFirstReplay && firstNew != null && firstNew > known + 1) ThreadHistoryGap(known, firstNew) else null
        // Lines from before an earlier jump can still be missing, and only one hole is filled at a time.
        val hole = gap?.let { synchronized(holeLock) { Hole(minOf(known, holes[scopedId]?.after ?: known), it.before).also { hole -> holes[scopedId] = hole } } }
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
        if (first != null) flow?.update { shown ->
            val arrived = shown?.gaps?.without(first, seqs.max()) ?: return@update shown
            val gaps = if (gap == null) arrived else arrived.withGap(gap.after, gap.before)
            if (gaps === shown.gaps) shown else shown.copy(gaps = gaps)
        }
        // No page has come yet that could say so.
        if (scopedId in replaying && (replayStart[scopedId] ?: 0L) > 1L) flow?.update { shown -> if (shown?.hasMoreHistory == false) shown.copy(hasMoreHistory = true) else shown }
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
