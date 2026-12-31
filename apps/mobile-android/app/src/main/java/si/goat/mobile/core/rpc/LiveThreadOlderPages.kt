package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary

private const val TOO_LARGE_LINE_PREFIX = "too-large-line:"

/** Stands where the log has a line that no page can carry. */
internal fun isTooLargeLineId(id: String): Boolean = id.startsWith(TOO_LARGE_LINE_PREFIX)

/**
 * The pages before the ones a thread shows. A load only ends the history when the computer says so: a page that is lost, too large or
 * without anything to show leads to another request or to a failure the person can retry.
 */
internal class LiveThreadOlderPages(
    private val sync: LiveGoatCoreClientOutboxSync,
    private val frames: LiveGoatCoreClientFrames,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val oldestLoadedSeqByThread: ConcurrentHashMap<String, Long>,
    private val defaultThreadSnapshot: (String) -> ThreadDetailSnapshot,
    private val transportAndMachine: (HostScopedThreadId) -> Pair<String?, JSONObject?>,
    private val clockMs: () -> Long,
) {
    /** One load. Whoever asks meanwhile waits for it. [savers] get the page that ends right before their line. */
    private class Flight {
        val done = CompletableDeferred<CoreActionResult?>()
        val savers = CopyOnWriteArrayList<Pair<Long, (String) -> Unit>>()
    }

    /** The line before which the next older page ends. Changed under [LiveGoatCoreClientOutboxSync.pageLock]. */
    val oldestSeq = ConcurrentHashMap<String, Long>()
    val hasMore = ConcurrentHashMap<String, Boolean>()
    private val resets = ConcurrentHashMap<String, Int>()
    private val savedBeforeReset = ConcurrentHashMap.newKeySet<String>()
    private val flights = ConcurrentHashMap<String, Flight>()
    private val readBack = ConcurrentHashMap.newKeySet<String>()
    /** Fewer lines than usual, after a page that did not get through. */
    private val lineLimits = ConcurrentHashMap<String, Int>()

    /** Changes when the computer starts the log anew. A page that was asked for before that belongs to the old one. */
    fun generation(key: String): Int = resets[key] ?: 0

    /** True while the page saved on this phone can only be from a log that is gone. */
    fun isSavedPageOutdated(key: String): Boolean = key in savedBeforeReset
    fun savedFreshPage(key: String) { savedBeforeReset.remove(key) }

    fun startOver(key: String) {
        resets.merge(key, 1, Int::plus)
        savedBeforeReset.add(key)
        forget(key)
    }

    /** Somebody scrolled up and loaded older messages of this thread. */
    fun isReadBack(key: String): Boolean = key in readBack

    fun forget(key: String) {
        readBack.remove(key)
        oldestSeq.remove(key)
        hasMore.remove(key)
        lineLimits.remove(key)
    }

    /** With [onlyBefore], does nothing once the thread reaches further back than that line. */
    suspend fun load(
        scoped: HostScopedThreadId,
        lines: Int,
        onlyBefore: Long? = null,
        maxPageLimit: Int = MAX_PAGE_LIMIT,
        hasVisibleItem: (List<ThreadFeedItem>) -> Boolean = { it.isNotEmpty() },
        onRaw: (String) -> Unit = {},
    ): CoreActionResult {
        val key = scoped.compositeId
        if (onlyBefore == null) readBack.add(key)
        while (true) {
            if (onlyBefore != null && oldestSeq[key] != onlyBefore) return CoreActionResult.Accepted
            val mine = Flight()
            val running = flights.putIfAbsent(key, mine)
            if (onlyBefore != null) (running ?: mine).savers += onlyBefore to onRaw
            if (running != null) {
                // Null when whoever read it was cancelled. Then this one reads.
                running.done.await()?.let { return it }
                continue
            }
            var result: CoreActionResult? = null
            try {
                result = read(scoped, lines, maxOf(lines, maxPageLimit), hasVisibleItem, mine)
                return result
            } finally {
                flights.remove(key, mine)
                mine.done.complete(result)
            }
        }
    }

    private suspend fun read(
        scoped: HostScopedThreadId,
        lines: Int,
        maxPageLimit: Int,
        hasVisibleItem: (List<ThreadFeedItem>) -> Boolean,
        flight: Flight,
    ): CoreActionResult {
        val key = scoped.compositeId
        frames.threadFrames.continueReplayGap(scoped)
        var barePages = 0
        var restarts = 0
        var requestedLines = lines
        var triedNewSocket = false
        var triedFewerLines = false
        while (true) {
            if (!(hasMore[key] ?: (threadFlows[key]?.value?.hasMoreHistory == true))) return end(key)
            val before = oldestSeq[key] ?: confirmedOldest(scoped)
                ?: return if (hasMore[key] == false) end(key) else CoreActionResult.Unavailable("The newest messages have not arrived yet.")
            if (before <= 1L) return end(key)
            val asked = generation(key)
            val limit = minOf(requestedLines, lineLimits[key] ?: requestedLines)
            val (transport, machine) = transportAndMachine(scoped)
            val params = JSONObject().put("threadId", scoped.threadId).put("before", before).put("limit", limit)
            machine?.let { params.put("machine", it) }
            val socket = sync.openLoader.socketId(scoped)
            val askedAt = clockMs()
            val isPlaced = when (val answer = sync.openLoader.readPageOverOneConnection(scoped, transport, params)) {
                is CoreValueResult.Failure -> {
                    val now = sync.openLoader.socketId(scoped)
                    when {
                        // The first line of a page always goes, so a page is only too large because of the one line right before [before].
                        answer.errorCode == PAYLOAD_TOO_LARGE && limit > 1 -> { lineLimits[key] = 1; continue }
                        answer.errorCode == PAYLOAD_TOO_LARGE -> {
                            lineLimits.remove(key)
                            place(key, asked, before, before - 1, more = before - 1 > 1L, listOf(tooLargeLine(before - 1)), emptyList())
                        }
                        // The connection was replaced under the question. The new one was not asked yet.
                        !triedNewSocket && socket != null && now != null && now != socket -> { triedNewSocket = true; continue }
                        answer.errorCode == RPC_OUTCOME_UNKNOWN && !triedFewerLines && now != null && limit > FEW_LINES -> {
                            triedFewerLines = true
                            lineLimits[key] = FEW_LINES
                            continue
                        }
                        else -> return if (answer.isUnavailable) CoreActionResult.Unavailable(answer.message) else CoreActionResult.Rejected(answer.message)
                    }
                }
                is CoreValueResult.Success -> {
                    val page = try {
                        LiveGoatCoreClientProjections.parseThreadPage(answer.value)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        return CoreActionResult.Rejected("read_page answer: ${error::class.simpleName}")
                    }
                    // More lines again once they come quickly. Otherwise each larger page would first cost its whole timeout.
                    if (limit < requestedLines && clockMs() - askedAt < QUICK_MS) lineLimits[key] = minOf(maxPageLimit, limit * 2)
                    noteOwners(scoped, page.items)
                    val oldest = page.oldestSeq
                    val placed = when {
                        // The computer cannot read these lines itself. Where the page began it does not say, only that this one line is gone.
                        oldest == null && page.items.isEmpty() && saysMore(answer.value) ->
                            place(key, asked, before, before - 1, more = before - 1 > 1L, emptyList(), emptyList())
                        oldest == null -> place(key, asked, before, before, more = false, page.items, page.runBoundaries)
                        oldest >= before && page.hasMore -> return CoreActionResult.Rejected("The computer sent no older line.")
                        else -> place(key, asked, before, minOf(oldest, before), more = page.hasMore && oldest > 1L, page.items, page.runBoundaries, page.maxSeq)
                    }
                    if (placed) {
                        flight.savers.filter { it.first == before }.forEach { it.second(answer.value) }
                        if (hasVisibleItem(page.items) || hasMore[key] != true) return CoreActionResult.Accepted
                    }
                    placed
                }
            }
            if (isPlaced) {
                barePages += 1
                // Escalate page size across consecutive bare/hidden-only pages up to host max (500).
                if (requestedLines < maxPageLimit) requestedLines = minOf(maxPageLimit, requestedLines * 2)
            } else {
                restarts += 1
            }
            if (restarts >= MAX_RESTARTS) return CoreActionResult.Unavailable("Could not load earlier messages.")
            // Whoever asked sees that the thread moved, and asks again when that is not enough.
            if (barePages >= MAX_BARE_PAGES) return CoreActionResult.Accepted
        }
    }

    private fun end(key: String): CoreActionResult {
        // A thread that was let go meanwhile starts with nothing known.
        threadFlows[key]?.let { flow ->
            hasMore[key] = false
            flow.update { if (it?.hasMoreHistory == true) it.copy(hasMoreHistory = false) else it }
        }
        return CoreActionResult.Accepted
    }

    /** What shows was saved on this phone or came as a replay. Only the newest page says which lines are really there. */
    private suspend fun confirmedOldest(scoped: HostScopedThreadId): Long? {
        if (!sync.isMachineConnected(scoped.environmentId)) return null
        sync.openLoader.confirm(scoped)
        return oldestSeq[scoped.compositeId]
    }

    /** Puts a page under the rows. False when the thread no longer begins at [before], because then lines would be missing in between. */
    private fun place(
        key: String, asked: Int, before: Long, oldest: Long, more: Boolean, items: List<ThreadFeedItem>, runs: List<ThreadRunBoundary>, newest: Long = oldest,
    ): Boolean = synchronized(sync.pageLock) {
        if (generation(key) != asked || oldestSeq[key] != before) return false
        oldestSeq[key] = oldest
        oldestLoadedSeqByThread.merge(key, oldest, ::minOf)
        hasMore[key] = more
        threadFlows.getOrPut(key) { MutableStateFlow(defaultThreadSnapshot(key)) }.update { current ->
            val base = current ?: defaultThreadSnapshot(key)
            val threadId = HostScopedThreadId.parse(key).threadId
            val rows = ThreadPageMerge.withKnownAnswers(joined(base.items, items, newest).withoutAskedAnew(threadId), threadId)
            base.copy(items = rows, runBoundaries = joinedRuns(base.runBoundaries, runs), hasMoreHistory = more, oldestSeq = oldest, gaps = base.gaps.without(oldest, before - 1))
        }
        true
    }

    /** Newest first. The older rows go to the end, so the list keeps its place. */
    private fun joined(current: List<ThreadFeedItem>, older: List<ThreadFeedItem>, newest: Long): List<ThreadFeedItem> {
        val shown = ThreadPageMerge.withReportUploads(current, older)
        val ids = shown.mapTo(HashSet()) { it.id }
        val fresh = older.filter { ids.add(it.id) }
        // A replay of a branched thread can bring single rows from far back.
        val hasOlderRows = shown.any { (it.seq ?: 0L) in 1L until newest }
        // Such an item belongs to a request on a newer page, so it is no row of its own.
        val hasItemOnly = fresh.any { it.approval?.isItemOnly == true || it.ask?.isItemOnly == true }
        return if (hasOlderRows || hasItemOnly) LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(shown, fresh.asReversed()) else ThreadPageMerge.withoutCopies(shown + fresh)
    }

    private fun joinedRuns(shown: List<ThreadRunBoundary>, older: List<ThreadRunBoundary>): List<ThreadRunBoundary> {
        val byId = LinkedHashMap<String, ThreadRunBoundary>()
        older.forEach { byId[it.runId] = it }
        for (run in shown) {
            val known = byId[run.runId]
            // Without an end of its own, or with a guessed one, the run takes the end that the log has.
            val end = known?.takeIf { it.finishedAtEpochMs != null && (run.finishedAtEpochMs == null || run.isEndGuessed) } ?: run
            byId[run.runId] = end.copy(startedAtEpochMs = known?.startedAtEpochMs ?: run.startedAtEpochMs)
        }
        return byId.values.toList()
    }

    private fun noteOwners(scoped: HostScopedThreadId, items: List<ThreadFeedItem>) = items.forEach { item ->
        item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
        item.ask?.let { ask ->
            frames.recordThreadRequestTarget(ask.askId, scoped.environmentId, scoped.threadId)
            frames.recordAskQuestionId(ask.askId, ask.questionId)
        }
        item.attachments.forEach { frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, it.id) }
    }

    private fun saysMore(raw: String): Boolean {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return false
        return (root.optJSONObject("page") ?: root).optBoolean("hasMore", false)
    }

    internal companion object {
        const val PAYLOAD_TOO_LARGE = "payload_too_large"
        const val MAX_PAGE_LIMIT = 500
        private const val FEW_LINES = 25
        private const val QUICK_MS = 5_000L
        /** Pages without a visible message that one load bridges through (escalating up to 500 lines/page). */
        const val MAX_BARE_PAGES = 24
        private const val MAX_RESTARTS = 3

        fun tooLargeLine(seq: Long) = ThreadFeedItem(
            id = "$TOO_LARGE_LINE_PREFIX$seq", kind = ThreadMessageKind.SYSTEM, authorLabel = "", body = "This message is too large to load here.",
            timestampLabel = "", seq = seq,
        )
    }
}
