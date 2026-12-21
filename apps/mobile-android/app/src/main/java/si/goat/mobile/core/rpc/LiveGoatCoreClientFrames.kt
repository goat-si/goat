package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.InboxItem
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxRouting
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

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
    val wireRemoteMachineNodeId: String? = null,
)

internal data class PhonePushTargetRecord(
    val baseUrl: String,
    val accountId: String,
    val entitlement: String? = null,
)

internal fun JSONObject.optNonNullString(key: String): String =
    if (isNull(key)) "" else optString(key, "")

internal fun JSONObject.optNullableString(key: String): String? =
    if (isNull(key)) null else optString(key, "").takeIf { it.isNotBlank() }

internal fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
    for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
}

/**
 * Decodes real `goat2-contracts` `HostFrame` subscription frames arriving over the live Pen
 * WebSocket and projects them into [WorkspaceSnapshot] and [ThreadDetailSnapshot].
 *
 * Delegates cards/projects/pagination coalescing to [LiveGoatCoreClientCardsStore] and thread
 * streaming/event projection to [LiveGoatCoreClientThreadFrames].
 */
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
    private val pairedHostsProvider: () -> List<si.goat.mobile.core.transport.PersistedPairedHost> = { emptyList() },
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope? = null,
    private val cardsPublishDebounceMs: Long = DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS,
    private val terminalOutputCoalesceMs: Long = LiveTerminalFrameState.DEFAULT_OUTPUT_COALESCE_MS,
    private val coalesceYieldOnly: Boolean = false,
) {
    @Volatile var onTerminalFrame: ((String, JSONObject) -> Unit)? = null
    @Volatile var onArtifactFrame: ((String, JSONObject) -> Unit)? = null
    @Volatile var onRecordAttachmentThread: ((String, String, String) -> Unit)? = null
    @Volatile var onCardsCaughtUp: ((String) -> Unit)? = null
    @Volatile var onEnvironmentDisconnectedCallback: ((String) -> Unit)? = null
    @Volatile var onPushTargetAvailable: ((String) -> Unit)? = null
    @Volatile var onAttentionFrame: ((String, String) -> Unit)? = null
    @Volatile var onCardsCursorUpdated: ((String, String?) -> Unit)? = null
    @Volatile var onThreadCursorUpdated: ((String, String, String) -> Unit)? = null
    @Volatile var onHostStatusUpdated: ((String, HostStatusRecord) -> Unit)? = null

    internal val inboundJsonParseCount = AtomicLong(0L)

    val botRoster = LiveBotRosterFrames(workspaceFlow)
    val fleetState = LiveGoatCoreClientFleetState(clockMs)
    val usageAndCatalog = LiveGoatCoreClientUsageAndCatalog(clockMs)
    val terminalState = LiveTerminalFrameState(
        clockMs = clockMs,
        coalesceScope = coalesceScope,
        outputCoalesceMs = terminalOutputCoalesceMs,
        coalesceYieldOnly = coalesceYieldOnly,
    )
    val threadModels = LiveThreadModels(usageAndCatalog, threadFlows, clockMs, ::remoteCardWireNodeId)

    private val cardsStore = LiveGoatCoreClientCardsStore(
        workspaceFlow, threadFlows, streamingDeltaFlows, latestSeqByThread, threadModels,
        onFleetUpdated, { onCardsCaughtUp }, { onCardsCursorUpdated }, ::localNodeIdToEnvironmentIdSnapshot,
        clockMs, coalesceScope, cardsPublishDebounceMs, coalesceYieldOnly,
    )

    private val threadFrames = LiveGoatCoreClientThreadFrames(
        threadFlows, streamingDeltaFlows, latestSeqByThread, threadModels, defaultThreadSnapshot,
        isConnected, onThreadReset, { onThreadCursorUpdated }, ::recordThreadRequestTarget,
        ::recordAskQuestionId, ::recordAttachmentThread,
        { envId, scopedId, running, excerpt, ts ->
            invalidateCardDigestScoped(scopedId)
            cardsStore.updateCardFromThreadEvents(envId, scopedId, running, excerpt, ts)
        },
        clockMs,
    )

    internal val publishCardsCount: AtomicLong get() = cardsStore.publishCardsCount
    internal val dedupedCardsCaughtUpCount: AtomicLong get() = cardsStore.dedupedCaughtUpCount
    val projectsVersion: StateFlow<Long> get() = cardsStore.projectsVersion
    val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> get() = cardsStore.threadsListMetadata

    private val _fleetVersion = MutableStateFlow(0L)
    val fleetVersion: StateFlow<Long> = _fleetVersion

    private val _phoneCapabilities = MutableStateFlow<Map<String, LibraryPhoneCapabilities>>(emptyMap())
    val phoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> = _phoneCapabilities

    private val memoryStatusByEnv = ConcurrentHashMap<String, MemoryStatus>()
    private val hostSettingsByEnv = ConcurrentHashMap<String, JSONObject>()
    private val hostCapabilitiesByEnv = ConcurrentHashMap<String, Set<String>>()
    private val hostArtifactsEnabledByEnv = ConcurrentHashMap<String, Boolean>()

    private val inboxLock = Any()
    private val inboxByEnv = LinkedHashMap<String, List<InboxItem>>()
    private val inboxMetaByEnv = LinkedHashMap<String, LinkedHashMap<String, InboxResolutionMeta>>()
    private val dismissedBadgeCountByEnv = LinkedHashMap<String, Int>()
    private val disconnectedInboxEnvs = HashSet<String>()
    private val inboxMetaById = ConcurrentHashMap<String, InboxResolutionMeta>()
    private val threadRequestTargets = ConcurrentHashMap<String, Pair<String, String>>()
    private val askQuestionIds = ConcurrentHashMap<String, String>()
    private val pendingInboxParts = LinkedHashMap<String, PendingInboxParts>()

    private val previewFrameListeners = ConcurrentHashMap<String, Pair<String?, (JSONObject) -> Unit>>()
    private val liveViewControlListeners = ConcurrentHashMap<String, MutableSet<(JSONObject) -> Unit>>()
    private val boardUpdateListeners = Collections.newSetFromMap(ConcurrentHashMap<(JSONObject) -> Unit, Boolean>())
    private val browserTabOwnerListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val computerUseStateListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val pushTargetsByEnv = ConcurrentHashMap<String, PhonePushTargetRecord>()
    private val phoneIdsByEnv = ConcurrentHashMap<String, String>()
    private val localNodeIdToEnvId = ConcurrentHashMap<String, String>()
    private val cardDigestsByEnv = ConcurrentHashMap<String, ConcurrentHashMap<String, Pair<Long, Long>>>()
    private val cardDigestIndexByScopedId = ConcurrentHashMap<String, Pair<String, String>>()

    private fun invalidateCardDigestScoped(scopedId: String) {
        cardDigestIndexByScopedId.remove(scopedId)?.let { (env, key) -> cardDigestsByEnv[env]?.remove(key) }
    }

    internal fun localNodeIdToEnvironmentIdSnapshot(): Map<String, String> {
        val map = LinkedHashMap<String, String>(localNodeIdToEnvId.size + 8)
        for (host in pairedHostsProvider()) {
            if (host.environmentId.isNotBlank()) {
                map[host.environmentId] = host.environmentId
                if (host.nodeId.isNotBlank()) map[host.nodeId] = host.environmentId
            }
        }
        for (machine in fleetState.allMachines()) {
            if (machine.isLocalHub && machine.hubEnvironmentId.isNotBlank()) {
                if (machine.nodeId.isNotBlank()) map[machine.nodeId] = machine.hubEnvironmentId
                if (machine.penNodeId.isNotBlank()) map[machine.penNodeId] = machine.hubEnvironmentId
            }
        }
        map.putAll(localNodeIdToEnvId)
        return map
    }

    internal fun localNodeIdsFor(environmentId: String): Set<String> {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return emptySet()
        val out = LinkedHashSet<String>()
        out.add(trimmed)
        for ((nodeId, envId) in localNodeIdToEnvironmentIdSnapshot()) {
            if (envId == trimmed && nodeId.isNotBlank()) out.add(nodeId)
        }
        return out
    }

    internal fun isLocalEnvironmentNode(environmentId: String, nodeId: String): Boolean {
        val cleanNode = nodeId.trim()
        if (cleanNode.isEmpty()) return false
        return cleanNode == environmentId.trim() || cleanNode in localNodeIdsFor(environmentId)
    }

    private data class PendingInboxParts(
        val snapshotId: String,
        var nextIndex: Int,
        val items: MutableList<JSONObject>,
    )

    fun pinOrderKeyFor(scopedThreadId: String): String? = cardsStore.pinOrderKeyFor(scopedThreadId)
    fun setPinOrderKey(scopedThreadId: String, orderKey: String) = cardsStore.setPinOrderKey(scopedThreadId, orderKey)
    fun markListPageSubId(subId: String) = cardsStore.markListPageSubId(subId)
    fun cardsCursorFor(environmentId: String): String? = cardsStore.cardsCursorFor(environmentId)
    fun persistableCardsBaselineJson(environmentId: String): String? =
        cardsStore.persistableBaselineJson(environmentId)
    fun restorePersistedCardsBaseline(environmentId: String, baselineJson: String?): String? =
        cardsStore.restorePersistedBaseline(environmentId, baselineJson)
    fun cardPagesFor(environmentId: String? = null, projectKey: String? = null): List<ProjectCardPageRecord> =
        cardsStore.cardPagesFor(environmentId, projectKey)
    fun markThreadVisitedLocally(scopedId: String, visitedAtEpochMs: Long) {
        invalidateCardDigestScoped(scopedId)
        cardsStore.markThreadVisitedLocally(scopedId, visitedAtEpochMs)
    }
    fun onEnvironmentDisconnected(environmentId: String) {
        clearCardDigestsForEnv(environmentId)
        cardsStore.onEnvironmentDisconnected(environmentId)
        val shouldRepublishInbox = synchronized(inboxLock) {
            disconnectedInboxEnvs.add(environmentId)
            val removedOverride = dismissedBadgeCountByEnv.remove(environmentId) != null
            removedOverride || inboxByEnv.containsKey(environmentId)
        }
        if (shouldRepublishInbox) publishInbox(updateItems = true)
        onEnvironmentDisconnectedCallback?.invoke(environmentId)
    }
    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> =
        cardsStore.projectsForEnvironment(environmentId)
    fun allProjects(): List<Pair<String, LiveProjectRecord>> = cardsStore.allProjects()
    fun allNewTaskProjects(): List<NewTaskProject> = cardsStore.allNewTaskProjects()
    fun hasAuthoritativeCards(): Boolean = cardsStore.hasAuthoritativeCards()
    fun remoteCardHub(nodeId: String): Pair<String, String>? = cardsStore.remoteCardHub(nodeId)
    fun remoteCardWireNodeId(canonicalNodeId: String): String? = cardsStore.remoteCardWireNodeId(canonicalNodeId)
    internal fun flushCardsNow(forceIfDirtyOnly: Boolean = true) = cardsStore.flushCardsNow(forceIfDirtyOnly)

    fun isNonAssistantStreamItem(environmentId: String, threadId: String, itemId: String): Boolean =
        threadFrames.isNonAssistantStreamItem(environmentId, threadId, itemId)
    fun isRawTextAppendDriven(environmentId: String, threadId: String, itemId: String): Boolean =
        threadFrames.isRawTextAppendDriven(environmentId, threadId, itemId)
    fun clearRawStreamBuffer(scopedThreadId: String) = threadFrames.clearRawStreamBuffer(scopedThreadId)
    fun resolveStreamScopeEnv(transportEnvId: String, rawThreadId: String): String =
        threadFrames.resolveStreamScopeEnv(transportEnvId, rawThreadId)
    fun threadCursorFor(scopedThreadId: String): String? = threadFrames.threadCursorFor(scopedThreadId)
    fun evictThread(scopedId: String) = threadFrames.evictThread(scopedId)
    fun latestReadUserRowId(itemsNewestFirst: List<ThreadFeedItem>): String? =
        threadFrames.latestReadUserRowId(itemsNewestFirst)

    fun memoryStatusFor(environmentId: String): MemoryStatus? = memoryStatusByEnv[environmentId]
    fun hostSettingsFor(environmentId: String): JSONObject? = hostSettingsByEnv[environmentId]
    fun hostSupportsCapability(environmentId: String, capability: String): Boolean =
        hostCapabilitiesByEnv[environmentId]?.contains(capability) == true
    fun pushTargetFor(environmentId: String): PhonePushTargetRecord? = pushTargetsByEnv[environmentId]
    fun phoneIdFor(environmentId: String): String? = phoneIdsByEnv[environmentId]
    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = inboxMetaById[itemId]
    fun hasAuthoritativeInbox(): Boolean = synchronized(inboxLock) { inboxByEnv.isNotEmpty() }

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
        if (askId.isNotBlank() && questionId.isNotBlank()) askQuestionIds[askId] = questionId
    }

    fun askQuestionId(askId: String): String? = askQuestionIds[askId]

    fun registerPreviewFrameListener(
        subId: String,
        environmentId: String? = null,
        listener: (JSONObject) -> Unit,
    ): AutoCloseable {
        if (subId.isBlank()) return AutoCloseable {}
        previewFrameListeners[subId] = environmentId to listener
        return AutoCloseable { previewFrameListeners.remove(subId) }
    }

    fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable {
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
            if (env == null || env == environmentId) runCatching { cb(event) }
        }
    }

    fun clearEnvironment(environmentId: String) {
        cardsStore.clearEnvironment(environmentId)
        threadFrames.clearEnvironment(environmentId)
        memoryStatusByEnv.remove(environmentId)
        hostSettingsByEnv.remove(environmentId)
        hostCapabilitiesByEnv.remove(environmentId)
        hostArtifactsEnabledByEnv.remove(environmentId)
        _phoneCapabilities.update { it - environmentId }
        _fleetVersion.value += 1L
        synchronized(inboxLock) {
            inboxByEnv.remove(environmentId)
            inboxMetaByEnv.remove(environmentId)
            dismissedBadgeCountByEnv.remove(environmentId)
            disconnectedInboxEnvs.remove(environmentId)
            pendingInboxParts.remove(environmentId)
        }
        threadRequestTargets.entries.removeAll { it.value.first == environmentId }
        botRoster.disconnect(environmentId)
        botRoster.clearHostPoolState(environmentId)
        fleetState.clearEnvironment(environmentId)
        usageAndCatalog.clearEnvironment(environmentId)
        threadModels.clearEnvironment(environmentId)
        terminalState.clearEnvironment(environmentId)
        PromptSuggestionFrameStore.clearEnvironment(environmentId)
        pushTargetsByEnv.remove(environmentId)
        phoneIdsByEnv.remove(environmentId)
        clearCardDigestsForEnv(environmentId)
        localNodeIdToEnvId.entries.removeAll { it.value == environmentId }
        notifyPreviewEnvironmentDisconnected(environmentId)
        cardsStore.flushCardsNow(forceIfDirtyOnly = true)
        publishInbox(updateItems = true)
        onFleetUpdated()
    }

    fun handleInboundFrame(environmentId: String, socketId: String, rawJson: String): String? {
        val fastType = UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson)
        if (fastType != null && fastType !in HANDLED_FRAME_TYPES) return fastType
        inboundJsonParseCount.incrementAndGet()
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return fastType
        val type = root.optString("type", "")
        when (type) {
            "cards_caught_up" -> {
                val existing = botRoster.machines.value[environmentId]
                val sub = root.optNullableString("subId")
                val alreadyReady = root.isNull("machine") && existing != null && existing.socket == socketId &&
                    existing.ready && !existing.resetAfterReady && existing.error == null &&
                    (sub == null || existing.subscription == sub)
                if (!alreadyReady) botRoster.accept(environmentId, socketId, root)
            }
            "bot_changed", "bot_removed", "cards_reset", "providers", "error" ->
                botRoster.accept(environmentId, socketId, root)
        }
        when (type) {
            "phone_hello" -> handlePhoneHello(environmentId, socketId, root)
            "projects" -> { clearCardDigestsForEnv(environmentId); cardsStore.handleProjectsFrame(environmentId, root) }
            "providers" -> {
                val targetEnv = resolveFrameScopeEnv(environmentId, root)
                usageAndCatalog.handleProvidersFrame(environmentId, root, targetEnv)
                threadModels.providers(targetEnv)
            }
            "usage" -> usageAndCatalog.handleUsageFrame(environmentId, root)
            "settings" -> handleSettingsFrame(environmentId, root)
            "memory_status" -> handleMemoryStatusFrame(environmentId, root)
            "fleet" -> if (fleetState.handleFleetFrame(environmentId, root)) {
                _fleetVersion.value += 1L; onFleetUpdated()
            }
            "fleet_summary" -> if (fleetState.handleFleetSummaryFrame(environmentId, root)) {
                _fleetVersion.value += 1L; onFleetUpdated()
            }
            "fleet_delta" -> if (fleetState.handleFleetDeltaFrame(environmentId, root)) {
                _fleetVersion.value += 1L; onFleetUpdated()
            }
            "host_status" -> {
                if (root.has("artifacts") && !root.isNull("artifacts")) {
                    hostArtifactsEnabledByEnv[environmentId] = root.optBoolean("artifacts", false)
                    publishPhoneCapabilities(environmentId)
                }
                if (fleetState.handleHostStatusFrame(environmentId, root)) {
                    fleetState.hostStatus(environmentId)?.let { status ->
                        botRoster.onHostStatus(environmentId, status, localNodeIdsFor(environmentId))
                        onHostStatusUpdated?.invoke(environmentId, status)
                    }
                    _fleetVersion.value += 1L
                    onFleetUpdated()
                }
            }
            "cards_reset" -> { clearCardDigestsForEnv(environmentId); cardsStore.handleCardsReset(environmentId, root) }
            "card_changed", "cards_changed" -> {
                val list = if (type == "card_changed") listOfNotNull(root.optJSONObject("card"))
                else collectJsonObjects(root.optJSONArray("cards") ?: return type)
                filterChangedCards(environmentId, list).takeIf { it.isNotEmpty() }?.let { cardsStore.upsertCards(environmentId, it) }
            }
            "card_page" -> cardsStore.handleCardPageFrame(environmentId, root)
            "card_removed" -> {
                val threadId = root.optNullableString("threadId")?.trim().orEmpty()
                if (threadId.isNotEmpty()) {
                    val scopedEnv = resolveFrameScopeEnv(environmentId, root)
                    invalidateCardDigestScoped(HostScopedThreadId.format(scopedEnv, threadId))
                    cardsStore.removeCard(environmentId, scopedEnv, threadId)
                }
            }
            "cards_caught_up" -> cardsStore.handleCardsCaughtUp(environmentId, root)
            "terminal_status", "terminal_exited", "terminal_opened", "terminal_closed",
            "terminal_removed", "terminal_changed", "terminals", "terminals_snapshot" -> {
                when (type) {
                    "terminal_status" -> terminalState.handleTerminalStatus(environmentId, root)
                    "terminal_exited" -> terminalState.handleTerminalExited(environmentId, root)
                }
                onTerminalFrame?.invoke(environmentId, root)
            }
            "inbox" -> handleInboxFrame(environmentId, root)
            "prompt_suggestion" -> PromptSuggestionFrameStore.handlePromptSuggestionFrame(resolveFrameScopeEnv(environmentId, root), root)
            "thread_reset" -> resolveFrameScopeEnv(environmentId, root).let { env ->
                PromptSuggestionFrameStore.clearThread(env, root.optNullableString("threadId").orEmpty())
                threadFrames.handleThreadReset(env, root)
            }
            "thread_caught_up" -> threadFrames.handleThreadCaughtUp(environmentId, rawJson, root, resolveFrameScopeEnv(environmentId, root))
            "thread_event", "thread_event_batch" -> {
                val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
                if (rawThreadId.isEmpty()) return type
                val lines = if (type == "thread_event") listOfNotNull(root.optJSONObject("line"))
                else collectJsonObjects(root.optJSONArray("lines") ?: return type)
                if (lines.isNotEmpty()) {
                    threadFrames.applyThreadLines(resolveFrameScopeEnv(environmentId, root), rawThreadId, lines, false, environmentId)
                }
            }
            "item_started" -> threadFrames.handleItemStarted(environmentId, root)
            "text_append" -> threadFrames.handleTextAppend(environmentId, root)
            "attention" -> onAttentionFrame?.invoke(environmentId, rawJson)
            "terminal_output" -> terminalState.handleTerminalOutput(environmentId, root)
            "terminal_resized" -> terminalState.handleTerminalResized(environmentId, root)
            "preview_frame" -> handlePreviewFrame(root)
            "live_view_control_changed" -> handleLiveViewControlChanged(root)
            "board_update" -> boardUpdateListeners.forEach { listener -> runCatching { listener(root) } }
            "browser_tab_owner" -> browserTabOwnerListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            "computer_use_state" -> computerUseStateListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            "artifact_updated", "artifact_changed" -> {
                val targetEnv = resolveFrameScopeEnv(environmentId, root)
                runCatching { onArtifactFrame?.invoke(targetEnv, root) ?: ArtifactInvalidationEpochStore.handleArtifactUpdatedFrame(targetEnv, root) }
            }
            "notification_dismissed" -> handleNotificationDismissed(environmentId, root)
            "error" -> GoatCoreLog.w("Host error frame env=$environmentId code=${root.optString("code", "unknown")} reqId=${root.optString("reqId", "")} subId=${root.optString("subId", "")} msg=${root.optString("message", "")}")
        }
        return type
    }

    private fun handlePhoneHello(environmentId: String, socketId: String, root: JSONObject) {
        val reportedEnv = root.optNullableString("environmentId")?.trim().orEmpty()
        val helloNodeId = root.optJSONObject("hello")?.optNullableString("nodeId")?.trim().orEmpty()
        if (environmentId.isNotBlank()) {
            localNodeIdToEnvId[environmentId] = environmentId
            if (reportedEnv.isNotEmpty()) localNodeIdToEnvId[reportedEnv] = environmentId
            if (helloNodeId.isNotEmpty()) localNodeIdToEnvId[helloNodeId] = environmentId
        }
        val label = root.optNullableString("label")?.trim().orEmpty()
        val phoneId = root.optNullableString("phoneId")?.trim().orEmpty()
        if (phoneId.isNotEmpty()) phoneIdsByEnv[environmentId] = phoneId
        root.optJSONObject("push")?.let { pushObj ->
            val baseUrl = pushObj.optNullableString("baseUrl")?.trim().orEmpty()
            val accountId = pushObj.optNullableString("accountId")?.trim().orEmpty()
            val entitlement = pushObj.optNullableString("entitlement")?.trim()
            if (baseUrl.isNotEmpty() && accountId.isNotEmpty()) {
                pushTargetsByEnv[environmentId] = PhonePushTargetRecord(baseUrl, accountId, entitlement)
                onPushTargetAvailable?.invoke(environmentId)
            }
        }
        GoatCoreLog.i("Received phone_hello env=$environmentId reportedEnv=$reportedEnv label=$label")
        onPhoneHelloConnected(environmentId, socketId)
        val restoredInboxHost = synchronized(inboxLock) {
            disconnectedInboxEnvs.remove(environmentId) && inboxByEnv.containsKey(environmentId)
        }
        if (restoredInboxHost) publishInbox(updateItems = true)
        botRoster.accept(environmentId, socketId, root)
        fleetState.hostStatus(environmentId)?.let { existingStatus ->
            botRoster.onHostStatus(environmentId, existingStatus, localNodeIdsFor(environmentId))
        }
        val capsArr = root.optJSONObject("hello")?.optJSONArray("capabilities") ?: root.optJSONArray("capabilities")
        val caps = if (capsArr != null) {
            buildSet(capsArr.length()) {
                for (i in 0 until capsArr.length()) {
                    if (!capsArr.isNull(i)) {
                        capsArr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
                    }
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

    private fun publishPhoneCapabilities(
        environmentId: String,
        hasExplicitCaps: Boolean = hostCapabilitiesByEnv.containsKey(environmentId),
    ) {
        val caps = hostCapabilitiesByEnv[environmentId].orEmpty()
        val artifactsEnabled = hostArtifactsEnabledByEnv[environmentId] == true
        val supportsHostMemory = if (hasExplicitCaps && caps.isNotEmpty()) "host_memory" in caps else true
        val supportsBotLibrary = artifactsEnabled || "artifacts" in caps || "goat_bot_library" in caps || "bot_library" in caps
        _phoneCapabilities.update { current ->
            current + (environmentId to LibraryPhoneCapabilities(supportsBotLibrary, true, supportsHostMemory))
        }
    }

    private fun handleSettingsFrame(environmentId: String, root: JSONObject) {
        val targetEnv = resolveFrameScopeEnv(environmentId, root)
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

    private fun resolveFrameScopeEnv(transportEnvId: String, root: JSONObject): String {
        val raw = root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        if (raw.isEmpty()) return transportEnvId
        return LiveGoatCoreClientProjections.canonicalizeMachineNodeId(raw, localNodeIdToEnvironmentIdSnapshot())
            ?: transportEnvId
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
        val localNodeMap = localNodeIdToEnvironmentIdSnapshot()
        val projected = ArrayList<InboxItem>(completedItems.size)
        val metas = ArrayList<InboxResolutionMeta>(completedItems.size)
        for (obj in completedItems) {
            if (obj.optString("status", "open").lowercase() != "open") continue
            val (item, meta) = LiveGoatCoreClientProjections.parseDecisionItem(
                environmentId = environmentId,
                envName = envName,
                obj = obj,
                nowMs = nowMs,
                localNodeIdToEnvId = localNodeMap,
            ) ?: continue
            projected.add(item)
            metas.add(meta)
        }
        synchronized(inboxLock) {
            disconnectedInboxEnvs.remove(environmentId)
            dismissedBadgeCountByEnv.remove(environmentId)
            inboxByEnv[environmentId] = projected
            val envMetas = LinkedHashMap<String, InboxResolutionMeta>(metas.size)
            metas.forEach { meta -> envMetas[meta.itemId] = meta }
            inboxMetaByEnv[environmentId] = envMetas
        }
        GoatCoreLog.i("Inbox updated env=$environmentId openItems=${projected.size}")
        publishInbox(updateItems = true)
    }

    private fun publishInbox(updateItems: Boolean = true) {
        data class OwnedInboxCandidate(
            val envId: String,
            val item: InboxItem,
            val meta: InboxResolutionMeta?,
            val active: Boolean,
            val rank: Int,
        )

        val (publishedItems, needsYou) = synchronized(inboxLock) {
            fun isActiveInboxHost(envId: String): Boolean =
                isConnected(envId) || envId !in disconnectedInboxEnvs

            val deduped = LinkedHashMap<Pair<String, String>, OwnedInboxCandidate>()
            for ((envId, items) in inboxByEnv) {
                val active = isActiveInboxHost(envId)
                val envMetaMap = inboxMetaByEnv[envId]
                for (item in items) {
                    val meta = envMetaMap?.get(item.id)
                    val isDirect = meta?.remoteMachineNodeId == null
                    val rank = (if (active) 2 else 0) + (if (isDirect) 1 else 0)
                    val key = item.threadId to item.id
                    val existing = deduped[key]
                    if (existing == null || rank > existing.rank) {
                        deduped[key] = OwnedInboxCandidate(envId, item, meta, active, rank)
                    }
                }
            }

            inboxMetaById.clear()
            val visibleItems = ArrayList<InboxItem>(deduped.size)
            var personWaiting = 0
            for (candidate in deduped.values) {
                val meta = candidate.meta
                if (meta != null) {
                    inboxMetaById[meta.itemId] = meta
                    if (meta.requestId.isNotBlank()) inboxMetaById[meta.requestId] = meta
                }
                if (!candidate.active) continue
                val dismissedOverride = dismissedBadgeCountByEnv[candidate.envId]
                if (dismissedOverride == 0) continue
                visibleItems.add(candidate.item)
                if (dismissedOverride != null) continue
                if (!candidate.item.requiresAction) continue
                if (meta?.routedToAgent == true) continue
                personWaiting += 1
            }
            for ((envId, overrideCount) in dismissedBadgeCountByEnv) {
                if (isActiveInboxHost(envId)) {
                    personWaiting += overrideCount.coerceAtLeast(0)
                }
            }
            visibleItems to personWaiting
        }
        workspaceFlow.update { current ->
            if (updateItems) {
                current.copy(inboxItems = publishedItems, needsYouCount = needsYou)
            } else {
                current.copy(needsYouCount = needsYou)
            }
        }
    }

    private fun handlePreviewFrame(root: JSONObject) {
        val subId = root.optNullableString("subId")?.trim().orEmpty()
        if (subId.isNotEmpty()) previewFrameListeners[subId]?.second?.let { cb -> runCatching { cb(root) } }
    }

    private fun handleLiveViewControlChanged(root: JSONObject) {
        val control = root.optJSONObject("control") ?: return
        val rawTid = (control.optNullableString("threadId") ?: root.optNullableString("threadId"))?.trim().orEmpty()
        if (rawTid.isEmpty()) return
        liveViewControlListeners[rawTid]?.forEach { cb -> runCatching { cb(control) } }
    }

    private fun handleNotificationDismissed(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        val reason = root.optNullableString("reason")?.trim().orEmpty()
        val openAsks = root.optInt("threadOpenAsks", -1)
        val badgeCount = if (root.has("badgeCount") && !root.isNull("badgeCount")) root.optInt("badgeCount", -1) else -1
        if (badgeCount >= 0) {
            val hasAuth = synchronized(inboxLock) {
                disconnectedInboxEnvs.remove(environmentId)
                dismissedBadgeCountByEnv[environmentId] = badgeCount.coerceAtLeast(0)
                inboxByEnv.isNotEmpty()
            }
            publishInbox(updateItems = hasAuth)
        }
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        invalidateCardDigestScoped(scopedId)
        cardsStore.applyNotificationDismissedToCard(environmentId, scopedId, reason, openAsks)
        if (reason == "thread_read") {
            threadFlows[scopedId]?.update { c -> if (c == null || c.unreadBelowCount == 0) c else c.copy(unreadBelowCount = 0) }
        }
    }

    private fun clearCardDigestsForEnv(envId: String) {
        cardDigestsByEnv.remove(envId)
        cardDigestIndexByScopedId.entries.removeAll { it.value.first == envId }
    }

    private fun filterChangedCards(envId: String, cards: List<JSONObject>): List<JSONObject> {
        if (cards.isEmpty()) return emptyList()
        val envMap = cardDigestsByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }
        val localNodeMap = localNodeIdToEnvironmentIdSnapshot()
        return cards.filter { card ->
            val id = card.optNonNullString("id").trim()
            if (id.isEmpty()) return@filter true
            val node = card.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
            val canonicalEnv = if (node.isEmpty()) envId
            else LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, localNodeMap) ?: envId
            val raw = card.toString()
            var h = -3750763034362895579L
            for (i in 0 until raw.length) h = (h xor raw[i].code.toLong()) * 1099511628211L
            val sig = h to ((raw.length.toLong() shl 32) or (raw.hashCode().toLong() and 0xFFFFFFFFL))
            val key = "$node\u0000$id"
            cardDigestIndexByScopedId[HostScopedThreadId.format(canonicalEnv, id)] = envId to key
            envMap.put(key, sig) != sig
        }
    }

    companion object {
        const val DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS: Long = 250L
        internal val HANDLED_FRAME_TYPES: Set<String> = setOf(
            "bot_changed", "bot_removed", "cards_reset", "cards_caught_up", "providers", "error", "phone_hello",
            "projects", "usage", "settings", "memory_status", "fleet", "fleet_summary", "fleet_delta", "host_status",
            "card_changed", "cards_changed", "card_page", "card_removed", "terminal_status", "terminal_exited",
            "terminal_opened", "terminal_closed", "terminal_removed", "terminal_changed", "terminals",
            "terminals_snapshot", "terminal_output", "terminal_resized", "inbox", "prompt_suggestion", "thread_reset",
            "thread_caught_up", "thread_event", "thread_event_batch", "item_started", "text_append", "attention",
            "preview_frame", "live_view_control_changed", "board_update", "browser_tab_owner", "computer_use_state",
            "artifact_updated", "artifact_changed", "notification_dismissed",
        )
    }
}
