package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import org.json.JSONArray
import org.json.JSONObject
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.threads.LiveThreadCardParser
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.ThreadPageCursor
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.bots.string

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
    val threadTitle: String? = null,
    val firstQuestionId: String?,
    val options: List<Pair<String, String>>,
    val optionConsequences: Map<String, String> = emptyMap(),
    val recommended: String? = null,
    val questions: List<InboxQuestion> = emptyList(),
    val responseCapability: InboxResponseCapability = InboxResponseCapability.LIVE,
    val approvalOptions: List<InboxApprovalOption>? = null,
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

internal data class PhonePushTargetRecord(
    val baseUrl: String,
    val accountId: String,
    val entitlement: String? = null,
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
    private val coalesceScope: CoroutineScope? = null,
    private val cardsPublishDebounceMs: Long = DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS,
    private val terminalOutputCoalesceMs: Long = LiveTerminalFrameState.DEFAULT_OUTPUT_COALESCE_MS,
    private val coalesceYieldOnly: Boolean = false,
) {
    @Volatile
    var onTerminalFrame: ((String, JSONObject) -> Unit)? = null

    @Volatile
    var onRecordAttachmentThread: ((String, String, String) -> Unit)? = null

    @Volatile
    var onCardsCaughtUp: ((String) -> Unit)? = null

    @Volatile
    var onPushTargetAvailable: ((String) -> Unit)? = null

    @Volatile
    var onAttentionFrame: ((String, String) -> Unit)? = null

    @Volatile
    var onCardsCursorUpdated: ((String, String) -> Unit)? = null

    @Volatile
    var onThreadCursorUpdated: ((String, String, String) -> Unit)? = null

    private val cardsLock = Any()
    private val cardsPublishLock = Any()
    private val authoritativeCardEnvs = HashSet<String>()
    private val resettingCardEnvs = HashSet<String>()
    private var cardsDirty = false
    private var paginationDirty = false
    private var cardsSnapshotGen = 0L
    private var lastPublishedCardsGen = 0L
    private var lastPublishedPaginationGen = 0L
    private var cardsPublishJob: Job? = null
    private val cardsByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadSummary>>()

    internal val inboundJsonParseCount = AtomicLong(0L)
    internal val publishCardsCount = AtomicLong(0L)
    private val metadataByEnv = LinkedHashMap<String, LinkedHashMap<String, ThreadListItemMetadata>>()
    private val cardPagesByEnv = LinkedHashMap<String, MutableList<ProjectCardPageRecord>>()
    private val projectNamesByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectRootsByEnv = LinkedHashMap<String, Map<String, String>>()
    private val projectsByEnv = LinkedHashMap<String, List<LiveProjectRecord>>()
    private val cardProjectIdByScopedId = LinkedHashMap<String, String>()
    private val remoteCardHubByNodeId = ConcurrentHashMap<String, Pair<String, String>>()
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
    private val pinOrderKeyByScopedId = ConcurrentHashMap<String, String>()
    private val liveCoveredInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveSuppressedInputIdsByThread = ConcurrentHashMap<String, MutableSet<String>>()
    private val liveInputHumanByThread = ConcurrentHashMap<String, ConcurrentHashMap<String, Boolean>>()
    private val nonAssistantStreamItems = ConcurrentHashMap.newKeySet<String>()
    private val rawTextAppendDrivenItems = ConcurrentHashMap.newKeySet<String>()
    private val rawTextAppendBufferByScopedId = ConcurrentHashMap<String, String>()
    private val streamScopeByTransportThread = ConcurrentHashMap<String, String>()

    fun pinOrderKeyFor(scopedThreadId: String): String? = pinOrderKeyByScopedId[scopedThreadId]

    fun setPinOrderKey(scopedThreadId: String, orderKey: String) {
        if (scopedThreadId.isNotBlank() && orderKey.isNotBlank()) {
            pinOrderKeyByScopedId[scopedThreadId] = orderKey
        }
    }

    fun isNonAssistantStreamItem(environmentId: String, threadId: String, itemId: String): Boolean {
        if (itemId.isBlank()) return false
        val resolvedEnv = resolveStreamScopeEnv(environmentId, threadId)
        val scoped = HostScopedThreadId.format(resolvedEnv, threadId)
        return nonAssistantStreamItems.contains("$scoped::$itemId") ||
            nonAssistantStreamItems.contains("$environmentId::$threadId::$itemId")
    }

    fun isRawTextAppendDriven(environmentId: String, threadId: String, itemId: String): Boolean {
        val resolvedEnv = resolveStreamScopeEnv(environmentId, threadId)
        val scoped = HostScopedThreadId.format(resolvedEnv, threadId)
        if (itemId.isNotBlank()) {
            if (rawTextAppendDrivenItems.contains("$scoped::$itemId") ||
                rawTextAppendDrivenItems.contains("$environmentId::$threadId::$itemId")
            ) {
                return true
            }
        }
        return rawTextAppendDrivenItems.contains("$scoped::*") ||
            rawTextAppendDrivenItems.contains("$environmentId::$threadId::*")
    }

    fun clearRawStreamBuffer(scopedThreadId: String) {
        rawTextAppendBufferByScopedId.remove(scopedThreadId)
        val rawTid = HostScopedThreadId.parse(scopedThreadId).threadId
        rawTextAppendDrivenItems.removeAll { key ->
            key.startsWith("$scopedThreadId::") || (rawTid.isNotEmpty() && key.contains("::$rawTid::"))
        }
    }

    fun resolveStreamScopeEnv(transportEnvId: String, rawThreadId: String): String =
        streamScopeByTransportThread["$transportEnvId::$rawThreadId"] ?: transportEnvId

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
            cardsDirty = true
        }
        flushCardsNow(forceIfDirtyOnly = true)
    }

    fun evictThread(scopedId: String) {
        threadCursorByScopedId.remove(scopedId)
        threadModels.remove(scopedId)
        liveCoveredInputIdsByThread.remove(scopedId)
        liveSuppressedInputIdsByThread.remove(scopedId)
        liveInputHumanByThread.remove(scopedId)
        nonAssistantStreamItems.removeAll { it.startsWith("$scopedId::") }
        clearRawStreamBuffer(scopedId)
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        val needsFlush = synchronized(cardsLock) {
            val wasResetting = resettingCardEnvs.remove(environmentId)
            wasResetting && (cardsDirty || paginationDirty)
        }
        if (needsFlush) schedulePublishCards()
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
    val terminalState = LiveTerminalFrameState(
        clockMs = clockMs,
        coalesceScope = coalesceScope,
        outputCoalesceMs = terminalOutputCoalesceMs,
        coalesceYieldOnly = coalesceYieldOnly,
    )

    val threadModels = LiveThreadModels(usageAndCatalog, threadFlows)

    private val previewFrameListeners = ConcurrentHashMap<String, Pair<String?, (JSONObject) -> Unit>>()
    private val liveViewControlListeners = ConcurrentHashMap<String, MutableSet<(JSONObject) -> Unit>>()
    private val boardUpdateListeners = Collections.newSetFromMap(ConcurrentHashMap<(JSONObject) -> Unit, Boolean>())
    private val browserTabOwnerListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val computerUseStateListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val pushTargetsByEnv = ConcurrentHashMap<String, PhonePushTargetRecord>()
    private val phoneIdsByEnv = ConcurrentHashMap<String, String>()

    fun pushTargetFor(environmentId: String): PhonePushTargetRecord? = pushTargetsByEnv[environmentId]

    fun phoneIdFor(environmentId: String): String? = phoneIdsByEnv[environmentId]

    fun registerPreviewFrameListener(
        subId: String,
        environmentId: String? = null,
        listener: (JSONObject) -> Unit,
    ): AutoCloseable {
        if (subId.isBlank()) return AutoCloseable {}
        previewFrameListeners[subId] = environmentId to listener
        return AutoCloseable { previewFrameListeners.remove(subId) }
    }

    fun registerLiveViewControlListener(
        threadId: String,
        listener: (JSONObject) -> Unit,
    ): AutoCloseable {
        val rawTid = HostScopedThreadId.parse(threadId).threadId.trim()
        if (rawTid.isEmpty()) return AutoCloseable {}
        val bucket = liveViewControlListeners.computeIfAbsent(rawTid) {
            Collections.newSetFromMap(ConcurrentHashMap())
        }
        bucket.add(listener)
        return AutoCloseable {
            bucket.remove(listener)
            if (bucket.isEmpty()) liveViewControlListeners.remove(rawTid, bucket)
        }
    }

    fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable {
        boardUpdateListeners.add(listener)
        return AutoCloseable { boardUpdateListeners.remove(listener) }
    }

    fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable {
        browserTabOwnerListeners.add(listener)
        return AutoCloseable { browserTabOwnerListeners.remove(listener) }
    }

    fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable {
        computerUseStateListeners.add(listener)
        return AutoCloseable { computerUseStateListeners.remove(listener) }
    }

    fun notifyPreviewEnvironmentDisconnected(environmentId: String) {
        val event = JSONObject()
            .put("type", "preview_frame")
            .put("event", JSONObject().put("type", "unavailable").put("reason", "disconnected"))
        for ((_, entry) in previewFrameListeners) {
            val (env, cb) = entry
            if (env == null || env == environmentId) {
                runCatching { cb(event) }
            }
        }
    }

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
            resettingCardEnvs.remove(environmentId)
            cardsByEnv.remove(environmentId)?.keys?.forEach(cardProjectIdByScopedId::remove)
            metadataByEnv.remove(environmentId)
            cardPagesByEnv.remove(environmentId)
            projectNamesByEnv.remove(environmentId)
            projectRootsByEnv.remove(environmentId)
            projectsByEnv.remove(environmentId)
            cardsDirty = true
            paginationDirty = true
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
        remoteCardHubByNodeId.entries.removeAll { it.value.first == environmentId }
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
        terminalState.clearEnvironment(environmentId)
        pushTargetsByEnv.remove(environmentId)
        phoneIdsByEnv.remove(environmentId)
        notifyPreviewEnvironmentDisconnected(environmentId)
        flushCardsNow(forceIfDirtyOnly = true)
        publishInbox()
        onFleetUpdated()
    }

    fun handleInboundFrame(environmentId: String, socketId: String, rawJson: String): String? {
        val fastType = UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson)
        if (fastType != null && fastType !in HANDLED_FRAME_TYPES) {
            return fastType
        }
        inboundJsonParseCount.incrementAndGet()
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return fastType
        val type = root.optString("type", "")
        when (type) {
            "bot_changed", "bot_removed", "cards_reset", "cards_caught_up", "providers", "error" ->
                botRoster.accept(environmentId, socketId, root)
        }
        when (type) {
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
            "card_changed", "cards_changed" -> {
                val list = if (type == "card_changed") {
                    listOfNotNull(root.optJSONObject("card"))
                } else {
                    collectJsonObjects(root.optJSONArray("cards") ?: return type)
                }
                if (list.isNotEmpty()) upsertCards(environmentId, list)
            }
            "card_page" -> handleCardPageFrame(environmentId, root)
            "card_removed" -> {
                val threadId = root.optString("threadId", "").trim()
                val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                if (threadId.isNotEmpty()) removeCard(environmentId, scopedEnv, threadId)
            }
            "cards_caught_up" -> handleCardsCaughtUp(environmentId, root)
            "terminal_status", "terminal_exited", "terminal_opened", "terminal_closed",
            "terminal_removed", "terminal_changed", "terminals", "terminals_snapshot" -> {
                when (type) {
                    "terminal_status" -> terminalState.handleTerminalStatus(environmentId, root)
                    "terminal_exited" -> terminalState.handleTerminalExited(environmentId, root)
                }
                onTerminalFrame?.invoke(environmentId, root)
            }
            "inbox" -> handleInboxFrame(environmentId, root)
            "thread_reset" -> handleThreadReset(resolveFrameScopeEnv(environmentId, root), root)
            "thread_caught_up" -> handleThreadCaughtUp(environmentId, rawJson, root)
            "thread_event", "thread_event_batch" -> {
                val rawThreadId = root.optString("threadId", "").trim()
                if (rawThreadId.isEmpty()) return type
                val lines = if (type == "thread_event") {
                    listOfNotNull(root.optJSONObject("line"))
                } else {
                    collectJsonObjects(root.optJSONArray("lines") ?: return type)
                }
                if (lines.isNotEmpty()) {
                    applyThreadLines(
                        environmentId = resolveFrameScopeEnv(environmentId, root),
                        rawThreadId = rawThreadId,
                        lines = lines,
                        replace = false,
                        transportEnvId = environmentId,
                    )
                }
            }
            "item_started" -> handleItemStarted(environmentId, root)
            "text_append" -> handleTextAppend(environmentId, root)
            "attention" -> onAttentionFrame?.invoke(environmentId, rawJson)
            "terminal_output" -> terminalState.handleTerminalOutput(environmentId, root)
            "terminal_resized" -> terminalState.handleTerminalResized(environmentId, root)
            "preview_frame" -> handlePreviewFrame(root)
            "live_view_control_changed" -> handleLiveViewControlChanged(root)
            "board_update" -> boardUpdateListeners.forEach { listener -> runCatching { listener(root) } }
            "browser_tab_owner" -> browserTabOwnerListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            "computer_use_state" -> computerUseStateListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            "notification_dismissed" -> handleNotificationDismissed(environmentId, root)
            "error" -> {
                GoatCoreLog.w(
                    "Host error frame env=$environmentId code=${root.optString("code", "unknown")} " +
                        "reqId=${root.optString("reqId", "")} subId=${root.optString("subId", "")} " +
                        "msg=${root.optString("message", "")}",
                )
            }
        }
        return type
    }

    private fun handleCardsCaughtUp(environmentId: String, root: JSONObject) {
        val remoteNode = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        val isDelta = root.optBoolean("delta", false)
        root.optJSONObject("cursor")?.let { cursorObj ->
            if (remoteNode.isEmpty()) {
                val updated = if (isDelta) {
                    mergeCardsCursorDelta(cardsCursorByEnv[environmentId], cursorObj)
                } else {
                    cursorObj.toString()
                }
                cardsCursorByEnv[environmentId] = updated
                onCardsCursorUpdated?.invoke(environmentId, updated)
            }
        }
        val count = synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            resettingCardEnvs.remove(environmentId)
            cardsByEnv[environmentId]?.size ?: 0
        }
        GoatCoreLog.i("Cards caught up env=$environmentId count=$count")
        flushCardsNow(forceIfDirtyOnly = true)
        onCardsCaughtUp?.invoke(environmentId)
    }

    private fun handleThreadCaughtUp(environmentId: String, rawJson: String, root: JSONObject) {
        val projectedRoot = MobileWireFfi.projectThreadCaughtUpJson(rawJson)
            ?.let { runCatching { JSONObject(it) }.getOrNull() }
        val rawThreadId = projectedRoot?.optNonNullString("threadId")?.trim().orEmpty()
            .ifEmpty { root.optNonNullString("threadId").trim() }
        if (rawThreadId.isEmpty()) return
        val machineNodeId = projectedRoot?.optJSONObject("machine")?.optNonNullString("nodeId")?.trim().orEmpty()
            .ifEmpty { resolveFrameScopeEnv(environmentId, root) }
        val scopedId = HostScopedThreadId.format(machineNodeId, rawThreadId)
        val cursorJson = root.optJSONObject("cursor")?.toString() ?: projectedRoot?.let { proj ->
            val epoch = proj.optNonNullString("cursorEpoch").ifEmpty { proj.optNonNullString("cursor_epoch") }
            val seq = proj.optLong("cursorSeq", proj.optLong("cursor_seq", -1L))
            if (epoch.isNotEmpty() || seq >= 0L) {
                JSONObject().put("epoch", epoch).put("seq", seq.coerceAtLeast(0L)).toString()
            } else {
                null
            }
        }
        if (!cursorJson.isNullOrBlank()) {
            threadCursorByScopedId[scopedId] = cursorJson
            onThreadCursorUpdated?.invoke(environmentId, scopedId, cursorJson)
        }
        val fold = root.optJSONObject("fold")
        if (fold != null) {
            val activeRunId = if (fold.isNull("activeRunId")) "" else fold.optString("activeRunId", "").trim()
            val shouldStream = activeRunId.isNotEmpty()
            threadFlows[scopedId]?.update { current ->
                if (current == null || current.isStreaming == shouldStream) current
                else current.copy(isStreaming = shouldStream)
            }
        }
    }

    private fun handlePhoneHello(environmentId: String, socketId: String, root: JSONObject) {
        val reportedEnv = root.optString("environmentId", "").trim()
        val label = root.optString("label", "").trim()
        val phoneId = root.optString("phoneId", "").trim()
        if (phoneId.isNotEmpty()) phoneIdsByEnv[environmentId] = phoneId
        root.optJSONObject("push")?.let { pushObj ->
            val baseUrl = pushObj.optString("baseUrl", "").trim()
            val accountId = pushObj.optString("accountId", "").trim()
            val entitlement = pushObj.optNonNullString("entitlement").trim().ifEmpty { null }
            if (baseUrl.isNotEmpty() && accountId.isNotEmpty()) {
                pushTargetsByEnv[environmentId] = PhonePushTargetRecord(
                    baseUrl = baseUrl,
                    accountId = accountId,
                    entitlement = entitlement,
                )
                onPushTargetAvailable?.invoke(environmentId)
            }
        }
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
            paginationDirty = true
            cardsPublishJob?.isActive == true || environmentId in resettingCardEnvs
        }
        if (deferToPendingPublish) {
            schedulePublishCards()
        } else {
            flushCardsNow(forceIfDirtyOnly = true)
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

    private fun handleCardsReset(environmentId: String, root: JSONObject) {
        val remoteNodeId = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        synchronized(cardsLock) {
            authoritativeCardEnvs.add(environmentId)
            if (remoteNodeId.isEmpty()) {
                resettingCardEnvs.add(environmentId)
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
            cardsDirty = true
            paginationDirty = true
        }
        if (remoteNodeId.isEmpty()) {
            cardsCursorByEnv.remove(environmentId)
        } else {
            cardsCursorByEnv[environmentId]?.let { existing ->
                cardsCursorByEnv[environmentId] =
                    LiveGoatCoreClientCardMetadata.dropRemoteFromCardCursor(existing, remoteNodeId)
            }
        }
        schedulePublishCards()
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
            val envMeta = metadataByEnv.getOrPut(environmentId) { LinkedHashMap() }
            val projectNames = projectNamesByEnv[environmentId].orEmpty()
            val projectRoots = projectRootsByEnv[environmentId].orEmpty()
            for (card in cards) {
                val parsed = LiveThreadCardParser.parseThreadCard(environmentId, defaultEnvName, projectNames, card, nowMs) ?: continue
                if (parsed.first.environmentId.isNotBlank() && parsed.first.environmentId != environmentId) {
                    remoteCardHubByNodeId[parsed.first.environmentId] = environmentId to parsed.first.environmentName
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
                )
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
                if (!parsed.first.isRunning) settledThreadIds.add(parsed.first.id)
            }
            if (cards.isNotEmpty()) cardsDirty = true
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
        schedulePublishCards()
    }

    private fun removeCard(transportEnvironmentId: String, cardEnvironmentId: String, rawThreadId: String) {
        val scopedId = HostScopedThreadId.format(cardEnvironmentId, rawThreadId)
        val removed = synchronized(cardsLock) {
            val r1 = cardsByEnv[transportEnvironmentId]?.remove(scopedId) != null
            val r2 = metadataByEnv[transportEnvironmentId]?.remove(scopedId) != null
            threadModels.remove(scopedId)
            if (r1 || r2) cardsDirty = true
            r1 || r2
        }
        if (removed) schedulePublishCards()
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
            val delayMs = cardsPublishDebounceMs
            cardsPublishJob = scope.launch {
                if (coalesceYieldOnly) {
                    yield()
                } else if (delayMs > 0L) {
                    delay(delayMs)
                }
                flushCardsNow(forceIfDirtyOnly = true)
            }
        }
    }

    internal fun flushCardsNow(forceIfDirtyOnly: Boolean = true) {
        var doCards = false
        var doPagination = false
        var snapshotGen = 0L
        var rawCards: List<ThreadSummary> = emptyList()
        var allMeta: LinkedHashMap<String, ThreadListItemMetadata>? = null
        var nextPage: ProjectCardPageRecord? = null
        synchronized(cardsLock) {
            cardsPublishJob?.cancel()
            cardsPublishJob = null
            if (forceIfDirtyOnly && !cardsDirty && !paginationDirty) return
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
        val nextCursor = ThreadPageCursor(
            nextCursor = nextPage?.before,
            hasMore = nextPage != null,
        )
        val sorted = if (doCards) {
            rawCards.sortedWith(
                compareByDescending<ThreadSummary> { it.isPinned }
                    .thenByDescending { it.updatedEpochMs },
            )
        } else {
            null
        }
        synchronized(cardsPublishLock) {
            if (sorted != null) {
                if (snapshotGen < lastPublishedCardsGen) return
                lastPublishedCardsGen = snapshotGen
                val applyPagination = doPagination && snapshotGen >= lastPublishedPaginationGen
                if (applyPagination) {
                    lastPublishedPaginationGen = snapshotGen
                }
                publishCardsCount.incrementAndGet()
                val metaSnapshot = allMeta ?: emptyMap()
                if (_threadsListMetadata.value != metaSnapshot) {
                    _threadsListMetadata.value = metaSnapshot
                }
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
        liveCoveredInputIdsByThread.remove(scopedId)
        liveSuppressedInputIdsByThread.remove(scopedId)
        liveInputHumanByThread.remove(scopedId)
        nonAssistantStreamItems.removeAll { it.startsWith("$scopedId::") }
        clearRawStreamBuffer(scopedId)
        onThreadReset(scopedId)
        threadFlows[scopedId]?.update { current ->
            (current ?: defaultThreadSnapshot(scopedId)).copy(items = emptyList(), runBoundaries = emptyList())
        }
    }

    private fun handleItemStarted(transportEnvId: String, root: JSONObject) {
        val rawThreadId = root.optNonNullString("threadId").trim()
        val itemObj = root.optJSONObject("item") ?: return
        if (rawThreadId.isEmpty()) return
        val scopedEnv = resolveFrameScopeEnv(transportEnvId, root)
        val scopedId = HostScopedThreadId.format(scopedEnv, rawThreadId)
        val runId = root.optNonNullString("runId").trim().ifEmpty { itemObj.optNonNullString("runId").trim().ifEmpty { null } }
        val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(itemObj) ?: clockMs()
        val startedObj = JSONObject(itemObj.toString()).apply {
            if (!has("status") || isNull("status")) put("status", "running")
        }
        val parsed = LiveGoatCoreClientItemParser.parseCompletedTurnItem(
            item = startedObj,
            seq = 0L,
            index = 0,
            timestampLabel = "now",
            runId = runId,
            tsMs = tsMs,
            hostRequestIdByItemId = emptyMap(),
            runStartMsById = emptyMap(),
        ) ?: return
        val runningItem = parsed.copy(
            isStreaming = parsed.kind == ThreadMessageKind.ASSISTANT,
            toolCall = parsed.toolCall?.copy(status = ToolCallStatus.RUNNING),
        )
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = base.items,
                incomingChronological = listOf(runningItem),
                evictStreamingPlaceholders = false,
            )
            base.copy(items = merged, isStreaming = true, isOffline = !isConnected(transportEnvId))
        }
    }

    private fun handleTextAppend(transportEnvId: String, root: JSONObject) {
        val rawThreadId = root.optNonNullString("threadId").trim()
        if (rawThreadId.isEmpty()) return
        val scopedEnv = resolveFrameScopeEnv(transportEnvId, root)
        val scopedId = HostScopedThreadId.format(scopedEnv, rawThreadId)
        streamScopeByTransportThread["$transportEnvId::$rawThreadId"] = scopedEnv
        val itemId = root.optNonNullString("itemId").trim()
        val streamKind = root.optNonNullString("streamKind").trim().ifEmpty { null }
        val isAssistantStream = MobileWireFfi.isAssistantMarkdownStream(streamKind)
        if (!isAssistantStream) {
            if (itemId.isNotEmpty()) {
                nonAssistantStreamItems.add("$scopedId::$itemId")
                nonAssistantStreamItems.add("$transportEnvId::$rawThreadId::$itemId")
                rawTextAppendDrivenItems.add("$scopedId::$itemId")
                rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::$itemId")
            }
            // If an async VISIBLE_THREAD_DELTA raced ahead of this non-assistant frame, restore the
            // authoritative assistant stream buffer (or empty) so command/reasoning output never leaks.
            val authoritative = rawTextAppendBufferByScopedId[scopedId].orEmpty()
            streamingDeltaFlows[scopedId]?.let { if (it.value != authoritative) it.value = authoritative }
            return
        }
        if (itemId.isNotEmpty()) {
            nonAssistantStreamItems.remove("$scopedId::$itemId")
            nonAssistantStreamItems.remove("$transportEnvId::$rawThreadId::$itemId")
            rawTextAppendDrivenItems.add("$scopedId::$itemId")
            rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::$itemId")
        }
        rawTextAppendDrivenItems.add("$scopedId::*")
        rawTextAppendDrivenItems.add("$transportEnvId::$rawThreadId::*")
        val text = root.optNonNullString("text")
        val replace = root.optBoolean("replace", false)
        // Maintain the single authoritative stream buffer for raw `text_append` frames (`P0-08`),
        // overwriting `deltaFlow` directly so an async Rust `VISIBLE_THREAD_DELTA` race can never double tokens.
        val nextText = rawTextAppendBufferByScopedId.compute(scopedId) { _, prev ->
            if (replace) text else (prev ?: "") + text
        }.orEmpty()
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        deltaFlow.value = nextText
        threadFlows[scopedId]?.update { current ->
            if (current == null || current.isStreaming) current else current.copy(isStreaming = true)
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
        val coveredInputIds = liveCoveredInputIdsByThread.computeIfAbsent(scopedId) {
            Collections.newSetFromMap(ConcurrentHashMap())
        }
        val suppressedInputIds = liveSuppressedInputIdsByThread.computeIfAbsent(scopedId) {
            Collections.newSetFromMap(ConcurrentHashMap())
        }
        val inputHumanMap = liveInputHumanByThread.computeIfAbsent(scopedId) { ConcurrentHashMap() }
        val newlySuppressedIds = HashSet<String>()
        var sawAnonymousRunFinish = false
        var sawNewUserTurn = false
        var latestAssistantExcerpt: String? = null
        var latestEventTsMs: Long? = null
        for (line in lines) {
            val tag = line.optNonNullString("type").lowercase()
            val tsMs = LiveGoatCoreClientFeedParser.extractTimestampMs(line)
            if (tsMs != null && (latestEventTsMs == null || tsMs > latestEventTsMs)) latestEventTsMs = tsMs
            when (tag) {
                "input.accepted" -> {
                    val inputId = line.optNonNullString("inputId").trim()
                        .ifEmpty { line.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) {
                        inputHumanMap[inputId] = LiveGoatCoreClientItemParser.isHumanInputAccepted(line)
                    }
                }
                "input.cancelled", "input.dropped" -> {
                    val inputId = line.optNonNullString("inputId").trim()
                        .ifEmpty { line.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) {
                        suppressedInputIds.add(inputId)
                        newlySuppressedIds.add(inputId)
                    }
                }
                "input.changed" -> if (line.optBoolean("cancelled", false)) {
                    val inputId = line.optNonNullString("inputId").trim()
                        .ifEmpty { line.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) {
                        suppressedInputIds.add(inputId)
                        newlySuppressedIds.add(inputId)
                    }
                }
                "input.delivered" -> if (line.optNonNullString("outcome").equals("refused", ignoreCase = true)) {
                    val inputId = line.optNonNullString("inputId").trim()
                        .ifEmpty { line.optNonNullString("id").trim() }
                    if (inputId.isNotEmpty()) {
                        suppressedInputIds.add(inputId)
                        newlySuppressedIds.add(inputId)
                    }
                }
                "item.completed" -> {
                    val nested = line.optJSONObject("item")
                    if (nested != null && nested.optNonNullString("type").equals("user_message", ignoreCase = true)) {
                        nested.optNonNullString("messageId").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                        nested.optNonNullString("id").trim().takeIf { it.isNotEmpty() }?.let { coveredInputIds.add(it) }
                    }
                }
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
            val lineTag = line.optNonNullString("type").lowercase()
            if (lineTag == "input.accepted") {
                val inputId = line.optNonNullString("inputId").trim()
                    .ifEmpty { line.optNonNullString("id").trim() }
                if (inputId.isNotEmpty() && (inputId in coveredInputIds || inputId in suppressedInputIds)) continue
            }
            if (lineTag == "request.resolved") {
                resolutionObjects.add(line)
                continue
            }
            LiveGoatCoreClientProjections.parseLogLine(line, index, hostRequestIdByItemId, runStartMsById, inputHumanMap)?.let { item ->
                if (item.kind == ThreadMessageKind.ASSISTANT &&
                    !item.isStreaming &&
                    item.stallNotice == null &&
                    item.attachments.isEmpty() &&
                    item.artifacts.isEmpty() &&
                    item.toolCall == null &&
                    item.subagent == null &&
                    item.diff == null &&
                    item.approval == null &&
                    item.ask == null &&
                    MobileWireFfi.isNoReplySuppressed(item.body)
                ) {
                    return@let
                }
                item.approval?.approvalId?.let { recordThreadRequestTarget(it, environmentId, rawThreadId) }
                item.ask?.let { ask ->
                    recordThreadRequestTarget(ask.askId, environmentId, rawThreadId)
                    recordAskQuestionId(ask.askId, ask.questionId)
                }
                item.attachments.forEach { att -> recordAttachmentThread(environmentId, rawThreadId, att.id) }
                if (item.kind == ThreadMessageKind.USER) sawNewUserTurn = true
                if (item.kind == ThreadMessageKind.ASSISTANT &&
                    !item.isStreaming &&
                    !item.isNotificationAck &&
                    item.body.isNotBlank() &&
                    !MobileWireFfi.isNoReplySuppressed(item.body)
                ) {
                    latestAssistantExcerpt = LiveGoatCoreClientProjections.plainLine(item.body)
                }
                LiveGoatCoreClientProjections.insertOrDeduplicateDecisionItem(item, parsedItems, prepend = false)
            }
        }
        if (maxSeq > 0L) latestSeqByThread[scopedId] = maxSeq
        val hasRunBoundaryUpdates = runStartMsById.isNotEmpty() || runFinishMsById.isNotEmpty() || sawAnonymousRunFinish
        val hasCompletedAssistant = parsedItems.any { it.kind == ThreadMessageKind.ASSISTANT && !it.isStreaming && !it.isNotificationAck }
        if (parsedItems.isEmpty() && resolutionObjects.isEmpty() && newlySuppressedIds.isEmpty() && !hasRunBoundaryUpdates && !replace) return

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
            val existingFiltered = if (replace) {
                emptyList()
            } else if (newlySuppressedIds.isEmpty()) {
                base.items
            } else {
                base.items.filterNot { it.id in newlySuppressedIds }
            }
            val merged = LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = existingFiltered,
                incomingChronological = parsedItems,
                evictStreamingPlaceholders = evictPartial,
            ).toMutableList()
            for (resObj in resolutionObjects) {
                LiveGoatCoreClientProjections.applyRequestResolution(resObj, merged)
            }
            if (settledActiveRun || hasCompletedAssistant || sawNewUserTurn || runStartMsById.isNotEmpty()) {
                streamingDeltaFlows[scopedId]?.value = ""
                clearRawStreamBuffer(scopedId)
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
                cardsDirty = true
                changed = true
            }
        }
        if (changed) schedulePublishCards()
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

    private fun handlePreviewFrame(root: JSONObject) {
        val subId = root.optString("subId", "").trim()
        if (subId.isNotEmpty()) {
            previewFrameListeners[subId]?.second?.let { cb -> runCatching { cb(root) } }
        }
    }

    private fun handleLiveViewControlChanged(root: JSONObject) {
        val control = root.optJSONObject("control") ?: return
        val rawTid = control.optString("threadId", root.optString("threadId", "")).trim()
        if (rawTid.isEmpty()) return
        liveViewControlListeners[rawTid]?.forEach { cb -> runCatching { cb(control) } }
    }

    private fun handleNotificationDismissed(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optString("threadId", "").trim()
        val reason = root.optString("reason", "").trim()
        val openAsks = root.optInt("threadOpenAsks", -1)
        val badgeCount = if (root.has("badgeCount") && !root.isNull("badgeCount")) root.optInt("badgeCount", -1) else -1
        if (badgeCount >= 0) {
            workspaceFlow.update { current -> current.copy(needsYouCount = badgeCount) }
        }
        if (rawThreadId.isNotEmpty()) {
            val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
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
            if (reason == "thread_read") {
                threadFlows[scopedId]?.update { current ->
                    if (current == null || current.unreadBelowCount == 0) current else current.copy(unreadBelowCount = 0)
                }
            }
            if (cardsChanged) schedulePublishCards()
        }
    }

    /** Resolves the latest read user row ID in a thread snapshot using Rust RS-8 rules. */
    fun latestReadUserRowId(itemsNewestFirst: List<ThreadFeedItem>): String? {
        if (itemsNewestFirst.isEmpty()) return null
        val chronological = itemsNewestFirst.asReversed().map { item ->
            FeedReadReceiptRow(
                id = item.id,
                isUser = item.kind == ThreadMessageKind.USER,
                delivery = if (item.kind == ThreadMessageKind.USER && item.seq != null && item.seq > 0L) {
                    FeedRowDeliveryState.READ
                } else {
                    FeedRowDeliveryState.SENT
                },
            )
        }
        return MobileWireFfi.resolveLatestReadUserRowId(chronological)
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
        for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
    }

    companion object {
        const val DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS: Long = 48L

        internal val HANDLED_FRAME_TYPES: Set<String> = setOf(
            "bot_changed", "bot_removed", "cards_reset", "cards_caught_up", "providers", "error",
            "phone_hello", "projects", "usage", "settings", "memory_status", "fleet",
            "fleet_summary", "fleet_delta", "host_status", "card_changed", "cards_changed",
            "card_page", "card_removed", "terminal_status", "terminal_exited", "terminal_opened",
            "terminal_closed", "terminal_removed", "terminal_changed", "terminals",
            "terminals_snapshot", "terminal_output", "terminal_resized", "inbox", "thread_reset",
            "thread_caught_up", "thread_event", "thread_event_batch", "item_started", "text_append",
            "attention", "preview_frame", "live_view_control_changed", "board_update",
            "browser_tab_owner", "computer_use_state", "notification_dismissed",
        )
    }
}

/** Delivery state matching Rust `FfiFeedRowDeliveryState` (`RS-8`). */
internal enum class FeedRowDeliveryState(val rustEnumName: String) {
    QUEUED("QUEUED"),
    SENDING("SENDING"),
    SENT("SENT"),
    DELIVERED("DELIVERED"),
    READ("READ"),
    FAILED("FAILED"),
}

/** Row input matching Rust `FfiFeedReadReceiptRow` (`RS-8`). */
internal data class FeedReadReceiptRow(
    val id: String,
    val isUser: Boolean,
    val delivery: FeedRowDeliveryState,
)

/**
 * Rust `mobile_wire_ffi` (`LANE-RS-9`) + `mobile_ui_contracts_ffi` (`LANE-RS-8`) UniFFI bridge
 * with a deterministic JVM fallback seam when the native `.so` library is not loaded in unit tests.
 */
internal object MobileWireFfi {
    private const val PKG: String = UniFFINativeClientBridge.PKG
    private const val TOP_LEVEL_CLASS: String = "$PKG.Goat_client_coreKt"

    data class PairedHost(
        val environmentId: String,
        val penNodeId: String? = null,
        val displayName: String? = null,
    )

    data class WireMachineRef(val nodeId: String, val name: String)

    data class ParsedRemoteThreadId(val machineNodeId: String, val rawThreadId: String)

    data class ContractValidation(
        val valid: Boolean,
        val errorCode: String? = null,
        val reason: String? = null,
    )

    /** Injectable seam for verifying Rust FFI delegation in JVM unit tests without `.so`. */
    interface Adapter {
        fun isValidHostEnvironmentId(raw: String): Boolean? = null
        fun isValidPenNodeId(raw: String): Boolean? = null
        fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? = null
        fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String? = null
        fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? = null
        fun resolvePenRelays(relays: List<String>, directEndpoints: List<String>, defaultRelays: List<String>): List<String>? = null
        fun isAssistantMarkdownStream(streamKind: String?): Boolean? = null
        fun isNoReplySuppressed(text: String): Boolean? = null
        fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? = null
        fun projectThreadCaughtUpJson(rawJson: String): String? = null
        fun projectBoardReadResultJson(rawJson: String): String? = null
        fun projectBoardUpdateJson(rawJson: String): String? = null
        fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation? = null
    }

    @Volatile
    private var testAdapter: Adapter? = null

    fun setTestAdapter(adapter: Adapter?) {
        testAdapter = adapter
    }

    fun resetTestAdapter() {
        testAdapter = null
    }

    private fun topLevelClassOrNull(): Class<*>? {
        if (!UniFFINativeClientBridge.isAvailable()) return null
        return UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS)
    }

    private val UUID_REGEX = Regex(
        "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
    )
    private val PEN_NODE_ID_REGEX = Regex("^[A-Z2-7]{26}$")
    private val EXACT_SILENT_MARKERS = setOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val NO_REPLY_PHRASES = setOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val NO_REPLY_WRAPPING = "()[]<>\"'*_.!…-—–。`~“”‘’"

    fun isValidHostEnvironmentId(raw: String): Boolean {
        testAdapter?.isValidHostEnvironmentId(raw)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireIsValidHostEnvironmentId", raw) as? Boolean
            }.getOrNull()?.let { return it }
        }
        val trimmed = raw.trim()
        return trimmed.isNotEmpty() && !PEN_NODE_ID_REGEX.matches(trimmed) && UUID_REGEX.matches(trimmed)
    }

    fun isValidPenNodeId(raw: String): Boolean {
        testAdapter?.isValidPenNodeId(raw)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireIsValidPenNodeId", raw) as? Boolean
            }.getOrNull()?.let { return it }
        }
        return PEN_NODE_ID_REGEX.matches(raw.trim())
    }

    fun parseRemoteThreadId(threadId: String): ParsedRemoteThreadId? {
        testAdapter?.parseRemoteThreadId(threadId)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val call = runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireParseRemoteThreadId", threadId)?.let { raw ->
                    ParsedRemoteThreadId(
                        machineNodeId = UniFFIReflectionSupport.readString(raw, "machineNodeId"),
                        rawThreadId = UniFFIReflectionSupport.readString(raw, "rawThreadId"),
                    )
                }
            }
            if (call.isSuccess) return call.getOrNull()
        }
        if (!threadId.startsWith("goat2-remote:")) return null
        val rest = threadId.removePrefix("goat2-remote:")
        val sep = rest.indexOf(':')
        if (sep <= 0 || sep >= rest.lastIndex) return null
        val encodedNode = rest.substring(0, sep)
        val rawTid = rest.substring(sep + 1)
        val nodeId = decodeUriComponentStrict(encodedNode) ?: return null
        return if (nodeId.isNotEmpty() && rawTid.isNotEmpty()) ParsedRemoteThreadId(nodeId, rawTid) else null
    }

    fun encodeRemoteThreadId(nodeId: String, rawThreadId: String): String {
        testAdapter?.encodeRemoteThreadId(nodeId, rawThreadId)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireEncodeRemoteThreadId", nodeId, rawThreadId) as? String
            }.getOrNull()?.takeIf { it.isNotEmpty() }?.let { return it }
        }
        return "goat2-remote:${encodeUriComponentStrict(nodeId)}:$rawThreadId"
    }

    fun resolveMachineRef(targetEnvId: String, pairedHosts: List<PairedHost>): WireMachineRef? {
        testAdapter?.resolveMachineRef(targetEnvId, pairedHosts)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val hostClass = UniFFIReflectionSupport.loadClassOrNull("$PKG.FfiWirePairedHost")
            if (hostClass != null) {
                val ffiHosts = runCatching {
                    pairedHosts.map { h ->
                        UniFFIReflectionSupport.constructRecord(hostClass, h.environmentId, h.penNodeId, h.displayName)
                    }
                }.getOrNull()
                if (ffiHosts != null) {
                    val result = runCatching {
                        UniFFIReflectionSupport.invokeStatic(cls, "wireResolveMachineRef", targetEnvId, ffiHosts)
                    }
                    if (result.isSuccess) {
                        val raw = result.getOrNull() ?: return null
                        val nodeId = UniFFIReflectionSupport.readString(raw, "nodeId")
                        val name = UniFFIReflectionSupport.readString(raw, "name")
                        if (nodeId.isNotEmpty()) return WireMachineRef(nodeId, name.ifEmpty { nodeId })
                    } else if (result.exceptionOrNull() !is NoSuchMethodException) {
                        // Explicit Rust RoutingError::ConflatedPenNodeId / InvalidHostEnvironmentId fails closed.
                        return null
                    }
                }
            }
        }
        val trimmed = targetEnvId.trim()
        if (trimmed.isEmpty() || isValidPenNodeId(trimmed)) return null
        if (pairedHosts.any { it.penNodeId?.equals(trimmed, ignoreCase = false) == true && it.environmentId != trimmed }) {
            return null
        }
        val matched = pairedHosts.firstOrNull { it.environmentId == trimmed }
        val name = matched?.displayName?.trim()?.takeIf { it.isNotEmpty() } ?: trimmed
        return WireMachineRef(trimmed, name)
    }

    fun resolvePenRelays(
        relays: List<String>,
        directEndpoints: List<String>,
        defaultRelays: List<String>,
    ): List<String> {
        testAdapter?.resolvePenRelays(relays, directEndpoints, defaultRelays)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                @Suppress("UNCHECKED_CAST")
                UniFFIReflectionSupport.invokeStatic(cls, "wireResolvePenRelays", relays, directEndpoints, defaultRelays) as? List<String>
            }.getOrNull()?.let { return it }
        }
        val cleanRelays = relays.map { it.trim() }.filter { it.isNotEmpty() }
        if (cleanRelays.isNotEmpty()) return cleanRelays
        val hasDirect = directEndpoints.any { it.trim().isNotEmpty() }
        return if (hasDirect) emptyList() else defaultRelays.map { it.trim() }.filter { it.isNotEmpty() }
    }

    fun isAssistantMarkdownStream(streamKind: String?): Boolean {
        testAdapter?.isAssistantMarkdownStream(streamKind)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireIsAssistantMarkdownStream", streamKind) as? Boolean
            }.getOrNull()?.let { return it }
        }
        val trimmed = streamKind?.trim().orEmpty()
        return trimmed.isEmpty() || trimmed == "assistant_text"
    }

    fun isNoReplySuppressed(text: String): Boolean {
        testAdapter?.isNoReplySuppressed(text)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "isNoReplySuppressed", text) as? Boolean
            }.getOrNull()?.let { return it }
        }
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        val lower = trimmed.lowercase(java.util.Locale.US)
        if (lower in EXACT_SILENT_MARKERS) return true
        if (lower.startsWith("[silent]") && (lower.length == 8 || lower[8].isWhitespace())) return true
        val stripped = trimmed.trim { it.isWhitespace() || it in NO_REPLY_WRAPPING }.lowercase(java.util.Locale.US)
        return stripped in EXACT_SILENT_MARKERS || stripped in NO_REPLY_PHRASES
    }

    fun resolveLatestReadUserRowId(rows: List<FeedReadReceiptRow>): String? {
        testAdapter?.resolveLatestReadUserRowId(rows)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            val rowClass = UniFFIReflectionSupport.loadClassOrNull("$PKG.FfiFeedReadReceiptRow")
            if (rowClass != null) {
                val callResult = runCatching {
                    val ffiRows = rows.map { r ->
                        val ffiState = UniFFIReflectionSupport.enumConstant(
                            "$PKG.FfiFeedRowDeliveryState",
                            r.delivery.rustEnumName,
                        )
                        UniFFIReflectionSupport.constructRecord(rowClass, r.id, r.isUser, ffiState)
                    }
                    UniFFIReflectionSupport.invokeStatic(cls, "resolveLatestReadUserRowId", ffiRows) as? String
                }
                if (callResult.isSuccess) return callResult.getOrNull()
            }
        }
        for (i in rows.lastIndex downTo 0) {
            val row = rows[i]
            if (row.isUser && row.delivery == FeedRowDeliveryState.READ && row.id.isNotBlank()) {
                return row.id
            }
        }
        return null
    }

    fun projectThreadCaughtUpJson(rawJson: String): String? {
        testAdapter?.projectThreadCaughtUpJson(rawJson)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireProjectThreadCaughtUpJson", rawJson) as? String
            }.getOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
        }
        return null
    }

    fun projectBoardReadResultJson(rawJson: String): String? {
        testAdapter?.projectBoardReadResultJson(rawJson)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireProjectBoardReadResultJson", rawJson) as? String
            }.getOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
        }
        return null
    }

    fun projectBoardUpdateJson(rawJson: String): String? {
        testAdapter?.projectBoardUpdateJson(rawJson)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireProjectBoardUpdateJson", rawJson) as? String
            }.getOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
        }
        return null
    }

    fun validatePhoneClientFrame(method: String, paramsJson: String): ContractValidation {
        testAdapter?.validatePhoneClientFrame(method, paramsJson)?.let { return it }
        topLevelClassOrNull()?.let { cls ->
            runCatching {
                UniFFIReflectionSupport.invokeStatic(cls, "wireValidatePhoneClientFrame", method, paramsJson)?.let { raw ->
                    ContractValidation(
                        valid = UniFFIReflectionSupport.readBoolean(raw, "valid", true),
                        errorCode = UniFFIReflectionSupport.readNullableString(raw, "errorCode"),
                        reason = UniFFIReflectionSupport.readNullableString(raw, "reason"),
                    )
                }
            }.getOrNull()?.let { return it }
        }
        return ContractValidation(valid = true)
    }

    private fun encodeUriComponentStrict(value: String): String {
        val bytes = value.toByteArray(Charsets.UTF_8)
        val hex = "0123456789ABCDEF"
        val out = StringBuilder(bytes.size)
        for (byte in bytes) {
            val code = byte.toInt() and 0xFF
            val unescaped = code in 'A'.code..'Z'.code ||
                code in 'a'.code..'z'.code ||
                code in '0'.code..'9'.code ||
                code == '-'.code || code == '_'.code || code == '.'.code ||
                code == '!'.code || code == '~'.code || code == '*'.code ||
                code == '\''.code || code == '('.code || code == ')'.code
            if (unescaped) out.append(code.toChar())
            else out.append('%').append(hex[code ushr 4]).append(hex[code and 0x0F])
        }
        return out.toString()
    }

    private fun decodeUriComponentStrict(encoded: String): String? {
        val bytes = java.io.ByteArrayOutputStream()
        var i = 0
        while (i < encoded.length) {
            if (encoded[i] == '%') {
                if (i + 2 >= encoded.length) return null
                val parsed = encoded.substring(i + 1, i + 3).toIntOrNull(16) ?: return null
                bytes.write(parsed)
                i += 3
            } else {
                val cp = encoded.codePointAt(i)
                bytes.write(String(Character.toChars(cp)).toByteArray(Charsets.UTF_8))
                i += Character.charCount(cp)
            }
        }
        return runCatching {
            Charsets.UTF_8.newDecoder()
                .onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
                .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT)
                .decode(java.nio.ByteBuffer.wrap(bytes.toByteArray()))
                .toString()
        }.getOrNull()
    }
}

