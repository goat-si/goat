package si.goat.mobile.features.bots

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveThreadPageCache
import si.goat.mobile.core.rpc.ParsedThreadPage
import si.goat.mobile.core.rpc.RpcPatience
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.rpc.withoutRows

/** The messages of a bot chat: what this phone saved, the newest page of the computer, and older pages on demand. */
internal class LiveGoatBotThreadPages(
    private val runtime: LiveGoatCoreClientRuntime,
    private val subscribedRemoteThreadSockets: ConcurrentHashMap<String, String>,
    private val sessionClearedMarkersByThread: ConcurrentHashMap<String, MutableList<ThreadFeedItem>>,
) {
    private val saved = LiveThreadPageCache(runtime.bridge)
    private val loadedPageThreadSockets = ConcurrentHashMap<String, String>()
    private val oldestSeqByThread = ConcurrentHashMap<String, Long>()
    private val hasMoreHistoryByThread = ConcurrentHashMap<String, Boolean>()
    private val failedThreads = ConcurrentHashMap.newKeySet<String>()

    private val currentThreads = ConcurrentHashMap.newKeySet<String>()

    /** The rows that show from this phone's copy, with their line numbers, until the computer sent its newest messages. */
    private val savedSeqsByThread = ConcurrentHashMap<String, Map<String, Long?>>()

    /** Chats whose newest page was older than the live lines and said something else than they did. */
    private val disputedThreads = ConcurrentHashMap.newKeySet<String>()

    /** The computer sent the newest messages of this chat, so what shows is not only the page this phone saved. */
    fun showsNewest(scopedKey: String): Boolean = scopedKey in currentThreads

    fun hasMore(scopedKey: String): Boolean = hasMoreHistoryByThread[scopedKey] == true

    /** The computer is connected, and the last read of its newest messages did not succeed. */
    fun failed(scopedKey: String): Boolean = scopedKey in failedThreads

    fun showSaved(route: BotTargetRoute, rawTid: String) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        val flow = runtime.threadFlows.getOrPut(scopedKey) { MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey)) }
        if (flow.value?.items?.isNotEmpty() == true) return
        val page = saved.load(route.effectiveEnvId.orEmpty(), rawTid) ?: return
        savedSeqsByThread[scopedKey] = page.page.items.associate { it.id to it.seq }
        // Only the computer knows whether a run is still on.
        show(route, rawTid, page.page, linesOf(page.raw), prependOlder = false, isSaved = true)
        page.page.oldestSeq?.let { oldestSeqByThread[scopedKey] = it }
        hasMoreHistoryByThread[scopedKey] = page.page.hasMore && (page.page.oldestSeq ?: 0L) > 1L
    }

    suspend fun open(route: BotTargetRoute, rawTid: String, forceReadPage: Boolean) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        showSaved(route, rawTid)
        runtime.refreshOutboxSnapshots()
        val transport = route.transportEnvId ?: return
        if (!runtime.isDirectlyConnected(transport)) return
        val socketId = runtime.resolveAttachedSocket(transport)?.socketId ?: return
        LiveGoatBotRelay.follow(route, rawTid, socketId, subscribedRemoteThreadSockets, runtime)
        val isNewConnection = loadedPageThreadSockets.put(scopedKey, socketId) != socketId
        // Messages of the time in between are missing until the page arrives.
        if (isNewConnection) currentThreads.remove(scopedKey)
        if (forceReadPage || isNewConnection) {
            var arrived = false
            try {
                arrived = read(route, rawTid, scopedKey, before = MAX_SAFE_WIRE_INTEGER, prependOlder = false)
            } finally {
                // Also when the read was cancelled, so that the next load asks again.
                if (!arrived) loadedPageThreadSockets.remove(scopedKey, socketId)
            }
            if (arrived) {
                currentThreads.add(scopedKey)
                failedThreads.remove(scopedKey)
                // Asked again, the computer answers with every line this phone had by then. Once settles it.
                if (disputedThreads.remove(scopedKey)) {
                    read(route, rawTid, scopedKey, before = MAX_SAFE_WIRE_INTEGER, prependOlder = false)
                    disputedThreads.remove(scopedKey)
                }
            } else if (runtime.isDirectlyConnected(transport)) {
                // Without a connection the chat says that the computer is away.
                failedThreads.add(scopedKey)
            }
        }
    }

    /** Null when there is nothing older. */
    suspend fun loadOlder(route: BotTargetRoute, rawTid: String, scopedKey: String): Boolean? {
        val before = oldestSeqByThread[scopedKey]
        if (!hasMore(scopedKey) || before == null || before <= 1L) {
            hasMoreHistoryByThread[scopedKey] = false
            return null
        }
        return read(route, rawTid, scopedKey, before = before, prependOlder = true)
    }

    private suspend fun read(route: BotTargetRoute, rawTid: String, scopedKey: String, before: Long, prependOlder: Boolean): Boolean {
        val transport = route.transportEnvId ?: return false
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("before", before)
            .put("limit", PAGE_LIMIT)
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        // On a slow link the answer comes behind everything already queued, so frames that still arrive mean it is on its way.
        val patience = RpcPatience(MAX_WAIT_MS) {
            runtime.clockMs() - (runtime.lastInboundFrameMsByEnv[transport] ?: 0L) <= RECEIVING_WINDOW_MS
        }
        val newestBefore = runtime.frames.coverage.newest(scopedKey)
        val endedBefore = runtime.threadFlows[scopedKey]?.value?.runBoundaries.orEmpty().mapNotNullTo(HashSet()) { run -> run.runId.takeIf { run.finishedAtEpochMs != null } }
        val res = withContext(patience) { runtime.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null) }
        if (res !is CoreValueResult.Success) {
            if (prependOlder) hasMoreHistoryByThread[scopedKey] = false
            return false
        }
        val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
        val queuedBefore = queuedIds(scopedKey)
        LiveGoatBotParityCalls.keepQueue(scopedKey, res.value, prependOlder)
        if (!prependOlder && runtime.frames.coverage.newest(scopedKey) > page.maxSeq && queuedIds(scopedKey) != queuedBefore) disputedThreads.add(scopedKey)
        val lines = linesOf(res.value)
        val nextOldest = page.oldestSeq
        if (prependOlder) {
            val advanced = nextOldest != null && nextOldest < before
            if (advanced) oldestSeqByThread[scopedKey] = nextOldest!!
            // Guard against infinite pagination loop when host returns empty items or non-advancing cursor.
            hasMoreHistoryByThread[scopedKey] = page.hasMore && advanced && page.items.isNotEmpty() && (nextOldest ?: 0L) > 1L
        } else {
            if (nextOldest != null) oldestSeqByThread[scopedKey] = nextOldest
            hasMoreHistoryByThread[scopedKey] = page.hasMore && (nextOldest ?: 0L) > 1L
            if (page.items.isNotEmpty()) saved.saveNewest(route.effectiveEnvId.orEmpty(), rawTid, page.maxSeq, res.value, runtime.clockMs())
        }
        show(route, rawTid, page, lines, prependOlder, isSaved = false, endedBefore = if (page.maxSeq >= newestBefore) endedBefore else emptySet())
        return true
    }

    private fun queuedIds(scopedKey: String): List<String> = ServerQueueAndHoldStore.serverQueuedFor(scopedKey).map { it.id }

    private fun linesOf(raw: String): JSONArray? {
        val root = runCatching { JSONObject(raw) }.getOrNull()
        return root?.optJSONArray("lines") ?: root?.optJSONObject("page")?.optJSONArray("lines")
    }

    private fun show(
        route: BotTargetRoute, rawTid: String, page: ParsedThreadPage, lines: JSONArray?, prependOlder: Boolean, isSaved: Boolean,
        endedBefore: Set<String> = emptySet(),
    ) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        if (lines != null && runtime.frames.threadModels.current(scopedKey).modelId.isEmpty()) {
            for (i in 0 until lines.length()) lines.optJSONObject(i)?.let { runtime.frames.threadModels.line(scopedKey, it) }
        }
        // The page is read for this thread, whether or not it names it.
        if (lines != null) ThreadLogNotes.record(rawTid, (0 until lines.length()).mapNotNull(lines::optJSONObject), isPage = true)
        val cachedMarkers = sessionClearedMarkersByThread[scopedKey]?.let { synchronized(it) { it.toList() } }.orEmpty()
        val isNewest = !prependOlder && !isSaved
        val savedSeqs = savedSeqsByThread[scopedKey].orEmpty()
        // What the page holds is not being written any more, as in any other thread. A reply would show twice otherwise.
        val written = if (isNewest) runtime.frames.threadFrames.live.logHolds(scopedKey, page.items) else emptySet()
        var isDisputed = false
        runtime.threadFlows.getOrPut(scopedKey) { MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey)) }.update { current ->
            val base = (current ?: runtime.defaultThreadSnapshot(scopedKey)).withoutRows(written)
            val nowMs = runtime.clockMs()
            val runs = when {
                isNewest -> LiveGoatBotPageMerge.runs(page, base, runtime.frames.coverage.newest(scopedKey), endedBefore, nowMs)
                isSaved -> LiveGoatBotPageMerge.Runs(page.runBoundaries.ifEmpty { base.runBoundaries }, base.isStreaming)
                else -> LiveGoatBotPageMerge.runsWithOlder(page, base, nowMs)
            }
            isDisputed = runs.isDisputed
            val newerRows = if (isNewest) LiveGoatBotPageMerge.newerRows(page, base.items, savedSeqs, runs) else emptyList()
            val rows = LiveGoatBotFrameBuilders.mergeThreadPageWithSessionCleared(
                base.items, page.items, lines, cachedMarkers, prependOlder, nowMs, newerRows,
            ).toMutableList()
            // The page can ask again what was answered while it was on its way.
            ThreadLogFactsStore.outcomesFor(rawTid).resolutions.forEach { LiveGoatCoreClientProjections.applyRequestResolution(it, rows) }
            base.copy(
                items = rows,
                runBoundaries = runs.boundaries,
                isStreaming = runs.isStreaming,
                isOffline = route.transportEnvId?.let { !runtime.isConnected(it) } ?: true,
            )
        }
        if (isNewest) savedSeqsByThread.remove(scopedKey)
        if (isDisputed) disputedThreads.add(scopedKey)
        else if (isNewest && runtime.threadFlows[scopedKey]?.value?.isStreaming != true) runtime.frames.clearRawStreamBuffer(scopedKey)
    }

    private companion object {
        const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        const val PAGE_LIMIT = 100
        const val MAX_WAIT_MS = 60_000L
        const val RECEIVING_WINDOW_MS = 10_000L
    }
}
