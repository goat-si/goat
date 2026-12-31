package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.ffi.InboxRef
import si.goat.mobile.core.ffi.RustBackfillMachineRef
import si.goat.mobile.core.ffi.RustHistoryBackfillCommand
import si.goat.mobile.core.ffi.RustNormalizedHostFrame
import si.goat.mobile.core.ffi.RustThreadBackfillState
import si.goat.mobile.core.ffi.RustThreadSessionBinding
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.bots.LiveBotRosterFrames
import si.goat.mobile.features.devtools.LiveTerminalFrameState
import si.goat.mobile.features.git.GitLiveSubscriptionStore
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.MemoryStatus
import si.goat.mobile.features.prs.data.PullRequestLiveSubscriptionStore
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.threads.LiveThreadModels
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.core.transport.WaitingReads
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.threads.detail.ThreadReplayGap

internal data class PhonePushTargetRecord(val baseUrl: String, val accountId: String, val entitlement: String? = null)

internal fun JSONObject.optNonNullString(key: String): String = if (isNull(key)) "" else optString(key, "")

internal fun JSONObject.optNullableString(key: String): String? =
    if (isNull(key)) null else optString(key, "").takeIf { it.isNotBlank() }

internal fun collectJsonObjects(arr: JSONArray): List<JSONObject> = buildList(arr.length()) {
    for (i in 0 until arr.length()) arr.optJSONObject(i)?.let(::add)
}

/**
 * Decodes real `goat2-contracts` `HostFrame` subscription frames arriving over the live Pen
 * WebSocket via Rust R-19C `routeHostFrameJson` (with headless `uniffiStub` parity) and routes
 * all live domains without silently dropping live-sub or push frames (`U-P0-7`, `U-P1-5`).
 */
