package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.ThreadLoadProblem
import si.goat.mobile.features.threads.detail.ThreadOpenStore
import si.goat.mobile.features.threads.detail.ThreadSyncStore

/**
 * Lets one read wait past its timeout, up to [maxMs], for as long as the connection still delivers. A slow link sends the answer
 * behind everything already queued on the socket, so frames that arrive mean the answer is on its way.
 */
internal class RpcPatience(val maxMs: Long, private val isReceiving: () -> Boolean) : AbstractCoroutineContextElement(Key) {
    companion object Key : CoroutineContext.Key<RpcPatience> {
        private const val STEP_MS = 5_000L
    }

    suspend fun <T : Any> awaitLonger(waitedMs: Long, await: suspend () -> T): T? {
        var waited = waitedMs
        while (waited < maxMs && isReceiving()) {
            val step = minOf(STEP_MS, maxMs - waited)
            withTimeoutOrNull(step) { await() }?.let { return it }
            waited += step
        }
        return null
    }
}

/**
 * Opens a thread so that a slow connection shows messages first: what this phone saved, then a small newest page, and only when
 * that page settled the live subscription and the older lines. The subscription replays messages the page already has, so asking
 * for it first makes the page wait behind it. A page that takes longer than [PAGE_HEAD_START_MS] no longer holds up what is live.
 */
