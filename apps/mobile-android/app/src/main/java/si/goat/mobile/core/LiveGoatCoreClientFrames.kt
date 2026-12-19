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
internal class LiveGoatCoreClientFrames(
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val defaultThreadSnapshot: (String) -> ThreadDetailSnapshot,
    private val isConnected: (String) -> Boolean,
    private val onPhoneHelloConnected: (String, String) -> Unit = { _, _ -> },
    private val onFleetUpdated: () -> Unit = {},
    private val clockMs: () -> Long,
) {
    private val cardsLock = Any()
    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()
    private val projectNamesByEnv = LinkedHashMap<String, Map<String, String>>()
    private val cardProjectIdByScopedId = LinkedHashMap<String, String>()

    private val inboxLock = Any()
    private val inboxByEnv = LinkedHashMap<String, List<InboxItem>>()
    private val inboxMetaById = ConcurrentHashMap<String, InboxResolutionMeta>()
    private val threadRequestTargets = ConcurrentHashMap<String, Pair<String, String>>()
    private val askQuestionIds = ConcurrentHashMap<String, String>()
    private val pendingInboxParts = LinkedHashMap<String, PendingInboxParts>()

    val fleetState = LiveGoatCoreClientFleetState(clockMs)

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
            projectNamesByEnv.remove(environmentId)
        }
        synchronized(inboxLock) {
            inboxByEnv.remove(environmentId)
            pendingInboxParts.remove(environmentId)
        }
        threadRequestTargets.entries.removeAll { it.value.first == environmentId }
        fleetState.clearEnvironment(environmentId)
        publishCards()
        publishInbox()
        onFleetUpdated()
    }

    fun handleInboundFrame(environmentId: String, socketId: String, rawJson: String) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        when (root.optString("type", "")) {
            "phone_hello" -> handlePhoneHello(environmentId, socketId, root)
            "projects" -> handleProjectsFrame(environmentId, root)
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
                if (threadId.isNotEmpty()) removeCard(environmentId, threadId)
            }
            "cards_caught_up" -> {
                val count = synchronized(cardsLock) { cardsByEnv[environmentId]?.size ?: 0 }
                GoatCoreLog.i("Cards caught up env=$environmentId count=$count")
                publishCards()
            }
            "inbox" -> handleInboxFrame(environmentId, root)
            "thread_reset" -> handleThreadReset(environmentId, root)
            "thread_event" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val line = root.optJSONObject("line") ?: return
                if (rawThreadId.isNotEmpty()) applyThreadLines(environmentId, rawThreadId, listOf(line), replace = false)
            }
            "thread_event_batch" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                val arr = root.optJSONArray("lines") ?: return
                if (rawThreadId.isEmpty()) return
                val lines = ArrayList<JSONObject>(arr.length())
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(lines::add)
                applyThreadLines(environmentId, rawThreadId, lines, replace = false)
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
        for (i in 0 until arr.length()) {
            val proj = arr.optJSONObject(i) ?: continue
            val id = proj.optNonNullString("id").trim()
            if (id.isEmpty()) continue
            val title = proj.optNonNullString("title").trim()
                .ifEmpty { proj.optNonNullString("name").trim() }
                .ifEmpty { LiveGoatCoreClientProjections.lastPathSegment(proj.optNonNullString("workspaceRoot")).orEmpty() }
            if (title.isNotEmpty()) map[id] = title
        }
        val updatedProjectsByScopedId = LinkedHashMap<String, String>()
        synchronized(cardsLock) {
            projectNamesByEnv[environmentId] = map
            val envCards = cardsByEnv[environmentId] ?: return
            for ((scopedId, summary) in envCards.entries.toList()) {
                val pid = cardProjectIdByScopedId[scopedId] ?: continue
                val resolvedTitle = map[pid] ?: continue
                if (summary.projectName != resolvedTitle) {
                    envCards[scopedId] = summary.copy(projectName = resolvedTitle)
                    updatedProjectsByScopedId[scopedId] = resolvedTitle
                }
            }
        }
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
        synchronized(cardsLock) {
            val envCards = cardsByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            for (card in cards) {
                val parsed = parseThreadCard(environmentId, defaultEnvName, projectNames, card, nowMs) ?: continue
                envCards[parsed.first.id] = parsed.first
                parsed.second?.let { cardProjectIdByScopedId[parsed.first.id] = it }
            }
        }
        publishCards()
    }

    private fun removeCard(environmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        synchronized(cardsLock) {
            cardsByEnv[environmentId]?.remove(scopedId)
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
            val (item, meta) = parseDecisionItem(environmentId, envName, obj, nowMs) ?: continue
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
                    if (rid.isNotEmpty() && tsMs != null && !runStartMsById.containsKey(rid)) runStartMsById[rid] = tsMs
                }
                "run.finished" -> {
                    val rid = line.optNonNullString("runId").trim()
                    if (rid.isNotEmpty() && tsMs != null) runFinishMsById[rid] = tsMs
                }
            }
        }
        val parsedItems = ArrayList<ThreadFeedItem>()
        val resolutionObjects = ArrayList<JSONObject>()
        for ((index, line) in lines.withIndex()) {
            val seq = line.optLong("seq", 0L)
            if (seq > maxSeq) maxSeq = seq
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
            base.copy(
                items = merged,
                runBoundaries = nextBoundaries,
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
            environmentName = envName,
            updatedRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(updatedMs, nowMs),
            unreadCount = unreadCount,
            needsAttention = hasNeedsYou,
            isRunning = isRunning,
            environmentId = envId,
            isPinned = obj.optNonNullString("pinnedAt").isNotBlank(),
            isArchived = obj.optNonNullString("archivedAt").isNotBlank(),
            isOwnedByMe = obj.optNonNullString("kind").ifBlank { "user" }.lowercase() != "worker",
            lastMessagePreview = LiveGoatCoreClientProjections.plainLine(obj.optNonNullString("latestAnswerExcerpt")),
            updatedEpochMs = updatedMs,
        ) to rawProjectId
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun parseDecisionItem(
        environmentId: String,
        envName: String,
        obj: JSONObject,
        nowMs: Long,
    ): Pair<InboxItem, InboxResolutionMeta>? {
        val itemId = obj.optString("id", "").trim()
        if (itemId.isEmpty()) return null
        val source = obj.optString("source", "pending_request").lowercase()
        val rawKind = obj.optString("kind", "").lowercase()
        if (rawKind == "usage_limit") return null
        val fromObj = obj.optJSONObject("from")
        val dockObj = obj.optJSONObject("dock")
        val pendingObj = obj.optJSONObject("pending")
        val rawThreadId = pendingObj?.optString("threadId", "").orEmpty().trim()
            .ifEmpty { dockObj?.optString("threadId", "").orEmpty().trim() }
            .ifEmpty { fromObj?.optString("threadId", "").orEmpty().trim() }
        val requestId = pendingObj?.optString("requestId", "").orEmpty().trim()
            .ifEmpty { dockObj?.optString("requestId", "").orEmpty().trim() }
            .ifEmpty { itemId }

        val questionsArr = pendingObj?.optJSONArray("questions")
        val firstQuestion = questionsArr?.optJSONObject(0)
        val firstQuestionId = firstQuestion?.optString("id", "")?.trim()?.takeIf { it.isNotEmpty() }
        val hasApproval = pendingObj?.optJSONObject("approval") != null

        val kind = when {
            rawKind == "approval" || hasApproval -> InboxItemKind.APPROVAL
            rawKind == "question" || firstQuestion != null -> InboxItemKind.QUESTION
            source == "decision" || rawKind == "decision" -> InboxItemKind.DECISION
            else -> InboxItemKind.APPROVAL
        }

        val options = buildList {
            val topOptions = obj.optJSONArray("options")
            if (topOptions != null) {
                for (i in 0 until topOptions.length()) {
                    val o = topOptions.optJSONObject(i) ?: continue
                    val id = o.optString("id", "").trim()
                    val label = o.optString("label", "").trim().ifEmpty { id }
                    if (id.isNotEmpty() || label.isNotEmpty()) add(id.ifEmpty { label } to label)
                }
            }
            if (isEmpty()) {
                val qOpts = firstQuestion?.optJSONArray("options")
                if (qOpts != null) {
                    for (i in 0 until qOpts.length()) {
                        val o = qOpts.optJSONObject(i) ?: continue
                        val value = o.optString("value", "").trim()
                        val label = o.optString("label", "").trim().ifEmpty { value }
                        if (label.isNotEmpty()) add(value.ifEmpty { label } to label)
                    }
                }
            }
        }

        val title = obj.optString("title", "").trim().ifEmpty {
            fromObj?.optString("threadTitle", "").orEmpty().trim().ifEmpty { "Attention needed" }
        }
        val summary = obj.optString("context", "").trim().ifEmpty {
            pendingObj?.optJSONObject("approval")?.optString("prompt", "").orEmpty().trim()
        }.ifEmpty {
            firstQuestion?.optString("question", "").orEmpty().trim()
        }.ifEmpty {
            "Action required on $envName"
        }
        val updatedRaw = obj.optString("updatedAt", "").ifBlank { obj.optString("createdAt", "") }
        val tsMs = LiveGoatCoreClientProjections.parseRfc3339Ms(updatedRaw) ?: nowMs
        val scopedThreadId = if (rawThreadId.isNotEmpty()) {
            HostScopedThreadId.format(environmentId, rawThreadId)
        } else {
            HostScopedThreadId.format(environmentId, itemId)
        }

        val inboxItem = InboxItem(
            id = itemId,
            threadId = scopedThreadId,
            title = title,
            summary = summary,
            environmentName = envName,
            kind = kind,
            createdRelativeLabel = LiveGoatCoreClientProjections.formatRelativeTime(tsMs, nowMs),
            requiresAction = true,
            bucket = InboxBucket.NEEDS_YOU,
            isRead = false,
        )
        val meta = InboxResolutionMeta(
            itemId = itemId,
            environmentId = environmentId,
            threadId = rawThreadId,
            requestId = requestId,
            source = source,
            firstQuestionId = firstQuestionId,
            options = options,
        )
        return inboxItem to meta
    }

    private fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
        for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
    }
}
