package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.RustThreadBaselineStore
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadRunBoundary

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
    private val baselineOnlyThreads = ConcurrentHashMap.newKeySet<String>()

    /** Diagnostic counter for full `read_page` JSON parses performed by [loadThreadPage]. */
    internal val readPageFullParseCount = AtomicLong(0L)

    @Volatile private var baselineSurfacesOverride: LiveGoatCoreClientSurfaces? = null
    @Volatile private var cachedDirectBaselineStore: RustThreadBaselineStore? = null
    @Volatile private var cachedBridgeBaselineSurfaces: LiveGoatCoreClientSurfaces? = null

    internal fun attachBaselineSurfaces(surfaces: LiveGoatCoreClientSurfaces?) {
        baselineSurfacesOverride = surfaces
    }

    private fun resolveBridgeBaselineSurfaces(): LiveGoatCoreClientSurfaces? {
        baselineSurfacesOverride?.let { return it }
        cachedBridgeBaselineSurfaces?.let { return it }
        val uniBridge = bridge as? UniFFINativeClientBridge ?: return null
        val backend = runCatching { uniBridge.conversationCacheBackend }.getOrNull() ?: return null
        return LiveGoatCoreClientSurfaces().apply {
            attachRustConversationCacheForTest(backend)
        }.also { cachedBridgeBaselineSurfaces = it }
    }

    private fun resolveDirectBaselineStore(): RustThreadBaselineStore? {
        DirectFleetBoardUsageUniFfi.threadBaselineStoreFactoryOverride?.let { return it(bridge) }
        return cachedDirectBaselineStore
            ?: DirectFleetBoardUsageUniFfi.createThreadBaselineStore(bridge)?.also { cachedDirectBaselineStore = it }
    }

    private fun loadCachedThreadBaseline(environmentId: String, threadId: String): Pair<ParsedThreadPage, String?>? {
        baselineSurfacesOverride?.let { surfaces ->
            val record = runCatching { surfaces.loadThreadBaseline(environmentId, threadId, required = true) }.getOrNull()
                ?: return null
            val raw = record.baseline.toString(Charsets.UTF_8)
            if (raw.isBlank()) return null
            val page = runCatching { LiveGoatCoreClientProjections.parseThreadPage(raw) }.getOrNull() ?: return null
            return page to raw
        }
        resolveDirectBaselineStore()?.let { store ->
            val (_, raw) = runCatching { store.loadThreadBaselineJson(environmentId, threadId, required = true) }.getOrNull()
                ?: return null
            val page = runCatching { LiveGoatCoreClientProjections.parseThreadPage(raw) }.getOrNull() ?: return null
            return page to raw
        }
        val surfaces = resolveBridgeBaselineSurfaces() ?: return null
        val page = runCatching { surfaces.loadThreadBaselinePage(environmentId, threadId, required = true) }.getOrNull()
            ?: return null
        return page to null
    }

    private fun saveCachedThreadBaseline(
        environmentId: String,
        threadId: String,
        seq: Long,
        rawPageJson: String,
    ) {
        if (environmentId.isBlank() || threadId.isBlank() || seq < 0L || rawPageJson.isBlank()) return
        baselineSurfacesOverride?.let { surfaces ->
            runCatching { surfaces.saveThreadBaselineJson(environmentId, threadId, seq, rawPageJson, essential = false) }
            return
        }
        resolveDirectBaselineStore()?.let { store ->
            runCatching { store.saveThreadBaselineJson(environmentId, threadId, seq, rawPageJson, essential = false) }
            return
        }
        resolveBridgeBaselineSurfaces()?.let { surfaces ->
            runCatching { surfaces.saveThreadBaselineJson(environmentId, threadId, seq, rawPageJson, essential = false) }
        }
    }

    fun evictThread(scopedThreadId: String) {
        oldestSeqByThread.remove(scopedThreadId)
        hasMoreHistoryByThread.remove(scopedThreadId)
        baselineOnlyThreads.remove(scopedThreadId)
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
        if (threadFlows[scoped.compositeId]?.value?.items.isNullOrEmpty() &&
            scoped.environmentId.isNotBlank() &&
            scoped.threadId.isNotBlank()
        ) {
            loadCachedThreadBaseline(scoped.environmentId, scoped.threadId)?.let { (cachedPage, cachedRaw) ->
                if (cachedPage.items.isNotEmpty()) {
                    applyLoadedThreadPage(
                        scoped = scoped,
                        transportEnv = transportEnv,
                        page = cachedPage,
                        rawJson = cachedRaw,
                        fromBaselineCache = true,
                    )
                }
            }
        }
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
            applyLoadedThreadPage(
                scoped = scoped,
                transportEnv = transportEnv,
                page = page,
                rawJson = res.value,
                fromBaselineCache = false,
            )
            val baselineSeq = page.maxSeq.takeIf { it > 0L } ?: latestSeqByThread[scoped.compositeId] ?: 0L
            saveCachedThreadBaseline(scoped.environmentId, scoped.threadId, baselineSeq, res.value)
        }
    }

    private fun applyLoadedThreadPage(
        scoped: HostScopedThreadId,
        transportEnv: String?,
        page: ParsedThreadPage,
        rawJson: String?,
        fromBaselineCache: Boolean,
    ) {
        if (!rawJson.isNullOrBlank() && frames.threadModels.current(scoped.compositeId).modelId.isEmpty()) {
            extractModelLifecycleLines(rawJson).forEach { lineObj ->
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
        val wasBaselineOnly = if (!fromBaselineCache) baselineOnlyThreads.remove(scoped.compositeId) else false
        val prevOldest = if (fromBaselineCache || wasBaselineOnly) null else oldestLoadedSeqByThread[scoped.compositeId]
        val hadOlderPages = !fromBaselineCache && !wasBaselineOnly && prevOldest != null && oldest != null && prevOldest < oldest
        val pageHasMore = page.hasMore && oldest != null && oldest > 1L
        if (!fromBaselineCache) {
            if (oldest != null && oldest > 0L) {
                oldestSeqByThread[scoped.compositeId] = if (wasBaselineOnly) oldest else minOf(oldestSeqByThread[scoped.compositeId] ?: oldest, oldest)
                if (wasBaselineOnly) {
                    oldestLoadedSeqByThread[scoped.compositeId] = oldest
                } else {
                    oldestLoadedSeqByThread.merge(scoped.compositeId, oldest, ::minOf)
                }
            } else {
                oldestSeqByThread.remove(scoped.compositeId)
                if (wasBaselineOnly) oldestLoadedSeqByThread.remove(scoped.compositeId)
            }
            hasMoreHistoryByThread[scoped.compositeId] = if (hadOlderPages) (hasMoreHistoryByThread[scoped.compositeId] ?: true) else pageHasMore
        }
        val outbox = LiveGoatCoreClientProjections.projectOutboxItems(
            bridge.listOutboxEntries(transportEnv),
            scoped.environmentId,
            scoped.threadId,
        )
        val connected = isConnected(scoped.environmentId)
        val cardRunning = workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }?.isRunning == true
        val nextIsStreaming = if (fromBaselineCache && !connected) {
            false
        } else if (page.sawRunLifecycle && !page.hasOpenRun) {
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
        var appliedBaseline = false
        threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(defaultThreadSnapshot(scoped.compositeId))
        }.update { current ->
            // Atomic guard: never overwrite live items that arrived concurrently during blocking SQLite baseline I/O.
            if (fromBaselineCache && !current?.items.isNullOrEmpty()) {
                return@update current
            }
            if (fromBaselineCache) appliedBaseline = true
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
                isOffline = !connected,
                hasMoreHistory = nextHasMore,
            )
        }
        if (appliedBaseline) baselineOnlyThreads.add(scoped.compositeId)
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
         * Extracts only top-level `"lines"` array elements (at root `"lines"` or `"page"."lines"`)
         * matching model-lifecycle tags (`thread.created`, `thread.changed`, `provider.switched`)
         * using a single forward, string- and escape-aware JSON scanner without re-parsing the
         * entire `read_page` response into a second full `JSONObject` tree.
         */
        internal fun extractModelLifecycleLines(rawJson: String): List<JSONObject> {
            val hasMarker = MODEL_LINE_MARKERS.any { rawJson.contains(it) }
            if (!hasMarker) return emptyList()
            val arrayStart = findLinesArrayStart(rawJson) ?: return emptyList()
            val extracted = ArrayList<JSONObject>(2)
            val len = rawJson.length
            var i = arrayStart + 1
            while (i < len) {
                i = skipWhitespace(rawJson, i)
                if (i >= len || rawJson[i] == ']') break
                if (rawJson[i] == ',') {
                    i++
                    continue
                }
                val elemStart = i
                val elemEnd = skipJsonValueEnd(rawJson, elemStart)
                if (elemEnd < 0) break
                if (rawJson[elemStart] == '{' && containsAnyMarkerInRange(rawJson, elemStart, elemEnd)) {
                    val slice = rawJson.substring(elemStart, elemEnd)
                    val obj = runCatching { JSONObject(slice) }.getOrNull()
                    val tag = obj?.optString("type", "")
                    if (obj != null && (tag == "thread.created" || tag == "thread.changed" || tag == "provider.switched")) {
                        extracted.add(obj)
                    }
                }
                i = elemEnd
            }
            extracted.sortBy { it.optLong("seq", 0L) }
            return extracted
        }

        private fun findLinesArrayStart(raw: String): Int? {
            val len = raw.length
            var i = skipWhitespace(raw, 0)
            if (i >= len || raw[i] != '{') return null
            return findLinesArrayInObject(raw, i, allowNestedPage = true)
        }

        private fun findLinesArrayInObject(raw: String, objStart: Int, allowNestedPage: Boolean): Int? {
            val len = raw.length
            var i = objStart + 1
            while (i < len) {
                i = skipWhitespace(raw, i)
                if (i >= len || raw[i] == '}') return null
                if (raw[i] == ',') {
                    i++
                    continue
                }
                if (raw[i] != '"') return null
                val keyStart = i + 1
                val keyEnd = scanStringClosingQuote(raw, keyStart)
                if (keyEnd < 0) return null
                val keyLen = keyEnd - keyStart
                val isLinesKey = keyLen == 5 && raw.regionMatches(keyStart, "lines", 0, 5)
                val isPageKey = allowNestedPage && keyLen == 4 && raw.regionMatches(keyStart, "page", 0, 4)
                i = skipWhitespace(raw, keyEnd + 1)
                if (i >= len || raw[i] != ':') return null
                i = skipWhitespace(raw, i + 1)
                if (i >= len) return null
                if (isLinesKey && raw[i] == '[') return i
                if (isPageKey && raw[i] == '{') {
                    findLinesArrayInObject(raw, i, allowNestedPage = false)?.let { return it }
                }
                val next = skipJsonValueEnd(raw, i)
                if (next < 0) return null
                i = next
            }
            return null
        }

        private fun containsAnyMarkerInRange(raw: String, start: Int, endExclusive: Int): Boolean {
            for (marker in MODEL_LINE_MARKERS) {
                val idx = raw.indexOf(marker, start)
                if (idx in start until (endExclusive - marker.length + 1)) return true
            }
            return false
        }

        private fun skipWhitespace(raw: String, start: Int): Int {
            var i = start
            while (i < raw.length && raw[i] <= ' ') i++
            return i
        }

        private fun scanStringClosingQuote(raw: String, startAfterQuote: Int): Int {
            val len = raw.length
            var i = startAfterQuote
            while (i < len) {
                val ch = raw[i]
                if (ch == '\\') {
                    i += 2
                    continue
                }
                if (ch == '"') return i
                i++
            }
            return -1
        }

        private fun skipJsonValueEnd(raw: String, start: Int): Int {
            val len = raw.length
            if (start >= len) return -1
            return when (raw[start]) {
                '"' -> {
                    val end = scanStringClosingQuote(raw, start + 1)
                    if (end < 0) -1 else end + 1
                }
                '{', '[' -> {
                    var depth = 1
                    var i = start + 1
                    while (i < len && depth > 0) {
                        when (raw[i]) {
                            '"' -> {
                                val end = scanStringClosingQuote(raw, i + 1)
                                if (end < 0) return -1
                                i = end + 1
                            }
                            '{', '[' -> {
                                depth++
                                i++
                            }
                            '}', ']' -> {
                                depth--
                                i++
                            }
                            else -> i++
                        }
                    }
                    if (depth == 0) i else -1
                }
                else -> {
                    var i = start
                    while (i < len && raw[i] != ',' && raw[i] != '}' && raw[i] != ']' && raw[i] > ' ') i++
                    if (i == start) -1 else i
                }
            }
        }
    }
}