internal class LiveThreadOpenLoader(
    private val sync: LiveGoatCoreClientOutboxSync,
    private val pages: LiveThreadPageCache,
    private val coverage: LiveThreadCoverage,
    private val clockMs: () -> Long,
) {
    /** A thread between the tap and its subscription, over one connection. Leaving it in the meantime takes [wanted] back. */
    private class Opening(val socketId: String?) {
        var wanted = true
        var isOver = false
        /** The page had its head start. Whoever wants the thread is subscribed at once. */
        var isDue = false
        @Volatile var job: Job? = null
    }

    /** One read of the newest page. Whoever asks meanwhile shares it. [again] asks for one more, however many asked. */
    private class Flight {
        val done = CompletableDeferred<Outcome?>()
        @Volatile var again = false
    }

    /** [olderBefore] is the oldest line of a page with nothing older behind it on this phone, where the background fill starts. */
    private class Outcome(val isFresh: Boolean, val olderBefore: Long? = null)

    private val openings = ConcurrentHashMap<String, Opening>()
    private val flights = ConcurrentHashMap<String, Flight>()
    @Volatile private var runtime: LiveGoatCoreClientRuntime? = null

    fun attach(rt: LiveGoatCoreClientRuntime) {
        runtime = rt
        coverage.onJoined = sync::joinSavedRows
        coverage.onHole = { key, hole -> rt.scope.launch { fillHole(sync.resolveScopedThreadId(key), hole) } }
    }

    /** True while the newest messages were never confirmed by the computer, or the last try to do so failed. */
    fun needsPage(scopedId: String): Boolean = sync.needsPage(scopedId)

    /** Loads the newest page, then runs [subscribe], also after a failure, so live messages can still arrive. */
    fun open(rt: LiveGoatCoreClientRuntime, scoped: HostScopedThreadId, subscribe: () -> Unit) {
        attach(rt)
        val key = scoped.compositeId
        val opening = Opening(socketId(scoped))
        while (true) {
            val running = openings.putIfAbsent(key, opening) ?: break
            val joins = synchronized(running) {
                if (running.isOver) return@synchronized false
                // Over a connection that is gone no answer comes any more.
                running.wanted = running.socketId == opening.socketId
                if (running.wanted && running.isDue) subscribe()
                running.wanted
            }
            if (joins) return
            openings.remove(key, running)
            running.job?.cancel()
        }
        opening.job = ThreadSyncStore.launchTracked(rt.scope, key) {
            var before: Long? = null
            val headStart = rt.scope.launch {
                delay(PAGE_HEAD_START_MS)
                synchronized(opening) {
                    if (opening.isOver) return@synchronized
                    opening.isDue = true
                    if (opening.wanted && socketId(scoped) == opening.socketId) subscribe()
                }
            }
            try {
                before = load(scoped, again = false).olderBefore
            } finally {
                headStart.cancel()
                // A cancelled load has nobody to subscribe for: another one took its place, or the client ends.
                val isActive = currentCoroutineContext().isActive
                val follows = synchronized(opening) {
                    opening.isOver = true
                    openings.remove(key, opening)
                    (opening.wanted && isActive).also { if (it) subscribe() }
                }
                if (!follows) before = null
            }
            before?.let { rt.scope.launch { fillOlder(scoped, it) } }
        }
    }

    fun isAttached(transport: String?): Boolean = transport != null && runtime?.attachedSockets?.containsKey(transport) == true

    fun socketId(scoped: HostScopedThreadId): String? {
        val transport = sync.routeOf(scoped).first ?: return null
        return runtime?.attachedSockets?.get(transport)?.socketId
    }

    /** Nobody looks at the thread any more. The page still loads, for the cache, and nothing is subscribed. */
    fun leave(scopedId: String) {
        openings[scopedId]?.let { synchronized(it) { it.wanted = false } }
    }

    /** Reads the newest page. With [again], a read that already runs is followed by one more. */
    suspend fun reload(scoped: HostScopedThreadId) {
        load(scoped, again = true)
    }

    /** Reads the newest page, or waits for the read that already runs. */
    suspend fun confirm(scoped: HostScopedThreadId) {
        load(scoped, again = false)
    }

    private suspend fun load(scoped: HostScopedThreadId, again: Boolean): Outcome {
        val key = scoped.compositeId
        while (true) {
            val mine = Flight()
            val running = flights.putIfAbsent(key, mine)
            if (running != null) {
                if (again) running.again = true
                // Null when whoever read it was cancelled. Then this one reads.
                running.done.await()?.let { return it }
                continue
            }
            var outcome: Outcome? = null
            try {
                val socket = socketId(scoped)
                val log = sync.older.generation(key)
                outcome = read(scoped)
                // The log started anew under the question, so the answer was about the old one.
                if (sync.older.generation(key) != log) outcome = read(scoped)
                // The connection was replaced under the question. The new one was not asked yet.
                if (!outcome.isFresh && socket != null && socketId(scoped).let { it != null && it != socket }) outcome = read(scoped)
            } finally {
                flights.remove(key, mine)
                mine.done.complete(outcome)
            }
            if (mine.again && outcome?.isFresh == true) runtime?.scope?.launch { load(scoped, again = false) }
            return requireNotNull(outcome)
        }
    }

    private suspend fun read(scoped: HostScopedThreadId): Outcome {
        val key = scoped.compositeId
        val startedAt = clockMs()
        val (transport, machine) = sync.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        if (transport != null && machine != null) sync.onEnsureRemoteProviders?.invoke(transport, machine)
        val cachedMs = if (sync.showSavedPage(scoped, transport)) clockMs() - startedAt else null
        ThreadOpenStore.loading(key)
        val log = sync.older.generation(key)
        val knownBefore = coverage.newest(key) // With the saved page, so that its rows do not count as live ones.
        val params = JSONObject()
            .put("threadId", scoped.threadId)
            .put("before", MAX_SAFE_WIRE_INTEGER)
            .put("limit", FIRST_PAGE_LINES)
            .put("maxBytes", PAGE_MAX_BYTES)
        machine?.let { params.put("machine", it) }
        var result = readPage(transport, params)
        for (fewer in FEWER_FIRST_PAGE_LINES) {
            if ((result as? CoreValueResult.Failure)?.errorCode != LiveThreadOlderPages.PAYLOAD_TOO_LARGE) break
            params.put("limit", fewer)
            result = readPage(transport, params)
        }
        var bytes = 0
        val outcome = when (result) {
            is CoreValueResult.Success -> {
                bytes = result.value.toByteArray(Charsets.UTF_8).size
                accept(scoped, transport, result.value, knownBefore, log)
            }
            is CoreValueResult.Failure -> {
                fail(scoped, result)
                Outcome(isFresh = false)
            }
        }
        log(result, transport, machine != null, bytes, cachedMs, clockMs() - startedAt)
        return outcome
    }

    /** A read_page with the patience a slow connection needs. */
    suspend fun readPage(transport: String?, params: JSONObject): CoreValueResult<String> {
        val rt = runtime ?: return sync.performRead(transport, params)
        val socket = transport?.let { rt.attachedSockets[it]?.socketId }
        val patience = RpcPatience(PAGE_MAX_TIMEOUT_MS) {
            val lastFrame = transport?.let { rt.lastInboundFrameMsByEnv[it] } ?: 0L
            // Frames on another connection say nothing about an answer on this one.
            clockMs() - lastFrame <= RECEIVING_WINDOW_MS && transport?.let { rt.attachedSockets[it]?.socketId } == socket
        }
        return rt.fastRecovery.watching(transport, isArrived = { it is CoreValueResult.Success }) {
            withContext(patience) { rt.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null, PAGE_TIMEOUT_MS) }
        }
    }

    /** Like [readPage], and gives up when the connection is replaced: no answer comes over the old one, and nobody says so. */
    suspend fun readPageOverOneConnection(scoped: HostScopedThreadId, transport: String?, params: JSONObject): CoreValueResult<String> = coroutineScope {
        val socket = socketId(scoped)
        val answer = async { readPage(transport, params) }
        while (true) {
            withTimeoutOrNull(SOCKET_CHECK_MS) { answer.await() }?.let { return@coroutineScope it }
            if (socket != null && socketId(scoped).let { it != null && it != socket }) break
        }
        answer.cancel()
        CoreValueResult.Failure("The connection was replaced.", isUnavailable = true, errorCode = RPC_OUTCOME_UNKNOWN)
    }

    private fun accept(scoped: HostScopedThreadId, transport: String?, raw: String, knownBefore: Long, log: Int): Outcome {
        val key = scoped.compositeId
        sync.readPageFullParseCount.incrementAndGet()
        val page = try {
            LiveGoatCoreClientProjections.parseThreadPage(raw)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            fail(scoped, CoreValueResult.Failure("read_page answer: ${error::class.simpleName}"))
            return Outcome(isFresh = false)
        }
        val keptOlder = synchronized(sync.pageLock) {
            if (sync.older.generation(key) != log) return Outcome(isFresh = false)
            sync.applyLoadedThreadPage(scoped, transport, page, raw, fromBaselineCache = false, knownBefore = knownBefore).keptOlder
        }
        pages.saveNewest(scoped.environmentId, scoped.threadId, page.maxSeq.takeIf { it > 0L } ?: sync.latestSeq(key), raw, clockMs())
        sync.older.savedFreshPage(key)
        ThreadOpenStore.confirmed(key, clockMs())
        runtime?.threadRetry?.forget(key)
        return Outcome(isFresh = true, olderBefore = page.oldestSeq?.takeIf { page.hasMore && it > 1L && !keptOlder })
    }

    private fun fail(scoped: HostScopedThreadId, failure: CoreValueResult.Failure, retries: Boolean = true) {
        val connected = sync.isMachineConnected(scoped.environmentId)
        val problem = problemOf(failure, connected)
        ThreadOpenStore.failed(scoped.compositeId, problem, failure.message)
        sync.updateThread(scoped.compositeId) { current ->
            val isEmpty = !current.hasLoadedHistory && current.items.isEmpty()
            // Only the connection says whether the computer is offline. A slow answer does not.
            current.copy(isOffline = !connected, loadError = if (isEmpty && connected) failure.message else current.loadError)
        }
        if (retries) runtime?.threadRetry?.failed(scoped, problem)
    }

    private suspend fun fillOlder(scoped: HostScopedThreadId, before: Long) {
        sync.older.load(scoped, FILL_LINES, onlyBefore = before) { raw -> pages.saveOlder(scoped.environmentId, scoped.threadId, raw) }
    }

    /**
     * Brings in the lines a replay left out, newest first and under the messages that show. A long absence leaves out more than is
     * worth loading. Then the older rows go, and "Load earlier" continues from there without a break. A reader who loaded older messages
     * keeps them through a longer one.
     */
    private suspend fun fillHole(scoped: HostScopedThreadId, hole: LiveThreadCoverage.Hole) {
        val key = scoped.compositeId
        var before = hole.before
        var lines = HOLE_LINES
        var failures = 0
        sync.markGaps(key, hole, isStuck = false)
        while (coverage.isOpen(key, hole)) {
            if (runtime?.subscribedThreads?.contains(key) != true && !sync.relayRoutes.containsKey(key)) {
                hole.isLeft = true
                return
            }
            if (before <= hole.after + 1) {
                if (coverage.close(key, hole)) sync.closeGap(key, hole.after, hole.before)
                return
            }
            if (hole.before - before >= if (sync.older.isReadBack(key)) MAX_HOLE_LINES_READ_BACK else MAX_HOLE_LINES) {
                synchronized(sync.pageLock) {
                    coverage.whileOpen(key, hole) {
                        sync.dropRowsBefore(scoped, before)
                        coverage.close(key, hole)
                    }
                }
                return
            }
            val (transport, machine) = sync.routeOf(scoped)
            val params = JSONObject().put("threadId", scoped.threadId).put("before", before).put("limit", lines)
            val askedAt = clockMs()
            machine?.let { params.put("machine", it) }
            val result = readPage(transport, params)
            // The first line of a page always goes, so a page is only too large because of the one line right before [before].
            val isTooLarge = (result as? CoreValueResult.Failure)?.errorCode == LiveThreadOlderPages.PAYLOAD_TOO_LARGE
            if (isTooLarge && lines > 1) {
                lines = 1
                continue
            }
            val page = if (isTooLarge) ParsedThreadPage(listOf(LiveThreadOlderPages.tooLargeLine(before - 1)), maxSeq = before - 1, hasMore = true, oldestSeq = before - 1)
            else (result as? CoreValueResult.Success)?.let { runCatching { LiveGoatCoreClientProjections.parseThreadPage(it.value) }.getOrNull() }
            if (page == null) {
                failures += 1
                lines = FEW_HOLE_LINES
                if (failures == MAX_HOLE_FAILURES) {
                    // It stays open and says so. A refresh, or the next time the thread is followed, reads it again.
                    hole.isLeft = true
                    if (coverage.isOpen(key, hole)) sync.markGaps(key, hole, isStuck = true)
                    // Not by itself: the newest page would arrive, find the same lines missing and start all of this again without end.
                    val failure = result as? CoreValueResult.Failure ?: CoreValueResult.Failure("read_page answer")
                    if (coverage.isOpen(key, hole)) fail(scoped, failure, retries = false)
                    return
                }
                delay(1_000L * failures)
                continue
            }
            failures = 0
            if (clockMs() - askedAt < QUICK_MS) lines = minOf(lines * 2, HOLE_LINES)
            // Lines the computer cannot read come as a page without any. Where it began it does not say, only that this one line is gone.
            val first = page.oldestSeq?.takeIf { it < before } ?: (before - 1)
            if (!synchronized(sync.pageLock) { coverage.whileOpen(key, hole) { sync.mergeMissingPage(scoped, page, first, before) } }) return
            sync.joinSavedRows(key, page.items.mapTo(HashSet()) { it.id })
            before = if (page.hasMore) first else 0L
        }
    }

    /** What a report from a slow phone needs. Nothing here names a thread or repeats what was said in it. */
    private fun log(result: CoreValueResult<String>, transport: String?, relayedByHub: Boolean, bytes: Int, cachedMs: Long?, pageMs: Long) {
        val outcome = when (result) {
            is CoreValueResult.Success -> "ok"
            is CoreValueResult.Failure -> result.errorCode?.takeIf(ERROR_CODE::matches) ?: if (result.isUnavailable) "no_answer" else "error"
        }
        val path = when {
            transport == null -> "none"
            runtime?.isObservedDirectPath(transport) == true -> "direct"
            else -> "relay"
        }
        // The native client keeps to itself whether the host granted the compression this phone always offers.
        GoatCoreLog.i("thread_open result=$outcome path=$path via_hub=$relayedByHub zstd=offered bytes=$bytes cached_ms=${cachedMs ?: "-"} first_page_ms=$pageMs")
    }

    internal companion object {
        const val FIRST_PAGE_LINES = 30
        const val PAGE_MAX_BYTES = 512 * 1024
        private val FEWER_FIRST_PAGE_LINES = intArrayOf(10, 1)
        const val FILL_LINES = 70
        const val HOLE_LINES = 200
        const val MAX_HOLE_LINES = 600L
        const val MAX_HOLE_LINES_READ_BACK = 2_000L
        /** After a page that did not arrive. */
        private const val FEW_HOLE_LINES = 25
        private const val QUICK_MS = 5_000L
        private const val MAX_HOLE_FAILURES = 5
        private const val SOCKET_CHECK_MS = 1_000L
        const val PAGE_HEAD_START_MS = 2_000L
        const val PAGE_TIMEOUT_MS = 30_000L
        const val PAGE_MAX_TIMEOUT_MS = 60_000L
        /** On a slow link a single frame can take several seconds. */
        private const val RECEIVING_WINDOW_MS = 10_000L
        private const val MAX_SAFE_WIRE_INTEGER = 9_007_199_254_740_991L
        private val ERROR_CODE = Regex("[a-z0-9_]{1,40}")
        private val SIGN_IN_CODES = setOf("revoked", "unauthorized", "unauthenticated", "not_admitted")
        private val GONE_CODES = setOf("thread_not_found", "not_found", "thread_deleted")
        /** The store has no code of its own for a deleted thread (goat2-thread-store error.rs). */
        private val MISSING_THREAD = Regex("""\bthread \S+ does not exist""", RegexOption.IGNORE_CASE)
        private val SLOW_CODES = setOf("remote_unreachable", "pending_limit_exceeded", "timeout")

        fun problemOf(failure: CoreValueResult.Failure, connected: Boolean): ThreadLoadProblem = when {
            failure.errorCode in SIGN_IN_CODES -> ThreadLoadProblem.SIGN_IN
            !connected -> ThreadLoadProblem.CONNECTION_LOST
            failure.errorCode in GONE_CODES || MISSING_THREAD.containsMatchIn(failure.message) -> ThreadLoadProblem.DELETED
            failure.isUnavailable || failure.errorCode in SLOW_CODES -> ThreadLoadProblem.NO_ANSWER
            else -> ThreadLoadProblem.HOST_ERROR
        }
    }
}
