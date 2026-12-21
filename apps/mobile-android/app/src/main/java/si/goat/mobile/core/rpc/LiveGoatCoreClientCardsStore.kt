package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

internal data class LiveProjectRecord(
    val id: String,
    val title: String,
    val workspaceRoot: String,
    val pinned: Boolean = false,
    val archived: Boolean = false,
    val repositoryKey: String? = null,
)

/**
 * Owns thread cards, project metadata, card pagination, and Build 7 P0 debounced/coalesced
 * workspace publishing for [LiveGoatCoreClientFrames].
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
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope?,
    private val cardsPublishDebounceMs: Long,
    private val coalesceYieldOnly: Boolean,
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

    @Volatile
    private var latestThreadsListMetadata: Map<String, ThreadListItemMetadata> = emptyMap()
    private val _threadsListMetadata = CoalescedSignalStateFlow { latestThreadsListMetadata }
    val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = _threadsListMetadata

    fun pinOrderKeyFor(scopedThreadId: String): String? = pinOrderKeyByScopedId[scopedThreadId]

    fun setPinOrderKey(scopedThreadId: String, orderKey: String) {
        if (scopedThreadId.isNotBlank() && orderKey.isNotBlank()) {
            pinOrderKeyByScopedId[scopedThreadId] = orderKey
        }
    }

    fun markListPageSubId(subId: String) {
        if (subId.isNotBlank()) listPageSubIds.add(subId)
    }

    fun cardsCursorFor(environmentId: String): String? = cardsCursorByEnv[environmentId]

    /**
     * Serializes a matched `{ cursor, cards }` lossless wire-card baseline for cold-start `after`
     * resumption (matching RN `packages/client-runtime/src/goat2/shellMethod.ts`). Returns `null`
     * when the environment is partial (`card_page` has `remaining > 0`), exceeds the baseline
     * persistence budget, or has no cursor.
     */
    fun persistableBaselineJson(environmentId: String): String? {
        val cursor = cardsCursorByEnv[environmentId]?.takeIf { it.isNotBlank() } ?: return null
        val cursorObj = runCatching { JSONObject(cursor) }.getOrNull() ?: return null
        val snapshot = synchronized(cardsLock) {
            if (environmentId in partialCardEnvs || environmentId in baselineOverflowEnvs ||
                cardPagesByEnv[environmentId]?.any { it.remaining > 0 } == true
            ) {
                persistedBaselineBytesByEnv.remove(environmentId)
                return@synchronized null
            }
            rawCardsByEnv[environmentId]?.values?.toList()
        } ?: return null
        val serialized = LiveGoatCoreClientCardsPolicy.serializePersistedBaseline(cursorObj, snapshot)
        val serializedBytes = LiveGoatCoreClientCardsPolicy.utf8ByteLength(serialized)
        val allowed = synchronized(cardsLock) {
            val otherBytes = persistedBaselineBytesByEnv.entries.sumOf { (k, v) -> if (k == environmentId) 0 else v }
            if (serializedBytes > MAX_PERSISTED_BASELINE_BYTES_PER_ENV ||
                otherBytes + serializedBytes > MAX_PERSISTED_BASELINE_BYTES_TOTAL
            ) {
                baselineOverflowEnvs.add(environmentId)
                rawCardsByEnv.remove(environmentId)
                rawCardBytesByEnv.remove(environmentId)
                persistedBaselineBytesByEnv.remove(environmentId)
                false
            } else {
                persistedBaselineBytesByEnv[environmentId] = serializedBytes
                true
            }
        }
        return if (allowed) serialized else null
    }

    /**
     * Cold-start cursor restoration matching RN `packages/client-runtime/src/goat2/shellMethod.ts`:
     * ONLY restores a persisted `after` cursor when a matched full `{ cursor, cards }` wire
     * baseline is present on disk, replaying the exact card parser + metadata + remote hub map so
     * bot visibility, settled/snoozed/pinned state, and remote cards are 100% lossless.
     */
    fun restorePersistedBaseline(environmentId: String, baselineJson: String?): String? {
        if (environmentId.isBlank() || baselineJson.isNullOrBlank()) return null
        cardsCursorByEnv[environmentId]?.let { return it }
        val root = runCatching { JSONObject(baselineJson) }.getOrNull() ?: return null
        val cursorObj = root.optJSONObject("cursor") ?: return null
        val cardsArr = root.optJSONArray("cards") ?: return null
        val cursorStr = cursorObj.toString()
        val parsedCards = ArrayList<JSONObject>(cardsArr.length())
        for (i in 0 until cardsArr.length()) {
            cardsArr.optJSONObject(i)?.let(parsedCards::add)
        }
        if (parsedCards.isNotEmpty()) {
            upsertCards(environmentId, parsedCards)
        } else {
            synchronized(cardsLock) { authoritativeCardEnvs.add(environmentId) }
        }
        synchronized(cardsLock) {
            if (environmentId !in baselineOverflowEnvs) {
                persistedBaselineBytesByEnv[environmentId] = LiveGoatCoreClientCardsPolicy.utf8ByteLength(baselineJson)
            }
        }
        cardsCursorByEnv[environmentId] = cursorStr
        return cursorStr
    }

    fun hasAuthoritativeCards(): Boolean = synchronized(cardsLock) { authoritativeCardEnvs.isNotEmpty() }

    fun remoteCardHub(nodeId: String): Pair<String, String>? = remoteCardHubByNodeId[nodeId]

    fun remoteCardWireNodeId(canonicalNodeId: String): String? = remoteCardWireNodeIdByCanonicalId[canonicalNodeId]

    fun cardPagesFor(environmentId: String? = null, projectKey: String? = null): List<ProjectCardPageRecord> =
        synchronized(cardsLock) {
            LiveGoatCoreClientCardsPolicy.filterCardPages(cardPagesByEnv, projectNamesByEnv, environmentId, projectKey)
        }

    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> =
        synchronized(cardsLock) { projectsByEnv[environmentId].orEmpty() }

    fun allProjects(): List<Pair<String, LiveProjectRecord>> = synchronized(cardsLock) {
        projectsByEnv.flatMap { (envId, list) -> list.map { envId to it } }
    }

    fun allNewTaskProjects(): List<NewTaskProject> = synchronized(cardsLock) {
        LiveGoatCoreClientCardsPolicy.projectNewTaskProjects(projectsByEnv)
    }

    fun markThreadVisitedLocally(scopedId: String, visitedAtEpochMs: Long) {
        synchronized(cardsLock) {
            for ((_, map) in metadataByEnv) {
                val existing = map[scopedId] ?: continue
                map[scopedId] = existing.copy(
                    hasUnseenCompletion = false,
                    wokeAtEpochMs = null,
                    lastVisitedAtEpochMs = visitedAtEpochMs,
                    canMarkUnread = true,
                )
            }
            for ((_, map) in cardsByEnv) {
                val existing = map[scopedId] ?: continue
                map[scopedId] = existing.copy(unreadCount = 0)
            }
            cardsDirty = true
            metadataDirty = true
            catchupGuard.recordAllEnvironmentsMutated(cardsByEnv.keys)
        }
        flushCardsNow(forceIfDirtyOnly = true)
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        val needsFlush = synchronized(cardsLock) {
            catchupGuard.onEnvironmentDisconnected(environmentId)
            val wasResetting = resettingCardEnvs.remove(environmentId)
            wasResetting && (cardsDirty || metadataDirty || paginationDirty)
        }
        if (needsFlush) schedulePublishCards()
    }

    fun clearEnvironment(environmentId: String) {
        synchronized(cardsLock) {
            catchupGuard.clearEnvironment(environmentId)
            authoritativeCardEnvs.remove(environmentId)
            resettingCardEnvs.remove(environmentId)
            partialCardEnvs.remove(environmentId)
            baselineOverflowEnvs.remove(environmentId)
            val removedKeys = cardsByEnv.remove(environmentId)?.keys.orEmpty()
            for (key in removedKeys) {
                if (cardsByEnv.values.none { it.containsKey(key) }) cardProjectIdByScopedId.remove(key)
            }
            metadataByEnv.remove(environmentId)
            rawCardsByEnv.remove(environmentId)
            rawCardBytesByEnv.remove(environmentId)
            persistedBaselineBytesByEnv.remove(environmentId)
            cardPagesByEnv.remove(environmentId)
            projectNamesByEnv.remove(environmentId)
            projectRootsByEnv.remove(environmentId)
            projectsByEnv.remove(environmentId)
            cardsDirty = true
            metadataDirty = true
            paginationDirty = true
        }
        cardsCursorByEnv.remove(environmentId)
        onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        _projectsVersion.value += 1L
        val removedNodes = remoteCardHubByNodeId.entries.filter { it.value.first == environmentId }.map { it.key }
        removedNodes.forEach {
            remoteCardHubByNodeId.remove(it)
            remoteCardWireNodeIdByCanonicalId.remove(it)
        }
    }

    fun handleCardsCaughtUp(environmentId: String, root: JSONObject) {
        val remoteNode = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        val isDelta = root.optBoolean("delta", false)
        val isPartial = synchronized(cardsLock) {
            environmentId in partialCardEnvs || cardPagesByEnv[environmentId]?.any { it.remaining > 0 } == true
        }
        var cursorChanged = false
        var effectiveCursor: String? = if (remoteNode.isEmpty()) {
            cardsCursorByEnv[environmentId]
        } else {
            root.optJSONObject("cursor")?.toString()
        }
        if (remoteNode.isEmpty()) {
            if (isPartial) {
                cursorChanged = cardsCursorByEnv.remove(environmentId) != null
                effectiveCursor = null
                if (cursorChanged) onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
            } else {
                root.optJSONObject("cursor")?.let { cursorObj ->
                    val prev = cardsCursorByEnv[environmentId]
                    val updated = if (isDelta) mergeCardsCursorDelta(prev, cursorObj) else cursorObj.toString()
                    effectiveCursor = updated
                    if (!LiveGoatCoreClientCardsCatchupGuard.cursorsSemanticallyEqual(prev, updated)) {
                        cardsCursorByEnv[environmentId] = updated
                        cursorChanged = true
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
                environmentId = environmentId,
                remoteNode = remoteNode,
                effectiveCursor = effectiveCursor,
                cardCount = cardCount,
                isPartial = isPartial,
                hasDirtyState = hasDirty,
                cursorChanged = cursorChanged,
                wasResetting = wasResetting,
                wasAuthoritative = wasAuthoritative,
                otherEnvsResetting = resettingCardEnvs.isNotEmpty(),
                coalesceEnabled = coalesceScope != null && !coalesceYieldOnly,
                nowMs = clockMs(),
            )
            if (remoteNode.isEmpty() && decision != LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.SKIP_DUPLICATE) {
                val reqGen = if (hasDirty) cardsSnapshotGen + 1L else cardsSnapshotGen
                invokeCaughtUpInline = !catchupGuard.deferCaughtUpUntilPublished(environmentId, reqGen)
            }
            cardCount to decision
        }
        if (action == LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.SKIP_DUPLICATE) return
        GoatCoreLog.i("Cards caught up env=$environmentId count=$count partial=$isPartial")
        when (action) {
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.COALESCE_PUBLISH -> schedulePublishCards()
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.FLUSH_NOW ->
                flushCardsNow(forceIfDirtyOnly = true, waitForInFlightPublish = true)
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.NO_FLUSH_NEEDED,
            LiveGoatCoreClientCardsCatchupGuard.CaughtUpAction.SKIP_DUPLICATE,
            -> Unit
        }
        if (invokeCaughtUpInline) onCardsCaughtUpProvider()?.invoke(environmentId)
    }

    fun handleCardPageFrame(environmentId: String, root: JSONObject) {
        val subId = root.optNonNullString("subId").trim()
        val isListPage = (subId.isNotEmpty() && listPageSubIds.contains(subId)) ||
            subId.startsWith("sub-ws:cards:list:")
        val pages = LiveGoatCoreClientCardMetadata.parseCardPages(environmentId, root, isListPage = isListPage)
        var becamePartial = false
        val deferToPendingPublish = synchronized(cardsLock) {
            val existing = cardPagesByEnv.getOrPut(environmentId) { mutableListOf() }
            for (page in pages) {
                val idx = existing.indexOfFirst {
                    it.projectId == page.projectId &&
                        it.nodeId == page.nodeId &&
                        it.parentThreadId == page.parentThreadId &&
                        it.isListPage == page.isListPage
                }
                if (idx >= 0) existing[idx] = page else existing.add(page)
            }
            if (existing.any { it.remaining > 0 }) {
                // Keep a partial boot monotonically cursorless until a full local `cards_reset`
                // (RN `packages/client-runtime/src/goat2/searchMethods.ts:280-283`).
                partialCardEnvs.add(environmentId)
                rawCardsByEnv.remove(environmentId)
                rawCardBytesByEnv.remove(environmentId)
                persistedBaselineBytesByEnv.remove(environmentId)
                becamePartial = true
            }
            paginationDirty = true
            catchupGuard.recordMutation(environmentId)
            cardsPublishJob?.isActive == true || environmentId in resettingCardEnvs
        }
        if (becamePartial) {
            cardsCursorByEnv.remove(environmentId)
            onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        }
        if (deferToPendingPublish) schedulePublishCards() else flushCardsNow(forceIfDirtyOnly = true)
        if (pages.any { !it.parentThreadId.isNullOrBlank() }) _threadsListMetadata.notifyChanged()
    }

    fun handleProjectsFrame(environmentId: String, root: JSONObject) {
        val arr = root.optJSONArray("projects") ?: return
        val parsed = LiveGoatCoreClientCardsPolicy.parseProjectsPayload(arr)
        val updatedProjectsByScopedId = LinkedHashMap<String, String>()
        synchronized(cardsLock) {
            projectNamesByEnv[environmentId] = parsed.namesById
            projectRootsByEnv[environmentId] = parsed.rootsById
            projectsByEnv[environmentId] = parsed.records
            val envCards = cardsByEnv[environmentId]
            if (envCards != null) {
                for ((scopedId, summary) in envCards.entries.toList()) {
                    val pid = cardProjectIdByScopedId[scopedId] ?: continue
                    val resolvedTitle = parsed.namesById[pid] ?: continue
                    if (summary.projectName != resolvedTitle) {
                        envCards[scopedId] = summary.copy(projectName = resolvedTitle)
                        updatedProjectsByScopedId[scopedId] = resolvedTitle
                    }
                }
            }
        }
        _projectsVersion.value += 1L
        for ((scopedId, resolvedTitle) in updatedProjectsByScopedId) {
            threadFlows[scopedId]?.update { current ->
                if (current == null || current.projectName == resolvedTitle) current else current.copy(projectName = resolvedTitle)
            }
        }
        if (updatedProjectsByScopedId.isNotEmpty()) {
            synchronized(cardsLock) {
                cardsDirty = true
                catchupGuard.recordMutation(environmentId)
            }
            schedulePublishCards()
        }
        onFleetUpdated()
    }

    fun handleCardsReset(environmentId: String, root: JSONObject) {
        val remoteNodeId = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        val canonicalRemoteId = if (remoteNodeId.isNotEmpty()) {
            LiveGoatCoreClientProjections.canonicalizeMachineNodeId(remoteNodeId, localNodeIdMapProvider())
                ?: remoteNodeId
        } else {
            ""
        }
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            if (remoteNodeId.isEmpty()) {
                resettingCardEnvs.add(environmentId)
                partialCardEnvs.remove(environmentId)
                baselineOverflowEnvs.remove(environmentId)
                val removedKeys = cardsByEnv.remove(environmentId)?.keys.orEmpty()
                for (key in removedKeys) {
                    if (cardsByEnv.values.none { it.containsKey(key) }) cardProjectIdByScopedId.remove(key)
                }
                metadataByEnv.remove(environmentId)
                rawCardsByEnv.remove(environmentId)
                rawCardBytesByEnv.remove(environmentId)
                persistedBaselineBytesByEnv.remove(environmentId)
                cardPagesByEnv.remove(environmentId)
            } else {
                val removedKeys = HashSet<String>()
                cardsByEnv[environmentId]?.entries?.removeAll { (key, card) ->
                    val drop = card.environmentId == canonicalRemoteId || card.environmentId == remoteNodeId
                    if (drop) removedKeys.add(key)
                    drop
                }
                removedKeys.forEach { key ->
                    if (cardsByEnv.values.none { it.containsKey(key) }) cardProjectIdByScopedId.remove(key)
                    rawCardsByEnv[environmentId]?.remove(key)?.let { prev ->
                        val prevBytes = LiveGoatCoreClientCardsPolicy.utf8ByteLength(prev)
                        rawCardBytesByEnv[environmentId] = ((rawCardBytesByEnv[environmentId] ?: 0) - prevBytes).coerceAtLeast(0)
                    }
                }
                metadataByEnv[environmentId]?.entries?.removeAll { (_, meta) ->
                    meta.environmentId == canonicalRemoteId || meta.environmentId == remoteNodeId
                }
                cardPagesByEnv[environmentId]?.removeAll {
                    it.nodeId == remoteNodeId || it.nodeId == canonicalRemoteId
                }
            }
            cardsDirty = true
            metadataDirty = true
            paginationDirty = true
            catchupGuard.onCardsReset(environmentId, remoteNodeId)
        }
        if (remoteNodeId.isEmpty()) {
            cardsCursorByEnv.remove(environmentId)
            onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        } else {
            cardsCursorByEnv[environmentId]?.let { existing ->
                val updated = LiveGoatCoreClientCardMetadata.dropRemoteFromCardCursor(existing, remoteNodeId)
                cardsCursorByEnv[environmentId] = updated
                onCardsCursorUpdatedProvider()?.invoke(environmentId, updated)
            }
        }
        schedulePublishCards()
    }

    fun upsertCards(environmentId: String, cards: List<JSONObject>) {
        val defaultEnvName = workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name
            ?: workspaceFlow.value.activeEnvironmentName
            ?: environmentId
        val nowMs = clockMs()
        var settledThreadIds: ArrayList<String>? = null
        var anyDirty = false
        var newlyOverflowed = false
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            val envCards = cardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val envMeta = metadataByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            val projectRoots = projectRootsByEnv[environmentId].orEmpty()
            val localNodeMap = localNodeIdMapProvider()
            for (card in cards) {
                val parsed = LiveThreadCardParser.parseThreadCard(
                    environmentId = environmentId,
                    defaultEnvName = defaultEnvName,
                    projectNames = projectNames,
                    obj = card,
                    nowMs = nowMs,
                    localNodeIdToEnvId = localNodeMap,
                ) ?: continue
                if (parsed.first.environmentId.isNotBlank() && parsed.first.environmentId != environmentId) {
                    remoteCardHubByNodeId[parsed.first.environmentId] = environmentId to parsed.first.environmentName
                    val rawRemoteNode = card.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()?.takeIf { it.isNotEmpty() }
                    if (rawRemoteNode != null) {
                        remoteCardWireNodeIdByCanonicalId[parsed.first.environmentId] = rawRemoteNode
                    }
                }
                val isDirectCopy = parsed.first.environmentId == environmentId
                val shadowedByDirect = !isDirectCopy &&
                    cardsByEnv[parsed.first.environmentId]?.containsKey(parsed.first.id) == true
                val prevCard = envCards.put(parsed.first.id, parsed.first)
                val parsedMeta = LiveGoatCoreClientCardMetadata.parseCardMetadata(
                    transportEnvironmentId = environmentId,
                    scopedId = parsed.first.id,
                    cardEnvId = parsed.first.environmentId,
                    projectNames = projectNames,
                    projectRootsById = projectRoots,
                    obj = card,
                    nowMs = nowMs,
                    localNodeIdToEnvId = localNodeMap,
                )
                val prevMeta = envMeta.put(parsed.first.id, parsedMeta)
                if (!shadowedByDirect) {
                    if (prevCard != parsed.first) {
                        cardsDirty = true
                        anyDirty = true
                    }
                    if (prevMeta != parsedMeta) {
                        metadataDirty = true
                        anyDirty = true
                    }
                }
                if (environmentId !in partialCardEnvs && environmentId !in baselineOverflowEnvs) {
                    val envRaw = rawCardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
                    val rawStr = card.toString()
                    val prevBytes = envRaw.put(parsed.first.id, rawStr)?.let(LiveGoatCoreClientCardsPolicy::utf8ByteLength) ?: 0
                    val nextRawBytes = LiveGoatCoreClientCardsPolicy.utf8ByteLength(rawStr)
                    val prevEnvBytes = rawCardBytesByEnv[environmentId] ?: 0
                    val nextEnvBytes = prevEnvBytes - prevBytes + nextRawBytes
                    val totalRawBytes = rawCardBytesByEnv.values.sum() - prevEnvBytes + nextEnvBytes
                    if (envRaw.size > MAX_PERSISTED_BASELINE_CARDS ||
                        nextEnvBytes > MAX_PERSISTED_BASELINE_BYTES_PER_ENV ||
                        totalRawBytes > MAX_PERSISTED_BASELINE_BYTES_TOTAL
                    ) {
                        baselineOverflowEnvs.add(environmentId)
                        rawCardsByEnv.remove(environmentId)
                        rawCardBytesByEnv.remove(environmentId)
                        persistedBaselineBytesByEnv.remove(environmentId)
                        newlyOverflowed = true
                    } else {
                        rawCardBytesByEnv[environmentId] = nextEnvBytes
                    }
                }
                if (!shadowedByDirect) {
                    threadModels.card(parsed.first.id, card)
                    parsed.second?.let { cardProjectIdByScopedId[parsed.first.id] = it }
                    val pinOrderKey = card.optNonNullString("pinOrderKey").trim()
                        .ifEmpty { card.optNonNullString("orderKey").trim() }
                    if (pinOrderKey.isNotEmpty()) {
                        pinOrderKeyByScopedId[parsed.first.id] = pinOrderKey
                    } else if (!parsed.first.isPinned) {
                        pinOrderKeyByScopedId.remove(parsed.first.id)
                    }
                    if (!parsed.first.isRunning && threadFlows.containsKey(parsed.first.id)) {
                        (settledThreadIds ?: ArrayList<String>(4).also { settledThreadIds = it }).add(parsed.first.id)
                    }
                }
                val appliedSeq = card.optLong("appliedSeq", 0L)
                if (appliedSeq > 0L) latestSeqByThread.merge(parsed.first.id, appliedSeq, ::maxOf)
            }
            if (anyDirty) catchupGuard.recordMutation(environmentId)
        }
        if (newlyOverflowed) {
            onCardsCursorUpdatedProvider()?.invoke(environmentId, cardsCursorByEnv[environmentId])
        }
        settledThreadIds?.forEach { scopedId ->
            threadFlows[scopedId]?.update { current ->
                LiveGoatCoreClientCardsPolicy.settleThreadDetailSnapshot(current, nowMs)
            }
            streamingDeltaFlows[scopedId]?.value = ""
        }
        if (anyDirty) schedulePublishCards()
    }

    fun removeCard(transportEnvironmentId: String, cardEnvironmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(cardEnvironmentId, rawThreadId)
        val removed = synchronized(cardsLock) {
            val r1 = cardsByEnv[transportEnvironmentId]?.remove(scopedId) != null
            val r2 = metadataByEnv[transportEnvironmentId]?.remove(scopedId) != null
            rawCardsByEnv[transportEnvironmentId]?.remove(scopedId)?.let { prev ->
                val prevBytes = LiveGoatCoreClientCardsPolicy.utf8ByteLength(prev)
                rawCardBytesByEnv[transportEnvironmentId] =
                    ((rawCardBytesByEnv[transportEnvironmentId] ?: 0) - prevBytes).coerceAtLeast(0)
            }
            if (cardsByEnv.values.none { it.containsKey(scopedId) }) {
                cardProjectIdByScopedId.remove(scopedId)
                threadModels.remove(scopedId)
            }
            if (r1) cardsDirty = true
            if (r2) metadataDirty = true
            if (r1 || r2) catchupGuard.recordMutation(transportEnvironmentId)
            r1 || r2
        }
        if (removed) schedulePublishCards()
    }

    fun updateCardFromThreadEvents(
        environmentId: String,
        scopedId: String,
        runningOverride: Boolean?,
        excerptOverride: String?,
        eventTsMs: Long,
    ) {
        var changed = false
        val nowMs = clockMs()
        synchronized(cardsLock) {
            for ((bucketEnv, envCards) in cardsByEnv) {
                val existing = envCards[scopedId] ?: continue
                val updated = LiveGoatCoreClientCardsPolicy.applyThreadEventToCard(
                    existing = existing,
                    runningOverride = runningOverride,
                    excerptOverride = excerptOverride,
                    eventTsMs = eventTsMs,
                    nowMs = nowMs,
                )
                if (updated != existing) {
                    envCards[scopedId] = updated
                    cardsDirty = true
                    catchupGuard.recordMutation(bucketEnv)
                    changed = true
                }
            }
        }
        if (changed) schedulePublishCards()
    }

    fun applyNotificationDismissedToCard(environmentId: String, scopedId: String, reason: String, openAsks: Int) {
        var cardsChanged = false
        synchronized(cardsLock) {
            for ((bucketEnv, envCards) in cardsByEnv) {
                val existing = envCards[scopedId] ?: continue
                val updated = when (reason) {
                    "thread_read" -> existing.copy(unreadCount = 0)
                    "request_resolved" -> if (openAsks == 0) existing.copy(needsAttention = false) else existing
                    else -> existing
                }
                if (updated != existing) {
                    envCards[scopedId] = updated
                    cardsDirty = true
                    catchupGuard.recordMutation(bucketEnv)
                    cardsChanged = true
                }
            }
        }
        if (cardsChanged) schedulePublishCards()
    }

    private fun schedulePublishCards() {
        val scope = coalesceScope
        if (scope == null) {
            val deferredByReset = synchronized(cardsLock) { resettingCardEnvs.isNotEmpty() }
            if (!deferredByReset) flushCardsNow(forceIfDirtyOnly = true)
            return
        }
        synchronized(cardsLock) {
            if (cardsPublishJob?.isActive == true) return
            val delayMs = if (resettingCardEnvs.isNotEmpty()) {
                maxOf(cardsPublishDebounceMs, RESET_BURST_PUBLISH_DEBOUNCE_MS)
            } else {
                cardsPublishDebounceMs
            }
            cardsPublishJob = scope.launch {
                if (coalesceYieldOnly) yield() else if (delayMs > 0L) delay(delayMs)
                flushCardsNow(forceIfDirtyOnly = true)
            }
        }
    }

    internal fun flushCardsNow(
        forceIfDirtyOnly: Boolean = true,
        waitForInFlightPublish: Boolean = false,
    ) {
        var doCards = false
        var doMeta = false
        var doPagination = false
        var snapshotGen = 0L
        var rawCards: List<ThreadSummary> = emptyList()
        var allMeta: LinkedHashMap<String, ThreadListItemMetadata>? = null
        var nextPage: ProjectCardPageRecord? = null
        synchronized(cardsLock) {
            cardsPublishJob?.cancel()
            cardsPublishJob = null
            if (forceIfDirtyOnly && !cardsDirty && !metadataDirty && !paginationDirty) {
                doCards = false; doMeta = false; doPagination = false
            } else {
                doCards = cardsDirty || !forceIfDirtyOnly
                doMeta = metadataDirty || doCards
                doPagination = paginationDirty || doCards
                cardsDirty = false; metadataDirty = false; paginationDirty = false
                snapshotGen = ++cardsSnapshotGen
                catchupGuard.onPublishStarted(snapshotGen)
                if (doCards || doMeta) {
                    val (deduped, meta) = LiveGoatCoreClientCardsPolicy.dedupCardsAndMetadata(
                        cardsByEnv = cardsByEnv,
                        metadataByEnv = metadataByEnv,
                        includeMetadata = doMeta,
                    )
                    if (doCards) rawCards = deduped
                    allMeta = meta
                }
                if (doPagination) {
                    nextPage = cardPagesByEnv.values.firstNotNullOfOrNull { list ->
                        list.firstOrNull { it.remaining > 0 && !it.before.isNullOrBlank() }
                    }
                }
            }
        }
        if (!doCards && !doMeta && !doPagination) {
            if (waitForInFlightPublish) synchronized(cardsPublishLock) {}
            return
        }
        var published = false
        try {
            val nextCursor = ThreadPageCursor(nextCursor = nextPage?.before, hasMore = nextPage != null)
            val sorted = if (doCards) {
                rawCards.sortedWith(compareByDescending<ThreadSummary> { it.isPinned }.thenByDescending { it.updatedEpochMs })
            } else null
            synchronized(cardsPublishLock) {
                if (sorted != null) {
                    if (snapshotGen >= lastPublishedCardsGen) {
                        lastPublishedCardsGen = snapshotGen
                        catchupGuard.recordPublish(clockMs())
                        val applyPagination = doPagination && snapshotGen >= lastPublishedPaginationGen
                        if (applyPagination) lastPublishedPaginationGen = snapshotGen
                        publishCardsCount.incrementAndGet()
                        val metaChanged = allMeta != null && snapshotGen >= lastPublishedMetaGen && latestThreadsListMetadata != allMeta
                        if (metaChanged) {
                            lastPublishedMetaGen = snapshotGen
                            latestThreadsListMetadata = allMeta!!
                        }
                        var workspaceSliceChanged = false
                        workspaceFlow.update { current ->
                            val nextCacheSummary = current.cacheSummary.copy(
                                cachedThreadsCount = sorted.size,
                                durableMetadataPreserved = true,
                            )
                            val targetPagination = if (applyPagination) nextCursor else current.threadPagination
                            // ThreadsViewModel.workspaceSliceFlow drops cacheSummary-only updates; reset per CAS retry.
                            workspaceSliceChanged = current.threads != sorted || current.threadPagination != targetPagination
                            if (!workspaceSliceChanged && current.cacheSummary == nextCacheSummary) current else {
                                current.copy(threads = sorted, cacheSummary = nextCacheSummary, threadPagination = targetPagination)
                            }
                        }
                        if (metaChanged && !workspaceSliceChanged) _threadsListMetadata.notifyChanged()
                    }
                } else {
                    if (doMeta && allMeta != null && snapshotGen >= lastPublishedMetaGen && latestThreadsListMetadata != allMeta) {
                        lastPublishedMetaGen = snapshotGen
                        latestThreadsListMetadata = allMeta!!
                        _threadsListMetadata.notifyChanged()
                    }
                    if (doPagination && snapshotGen >= lastPublishedPaginationGen) {
                        lastPublishedPaginationGen = snapshotGen
                        workspaceFlow.update { current ->
                            if (current.threadPagination == nextCursor) current else current.copy(threadPagination = nextCursor)
                        }
                    }
                }
            }
            published = true
        } finally {
            if (!published) synchronized(cardsLock) { catchupGuard.onPublishAborted(snapshotGen) }
        }
        val readyCaughtUpEnvs = synchronized(cardsLock) { catchupGuard.onPublishCompleted(snapshotGen) }
        if (readyCaughtUpEnvs.isNotEmpty()) {
            val callback = onCardsCaughtUpProvider()
            if (callback != null) readyCaughtUpEnvs.forEach(callback)
        }
    }

    internal fun mergeCardsCursorDelta(existingJson: String?, deltaCursor: JSONObject): String =
        LiveGoatCoreClientCardsPolicy.mergeCardsCursorDelta(existingJson, deltaCursor)

    companion object {
        private const val RESET_BURST_PUBLISH_DEBOUNCE_MS: Long = 250L
        private const val MAX_PERSISTED_BASELINE_CARDS: Int = 256
        private const val MAX_PERSISTED_BASELINE_BYTES_PER_ENV: Int = 256 * 1024
        private const val MAX_PERSISTED_BASELINE_BYTES_TOTAL: Int = 512 * 1024
        internal const val CAPABILITY_PUSH_V1: String = LiveGoatCoreClientCardsPolicy.CAPABILITY_PUSH_V1
        internal const val DEFAULT_PUSH_COALESCE_MS: Int = LiveGoatCoreClientCardsPolicy.DEFAULT_PUSH_COALESCE_MS

        internal fun shouldIncludeRemoteCards(environmentId: String, activeEnvironmentId: String?, pairedHostIds: Collection<String>): Boolean =
            LiveGoatCoreClientCardsPolicy.shouldIncludeRemoteCards(environmentId, activeEnvironmentId, pairedHostIds)

        internal fun shouldSubscribeFullFleet(environmentId: String, activeEnvironmentId: String?, pairedHostIds: Collection<String>): Boolean =
            LiveGoatCoreClientCardsPolicy.shouldSubscribeFullFleet(environmentId, activeEnvironmentId, pairedHostIds)

        internal fun buildSetPushFrameIfSupported(hostCapabilities: Set<String>, coalesceMs: Int = DEFAULT_PUSH_COALESCE_MS): JSONObject? =
            LiveGoatCoreClientCardsPolicy.buildSetPushFrameIfSupported(hostCapabilities, coalesceMs)
    }
}
