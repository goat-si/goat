package si.goat.mobile.features.bots

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveThreadOlderPages
import si.goat.mobile.core.rpc.LiveThreadPageCache
import si.goat.mobile.core.rpc.ParsedThreadPage
import si.goat.mobile.core.rpc.RpcPatience
import si.goat.mobile.core.rpc.SavedWindow
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.core.rpc.ThreadPageMerge
import si.goat.mobile.core.rpc.ThreadPagePlacement
import si.goat.mobile.core.rpc.forNewLog
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.GoatBotCleanView
import si.goat.mobile.features.bots.chat.GoatBotReplyText
import si.goat.mobile.features.bots.chat.GoatBotSessionCleared
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadLogFactsStore
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.rpc.withoutAskedAnew
import si.goat.mobile.core.rpc.withoutRows

/**
 * The messages of a bot chat: what this phone saved, the newest page of the computer, and older pages on demand. Where the chat begins, whether
 * there is more and what is missing in between is kept with all other threads, so it outlives this chat's screen and a page takes nothing away.
 */
internal class LiveGoatBotThreadPages(
    private val runtime: LiveGoatCoreClientRuntime,
    private val subscribedRemoteThreadSockets: ConcurrentHashMap<String, String>,
    private val sessionClearedMarkersByThread: ConcurrentHashMap<String, MutableList<ThreadFeedItem>>,
) {
    private val saved = LiveThreadPageCache(runtime.bridge)
    private val loadedPageThreadSockets = ConcurrentHashMap<String, String>()
    private val sync = runtime.outboxSync

    /** Chats that show this phone's copy, until the computer sent its newest messages. */
    private val savedWindows = ConcurrentHashMap<String, SavedWindow>()
    private val failedThreads = ConcurrentHashMap.newKeySet<String>()

    private val currentThreads = ConcurrentHashMap.newKeySet<String>()

    /** The rows that show from this phone's copy, with their line numbers, until the computer sent its newest messages. */
    private val savedSeqsByThread = ConcurrentHashMap<String, Map<String, Long?>>()

    /** Chats whose newest page was older than the live lines and said something else than they did. */
    private val disputedThreads = ConcurrentHashMap.newKeySet<String>()

    /** The computer sent the newest messages of this chat, so what shows is not only the page this phone saved. */
    fun showsNewest(scopedKey: String): Boolean = scopedKey in currentThreads

    /** After the log began anew only the replay says it, on the thread itself. */
    fun hasMore(scopedKey: String): Boolean =
        sync.older.hasMore[scopedKey] ?: savedWindows[scopedKey]?.hasMore ?: (runtime.threadFlows[scopedKey]?.value?.hasMoreHistory == true)

    /** The computer is connected, and the last read of its newest messages did not succeed. */
    fun failed(scopedKey: String): Boolean = scopedKey in failedThreads

    fun showSaved(route: BotTargetRoute, rawTid: String) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        val flow = runtime.threadFlows.getOrPut(scopedKey) { MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey)) }
        if (flow.value?.items?.isNotEmpty() == true) return
        val page = saved.load(route.effectiveEnvId.orEmpty(), rawTid) ?: return
        savedSeqsByThread[scopedKey] = page.page.items.associate { it.id to it.seq }
        // Only the computer knows whether a run is still on.
        show(route, rawTid, page.page, linesOf(page.raw), placement = null)
        savedWindows[scopedKey] = SavedWindow(page.page.oldestSeq, page.page.hasMore && (page.page.oldestSeq ?: 0L) > 1L, page.page.items.mapTo(HashSet()) { it.id })
    }

    suspend fun open(route: BotTargetRoute, rawTid: String, forceReadPage: Boolean) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        showSaved(route, rawTid)
        runtime.refreshOutboxSnapshots()
        val transport = route.transportEnvId ?: return
        if (!runtime.isDirectlyConnected(transport)) return
        val socketId = runtime.resolveAttachedSocket(transport)?.socketId ?: return
        sync.openLoader.attach(runtime)
        noteRoute(route, scopedKey)
        LiveGoatBotRelay.follow(route, rawTid, socketId, subscribedRemoteThreadSockets, runtime)
        val isNewConnection = loadedPageThreadSockets.put(scopedKey, socketId) != socketId
        // Messages of the time in between are missing until the page arrives.
        if (isNewConnection) currentThreads.remove(scopedKey)
        if (forceReadPage || isNewConnection) {
            var arrived = false
            try {
                arrived = readNewest(route, rawTid, scopedKey)
            } finally {
                // Also when the read was cancelled, so that the next load asks again.
                if (!arrived) loadedPageThreadSockets.remove(scopedKey, socketId)
            }
            if (arrived) {
                currentThreads.add(scopedKey)
                failedThreads.remove(scopedKey)
                // Asked again, the computer answers with every line this phone had by then. Once settles it.
                if (disputedThreads.remove(scopedKey)) {
                    readNewest(route, rawTid, scopedKey)
                    disputedThreads.remove(scopedKey)
                }
                // If the newest page held only hidden internal/tool/watchdog/silent lines while older history exists,
                // automatically bridge across bare pages so opening the bot chat never lands on a blank/empty state.
                val currentItems = runtime.threadFlows[scopedKey]?.value?.items.orEmpty()
                if (hasMore(scopedKey) && currentItems.none { isBotChatVisibleItem(it) }) {
                    sync.older.load(
                        HostScopedThreadId.parse(scopedKey),
                        PAGE_LIMIT,
                        maxPageLimit = LiveThreadOlderPages.MAX_PAGE_LIMIT,
                        hasVisibleItem = { pageItems -> pageItems.any(::isBotChatVisibleItem) },
                    )
                }
            } else if (runtime.isDirectlyConnected(transport)) {
                // Without a connection the chat says that the computer is away.
                failedThreads.add(scopedKey)
            }
        }
    }

    /** A Hub no connected computer has listed yet is only known to the chat itself. */
    private fun noteRoute(route: BotTargetRoute, scopedKey: String) {
        val known = runtime.resolveTransportAndMachine(route.effectiveEnvId).first
        if (!route.isRemoteHub || (known != null && runtime.isDirectlyConnected(known))) sync.relayRoutes.remove(scopedKey)
        else sync.relayRoutes[scopedKey] = route.transportEnvId to JSONObject().withRoute(route, runtime, includeExpectedPoolOwner = false).optJSONObject("machine")
    }

    /** Null when there is nothing older, and false when it did not arrive. The chat still has more then. */
    suspend fun loadOlder(route: BotTargetRoute, rawTid: String, scopedKey: String): Boolean? {
        if (!hasMore(scopedKey)) return null
        // The messages of this phone's copy say nothing certain about the log.
        if (sync.older.oldestSeq[scopedKey] == null) open(route, rawTid, forceReadPage = true)
        if (sync.older.oldestSeq[scopedKey] == null) return false
        if (!hasMore(scopedKey)) return null
        noteRoute(route, scopedKey)
        val before = sync.older.oldestSeq[scopedKey] ?: return false
        val outcome = sync.older.load(
            HostScopedThreadId.parse(scopedKey),
            PAGE_LIMIT,
            maxPageLimit = LiveThreadOlderPages.MAX_PAGE_LIMIT,
            hasVisibleItem = { pageItems -> pageItems.any(::isBotChatVisibleItem) },
        )
        if (outcome != CoreActionResult.Accepted) return false
        val after = sync.older.oldestSeq[scopedKey] ?: before
        // Progress across bare/hidden pages is valid (never report a false Offline error); only fail if cursor stalled.
        return after < before || !hasMore(scopedKey)
    }

    /** Whether a parsed thread item renders as a visible Bot Chat entry (aligned with [LiveGoatBotFullSupport] & [GoatBotCleanView]). */
    private fun isBotChatVisibleItem(item: ThreadFeedItem): Boolean = when (item.kind) {
        ThreadMessageKind.USER -> {
            val text = item.body.trim()
            if (text.isEmpty() && item.attachments.isEmpty()) false
            else if (GoatBotCleanView.isRemoteReportsEnvelope(text)) false
            else if (text.startsWith("Sent from another thread", ignoreCase = true) ||
                text.startsWith("Update from another thread", ignoreCase = true) ||
                text.startsWith("[GOAT watchdog:", ignoreCase = true) ||
                text.startsWith("[GOAT work queue]", ignoreCase = true) ||
                text.startsWith("[GOAT work ledger", ignoreCase = true) ||
                text.startsWith("[GOAT: the agent in GOAT thread \"") ||
                text.startsWith("[child thread ", ignoreCase = true)
            ) false
            else true
        }
        ThreadMessageKind.ASSISTANT -> {
            if (item.attachments.isNotEmpty()) true
            else if (item.phase == ThreadFeedAnswerPhase.COMMENTARY) false
            else GoatBotReplyText.shown(item.body) != null
        }
        ThreadMessageKind.ASK -> item.body.isNotBlank() || item.ask?.options.orEmpty().isNotEmpty()
        ThreadMessageKind.APPROVAL -> item.approval?.isOpen == true
        ThreadMessageKind.SYSTEM -> when {
            GoatBotSessionCleared.isSessionClearedEntryId(item.id) -> true
            item.source == "fixed" && item.stallNotice == null && item.body.isNotBlank() -> true
            GoatBotCleanView.isMemoryRecallNotice(item.id, item.body) -> false
            GoatBotCleanView.isRemoteReportsEnvelope(item.body) -> false
            item.body.isBlank() -> false
            else -> {
                val classified = ThreadInternalDeliveryClassifier.classify(item)
                val hidden = (classified != null && classified.kind != ThreadInternalDeliveryKind.DECISION) ||
                    (item.isInternalDelivery && classified?.kind != ThreadInternalDeliveryKind.DECISION) ||
                    item.body.trim().startsWith("[GOAT watchdog:", ignoreCase = true) ||
                    item.body.trim().startsWith("[GOAT work queue]", ignoreCase = true)
                !hidden && ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(item.body).isNotBlank()
            }
        }
        ThreadMessageKind.TOOL -> item.toolCall?.isSevereError == true || LiveGoatBotParityCalls.htmlRenderEntry(item, 0L) != null
        else -> false
    }

    private suspend fun readNewest(route: BotTargetRoute, rawTid: String, scopedKey: String, isAgain: Boolean = false): Boolean {
        val transport = route.transportEnvId ?: return false
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("before", MAX_SAFE_WIRE_INTEGER)
            .put("limit", PAGE_LIMIT)
            // Without a budget the host sends all 100 lines however long they are, and over 8 MiB it sends none (payload_too_large).
            .put("maxBytes", PAGE_MAX_BYTES)
            .withRoute(route, runtime, includeExpectedPoolOwner = false)
        // On a slow link the answer comes behind everything already queued, so frames that still arrive mean it is on its way.
        val patience = RpcPatience(MAX_WAIT_MS) {
            runtime.clockMs() - (runtime.lastInboundFrameMsByEnv[transport] ?: 0L) <= RECEIVING_WINDOW_MS
        }
        val newestBefore = runtime.frames.coverage.newest(scopedKey)
        val log = sync.older.generation(scopedKey)
        val endedBefore = runtime.threadFlows[scopedKey]?.value?.runBoundaries.orEmpty().mapNotNullTo(HashSet()) { run -> run.runId.takeIf { run.finishedAtEpochMs != null } }
        var res = withContext(patience) { runtime.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null) }
        // A host older than maxBytes sends all the lines or none. Fewer lines fit, and the first one always goes.
        for (fewer in FEWER_LINES) {
            if ((res as? CoreValueResult.Failure)?.errorCode != LiveThreadOlderPages.PAYLOAD_TOO_LARGE) break
            params.put("limit", fewer)
            res = withContext(patience) { runtime.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_READ_PAGE, params, null) }
        }
        if (res !is CoreValueResult.Success) return false
        // The log started anew under the question, so the answer was about the old one.
        if (sync.older.generation(scopedKey) != log) return !isAgain && readNewest(route, rawTid, scopedKey, isAgain = true)
        val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
        val isPlaced = synchronized(sync.pageLock) {
            // Also when that happened while the answer was read.
            if (sync.older.generation(scopedKey) != log) return@synchronized false
            val queuedBefore = queuedIds(scopedKey)
            LiveGoatBotParityCalls.keepQueue(scopedKey, res.value)
            if (runtime.frames.coverage.newest(scopedKey) > page.maxSeq && queuedIds(scopedKey) != queuedBefore) disputedThreads.add(scopedKey)
            val liveNewest = runtime.frames.coverage.newest(scopedKey)
            // The app itself can have read the newest page meanwhile, after a new connection. The saved rows are gone then.
            val savedWindow = savedWindows.remove(scopedKey)?.takeIf { sync.older.hasMore[scopedKey] == null }
            val placement = sync.placer.placeNewest(scopedKey, page, savedWindow)
            show(route, rawTid, page, linesOf(res.value), placement, liveNewest, endedBefore = if (page.maxSeq >= newestBefore) endedBefore else emptySet())
            placement.hole?.let { runtime.frames.coverage.startFilling(scopedKey, it) }
            true
        }
        if (!isPlaced) return !isAgain && readNewest(route, rawTid, scopedKey, isAgain = true)
        if (page.items.isNotEmpty()) saved.saveNewest(route.effectiveEnvId.orEmpty(), rawTid, page.maxSeq, res.value, runtime.clockMs())
        return true
    }

    private fun queuedIds(scopedKey: String): List<String> = ServerQueueAndHoldStore.serverQueuedFor(scopedKey).map { it.id }

    private fun linesOf(raw: String): JSONArray? {
        val root = runCatching { JSONObject(raw) }.getOrNull()
        return root?.optJSONArray("lines") ?: root?.optJSONObject("page")?.optJSONArray("lines")
    }

    /** Shows the newest page, at its [placement]. Without one it is the page this phone saved. */
    private fun show(
        route: BotTargetRoute, rawTid: String, page: ParsedThreadPage, lines: JSONArray?, placement: ThreadPagePlacement?, liveNewest: Long = 0L,
        endedBefore: Set<String> = emptySet(),
    ) {
        val scopedKey = HostScopedThreadId.format(route.effectiveEnvId, rawTid)
        if (lines != null && runtime.frames.threadModels.current(scopedKey).modelId.isEmpty()) {
            for (i in 0 until lines.length()) lines.optJSONObject(i)?.let { runtime.frames.threadModels.line(scopedKey, it) }
        }
        // The page is read for this thread, whether or not it names it.
        if (lines != null) ThreadLogNotes.record(rawTid, (0 until lines.length()).mapNotNull(lines::optJSONObject), isPage = true)
        val cachedMarkers = sessionClearedMarkersByThread[scopedKey]?.let { synchronized(it) { it.toList() } }.orEmpty()
        val savedSeqs = savedSeqsByThread[scopedKey].orEmpty()
        // What the page holds is not being written any more, as in any other thread. A reply would show twice otherwise.
        val written = if (placement != null) runtime.frames.threadFrames.live.logHolds(scopedKey, page.items) else emptySet()
        var isDisputed = false
        runtime.threadFlows.getOrPut(scopedKey) { MutableStateFlow(runtime.defaultThreadSnapshot(scopedKey)) }.update { current ->
            val base = (current ?: runtime.defaultThreadSnapshot(scopedKey)).let { if (placement != null) it.forNewLog() else it }.withoutRows(written)
            val nowMs = runtime.clockMs()
            val runs = if (placement != null) LiveGoatBotPageMerge.runs(page, base, liveNewest, endedBefore, nowMs)
            else LiveGoatBotPageMerge.Runs(page.runBoundaries.ifEmpty { base.runBoundaries }, base.isStreaming)
            isDisputed = runs.isDisputed
            val newerRows = if (placement != null) LiveGoatBotPageMerge.newerRows(page, base.items, savedSeqs, runs) else emptyList()
            val keepsOlder = placement?.keepsOlder == true
            val olderRows = if (keepsOlder) LiveGoatBotPageMerge.olderRows(page, base.items) else emptyList()
            val rows = LiveGoatBotFrameBuilders.mergeThreadPageWithSessionCleared(
                base.items, page.items, lines, cachedMarkers, nowMs, newerRows, olderRows,
            ).withoutAskedAnew(rawTid).toMutableList()
            // The page can ask again what was answered while it was on its way.
            ThreadLogFactsStore.outcomesFor(rawTid).resolutions.forEach { LiveGoatCoreClientProjections.applyRequestResolution(it, rows) }
            base.copy(
                items = rows,
                runBoundaries = if (keepsOlder) ThreadPageMerge.runs(runs.boundaries, base.runBoundaries, runs.isStreaming, nowMs) else runs.boundaries,
                isStreaming = runs.isStreaming,
                hasMoreHistory = placement?.hasMore ?: page.hasMore,
                oldestSeq = if (placement == null) page.oldestSeq else placement.oldestSeq,
                gaps = placement?.gaps(base.gaps).orEmpty(),
                hasLoadedHistory = base.hasLoadedHistory || placement != null,
                loadError = if (placement != null) null else base.loadError,
                isOffline = route.transportEnvId?.let { !runtime.isConnected(it) } ?: true,
            )
        }
        if (placement != null) savedSeqsByThread.remove(scopedKey)
        if (isDisputed) disputedThreads.add(scopedKey)
        else if (placement != null && runtime.threadFlows[scopedKey]?.value?.isStreaming != true) runtime.frames.clearRawStreamBuffer(scopedKey)
    }

    private companion object {
        const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        const val PAGE_LIMIT = 100

        /** The newest page's bytes. A host older than read_page.maxBytes ignores it (goat2-contracts client_frame_thread_reads.rs). */
        const val PAGE_MAX_BYTES = 512 * 1024

        /** The lines asked for again after a page that was too large to send. */
        val FEWER_LINES = intArrayOf(10, 1)
        const val MAX_WAIT_MS = 60_000L
        const val RECEIVING_WINDOW_MS = 10_000L
    }
}