/**
 * Compact Rust-validated `resolve_request` wire builder replacing deleted `LiveRequestWire.kt`.
 */
internal object LiveRequestWire {
    private fun validated(threadId: String, requestId: String, outcome: String, block: JSONObject.() -> Unit = {}): JSONObject =
        JSONObject().apply {
            put("threadId", threadId)
            put("requestId", requestId)
            put("outcome", outcome)
            block()
        }.also { payload ->
            val check = MobileWireFfi.validatePhoneClientFrame("resolve_request", payload.toString())
            if (!check.valid) {
                GoatCoreLog.w(
                    "resolve_request contract validation failed code=${check.errorCode ?: "unknown"} " +
                        "reason=${check.reason ?: ""}",
                )
            }
        }

    fun approval(threadId: String, requestId: String, decision: ProviderApprovalDecision): JSONObject =
        validated(threadId, requestId, when (decision) {
            ProviderApprovalDecision.ACCEPT -> "accept"
            ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
            ProviderApprovalDecision.DECLINE -> "decline"
            ProviderApprovalDecision.CANCEL -> "cancel"
        })

    fun answers(threadId: String, requestId: String, answers: Map<String, List<String>>): JSONObject =
        validated(threadId, requestId, "answered") {
            put("answers", JSONObject().apply { answers.forEach { (q, v) -> put(q, JSONArray(v)) } })
        }

    fun dismiss(threadId: String, requestId: String): JSONObject = validated(threadId, requestId, "cancel")

    fun hasAttachments(attachments: Map<String, List<ComposerAttachment>>): Boolean =
        attachments.values.any { it.isNotEmpty() }
}
