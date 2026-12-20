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
    val firstQuestionId: String?,
    val options: List<Pair<String, String>>,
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
    private val clockMs: () -> Long,
) {
    @Volatile
    var onTerminalFrame: ((String, JSONObject) -> Unit)? = null

    @Volatile
    var onRecordAttachmentThread: ((String, String, String) -> Unit)? = null

    @Volatile
    var onCardsCaughtUp: ((String) -> Unit)? = null

    private val cardsLock = Any()
    private val authoritativeCardEnvs = HashSet<String>()
    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()
    private val projectNamesByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectsByEnv = LinkedHashMap<String, List<LiveProjectRecord>>()
    private val cardProjectIdByScopedId = LinkedHashMap<String, String>()
    private val remoteCardHubByNodeId = ConcurrentHashMap<String, Pair<String, String>>()
    private val _projectsVersion = MutableStateFlow(0L)
    val projectsVersion: kotlinx.coroutines.flow.StateFlow<Long> = _projectsVersion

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

    fun hasAuthoritativeCards(): Boolean = synchronized(cardsLock) { authoritativeCardEnvs.isNotEmpty() }

    fun recordAttachmentThread(environmentId: String, rawThreadId: String, attachmentId: String) {
        onRecordAttachmentThread?.invoke(environmentId, rawThreadId, attachmentId)
    }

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

    fun remoteCardHub(nodeId: String): Pair<String, String>? = remoteCardHubByNodeId[nodeId]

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

    fun clearEnvironment(environmentId: String) {
        synchronized(cardsLock) {
            authoritativeCardEnvs.remove(environmentId)
            cardsByEnv.remove(environmentId)?.keys?.forEach(cardProjectIdByScopedId::remove)
            projectNamesByEnv.remove(environmentId)
            projectsByEnv.remove(environmentId)
        }
        _projectsVersion.value += 1L
        remoteCardHubByNodeId.entries.removeAll { it.value.first == environmentId }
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
            "fleet" -> if (fleetState.handleFleetFrame(environmentId, root)) onFleetUpdated()
            "fleet_summary" -> if (fleetState.handleFleetSummaryFrame(environmentId, root)) onFleetUpdated()
            "fleet_delta" -> if (fleetState.handleFleetDeltaFrame(environmentId, root)) onFleetUpdated()
            "host_status" -> if (fleetState.handleHostStatusFrame(environmentId, root)) onFleetUpdated()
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
            "card_removed" -> {
                val threadId = root.optString("threadId", "").trim()
                if (threadId.isNotEmpty()) removeCard(environmentId, frameMachineEnvId(environmentId, root), threadId)
            }
            "cards_caught_up" -> {
                val count = synchronized(cardsLock) {
                    authoritativeCardEnvs.add(environmentId)
                    cardsByEnv[environmentId]?.size ?: 0
                }
                GoatCoreLog.i("Cards caught up env=$environmentId count=$count")
                publishCards()
                onCardsCaughtUp?.invoke(environmentId)
            }
            "terminal_status", "terminal_exited", "terminal_opened", "terminal_closed",
            "terminal_removed", "terminal_changed", "terminals", "terminals_snapshot" -> {
                onTerminalFrame?.invoke(environmentId, root)
            }
            "inbox" -> handleInboxFrame(environmentId, root)
            "thread_reset" -> handleThreadReset(frameMachineEnvId(environmentId, root), root)
            "thread_event" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val line = root.optJSONObject("line") ?: return
                if (rawThreadId.isNotEmpty()) {
                    applyThreadLines(
                        environmentId = frameMachineEnvId(environmentId, root),
                        rawThreadId = rawThreadId,
                        lines = listOf(line),
                        replace = false,
                        transportEnvId = environmentId,
                    )
                }
            }
            "thread_event_batch" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val arr = root.optJSONArray("lines") ?: return
                if (rawThreadId.isEmpty()) return
                val lines = ArrayList<JSONObject>(arr.length())
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(lines::add)
                applyThreadLines(
                    environmentId = frameMachineEnvId(environmentId, root),
                    rawThreadId = rawThreadId,
                    lines = lines,
                    replace = false,
                    transportEnvId = environmentId,
                )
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

    private fun handleProjectsFrame(environmentId: String, root: JSONObject) {
        val arr = root.optJSONArray("projects") ?: return
        val map = LinkedHashMap<String, String>(arr.length())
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
        onFleetUpdated()
    }

    private fun handleCardsReset(environmentId: String, root: JSONObject) {
        val remoteNodeId = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            if (remoteNodeId.isEmpty()) {
                cardsByEnv.remove(environmentId)
            } else {
                cardsByEnv[environmentId]?.entries?.removeAll { (_, card) ->
                    card.environmentId == remoteNodeId
                }
            }
        }
        publishCards()
    }

    private fun upsertCards(environmentId: String, cards: List<JSONObject>) {
        val hostsById = workspaceFlow.value.hosts.associateBy { it.id }
        val defaultEnvName = hostsById[environmentId]?.name
            ?: workspaceFlow.value.activeEnvironmentName
            ?: environmentId
        val nowMs = clockMs()
        val settledThreadIds = ArrayList<String>()
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            val envCards = cardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            for (card in cards) {
                val parsed = LiveThreadCardParser.parseThreadCard(environmentId, defaultEnvName, projectNames, card, nowMs) ?: continue
                envCards[parsed.first.id] = parsed.first
                threadModels.card(parsed.first.id, card)
                parsed.second?.let { cardProjectIdByScopedId[parsed.first.id] = it }
                if (!parsed.first.isRunning) settledThreadIds.add(parsed.first.id)
            }
        }
        for (scopedId in settledThreadIds) {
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
        publishCards()
    }

    private fun frameMachineEnvId(environmentId: String, root: JSONObject): String =
        root.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()
            ?.takeIf { it.isNotEmpty() } ?: environmentId

    private fun removeCard(transportEnvId: String, targetEnvId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(targetEnvId, rawThreadId)
        synchronized(cardsLock) {
            cardsByEnv[transportEnvId]?.remove(scopedId)
            threadModels.remove(scopedId)
        }
        publishCards()
    }

    private fun publishCards() {
        val all = synchronized(cardsLock) {
            cardsByEnv.values.flatMap { it.values }
        }.sortedWith(
            compareByDescending<ThreadSummary> { it.isPinned }
                .thenByDescending { it.updatedEpochMs },
        )
        workspaceFlow.update { current ->
            current.copy(
                threads = all,
                cacheSummary = current.cacheSummary.copy(
                    cachedThreadsCount = all.size,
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
        threadModels.remove(scopedId)
        threadFlows[scopedId]?.update { current ->
            (current ?: defaultThreadSnapshot(scopedId)).copy(items = emptyList(), runBoundaries = emptyList())
        }
    }

    private fun applyThreadLines(
        environmentId: String,
        rawThreadId: String,
        lines: List<JSONObject>,
        replace: Boolean,
        transportEnvId: String = environmentId,
    ) {
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        var maxSeq = latestSeqByThread[scopedId] ?: 0L
        val hostRequestIdByItemId = LinkedHashMap<String, String>()
        val runStartMsById = LinkedHashMap<String, Long>()
        val runFinishMsById = LinkedHashMap<String, Long>()
        var sawAnonymousRunFinish = false
        var sawNewUserTurn = false
        var latestAssistantExcerpt: String? = null
        var latestEventTsMs: Long? = null
        for (line in lines) {
            val tag = line.optNonNullString("type").lowercase()
            val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line)
            if (tsMs != null && (latestEventTsMs == null || tsMs > latestEventTsMs)) latestEventTsMs = tsMs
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
                    if (rid.isNotEmpty()) runFinishMsById[rid] = tsMs ?: clockMs() else sawAnonymousRunFinish = true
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
                item.attachments.forEach { att -> recordAttachmentThread(environmentId, rawThreadId, att.id) }
                if (item.kind == ThreadMessageKind.USER) sawNewUserTurn = true
                if (item.kind == ThreadMessageKind.ASSISTANT && !item.isStreaming && item.body.isNotBlank()) {
                    latestAssistantExcerpt = LiveGoatCoreClientProjections.plainLine(item.body)
                }
                LiveGoatCoreClientProjections.insertOrDeduplicateDecisionItem(item, parsedItems, prepend = false)
            }
        }
        if (maxSeq > 0L) latestSeqByThread[scopedId] = maxSeq
        val hasRunBoundaryUpdates = runStartMsById.isNotEmpty() || runFinishMsById.isNotEmpty() || sawAnonymousRunFinish
        val hasCompletedAssistant = parsedItems.any { it.kind == ThreadMessageKind.ASSISTANT && !it.isStreaming }
        if (parsedItems.isEmpty() && resolutionObjects.isEmpty() && !hasRunBoundaryUpdates && !replace) return

        val nowMs = clockMs()
        var settledActiveRun = false
        var startedActiveRun = false
        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            val nextBoundaries = mergeRunBoundaries(
                existing = if (replace) emptyList() else base.runBoundaries,
                starts = runStartMsById,
                finishes = runFinishMsById,
                closeAllOpen = sawAnonymousRunFinish,
                nowMs = nowMs,
            )
            val nextStreaming = when {
                hasRunBoundaryUpdates -> nextBoundaries.any { it.startedAtEpochMs != null && it.finishedAtEpochMs == null }
                else -> base.isStreaming
            }
            settledActiveRun = hasRunBoundaryUpdates && !nextStreaming
            startedActiveRun = runStartMsById.isNotEmpty() && nextStreaming
            val evictPartial = settledActiveRun || hasCompletedAssistant || sawNewUserTurn || runStartMsById.isNotEmpty()
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = if (replace) emptyList() else base.items,
                incomingChronological = parsedItems,
                evictStreamingPlaceholders = evictPartial,
            ).toMutableList()
            for (resObj in resolutionObjects) {
                LiveGoatCoreClientProjections.applyRequestResolution(resObj, merged)
            }
            if (settledActiveRun || hasCompletedAssistant || sawNewUserTurn || runStartMsById.isNotEmpty()) {
                streamingDeltaFlows[scopedId]?.value = ""
            }
            base.copy(
                items = merged,
                runBoundaries = nextBoundaries,
                isStreaming = nextStreaming,
                isOffline = !isConnected(transportEnvId),
            )
        }
        if (settledActiveRun || startedActiveRun || latestAssistantExcerpt != null) {
            updateCardFromThreadEvents(
                environmentId = environmentId,
                scopedId = scopedId,
                runningOverride = when {
                    settledActiveRun -> false
                    startedActiveRun -> true
                    else -> null
                },
                excerptOverride = latestAssistantExcerpt,
                eventTsMs = latestEventTsMs ?: nowMs,
            )
        }
    }

    private fun updateCardFromThreadEvents(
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
                changed = true
            }
        }
        if (changed) publishCards()
    }

    private fun mergeRunBoundaries(
        existing: List<ThreadRunBoundary>,
        starts: Map<String, Long>,
        finishes: Map<String, Long>,
        closeAllOpen: Boolean = false,
        nowMs: Long = clockMs(),
    ): List<ThreadRunBoundary> {
        if (starts.isEmpty() && finishes.isEmpty() && !closeAllOpen) return existing
        val byId = LinkedHashMap<String, ThreadRunBoundary>(existing.size + starts.size + finishes.size)
        for (b in existing) byId[b.runId] = b
        if (starts.isNotEmpty()) {
            // A newer run starting settles any prior unclosed run so stale Working never lingers.
            for ((rid, prev) in byId.entries.toList()) {
                if (rid !in starts && prev.finishedAtEpochMs == null) {
                    byId[rid] = prev.copy(finishedAtEpochMs = nowMs)
                }
            }
        }
        for ((rid, startMs) in starts) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs ?: startMs, prev?.finishedAtEpochMs)
        }
        for ((rid, finishMs) in finishes) {
            val prev = byId[rid]
            byId[rid] = ThreadRunBoundary(rid, prev?.startedAtEpochMs, finishMs)
        }
        if (closeAllOpen) {
            for ((rid, prev) in byId.entries.toList()) {
                if (prev.finishedAtEpochMs == null && rid !in starts) {
                    byId[rid] = prev.copy(finishedAtEpochMs = nowMs)
                }
            }
        }
        return byId.values.toList()
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
        for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
    }
}
