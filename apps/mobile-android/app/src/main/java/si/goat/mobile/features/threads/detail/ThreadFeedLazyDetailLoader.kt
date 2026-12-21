package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind

/**
 * Lazy `get_turn_item` detail loader and deferred-work `read_page` fetcher extracted from
 * [ThreadFeedController] to keep each Kotlin file well under 800 lines.
 */
internal class ThreadFeedLazyDetailLoader(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val controlCoordinator: ThreadControlCoordinator,
    private val currentLazyStates: () -> Map<String, TurnItemLazyDetailState>,
    private val updateLazyStates: ((Map<String, TurnItemLazyDetailState>) -> Map<String, TurnItemLazyDetailState>) -> Unit,
    private val onDeferredTurnItemsLoaded: (runId: String, items: List<ThreadFeedItem>) -> Unit,
    private val onFallbackLoadOlderHistory: () -> Unit,
    private val onBump: () -> Unit,
) {
    private val lazyDetailInFlightLock = Any()
    private val lazyDetailInFlight = HashSet<String>()
    private val deferredWorkInFlightLock = Any()
    private val deferredWorkInFlight = HashSet<String>()

    fun needsLazyDetailFetch(activity: ThreadFeedActivity): Boolean =
        activity.kind != ThreadFeedItemKind.FILE_CHANGE &&
            TurnItemRichMetadataStore.needsLazyFetch(activity.resolvedTurnItemId)

    fun attachStates(
        rows: List<ThreadFeedRow>,
        byItemId: Map<String, TurnItemLazyDetailState>,
    ): List<ThreadFeedRow> {
        if (byItemId.isEmpty()) return rows
        var changed = false
        val enriched = rows.map { row ->
            if (row !is ThreadFeedRow.WorkRow || !row.expanded) return@map row
            if (row.activity.kind == ThreadFeedItemKind.FILE_CHANGE) return@map row
            val itemId = row.activity.resolvedTurnItemId
            val detailState = byItemId[itemId] ?: TurnItemLazyDetailStore.get(itemId) ?: return@map row
            val updatedActivity = when (detailState) {
                TurnItemLazyDetailState.Loading -> row.activity.copy(
                    detail = row.activity.detail?.takeIf { it.isNotBlank() } ?: "Loading output…",
                )
                is TurnItemLazyDetailState.Loaded -> row.activity.copy(
                    callText = detailState.callText ?: row.activity.callText,
                    detail = detailState.outputText ?: row.activity.detail,
                    exitCode = detailState.exitCode ?: row.activity.exitCode,
                )
                is TurnItemLazyDetailState.Empty -> row.activity.copy(
                    detail = row.activity.detail?.takeIf { it.isNotBlank() } ?: detailState.note,
                )
                is TurnItemLazyDetailState.Error -> row.activity.copy(
                    detail = "Couldn't load output: ${detailState.message}",
                )
            }
            changed = true
            row.copy(activity = updatedActivity)
        }
        return if (changed) enriched else rows
    }

    fun ensureDetailLoaded(activity: ThreadFeedActivity, forceRefresh: Boolean) {
        val itemId = activity.resolvedTurnItemId
        if (itemId.isBlank()) return
        if (!forceRefresh) {
            val cached = TurnItemLazyDetailStore.get(itemId)
            if (cached is TurnItemLazyDetailState.Loaded || cached is TurnItemLazyDetailState.Empty) {
                if (currentLazyStates()[itemId] != cached) {
                    updateLazyStates { putBoundedLazyState(it, itemId, cached) }
                }
                return
            }
        } else {
            TurnItemLazyDetailStore.remove(itemId)
        }
        val acquired = synchronized(lazyDetailInFlightLock) { lazyDetailInFlight.add(itemId) }
        if (!acquired) return
        TurnItemLazyDetailStore.put(itemId, TurnItemLazyDetailState.Loading)
        updateLazyStates { putBoundedLazyState(it, itemId, TurnItemLazyDetailState.Loading) }
        controlCoordinator.fetchTurnItem(
            itemId = itemId,
            runId = activity.runId,
            onError = { message ->
                val err = TurnItemLazyDetailState.Error(message.ifBlank { "Could not load output." })
                TurnItemLazyDetailStore.put(itemId, err)
                updateLazyStates { putBoundedLazyState(it, itemId, err) }
            },
            onFinally = {
                synchronized(lazyDetailInFlightLock) { lazyDetailInFlight.remove(itemId) }
            },
            onLoaded = { payload ->
                val parsed = TurnItemLazyDetailExtractor.extractFromTurnItemResponse(payload)
                TurnItemLazyDetailStore.put(itemId, parsed)
                updateLazyStates { putBoundedLazyState(it, itemId, parsed) }
            },
        )
    }

    fun loadDeferredTurnWork(runId: String) {
        val snapshot = coreClient.observeThread(threadId).value
        val range = DeferredWorkPageHelper.resolveRangeForRun(snapshot, runId)
        val rpc = coreClient as? LiveViewHostRpc
        if (range == null || rpc == null) {
            onFallbackLoadOlderHistory()
            return
        }
        val acquired = synchronized(deferredWorkInFlightLock) { deferredWorkInFlight.add(runId) }
        if (!acquired) return
        DeferredFoldStatusStore.setLoading(runId, true)
        onBump()
        val scoped = HostScopedThreadId.parse(threadId)
        val (transportEnv, machineRef) = DeferredWorkPageHelper.resolveTransportAndMachine(
            coreClient,
            scoped.environmentId.ifBlank { null },
        )
        scope.launch {
            try {
                val collected = ArrayList<ThreadFeedItem>()
                var cursorBefore = if (range.toSeq < MAX_SAFE_WIRE_INTEGER) range.toSeq + 1L else MAX_SAFE_WIRE_INTEGER
                var pages = 0
                var failedMessage: String? = null
                while (pages < DEFERRED_WORK_MAX_PAGES && cursorBefore > range.fromSeq) {
                    val remaining = (cursorBefore - range.fromSeq).coerceIn(1L, DEFERRED_WORK_PAGE_LIMIT.toLong()).toInt()
                    val params = JSONObject().apply {
                        put("threadId", scoped.threadId)
                        put("before", cursorBefore)
                        put("limit", remaining)
                        machineRef?.let { put("machine", it) }
                    }
                    when (val res = rpc.performLiveViewRpc(transportEnv, "read_page", params, null)) {
                        is CoreValueResult.Failure -> {
                            failedMessage = res.message.ifBlank { "Couldn't load work." }
                            break
                        }
                        is CoreValueResult.Success -> {
                            val page = LiveGoatCoreClientFeedParser.parseThreadPage(res.value)
                            for (item in page.items.asReversed()) {
                                val s = item.seq
                                if (item.runId == runId || (s != null && s in range.fromSeq..range.toSeq)) {
                                    collected.add(item)
                                }
                            }
                            val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
                            if (oldest == null || oldest >= cursorBefore || oldest <= range.fromSeq || !page.hasMore) break
                            cursorBefore = oldest
                        }
                    }
                    pages += 1
                }
                if (failedMessage != null && collected.isEmpty()) {
                    DeferredFoldStatusStore.setError(runId, failedMessage)
                    onBump()
                } else {
                    DeferredFoldStatusStore.setError(runId, null)
                    val ordered = collected
                        .distinctBy { it.id }
                        .sortedWith(
                            compareBy<ThreadFeedItem> { it.seq ?: Long.MAX_VALUE }
                                .thenBy { it.createdAtEpochMs ?: Long.MAX_VALUE },
                        )
                    onDeferredTurnItemsLoaded(runId, ordered)
                }
            } catch (cancelled: CancellationException) {
                DeferredFoldStatusStore.setLoading(runId, false)
                throw cancelled
            } catch (_: Throwable) {
                DeferredFoldStatusStore.setError(runId, "Couldn't load work. Tap to retry.")
                onBump()
            } finally {
                synchronized(deferredWorkInFlightLock) { deferredWorkInFlight.remove(runId) }
            }
        }
    }

    private fun putBoundedLazyState(
        current: Map<String, TurnItemLazyDetailState>,
        itemId: String,
        state: TurnItemLazyDetailState,
    ): Map<String, TurnItemLazyDetailState> {
        val next = LinkedHashMap<String, TurnItemLazyDetailState>(current.size + 1)
        next.putAll(current)
        next.remove(itemId)
        next[itemId] = state
        while (next.size > MAX_LAZY_DETAIL_UI_ENTRIES) {
            val eldest = next.keys.firstOrNull() ?: break
            next.remove(eldest)
        }
        return next
    }

    private companion object {
        const val MAX_LAZY_DETAIL_UI_ENTRIES: Int = 128
    }
}