internal class LiveGoatCoreClientFrames(
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val defaultThreadSnapshot: (String) -> ThreadDetailSnapshot,
    private val isConnected: (String) -> Boolean,
    /** Without the computers that only a hub reaches. The client passes its own. */
    isDirectlyConnected: (String) -> Boolean = isConnected,
    private val onPhoneHelloConnected: (String, String) -> Unit = { _, _ -> },
    private val onFleetUpdated: () -> Unit = {},
    private val onThreadReset: (String) -> Unit = {},
    private val pairedHostsProvider: () -> List<si.goat.mobile.core.transport.PersistedPairedHost> = { emptyList() },
    private val clockMs: () -> Long,
    private val coalesceScope: CoroutineScope? = null,
    private val cardsPublishDebounceMs: Long = DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS,
    private val terminalOutputCoalesceMs: Long = LiveTerminalFrameState.DEFAULT_OUTPUT_COALESCE_MS,
    private val coalesceYieldOnly: Boolean = false,
    private val waitingReads: WaitingReads = WaitingReads(clockMs),
) {
    @Volatile var onTerminalFrame: ((String, JSONObject) -> Unit)? = null
    /** Replaced only by tests. */
    @Volatile internal var threadWork: LiveThreadWorkStore = LiveThreadWorkStore.shared
    @Volatile var onArtifactFrame: ((String, JSONObject) -> Unit)? = null
    @Volatile var onRecordAttachmentThread: ((String, String, String) -> Unit)? = null
    @Volatile var onCardsCaughtUp: ((String) -> Unit)? = null
    @Volatile var onEnvironmentDisconnectedCallback: ((String) -> Unit)? = null
    @Volatile var onPushTargetAvailable: ((String) -> Unit)? = null
    @Volatile var onAttentionFrame: ((String, String) -> Unit)? = null
    @Volatile var onCardsCursorUpdated: ((String, String?) -> Unit)? = null
    @Volatile var onThreadCursorUpdated: ((String, String, String) -> Unit)? = null
    @Volatile var onHostStatusUpdated: ((String, HostStatusRecord) -> Unit)? = null
    @Volatile var onBotWorkChanged: ((String, String, JSONArray) -> Unit)? = null
    @Volatile var onProactiveChanged: ((String, JSONObject) -> Unit)? = null
    @Volatile var onTemporaryWebSessionAlert: ((String, JSONObject) -> Unit)? = null
    @Volatile var onThreadGroupsFrame: ((String, ThreadGroupsSnapshot) -> Unit)? = null
    @Volatile internal var hostFrameRouterOverride: ((String) -> RustNormalizedHostFrame?)? = null

    internal val inboundJsonParseCount = AtomicLong(0L)

    val botRoster = LiveBotRosterFrames(workspaceFlow)
    internal val coverage = LiveThreadCoverage()
    val fleetState = LiveGoatCoreClientFleetState(clockMs)
    val usageAndCatalog = LiveGoatCoreClientUsageAndCatalog(clockMs)

    /** Keeps an account colour on this phone (null: the automatic one) and shows it in open threads at once. */
    fun pickProviderAccent(environmentId: String, instanceId: String, accent: String?) {
        usageAndCatalog.accentPreferences.set(environmentId, instanceId, accent)
        usageAndCatalog.recolorAccounts(environmentId).forEach(threadModels::providers)
    }

    val terminalState = LiveTerminalFrameState(
        clockMs = clockMs,
        coalesceScope = coalesceScope,
        outputCoalesceMs = terminalOutputCoalesceMs,
        coalesceYieldOnly = coalesceYieldOnly,
    )
    val threadModels = LiveThreadModels(usageAndCatalog, threadFlows, clockMs, ::remoteCardWireNodeId)

    internal val cardsStore = LiveGoatCoreClientCardsStore(
        workspaceFlow, threadFlows, streamingDeltaFlows, latestSeqByThread, threadModels,
        onFleetUpdated, { onCardsCaughtUp }, { onCardsCursorUpdated }, ::localNodeIdToEnvironmentIdSnapshot,
        usageAndCatalog::providerDriversFor,
        clockMs, coalesceScope, cardsPublishDebounceMs, coalesceYieldOnly, newestLine = coverage::newest, waitingReads = WaitingReadOverlay(latestSeqByThread) { waitingReads.sequences },
    )

    init { waitingReads.onChanged = { cardsStore.flushCardsNow(forceIfDirtyOnly = false) } }

    internal val threadFrames = LiveGoatCoreClientThreadFrames(
        threadFlows, streamingDeltaFlows, latestSeqByThread, threadModels, defaultThreadSnapshot,
        isConnected, onThreadReset, { onThreadCursorUpdated }, ::recordThreadRequestTarget,
        ::recordAskQuestionId, ::recordAttachmentThread,
        { envId, scopedId, running, excerpt, ts ->
            cardDigests.invalidate(scopedId)
            cardsStore.updateCardFromThreadEvents(envId, scopedId, running, excerpt, ts)
        },
        clockMs, coalesceScope,
    )

    internal val publishCardsCount: AtomicLong get() = cardsStore.publishCardsCount
    internal val dedupedCardsCaughtUpCount: AtomicLong get() = cardsStore.dedupedCaughtUpCount
    val projectsVersion: StateFlow<Long> get() = cardsStore.projectsVersion
    val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> get() = cardsStore.threadsListMetadata
    val threadUsageByScopedId: StateFlow<Map<String, ThreadUsageEvent>> get() = threadFrames.threadUsageByScopedId
    val threadFindMatchesByScopedId: StateFlow<Map<String, ThreadFindMatchesEvent>> get() = threadFrames.threadFindMatchesByScopedId
    val agentCursorsByThread: StateFlow<Map<String, Map<String, JSONObject>>> get() = threadFrames.agentCursorsByThread

    private val _fleetVersion = MutableStateFlow(0L)
    val fleetVersion: StateFlow<Long> = _fleetVersion
    private val _phoneCapabilities = MutableStateFlow<Map<String, LibraryPhoneCapabilities>>(emptyMap())
    val phoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> = _phoneCapabilities
    private val _threadGroupsByEnv = MutableStateFlow<Map<String, ThreadGroupsSnapshot>>(emptyMap())
    val threadGroupsByEnv: StateFlow<Map<String, ThreadGroupsSnapshot>> = _threadGroupsByEnv.asStateFlow()
    private val _attentionEventsByEnv = MutableStateFlow<Map<String, AttentionFrameSnapshot>>(emptyMap())
    val attentionEventsByEnv: StateFlow<Map<String, AttentionFrameSnapshot>> = _attentionEventsByEnv.asStateFlow()
    private val _liveViewRemoteStateByEnv = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val liveViewRemoteStateByEnv: StateFlow<Map<String, JSONObject>> = _liveViewRemoteStateByEnv.asStateFlow()
    private val _botWorkByBotKey = MutableStateFlow<Map<String, JSONArray>>(emptyMap())
    val botWorkByBotKey: StateFlow<Map<String, JSONArray>> = _botWorkByBotKey.asStateFlow()
    private val _proactiveStatusByEnv = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val proactiveStatusByEnv: StateFlow<Map<String, JSONObject>> = _proactiveStatusByEnv.asStateFlow()
    private val _temporaryWebSessionAlertsByEnv = MutableStateFlow<Map<String, JSONObject>>(emptyMap())
    val temporaryWebSessionAlertsByEnv: StateFlow<Map<String, JSONObject>> = _temporaryWebSessionAlertsByEnv.asStateFlow()
    private val _lastRoutedHostFrame = MutableStateFlow<RustNormalizedHostFrame?>(null)
    val lastRoutedHostFrame: StateFlow<RustNormalizedHostFrame?> = _lastRoutedHostFrame.asStateFlow()

    private val memoryStatusByEnv = ConcurrentHashMap<String, MemoryStatus>()
    private val hostSettingsByEnv = ConcurrentHashMap<String, JSONObject>()
    private val hostCapabilitiesByEnv = ConcurrentHashMap<String, Set<String>>()
    private val hostArtifactsEnabledByEnv = ConcurrentHashMap<String, Boolean>()
    private val terminalResumeByKey = ConcurrentHashMap<String, JSONObject>()

    val inbox = LiveInboxLists(workspaceFlow, isDirectlyConnected, ::localNodeIdToEnvironmentIdSnapshot, clockMs)
    /** Every computer and thread that showed a request with this id. Two computers can use one id. */
    private val threadRequestTargets = ConcurrentHashMap<String, Set<Pair<String, String>>>()
    private val askQuestionIds = ConcurrentHashMap<String, String>()

    private val previewFrameListeners = ConcurrentHashMap<String, Pair<String?, (JSONObject) -> Unit>>()
    private val liveViewControlListeners = ConcurrentHashMap<String, MutableSet<(JSONObject) -> Unit>>()
    private val liveViewRemoteListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val boardUpdateListeners = Collections.newSetFromMap(ConcurrentHashMap<(JSONObject) -> Unit, Boolean>())
    private val browserTabOwnerListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val computerUseStateListeners = Collections.newSetFromMap(ConcurrentHashMap<(String, JSONObject) -> Unit, Boolean>())
    private val pushTargetsByEnv = ConcurrentHashMap<String, PhonePushTargetRecord>()
    private val phoneIdsByEnv = ConcurrentHashMap<String, String>()
    private val localNodeIdToEnvId = ConcurrentHashMap<String, String>()
    private val cardDigests = LiveGoatCoreClientCardDigests(::localNodeIdToEnvironmentIdSnapshot)
    internal val cardRoutes = LiveGoatCoreClientCardRoutes()
    @Volatile internal var sendFrame: (String, JSONObject) -> Boolean = { _, _ -> false }
    @Volatile internal var firstCards: LiveCardsFirstRequest? = null
    internal val groupsAndJobs = LiveGroupsAndJobs(::localNodeIdToEnvironmentIdSnapshot, { env, frame -> sendFrame(env, frame) })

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
        return buildSet {
            add(trimmed)
            localNodeIdToEnvironmentIdSnapshot().forEach { (nodeId, envId) -> if (envId == trimmed && nodeId.isNotBlank()) add(nodeId) }
        }
    }

    internal fun isLocalEnvironmentNode(environmentId: String, nodeId: String): Boolean {
        val cleanNode = nodeId.trim()
        return cleanNode.isNotEmpty() && (cleanNode == environmentId.trim() || cleanNode in localNodeIdsFor(environmentId))
    }

    fun pinOrderKeyFor(scopedThreadId: String): String? = cardsStore.pinOrderKeyFor(scopedThreadId)
    fun setPinOrderKey(scopedThreadId: String, orderKey: String) = cardsStore.setPinOrderKey(scopedThreadId, orderKey)
    fun markListPageSubId(subId: String) = cardsStore.markListPageSubId(subId)
    fun cardsCursorFor(environmentId: String): String? = cardsStore.cardsCursorFor(environmentId)
    fun persistableCardsBaselineJson(environmentId: String): String? = cardsStore.persistableBaselineJson(environmentId)
    fun restorePersistedCardsBaseline(environmentId: String, baselineJson: String?): String? = cardsStore.restorePersistedBaseline(environmentId, baselineJson)
    fun cardPagesFor(environmentId: String? = null, projectKey: String? = null): List<ProjectCardPageRecord> = cardsStore.cardPagesFor(environmentId, projectKey)
    fun markThreadVisitedLocally(scopedId: String, visitedAtEpochMs: Long) = markThreadsVisitedLocally(listOf(scopedId), visitedAtEpochMs)
    /** Marks threads read on this phone and publishes the list once. */
    fun markThreadsVisitedLocally(scopedIds: List<String>, visitedAtEpochMs: Long) {
        scopedIds.forEach(cardDigests::invalidate)
        cardsStore.markThreadsVisitedLocally(scopedIds, visitedAtEpochMs)
    }
    /** The computer no longer has these threads. They leave the saved list too. */
    internal fun dropCards(environmentId: String, threads: List<HostScopedThreadId>) {
        removeCards(environmentId, threads)
        forgetSavedCards(environmentId, threads)
    }
    internal fun removeCards(environmentId: String, threads: List<HostScopedThreadId>) = threads.forEach {
        cardDigests.invalidate(it.compositeId); cardsStore.removeCard(environmentId, it.environmentId, it.threadId)
    }
    internal fun forgetSavedCards(environmentId: String, threads: List<HostScopedThreadId>) = threads.forEach { firstCards?.forgetSaved(environmentId, it) }
    fun onEnvironmentDisconnected(environmentId: String) {
        threadWork.disconnected(environmentId)
        cardDigests.clearEnvironment(environmentId)
        waitingReads.hostGone(environmentId)
        cardsStore.onEnvironmentDisconnected(environmentId); groupsAndJobs.disconnect(environmentId)
        inbox.onDisconnected(environmentId); firstCards?.endConnection(environmentId)
        onEnvironmentDisconnectedCallback?.invoke(environmentId)
    }
    fun projectsForEnvironment(environmentId: String): List<LiveProjectRecord> = cardsStore.projectsForEnvironment(environmentId)
    fun allProjects(): List<Pair<String, LiveProjectRecord>> = cardsStore.allProjects()
    fun allNewTaskProjects(): List<NewTaskProject> = cardsStore.allNewTaskProjects()
    fun hasAuthoritativeCards(): Boolean = cardsStore.hasAuthoritativeCards()
    fun remoteCardHub(nodeId: String): Pair<String, String>? = cardsStore.remoteCardHub(nodeId)
    fun remoteCardWireNodeId(canonicalNodeId: String): String? = cardsStore.remoteCardWireNodeId(canonicalNodeId)
    internal fun flushCardsNow(forceIfDirtyOnly: Boolean = true) = cardsStore.flushCardsNow(forceIfDirtyOnly)

    fun isNonAssistantStreamItem(environmentId: String, threadId: String, itemId: String): Boolean = threadFrames.isNonAssistantStreamItem(environmentId, threadId, itemId)
    fun isRawTextAppendDriven(environmentId: String, threadId: String, itemId: String): Boolean = threadFrames.isRawTextAppendDriven(environmentId, threadId, itemId)
    fun clearRawStreamBuffer(scopedThreadId: String) = threadFrames.clearRawStreamBuffer(scopedThreadId)
    fun resolveStreamScopeEnv(transportEnvId: String, rawThreadId: String): String = threadFrames.resolveStreamScopeEnv(transportEnvId, rawThreadId)
    fun threadCursorFor(scopedThreadId: String): String? = threadFrames.threadCursorFor(scopedThreadId)
    fun evictThread(scopedId: String) = threadFrames.evictThread(scopedId)
    fun latestReadUserRowId(itemsNewestFirst: List<ThreadFeedItem>): String? = threadFrames.latestReadUserRowId(itemsNewestFirst)

    // R-17B ThreadSessionHandle replayGap & backfill forwarding seams
    internal fun setThreadSessionForTests(binding: RustThreadSessionBinding?) { threadFrames.threadSessionOverride = binding }
    fun replayGapState(environmentId: String, rawThreadId: String): RustThreadBackfillState? = threadFrames.replayGapState(environmentId, rawThreadId)
    fun beginHistoryBackfill(
        environmentId: String, rawThreadId: String, reqId: String, machine: RustBackfillMachineRef? = null, limit: Int = 100, maxBytes: Int? = null,
    ): RustHistoryBackfillCommand? = threadFrames.beginHistoryBackfill(environmentId, rawThreadId, reqId, machine, limit, maxBytes)
    fun failHistoryBackfill(environmentId: String, rawThreadId: String, reqId: String, errorMessage: String): Boolean =
        threadFrames.failHistoryBackfill(environmentId, rawThreadId, reqId, errorMessage)
    fun reconcilePageReadWithReplayGap(
        environmentId: String, rawThreadId: String, requestedBeforeSeq: Long?, lineSeqs: List<Long>, hasMore: Boolean, isInternal: Boolean = false,
    ): RustThreadBackfillState? = threadFrames.reconcilePageReadWithReplayGap(environmentId, rawThreadId, requestedBeforeSeq, lineSeqs, hasMore, isInternal)
    fun noteThreadWindowEvicted(environmentId: String, rawThreadId: String, oldestRetainedSeq: Long): RustThreadBackfillState? =
        threadFrames.noteThreadWindowEvicted(environmentId, rawThreadId, oldestRetainedSeq)
    fun registerBackfillWaiter(reqId: String, environmentId: String = "", scopedThreadId: String = "") =
        threadFrames.registerBackfillWaiter(reqId, environmentId, scopedThreadId)
    fun removeBackfillWaiter(reqId: String) = threadFrames.removeBackfillWaiter(reqId)

    fun memoryStatusFor(environmentId: String): MemoryStatus? = memoryStatusByEnv[environmentId]
    fun hostSettingsFor(environmentId: String): JSONObject? = hostSettingsByEnv[environmentId]
    fun hostSupportsCapability(environmentId: String, capability: String): Boolean = hostCapabilitiesByEnv[environmentId]?.contains(capability) == true

    /** Null while the computer has not said so on this connection. A hello without a list leaves it to the status, which [isLast] no longer waits for. */
    fun readsQuotedReply(environmentId: String, isLast: Boolean = false): Boolean? {
        val capabilities = hostCapabilitiesByEnv[environmentId]
        val status = fleetState.hostStatus(environmentId)?.quotedReply
        if (status == true || capabilities?.contains(QuoteSendForms.CAPABILITY) == true) return true
        val hasSaid = status != null || if (isLast) capabilities != null else !capabilities.isNullOrEmpty()
        return if (hasSaid) false else null
    }
    fun pushTargetFor(environmentId: String): PhonePushTargetRecord? = pushTargetsByEnv[environmentId]
    fun phoneIdFor(environmentId: String): String? = phoneIdsByEnv[environmentId]
    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = (inbox.listing(itemId) ?: inbox.find(InboxRef(itemId = itemId)))?.meta
    fun hasAuthoritativeInbox(): Boolean = inbox.hasLists()
    fun browserTabOwnerEpochFor(scopedThreadId: String): String? = threadFrames.browserTabOwnerEpochFor(scopedThreadId)
    fun terminalResumeFor(environmentId: String, terminalId: String): JSONObject? = terminalResumeByKey["$environmentId::$terminalId"]

    fun recordAttachmentThread(environmentId: String, rawThreadId: String, attachmentId: String) {
        onRecordAttachmentThread?.invoke(environmentId, rawThreadId, attachmentId)
    }
    fun recordThreadRequestTarget(requestId: String, environmentId: String, rawThreadId: String) {
        if (requestId.isBlank() || environmentId.isBlank() || rawThreadId.isBlank()) return
        // A computer can also be named by its node, and is still one computer.
        val owner = localNodeIdToEnvironmentIdSnapshot()[environmentId] ?: environmentId
        threadRequestTargets.merge(requestId, setOf(owner to rawThreadId)) { known, new -> known + new }
    }

    /** Null also when the id alone does not say which request is meant. */
    fun threadRequestTarget(requestId: String): Pair<String, String>? = threadRequestTargets[requestId]?.singleOrNull()
    fun recordAskQuestionId(askId: String, questionId: String) {
        if (askId.isNotBlank() && questionId.isNotBlank()) askQuestionIds[askId] = questionId
    }
    fun askQuestionId(askId: String): String? = askQuestionIds[askId]

    fun registerPreviewFrameListener(subId: String, environmentId: String? = null, listener: (JSONObject) -> Unit): AutoCloseable {
        if (subId.isBlank()) return AutoCloseable {}
        previewFrameListeners[subId] = environmentId to listener
        return AutoCloseable { previewFrameListeners.remove(subId) }
    }
    fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable {
        val rawTid = HostScopedThreadId.parse(threadId).threadId.trim()
        if (rawTid.isEmpty()) return AutoCloseable {}
        val bucket = liveViewControlListeners.computeIfAbsent(rawTid) { Collections.newSetFromMap(ConcurrentHashMap()) }
        bucket.add(listener)
        return AutoCloseable { bucket.remove(listener); if (bucket.isEmpty()) liveViewControlListeners.remove(rawTid, bucket) }
    }
    fun registerLiveViewRemoteListener(listener: (String, JSONObject) -> Unit): AutoCloseable {
        liveViewRemoteListeners.add(listener)
        return AutoCloseable { liveViewRemoteListeners.remove(listener) }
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
        val event = JSONObject().put("type", "preview_frame").put("event", JSONObject().put("type", "unavailable").put("reason", "disconnected"))
        for ((_, entry) in previewFrameListeners) if (entry.first == null || entry.first == environmentId) runCatching { entry.second(event) }
    }

    /** False only when a host says that the machine is away. */
    fun isMachineOnline(nodeId: String): Boolean = fleetState.allMachines().firstOrNull { it.nodeId == nodeId }?.isOnline ?: true

    fun clearEnvironment(environmentId: String) {
        waitingReads.forgetHost(environmentId)
        cardsStore.clearEnvironment(environmentId); groupsAndJobs.clearEnvironment(environmentId); firstCards?.clearEnvironment(environmentId)
        threadFrames.clearEnvironment(environmentId)
        memoryStatusByEnv.remove(environmentId)
        hostSettingsByEnv.remove(environmentId)
        hostCapabilitiesByEnv.remove(environmentId)
        hostArtifactsEnabledByEnv.remove(environmentId)
        _phoneCapabilities.update { it - environmentId }
        _threadGroupsByEnv.update { it - environmentId }
        _attentionEventsByEnv.update { it - environmentId }
        _liveViewRemoteStateByEnv.update { it - environmentId }
        _proactiveStatusByEnv.update { it - environmentId }
        _temporaryWebSessionAlertsByEnv.update { it - environmentId }
        _botWorkByBotKey.update { map -> map.filterKeys { !it.startsWith("$environmentId::") } }
        terminalResumeByKey.keys.removeAll { it.startsWith("$environmentId::") }
        GitLiveSubscriptionStore.clearEnvironment(environmentId)
        PullRequestLiveSubscriptionStore.clearEnvironment(environmentId)
        SettingsLiveSubscriptionStore.clearEnvironment(environmentId)
        _fleetVersion.value += 1L
        inbox.remove(environmentId)
        for (id in threadRequestTargets.keys) threadRequestTargets.computeIfPresent(id) { _, all -> all.filter { it.first != environmentId }.toSet().ifEmpty { null } }
        botRoster.disconnect(environmentId)
        botRoster.clearHostPoolState(environmentId)
        fleetState.clearEnvironment(environmentId)
        usageAndCatalog.clearEnvironment(environmentId)
        threadModels.clearEnvironment(environmentId)
        terminalState.clearEnvironment(environmentId)
        PromptSuggestionFrameStore.clearEnvironment(environmentId)
        pushTargetsByEnv.remove(environmentId)
        phoneIdsByEnv.remove(environmentId)
        cardDigests.clearEnvironment(environmentId)
        localNodeIdToEnvId.entries.removeAll { it.value == environmentId }
        notifyPreviewEnvironmentDisconnected(environmentId)
        cardsStore.flushCardsNow(forceIfDirtyOnly = true)
        inbox.publish()
        onFleetUpdated()
    }

    /** Routes a raw frame through Rust R-19C `route_host_frame_json` (with headless `uniffiStub` null fallback). */
    internal fun routeHostFrameMetadata(rawJson: String): RustNormalizedHostFrame? =
        hostFrameRouterOverride?.invoke(rawJson) ?: DirectWave19RoutingAndDeliveryUniFfi.routeHostFrameJson(rawJson)

    fun handleInboundFrame(environmentId: String, socketId: String, rawJson: String): String? {
        val fastType = UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson)
        if (fastType != null && fastType in SKIPPED_NON_SUBSCRIPTION_FRAME_TYPES) return fastType
        if (fastType != null && fastType !in HANDLED_FRAME_TYPES) return fastType
        val routed = if (fastType == "text_append" && hostFrameRouterOverride == null) null else routeHostFrameMetadata(rawJson)
        if (routed != null) _lastRoutedHostFrame.value = routed
        inboundJsonParseCount.incrementAndGet()
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return routed?.wireType ?: fastType
        val type = routed?.wireType?.ifBlank { null } ?: root.optString("type", "")
        val targetEnv = resolveFrameScopeEnv(environmentId, root, routed?.machineNodeId)
        if (groupsAndJobs.take(environmentId, socketId, type, root, rawJson)) return type
        when (type) {
            "cards_caught_up" -> {
                val existing = botRoster.machines.value[environmentId]
                val sub = routed?.subId ?: root.optNullableString("subId")
                val alreadyReady = root.isNull("machine") && existing != null && existing.socket == socketId &&
                    existing.ready && !existing.resetAfterReady && existing.error == null &&
                    (sub == null || existing.subscription == sub)
                if (!alreadyReady) botRoster.accept(environmentId, socketId, root)
            }
            "bot_changed", "bot_removed", "cards_reset", "providers", "error" ->
                botRoster.accept(environmentId, socketId, root)
        }
        when (type) {
            "phone_hello" -> { firstCards?.noteHello(environmentId, socketId, root); ThreadHostAccessStore.acceptFrame(environmentId, root); HostLiveFeatureFrameBus.dispatch(targetEnv, root); handlePhoneHello(environmentId, socketId, root) }
            "projects" -> {
                cardDigests.clearEnvironment(environmentId)
                cardsStore.handleProjectsFrame(environmentId, root)
                HostLiveFeatureFrameBus.dispatch(environmentId, root)
            }
            "thread_groups" -> { handleThreadGroupsFrame(targetEnv, root); HostLiveFeatureFrameBus.dispatch(targetEnv, root) }
            "providers" -> { usageAndCatalog.handleProvidersFrame(environmentId, root, targetEnv); threadModels.providers(targetEnv); cardsStore.onProvidersUpdated(targetEnv) }
            "usage" -> usageAndCatalog.handleUsageFrame(environmentId, root)
            "settings" -> { root.optJSONObject("settings")?.let { hostSettingsByEnv[targetEnv] = it }; HostLiveFeatureFrameBus.dispatch(targetEnv, root) }
            "memory_status" -> { handleMemoryStatusFrame(environmentId, root); HostLiveFeatureFrameBus.dispatch(targetEnv, root) }
            "fleet" -> if (fleetState.handleFleetFrame(environmentId, root)) { _fleetVersion.value += 1L; onFleetUpdated() }
            "fleet_summary" -> if (fleetState.handleFleetSummaryFrame(environmentId, root)) { _fleetVersion.value += 1L; onFleetUpdated() }
            "fleet_delta" -> if (fleetState.handleFleetDeltaFrame(environmentId, root)) { _fleetVersion.value += 1L; onFleetUpdated() }
            "host_status" -> {
                ThreadHostAccessStore.acceptFrame(environmentId, root)
                handleHostStatusFrame(environmentId, root, socketId)
                HostLiveFeatureFrameBus.dispatch(environmentId, root)
            }
            "cards_reset" -> {
                cardDigests.clearEnvironment(environmentId)
                val keepsRows = firstCards?.keepsRowsOver(environmentId, root) == true
                firstCards?.noteReset(environmentId, root) // First, so that no page from before it comes after it.
                cardsStore.handleCardsReset(environmentId, root, keepsRows)
                firstCards?.readAgain()
            }
            "card_changed", "cards_changed" -> {
                val list = if (type == "card_changed") listOfNotNull(root.optJSONObject("card"))
                else collectJsonObjects(root.optJSONArray("cards") ?: return type)
                cardRoutes.dispatch(list); firstCards?.noteCards(environmentId, list)
                val changed = cardDigests.changed(environmentId, list, rawJson, if (type == "card_changed") "card" else "cards")
                if (changed.isNotEmpty()) cardsStore.upsertSerializedCards(environmentId, changed)
            }
            "card_page" -> cardsStore.handleCardPageFrame(environmentId, root)
            "card_removed" -> {
                val threadId = (routed?.threadId ?: root.optNullableString("threadId"))?.trim().orEmpty()
                if (threadId.isNotEmpty()) { val id = HostScopedThreadId.format(targetEnv, threadId); firstCards?.noteRemoved(environmentId, id); cardDigests.invalidate(id); cardsStore.removeCard(environmentId, targetEnv, threadId) }
            }
            "cards_caught_up" -> {
                firstCards?.leftOut(environmentId, root)?.let { dropCards(environmentId, it) }
                val showsAlready = cardsStore.handleCardsCaughtUp(environmentId, root, isOnlyActive = firstCards?.sendsOnlyActive(environmentId) == true)
                if (showsAlready && root.isNull("machine")) firstCards?.noteShown(environmentId)
            }
            "terminal_status", "terminal_exited", "terminal_opened", "terminal_closed",
            "terminal_removed", "terminal_changed", "terminals", "terminals_snapshot", "terminal_resume" -> {
                when (type) {
                    "terminal_status" -> terminalState.handleTerminalStatus(environmentId, root)
                    "terminal_exited" -> terminalState.handleTerminalExited(environmentId, root)
                    "terminal_resume" -> {
                        val tid = (routed?.terminalId ?: root.optNullableString("terminalId"))?.trim().orEmpty()
                        if (tid.isNotEmpty()) terminalResumeByKey["$environmentId::$tid"] = root
                    }
                }
                onTerminalFrame?.invoke(environmentId, root)
            }
            "terminal_output" -> terminalState.handleTerminalOutput(environmentId, root)
            "terminal_resized" -> terminalState.handleTerminalResized(environmentId, root)
            "inbox" -> { inbox.handleFrame(environmentId, root); HostLiveFeatureFrameBus.dispatch(targetEnv, root) }
            "attention" -> {
                val snap = AttentionFrameSnapshot(
                    subId = routed?.subId ?: root.optNonNullString("subId"),
                    events = root.optJSONArray("events")?.let(::collectJsonObjects).orEmpty(),
                    hasGap = routed?.requiresResync == true || (root.has("gap") && !root.isNull("gap")),
                )
                _attentionEventsByEnv.update { it + (targetEnv to snap) }
                onAttentionFrame?.invoke(environmentId, rawJson)
                HostLiveFeatureFrameBus.dispatch(targetEnv, root)
            }
            "prompt_suggestion" -> PromptSuggestionFrameStore.handlePromptSuggestionFrame(targetEnv, root)
            "thread_usage" -> threadFrames.handleThreadUsage(targetEnv, root)
            "thread_find_matches" -> threadFrames.handleThreadFindMatches(targetEnv, root)
            "history_backfill" -> threadFrames.handleHistoryBackfill(environmentId, rawJson, root, targetEnv)
            "thread_reset" -> {
                val resetId = routed?.threadId ?: root.optNullableString("threadId").orEmpty()
                PromptSuggestionFrameStore.clearThread(targetEnv, resetId)
                coverage.forget(HostScopedThreadId.format(targetEnv, resetId.trim()))
                threadFrames.handleThreadReset(targetEnv, root)
            }
            "thread_caught_up" -> {
                val scopedId = HostScopedThreadId.format(targetEnv, (routed?.threadId ?: root.optNullableString("threadId")).orEmpty().trim())
                val closed = coverage.caughtUp(scopedId)
                threadFrames.noteReplayGap(scopedId, closed, ThreadReplayGap.of(root))
                threadFrames.handleThreadCaughtUp(environmentId, rawJson, root, targetEnv, coverage.newest(scopedId))
                threadWork.caughtUp(environmentId, scopedId, root)
            }
            "thread_live_work" ->
                threadWork.apply(HostScopedThreadId.format(targetEnv, (routed?.threadId ?: root.optNullableString("threadId")).orEmpty().trim()), rawJson)
            "thread_event", "thread_event_batch" -> {
                val rawThreadId = (routed?.threadId ?: root.optNullableString("threadId"))?.trim().orEmpty()
                if (rawThreadId.isEmpty()) return type
                val lines = if (type == "thread_event") listOfNotNull(root.optJSONObject("line"))
                else collectJsonObjects(root.optJSONArray("lines") ?: return type)
                val scopedId = HostScopedThreadId.format(targetEnv, rawThreadId)
                val isOver = coverage.accept(scopedId, lines, threadFlows[scopedId], clockMs()) { threadFrames.applyThreadLines(targetEnv, rawThreadId, it, false, environmentId) }
                if (isOver) threadFrames.clearRawStreamBuffer(scopedId)
            }
            "item_started" -> threadFrames.handleItemStarted(environmentId, root)
            "text_append" -> threadFrames.handleTextAppend(environmentId, root)
            "vcs_branch_changed", "workspace_watching", "workspace_changed", "vcs_status_changed", "git_action_progress" ->
                GitLiveSubscriptionStore.acceptFrame(root, targetEnv)
            "pull_request_changed", "pull_request_refreshes" ->
                PullRequestLiveSubscriptionStore.acceptFrame(targetEnv, root)
            "fleet_usage", "fleet_usage_delta", "project_clones", "storage_cleanup_report", "storage_cleanup_run",
            "appearance_updated", "keybindings_updated", "sign_in_changed", "phones",
            "phone_pairing", "phone_pairing_ended", "phone_invite_ended" -> {
                SettingsLiveSubscriptionStore.acceptFrame(targetEnv, root)
                if (type == "storage_cleanup_report" || type == "storage_cleanup_run") HostLiveFeatureFrameBus.dispatch(targetEnv, root)
            }
            "bot_work_changed" -> {
                val botId = (routed?.botId ?: root.optNullableString("botId"))?.trim().orEmpty()
                val rows = root.optJSONArray("rows") ?: JSONArray()
                if (botId.isNotEmpty()) {
                    _botWorkByBotKey.update { it + ("$targetEnv::$botId" to rows) }
                    onBotWorkChanged?.invoke(targetEnv, botId, rows)
                }
            }
            "proactive_changed" -> root.optJSONObject("status")?.let { status ->
                _proactiveStatusByEnv.update { it + (targetEnv to status) }
                onProactiveChanged?.invoke(targetEnv, status)
            }
            "temporary_web_session_alert" -> root.optJSONObject("alert")?.let { alert ->
                _temporaryWebSessionAlertsByEnv.update { it + (targetEnv to alert) }
                onTemporaryWebSessionAlert?.invoke(targetEnv, alert)
            }
            "agent_cursor" -> threadFrames.handleAgentCursor(targetEnv, root)
            "preview_frame" -> {
                val subId = (routed?.subId ?: root.optNullableString("subId"))?.trim().orEmpty()
                if (subId.isNotEmpty()) previewFrameListeners[subId]?.second?.let { cb -> runCatching { cb(root) } }
            }
            "live_view_control_changed" -> handleLiveViewControlChanged(root)
            "live_view_remote_changed" -> root.optJSONObject("state")?.let { state ->
                _liveViewRemoteStateByEnv.update { it + (targetEnv to state) }
                liveViewRemoteListeners.forEach { listener -> runCatching { listener(targetEnv, state) } }
            }
            "board_update" -> boardUpdateListeners.forEach { listener -> runCatching { listener(root) } }
            "browser_tab_owner", "browser_tab_owners_caught_up" -> {
                if (type == "browser_tab_owners_caught_up") {
                    // What the shared core read counts, also when it says that the host did not say.
                    routed?.let { root.put("tabsComplete", it.tabsComplete ?: JSONObject.NULL) }
                    val tid = (routed?.threadId ?: root.optNullableString("threadId"))?.trim().orEmpty()
                    val epoch = routed?.epoch ?: root.optNullableString("ownerEpoch")
                    if (tid.isNotEmpty() && !epoch.isNullOrBlank()) {
                        threadFrames.recordBrowserTabOwnerEpoch(HostScopedThreadId.format(targetEnv, tid), epoch)
                    }
                }
                browserTabOwnerListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            }
            "computer_use_state" -> computerUseStateListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
            "artifact_updated", "artifact_changed" ->
                runCatching { onArtifactFrame?.invoke(targetEnv, root) ?: ArtifactInvalidationEpochStore.handleArtifactUpdatedFrame(targetEnv, root) }
            "notification_dismissed" -> handleNotificationDismissed(environmentId, root)
            "error" -> {
                terminalState.subscriptionErrors.accept(root)
                browserTabOwnerListeners.forEach { listener -> runCatching { listener(environmentId, root) } }
                val errReqId = routed?.reqId ?: root.optNullableString("reqId").orEmpty()
                val errMsg = routed?.errorMessage ?: root.optString("message", "")
                val errCode = routed?.errorCode ?: root.optString("code", "unknown")
                if (errReqId.isNotBlank()) threadFrames.failBackfillWaiter(errReqId, errMsg)
                GoatCoreLog.w("Host error frame env=$environmentId code=$errCode reqId=$errReqId subId=${routed?.subId ?: root.optString("subId", "")} msg=$errMsg")
            }
        }
        waitingReads.onFrame(environmentId, socketId, type, root, ::isMachineOnline)
        return type
    }

    private fun handleHostStatusFrame(environmentId: String, root: JSONObject, socketId: String) {
        if (root.has("artifacts") && !root.isNull("artifacts")) {
            hostArtifactsEnabledByEnv[environmentId] = root.optBoolean("artifacts", false)
            publishPhoneCapabilities(environmentId)
        }
        if (fleetState.handleHostStatusFrame(environmentId, root, socketId)) {
            fleetState.hostStatus(environmentId)?.let { status ->
                botRoster.onHostStatus(environmentId, status, localNodeIdsFor(environmentId))
                onHostStatusUpdated?.invoke(environmentId, status)
            }
            _fleetVersion.value += 1L
            onFleetUpdated()
        }
    }

    private fun handleThreadGroupsFrame(targetEnv: String, root: JSONObject) {
        val incoming = root.optJSONArray("groups")?.let(::collectJsonObjects).orEmpty()
        val isContinuation = !root.optNullableString("cursor").isNullOrBlank()
        val subId = root.optNonNullString("subId")
        fun groupKey(g: JSONObject) = g.optNonNullString("groupId").ifEmpty { g.optNonNullString("id") }.ifEmpty { g.toString() }
        var applied: ThreadGroupsSnapshot? = null
        _threadGroupsByEnv.update { current ->
            val prev = current[targetEnv]
            if (isContinuation && (prev == null || prev.subId != subId)) return@update current
            val merged = if (isContinuation) {
                LinkedHashMap<String, JSONObject>().apply {
                    prev?.groups.orEmpty().forEach { put(groupKey(it), it) }
                    incoming.forEach { put(groupKey(it), it) }
                }.values.toList()
            } else incoming
            ThreadGroupsSnapshot(subId, merged, root.optNullableString("nextCursor"), root.optBoolean("hasMore", false))
                .also { applied = it }.let { current + (targetEnv to it) }
        }
        applied?.let { onThreadGroupsFrame?.invoke(targetEnv, it) }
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
        root.optNullableString("phoneId")?.trim()?.takeIf(String::isNotEmpty)?.let { phoneIdsByEnv[environmentId] = it }
        root.optJSONObject("push")?.let { pushObj ->
            val baseUrl = pushObj.optNullableString("baseUrl")?.trim().orEmpty()
            val accountId = pushObj.optNullableString("accountId")?.trim().orEmpty()
            if (baseUrl.isNotEmpty() && accountId.isNotEmpty()) {
                pushTargetsByEnv[environmentId] = PhonePushTargetRecord(baseUrl, accountId, pushObj.optNullableString("entitlement")?.trim())
                onPushTargetAvailable?.invoke(environmentId)
            }
        }
        GoatCoreLog.i("Received phone_hello env=$environmentId reportedEnv=$reportedEnv label=$label")
        onPhoneHelloConnected(environmentId, socketId)
        inbox.onConnected(environmentId)
        botRoster.accept(environmentId, socketId, root)
        fleetState.hostStatus(environmentId)?.let { botRoster.onHostStatus(environmentId, it, localNodeIdsFor(environmentId)) }
        val capsArr = root.optJSONObject("hello")?.optJSONArray("capabilities") ?: root.optJSONArray("capabilities")
        hostCapabilitiesByEnv[environmentId] = if (capsArr != null) {
            buildSet(capsArr.length()) {
                for (i in 0 until capsArr.length()) if (!capsArr.isNull(i)) capsArr.optString(i, "").trim().takeIf(String::isNotEmpty)?.let(::add)
            }
        } else emptySet()
        publishPhoneCapabilities(environmentId, hasExplicitCaps = capsArr != null)
        if (label.isNotEmpty()) {
            workspaceFlow.update { current ->
                val conn = current.connectionState
                val updatedConn = if (conn is CoreConnectionState.Connected && conn.environmentId == environmentId) conn.copy(environmentName = label) else conn
                current.copy(connectionState = updatedConn, activeEnvironmentName = current.activeEnvironmentName.takeUnless { it.isNullOrBlank() } ?: label)
            }
        }
    }

    private fun publishPhoneCapabilities(envId: String, hasExplicitCaps: Boolean = hostCapabilitiesByEnv.containsKey(envId)) {
        val caps = hostCapabilitiesByEnv[envId].orEmpty()
        val supportsHostMemory = !(hasExplicitCaps && caps.isNotEmpty()) || "host_memory" in caps
        val supportsBotLibrary = hostArtifactsEnabledByEnv[envId] == true || "artifacts" in caps || "goat_bot_library" in caps || "bot_library" in caps
        _phoneCapabilities.update { it + (envId to LibraryPhoneCapabilities(supportsBotLibrary, true, supportsHostMemory)) }
    }

    private fun handleMemoryStatusFrame(environmentId: String, root: JSONObject) {
        val s = root.optJSONObject("status") ?: root; memoryStatusByEnv[environmentId] = MemoryStatus(s.optInt("fileCount", 0).coerceAtLeast(0), s.optInt("conflictCount", 0).coerceAtLeast(0), s.optBoolean("syncEnabled", false), s.optNonNullString("memoryRootPath").trim().ifEmpty { null })
    }

    private fun resolveFrameScopeEnv(transportEnvId: String, root: JSONObject, routedMachineNodeId: String? = null): String {
        val raw = routedMachineNodeId?.trim()?.takeIf(String::isNotEmpty)
            ?: root.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
        if (raw.isEmpty()) return transportEnvId
        return LiveGoatCoreClientProjections.canonicalizeMachineNodeId(raw, localNodeIdToEnvironmentIdSnapshot()) ?: transportEnvId
    }

    private fun handleLiveViewControlChanged(root: JSONObject) {
        val control = root.optJSONObject("control") ?: return
        val rawTid = (control.optNullableString("threadId") ?: root.optNullableString("threadId"))?.trim().orEmpty()
        if (rawTid.isNotEmpty()) liveViewControlListeners[rawTid]?.forEach { cb -> runCatching { cb(control) } }
    }

    private fun handleNotificationDismissed(environmentId: String, root: JSONObject) {
        val rawThreadId = root.optNullableString("threadId")?.trim().orEmpty()
        val reason = root.optNullableString("reason")?.trim().orEmpty()
        val openAsks = root.optInt("threadOpenAsks", -1)
        val badgeCount = if (root.has("badgeCount") && !root.isNull("badgeCount")) root.optInt("badgeCount", -1) else -1
        if (badgeCount >= 0) inbox.onBadgeCount(environmentId, badgeCount)
        if (rawThreadId.isEmpty()) return
        val scopedId = HostScopedThreadId.format(environmentId, rawThreadId)
        cardDigests.invalidate(scopedId)
        cardsStore.applyNotificationDismissedToCard(environmentId, scopedId, reason, openAsks)
        if (reason == "thread_read") {
            threadFlows[scopedId]?.update { c -> if (c == null || c.unreadBelowCount == 0) c else c.copy(unreadBelowCount = 0) }
        }
    }

    companion object {
        const val DEFAULT_CARDS_PUBLISH_DEBOUNCE_MS: Long = 250L
        private val SKIPPED_NON_SUBSCRIPTION_FRAME_TYPES: Set<String> = setOf("command_result", "pong", "ping", "client_pong")
        private val NON_SUBSCRIPTION_HOST_FRAMES: Set<String> = setOf(
            "command_result", "ping", "client_pong", "mesh_hello", "page", "phone_alert", "push_seal_key", "vcs_commits", "vcs_diff", "vcs_patch",
            "vcs_diff_file_contents", "checkpoint_restore", "checkpoint_redo", "screen_tab_request",
            "screen_browser_policy", "screen_tab_cancel", "show_permission_guide", "close_permission_guide",
        )
        private val LEGACY_FRAME_ALIASES: Set<String> = setOf(
            "terminal_opened", "terminal_closed", "terminal_removed", "terminal_changed", "terminals", "terminals_snapshot", "artifact_changed",
        )

        /** Returns all canonical `snake_case` `HostFrame` wire types from Rust R-19C (or headless fallback). */
        fun knownHostFrameWireTypes(): List<String> =
            DirectWave19RoutingAndDeliveryUniFfi.knownHostFrameWireTypes()?.takeIf { it.isNotEmpty() } ?: ALL_HOST_FRAME_WIRE_TYPES

        internal val HANDLED_FRAME_TYPES: Set<String> =
            (ALL_HOST_FRAME_WIRE_TYPES - NON_SUBSCRIPTION_HOST_FRAMES).toSet() + LEGACY_FRAME_ALIASES
    }
}
