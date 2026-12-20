package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

/**
 * Host-authoritative metadata retained per [InboxItem.id] from `HostFrame::Inbox` so Path 5
 * (`respondToInboxItem` / `answerInboxQuestion`) dispatches exact `ClientFrame::ResolveRequest`
 * payloads (`threadId`, `requestId`, `outcome`, `optionId`, `answers`).
 */
internal data class InboxResolutionMeta(
    val itemId: String,
    val environmentId: String,
    val threadId: String,
    val requestId: String,
    val source: String,
    val rawKind: String = "",
    val firstQuestionId: String?,
    val options: List<Pair<String, String>>,
    val optionConsequences: Map<String, String> = emptyMap(),
    val recommended: String? = null,
    val questions: List<InboxQuestion> = emptyList(),
    val responseCapability: InboxResponseCapability = InboxResponseCapability.LIVE,
    val approvalRequestKind: InboxApprovalRequestKind? = null,
    val approvalReason: String? = null,
    val routing: InboxRouting = InboxRouting(),
    val routedToAgent: Boolean = false,
    val handoffKind: InboxHandoffKind = InboxHandoffKind.STEP,
    val handoffLocation: String? = null,
    val secretKind: InboxSecretKind = InboxSecretKind.SECRET,
    val secretPlaceholder: String? = null,
    val secretPendingHandoff: Boolean = false,
    val remoteMachineNodeId: String? = null,
    val remoteMachineName: String? = null,
)

/**
 * Decodes real `goat2-contracts` `HostFrame` subscription frames (`phone_hello`, `projects`,
 * `cards_reset`, `card_changed`, `cards_changed`, `card_removed`, `cards_caught_up`, `inbox`,
 * `fleet`, `fleet_summary`, `fleet_delta`, `host_status`, `thread_reset`, `thread_event`,
 * `thread_event_batch`, `thread_caught_up`, `error`) arriving over the live Pen WebSocket and
 * projects them into [WorkspaceSnapshot] and [ThreadDetailSnapshot].
 */
internal data class LiveProjectRecord(
    val id: String,
    val title: String,
    val workspaceRoot: String,
    val pinned: Boolean = false,
    val archived: Boolean = false,
)

