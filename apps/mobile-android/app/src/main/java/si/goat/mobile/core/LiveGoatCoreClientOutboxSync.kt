package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Thread page loading, send-first Rust outbox dispatch, and hot-shell cache painting extracted from [LiveGoatCoreClientRuntime] to keep every Kotlin file <= 600 lines.
 */
internal class LiveGoatCoreClientOutboxSync(
    private val bridge: NativeClientBridge,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val oldestLoadedSeqByThread: ConcurrentHashMap<String, Long>,
    private val frames: LiveGoatCoreClientFrames,
    private val isConnected: (String) -> Boolean,
    private val resolveRouteTarget: (String?) -> LiveGoatCoreClientRuntime.ResolvedRouteTarget?,
    private val activeEnvironmentIdProvider: () -> String?,
    private val resolveTransportAndMachine: (String?) -> Pair<String?, JSONObject?>,
    private val monotonicOutboxGeneration: (String, Long) -> Long,
    private val performCanonicalRpc: suspend (String?, String, JSONObject, String?) -> CoreValueResult<String>,
    private val clockMs: () -> Long,
) {
    private val oldestSeqByThread = ConcurrentHashMap<String, Long>()
    private val hasMoreHistoryByThread = ConcurrentHashMap<String, Boolean>()
    private val loadingOlderThreads = ConcurrentHashMap.newKeySet<String>()

    /** Diagnostic counter for full `read_page` JSON parses performed by [loadThreadPage]. */
    internal val readPageFullParseCount = AtomicLong(0L)

    fun evictThread(scopedThreadId: String) {
        oldestSeqByThread.remove(scopedThreadId)
        hasMoreHistoryByThread.remove(scopedThreadId)
    }

    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId {
        val parsed = HostScopedThreadId.parse(rawThreadId)
        if (parsed.environmentId.isNotEmpty()) return parsed
        val raw = parsed.threadId
        if (raw.isNotEmpty()) {
            val matches = workspaceFlow.value.threads.filter { summary ->
                HostScopedThreadId.parse(summary.id, summary.environmentId).threadId == raw
            }
            val unique = matches.singleOrNull()
            if (unique != null && unique.environmentId.isNotBlank()) {
                return HostScopedThreadId(unique.environmentId, raw)
            }
            val activeEnv = activeEnvironmentIdProvider().orEmpty()
            matches.firstOrNull { it.environmentId == activeEnv }?.let {
                return HostScopedThreadId(it.environmentId, raw)
            }
            matches.firstOrNull { it.environmentId.isNotBlank() }?.let {
                return HostScopedThreadId(it.environmentId, raw)
            }
        }
        return HostScopedThreadId.parse(rawThreadId, activeEnvironmentIdProvider().orEmpty())
    }

    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot {
        val summary = workspaceFlow.value.threads.firstOrNull { it.id == scopedThreadId }
        val selection = frames.threadModels.current(scopedThreadId)
        return ThreadDetailSnapshot(
            threadId = scopedThreadId,
            title = summary?.title ?: "Thread",
            environmentName = summary?.environmentName ?: workspaceFlow.value.activeEnvironmentName ?: "Host",
            modelLabel = selection.modelLabel,
            composerSelection = selection,
            availableModels = frames.usageAndCatalog.availableModels(resolveScopedThreadId(scopedThreadId).environmentId),
            isStreaming = false,
            items = emptyList(),
            isOffline = workspaceFlow.value.isOffline,
            projectName = summary?.projectName.orEmpty(),
        )
    }

    fun paintHotShellFromCache() {
        if (frames.hasAuthoritativeCards()) {
            refreshInboxItems()
            return
        }
        val cards = bridge.queryShellCards(environmentId = null, limit = 100)
        if (cards.isNotEmpty()) {
            val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
            val projected = LiveGoatCoreClientProjections.projectShellCards(cards, hostsMap, clockMs())
            workspaceFlow.update { current ->
                current.copy(
                    threads = projected,
                    cacheSummary = current.cacheSummary.copy(
                        cachedThreadsCount = projected.size,
                        durableMetadataPreserved = true,
                    ),
                )
            }
        }
        refreshInboxItems()
    }

    fun refreshInboxItems() {
        if (frames.hasAuthoritativeInbox()) return
        val activity = bridge.listActivityItems(clockMs())
        if (activity.isEmpty()) return
        val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
        val projected = LiveGoatCoreClientProjections.projectActivityItems(activity, hostsMap, clockMs())
        val needsYou = projected.count { it.requiresAction }
        workspaceFlow.update { current ->
            current.copy(
                inboxItems = projected,
                needsYouCount = maxOf(current.needsYouCount, needsYou),
            )
        }
    }

    suspend fun loadThreadPage(scopedThreadId: String) {
        val scoped = resolveScopedThreadId(scopedThreadId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("before", MAX_SAFE_WIRE_INTEGER)
            put("limit", DEFAULT_PAGE_LIMIT)
            machineRef?.let { put("machine", it) }
        }
        val res = performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)
        if (res is CoreValueResult.Success) {
            readPageFullParseCount.incrementAndGet()
            val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
            if (frames.threadModels.current(scoped.compositeId).modelId.isEmpty()) {
                extractModelLifecycleLines(res.value).forEach { lineObj ->
                    frames.threadModels.line(scoped.compositeId, lineObj)
                }
            }
            for (item in page.items) {
                item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
                item.ask?.let { ask ->
                    frames.recordThreadRequestTarget(ask.askId, scoped.environmentId, scoped.threadId)
                    frames.recordAskQuestionId(ask.askId, ask.questionId)
                }
                item.attachments.forEach { att ->
                    frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, att.id)
                }
            }
            if (page.maxSeq > 0L) latestSeqByThread.merge(scoped.compositeId, page.maxSeq, ::maxOf)
            val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
            val prevOldest = oldestLoadedSeqByThread[scoped.compositeId]
            val hadOlderPages = prevOldest != null && oldest != null && prevOldest < oldest
            if (oldest != null && oldest > 0L) {
                oldestSeqByThread[scoped.compositeId] = minOf(oldestSeqByThread[scoped.compositeId] ?: oldest, oldest)
                oldestLoadedSeqByThread.merge(scoped.compositeId, oldest, ::minOf)
            } else {
                oldestSeqByThread.remove(scoped.compositeId)
            }
            val pageHasMore = page.hasMore && oldest != null && oldest > 1L
            hasMoreHistoryByThread[scoped.compositeId] = if (hadOlderPages) (hasMoreHistoryByThread[scoped.compositeId] ?: true) else pageHasMore
            val outbox = LiveGoatCoreClientProjections.projectOutboxItems(
                bridge.listOutboxEntries(transportEnv),
                scoped.environmentId,
                scoped.threadId,
            )
            val cardRunning = workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }?.isRunning == true
            val nextIsStreaming = if (page.sawRunLifecycle && !page.hasOpenRun) {
                false
            } else {
                page.hasOpenRun || cardRunning
            }
            val nowMs = clockMs()
            val resolvedBoundaries = if (!nextIsStreaming) {
                page.runBoundaries.map { b ->
                    if (b.finishedAtEpochMs == null) b.copy(finishedAtEpochMs = nowMs) else b
                }
            } else {
                page.runBoundaries
            }
            if (!nextIsStreaming) {
                streamingDeltaFlows[scoped.compositeId]?.value = ""
            }
            val models = frames.usageAndCatalog.availableModels(scoped.environmentId)
                .ifEmpty { frames.usageAndCatalog.availableModels(transportEnv.orEmpty()) }
            threadFlows.getOrPut(scoped.compositeId) {
                MutableStateFlow(defaultThreadSnapshot(scoped.compositeId))
            }.update { current ->
                val base = current ?: defaultThreadSnapshot(scoped.compositeId)
                // Preserve any older history pages already loaded on refresh/resync instead of wiping them.
                val freshIds = page.items.mapTo(HashSet()) { it.id }
                val preservedOlder = if (hadOlderPages) {
                    base.items.filterNot { it.id in freshIds }
                } else {
                    emptyList()
                }
                val mergedItems = if (preservedOlder.isNotEmpty()) page.items + preservedOlder else page.items
                val nextHasMore = if (hadOlderPages) base.hasMoreHistory else pageHasMore
                base.copy(
                    items = mergedItems,
                    outbox = outbox,
                    runBoundaries = resolvedBoundaries,
                    isStreaming = nextIsStreaming,
                    availableModels = models.ifEmpty { base.availableModels },
                    isOffline = !isConnected(scoped.environmentId),
                    hasMoreHistory = nextHasMore,
                )
            }
        }
    }

    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
        val scoped = resolveScopedThreadId(threadId)
        val key = scoped.compositeId
        val hasMore = hasMoreHistoryByThread[key] ?: (threadFlows[key]?.value?.hasMoreHistory == true)
        val requestedBefore = oldestSeqByThread[key]
        if (!hasMore || requestedBefore == null || requestedBefore <= 1L) {
            hasMoreHistoryByThread[key] = false
            threadFlows[key]?.update { it?.copy(hasMoreHistory = false) }
            return CoreActionResult.Accepted
        }
        if (!loadingOlderThreads.add(key)) return CoreActionResult.Accepted
        return try {
            val route = resolveRouteTarget(scoped.environmentId.ifBlank { null })
            val transportEnv = route?.transportEnvironmentId ?: scoped.environmentId.ifBlank { null }
            val params = JSONObject().apply {
                put("threadId", scoped.threadId)
                put("before", requestedBefore)
                put("limit", DEFAULT_PAGE_LIMIT)
                route?.remoteMachine?.let { (nodeId, name) ->
                    put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                }
            }
            when (val res = performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)) {
                is CoreValueResult.Failure -> {
                    if (res.isUnavailable) CoreActionResult.Unavailable(res.message) else CoreActionResult.Rejected(res.message)
                }
                is CoreValueResult.Success -> {
                    val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
                    for (item in page.items) {
                        item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
                        item.ask?.let { ask ->
                            frames.recordThreadRequestTarget(ask.askId, scoped.environmentId, scoped.threadId)
                            frames.recordAskQuestionId(ask.askId, ask.questionId)
                        }
                    }
                    val nextOldest = page.oldestSeq
                    val advanced = nextOldest != null && nextOldest < requestedBefore
                    if (advanced) {
                        oldestSeqByThread[key] = nextOldest
                        oldestLoadedSeqByThread.merge(key, nextOldest, ::minOf)
                    }
                    val nextHasMore = page.hasMore && advanced && (nextOldest ?: 0L) > 1L
                    hasMoreHistoryByThread[key] = nextHasMore
                    threadFlows.getOrPut(key) {
                        MutableStateFlow(defaultThreadSnapshot(key))
                    }.update { current ->
                        val base = current ?: defaultThreadSnapshot(key)
                        // Base items are newest-first; append older page items to the tail so reverseLayout preserves scroll anchor.
                        val merged = base.items.toMutableList()
                        val existingIds = merged.mapTo(HashSet()) { it.id }
                        for (older in page.items) {
                            if (existingIds.add(older.id)) {
                                merged.add(older)
                            }
                        }
                        val mergedBoundaries = LinkedHashMap<String, ThreadRunBoundary>()
                        for (b in page.runBoundaries) mergedBoundaries[b.runId] = b
                        for (b in base.runBoundaries) {
                            val prev = mergedBoundaries[b.runId]
                            mergedBoundaries[b.runId] = ThreadRunBoundary(
                                runId = b.runId,
                                startedAtEpochMs = prev?.startedAtEpochMs ?: b.startedAtEpochMs,
                                finishedAtEpochMs = b.finishedAtEpochMs ?: prev?.finishedAtEpochMs,
                            )
                        }
                        base.copy(
                            items = merged,
                            runBoundaries = mergedBoundaries.values.toList(),
                            hasMoreHistory = nextHasMore,
                        )
                    }
                    CoreActionResult.Accepted
                }
            }
        } finally {
            loadingOlderThreads.remove(key)
        }
    }

    suspend fun dispatchReadyOutbox(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        targetClientRequestId: String?,
        targetEntryId: String?,
    ): CoreActionResult = frames.threadModels.delivery(attached.environmentId).withLock {
        val gen = monotonicOutboxGeneration(attached.environmentId, attached.attachmentEpoch)
        val ready = bridge.takeReadyOutboxEntries(attached.environmentId, gen, clockMs(), 32)
        var targetOutcome: CoreActionResult = if (targetEntryId != null && ready.none { it.entryId == targetEntryId }) {
            CoreActionResult.QueuedOffline(targetEntryId, "Message is waiting in the outbox.")
        } else CoreActionResult.Accepted
        for (entry in ready) {
            val parsed = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: JSONObject()
            val method = parsed.optString("rpcMethod", LiveGoatCoreClient.METHOD_SEND_INPUT)
            val params = parsed.optJSONObject("params") ?: parsed
            val config = parsed.optJSONObject("changeThread")
            val sync = if (entry.environmentId != attached.environmentId || parsed.length() == 0 ||
                (parsed.has("changeThread") && (config == null || !parsed.has("params")))) {
                CoreValueResult.Failure("Invalid queued message.")
            } else if (config != null && method == LiveGoatCoreClient.METHOD_SEND_INPUT) {
                if (config.string("threadId") != entry.threadId || params.string("threadId") != entry.threadId) {
                    CoreValueResult.Failure("Queued model does not match the thread.")
                } else {
                    performCanonicalRpc(attached.environmentId, LiveGoatCoreClient.METHOD_CHANGE_THREAD, config,
                        "model-${entry.clientRequestId}")
                }
            } else null
            if (sync is CoreValueResult.Success && config != null) {
                val logicalEnv = params.optJSONObject("machine")?.optString("nodeId")?.takeIf { it.isNotBlank() }
                    ?: entry.environmentId
                frames.threadModels.apply(HostScopedThreadId.format(logicalEnv, entry.threadId), config)
            }
            val result = if (sync is CoreValueResult.Failure) sync
                else performCanonicalRpc(attached.environmentId, method, params, entry.clientRequestId)
            when (val res = result) {
                is CoreValueResult.Success -> bridge.ackOutboxDelivered(entry.clientRequestId, clockMs())
                is CoreValueResult.Failure -> {
                    bridge.recordOutboxFailure(
                        clientRequestId = entry.clientRequestId,
                        socketGeneration = gen,
                        error = res.message,
                        permanent = !res.isUnavailable,
                        nowMs = clockMs(),
                    )
                    if (entry.clientRequestId == targetClientRequestId || entry.entryId == targetEntryId) {
                        targetOutcome = if (res.isUnavailable) {
                            CoreActionResult.QueuedOffline(entry.entryId, "Delivery deferred; retrying when host responds.")
                        } else {
                            CoreActionResult.Rejected(res.message)
                        }
                    }
                }
            }
        }
        refreshOutboxSnapshots()
        targetOutcome
    }

    fun refreshOutboxSnapshots() {
        val entries = bridge.listOutboxEntries(null)
        val activeEnv = activeEnvironmentIdProvider().orEmpty()
        for ((scopedId, flow) in threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedId, activeEnv)
            val items = LiveGoatCoreClientProjections.projectOutboxItems(entries, parsed.environmentId, parsed.threadId)
            flow.update { current -> current?.copy(outbox = items) }
        }
    }

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        private const val DEFAULT_PAGE_LIMIT: Int = 100
        private val MODEL_LINE_MARKERS = arrayOf("\"thread.created\"", "\"thread.changed\"", "\"provider.switched\"")

        /**
         * Extracts only the rare model-lifecycle log line JSON objects (`thread.created`,
         * `thread.changed`, `provider.switched`) from a `read_page` payload without re-parsing
         * the entire response into a second full `JSONObject` tree.
         */
        internal fun extractModelLifecycleLines(rawJson: String): List<JSONObject> {
            val hasMarker = MODEL_LINE_MARKERS.any { rawJson.contains(it) }
            if (!hasMarker) return emptyList()
            val extracted = ArrayList<JSONObject>(2)
            val seenStarts = HashSet<Int>()
            for (marker in MODEL_LINE_MARKERS) {
                var from = 0
                while (true) {
                    val hit = rawJson.indexOf(marker, from)
                    if (hit < 0) break
                    from = hit + marker.length
                    val objBounds = findEnclosingObjectBounds(rawJson, hit) ?: continue
                    if (!seenStarts.add(objBounds.first)) continue
                    val slice = rawJson.substring(objBounds.first, objBounds.second + 1)
                    val obj = runCatching { JSONObject(slice) }.getOrNull() ?: continue
                    val tag = obj.optString("type", "")
                    if (tag == "thread.created" || tag == "thread.changed" || tag == "provider.switched") {
                        extracted.add(obj)
                    }
                }
            }
            extracted.sortBy { it.optLong("seq", 0L) }
            return extracted
        }

        private fun findEnclosingObjectBounds(raw: String, markerIndex: Int): Pair<Int, Int>? {
            // Walk backward to the nearest unmatched '{' outside string literals.
            var depth = 0
            var start = -1
            var i = markerIndex - 1
            while (i >= 0) {
                val ch = raw[i]
                if (ch == '}') depth++
                else if (ch == '{') {
                    if (depth == 0) {
                        start = i
                        break
                    }
                    depth--
                }
                i--
            }
            if (start < 0) return null
            // Walk forward from start respecting JSON strings and escapes to find matching '}'.
            var open = 0
            var inString = false
            var j = start
            while (j < raw.length) {
                val ch = raw[j]
                if (inString) {
                    if (ch == '\\') {
                        j += 2
                        continue
                    }
                    if (ch == '"') inString = false
                } else {
                    when (ch) {
                        '"' -> inString = true
                        '{' -> open++
                        '}' -> {
                            open--
                            if (open == 0) return start to j
                        }
                    }
                }
                j++
            }
            return null
        }
    }
}