/**
 * Maximum newest history items/entries retained in the rendered feed window so long coordinator
 * threads and repeated pagination stay bounded for 120Hz scrolling and memory safety.
 */
internal const val MAX_THREAD_HISTORY_ITEMS: Int = 500

internal fun isSnapshotAtHistoryCap(snapshot: ThreadDetailSnapshot): Boolean =
    snapshot.items.size >= MAX_THREAD_HISTORY_ITEMS ||
        (snapshot.feed?.entries?.size ?: 0) >= MAX_THREAD_HISTORY_ITEMS

internal fun capSnapshotHistory(snapshot: ThreadDetailSnapshot): ThreadDetailSnapshot {
    val feed = snapshot.feed
    var droppedFeedMessageIds: Set<String> = emptySet()
    val cappedFeed = if (feed != null && feed.entries.size > MAX_THREAD_HISTORY_ITEMS) {
        val dropCount = feed.entries.size - MAX_THREAD_HISTORY_ITEMS
        droppedFeedMessageIds = (0 until dropCount).mapNotNullTo(HashSet()) { idx ->
            (feed.entries[idx] as? si.goat.mobile.features.threads.ThreadFeedSourceEntry.Message)?.message?.item?.id
        }
        feed.copy(entries = feed.entries.takeLast(MAX_THREAD_HISTORY_ITEMS))
    } else feed
    val filteredItems = if (droppedFeedMessageIds.isNotEmpty()) snapshot.items.filterNot { it.id in droppedFeedMessageIds } else snapshot.items
    val cappedItems = if (filteredItems.size > MAX_THREAD_HISTORY_ITEMS) filteredItems.take(MAX_THREAD_HISTORY_ITEMS) else filteredItems
    return if (cappedItems === snapshot.items && cappedFeed === feed) snapshot else snapshot.copy(items = cappedItems, feed = cappedFeed)
}

/** The host refusal reason for a request already settled elsewhere (RN `threadRequests.ts:43-60`). */
internal const val REQUEST_NOT_FOUND_REASON = "request_not_found"

internal fun CoreConnectionState.toThreadConnectionPhase(): ThreadConnectionPhase = when (this) {
    is CoreConnectionState.Connected -> ThreadConnectionPhase.CONNECTED
    is CoreConnectionState.Connecting -> ThreadConnectionPhase.CONNECTING
    is CoreConnectionState.Reconnecting -> ThreadConnectionPhase.RECONNECTING
    else -> ThreadConnectionPhase.DISCONNECTED
}