internal class LiveGoatCoreClientFrames(
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val defaultThreadSnapshot: (String) -> ThreadDetailSnapshot,
    private val isConnected: (String) -> Boolean,
    private val onPhoneHelloConnected: (String, String) -> Unit = { _, _ -> },
    private val onFleetUpdated: () -> Unit = {},
    private val onThreadReset: (String) -> Unit = {},
    private val clockMs: () -> Long,
) {
    private val cardsLock = Any()
    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()
    private val metadataByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadListItemMetadata>>()
    private val cardPagesByEnv = LinkedHashMap<String, MutableList<ProjectCardPageRecord>>()
    private val projectNamesByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectRootsByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectsByEnv = LinkedHashMap<String, List<LiveProjectRecord>>()
    private val cardProjectIdByScopedId = LinkedHashMap<String, String>()
    private val _projectsVersion = MutableStateFlow(0L)
    val projectsVersion: kotlinx.coroutines.flow.StateFlow<Long> = _projectsVersion
    private val _fleetVersion = MutableStateFlow(0L)
    val fleetVersion: kotlinx.coroutines.flow.StateFlow<Long> = _fleetVersion
    private val _threadsListMetadata = MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
    val threadsListMetadata: kotlinx.coroutines.flow.StateFlow<Map<String, ThreadListItemMetadata>> = _threadsListMetadata
    private val _phoneCapabilities = MutableStateFlow<Map<String, LibraryPhoneCapabilities>>(emptyMap())
    val phoneCapabilities: kotlinx.coroutines.flow.StateFlow<Map<String, LibraryPhoneCapabilities>> = _phoneCapabilities

    private val cardsCursorByEnv = ConcurrentHashMap<String, String>()
    private val threadCursorByScopedId = ConcurrentHashMap<String, String>()
    private val memoryStatusByEnv = ConcurrentHashMap<String, MemoryStatus>()
    private val hostSettingsByEnv = ConcurrentHashMap<String, JSONObject>()
    private val hostCapabilitiesByEnv = ConcurrentHashMap<String, Set<String>>()
    private val hostArtifactsEnabledByEnv = ConcurrentHashMap<String, Boolean>()
    private val listPageSubIds = ConcurrentHashMap.newKeySet<String>()

    fun markListPageSubId(subId: String) {
        if (subId.isNotBlank()) listPageSubIds.add(subId)
    }

    fun cardsCursorFor(environmentId: String): String? = cardsCursorByEnv[environmentId]

    fun threadCursorFor(scopedThreadId: String): String? = threadCursorByScopedId[scopedThreadId]

    fun memoryStatusFor(environmentId: String): MemoryStatus? = memoryStatusByEnv[environmentId]

    fun hostSettingsFor(environmentId: String): JSONObject? = hostSettingsByEnv[environmentId]

    fun hostSupportsCapability(environmentId: String, capability: String): Boolean =
        hostCapabilitiesByEnv[environmentId]?.contains(capability) == true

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
        }
        publishCards()
    }

    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> =
        synchronized(cardsLock) { projectsByEnv[environmentId].orEmpty() }

    fun allProjects(): List<Pair<String, LiveProjectRecord>> = synchronized(cardsLock) {
        projectsByEnv.flatMap { (envId, list) -> list.map { envId to it } }
    }

    private val inboxLock = Any()
    private val inboxByEnv = LinkedHashMap<String, List<InboxItem>>()
    private val inboxMetaById = ConcurrentHashMap<String, InboxResolutionMeta>()
    private val threadRequestTargets = ConcurrentHashMap<String, Pair<String, String>>()
    private val askQuestionIds = ConcurrentHashMap<String, String>()
    private val pendingInboxParts = LinkedHashMap<String, PendingInboxParts>()

    val botRoster = LiveBotRosterFrames(workspaceFlow)
    val fleetState = LiveGoatCoreClientFleetState(clockMs)
    val usageAndCatalog = LiveGoatCoreClientUsageAndCatalog(clockMs)

    val threadModels = LiveThreadModels(usageAndCatalog, threadFlows)

    private data class PendingInboxParts(
        val snapshotId: String,
        var nextIndex: Int,
        val items: MutableList<JSONObject>,
    )

    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = inboxMetaById[itemId]

    fun hasAuthoritativeInbox(): Boolean = synchronized(inboxLock) { inboxByEnv.isNotEmpty() }

    fun recordThreadRequestTarget(requestId: String, environmentId: String, rawThreadId: String) {
        if (requestId.isNotBlank() && environmentId.isNotBlank() && rawThreadId.isNotBlank()) {
            threadRequestTargets[requestId] = environmentId to rawThreadId
        }
    }

    fun threadRequestTarget(requestId: String): Pair<String, String>? = threadRequestTargets[requestId]

    fun recordAskQuestionId(askId: String, questionId: String) {
        if (askId.isNotBlank() && questionId.isNotBlank()) {
            askQuestionIds[askId] = questionId
        }
    }

    fun askQuestionId(askId: String): String? = askQuestionIds[askId]

    fun clearEnvironment(environmentId: String) {
        synchronized(cardsLock) {
            cardsByEnv.remove(environmentId)?.keys?.forEach(cardProjectIdByScopedId::remove)
            metadataByEnv.remove(environmentId)
            cardPagesByEnv.remove(environmentId)
            projectNamesByEnv.remove(environmentId)
            projectRootsByEnv.remove(environmentId)
            projectsByEnv.remove(environmentId)
        }
        cardsCursorByEnv.remove(environmentId)
        threadCursorByScopedId.keys.removeAll { key ->
            HostScopedThreadId.parse(key, environmentId).environmentId == environmentId
        }
        memoryStatusByEnv.remove(environmentId)
        hostSettingsByEnv.remove(environmentId)
        hostCapabilitiesByEnv.remove(environmentId)
        hostArtifactsEnabledByEnv.remove(environmentId)
        _phoneCapabilities.update { it - environmentId }
        _projectsVersion.value += 1L
        _fleetVersion.value += 1L
        synchronized(inboxLock) {
            inboxByEnv.remove(environmentId)
            pendingInboxParts.remove(environmentId)
        }
        threadRequestTargets.entries.removeAll { it.value.first == environmentId }
        botRoster.disconnect(environmentId)
        fleetState.clearEnvironment(environmentId)
        usageAndCatalog.clearEnvironment(environmentId)
        threadModels.clearEnvironment(environmentId)
        publishCards()
        publishInbox()
        onFleetUpdated()
    }

    fun handleInboundFrame(environmentId: String, socketId: String, rawJson: String) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        when (root.optString("type")) {
            "bot_changed", "bot_removed", "cards_reset", "cards_caught_up", "providers", "error" ->
                botRoster.accept(environmentId, socketId, root)
        }
        when (root.optString("type", "")) {
            "phone_hello" -> handlePhoneHello(environmentId, socketId, root)
            "projects" -> handleProjectsFrame(environmentId, root)
            "providers" -> {
                usageAndCatalog.handleProvidersFrame(environmentId, root)
                threadModels.providers(root.optJSONObject("machine")?.string("nodeId") ?: environmentId)
            }
            "usage" -> usageAndCatalog.handleUsageFrame(environmentId, root)
            "settings" -> handleSettingsFrame(environmentId, root)
            "memory_status" -> handleMemoryStatusFrame(environmentId, root)
            "fleet" -> if (fleetState.handleFleetFrame(environmentId, root)) {
                _fleetVersion.value += 1L
                onFleetUpdated()
            }
            "fleet_summary" -> if (fleetState.handleFleetSummaryFrame(environmentId, root)) {
                _fleetVersion.value += 1L
                onFleetUpdated()
            }
            "fleet_delta" -> if (fleetState.handleFleetDeltaFrame(environmentId, root)) {
                _fleetVersion.value += 1L
                onFleetUpdated()
            }
            "host_status" -> {
                if (root.has("artifacts") && !root.isNull("artifacts")) {
                    hostArtifactsEnabledByEnv[environmentId] = root.optBoolean("artifacts", false)
                    publishPhoneCapabilities(environmentId)
                }
                if (fleetState.handleHostStatusFrame(environmentId, root)) onFleetUpdated()
            }
            "cards_reset" -> handleCardsReset(environmentId, root)
            "card_changed" -> root.optJSONObject("card")?.let { card ->
                upsertCards(environmentId, listOf(card))
            }
            "cards_changed" -> {
                val arr = root.optJSONArray("cards") ?: return
                val list = ArrayList<JSONObject>(arr.length())
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(list::add)
                if (list.isNotEmpty()) upsertCards(environmentId, list)
            }
            "card_page" -> handleCardPageFrame(environmentId, root)
            "card_removed" -> {
                val threadId = root.optString("threadId", "").trim()
                val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                if (threadId.isNotEmpty()) removeCard(environmentId, scopedEnv, threadId)
            }
            "cards_caught_up" -> {
                root.optJSONObject("cursor")?.let { cursorObj ->
                    cardsCursorByEnv[environmentId] = cursorObj.toString()
                }
                val count = synchronized(cardsLock) { cardsByEnv[environmentId]?.size ?: 0 }
                GoatCoreLog.i("Cards caught up env=$environmentId count=$count")
                publishCards()
            }
            "inbox" -> handleInboxFrame(environmentId, root)
            "thread_reset" -> handleThreadReset(resolveFrameScopeEnv(environmentId, root), root)
            "thread_caught_up" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val cursorObj = root.optJSONObject("cursor")
                if (rawThreadId.isNotEmpty() && cursorObj != null) {
                    val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                    threadCursorByScopedId[HostScopedThreadId.format(scopedEnv, rawThreadId)] = cursorObj.toString()
                }
            }
            "thread_event" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val line = root.optJSONObject("line") ?: return
                val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                if (rawThreadId.isNotEmpty()) applyThreadLines(scopedEnv, rawThreadId, listOf(line), replace = false)
            }
            "thread_event_batch" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val arr = root.optJSONArray("lines") ?: return
                if (rawThreadId.isEmpty()) return
                val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                val lines = ArrayList<JSONObject>(arr.length())
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(lines::add)
                applyThreadLines(scopedEnv, rawThreadId, lines, replace = false)
            }
            "error" -> {
                val code = root.optString("code", "unknown")
                val msg = root.optString("message", "")
                val reqId = root.optString("reqId", "")
                val subId = root.optString("subId", "")
                GoatCoreLog.w("Host error frame env=$environmentId code=$code reqId=$reqId subId=$subId msg=$msg")
            }
        }
    }

    private fun handlePhoneHello(environmentId: String, socketId: String, root: JSONObject) {
        val reportedEnv = root.optString("environmentId", "").trim()
        val label = root.optString("label", "").trim()
        GoatCoreLog.i("Received phone_hello env=$environmentId reportedEnv=$reportedEnv label=$label")
        onPhoneHelloConnected(environmentId, socketId)
        botRoster.accept(environmentId, socketId, root)
        val capsArr = root.optJSONObject("hello")?.optJSONArray("capabilities")
            ?: root.optJSONArray("capabilities")
        val caps = if (capsArr != null) {
            buildSet(capsArr.length()) {
                for (i in 0 until capsArr.length()) {
                    capsArr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
                }
            }
        } else {
            emptySet()
        }
        hostCapabilitiesByEnv[environmentId] = caps
        publishPhoneCapabilities(environmentId, hasExplicitCaps = capsArr != null)
        if (label.isNotEmpty()) {
            workspaceFlow.update { current ->
                val conn = current.connectionState
                val updatedConn = if (conn is CoreConnectionState.Connected && conn.environmentId == environmentId) {
                    conn.copy(environmentName = label)
                } else {
                    conn
                }
                current.copy(
                    connectionState = updatedConn,
                    activeEnvironmentName = if (current.activeEnvironmentName.isNullOrBlank()) label else current.activeEnvironmentName,
                )
            }
        }
    }

    private fun publishPhoneCapabilities(environmentId: String, hasExplicitCaps: Boolean = hostCapabilitiesByEnv.containsKey(environmentId)) {
        val caps = hostCapabilitiesByEnv[environmentId].orEmpty()
        val artifactsEnabled = hostArtifactsEnabledByEnv[environmentId] == true
        val supportsHostMemory = if (hasExplicitCaps && caps.isNotEmpty()) {
            "host_memory" in caps
        } else {
            true
        }
        val supportsBotLibrary = artifactsEnabled || "artifacts" in caps || "goat_bot_library" in caps || "bot_library" in caps
        _phoneCapabilities.update { current ->
            current + (
                environmentId to LibraryPhoneCapabilities(
                    supportsBotLibrary = supportsBotLibrary,
                    supportsBotNotes = true,
                    supportsHostMemory = supportsHostMemory,
                )
                )
        }
    }

    private fun handleSettingsFrame(environmentId: String, root: JSONObject) {
        val targetEnv = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
            .ifEmpty { environmentId }
        val settingsObj = root.optJSONObject("settings") ?: return
        hostSettingsByEnv[targetEnv] = settingsObj
    }

    private fun handleMemoryStatusFrame(environmentId: String, root: JSONObject) {
        val statusObj = root.optJSONObject("status") ?: root
        memoryStatusByEnv[environmentId] = MemoryStatus(
            fileCount = statusObj.optInt("fileCount", 0).coerceAtLeast(0),
            conflictCount = statusObj.optInt("conflictCount", 0).coerceAtLeast(0),
            syncEnabled = statusObj.optBoolean("syncEnabled", false),
        )
    }

    private fun resolveFrameScopeEnv(transportEnvId: String, root: JSONObject): String =
        root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { transportEnvId }

    private fun handleCardPageFrame(environmentId: String, root: JSONObject) {
        val subId = root.optNonNullString("subId").trim()
        val isListPage = (subId.isNotEmpty() && listPageSubIds.contains(subId)) ||
            subId.startsWith("sub-ws:cards:list:")
        val pages = LiveGoatCoreClientCardMetadata.parseCardPages(environmentId, root, isListPage = isListPage)
        synchronized(cardsLock) {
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
        }
        publishPagination()
    }

    private fun publishPagination() {
        val nextPage = synchronized(cardsLock) {
            cardPagesByEnv.values.flatten().firstOrNull { it.remaining > 0 && !it.before.isNullOrBlank() }
        }
        workspaceFlow.update { current ->
            current.copy(
                threadPagination = ThreadPageCursor(
                    nextCursor = nextPage?.before,
                    hasMore = nextPage != null,
                ),
            )
        }
    }

    private fun handleProjectsFrame(environmentId: String, root: JSONObject) {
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
            threadFlows[scopedId]?.update { current -> current?.copy(projectName = resolvedTitle) }
        }
        publishCards()
    }

    private fun handleCardsReset(environmentId: String, root: JSONObject) {
        val remoteNodeId = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        synchronized(cardsLock) {
            if (remoteNodeId.isEmpty()) {
                cardsByEnv.remove(environmentId)
                metadataByEnv.remove(environmentId)
                cardPagesByEnv.remove(environmentId)
            } else {
                cardsByEnv[environmentId]?.entries?.removeAll { (_, card) ->
                    card.environmentId == remoteNodeId
                }
                metadataByEnv[environmentId]?.entries?.removeAll { (_, meta) ->
                    meta.environmentId == remoteNodeId
                }
                cardPagesByEnv[environmentId]?.removeAll { it.nodeId == remoteNodeId }
            }
        }
        if (remoteNodeId.isEmpty()) {
            cardsCursorByEnv.remove(environmentId)
        } else {
            cardsCursorByEnv[environmentId]?.let { existing ->
                cardsCursorByEnv[environmentId] =
                    LiveGoatCoreClientCardMetadata.dropRemoteFromCardCursor(existing, remoteNodeId)
            }
        }
        publishCards()
        publishPagination()
    }

    private fun upsertCards(environmentId: String, cards: List<JSONObject>) {
        val hostsById = workspaceFlow.value.hosts.associateBy { it.id }
        val defaultEnvName = hostsById[environmentId]?.name
            ?: workspaceFlow.value.activeEnvironmentName
            ?: environmentId
        val nowMs = clockMs()
        val settledThreadIds = ArrayList<String>()
        synchronized(cardsLock) {
            val envCards = cardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val envMeta = metadataByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            val projectRoots = projectRootsByEnv[environmentId].orEmpty()
            for (card in cards) {
                val parsed = parseThreadCard(environmentId, defaultEnvName, projectNames, card, nowMs) ?: continue
                envCards[parsed.first.id] = parsed.first
                envMeta[parsed.first.id] = LiveGoatCoreClientCardMetadata.parseCardMetadata(
                    transportEnvironmentId = environmentId,
                    scopedId = parsed.first.id,
                    cardEnvId = parsed.first.environmentId,
                    projectNames = projectNames,
                    projectRootsById = projectRoots,
                    obj = card,
                    nowMs = nowMs,
                )
                threadModels.card(parsed.first.id, card)
                val appliedSeq = card.optLong("appliedSeq", 0L)
                if (appliedSeq > 0L) latestSeqByThread.merge(parsed.first.id, appliedSeq, ::maxOf)
                parsed.second?.let { cardProjectIdByScopedId[parsed.first.id] = it }
                if (!parsed.first.isRunning) settledThreadIds.add(parsed.first.id)
            }
        }
        for (scopedId in settledThreadIds) {
            threadFlows[scopedId]?.update { current ->
                if (current != null && current.isStreaming) current.copy(isStreaming = false) else current
            }
            streamingDeltaFlows[scopedId]?.value = ""
        }
        publishCards()
    }

    private fun removeCard(transportEnvironmentId: String, cardEnvironmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(cardEnvironmentId, rawThreadId)
        synchronized(cardsLock) {
            cardsByEnv[transportEnvironmentId]?.remove(scopedId)
            metadataByEnv[transportEnvironmentId]?.remove(scopedId)
            threadModels.remove(scopedId)
        }
        publishCards()
    }

    private fun publishCards() {
        val (all, allMeta) = synchronized(cardsLock) {
            val cards = cardsByEnv.values.flatMap { it.values }
            val meta = LinkedHashMap<String, ThreadListItemMetadata>()
            for (envMap in metadataByEnv.values) meta.putAll(envMap)
            cards to meta
        }
        val sorted = all.sortedWith(
            compareByDescending<ThreadSummary> { it.isPinned }
                .thenByDescending { it.updatedEpochMs },
        )
        _threadsListMetadata.value = allMeta
        workspaceFlow.update { current ->
            current.copy(
                threads = sorted,
                cacheSummary = current.cacheSummary.copy(
                    cachedThreadsCount = sorted.size,
                    durableMetadataPreserved = true,
                ),
            )
        }
    }

    private fun handleInboxFrame(environmentId: String, root: JSONObject) {
        val itemsArr = root.optJSONArray("items") ?: JSONArray()
        val part = root.optJSONObject("part")
        val completedItems: List<JSONObject> = synchronized(inboxLock) {
            if (part == null) {
                pendingInboxParts.remove(environmentId)
                collectJsonObjects(itemsArr)
            } else {
                val snapshotId = part.optString("snapshotId", "")
                val index = part.optInt("index", -1)
                val last = part.optBoolean("last", false)
                val existing = pendingInboxParts[environmentId]
                val accumulator = when {
                    index == 0 -> PendingInboxParts(snapshotId, 1, collectJsonObjects(itemsArr).toMutableList())
                    existing != null && existing.snapshotId == snapshotId && existing.nextIndex == index -> {
                        existing.items.addAll(collectJsonObjects(itemsArr))
                        existing.nextIndex = index + 1
                        existing
                    }
                    else -> {
                        pendingInboxParts.remove(environmentId)
                        return
                    }
                }
                if (last) {
                    pendingInboxParts.remove(environmentId)
                    accumulator.items
                } else {
                    pendingInboxParts[environmentId] = accumulator
                    return
                }
            }
        }

        val hostsById = workspaceFlow.value.hosts.associateBy { it.id }
        val envName = hostsById[environmentId]?.name
            ?: workspaceFlow.value.activeEnvironmentName
            ?: environmentId
        val nowMs = clockMs()
        val projected = ArrayList<InboxItem>(completedItems.size)
        val metas = ArrayList<InboxResolutionMeta>(completedItems.size)
        for (obj in completedItems) {
            val status = obj.optString("status", "open").lowercase()
            if (status != "open") continue
            val (item, meta) = LiveGoatCoreClientProjections.parseDecisionItem(environmentId, envName, obj, nowMs) ?: continue
            projected.add(item)
            metas.add(meta)
        }

        synchronized(inboxLock) {
            inboxByEnv[environmentId] = projected
            inboxMetaById.entries.removeAll { it.value.environmentId == environmentId }
            metas.forEach { meta ->
                inboxMetaById[meta.itemId] = meta
                if (meta.requestId.isNotBlank()) inboxMetaById[meta.requestId] = meta
            }
        }
        GoatCoreLog.i("Inbox updated env=$environmentId openItems=${projected.size}")
        publishInbox()
    }

    private fun publishInbox() {
        val all = synchronized(inboxLock) {
            inboxByEnv.values.flatten()
        }
        val needsYou = all.count { it.requiresAction }
        workspaceFlow.update { current ->
            current.copy(
                inboxItems = all,
                needsYouCount = needsYou,
            )
        }
    }

    private fun handleThreadReset(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optString("threadId", "").trim()
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        latestSeqByThread.remove(scopedId)
        threadCursorByScopedId.remove(scopedId)
        threadModels.remove(scopedId)
        onThreadReset(scopedId)
        threadFlows[scopedId]?.update { current ->
            (current ?: defaultThreadSnapshot(scopedId)).copy(items = emptyList(), runBoundaries = emptyList())
        }
    }

    private fun applyThreadLines(
        environmentId: String,
        rawThreadId: String,
        lines: List<JSONObject>,
        replace: Boolean,
    ) {
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        var maxSeq = latestSeqByThread[scopedId] ?: 0L
        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val runStartMsById = LinkedHashMap<String, Long>()
        val runFinishMsById = LinkedHashMap<String, Long>()
        for (line in lines) {
            val tag = line.optNonNullString("type").lowercase()
            val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line)
            when (tag) {
                "request.opened" -> {
                    val reqId = line.optNonNullString("requestId").trim()
                    val itemId = line.optNonNullString("itemId").trim()
                    if (reqId.isNotEmpty() && itemId.isNotEmpty()) hostRequestIdByItemId[itemId] = reqId
                }
                "run.started" -> {
                    val rid = line.optNonNullString("runId").trim()
                    if (rid.isNotEmpty() && !runStartMsById.containsKey(rid)) runStartMsById[rid] = tsMs ?: clockMs()
                }
                "run.finished" -> {
                    val rid = line.optNonNullString("runId").trim()
                    if (rid.isNotEmpty()) runFinishMsById[rid] = tsMs ?: clockMs()
                }
            }
        }
        val parsedItems = ArrayList<ThreadFeedItem>()
        val resolutionObjects = ArrayList<JSONObject>()
        for ((index, line) in lines.withIndex()) {
            val seq = line.optLong("seq", 0L)
            if (seq > maxSeq) {
                threadModels.line(scopedId, line)
                maxSeq = seq
            }
            if (line.optNonNullString("type").equals("request.resolved", ignoreCase = true)) {
                resolutionObjects.add(line)
                continue
            }
            LiveGoatCoreClientProjections.parseLogLine(line, index, hostRequestIdByItemId, runStartMsById)?.let { item ->
                item.approval?.approvalId?.let { recordThreadRequestTarget(it, environmentId, rawThreadId) }
                item.ask?.let { ask ->
                    recordThreadRequestTarget(ask.askId, environmentId, rawThreadId)
                    recordAskQuestionId(ask.askId, ask.questionId)
                }
                LiveGoatCoreClientProjections.insertOrDeduplicateDecisionItem(item, parsedItems, prepend = false)
            }
        }
        if (maxSeq > 0L) latestSeqByThread[scopedId] = maxSeq
        val hasRunBoundaryUpdates = runStartMsById.isNotEmpty() || runFinishMsById.isNotEmpty()
        if (parsedItems.isEmpty() && resolutionObjects.isEmpty() && !hasRunBoundaryUpdates && !replace) return

        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            // Maintain newest-first order (`items[0]` at bottom of Compose LazyColumn(reverseLayout = true)).
            val merged = if (replace) parsedItems.asReversed().toMutableList() else base.items.toMutableList()
            if (!replace) {
                for (item in parsedItems) {
                    LiveGoatCoreClientProjections.insertOrDeduplicateDecisionItem(item, merged, prepend = true)
                }
            }
            for (resObj in resolutionObjects) {
                LiveGoatCoreClientProjections.applyRequestResolution(resObj, merged)
            }
            val nextBoundaries = mergeRunBoundaries(
                existing = if (replace) emptyList() else base.runBoundaries,
                starts = runStartMsById,
                finishes = runFinishMsById,
            )
            val nextStreaming = when {
                hasRunBoundaryUpdates -> nextBoundaries.any { it.startedAtEpochMs != null && it.finishedAtEpochMs == null }
                else -> base.isStreaming
            }
            if (hasRunBoundaryUpdates && !nextStreaming) streamingDeltaFlows[scopedId]?.value = ""
            base.copy(
                items = merged,
                runBoundaries = nextBoundaries,
                isStreaming = nextStreaming,
                isOffline = !isConnected(environmentId),
            )
        }
    }

    private fun mergeRunBoundaries(
        existing: List<ThreadRunBoundary>,
        starts: Map<String, Long>,
        finishes: Map<String, Long>,
    ): List<ThreadRunBoundary> {
        if (starts.isEmpty() && finishes.isEmpty()) return existing
        val byId = LinkedHashMap<String, ThreadRunBoundary>(existing.size + starts.size + finishes.size)
        for (b in existing) byId[b.runId] = b
        for ((rid, startMs) in starts) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs ?: startMs, prev?.finishedAtEpochMs)
        }
        for ((rid, finishMs) in finishes) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs, finishMs)
        }
        return byId.values.toList()
    }

    private fun parseThreadCard(
        environmentId: String,
        defaultEnvName: String,
        projectNames: Map<String, String>,
        obj: JSONObject,
        nowMs: Long,
    ): Pair<ThreadSummary, String?>? {
        val rawId = obj.optNonNullString("id").trim()
        if (rawId.isEmpty()) return null
        val remoteMachine = obj.optJSONObject("machine")
        val envId = remoteMachine?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { environmentId }
        val envName = remoteMachine?.optNonNullString("name").orEmpty().trim().ifEmpty { defaultEnvName }
        val title = obj.optNonNullString("title").trim().ifEmpty { "Untitled thread" }
        val rawProjectId = obj.optNonNullString("projectId").trim().takeIf { it.isNotEmpty() }
        val resolvedProject = rawProjectId?.let { projectNames[it] }
            ?: obj.optNonNullString("projectName").trim().takeIf { it.isNotEmpty() && !LiveGoatCoreClientProjections.looksLikeUuid(it) }
            ?: LiveGoatCoreClientProjections.lastPathSegment(obj.optNonNullString("effectiveCwd").ifBlank { obj.optNonNullString("cwd") })
            ?: rawProjectId?.takeIf { !LiveGoatCoreClientProjections.looksLikeUuid(it) }
            ?: ""
        val rawStatus = obj.optNonNullString("status").ifBlank { "idle" }.lowercase()
        val hasNeedsYou = obj.optJSONObject("needsYou") != null ||
            obj.optInt("openAsks", 0) > 0 ||
            rawStatus == "needs_you"
        val isRunning = obj.optNonNullString("activeRunId").isNotBlank() ||
            rawStatus == "running" ||
            rawStatus == "working"
        val updatedRaw = obj.optNonNullString("lastActivityAt").ifBlank {
            obj.optNonNullString("updatedAt")
        }
        val updatedMs = LiveGoatCoreClientProjections.parseRfc3339Ms(updatedRaw) ?: nowMs
        val unreadFlag = obj.optBoolean("unread", false)
        val openAsks = obj.optInt("openAsks", 0)
        val unreadCount = maxOf(openAsks, if (unreadFlag) 1 else 0)
        return ThreadSummary(
            id = HostScopedThreadId.format(envId, rawId),
            title = title,
            projectName = resolvedProject,
            threadCwd = obj.optNonNullString("effectiveCwd").ifBlank { obj.optNonNullString("cwd") }.ifBlank { null },
            workspaceRoot = obj.optNonNullString("workspaceRoot").ifBlank { null },
            canOpenTerminal = obj.optBoolean("canOpenTerminal", false),
            environmentName = envName,
            updatedRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(updatedMs, nowMs),
            unreadCount = unreadCount,
            needsAttention = hasNeedsYou,
            isRunning = isRunning,
            environmentId = envId,
            botId = obj.string("botId"),
            isPinned = obj.optNonNullString("pinnedAt").isNotBlank(),
            isArchived = obj.optNonNullString("archivedAt").isNotBlank(),
            isOwnedByMe = obj.optNonNullString("kind").ifBlank { "user" }.lowercase() != "worker",
            lastMessagePreview = LiveGoatCoreClientProjections.plainLine(obj.optNonNullString("latestAnswerExcerpt")),
            updatedEpochMs = updatedMs,
            activeRunStartedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.string("activeRunStartedAt")),
        ) to rawProjectId
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
        for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
    }
}
