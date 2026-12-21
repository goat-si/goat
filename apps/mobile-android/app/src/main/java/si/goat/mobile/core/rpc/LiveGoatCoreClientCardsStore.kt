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
    private var paginationDirty = false
    private var cardsSnapshotGen = 0L
    private var lastPublishedCardsGen = 0L
    private var lastPublishedPaginationGen = 0L
    private var cardsPublishJob: Job? = null

    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()
    private val metadataByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadListItemMetadata>>()
    private val rawCardsByEnv = LinkedHashMap<String, LinkedHashMap<String, String>>()
    private val rawCardBytesByEnv = LinkedHashMap<String, Int>()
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

    internal val publishCardsCount = AtomicLong(0L)

    private val _projectsVersion = MutableStateFlow(0L)
    val projectsVersion: StateFlow<Long> = _projectsVersion

    private val _threadsListMetadata = MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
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
            if (environmentId in partialCardEnvs || environmentId in baselineOverflowEnvs) return@synchronized null
            if (cardPagesByEnv[environmentId]?.any { it.remaining > 0 } == true) return@synchronized null
            rawCardsByEnv[environmentId]?.values?.toList()
        } ?: return null
        val sb = StringBuilder(cursor.length + 64 + snapshot.sumOf { it.length + 1 })
        sb.append("{\"cursor\":").append(cursorObj.toString()).append(",\"cards\":[")
        for (idx in snapshot.indices) {
            if (idx > 0) sb.append(',')
            sb.append(snapshot[idx])
        }
        sb.append("]}")
        return sb.toString()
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
        cardsCursorByEnv[environmentId] = cursorStr
        return cursorStr
    }

    fun hasAuthoritativeCards(): Boolean = synchronized(cardsLock) { authoritativeCardEnvs.isNotEmpty() }

    fun remoteCardHub(nodeId: String): Pair<String, String>? = remoteCardHubByNodeId[nodeId]

    fun remoteCardWireNodeId(canonicalNodeId: String): String? = remoteCardWireNodeIdByCanonicalId[canonicalNodeId]

    fun cardPagesFor(environmentId: String? = null, projectKey: String? = null): List<ProjectCardPageRecord> =
        synchronized(cardsLock) {
            cardPagesByEnv.values.flatten().filter { page ->
                val envMatch = environmentId == null || page.environmentId == environmentId || page.nodeId == environmentId
                val projTitle = page.projectId?.let { projectNamesByEnv[page.environmentId]?.get(it) }
                val projMatch = projectKey == null || page.projectId == projectKey ||
                    (projTitle != null && projTitle.equals(projectKey, ignoreCase = true))
                envMatch && projMatch
            }
        }

    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> =
        synchronized(cardsLock) { projectsByEnv[environmentId].orEmpty() }

    fun allProjects(): List<Pair<String, LiveProjectRecord>> = synchronized(cardsLock) {
        projectsByEnv.flatMap { (envId, list) -> list.map { envId to it } }
    }

    fun allNewTaskProjects(): List<NewTaskProject> = synchronized(cardsLock) {
        projectsByEnv.flatMap { (envId, list) ->
            list.map { proj ->
                NewTaskProject(
                    id = proj.id,
                    environmentId = envId,
                    title = proj.title,
                    workspaceRoot = proj.workspaceRoot,
                    isArchived = proj.archived,
                )
            }
        }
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
        }
        flushCardsNow(forceIfDirtyOnly = true)
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        val needsFlush = synchronized(cardsLock) {
            val wasResetting = resettingCardEnvs.remove(environmentId)
            wasResetting && (cardsDirty || paginationDirty)
        }
        if (needsFlush) schedulePublishCards()
    }

    fun clearEnvironment(environmentId: String) {
        synchronized(cardsLock) {
            authoritativeCardEnvs.remove(environmentId)
            resettingCardEnvs.remove(environmentId)
            partialCardEnvs.remove(environmentId)
            baselineOverflowEnvs.remove(environmentId)
            cardsByEnv.remove(environmentId)?.keys?.forEach(cardProjectIdByScopedId::remove)
            metadataByEnv.remove(environmentId)
            rawCardsByEnv.remove(environmentId)
            rawCardBytesByEnv.remove(environmentId)
            cardPagesByEnv.remove(environmentId)
            projectNamesByEnv.remove(environmentId)
            projectRootsByEnv.remove(environmentId)
            projectsByEnv.remove(environmentId)
            cardsDirty = true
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
        if (remoteNode.isEmpty()) {
            if (isPartial) {
                cardsCursorByEnv.remove(environmentId)
                onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
            } else {
                root.optJSONObject("cursor")?.let { cursorObj ->
                    val updated = if (isDelta) {
                        mergeCardsCursorDelta(cardsCursorByEnv[environmentId], cursorObj)
                    } else {
                        cursorObj.toString()
                    }
                    cardsCursorByEnv[environmentId] = updated
                    onCardsCursorUpdatedProvider()?.invoke(environmentId, updated)
                }
            }
        }
        val count = synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            resettingCardEnvs.remove(environmentId)
            cardsByEnv[environmentId]?.size ?: 0
        }
        GoatCoreLog.i("Cards caught up env=$environmentId count=$count partial=$isPartial")
        flushCardsNow(forceIfDirtyOnly = true, waitForInFlightPublish = true)
        onCardsCaughtUpProvider()?.invoke(environmentId)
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
                becamePartial = true
            }
            paginationDirty = true
            cardsPublishJob?.isActive == true || environmentId in resettingCardEnvs
        }
        if (becamePartial) {
            cardsCursorByEnv.remove(environmentId)
            onCardsCursorUpdatedProvider()?.invoke(environmentId, null)
        }
        if (deferToPendingPublish) schedulePublishCards() else flushCardsNow(forceIfDirtyOnly = true)
    }

    fun handleProjectsFrame(environmentId: String, root: JSONObject) {
        val arr = root.optJSONArray("projects") ?: return
        val map = LinkedHashMap<String, String>(arr.length())
        val roots = LinkedHashMap<String, String>(arr.length())
        val records = ArrayList<LiveProjectRecord>(arr.length())
        for (i in 0 until arr.length()) {
            val proj = arr.optJSONObject(i) ?: continue
            val id = proj.optNonNullString("id").trim()
            if (id.isEmpty()) continue
            val workspaceRoot = proj.optNonNullString("workspaceRoot").trim()
            val title = proj.optNonNullString("title").trim()
                .ifEmpty { proj.optNonNullString("name").trim() }
                .ifEmpty { LiveGoatCoreClientProjections.lastPathSegment(workspaceRoot).orEmpty() }
            if (title.isNotEmpty()) map[id] = title
            if (workspaceRoot.isNotEmpty()) roots[id] = workspaceRoot
            records.add(
                LiveProjectRecord(
                    id = id,
                    title = title.ifEmpty { id },
                    workspaceRoot = workspaceRoot,
                    pinned = proj.optBoolean("pinned", proj.optNonNullString("pinnedAt").isNotBlank()),
                    archived = proj.optBoolean("archived", proj.optNonNullString("archivedAt").isNotBlank()),
                ),
            )
        }
        val updatedProjectsByScopedId = LinkedHashMap<String, String>()
        synchronized(cardsLock) {
            projectNamesByEnv[environmentId] = map
            projectRootsByEnv[environmentId] = roots
            projectsByEnv[environmentId] = records
            val envCards = cardsByEnv[environmentId]
            if (envCards != null) {
                for ((scopedId, summary) in envCards.entries.toList()) {
                    val pid = cardProjectIdByScopedId[scopedId] ?: continue
                    val resolvedTitle = map[pid] ?: continue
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
            synchronized(cardsLock) { cardsDirty = true }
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
                cardsByEnv.remove(environmentId)?.keys?.forEach(cardProjectIdByScopedId::remove)
                metadataByEnv.remove(environmentId)
                rawCardsByEnv.remove(environmentId)
                rawCardBytesByEnv.remove(environmentId)
                cardPagesByEnv.remove(environmentId)
            } else {
                val removedKeys = HashSet<String>()
                cardsByEnv[environmentId]?.entries?.removeAll { (key, card) ->
                    val drop = card.environmentId == canonicalRemoteId || card.environmentId == remoteNodeId
                    if (drop) removedKeys.add(key)
                    drop
                }
                removedKeys.forEach { key ->
                    cardProjectIdByScopedId.remove(key)
                    rawCardsByEnv[environmentId]?.remove(key)?.let { prev ->
                        rawCardBytesByEnv[environmentId] = ((rawCardBytesByEnv[environmentId] ?: 0) - prev.length).coerceAtLeast(0)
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
            paginationDirty = true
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
                envCards[parsed.first.id] = parsed.first
                envMeta[parsed.first.id] = LiveGoatCoreClientCardMetadata.parseCardMetadata(
                    transportEnvironmentId = environmentId,
                    scopedId = parsed.first.id,
                    cardEnvId = parsed.first.environmentId,
                    projectNames = projectNames,
                    projectRootsById = projectRoots,
                    obj = card,
                    nowMs = nowMs,
                    localNodeIdToEnvId = localNodeMap,
                )
                if (environmentId !in partialCardEnvs && environmentId !in baselineOverflowEnvs) {
                    val envRaw = rawCardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
                    val rawStr = card.toString()
                    val prevLen = envRaw.put(parsed.first.id, rawStr)?.length ?: 0
                    val nextBytes = (rawCardBytesByEnv[environmentId] ?: 0) - prevLen + rawStr.length
                    if (envRaw.size > MAX_PERSISTED_BASELINE_CARDS || nextBytes > MAX_PERSISTED_BASELINE_BYTES) {
                        baselineOverflowEnvs.add(environmentId)
                        rawCardsByEnv.remove(environmentId)
                        rawCardBytesByEnv.remove(environmentId)
                    } else {
                        rawCardBytesByEnv[environmentId] = nextBytes
                    }
                }
                threadModels.card(parsed.first.id, card)
                val appliedSeq = card.optLong("appliedSeq", 0L)
                if (appliedSeq > 0L) latestSeqByThread.merge(parsed.first.id, appliedSeq, ::maxOf)
                val pinOrderKey = card.optNonNullString("pinOrderKey").trim()
                    .ifEmpty { card.optNonNullString("orderKey").trim() }
                if (pinOrderKey.isNotEmpty()) {
                    pinOrderKeyByScopedId[parsed.first.id] = pinOrderKey
                } else if (!parsed.first.isPinned) {
                    pinOrderKeyByScopedId.remove(parsed.first.id)
                }
                parsed.second?.let { cardProjectIdByScopedId[parsed.first.id] = it }
                if (!parsed.first.isRunning && threadFlows.containsKey(parsed.first.id)) {
                    (settledThreadIds ?: ArrayList<String>(4).also { settledThreadIds = it }).add(parsed.first.id)
                }
            }
            if (cards.isNotEmpty()) cardsDirty = true
        }
        settledThreadIds?.forEach { scopedId ->
            threadFlows[scopedId]?.update { current ->
                if (current == null) return@update null
                val hasOpenBoundary = current.runBoundaries.any { it.finishedAtEpochMs == null }
                val hasStreamingItem = current.items.any { it.isStreaming || it.id.startsWith("stream-") }
                if (!current.isStreaming && !hasOpenBoundary && !hasStreamingItem) {
                    current
                } else {
                    current.copy(
                        isStreaming = false,
                        runBoundaries = current.runBoundaries.map { b ->
                            if (b.finishedAtEpochMs == null) b.copy(finishedAtEpochMs = nowMs) else b
                        },
                        items = current.items
                            .filterNot { it.id.startsWith("stream-") }
                            .map { if (it.isStreaming) it.copy(isStreaming = false) else it },
                    )
                }
            }
            streamingDeltaFlows[scopedId]?.value = ""
        }
        schedulePublishCards()
    }

    fun removeCard(transportEnvironmentId: String, cardEnvironmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(cardEnvironmentId, rawThreadId)
        val removed = synchronized(cardsLock) {
            val r1 = cardsByEnv[transportEnvironmentId]?.remove(scopedId) != null
            val r2 = metadataByEnv[transportEnvironmentId]?.remove(scopedId) != null
            cardProjectIdByScopedId.remove(scopedId)
            rawCardsByEnv[transportEnvironmentId]?.remove(scopedId)?.let { prev ->
                rawCardBytesByEnv[transportEnvironmentId] =
                    ((rawCardBytesByEnv[transportEnvironmentId] ?: 0) - prev.length).coerceAtLeast(0)
            }
            threadModels.remove(scopedId)
            if (r1 || r2) cardsDirty = true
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
            val envCards = cardsByEnv[environmentId] ?: return
            val existing = envCards[scopedId] ?: return
            val nextRunning = runningOverride ?: existing.isRunning
            val nextStatus = when {
                runningOverride == true -> ThreadListStatus.WORKING
                runningOverride == false && (existing.threadStatus == ThreadListStatus.WORKING || existing.threadStatus == ThreadListStatus.WAITING) ->
                    if (existing.needsAttention) ThreadListStatus.APPROVAL else ThreadListStatus.READY
                else -> existing.threadStatus
            }
            val nextExcerpt = excerptOverride?.takeIf { it.isNotBlank() } ?: existing.lastMessagePreview
            val nextUpdated = maxOf(existing.updatedEpochMs, eventTsMs)
            val updated = existing.copy(
                isRunning = nextRunning,
                threadStatus = nextStatus,
                lastMessagePreview = nextExcerpt,
                updatedEpochMs = nextUpdated,
                updatedRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(nextUpdated, nowMs),
                activeRunStartedAtMs = if (nextRunning) existing.activeRunStartedAtMs ?: eventTsMs else null,
                workingDurationLabel = if (nextRunning) existing.workingDurationLabel else null,
            )
            if (updated != existing) {
                envCards[scopedId] = updated
                cardsDirty = true
                changed = true
            }
        }
        if (changed) schedulePublishCards()
    }

    fun applyNotificationDismissedToCard(environmentId: String, scopedId: String, reason: String, openAsks: Int) {
        var cardsChanged = false
        synchronized(cardsLock) {
            val envCards = cardsByEnv[environmentId]
            val existing = envCards?.get(scopedId)
            if (existing != null) {
                val updated = when (reason) {
                    "thread_read" -> existing.copy(unreadCount = 0)
                    "request_resolved" -> if (openAsks == 0) existing.copy(needsAttention = false) else existing
                    else -> existing
                }
                if (updated != existing) {
                    envCards[scopedId] = updated
                    cardsDirty = true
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
        var doPagination = false
        var snapshotGen = 0L
        var rawCards: List<ThreadSummary> = emptyList()
        var allMeta: LinkedHashMap<String, ThreadListItemMetadata>? = null
        var nextPage: ProjectCardPageRecord? = null
        synchronized(cardsLock) {
            cardsPublishJob?.cancel()
            cardsPublishJob = null
            if (forceIfDirtyOnly && !cardsDirty && !paginationDirty) {
                // Fence on cardsPublishLock outside cardsLock if requested so any concurrent
                // publish job finishes writing workspaceFlow before callers read it.
                doCards = false
                doPagination = false
            } else {
                doCards = cardsDirty
                doPagination = paginationDirty || doCards
                cardsDirty = false
                paginationDirty = false
                snapshotGen = ++cardsSnapshotGen
                if (doCards) {
                    val totalCards = cardsByEnv.values.sumOf { it.size }
                    val cardsList = ArrayList<ThreadSummary>(totalCards)
                    for (envMap in cardsByEnv.values) cardsList.addAll(envMap.values)
                    rawCards = cardsList
                    val meta = LinkedHashMap<String, ThreadListItemMetadata>(totalCards)
                    for (envMap in metadataByEnv.values) meta.putAll(envMap)
                    allMeta = meta
                }
                if (doPagination) {
                    nextPage = cardPagesByEnv.values.firstNotNullOfOrNull { list ->
                        list.firstOrNull { it.remaining > 0 && !it.before.isNullOrBlank() }
                    }
                }
            }
        }
        if (!doCards && !doPagination) {
            if (waitForInFlightPublish) {
                synchronized(cardsPublishLock) { /* wait for any in-flight workspaceFlow update */ }
            }
            return
        }
        val nextCursor = ThreadPageCursor(nextCursor = nextPage?.before, hasMore = nextPage != null)
        val sorted = if (doCards) {
            rawCards.sortedWith(
                compareByDescending<ThreadSummary> { it.isPinned }.thenByDescending { it.updatedEpochMs },
            )
        } else {
            null
        }
        synchronized(cardsPublishLock) {
            if (sorted != null) {
                if (snapshotGen < lastPublishedCardsGen) return
                lastPublishedCardsGen = snapshotGen
                val applyPagination = doPagination && snapshotGen >= lastPublishedPaginationGen
                if (applyPagination) lastPublishedPaginationGen = snapshotGen
                publishCardsCount.incrementAndGet()
                val metaSnapshot = allMeta ?: emptyMap()
                if (_threadsListMetadata.value != metaSnapshot) _threadsListMetadata.value = metaSnapshot
                workspaceFlow.update { current ->
                    val nextCacheSummary = current.cacheSummary.copy(
                        cachedThreadsCount = sorted.size,
                        durableMetadataPreserved = true,
                    )
                    val targetPagination = if (applyPagination) nextCursor else current.threadPagination
                    if (current.threads == sorted &&
                        current.cacheSummary == nextCacheSummary &&
                        current.threadPagination == targetPagination
                    ) {
                        current
                    } else {
                        current.copy(
                            threads = sorted,
                            cacheSummary = nextCacheSummary,
                            threadPagination = targetPagination,
                        )
                    }
                }
            } else if (doPagination) {
                if (snapshotGen < lastPublishedPaginationGen) return
                lastPublishedPaginationGen = snapshotGen
                workspaceFlow.update { current ->
                    if (current.threadPagination == nextCursor) current else current.copy(threadPagination = nextCursor)
                }
            }
        }
    }

    private fun mergeCardsCursorDelta(existingJson: String?, deltaCursor: JSONObject): String {
        val base = existingJson?.let { runCatching { JSONObject(it) }.getOrNull() }
            ?: return deltaCursor.toString()
        deltaCursor.optJSONObject("local")?.let { base.put("local", it) }
        val deltaRemotes = deltaCursor.optJSONArray("remotes")
        if (deltaRemotes != null) {
            val merged = LinkedHashMap<String, JSONObject>()
            val existingRemotes = base.optJSONArray("remotes")
            if (existingRemotes != null) {
                for (i in 0 until existingRemotes.length()) {
                    val o = existingRemotes.optJSONObject(i) ?: continue
                    val nid = o.optNonNullString("nodeId").trim()
                    if (nid.isNotEmpty()) merged[nid] = o
                }
            }
            for (i in 0 until deltaRemotes.length()) {
                val o = deltaRemotes.optJSONObject(i) ?: continue
                val nid = o.optNonNullString("nodeId").trim()
                if (nid.isNotEmpty()) merged[nid] = o
            }
            val arr = JSONArray()
            merged.values.forEach(arr::put)
            base.put("remotes", arr)
        }
        return base.toString()
    }

    companion object {
        /** Matches RN `CARD_UPDATE_BATCH_MS = 250` during active reset bursts so 10k-card streams never sort every 48ms. */
        private const val RESET_BURST_PUBLISH_DEBOUNCE_MS: Long = 250L
        private const val MAX_PERSISTED_BASELINE_CARDS: Int = 512
        private const val MAX_PERSISTED_BASELINE_BYTES: Int = 1_048_576
    }
}
