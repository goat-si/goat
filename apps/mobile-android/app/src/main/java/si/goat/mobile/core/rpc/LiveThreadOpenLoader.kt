package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.AbstractCoroutineContextElement
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.update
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
 * for it first makes the page wait behind it.
 */
internal class LiveThreadOpenLoader(
    private val sync: LiveGoatCoreClientOutboxSync,
    private val pages: LiveThreadPageCache,
    private val clockMs: () -> Long,
) {
    /** A thread between the tap and its subscription. Leaving it in the meantime takes [wanted] back. */
    private class Opening { var wanted = true }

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
    }

    /** True while the newest messages were never confirmed by the computer, or the last try to do so failed. */
    fun needsPage(scopedId: String): Boolean = sync.needsPage(scopedId)

    /** Loads the newest page, then runs [subscribe], also after a failure, so live messages can still arrive. */
    fun open(rt: LiveGoatCoreClientRuntime, scoped: HostScopedThreadId, subscribe: () -> Unit) {
        attach(rt)
        val key = scoped.compositeId
        val opening = Opening()
        openings.putIfAbsent(key, opening)?.let { running ->
            synchronized(running) { running.wanted = true }
            return
        }
        ThreadSyncStore.launchTracked(rt.scope, key) {
            val outcome = try {
                load(scoped, again = false)
            } finally {
                openings.remove(key, opening)
            }
            val follows = synchronized(opening) { opening.wanted.also { if (it) subscribe() } }
            val before = outcome.olderBefore
            if (follows && before != null) rt.scope.launch { fillOlder(scoped, before) }
        }
    }

    /** Nobody looks at the thread any more. The page still loads, for the cache, and nothing is subscribed. */
    fun leave(scopedId: String) {
        openings[scopedId]?.let { synchronized(it) { it.wanted = false } }
    }

    /** Reads the newest page. With [again], a read that already runs is followed by one more. */
    suspend fun reload(scoped: HostScopedThreadId) {
        load(scoped, again = true)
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
                outcome = read(scoped)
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
        val params = JSONObject().put("threadId", scoped.threadId).put("before", MAX_SAFE_WIRE_INTEGER).put("limit", FIRST_PAGE_LINES)
        machine?.let { params.put("machine", it) }
        val result = readPage(transport, params)
        var bytes = 0
        val outcome = when (result) {
            is CoreValueResult.Success -> {
                bytes = result.value.toByteArray(Charsets.UTF_8).size
                accept(scoped, transport, result.value)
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
        val patience = RpcPatience(PAGE_MAX_TIMEOUT_MS) {
            val lastFrame = transport?.let { rt.lastInboundFrameMsByEnv[it] } ?: 0L
            clockMs() - lastFrame <= RECEIVING_WINDOW_MS
        }
        return withContext(patience) { rt.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null, PAGE_TIMEOUT_MS) }
    }

    private fun accept(scoped: HostScopedThreadId, transport: String?, raw: String): Outcome {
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
        val keptOlder = sync.applyLoadedThreadPage(scoped, transport, page, raw, fromBaselineCache = false).keptOlder
        pages.saveNewest(scoped.environmentId, scoped.threadId, page.maxSeq.takeIf { it > 0L } ?: sync.latestSeq(key), raw, clockMs())
        ThreadOpenStore.confirmed(key, clockMs())
        return Outcome(isFresh = true, olderBefore = page.oldestSeq?.takeIf { page.hasMore && it > 1L && !keptOlder })
    }

    private fun fail(scoped: HostScopedThreadId, failure: CoreValueResult.Failure) {
        val connected = sync.isMachineConnected(scoped.environmentId)
        ThreadOpenStore.failed(scoped.compositeId, problemOf(failure, connected), failure.message)
        sync.updateThread(scoped.compositeId) { current ->
            val isEmpty = !current.hasLoadedHistory && current.items.isEmpty()
            // Only the connection says whether the computer is offline. A slow answer does not.
            current.copy(isOffline = !connected, loadError = if (isEmpty && connected) failure.message else current.loadError)
        }
    }

    private suspend fun fillOlder(scoped: HostScopedThreadId, before: Long) {
        sync.loadOlderPage(scoped, limit = FILL_LINES, onlyBefore = before) { raw -> pages.saveOlder(scoped.environmentId, scoped.threadId, raw) }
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
        const val FILL_LINES = 70
        const val PAGE_TIMEOUT_MS = 30_000L
        const val PAGE_MAX_TIMEOUT_MS = 60_000L
        /** On a slow link a single frame can take several seconds. */
        private const val RECEIVING_WINDOW_MS = 10_000L
        private const val MAX_SAFE_WIRE_INTEGER = 9_007_199_254_740_991L
        private val ERROR_CODE = Regex("[a-z0-9_]{1,40}")
        private val SIGN_IN_CODES = setOf("revoked", "unauthorized", "unauthenticated", "not_admitted")
        private val GONE_CODES = setOf("thread_not_found", "not_found", "thread_deleted")
        private val SLOW_CODES = setOf("remote_unreachable", "pending_limit_exceeded", "timeout")

        fun problemOf(failure: CoreValueResult.Failure, connected: Boolean): ThreadLoadProblem = when {
            failure.errorCode in SIGN_IN_CODES -> ThreadLoadProblem.SIGN_IN
            !connected -> ThreadLoadProblem.CONNECTION_LOST
            failure.errorCode in GONE_CODES -> ThreadLoadProblem.DELETED
            failure.isUnavailable || failure.errorCode in SLOW_CODES -> ThreadLoadProblem.NO_ANSWER
            else -> ThreadLoadProblem.HOST_ERROR
        }
    }
}

/**
 * Replayed lines without the starts and ends of turns this phone already knows ([knownSeq] is its newest line). A replay repeats
 * the turns before the newest page and comes in several parts, and a turn that starts closes every other open one. An old turn in
 * the first part would so end the one that runs now.
 */
internal fun List<JSONObject>.withoutKnownTurns(knownSeq: Long): List<JSONObject> {
    if (knownSeq <= 0L) return this
    fun isKnown(line: JSONObject) = line.optLong("seq", 0L) in 1L..knownSeq &&
        line.optString("type").let { it.equals("run.started", ignoreCase = true) || it.equals("run.finished", ignoreCase = true) }
    return if (none(::isKnown)) this else filterNot(::isKnown)
}
