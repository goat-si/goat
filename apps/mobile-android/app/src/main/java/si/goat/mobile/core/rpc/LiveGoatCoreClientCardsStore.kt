package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import org.json.JSONObject
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.ffi.RustResolvedCardMetadata
import si.goat.mobile.core.ffi.RustShellCardV3Record
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.detail.CardAutoReviewFacts
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Owns thread cards, project metadata, card pagination, R-19B remote catalog metadata lookup /
 * `read_page` hydration, and Build 7 P0 coalesced workspace publishing.
 */
internal class LiveGoatCoreClientCardsStore(
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val threadModels: LiveThreadModels,
    private val onFleetUpdated: () -> Unit,
    private val onCardsCaughtUpProvider: () -> ((String) -> Unit)?,
    private val onCardsCursorUpdatedProvider: () -> ((String, String?) -> Unit)?,
    private val localNodeIdMapProvider: () -> Map<String, String> = { emptyMap() },
    private val providerDriversProvider: (String) -> Map<String, String> = { emptyMap() },
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope?,
    private val cardsPublishDebounceMs: Long,
    private val coalesceYieldOnly: Boolean,
    /** Between two passes over all cards while no screen shows the list. A caller that sets its own pace keeps it. */
    private val hiddenListIntervalMs: Long =
        if (cardsPublishDebounceMs == LiveGoatCoreClientFrames.DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS) HIDDEN_LIST_INTERVAL_MS else cardsPublishDebounceMs,
    /** The newest line this phone received of a thread. */
    private val newestLine: (scopedId: String) -> Long = { 0L },
    private val waitingReads: WaitingReadOverlay = WaitingReadOverlay(latestSeqByThread) { emptyMap() },
) {
    private val cardsLock = Any()
    private val cardsPublishLock = Any()
    private val authoritativeCardEnvs = HashSet<String>()
    private val resettingCardEnvs = HashSet<String>()
    private val partialCardEnvs = HashSet<String>()
    private val baselineOverflowEnvs = HashSet<String>()
    private var cardsDirty = false
    private var metadataDirty = false
    private var paginationDirty = false
    private var cardsSnapshotGen = 0L
    private var lastPublishedCardsGen = 0L
    private var lastPublishedMetaGen = 0L
    private var lastPublishedPaginationGen = 0L
    private var cardsPublishJob: Job? = null

    /** Cards that were published on their own, with the snapshot they came after. A pass that began earlier must not undo them. */
    private val publishedAloneAtGen = HashMap<String, Long>()
    private val waitingAlone = LinkedHashSet<String>()
    private var publishAloneJob: Job? = null
    private var lastPublishedAloneAtMs = NEVER
    @Volatile private var lastPassAtMs = NEVER
    private val listOrder = ThreadListOrder()
    internal val listVisibility = ThreadListVisibility(::onListShown)

    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()
    private val metadataByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadListItemMetadata>>()
    private val rawCardsByEnv = LinkedHashMap<String, LinkedHashMap<String, String>>()
    private val rawCardBytesByEnv = LinkedHashMap<String, Int>()
    private val persistedBaselineBytesByEnv = LinkedHashMap<String, Int>()
    private val cardPagesByEnv = LinkedHashMap<String, MutableList<ProjectCardPageRecord>>()
    private val projectNamesByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectRootsByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectsByEnv = LinkedHashMap<String, List<LiveProjectRecord>>()
    private val cardProjectIdByScopedId = LinkedHashMap<String, String>()
    private val autoReviewFactsByEnv = LinkedHashMap<String, LinkedHashMap<String, CardAutoReviewFacts>>()
    private val remoteCardHubByNodeId = ConcurrentHashMap<String, Pair<String, String>>()
    private val remoteCardWireNodeIdByCanonicalId = ConcurrentHashMap<String, String>()
    private val cardsCursorByEnv = ConcurrentHashMap<String, String>()
    private val listPageSubIds = ConcurrentHashMap.newKeySet<String>()
    private val pinOrderKeyByScopedId = ConcurrentHashMap<String, String>()
    private val catchupGuard = LiveGoatCoreClientCardsCatchupGuard()

    internal val publishCardsCount = AtomicLong(0L)
    internal val dedupedCaughtUpCount: AtomicLong get() = catchupGuard.dedupedCaughtUpCount
    private val _projectsVersion = MutableStateFlow(0L)
    val projectsVersion: StateFlow<Long> = _projectsVersion
    @Volatile private var latestThreadsListMetadata: Map<String, ThreadListItemMetadata> = emptyMap()
    private val _threadsListMetadata = CoalescedSignalStateFlow { latestThreadsListMetadata }
    val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = listVisibility.counted(_threadsListMetadata)

    fun pinOrderKeyFor(scopedThreadId: String): String? = pinOrderKeyByScopedId[scopedThreadId]
    fun setPinOrderKey(scopedThreadId: String, orderKey: String) {
        if (scopedThreadId.isNotBlank() && orderKey.isNotBlank()) pinOrderKeyByScopedId[scopedThreadId] = orderKey
    }
    fun markListPageSubId(subId: String) { if (subId.isNotBlank()) listPageSubIds.add(subId) }
    fun cardsCursorFor(environmentId: String): String? = cardsCursorByEnv[environmentId]
    fun hasAuthoritativeCards(): Boolean = synchronized(cardsLock) { authoritativeCardEnvs.isNotEmpty() }
    fun heldCards(environmentId: String): Map<String, ThreadListItemMetadata> = synchronized(cardsLock) { metadataByEnv[environmentId]?.toMap().orEmpty() }
    fun remoteCardHub(nodeId: String): Pair<String, String>? = remoteCardHubByNodeId[nodeId]
    fun remoteCardWireNodeId(canonicalNodeId: String): String? = remoteCardWireNodeIdByCanonicalId[canonicalNodeId]
    fun cardPagesFor(environmentId: String? = null, projectKey: String? = null): List<ProjectCardPageRecord> =
        synchronized(cardsLock) { LiveGoatCoreClientCardsPolicy.filterCardPages(cardPagesByEnv, projectNamesByEnv, environmentId, projectKey) }
    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> =
        synchronized(cardsLock) { projectsByEnv[environmentId].orEmpty() }
    /** Whether the machine has sent its projects, also when it has none. */
    fun hasReportedProjects(environmentId: String): Boolean = synchronized(cardsLock) { environmentId in projectsByEnv }
    fun allProjects(): List<Pair<String, LiveProjectRecord>> =
        synchronized(cardsLock) { projectsByEnv.flatMap { (envId, list) -> list.map { envId to it } } }
    fun allNewTaskProjects(): List<NewTaskProject> =
        synchronized(cardsLock) { LiveGoatCoreClientCardsPolicy.projectNewTaskProjects(projectsByEnv) }

    // ---- R-19B: Canonical Remote Catalog Lookup & read_page Hydration ----

    fun lookupCardMetadata(
        nodeId: String?,
        rawThreadId: String,
        transportEnvironmentId: String? = null,
        rawCardIndexes: Any? = null,
        machineNamesJson: String? = null,
    ): RustResolvedCardMetadata? {
        val cleanTid = rawThreadId.trim().ifEmpty { return null }
        val namesJson = machineNamesJson ?: buildMachineNamesJson()
        MobileWireFfi.remoteCatalogLookupCardMetadata(rawCardIndexes, nodeId, cleanTid, transportEnvironmentId, namesJson)
            ?.let { return it }
        val targetNode = nodeId?.trim()?.ifEmpty { null }
        val cleanTransport = transportEnvironmentId?.trim()?.ifEmpty { null }
        val scopedId = targetNode?.let { HostScopedThreadId.format(it, cleanTid) }
        val rawMatch = synchronized(cardsLock) {
            val preferredBuckets = LinkedHashSet<String>().apply {
                targetNode?.let(::add)
                cleanTransport?.let(::add)
                addAll(rawCardsByEnv.keys)
            }
            preferredBuckets.firstNotNullOfOrNull { bucketEnv ->
                val map = rawCardsByEnv[bucketEnv] ?: return@firstNotNullOfOrNull null
                val hitKey = if (scopedId != null && map.containsKey(scopedId)) scopedId
                else map.keys.firstOrNull { HostScopedThreadId.parse(it).threadId == cleanTid && (targetNode == null || HostScopedThreadId.parse(it).environmentId == targetNode) }
                hitKey?.let { key ->
                    val raw = map[key] ?: return@let null
                    val card = cardsByEnv[bucketEnv]?.get(key)
                    Triple(bucketEnv, raw, (latestSeqByThread[key] ?: 0L) to (card?.updatedEpochMs ?: clockMs()))
                }
            }
        }
        if (rawMatch != null) {
            val (bucketEnv, rawJson, seqAndUpdated) = rawMatch
            MobileWireFfi.remoteCatalogParseCardMetadataJson(
                rawJson, targetNode, bucketEnv, seqAndUpdated.first, seqAndUpdated.second, namesJson,
            )?.let { return it }
        }
        return synchronized(cardsLock) {
            val preferredBuckets = LinkedHashSet<String>().apply {
                targetNode?.let(::add)
                cleanTransport?.let(::add)
                addAll(cardsByEnv.keys)
            }
            val match = preferredBuckets.firstNotNullOfOrNull { bucketEnv ->
                val map = cardsByEnv[bucketEnv] ?: return@firstNotNullOfOrNull null
                val hit = scopedId?.let(map::get) ?: map.values.firstOrNull {
                    HostScopedThreadId.parse(it.id).threadId == cleanTid && (targetNode == null || it.environmentId == targetNode)
                }
                hit?.let { Triple(bucketEnv, it, metadataByEnv[bucketEnv]?.get(it.id)) }
            } ?: return@synchronized null
            val (bucketEnv, card, meta) = match
            RustResolvedCardMetadata(
                nodeId = card.environmentId, rawThreadId = cleanTid, title = card.title.ifBlank { null },
                machineDisplayName = meta?.remoteMachineName ?: card.environmentName.ifBlank { null },
                projectId = meta?.projectId?.ifBlank { null }, parentThreadId = card.parentThreadId,
                workspaceCwd = card.threadCwd, workspaceRoot = card.workspaceRoot, worktreePath = meta?.worktreePath,
                branch = meta?.branchName, providerInstanceId = meta?.providerId, modelId = null,
                modelOptions = emptyList(), interactionMode = null, runtimeMode = null,
                isRelayed = card.environmentId != bucketEnv, isSynthetic = false,
                transportEnvironmentId = bucketEnv,
                appliedSeq = latestSeqByThread[card.id], cardSeq = latestSeqByThread[card.id] ?: 0L, updatedAtMs = card.updatedEpochMs,
            )
        }
    }

    fun hydrateReadPageMetadata(
        readPageJson: String,
        requestedNodeId: String?,
        requestedThreadId: String,
        transportEnvironmentId: String? = null,
        rawCardIndexes: Any? = null,
        machineNamesJson: String? = null,
    ): RustHydratedThreadMetadata? {
        val namesJson = machineNamesJson ?: buildMachineNamesJson()
        if (rawCardIndexes != null) {
            MobileWireFfi.remoteCatalogHydrateReadPageIntoIndexes(
                rawCardIndexes, readPageJson, requestedNodeId, requestedThreadId, transportEnvironmentId, namesJson, clockMs(),
            )?.let { return it }
        }
        val existing = lookupCardMetadata(requestedNodeId, requestedThreadId, transportEnvironmentId, rawCardIndexes, namesJson)
        return MobileWireFfi.remoteCatalogHydrateReadPage(readPageJson, requestedNodeId, requestedThreadId, existing, namesJson)
    }

    fun mergeHydratedMetadata(
        current: RustHydratedThreadMetadata,
        incoming: RustHydratedThreadMetadata,
    ): RustHydratedThreadMetadata? = MobileWireFfi.remoteCatalogMergeHydratedMetadata(current, incoming)

    fun synthesizeShellCard(
        hydrated: RustHydratedThreadMetadata,
        updatedAtMs: Long = clockMs(),
    ): RustShellCardV3Record? = MobileWireFfi.remoteCatalogSynthesizeShellCard(hydrated, updatedAtMs)

    private fun buildMachineNamesJson(): String? = LiveGoatCoreClientCardsPolicy.machineNamesJson(workspaceFlow.value.hosts)

    private fun clearRawBaselineLocked(environmentId: String) {
        rawCardsByEnv.remove(environmentId)
        rawCardBytesByEnv.remove(environmentId)
        persistedBaselineBytesByEnv.remove(environmentId)
    }

    fun persistableBaselineJson(environmentId: String): String? {
        val cursor = cardsCursorByEnv[environmentId]?.takeIf { it.isNotBlank() } ?: return null
        val cursorObj = runCatching { JSONObject(cursor) }.getOrNull() ?: return null
        val snapshot = synchronized(cardsLock) {
            if (environmentId in partialCardEnvs || environmentId in baselineOverflowEnvs ||
                cardPagesByEnv[environmentId]?.any { !it.isListPage && it.remaining > 0 } == true
            ) {
                persistedBaselineBytesByEnv.remove(environmentId); return@synchronized null
            }
            rawCardsByEnv[environmentId]?.values?.toList()
        } ?: return null
        val serialized = LiveGoatCoreClientCardsPolicy.serializePersistedBaseline(cursorObj, snapshot)
        val bytes = LiveGoatCoreClientCardsPolicy.utf8ByteLength(serialized)
        val allowed = synchronized(cardsLock) {
            val otherBytes = persistedBaselineBytesByEnv.entries.sumOf { (k, v) -> if (k == environmentId) 0 else v }
            if (bytes > MAX_PERSISTED_BASELINE_BYTES_PER_ENV || otherBytes + bytes > MAX_PERSISTED_BASELINE_BYTES_TOTAL) {
                baselineOverflowEnvs.add(environmentId); clearRawBaselineLocked(environmentId); false
            } else {
                persistedBaselineBytesByEnv[environmentId] = bytes; true
            }
        }
        return if (allowed) serialized else null
    }

    fun restorePersistedBaseline(environmentId: String, baselineJson: String?): String? {
        if (environmentId.isBlank() || baselineJson.isNullOrBlank()) return null else cardsCursorByEnv[environmentId]?.let { return it }
        val root = runCatching { JSONObject(baselineJson) }.getOrNull() ?: return null
        val cursorObj = root.optJSONObject("cursor") ?: return null
        val cardsArr = root.optJSONArray("cards") ?: return null
        val cursorStr = cursorObj.toString()
        val parsedCards = (0 until cardsArr.length()).mapNotNull(cardsArr::optJSONObject)
        if (parsedCards.isNotEmpty()) upsertCards(environmentId, parsedCards)
        else synchronized(cardsLock) { authoritativeCardEnvs.add(environmentId) }
        synchronized(cardsLock) {
            if (environmentId !in baselineOverflowEnvs) persistedBaselineBytesByEnv[environmentId] = LiveGoatCoreClientCardsPolicy.utf8ByteLength(baselineJson)
        }
        cardsCursorByEnv[environmentId] = cursorStr
        return cursorStr
    }

    fun markThreadsVisitedLocally(scopedIds: List<String>, visitedAtEpochMs: Long) = changeLocally(
        scopedIds, { it.copy(unreadCount = 0) },
    ) { it.copy(hasUnseenCompletion = false, wokeAtEpochMs = null, lastVisitedAtEpochMs = visitedAtEpochMs, canMarkUnread = true) }

    fun changeLocally(scopedIds: Collection<String>, card: (ThreadSummary) -> ThreadSummary, metadata: (ThreadListItemMetadata) -> ThreadListItemMetadata) {
        synchronized(cardsLock) {
            for (scopedId in scopedIds) {
                metadataByEnv.values.forEach { map -> map[scopedId]?.let { map[scopedId] = metadata(it) } }
                cardsByEnv.values.forEach { map -> map[scopedId]?.let { map[scopedId] = card(it) } }
            }
            cardsDirty = true; metadataDirty = true
            catchupGuard.recordAllEnvironmentsMutated(cardsByEnv.keys)
        }
        flushCardsNow(forceIfDirtyOnly = true)
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        val needsFlush = synchronized(cardsLock) {
            catchupGuard.onEnvironmentDisconnected(environmentId)
            resettingCardEnvs.remove(environmentId) && (cardsDirty || metadataDirty || paginationDirty)
        }
        if (needsFlush) schedulePublishCards()
    }

    /** The next card subscription asks for the whole list. The cards on screen stay until it arrives. */
    fun forgetCursor(environmentId: String) {
        cardsCursorByEnv.remove(environmentId)
        onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
    }

    fun clearEnvironment(environmentId: String) {
        synchronized(cardsLock) {
            catchupGuard.clearEnvironment(environmentId)
            authoritativeCardEnvs.remove(environmentId); resettingCardEnvs.remove(environmentId)
            partialCardEnvs.remove(environmentId); baselineOverflowEnvs.remove(environmentId)
            evictEnvCardStorageLocked(environmentId)
            projectNamesByEnv.remove(environmentId); projectRootsByEnv.remove(environmentId); projectsByEnv.remove(environmentId)
            cardsDirty = true; metadataDirty = true; paginationDirty = true
        }
        cardsCursorByEnv.remove(environmentId)
        onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        _projectsVersion.value += 1L
        remoteCardHubByNodeId.entries.filter { it.value.first == environmentId }.map { it.key }.forEach {
            remoteCardHubByNodeId.remove(it); remoteCardWireNodeIdByCanonicalId.remove(it)
        }
    }

    private fun evictEnvCardStorageLocked(environmentId: String) {
        val removedKeys = cardsByEnv.remove(environmentId)?.keys.orEmpty()
        removedKeys.forEach { key -> if (cardsByEnv.values.none { it.containsKey(key) }) cardProjectIdByScopedId.remove(key) }
        metadataByEnv.remove(environmentId); autoReviewFactsByEnv.remove(environmentId)
        clearRawBaselineLocked(environmentId)
        cardPagesByEnv.remove(environmentId)
    }

    /**
     * [isOnlyActive]: the answer left finished threads out, so nobody can go on from its cursor. The Rust library has read the frame before.
     * Returns true when the list is the one that shows already. Else [onCardsCaughtUpProvider] tells when it does.
     */
    fun handleCardsCaughtUp(environmentId: String, root: JSONObject, isOnlyActive: Boolean = false): Boolean {
        val remoteNode = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        val isDelta = root.optBoolean("delta", false)
        val isPartial = synchronized(cardsLock) {
            environmentId in partialCardEnvs || cardPagesByEnv[environmentId]?.any { !it.isListPage && it.remaining > 0 } == true
        }
        var cursorChanged = false
        var effectiveCursor: String? = if (remoteNode.isEmpty()) cardsCursorByEnv[environmentId] else root.optJSONObject("cursor")?.toString()
        if (remoteNode.isEmpty()) {
            if (isPartial || isOnlyActive) {
                cursorChanged = cardsCursorByEnv.remove(environmentId) != null; effectiveCursor = null
                if (cursorChanged || isOnlyActive) onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
            } else {
                root.optJSONObject("cursor")?.let { cursorObj ->
                    val prev = cardsCursorByEnv[environmentId]
                    val updated = if (isDelta) mergeCardsCursorDelta(prev, cursorObj) else cursorObj.toString()
                    effectiveCursor = updated
                    if (!LiveGoatCoreClientCardsCatchupGuard.cursorsSemanticallyEqual(prev, updated)) {
                        cardsCursorByEnv[environmentId] = updated; cursorChanged = true
                        onCardsCursorUpdatedProvider()?.invoke(environmentId, updated)
                    }
                }
            }
        }
        var invokeCaughtUpInline = false
        val (count, action) = synchronized(cardsLock) {
            val wasAuthoritative = !authoritativeCardEnvs.add(environmentId)
            val wasResetting = resettingCardEnvs.remove(environmentId)
            val cardCount = cardsByEnv[environmentId]?.size ?: 0
            val hasDirty = cardsDirty || metadataDirty || paginationDirty
            val decision = catchupGuard.evaluateCaughtUp(
                environmentId, remoteNode, effectiveCursor, cardCount, isPartial, hasDirty, cursorChanged,
                wasResetting, wasAuthoritative, resettingCardEnvs.isNotEmpty(), coalesceScope != null && !coalesceYieldOnly, clockMs(),
            )
            if (remoteNode.isEmpty() && decision != LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.SKIP_DUPLICATE) {
                invokeCaughtUpInline = !catchupGuard.deferCaughtUpUntilPublished(environmentId, if (hasDirty) cardsSnapshotGen + 1L else cardsSnapshotGen)
            }
            cardCount to decision
        }
        if (action == LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.SKIP_DUPLICATE) return true
        GoatCoreLog.i("Cards caught up env=$environmentId count=$count partial=$isPartial")
        when (action) {
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.COALESCE_PUBLISH -> schedulePublishCards()
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.FLUSH_NOW ->
                if (hiddenListWaitMs() > 0L) schedulePublishCards() else flushCardsNow(forceIfDirtyOnly = true, waitForInFlightPublish = true)
            else -> Unit
        }
        if (invokeCaughtUpInline) onCardsCaughtUpProvider()?.invoke(environmentId)
        return false
    }

    fun handleCardPageFrame(environmentId: String, root: JSONObject) {
        val subId = root.optNonNullString("subId").trim()
        val isListPage = (subId.isNotEmpty() && listPageSubIds.contains(subId)) || subId.startsWith("sub-ws:cards:list:")
        val pages = LiveGoatCoreClientCardMetadata.parseCardPages(environmentId, root, isListPage = isListPage)
        var becamePartial = false
        val defer = synchronized(cardsLock) {
            val existing = cardPagesByEnv.getOrPut(environmentId) { mutableListOf() }
            for (page in pages) {
                val idx = existing.indexOfFirst {
                    it.projectId == page.projectId && it.nodeId == page.nodeId &&
                        it.parentThreadId == page.parentThreadId && it.isListPage == page.isListPage
                }
                if (idx >= 0) existing[idx] = page else existing.add(page)
            }
            if (existing.any { !it.isListPage && it.remaining > 0 }) {
                partialCardEnvs.add(environmentId); clearRawBaselineLocked(environmentId); becamePartial = true
            }
            paginationDirty = true; catchupGuard.recordMutation(environmentId)
            cardsPublishJob?.isActive == true || environmentId in resettingCardEnvs
        }
        if (becamePartial) { cardsCursorByEnv.remove(environmentId); onCardsCursorUpdatedProvider()?.invoke(environmentId, null) }
        if (defer || hiddenListWaitMs() > 0L) schedulePublishCards() else flushCardsNow(forceIfDirtyOnly = true)
        if (pages.any { !it.parentThreadId.isNullOrBlank() }) _threadsListMetadata.notifyChanged()
    }

    fun handleProjectsFrame(environmentId: String, root: JSONObject) {
        val arr = root.optJSONArray("projects") ?: return
        val parsed = LiveGoatCoreClientCardsPolicy.parseProjectsPayload(arr)
        val updatedTitles = LinkedHashMap<String, String>()
        synchronized(cardsLock) {
            projectNamesByEnv[environmentId] = parsed.namesById
            projectRootsByEnv[environmentId] = parsed.rootsById
            projectsByEnv[environmentId] = parsed.records
            cardsByEnv[environmentId]?.let { envCards ->
                for ((scopedId, summary) in envCards.entries.toList()) {
                    val title = cardProjectIdByScopedId[scopedId]?.let(parsed.namesById::get) ?: continue
                    if (summary.projectName != title) { envCards[scopedId] = summary.copy(projectName = title); updatedTitles[scopedId] = title }
                }
            }
        }
        _projectsVersion.value += 1L
        updatedTitles.forEach { (scopedId, title) ->
            threadFlows[scopedId]?.update { cur -> if (cur == null || cur.projectName == title) cur else cur.copy(projectName = title) }
        }
        if (updatedTitles.isNotEmpty()) {
            synchronized(cardsLock) { cardsDirty = true; catchupGuard.recordMutation(environmentId) }
            schedulePublishCards()
        }
        onFleetUpdated()
    }

    /** [keepsRows]: the cards stay until the computer has said again which ones it has. */
    fun handleCardsReset(environmentId: String, root: JSONObject, keepsRows: Boolean = false) {
        val remoteNodeId = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        val canonicalRemoteId = if (remoteNodeId.isNotEmpty()) {
            LiveGoatCoreClientProjections.canonicalizeMachineNodeId(remoteNodeId, localNodeIdMapProvider()) ?: remoteNodeId
        } else ""
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            if (remoteNodeId.isEmpty()) {
                resettingCardEnvs.add(environmentId); partialCardEnvs.remove(environmentId); baselineOverflowEnvs.remove(environmentId)
                if (!keepsRows) evictEnvCardStorageLocked(environmentId)
            } else if (!keepsRows) {
                val removedKeys = HashSet<String>()
                cardsByEnv[environmentId]?.entries?.removeAll { (key, card) ->
                    (card.environmentId == canonicalRemoteId || card.environmentId == remoteNodeId).also { if (it) removedKeys.add(key) }
                }
                removedKeys.forEach { key ->
                    if (cardsByEnv.values.none { it.containsKey(key) }) cardProjectIdByScopedId.remove(key)
                    autoReviewFactsByEnv[environmentId]?.remove(key)
                    rawCardsByEnv[environmentId]?.remove(key)?.let { prev ->
                        rawCardBytesByEnv[environmentId] = ((rawCardBytesByEnv[environmentId] ?: 0) - LiveGoatCoreClientCardsPolicy.utf8ByteLength(prev)).coerceAtLeast(0)
                    }
                }
                metadataByEnv[environmentId]?.entries?.removeAll { (_, m) -> m.environmentId == canonicalRemoteId || m.environmentId == remoteNodeId }
                cardPagesByEnv[environmentId]?.removeAll { it.nodeId == remoteNodeId || it.nodeId == canonicalRemoteId }
            }
            cardsDirty = true; metadataDirty = true; paginationDirty = true
            catchupGuard.onCardsReset(environmentId, remoteNodeId)
        }
        if (remoteNodeId.isEmpty()) {
            cardsCursorByEnv.remove(environmentId); onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        } else {
            cardsCursorByEnv[environmentId]?.let { existing ->
                val updated = LiveGoatCoreClientCardMetadata.dropRemoteFromCardCursor(existing, remoteNodeId)
                cardsCursorByEnv[environmentId] = updated; onCardsCursorUpdatedProvider()?.invoke(environmentId, updated)
            }
        }
        schedulePublishCards()
    }

    fun upsertCards(environmentId: String, cards: List<JSONObject>) = upsertSerializedCards(environmentId, cards.map { SerializedCard(it, source = null) })

    fun upsertSerializedCards(environmentId: String, cards: List<SerializedCard>) {
        val defaultEnvName = workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name
            ?: workspaceFlow.value.activeEnvironmentName ?: environmentId
        val nowMs = clockMs()
        var settledThreadIds: ArrayList<String>? = null
        var anyDirty = false
        var newlyOverflowed = false
        var urgent: UrgentCards? = null
        val listHidden = isListHidden()
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            val envCards = cardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val envMeta = metadataByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val envFacts = autoReviewFactsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            val projectRoots = projectRootsByEnv[environmentId].orEmpty()
            val localNodeMap = localNodeIdMapProvider()
            for (serialized in cards) {
                val card = serialized.json
                val appliedSeq = card.optLong("appliedSeq", 0L)
                val parsed = LiveThreadCardParser.parseThreadCard(environmentId, defaultEnvName, projectNames, card, nowMs, localNodeMap, providerDriversProvider) ?: continue
                val summary = parsed.first
                envFacts[summary.id] = CardAutoReviewFacts.from(card)
                if (summary.environmentId.isNotBlank() && summary.environmentId != environmentId) {
                    remoteCardHubByNodeId[summary.environmentId] = environmentId to summary.environmentName
                    card.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()?.takeIf { it.isNotEmpty() }
                        ?.let { remoteCardWireNodeIdByCanonicalId[summary.environmentId] = it }
                }
                val shadowedByDirect = summary.environmentId != environmentId && cardsByEnv[summary.environmentId]?.containsKey(summary.id) == true
                val prevCard = envCards.put(summary.id, summary)
                val parsedMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
                    environmentId, summary.id, summary.environmentId, projectNames, projectRoots, card, nowMs, localNodeMap,
                )
                val prevMeta = envMeta.put(summary.id, parsedMeta)
                if (!shadowedByDirect) {
                    if (prevCard != summary) { cardsDirty = true; anyDirty = true }
                    if (prevMeta != parsedMeta) { metadataDirty = true; anyDirty = true }
                    if (listHidden && (prevCard != summary || prevMeta != parsedMeta)) urgent = (urgent ?: UrgentCards()).also { it.add(prevCard, summary) }
                    threadModels.card(summary.id, card)
                    parsed.second?.let { cardProjectIdByScopedId[summary.id] = it }
                    val pinKey = card.optNonNullString("pinOrderKey").trim().ifEmpty { card.optNonNullString("orderKey").trim() }
                    if (pinKey.isNotEmpty()) pinOrderKeyByScopedId[summary.id] = pinKey else if (!summary.isPinned) pinOrderKeyByScopedId.remove(summary.id)
                    // An older computer behind a hub never names its turn, for example while an approval waits in it.
                    val report = ThreadRunState.ofCard(card, isRelayed = summary.environmentId != environmentId)
                    // Cards and lines come on their own ways. A card from before the newest line can speak of the turn before.
                    val isOutdated = appliedSeq in 1L until newestLine(summary.id)
                    if (!summary.isRunning && !isOutdated && report != null && report.runId == null && threadFlows.containsKey(summary.id)) {
                        (settledThreadIds ?: ArrayList<String>(4).also { settledThreadIds = it }).add(summary.id)
                    }
                }
                if (environmentId !in partialCardEnvs && environmentId !in baselineOverflowEnvs) {
                    if (!trackRawBaselineCardLocked(environmentId, summary.id, serialized.text())) newlyOverflowed = true
                }
                if (appliedSeq > 0L) latestSeqByThread.merge(summary.id, appliedSeq, ::maxOf)
            }
            if (anyDirty) catchupGuard.recordMutation(environmentId)
        }
        if (newlyOverflowed) onCardsCursorUpdatedProvider()?.invoke(environmentId, cardsCursorByEnv[environmentId])
        settledThreadIds?.forEach { scopedId ->
            threadFlows[scopedId]?.update { LiveGoatCoreClientCardsPolicy.settleThreadDetailSnapshot(it, nowMs) }
            streamingDeltaFlows[scopedId]?.value = ""
        }
        urgent?.let(::publishAlone)
        if (anyDirty) schedulePublishCards()
    }

    private fun trackRawBaselineCardLocked(environmentId: String, scopedId: String, rawStr: String): Boolean {
        val envRaw = rawCardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
        val prevBytes = envRaw.put(scopedId, rawStr)?.let(LiveGoatCoreClientCardsPolicy::utf8ByteLength) ?: 0
        val nextEnvBytes = (rawCardBytesByEnv[environmentId] ?: 0) - prevBytes + LiveGoatCoreClientCardsPolicy.utf8ByteLength(rawStr)
        val totalBytes = rawCardBytesByEnv.values.sum() - (rawCardBytesByEnv[environmentId] ?: 0) + nextEnvBytes
        return if (envRaw.size > MAX_PERSISTED_BASELINE_CARDS || nextEnvBytes > MAX_PERSISTED_BASELINE_BYTES_PER_ENV || totalBytes > MAX_PERSISTED_BASELINE_BYTES_TOTAL) {
            baselineOverflowEnvs.add(environmentId); clearRawBaselineLocked(environmentId); false
        } else {
            rawCardBytesByEnv[environmentId] = nextEnvBytes; true
        }
    }

    fun removeCard(transportEnvironmentId: String, cardEnvironmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(cardEnvironmentId, rawThreadId)
        val removed = synchronized(cardsLock) {
            var r1 = false; var r2 = false // Its own computer knows best. One that is linked to it can still hold a copy.
            for (holder in if (cardEnvironmentId == transportEnvironmentId) cardsByEnv.keys.toSet() else setOf(transportEnvironmentId)) {
                r1 = cardsByEnv[holder]?.remove(scopedId) != null || r1
                r2 = metadataByEnv[holder]?.remove(scopedId) != null || r2; autoReviewFactsByEnv[holder]?.remove(scopedId)
                rawCardsByEnv[holder]?.remove(scopedId)?.let { prev ->
                    rawCardBytesByEnv[holder] = ((rawCardBytesByEnv[holder] ?: 0) - LiveGoatCoreClientCardsPolicy.utf8ByteLength(prev)).coerceAtLeast(0)
                }
            }
            if (cardsByEnv.values.none { it.containsKey(scopedId) }) {
                cardProjectIdByScopedId.remove(scopedId); threadModels.remove(scopedId)
            }
            if (r1) cardsDirty = true; if (r2) metadataDirty = true
            if (r1 || r2) catchupGuard.recordMutation(transportEnvironmentId)
            r1 || r2
        }
        if (removed) schedulePublishCards()
    }

    fun onProvidersUpdated(environmentId: String) { if (synchronized(cardsLock) { LiveThreadCardParser.refreshAutoReview(cardsByEnv, autoReviewFactsByEnv, environmentId, providerDriversProvider(environmentId)) { cardsDirty = true; catchupGuard.recordMutation(it) } }) schedulePublishCards() }

    private inline fun mutateScopedCards(scopedId: String, transform: (ThreadSummary) -> ThreadSummary) {
        var changed = false
        var urgent: UrgentCards? = null
        val listHidden = isListHidden()
        synchronized(cardsLock) {
            for ((bucketEnv, envCards) in cardsByEnv) {
                val existing = envCards[scopedId] ?: continue
                val updated = transform(existing)
                if (updated != existing) {
                    envCards[scopedId] = updated; cardsDirty = true
                    catchupGuard.recordMutation(bucketEnv); changed = true
                    if (listHidden) urgent = (urgent ?: UrgentCards()).also { it.add(existing, updated) }
                }
            }
        }
        urgent?.let(::publishAlone)
        if (changed) schedulePublishCards()
    }

    fun updateCardFromThreadEvents(environmentId: String, scopedId: String, runningOverride: Boolean?, excerptOverride: String?, eventTsMs: Long) {
        val nowMs = clockMs()
        mutateScopedCards(scopedId) { LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(it, runningOverride, excerptOverride, eventTsMs, nowMs) }
    }

    fun applyNotificationDismissedToCard(environmentId: String, scopedId: String, reason: String, openAsks: Int) {
        mutateScopedCards(scopedId) { existing ->
            when (reason) {
                "thread_read" -> existing.copy(unreadCount = 0)
                "request_resolved" -> if (openAsks == 0) existing.copy(needsAttention = false) else existing
                else -> existing
            }
        }
    }

    private fun schedulePublishCards() {
        val scope = coalesceScope ?: run {
            if (synchronized(cardsLock) { resettingCardEnvs.isEmpty() }) flushCardsNow(forceIfDirtyOnly = true)
            return
        }
        // Started after the lock is free: a publish takes [cardsPublishLock] first and this lock second.
        synchronized(cardsLock) {
            if (cardsPublishJob?.run { !isCompleted && !isCancelled } == true) return
            val paceMs = if (resettingCardEnvs.isNotEmpty()) maxOf(cardsPublishDebounceMs, RESET_BURST_PUBLISH_DEBOUNCE_MS) else cardsPublishDebounceMs
            val delayMs = maxOf(paceMs, hiddenListWaitMs())
            scope.launch(start = CoroutineStart.LAZY) {
                if (coalesceYieldOnly) yield() else if (delayMs > 0L) delay(delayMs)
                flushCardsNow(forceIfDirtyOnly = true)
            }.also { cardsPublishJob = it }
        }.start()
    }

    /** Without a scope, and in tests that only yield, every change is published right away as before. */
    private fun isListHidden(): Boolean = coalesceScope != null && !coalesceYieldOnly && listVisibility.isHidden

    /** How long the next pass over all cards waits while no screen shows the list; 0 when it may run. */
    private fun hiddenListWaitMs(): Long {
        val last = lastPassAtMs
        if (last == NEVER || !isListHidden()) return 0L
        return (hiddenListIntervalMs - (clockMs() - last)).coerceIn(0L, hiddenListIntervalMs)
    }

    /** The list came on screen: what waited for the longer interval is published now. */
    private fun onListShown() {
        val scope = coalesceScope?.takeIf { !coalesceYieldOnly } ?: return
        synchronized(cardsLock) {
            if (!cardsDirty && !metadataDirty && !paginationDirty) return
            cardsPublishJob?.cancel()
            cardsPublishJob = scope.launch { flushCardsNow(forceIfDirtyOnly = true) }
        }
    }

    /** Changed cards that a person may be looking at, or that ask for an answer, while the list is hidden. */
    private inner class UrgentCards {
        val open = ArrayList<String>(1)
        val asking = ArrayList<String>(1)

        fun add(before: ThreadSummary?, after: ThreadSummary) {
            if (after.needsAttention || before?.needsAttention == true) asking += after.id
            else if ((threadFlows[after.id]?.subscriptionCount?.value ?: 0) > 0) open += after.id
        }
    }

    /** Publishes single cards without a pass over all of them. The open thread's card keeps the normal pace; a request does not wait. */
    private fun publishAlone(cards: UrgentCards) {
        val scope = coalesceScope ?: return
        if (lastPassAtMs == NEVER || (cards.open.isEmpty() && cards.asking.isEmpty())) return
        synchronized(cardsLock) {
            waitingAlone += cards.open
            waitingAlone += cards.asking
            val last = lastPublishedAloneAtMs
            val waitMs = if (cards.asking.isNotEmpty() || last == NEVER) 0L else (cardsPublishDebounceMs - (clockMs() - last)).coerceIn(0L, cardsPublishDebounceMs)
            if (waitMs > 0L) {
                if (publishAloneJob?.isActive != true) publishAloneJob = scope.launch { delay(waitMs); publishWaitingAlone() }
                return
            }
        }
        publishWaitingAlone()
    }

    private fun publishWaitingAlone(): Unit = synchronized(cardsPublishLock) {
        val current = synchronized(cardsLock) {
            lastPublishedAloneAtMs = clockMs()
            waitingAlone.forEach { publishedAloneAtGen[it] = cardsSnapshotGen }
            currentCardsLocked(waitingAlone).also { waitingAlone.clear() }
        }
        if (current.isEmpty()) return@synchronized
        val metadata = withMetadata(latestThreadsListMetadata, current)
        val metadataChanged = metadata !== latestThreadsListMetadata
        if (metadataChanged) latestThreadsListMetadata = metadata
        var threadsChanged = false
        workspaceFlow.update { cur ->
            val threads = ThreadListOrder.place(cur.threads, current.map { it.first })
            threadsChanged = threads !== cur.threads
            if (threadsChanged) cur.copy(threads = threads, cacheSummary = cur.cacheSummary.copy(cachedThreadsCount = threads.size)) else cur
        }
        if (metadataChanged && !threadsChanged) _threadsListMetadata.notifyChanged()
    }

    /** The copy of a card that counts, as [LiveGoatCoreClientCardsPolicy.dedupCardsAndMetadata] picks it. */
    private fun currentCardLocked(scopedId: String): Pair<ThreadSummary, ThreadListItemMetadata?>? {
        var best: Pair<ThreadSummary, ThreadListItemMetadata?>? = null
        for ((transportEnv, envCards) in cardsByEnv) {
            val card = envCards[scopedId] ?: continue
            val found = card to metadataByEnv[transportEnv]?.get(scopedId)
            if (card.environmentId == transportEnv) return found
            if (best == null || card.updatedEpochMs > best.first.updatedEpochMs) best = found
        }
        return best
    }

    private fun currentCardsLocked(scopedIds: Collection<String>): List<Pair<ThreadSummary, ThreadListItemMetadata?>> =
        waitingReads.over(scopedIds.mapNotNull(::currentCardLocked))

    private fun withMetadata(
        all: Map<String, ThreadListItemMetadata>, cards: List<Pair<ThreadSummary, ThreadListItemMetadata?>>,
    ): Map<String, ThreadListItemMetadata> {
        val changed = cards.filter { (card, metadata) -> metadata != null && all[card.id] != metadata }
        return if (changed.isEmpty()) all else LinkedHashMap(all).apply { changed.forEach { (card, metadata) -> put(card.id, metadata!!) } }
    }

    /** Cards published alone after the pass [snapshotGen] took its copy. */
    private fun publishedAloneSince(snapshotGen: Long): List<Pair<ThreadSummary, ThreadListItemMetadata?>> = synchronized(cardsLock) {
        publishedAloneAtGen.values.removeAll { it < snapshotGen }
        currentCardsLocked(publishedAloneAtGen.keys)
    }

    internal fun flushCardsNow(forceIfDirtyOnly: Boolean = true, waitForInFlightPublish: Boolean = false) {
        var doCards = false; var doMeta = false; var doPagination = false; var snapshotGen = 0L
        var rawCards: List<ThreadSummary> = emptyList()
        var allMeta: Map<String, ThreadListItemMetadata>? = null
        var nextPage: ProjectCardPageRecord? = null
        synchronized(cardsLock) {
            cardsPublishJob?.cancel(); cardsPublishJob = null
            if (!forceIfDirtyOnly || cardsDirty || metadataDirty || paginationDirty) {
                doCards = cardsDirty || !forceIfDirtyOnly; doMeta = metadataDirty || doCards; doPagination = paginationDirty || doCards
                cardsDirty = false; metadataDirty = false; paginationDirty = false
                snapshotGen = ++cardsSnapshotGen
                catchupGuard.onPublishStarted(snapshotGen)
                if (doCards || doMeta) {
                    val (deduped, meta) = LiveGoatCoreClientCardsPolicy.dedupCardsAndMetadata(cardsByEnv, metadataByEnv, doMeta)
                    waitingReads.over(if (doCards) deduped else emptyList(), meta).let { (cards, metadata) -> rawCards = cards; allMeta = metadata }
                }
                if (doPagination) nextPage = cardPagesByEnv.values.firstNotNullOfOrNull { l -> l.firstOrNull { it.remaining > 0 && !it.before.isNullOrBlank() } }
            }
        }
        if (!doCards && !doMeta && !doPagination) {
            if (waitForInFlightPublish) synchronized(cardsPublishLock) {}
            return
        }
        var published = false
        try {
            val nextCursor = ThreadPageCursor(nextPage?.before, nextPage != null)
            val ordered = if (doCards) listOrder.order(rawCards) else null
            synchronized(cardsPublishLock) {
                val newer = publishedAloneSince(snapshotGen)
                val sorted = ordered?.let { list -> ThreadListOrder.place(list, newer.map { it.first }) }
                allMeta = allMeta?.let { withMetadata(it, newer) }
                if (sorted != null || (allMeta != null && lastPassAtMs != NEVER)) lastPassAtMs = clockMs()
                if (sorted != null && snapshotGen >= lastPublishedCardsGen) {
                    lastPublishedCardsGen = snapshotGen; catchupGuard.recordPublish(clockMs()); publishCardsCount.incrementAndGet()
                    val applyPage = doPagination && snapshotGen >= lastPublishedPaginationGen
                    if (applyPage) lastPublishedPaginationGen = snapshotGen
                    val metaChanged = allMeta != null && snapshotGen >= lastPublishedMetaGen && latestThreadsListMetadata != allMeta
                    if (metaChanged) { lastPublishedMetaGen = snapshotGen; latestThreadsListMetadata = allMeta!! }
                    var workspaceSliceChanged = false
                    workspaceFlow.update { cur ->
                        val nextCache = cur.cacheSummary.copy(cachedThreadsCount = sorted.size, durableMetadataPreserved = true)
                        val targetPage = if (applyPage) nextCursor else cur.threadPagination
                        workspaceSliceChanged = cur.threads != sorted || cur.threadPagination != targetPage
                        if (!workspaceSliceChanged && cur.cacheSummary == nextCache) cur else cur.copy(threads = sorted, cacheSummary = nextCache, threadPagination = targetPage)
                    }
                    if (metaChanged && !workspaceSliceChanged) _threadsListMetadata.notifyChanged()
                } else if (sorted == null) {
                    if (doMeta && allMeta != null && snapshotGen >= lastPublishedMetaGen && latestThreadsListMetadata != allMeta) {
                        lastPublishedMetaGen = snapshotGen; latestThreadsListMetadata = allMeta!!; _threadsListMetadata.notifyChanged()
                    }
                    if (doPagination && snapshotGen >= lastPublishedPaginationGen) {
                        lastPublishedPaginationGen = snapshotGen
                        workspaceFlow.update { cur -> if (cur.threadPagination == nextCursor) cur else cur.copy(threadPagination = nextCursor) }
                    }
                }
            }
            published = true
        } finally {
            if (!published) synchronized(cardsLock) { catchupGuard.onPublishAborted(snapshotGen) }
        }
        val readyEnvs = synchronized(cardsLock) { catchupGuard.onPublishCompleted(snapshotGen) }
        if (readyEnvs.isNotEmpty()) onCardsCaughtUpProvider()?.let { cb -> readyEnvs.forEach(cb) }
    }

    internal fun mergeCardsCursorDelta(existingJson: String?, deltaCursor: JSONObject): String = LiveGoatCoreClientCardsPolicy.mergeCardsCursorDelta(existingJson, deltaCursor)

    companion object {
        private const val RESET_BURST_PUBLISH_DEBOUNCE_MS: Long = 250L
        private const val NEVER: Long = Long.MIN_VALUE
        internal const val HIDDEN_LIST_INTERVAL_MS: Long = 1_000L
        private const val MAX_PERSISTED_BASELINE_CARDS: Int = 256
        private const val MAX_PERSISTED_BASELINE_BYTES_PER_ENV: Int = 256 * 1024
        private const val MAX_PERSISTED_BASELINE_BYTES_TOTAL: Int = 512 * 1024
        internal const val CAPABILITY_PUSH_V1: String = LiveGoatCoreClientCardsPolicy.CAPABILITY_PUSH_V1
        internal const val DEFAULT_PUSH_COALESCE_MS: Int = LiveGoatCoreClientCardsPolicy.DEFAULT_PUSH_COALESCE_MS
        internal fun shouldIncludeRemoteCards(environmentId: String, activeEnvironmentId: String?, pairedHostIds: Collection<String>): Boolean = LiveGoatCoreClientCardsPolicy.shouldIncludeRemoteCards(environmentId, activeEnvironmentId, pairedHostIds)
        internal fun shouldSubscribeFullFleet(environmentId: String, activeEnvironmentId: String?, pairedHostIds: Collection<String>): Boolean = LiveGoatCoreClientCardsPolicy.shouldSubscribeFullFleet(environmentId, activeEnvironmentId, pairedHostIds)
        internal fun buildSetPushFrameIfSupported(hostCapabilities: Set<String>, coalesceMs: Int = DEFAULT_PUSH_COALESCE_MS): JSONObject? = LiveGoatCoreClientCardsPolicy.buildSetPushFrameIfSupported(hostCapabilities, coalesceMs)
    }
}
