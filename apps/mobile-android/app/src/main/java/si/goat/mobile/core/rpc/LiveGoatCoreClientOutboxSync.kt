package si.goat.mobile.core.rpc

import si.goat.mobile.core.ffi.NativeOutboxKind
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.detail.ThreadOpenStore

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
    private val isAttachedSocketCurrent: (String, String) -> Boolean = { envId, _ -> isConnected(envId) },
    private val resolveRouteTarget: (String?) -> LiveGoatCoreClientRuntime.ResolvedRouteTarget?,
    private val activeEnvironmentIdProvider: () -> String?,
    internal val resolveTransportAndMachine: (String?) -> Pair<String?, JSONObject?>,
    private val monotonicOutboxGeneration: (String, Long) -> Long,
    private val performCanonicalRpc: suspend (String?, String, JSONObject, String?) -> CoreValueResult<String>,
    private val clockMs: () -> Long,
) {
    private val oldestSeqByThread = ConcurrentHashMap<String, Long>()
    private val hasMoreHistoryByThread = ConcurrentHashMap<String, Boolean>()
    private val loadingOlderThreads = ConcurrentHashMap.newKeySet<String>()
    /** Threads that show a saved page the computer has not confirmed: its oldest line, and whether older ones exist. */
    private val savedWindows = ConcurrentHashMap<String, SavedWindow>()
    private class SavedWindow(val oldestSeq: Long?, val hasMore: Boolean, val itemIds: Set<String>)
    private val pages = LiveThreadPageCache(bridge)
    private val coverage = frames.coverage
    internal val openLoader = LiveThreadOpenLoader(this, pages, coverage, clockMs)
    private val savedPageLock = Any()

    internal val notices = LiveGoatCoreClientOutboxNotices()
    private val answerRetry = SavedAnswerRetry()
    /** Requests that were sent and not confirmed. A Resend clears their error, so the outbox alone does not tell. */
    internal val triedRequestIds: MutableSet<String> = ConcurrentHashMap.newKeySet()
    internal val readPageFullParseCount = AtomicLong(0L)
    @Volatile internal var onEnsureRemoteProviders: ((String, JSONObject) -> Unit)? = null
    @Volatile internal var attachmentUploader: ((String) -> si.goat.mobile.core.media.LiveAttachmentUpload)? = null
    @Volatile internal var onAttachmentBoundToLogicalEnv: ((String, String, String, String) -> Unit)? = null
    @Volatile internal var appStorageDirsProvider: () -> List<java.io.File> = { emptyList() }
    @Volatile internal var onDeliveryRound: ((LiveGoatCoreClientRuntime.AttachedSocket) -> Unit)? = null

    internal fun attachBaselineSurfaces(surfaces: LiveGoatCoreClientSurfaces?) = pages.attachSurfaces(surfaces)

    fun evictThread(scopedThreadId: String) {
        oldestSeqByThread.remove(scopedThreadId)
        hasMoreHistoryByThread.remove(scopedThreadId)
        savedWindows.remove(scopedThreadId)
        coverage.forget(scopedThreadId)
        ThreadOpenStore.forget(scopedThreadId)
    }

    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId {
        fun canonicalizeRemote(remote: MobileWireFfi.ParsedRemoteThreadId): HostScopedThreadId {
            val env = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(remote.machineNodeId, frames.localNodeIdToEnvironmentIdSnapshot())
                ?: remote.machineNodeId
            return HostScopedThreadId(env, remote.rawThreadId)
        }
        MobileWireFfi.parseRemoteThreadId(rawThreadId.trim())?.let { return canonicalizeRemote(it) }
        val parsed = HostScopedThreadId.parse(rawThreadId)
        MobileWireFfi.parseRemoteThreadId(parsed.threadId)?.let { return canonicalizeRemote(it) }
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

    private fun findThreadSummary(scoped: HostScopedThreadId, rawScopedId: String): ThreadSummary? {
        val threads = workspaceFlow.value.threads
        threads.firstOrNull { it.id == rawScopedId || it.id == scoped.compositeId }?.let { return it }
        if (scoped.environmentId.isNotBlank() && scoped.threadId.isNotBlank()) {
            val canonicalEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
                scoped.environmentId,
                frames.localNodeIdToEnvironmentIdSnapshot(),
            )
            if (canonicalEnv != null && canonicalEnv != scoped.environmentId) {
                val canonicalId = HostScopedThreadId.format(canonicalEnv, scoped.threadId)
                threads.firstOrNull { it.id == canonicalId }?.let { return it }
            }
        }
        return null
    }

    private fun resolveEnvironmentName(
        scoped: HostScopedThreadId,
        summary: ThreadSummary?,
        pageEnvironmentName: String? = null,
    ): String {
        summary?.environmentName?.takeIf { it.isNotBlank() }?.let { return it }
        pageEnvironmentName?.takeIf { it.isNotBlank() }?.let { return it }
        val envId = scoped.environmentId.trim()
        if (envId.isNotEmpty()) {
            workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name?.takeIf { it.isNotBlank() }?.let { return it }
            frames.fleetState.relayHubForMachine(envId)?.name?.takeIf { it.isNotBlank() }?.let { return it }
            frames.fleetState.allMachines()
                .firstOrNull { it.nodeId == envId || it.penNodeId == envId }
                ?.name?.takeIf { it.isNotBlank() }?.let { return it }
            frames.remoteCardHub(envId)?.second?.takeIf { it.isNotBlank() }?.let { return it }
            workspaceFlow.value.inboxItems
                .firstOrNull { it.threadId == scoped.compositeId }
                ?.environmentName?.takeIf { it.isNotBlank() }?.let { return it }
            val activeEnv = activeEnvironmentIdProvider()?.trim().orEmpty()
            if (envId != activeEnv) return envId
        }
        return workspaceFlow.value.activeEnvironmentName?.takeIf { it.isNotBlank() } ?: "Host"
    }

    private fun resolveAvailableModels(
        envId: String,
        transportEnv: String?,
        isRemotePeer: Boolean,
    ): List<ComposerModelOption> {
        val primary = frames.usageAndCatalog.availableModels(envId)
            .ifEmpty {
                frames.remoteCardWireNodeId(envId)
                    ?.let { frames.usageAndCatalog.availableModels(it) }
                    .orEmpty()
            }
        if (isRemotePeer) return primary
        return primary.ifEmpty { frames.usageAndCatalog.availableModels(transportEnv.orEmpty()) }
    }

    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot {
        val scoped = resolveScopedThreadId(scopedThreadId)
        val summary = findThreadSummary(scoped, scopedThreadId)
        val models = resolveAvailableModels(scoped.environmentId, transportEnv = null, isRemotePeer = true)
        val rawSelection = frames.threadModels.current(scoped.compositeId)
        val selection = if (rawSelection.modelId.isNotBlank() && models.isNotEmpty()) {
            val label = ComposerModelOption.resolve(models, rawSelection.modelId, rawSelection.providerInstanceId)?.label
                ?: rawSelection.modelLabel.ifBlank { rawSelection.modelId }
            rawSelection.copy(modelLabel = label)
        } else rawSelection
        return ThreadDetailSnapshot(
            threadId = scopedThreadId, title = summary?.title?.takeIf { it.isNotBlank() } ?: "Thread",
            environmentName = resolveEnvironmentName(scoped, summary), modelLabel = selection.modelLabel,
            composerSelection = selection, availableModels = models, isStreaming = false, items = emptyList(),
            isOffline = workspaceFlow.value.isOffline || !isConnected(scoped.environmentId),
            projectName = summary?.projectName.orEmpty(), hasLoadedHistory = false,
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

    fun hydrateCachedBaselineOnly(scopedThreadId: String) {
        val scoped = resolveScopedThreadId(scopedThreadId)
        val cur = threadFlows[scoped.compositeId]?.value
        if (cur?.hasLoadedHistory != true || cur.items.isEmpty()) showSavedPage(scoped, transportEnv = null)
    }

    /** Shows what this phone saved, unless messages are there already. Two can ask at once, and the second must not undo the first. */
    internal fun showSavedPage(scoped: HostScopedThreadId, transportEnv: String?): Boolean = synchronized(savedPageLock) {
        if (scoped.environmentId.isBlank() || scoped.threadId.isBlank()) return false
        if (!threadFlows[scoped.compositeId]?.value?.items.isNullOrEmpty()) return false
        val saved = pages.load(scoped.environmentId, scoped.threadId) ?: return false
        // Marked before it shows, so nobody can answer an old request in between.
        ThreadOpenStore.showsSaved(scoped.compositeId, saved.savedAtMs)
        return applyLoadedThreadPage(scoped, transportEnv, saved.page, saved.raw, fromBaselineCache = true).isShown
            .also { if (!it) ThreadOpenStore.forget(scoped.compositeId) }
    }

    suspend fun loadThreadPage(scopedThreadId: String) = openLoader.reload(resolveScopedThreadId(scopedThreadId))

    internal fun needsPage(scopedId: String): Boolean {
        val snapshot = threadFlows[scopedId]?.value
        val open = ThreadOpenStore.get(scopedId)
        return snapshot == null || !snapshot.hasLoadedHistory || snapshot.loadError != null || open?.isUnconfirmed == true || open?.problem != null || coverage.isLeft(scopedId)
    }

    internal suspend fun performRead(transportEnv: String?, params: JSONObject): CoreValueResult<String> =
        performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)

    internal fun isMachineConnected(environmentId: String): Boolean = isConnected(environmentId)
    internal fun latestSeq(scopedId: String): Long = latestSeqByThread[scopedId] ?: 0L
    internal fun updateThread(scopedId: String, change: (ThreadDetailSnapshot) -> ThreadDetailSnapshot) {
        threadFlows[scopedId]?.update { current -> current?.let(change) }
    }

    /** [keptOlder]: rows older than the page stayed, so nothing is missing right before it. */
    internal class AppliedPage(val isShown: Boolean, val keptOlder: Boolean)

    internal fun applyLoadedThreadPage(
        scoped: HostScopedThreadId,
        transportEnv: String?,
        page: ParsedThreadPage,
        rawJson: String?,
        fromBaselineCache: Boolean,
        /** The newest line this phone had when it asked for the page. What came later came live, and the page can lack it. */
        knownBefore: Long = Long.MAX_VALUE,
    ): AppliedPage {
        val projectNames = frames.projectsForEnvironment(scoped.environmentId)
            .associate { it.id to it.title }
        val pageMeta = if (!rawJson.isNullOrBlank()) {
            extractPageThreadMetadata(rawJson, projectNames)
        } else {
            PageThreadMetadata()
        }
        for (lineObj in pageMeta.lifecycleLines) {
            val tag = lineObj.optNonNullString("type")
            if (tag == "checkpoint") {
                val card = lineObj.optJSONObject("card") ?: continue
                if (card.optJSONObject("engine") != null) {
                    val lineSeq = lineObj.optLong("seq", 0L)
                    val cardSeq = card.optLong("appliedSeq", 0L)
                    val effectiveSeq = maxOf(cardSeq, lineSeq)
                    if (effectiveSeq > 0L || frames.threadModels.current(scoped.compositeId).modelId.isEmpty()) {
                        val cardToApply = if (cardSeq <= 0L && lineSeq > 0L) {
                            JSONObject(card.toString()).put("appliedSeq", lineSeq)
                        } else {
                            card
                        }
                        frames.threadModels.card(scoped.compositeId, cardToApply)
                    }
                }
            } else {
                val seq = lineObj.optLong("seq", 0L)
                if (seq > 0L) {
                    frames.threadModels.line(scoped.compositeId, lineObj)
                } else if (frames.threadModels.current(scoped.compositeId).modelId.isEmpty()) {
                    if (tag == "thread.created") {
                        lineObj.optJSONObject("engine")?.let { frames.threadModels.apply(scoped.compositeId, it) }
                    } else {
                        frames.threadModels.apply(scoped.compositeId, lineObj)
                    }
                }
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
        val knownNewest = coverage.newestJoined(scoped.compositeId)
        val knownLive = coverage.newest(scoped.compositeId)
        val replayStart = coverage.replayStart(scoped.compositeId)
        val savedWindow = if (fromBaselineCache) null else savedWindows.remove(scoped.compositeId)
        if (!fromBaselineCache) coverage.page(scoped.compositeId, page.maxSeq, isFirstConfirmed = savedWindow != null)
        if (page.maxSeq > 0L) {
            // A saved page can come from a log that was written anew since. Its higher numbers would hide every new line.
            if (savedWindow != null) latestSeqByThread[scoped.compositeId] = page.maxSeq
            else latestSeqByThread.merge(scoped.compositeId, page.maxSeq, ::maxOf)
        }
        val oldest = page.oldestSeq ?: page.minSeq.takeIf { it > 0L }
        val freshIds = page.items.mapTo(HashSet()) { it.id }
        // Older rows stay only when nothing is missing in between. Saved ones must share a message with the page.
        val reachesBack = oldest != null && when {
            fromBaselineCache -> false
            savedWindow != null -> savedWindow.itemIds.any { it in freshIds }
            else -> knownNewest >= oldest - 1
        }
        val prevOldest = if (!reachesBack) null else if (savedWindow != null) savedWindow.oldestSeq else oldestLoadedSeqByThread[scoped.compositeId] ?: replayStart
        val hadOlderPages = prevOldest != null && oldest != null && prevOldest < oldest
        val pageHasMore = page.hasMore && oldest != null && oldest > 1L
        val olderHasMore = savedWindow?.hasMore ?: hasMoreHistoryByThread[scoped.compositeId] ?: true
        if (!fromBaselineCache) {
            val nextOldest = if (hadOlderPages) prevOldest else oldest
            if (nextOldest != null && nextOldest > 0L) {
                oldestSeqByThread[scoped.compositeId] = nextOldest
                oldestLoadedSeqByThread[scoped.compositeId] = nextOldest
            } else {
                oldestSeqByThread.remove(scoped.compositeId)
                if (savedWindow != null) oldestLoadedSeqByThread.remove(scoped.compositeId)
            }
            hasMoreHistoryByThread[scoped.compositeId] = if (hadOlderPages) olderHasMore else pageHasMore
        }
        val serverQueueState = si.goat.mobile.features.threads.ServerQueueAndHoldStore.recordPage(scoped.compositeId, rawJson)
        val rawOutboxEntries = bridge.listOutboxEntries(null) // Also one that waits under the Hub it was sent through.
        val localOutbox = OutboxAttachmentUploadHelper.hydratePendingOutboxAttachments(
            LiveGoatCoreClientProjections.projectOutboxItems(rawOutboxEntries, scoped.environmentId, scoped.threadId, frames.localNodeIdToEnvironmentIdSnapshot()),
            rawOutboxEntries,
        )
        val outbox = si.goat.mobile.features.threads.ServerQueueAndHoldStore.mergeOutbox(serverQueueState.queuedInputs, localOutbox)
        val connected = isConnected(scoped.environmentId)
        val cardRunning = workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }?.isRunning == true
        // A log that was written anew can have smaller numbers than the page this phone saved.
        val isStale = !fromBaselineCache && page.maxSeq < knownLive && (savedWindow == null || knownLive > knownBefore)
        val arrival = ThreadPageState.Arrival(
            isSaved = fromBaselineCache, isStale = isStale, keepsOlder = hadOlderPages, knownBefore = knownBefore,
            isCardRunning = cardRunning && (connected || !fromBaselineCache), nowMs = clockMs(),
        )
        val written = if (fromBaselineCache) emptySet() else frames.threadFrames.live.logHolds(scoped.compositeId, page.items)
        val isRemotePeer = transportEnv != null && scoped.environmentId.isNotBlank() && scoped.environmentId != transportEnv
        val models = resolveAvailableModels(scoped.environmentId, transportEnv, isRemotePeer)
        val summary = findThreadSummary(scoped, scoped.compositeId)
        val hydratedTitle = summary?.title?.takeIf { it.isNotBlank() && it != "Untitled thread" }
            ?: pageMeta.title
            ?: summary?.title?.takeIf { it.isNotBlank() }
        val hydratedEnvName = resolveEnvironmentName(scoped, summary, pageMeta.environmentName)
        val hydratedProjectName = summary?.projectName?.takeIf { it.isNotBlank() } ?: pageMeta.projectName
        val rawSelection = frames.threadModels.current(scoped.compositeId)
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
            val state = ThreadPageState.of(page, base.withoutRows(written), arrival, scoped.threadId)
            val nextHasMore = if (hadOlderPages) olderHasMore else pageHasMore
            val nextModels = if (isRemotePeer) models else models.ifEmpty { base.availableModels }
            val nextSelection = if (rawSelection.modelId.isNotBlank()) {
                val resolvedLabel = ComposerModelOption.resolve(
                    models = nextModels,
                    modelId = rawSelection.modelId,
                    providerInstanceId = rawSelection.providerInstanceId,
                )?.label ?: rawSelection.modelLabel.ifBlank { rawSelection.modelId }
                rawSelection.copy(modelLabel = resolvedLabel)
            } else {
                base.composerSelection
            }
            val hubActiveName = workspaceFlow.value.activeEnvironmentName?.trim().orEmpty()
            val nextEnvName = if (
                hydratedEnvName == scoped.environmentId &&
                base.environmentName.isNotBlank() &&
                base.environmentName != scoped.environmentId &&
                base.environmentName != "Host" &&
                base.environmentName != hubActiveName
            ) {
                base.environmentName
            } else {
                hydratedEnvName
            }
            base.copy(
                title = hydratedTitle ?: base.title,
                environmentName = nextEnvName,
                projectName = hydratedProjectName ?: base.projectName,
                modelLabel = nextSelection.modelLabel,
                composerSelection = nextSelection,
                items = state.items,
                outbox = outbox,
                runBoundaries = state.runs,
                isStreaming = state.isStreaming,
                availableModels = nextModels,
                isOffline = !connected,
                hasMoreHistory = nextHasMore,
                pendingResends = state.pendingResends,
                pendingApprovals = state.pendingApprovals,
                pendingUserInputs = state.pendingUserInputs,
                hasLoadedHistory = true,
                loadError = null,
            )
        }
        if (threadFlows[scoped.compositeId]?.value?.isStreaming != true) frames.clearRawStreamBuffer(scoped.compositeId)
        if (appliedBaseline) {
            savedWindows[scoped.compositeId] = SavedWindow(oldest, pageHasMore, freshIds)
            coverage.page(scoped.compositeId, page.maxSeq, isFirstConfirmed = false)
        }
        return AppliedPage(isShown = !fromBaselineCache || appliedBaseline, keptOlder = hadOlderPages)
    }

    /** Puts a page into the middle of the thread, where a replay left lines out. */
    internal fun mergeMissingPage(scoped: HostScopedThreadId, page: ParsedThreadPage) {
        for (item in page.items) {
            item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
            item.attachments.forEach { frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, it.id) }
        }
        val written = frames.threadFrames.live.logHolds(scoped.compositeId, page.items)
        updateThread(scoped.compositeId) { current ->
            current.copy(
                items = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(current.withoutRows(written).items, page.items.asReversed()),
                runBoundaries = ThreadPageMerge.olderRuns(current.runBoundaries, page.runBoundaries, current.isStreaming, clockMs()),
            )
        }
    }

    /** The computer sent one of the saved rows again, so they belong to this log and to the lines after them. */
    internal fun joinSavedRows(scopedId: String, itemIds: Set<String>) {
        val window = savedWindows[scopedId]?.takeIf { window -> itemIds.any { it in window.itemIds } } ?: return
        if (!savedWindows.remove(scopedId, window)) return
        window.oldestSeq?.let {
            oldestSeqByThread[scopedId] = it
            oldestLoadedSeqByThread[scopedId] = it
        }
        hasMoreHistoryByThread[scopedId] = window.hasMore
    }

    /** Lets go of the rows up to line [after]. Everything before line [before] comes with "Load earlier". */
    internal fun dropRowsBefore(scoped: HostScopedThreadId, after: Long, before: Long) {
        oldestSeqByThread[scoped.compositeId] = before
        oldestLoadedSeqByThread[scoped.compositeId] = before
        hasMoreHistoryByThread[scoped.compositeId] = true
        updateThread(scoped.compositeId) { current -> current.copy(items = current.items.filterNot { (it.seq ?: 0L) in 1L..after }, hasMoreHistory = true) }
    }

    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult = loadOlderPage(resolveScopedThreadId(threadId), DEFAULT_PAGE_LIMIT)

    /** With [onlyBefore], does nothing once the thread reaches further back than that line. */
    internal suspend fun loadOlderPage(
        scoped: HostScopedThreadId, limit: Int, onlyBefore: Long? = null, onRaw: (String) -> Unit = {},
    ): CoreActionResult {
        val key = scoped.compositeId
        if (onlyBefore != null && oldestSeqByThread[key] != onlyBefore) return CoreActionResult.Accepted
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
                put("limit", limit)
                route?.remoteMachine?.let { (nodeId, name) ->
                    put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                }
            }
            when (val res = openLoader.readPage(transportEnv, params)) {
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
                    onRaw(res.value)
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
        val refusalReasons = HashMap<String, String>()
        var targetOutcome: CoreActionResult =
            if (targetEntryId == null) CoreActionResult.Accepted else CoreActionResult.QueuedOffline(targetEntryId, OutboxCopy.messageSaved())
        retireFailedApprovals(attached.environmentId, refusalReasons)
        // An answer that ran out of tries before gets new ones at once, because what waits behind it cannot go first.
        notices.keepExhaustedAnswers(bridge, attached.environmentId, clockMs())
        // One round takes the oldest entry of each thread. What waited behind an answer that is settled goes in the next one.
        do {
            var hasAnswered = false
            val ready = bridge.takeReadyOutboxEntries(attached.environmentId, gen, clockMs(), 32)
            if (targetEntryId != null && ready.any { it.entryId == targetEntryId }) targetOutcome = CoreActionResult.Accepted
            for (entry in ready) {
                triedRequestIds += entry.clientRequestId
                val parsed = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: JSONObject()
                val method = parsed.optString("rpcMethod", LiveGoatCoreClient.METHOD_SEND_INPUT)
                val params = parsed.optJSONObject("params") ?: parsed
                val config = parsed.optJSONObject("changeThread")
                // The connection may end during a round. What is left waits for the next one, which knows what was removed meanwhile.
                val sync = if (entry !== ready.first() && !isAttachedSocketCurrent(attached.environmentId, attached.socketId)) {
                    CoreValueResult.Failure("The connection ended before this was sent.", isUnavailable = true)
                } else if (entry.environmentId != attached.environmentId || parsed.length() == 0 ||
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
                val rawRemote = params.optJSONObject("machine")?.optString("nodeId")?.takeIf { it.isNotBlank() }
                val logicalEnv = rawRemote?.let {
                    LiveGoatCoreClientProjections.canonicalizeMachineNodeId(it, frames.localNodeIdToEnvironmentIdSnapshot()) ?: it
                } ?: entry.environmentId
                if (sync is CoreValueResult.Success && config != null) {
                    frames.threadModels.applyConfirmedOutboxSwitch(HostScopedThreadId.format(logicalEnv, entry.threadId), config)
                }
                val preparedSend = if (sync is CoreValueResult.Failure) null else if (method == LiveGoatCoreClient.METHOD_SEND_INPUT) {
                    OutboxAttachmentUploadHelper.prepareParamsForDispatch(
                        parsed, params, attached.environmentId, logicalEnv, entry.threadId, attached.socketId,
                        { isAttachedSocketCurrent(attached.environmentId, attached.socketId) },
                        attachmentUploader, onAttachmentBoundToLogicalEnv, appStorageDirsProvider(),
                    )
                } else CoreValueResult.Success(params)
                val wasSent = sync !is CoreValueResult.Failure && preparedSend !is CoreValueResult.Failure
                val result = when {
                    sync is CoreValueResult.Failure -> sync
                    preparedSend is CoreValueResult.Failure -> preparedSend
                    else -> performCanonicalRpc(attached.environmentId, method, (preparedSend as CoreValueResult.Success).value, entry.clientRequestId)
                }
                when (val res = result) {
                    is CoreValueResult.Success -> {
                        bridge.ackOutboxDelivered(entry.clientRequestId, clockMs())
                        triedRequestIds -= entry.clientRequestId
                        if (entry.kind == NativeOutboxKind.OFFLINE_APPROVAL) hasAnswered = true
                    }
                    is CoreValueResult.Failure -> {
                        val failure = OutboxOutcomes.of(entry.kind, res, wasSent)
                        if (failure.isRefusal) refusalReasons[entry.entryId] = res.message
                        bridge.recordOutboxFailure(
                            clientRequestId = entry.clientRequestId,
                            socketGeneration = gen,
                            error = failure.error,
                            permanent = failure.isRefusal,
                            nowMs = clockMs(),
                        )
                        if (entry.clientRequestId == targetClientRequestId || entry.entryId == targetEntryId) {
                            targetOutcome = if (!failure.isRefusal) {
                                CoreActionResult.QueuedOffline(entry.entryId, OutboxCopy.messageSaved())
                            } else {
                                CoreActionResult.Rejected(res.message)
                            }
                        }
                    }
                }
            }
            val hasRetired = retireFailedApprovals(attached.environmentId, refusalReasons)
        } while (hasRetired || hasAnswered)
        answerRetry.arm(attached.environmentId, isWaiting = notices.keepExhaustedAnswers(bridge, attached.environmentId, clockMs())) {
            if (isAttachedSocketCurrent(attached.environmentId, attached.socketId)) dispatchReadyOutbox(attached, null, null)
        }
        refreshOutboxSnapshots()
        onDeliveryRound?.invoke(attached)
        targetOutcome
    }

    private fun retireFailedApprovals(environmentId: String, reasons: Map<String, String>): Boolean =
        notices.retireFailedApprovals(bridge, environmentId, frames.localNodeIdToEnvironmentIdSnapshot(), reasons, clockMs())

    fun refreshOutboxSnapshots() {
        val entries = bridge.listOutboxEntries(null)
        notices.settle(entries)
        val activeEnv = activeEnvironmentIdProvider().orEmpty()
        val nodeIds = frames.localNodeIdToEnvironmentIdSnapshot()
        for ((scopedId, flow) in threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedId, activeEnv)
            val localItems = OutboxAttachmentUploadHelper.hydratePendingOutboxAttachments(
                LiveGoatCoreClientProjections.projectOutboxItems(entries, parsed.environmentId, parsed.threadId, nodeIds),
                entries,
            )
            val items = si.goat.mobile.features.threads.ServerQueueAndHoldStore.mergeOutbox(
                si.goat.mobile.features.threads.ServerQueueAndHoldStore.serverQueuedFor(scopedId),
                localItems,
            )
            flow.update { current -> current?.copy(outbox = items) }
        }
    }

    internal data class PageThreadMetadata(
        val title: String? = null,
        val environmentName: String? = null,
        val projectName: String? = null,
        val lifecycleLines: List<JSONObject> = emptyList(),
    )

    companion object {
        private const val DEFAULT_PAGE_LIMIT: Int = 100
        private val LIFECYCLE_LINE_MARKERS = arrayOf("\"thread.created\"", "\"thread.changed\"", "\"provider.switched\"", "\"checkpoint\"")

        /** Single-pass scan for `"machine".name` and lifecycle `"lines"` without full double-parse. */
        internal fun extractPageThreadMetadata(rawJson: String, projectNames: Map<String, String> = emptyMap()): PageThreadMetadata {
            val (arrayStart, topMachineName) = scanPageEnvelope(rawJson)
            if (arrayStart == null || LIFECYCLE_LINE_MARKERS.none { rawJson.contains(it) }) return PageThreadMetadata(environmentName = topMachineName)
            val extracted = ArrayList<JSONObject>(3)
            val len = rawJson.length; var i = arrayStart + 1
            while (i < len) {
                i = JsonTextScan.skipWhitespace(rawJson, i)
                if (i >= len || rawJson[i] == ']') break
                if (rawJson[i] == ',') { i++; continue }
                val elemStart = i; val elemEnd = JsonTextScan.valueEnd(rawJson, elemStart)
                if (elemEnd < 0) break
                if (rawJson[elemStart] == '{' && containsAnyMarkerInRange(rawJson, elemStart, elemEnd)) {
                    val obj = runCatching { JSONObject(rawJson.substring(elemStart, elemEnd)) }.getOrNull()
                    val tag = obj?.optString("type", "")
                    if (obj != null && (tag == "thread.created" || tag == "thread.changed" || tag == "provider.switched" || tag == "checkpoint")) extracted.add(obj)
                }
                i = elemEnd
            }
            extracted.sortBy { it.optLong("seq", 0L) }
            var title: String? = null; var envName: String? = topMachineName; var projectName: String? = null
            for (obj in extracted) {
                when (obj.optString("type", "")) {
                    "checkpoint" -> {
                        val card = obj.optJSONObject("card") ?: continue
                        card.optNonNullString("title").trim().takeIf { it.isNotEmpty() }?.let { title = it }
                        card.optJSONObject("machine")?.optNonNullString("name")?.trim()?.takeIf { it.isNotEmpty() }?.let { envName = it }
                        resolveProjectNameFromCard(card, projectNames)?.let { projectName = it }
                    }
                    "thread.created" -> {
                        obj.optNonNullString("title").trim().takeIf { it.isNotEmpty() }?.let { title = it }
                        val pid = obj.optNonNullString("projectId").trim()
                        val resolved = pid.takeIf { it.isNotEmpty() }?.let { projectNames[it] }
                            ?: LiveGoatCoreClientProjections.lastPathSegment(obj.optJSONObject("workspace")?.optNonNullString("workspaceRoot"))
                        if (!resolved.isNullOrBlank()) projectName = resolved
                    }
                    "thread.changed" -> obj.optNonNullString("title").trim().takeIf { it.isNotEmpty() }?.let { title = it }
                }
            }
            return PageThreadMetadata(title, envName, projectName, extracted)
        }

        internal fun extractModelLifecycleLines(rawJson: String): List<JSONObject> =
            extractPageThreadMetadata(rawJson).lifecycleLines.filter { it.optString("type", "") != "checkpoint" }

        private fun resolveProjectNameFromCard(card: JSONObject, projectNames: Map<String, String>): String? {
            val rawProjectId = card.optNonNullString("projectId").trim().takeIf { it.isNotEmpty() }
            return rawProjectId?.let { projectNames[it] }
                ?: card.optNonNullString("projectName").trim().takeIf { it.isNotEmpty() && !LiveGoatCoreClientProjections.looksLikeUuid(it) }
                ?: LiveGoatCoreClientProjections.lastPathSegment(card.optNonNullString("effectiveCwd").ifBlank { card.optNonNullString("cwd") })
        }

        private fun scanPageEnvelope(raw: String, objStart: Int = -1, allowNestedPage: Boolean = true): Pair<Int?, String?> {
            val len = raw.length
            val start = if (objStart >= 0) objStart else JsonTextScan.skipWhitespace(raw, 0)
            if (start >= len || raw[start] != '{') return null to null
            val hasMachineKey = raw.contains("\"machine\"")
            var i = start + 1
            var linesStart: Int? = null
            var machineName: String? = null
            while (i < len) {
                i = JsonTextScan.skipWhitespace(raw, i)
                if (i >= len || raw[i] == '}') break
                if (raw[i] == ',') { i++; continue }
                if (raw[i] != '"') break
                val keyStart = i + 1
                val keyEnd = JsonTextScan.closingQuote(raw, keyStart)
                if (keyEnd < 0) break
                val keyLen = keyEnd - keyStart
                val isLinesKey = keyLen == 5 && raw.regionMatches(keyStart, "lines", 0, 5)
                val isPageKey = allowNestedPage && keyLen == 4 && raw.regionMatches(keyStart, "page", 0, 4)
                val isMachineKey = keyLen == 7 && raw.regionMatches(keyStart, "machine", 0, 7)
                i = JsonTextScan.skipWhitespace(raw, keyEnd + 1)
                if (i >= len || raw[i] != ':') break
                i = JsonTextScan.skipWhitespace(raw, i + 1)
                if (i >= len) break
                if (isLinesKey && raw[i] == '[' && linesStart == null) {
                    linesStart = i
                    if (machineName != null || !hasMachineKey) break
                }
                if (isPageKey && raw[i] == '{') {
                    val nested = scanPageEnvelope(raw, i, allowNestedPage = false)
                    if (linesStart == null) linesStart = nested.first
                    if (machineName == null) machineName = nested.second
                    if (linesStart != null && (machineName != null || !hasMachineKey)) break
                }
                val next = JsonTextScan.valueEnd(raw, i)
                if (next < 0) break
                if (isMachineKey && raw[i] == '{' && machineName == null) {
                    machineName = runCatching { JSONObject(raw.substring(i, next)) }.getOrNull()
                        ?.optNonNullString("name")?.trim()?.takeIf { it.isNotEmpty() }
                }
                if (linesStart != null && (machineName != null || !hasMachineKey)) break
                i = next
            }
            return linesStart to machineName
        }

        private fun containsAnyMarkerInRange(raw: String, start: Int, endExclusive: Int): Boolean =
            LIFECYCLE_LINE_MARKERS.any { m -> raw.indexOf(m, start) in start until (endExclusive - m.length + 1) }
    }
}
