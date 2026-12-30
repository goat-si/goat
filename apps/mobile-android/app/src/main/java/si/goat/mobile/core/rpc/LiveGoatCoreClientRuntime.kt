package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.DirectThreadBaselineCacheUniFfi
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.ffi.RustCardQueryCursor
import si.goat.mobile.core.ffi.RustManagedSocketInfo
import si.goat.mobile.core.ffi.RustRootCardsPageQuery
import si.goat.mobile.core.ffi.RustShellCardsPage
import si.goat.mobile.core.ffi.RustShellSummaryCounts
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.LiveFastRecovery
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.LiveHostLinkCheck
import si.goat.mobile.core.transport.LiveLinkHealth
import si.goat.mobile.core.transport.LiveOutboxRetryTimer
import si.goat.mobile.core.transport.LiveRemoteThreadRecovery
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.core.transport.ThreadReadMarks
import si.goat.mobile.core.transport.WaitingReads
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.PullRequestRoutingPermissions
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver

/**
 * Internal Megazord runtime engine for [LiveGoatCoreClient], wiring Wave 18-A SQLite v3 ShellStore
 * + unbounded `card_sync_cursor` KV and Wave 17-D `SupervisorHandle` Hub failover + foreground
 * recovery watchdog through [LiveGoatCoreClientReconnect] and [LiveGoatCoreClientRuntimeSocketLifecycle].
 */
internal class LiveGoatCoreClientRuntime(
    internal val penChannel: PenChannel,
    internal val onAlertFrame: ((String, String) -> Unit)? = null,
    val bridge: NativeClientBridge,
    val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    val pairingFlow: MutableStateFlow<PairingState>,
    val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    internal val hostLookup: (String) -> PersistedPairedHost?,
    internal val allHostsProvider: () -> List<PersistedPairedHost>,
    private val reconnectHostCallback: ((PersistedPairedHost) -> Unit)? = null,
    val ioDispatcher: CoroutineDispatcher,
    val clockMs: () -> Long,
    reconnectBaseDelayMs: Long = LiveGoatCoreClientReconnect.DEFAULT_BASE_DELAY_MS,
    private val cardsCursorStore: si.goat.mobile.core.transport.FleetKeyValueStore? = null,
) {
    internal data class AttachedSocket(val environmentId: String, val socketId: String, val attachmentEpoch: Long)
    /** The keys one socket was dialled with. The saved record can change while the socket stays open. */
    internal data class DialledKeys(val socketId: String, val machineNoisePubB64: String, val phoneNoisePubB64: String)
    internal val dialledKeysByEnv = java.util.concurrent.ConcurrentHashMap<String, DialledKeys>()
    internal fun keysOfOpenSocket(environmentId: String): DialledKeys? =
        attachedSockets[environmentId]?.let { open -> dialledKeysByEnv[environmentId]?.takeIf { it.socketId == open.socketId } }
    internal data class ResolvedRouteTarget(val transportEnvironmentId: String, val remoteMachine: Pair<String, String>? = null)

    val newTaskCatalogFlow = MutableStateFlow(NewTaskCatalog.NotAttached)
    @Volatile internal var pullRequestRouting = PullRequestRoutingPermissions.NotAttached
    /** In the language of the phone. */
    @Volatile internal var alreadyAnsweredError: () -> String = { "This question was already answered." }
    val scope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private val drainRunning = AtomicBoolean(false)
    private val wakePending = AtomicBoolean(false)
    internal val socketGenerationCounter = AtomicLong(1L)
    private val uniBridge: UniFFINativeClientBridge? get() = bridge as? UniFFINativeClientBridge

    private val _activeEnvironmentFlow = MutableStateFlow<String?>(null)
    val activeEnvironmentFlow: StateFlow<String?> = _activeEnvironmentFlow
    var activeEnvironmentId: String?
        get() = _activeEnvironmentFlow.value
        set(value) { _activeEnvironmentFlow.value = value }

    internal val attachedSockets = ConcurrentHashMap<String, AttachedSocket>()
    internal val dialLocks = ConcurrentHashMap<String, Any>()
    internal val managedHosts = ConcurrentHashMap.newKeySet<String>()
    internal fun dialLock(id: String) = dialLocks.computeIfAbsent(id) { Any() }
    internal val pendingSockets = ConcurrentHashMap<String, String>()
    internal val pendingSocketOpenedAtMs = ConcurrentHashMap<String, Long>()
    internal val latestEpochByEnv = ConcurrentHashMap<String, Long>()
    internal val connectedSocketIdsByEnv = ConcurrentHashMap<String, String>()
    internal val subscribedThreads = ConcurrentHashMap.newKeySet<String>()

    /** Threads a screen asked for, and whether each also loads its newest page. See [subscribeForScreen]. */
    internal val screenThreads = ConcurrentHashMap<String, Boolean>()
    internal val threadSubIdsByScopedId = ConcurrentHashMap<String, Pair<String, String>>()
    internal val threadFlowLruLock = Any()
    internal val threadFlowLru = LinkedHashMap<String, Long>(32, 0.75f, true)
    internal val latestSeqByThread = ConcurrentHashMap<String, Long>()
    internal val oldestLoadedSeqByThread = ConcurrentHashMap<String, Long>()
    internal val lastRefusalReasonByEnv = ConcurrentHashMap<String, String>()
    /** "closed 4404" or "closed 4429" of the last dial: the native supervisor keeps only "transport_closed" of it. */
    internal val closeCauseByEnv = ConcurrentHashMap<String, String>()
    internal val lastInboundFrameMsByEnv = ConcurrentHashMap<String, Long>()
    /** The last answer to a question that only asked whether the computer is there. */
    internal val lastAnswerMsByEnv = ConcurrentHashMap<String, Long>()
    internal val activeTransportPathByEnv = ConcurrentHashMap<String, String>()
    internal val pageSubCounter = AtomicLong(1L)
    internal val zombieProbeCounter = AtomicLong(1L)
    internal val streamingSnapshotCopyCount = AtomicLong(0L)
    @Volatile internal var wasBackgrounded = false
    @Volatile internal var visible = true
    internal val presenceLock = Any()
    internal val presenceSequence = AtomicLong()
    internal val activeThreadIdsByEnv = ConcurrentHashMap<String, String>()
    /** The screens that show each thread now. See [LiveGoatCoreClientRuntimeRouting.leaveThread]. */
    internal val threadScreens = ThreadsOnScreen()
    /** Threads whose inherited history is too large for one frame of their computer. */
    internal val withoutInherited = ConcurrentHashMap.newKeySet<String>()
    @Volatile internal var onInboundBinaryFrame: ((environmentId: String, payload: ByteArray) -> Boolean)? = null

    internal val reconnect: LiveGoatCoreClientReconnect = LiveGoatCoreClientReconnect(
        scope = scope,
        hostLookup = hostLookup,
        allHostsProvider = allHostsProvider,
        // The phone's own socket only: a machine another hub still lists as online has no socket of its own.
        isConnected = ::isDirectlyConnected,
        hasPendingSocket = { pendingSockets.containsKey(it) },
        reconnectHost = { host ->
            reconnectHostCallback?.invoke(host)
            if (!isDirectlyConnected(host.environmentId) && !pendingSockets.containsKey(host.environmentId)) {
                reconnect.ensureRecoveryArmed(host.environmentId, clockMs())
            }
        },
        baseDelayMs = reconnectBaseDelayMs,
        dialLock = ::dialLock,
        activeEnvironmentIdProvider = { activeEnvironmentId },
        clockMs = clockMs,
        pendingSocketOpenedAtMs = { pendingSocketOpenedAtMs[it] },
        onStalledPendingSocket = { envId, nowMs -> LiveGoatCoreClientRuntimeSocketLifecycle.evictStalledPendingSocket(this, envId, nowMs) },
        onHubFailoverChanged = { state -> LiveGoatCoreClientRuntimeSocketLifecycle.onHubFailoverChanged(this, state) },
        isRelayed = ::isConnected,
        dialTimeoutFor = { fastRecovery.dialTimeoutMs(it) },
        pongTimeoutFor = { fastRecovery.probeTimeoutMs(it) },
        linkProgressOf = { linkHealth.progress(it) },
        onReplacementDue = { environmentId, leg -> scope.launch { linkHealth.dialSecond(environmentId, leg) } },
        onLegWithdrawn = { environmentId, leg, next -> scope.launch { linkHealth.onWithdrawn(environmentId, leg, next) } },
    )
    internal fun dialHost(host: PersistedPairedHost) { reconnectHostCallback?.invoke(host) }

    internal val linkHealth = LiveLinkHealth(this)

    internal val fastRecovery = LiveFastRecovery(this)
    internal val threadRetry = LiveThreadRetry(this)

    internal val linkCheck = LiveHostLinkCheck(this)
    /** Reads the saved computers again when launch could not. */
    @Volatile internal var readSavedHosts: (() -> Unit)? = null
    private val remoteThreads = LiveRemoteThreadRecovery(this)
    internal val rpc = LiveGoatCoreClientRpc(bridge, ::resolveAttachedSocket, clockMs)
    internal val rpcCoordinator = LiveHostRpcSessionCoordinator(LiveHostRpcSessionCoordinator.DEFAULT_MAX_PENDING_PER_ENV)

    /** Reads that wait for their computers. */
    internal val waitingReads = WaitingReads(clockMs)
    internal val readMarks = ThreadReadMarks(this)

    val frames = LiveGoatCoreClientFrames(
        waitingReads = waitingReads,
        workspaceFlow = workspaceFlow, threadFlows = threadFlows, streamingDeltaFlows = streamingDeltaFlows,
        latestSeqByThread = latestSeqByThread, defaultThreadSnapshot = ::defaultThreadSnapshot, isConnected = ::isConnected, isDirectlyConnected = ::isDirectlyConnected,
        onPhoneHelloConnected = ::handlePhoneHelloConnected,
        onFleetUpdated = { rebuildHostList(); remoteThreads.onFleetUpdated() },
        onThreadReset = { outboxSync.startOver(it) }, pairedHostsProvider = allHostsProvider,
        clockMs = clockMs, coalesceScope = scope, coalesceYieldOnly = isTestDispatcher(ioDispatcher),
    )

    internal val outboxSync: LiveGoatCoreClientOutboxSync = LiveGoatCoreClientOutboxSync(
        bridge = bridge, workspaceFlow = workspaceFlow, threadFlows = threadFlows, streamingDeltaFlows = streamingDeltaFlows,
        latestSeqByThread = latestSeqByThread, oldestLoadedSeqByThread = oldestLoadedSeqByThread, frames = frames,
        isConnected = ::isConnected,
        isAttachedSocketCurrent = { envId, socketId -> attachedSockets[envId]?.socketId == socketId },
        resolveRouteTarget = ::resolveRouteTarget, activeEnvironmentIdProvider = { activeEnvironmentId },
        resolveTransportAndMachine = { resolveTransportAndMachine(it) }, monotonicOutboxGeneration = ::monotonicOutboxGeneration,
        performCanonicalRpc = { envId, method, params, cid -> performCanonicalRpc(envId, method, params, cid) }, clockMs = clockMs, scope = scope,
    )

    @Volatile internal var onPushSealKey: ((String, String, String) -> Unit)? = null
    internal val firstCards = LiveCardsFirstRequest(this)
    internal val threadFill = LiveThreadFill(this)

    /** Restarts the card lists once "Clear caches" removed the saved ones. */
    internal val cardRestart = LiveGoatCoreClientCardRestart(
        knownEnvironments = { workspaceFlow.value.hosts.map { it.id } + allHostsProvider().map { it.environmentId } + attachedSockets.keys },
        forgetCursor = { frames.cardsStore.forgetCursor(it) },
        resubscribe = { refreshCardsAndBotsInPlace(it, wholeList = true) },
        currentSubscription = { rpcCoordinator.subscriptionIdForScope(it, "ws:cards:$it") },
        restarted = { DirectThreadBaselineCacheUniFfi.cardSyncRestarted(bridge, it) },
    )

    init {
        outboxSync.onDeliveryRound = LiveOutboxRetryTimer(this)::arm
        frames.firstCards = firstCards; frames.sendFrame = ::sendFireAndForgetFrame
        frames.groupsAndJobs.onGroupsChanged = threadFill::refresh; threadFill.followSettings()
        frames.onCardsCursorUpdated = { envId, cursorJson ->
            rpcCoordinator.updateSubscriptionCursor(envId, "ws:cards:$envId", cursorJson)
            persistCardsCursor(envId, cursorJson)
        }
        frames.onThreadCursorUpdated = { transportEnvId, scopedId, cursorJson ->
            rpcCoordinator.updateSubscriptionCursor(transportEnvId, "thread:$scopedId", cursorJson)
        }
        bridge.setInboundFrameListener { envId, socketId, wireJson ->
            if (isCurrentOrPendingSocket(envId, socketId)) {
                fastRecovery.noteFrame(envId)
                val rawJson = rpcCoordinator.withScreenSubscriptionId(wireJson)
                // A ping comes by itself, so it says nothing about the way to the computer. An answer to a question about the
                // connection says that it works, and nothing about whether a page is on its way.
                if (fastRecovery.onInboundText(socketId, rawJson)) lastAnswerMsByEnv[envId] = clockMs()
                else if (UniFFIPenSocketProxy.buildPongReplyIfPing(rawJson) == null) lastInboundFrameMsByEnv[envId] = clockMs()
                if (fastRecovery.isClientPong(rawJson)) return@setInboundFrameListener
                if (!firstCards.accepts(envId, rawJson) || !cardRestart.accepts(envId, rawJson)) return@setInboundFrameListener
                val frameType = frames.handleInboundFrame(envId, socketId, rawJson)
                if (frameType == "push_seal_key") onPushSealKey?.invoke(envId, socketId, rawJson) else if (frameType == "phone_hello") firstCards.afterHello(envId)
                if (frameType != null) {
                    remoteThreads.onFrame(envId, frameType, rawJson)
                    threadRetry.onFrame(frameType, rawJson)
                }
                if (frameType == null || frameType == "phone_alert" || frameType == "notification_dismissed") {
                    onAlertFrame?.invoke(envId, rawJson)
                }
            }
        }
        bridge.setInboundBinaryFrameListener { envId, socketId, payload ->
            if (!isCurrentOrPendingSocket(envId, socketId)) return@setInboundBinaryFrameListener false
            fastRecovery.noteFrame(envId)
            lastInboundFrameMsByEnv[envId] = clockMs()
            onInboundBinaryFrame?.invoke(envId, payload) == true
        }
        bridge.setSocketCloseDetailListener { envId, socketId, code, _, refusalReason ->
            synchronized(dialLock(envId)) {
                if (!refusalReason.isNullOrBlank() && isCurrentOrPendingSocket(envId, socketId)) lastRefusalReasonByEnv[envId] = refusalReason
                if (socketId.isNotBlank() && pendingSockets[envId] == socketId) handleTerminalSocketClose(envId, socketId, 0L, code, refusalReason)
            }
        }
        bridge.setSocketOpenPathListener { envId, socketId, path ->
            if (isCurrentOrPendingSocket(envId, socketId) && path.isNotBlank()) {
                activeTransportPathByEnv[envId] = path.trim().uppercase()
                rebuildHostList()
            }
        }
    }

    internal fun managedSocketInfo(socketId: String): RustManagedSocketInfo? = uniBridge?.managedSocketInfo(socketId)
    internal fun connectionStateFor(environmentId: String): SupervisorHostState =
        withCloseCause(reconnect.supervisorState(environmentId), closeCauseByEnv[environmentId])
    internal fun queryRootCardsPage(query: RustRootCardsPageQuery? = null): RustShellCardsPage? =
        if (query == null) uniBridge?.queryRootCardsPage() else uniBridge?.queryRootCardsPage(query)
    internal fun shellSummaryCounts(): RustShellSummaryCounts? = uniBridge?.shellSummaryCounts()
    internal fun hydrateCardIndexes(): Long? = uniBridge?.hydrateCardIndexes()

    fun isObservedDirectPath(environmentId: String): Boolean = activeTransportPathByEnv[environmentId].equals("DIRECT", ignoreCase = true)

    fun isCurrentOrPendingSocket(environmentId: String, socketId: String): Boolean {
        if (socketId.isBlank()) return true
        // In this order: a socket moves from pending to attached, and one that has just left the first is in the second by then.
        val pending = pendingSockets[environmentId]
        val active = attachedSockets[environmentId]
        return if (active == null && pending == null) !managedHosts.contains(environmentId)
        else active?.socketId == socketId || pending == socketId
    }

    fun disconnect(environmentId: String): AttachedSocket? = synchronized(dialLock(environmentId)) {
        reconnect.markUserDisconnected(environmentId)
        managedHosts.add(environmentId)
        activeTransportPathByEnv.remove(environmentId)
        pendingSocketOpenedAtMs.remove(environmentId)
        val attached = removeAttachedSocket(environmentId)
        linkHealth.onLost(environmentId)
        frames.onEnvironmentDisconnected(environmentId)
        rpcCoordinator.onSocketClosed(environmentId, attached?.socketId.orEmpty(), closeCode = 1000)
        rpcCoordinator.clearEnvironmentSubscriptions(environmentId)
        pendingSockets.remove(environmentId)?.let { runCatching { bridge.closePenSocket(it, 1000, "user_disconnect") } }
        attached
    }

    fun clearUserDisconnected(environmentId: String) {
        reconnect.clearUserDisconnected(environmentId)
        rpcCoordinator.clearRevocation(environmentId)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) {
        reconnect.retryOfflineHostsImmediately(reason, supersedePending)
        if (allHostsProvider().isEmpty()) readSavedHosts?.invoke()
    }
    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = frames.inboxResolutionMeta(itemId)
    fun threadRequestTarget(requestId: String): Pair<String, String>? = frames.threadRequestTarget(requestId)
    fun hasPendingSocket(environmentId: String): Boolean = pendingSockets.containsKey(environmentId)
    fun connectedEnvironmentIds(): List<String> = attachedSockets.keys.copyWhileShared()
    fun latestSeqForThread(scopedThreadId: String): Long = latestSeqByThread[scopedThreadId]?.coerceAtLeast(1L) ?: 1L
    fun oldestLoadedSeqForThread(scopedThreadId: String): Long? = oldestLoadedSeqByThread[scopedThreadId]?.takeIf { it > 0L }
    fun pairedHostIds(): Set<String> = allHostsProvider().mapTo(HashSet()) { it.environmentId }
    fun markBackgrounded() { wasBackgrounded = true }
    fun recordOldestLoadedSeq(scopedThreadId: String, minSeq: Long) { if (minSeq > 0L) oldestLoadedSeqByThread.merge(scopedThreadId, minSeq, ::minOf) }

    fun resolveRouteTarget(environmentId: String?): ResolvedRouteTarget? = LiveGoatCoreClientRuntimeRouting.resolveRouteTarget(this, environmentId)
    fun resolveTransportAndMachine(
        targetEnvironmentId: String?, remoteMachineNodeId: String? = null, remoteMachineName: String? = null,
    ): Pair<String?, JSONObject?> = LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(
        this, targetEnvironmentId, remoteMachineNodeId, remoteMachineName,
    )
    fun setForeground(active: Boolean) {
        if (!active) linkHealth.onBackground()
        fastRecovery.setForeground(active)
        reconnect.setForeground(active)
        threadRetry.setForeground(active)
    }
    fun probeConnectedSocketsOnForeground() {
        if (!wasBackgrounded) return
        wasBackgrounded = false
        linkHealth.onForegroundWake()
        fastRecovery.probeAll()
    }
    fun loadNextCardPage(environmentId: String? = null, projectKey: String? = null): Boolean =
        LiveGoatCoreClientRuntimeRouting.loadNextCardPage(this, environmentId, projectKey)
    fun touchThreadFlow(scopedId: String) = LiveGoatCoreClientRuntimeRouting.touchThreadFlow(this, scopedId)
    fun evictIdleThreadFlowsIfNeeded(maxEntries: Int = MAX_CACHED_THREAD_FLOWS) =
        LiveGoatCoreClientRuntimeRouting.evictIdleThreadFlowsIfNeeded(this, maxEntries)
    /**
     * Subscribes a thread for a screen and remembers that, also while its computer is offline. When a page that covered the
     * screen closes, `setActiveThreadPresence` subscribes again. A bot chat loads its own pages, and a bot behind a Hub has
     * a subscription of its own, so it is not remembered here.
     */
    fun subscribeForScreen(scoped: HostScopedThreadId, loadInitialPage: Boolean = true) {
        if (scoped.environmentId.isEmpty() || scoped.threadId.isEmpty()) return
        screenThreads[scoped.compositeId] = loadInitialPage
        ensureThreadSubscribed(scoped, loadInitialPage)
    }

    fun ensureThreadSubscribed(scoped: HostScopedThreadId, loadInitialPage: Boolean = true) =
        LiveGoatCoreClientRuntimeRouting.ensureThreadSubscribed(this, scoped, loadInitialPage)
    fun unsubscribeThread(environmentId: String, rawThreadId: String) =
        LiveGoatCoreClientRuntimeRouting.unsubscribeThread(this, environmentId, rawThreadId)
    fun reportVisibility(value: Boolean) = LiveGoatCoreClientRuntimeRouting.reportVisibility(this, value)
    fun setActiveThreadPresence(environmentId: String, rawThreadId: String) =
        LiveGoatCoreClientRuntimeRouting.setActiveThreadPresence(this, environmentId, rawThreadId)
    fun enterThread(environmentId: String, rawThreadId: String, screen: Any) =
        LiveGoatCoreClientRuntimeRouting.enterThread(this, environmentId, rawThreadId, screen)
    fun leaveThread(environmentId: String, rawThreadId: String, screen: Any): Boolean =
        LiveGoatCoreClientRuntimeRouting.leaveThread(this, environmentId, rawThreadId, screen)
    fun resubscribeThread(environmentId: String, rawThreadId: String) =
        LiveGoatCoreClientRuntimeRouting.resubscribeThread(this, environmentId, rawThreadId)
    fun clearActiveThreadPresence(environmentId: String? = null, rawThreadId: String? = null): Boolean =
        LiveGoatCoreClientRuntimeRouting.clearActiveThreadPresence(this, environmentId, rawThreadId)
    fun reportPresenceForAll() = LiveGoatCoreClientRuntimeRouting.reportPresenceForAll(this)
    fun rebuildHostList() = LiveGoatCoreClientRuntimeRouting.rebuildHostList(this)
    fun machineRefJson(machineId: String): JSONObject = LiveGoatCoreClientRuntimeRouting.machineRefJson(this, machineId)
    fun isDirectlyConnected(environmentId: String): Boolean = attachedSockets.containsKey(environmentId)

    fun isConnected(environmentId: String): Boolean {
        if (attachedSockets.containsKey(environmentId)) return true
        val peer = frames.fleetState.relayHubForMachine(environmentId)
        if (peer != null) {
            return peer.isOnline && attachedSockets.containsKey(peer.hubEnvironmentId)
        }
        val cardHub = frames.remoteCardHub(environmentId)
        return cardHub != null && attachedSockets.containsKey(cardHub.first)
    }

    fun sendFireAndForgetFrame(explicitEnvironmentId: String?, frame: JSONObject): Boolean {
        val attached = resolveAttachedSocket(explicitEnvironmentId) ?: return false
        return runCatching { bridge.sendRawTextFrame(attached.socketId, frame.toString()); true }.getOrDefault(false)
    }

    fun resolveAttachedSocket(explicitEnvironmentId: String?): AttachedSocket? {
        if (!explicitEnvironmentId.isNullOrBlank()) return attachedSockets[explicitEnvironmentId]
        return activeEnvironmentId?.takeIf { it.isNotBlank() }?.let { attachedSockets[it] } ?: attachedSockets.values.firstOrNull()
    }

    private fun removeAttachedSocket(environmentId: String): AttachedSocket? {
        connectedSocketIdsByEnv.remove(environmentId)
        return attachedSockets.remove(environmentId)?.also { frames.botRoster.disconnect(environmentId, it.socketId) }
    }

    fun openManagedSocket(host: PersistedPairedHost, identity: PenPhoneIdentityRecord) =
        synchronized(dialLock(host.environmentId)) { LiveGoatCoreClientRuntimeSocketLifecycle.openSerially(this, host, identity) }
    fun onHostConnected(attached: AttachedSocket) = LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(this, attached)
    internal fun handleTerminalSocketClose(envId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?, explicitRefusalReason: String?) =
        LiveGoatCoreClientRuntimeSocketLifecycle.handleTerminalSocketClose(this, envId, socketId, attachmentEpoch, closeCode, explicitRefusalReason)
    internal fun monotonicOutboxGeneration(environmentId: String, attachmentEpoch: Long): Long =
        maxOf(attachmentEpoch, latestEpochByEnv[environmentId] ?: 0L, 1L).also { latestEpochByEnv[environmentId] = it }

    fun scheduleDrain() {
        wakePending.set(true)
        if (!drainRunning.compareAndSet(false, true)) return
        scope.launch {
            try {
                while (wakePending.getAndSet(false)) {
                    var batches = 0
                    var hasMore = true
                    var pendingWorkspaceInvalidation = false
                    var pendingInboxRefresh = false
                    var latestNeedsYouCount: Int? = null
                    while (hasMore && batches < MAX_DRAIN_BATCHES_PER_PASS) {
                        val batch = runCatching { bridge.drainChanges(0L) }.getOrNull()
                        if (batch == null) { hasMore = false; break } // The next wake asks again; asking at once would spin.
                        for (change in batch.changes) {
                            when (change.kind) {
                                NativeChangeKind.INBOX_SUMMARY_UPDATED -> { latestNeedsYouCount = change.needsYouCount; pendingInboxRefresh = true }
                                NativeChangeKind.WORKSPACE_INVALIDATED -> { pendingWorkspaceInvalidation = true; pendingInboxRefresh = true }
                                else -> handleNativeChange(change)
                            }
                        }
                        hasMore = batch.hasMore
                        batches += 1
                    }
                    val resolvedNeedsYou = latestNeedsYouCount
                        ?: if (pendingWorkspaceInvalidation && !frames.hasAuthoritativeInbox()) shellSummaryCounts()?.totalNeedsYou?.toInt() else null
                    resolvedNeedsYou?.let { count ->
                        workspaceFlow.update { cur -> if (cur.needsYouCount == count) cur else cur.copy(needsYouCount = count) }
                    }
                    if (pendingWorkspaceInvalidation) outboxSync.paintHotShellFromCache()
                    else if (pendingInboxRefresh) outboxSync.refreshInboxItems()
                    if (hasMore) wakePending.set(true)
                }
            } finally {
                drainRunning.set(false)
                if (wakePending.get()) scheduleDrain()
            }
        }
    }

    private fun handleNativeChange(change: NativeClientChange) {
        when (change.kind) {
            NativeChangeKind.SOCKET_STATE_CHANGED -> synchronized(dialLock(change.environmentId)) {
                if (change.connected) markSocketConnected(change.environmentId, change.socketId, change.attachmentEpoch)
                else handleTerminalSocketClose(change.environmentId, change.socketId, change.attachmentEpoch, change.closeCode, null)
            }
            NativeChangeKind.RPC_RESPONSE_RECEIVED -> rpc.handleRpcResponse(change)
            NativeChangeKind.VISIBLE_THREAD_DELTA -> handleVisibleThreadDelta(change)
            NativeChangeKind.OUTBOX_DELIVERED -> if (change.clientRequestId.isNotBlank()) {
                bridge.ackOutboxDelivered(change.clientRequestId, clockMs())
                outboxSync.refreshOutboxSnapshots()
            }
            NativeChangeKind.RESYNC_REQUESTED -> if (change.threadId.isNotEmpty()) {
                scope.launch { outboxSync.loadThreadPage(HostScopedThreadId.format(change.environmentId, change.threadId)) }
            }
            else -> Unit
        }
    }

    private fun markSocketConnected(envId: String, socketId: String, incomingEpoch: Long) {
        val lock = dialLocks[envId]
        if (lock == null) LiveGoatCoreClientRuntimeSocketLifecycle.attachCurrent(this, envId, socketId, incomingEpoch)
        else synchronized(lock) { LiveGoatCoreClientRuntimeSocketLifecycle.attachCurrent(this, envId, socketId, incomingEpoch) }
    }

    private fun handleVisibleThreadDelta(change: NativeClientChange) {
        if (!MobileWireFfi.isAssistantMarkdownStream(change.streamKind)) return
        if (frames.isNonAssistantStreamItem(change.environmentId, change.threadId, change.itemId)) return
        val rawDriven = frames.isRawTextAppendDriven(change.environmentId, change.threadId, change.itemId)
        if (!change.isFinal && rawDriven) return
        val resolvedEnv = change.machineNodeId?.trim()?.takeIf { it.isNotEmpty() }
            ?: frames.resolveStreamScopeEnv(change.environmentId, change.threadId)
        val scopedId = HostScopedThreadId.format(resolvedEnv, change.threadId)
        // These come on their own way, so the log can have the whole answer or the end of the turn already.
        if (frames.threadFrames.live.isFinished(scopedId, change.itemId) || threadFlows[scopedId]?.value?.let { it.forLiveItem() == null } == true) return
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        if (!change.isFinal) {
            if (change.replace) deltaFlow.value = change.text else if (change.text.isNotEmpty()) deltaFlow.update { it + change.text }
            threadFlows[scopedId]?.update { cur ->
                if (cur == null || cur.isStreaming) cur else { streamingSnapshotCopyCount.incrementAndGet(); cur.copy(isStreaming = true) }
            }
            return
        }
        val writtenId = listOf(change.itemId, "").firstOrNull { frames.threadFrames.live.answer(scopedId, it) != null }
        if (rawDriven && writtenId == null) return // Another answer is written now.
        val held = writtenId?.let { frames.threadFrames.live.answer(scopedId, it) } ?: deltaFlow.value
        val activeStreamCount = streamingDeltaFlows.values.count { it.value.isNotEmpty() }
        val assembled = when {
            change.replace && change.text.isNotBlank() -> change.text
            held.isNotBlank() -> if (!rawDriven && change.text.isNotEmpty() && !held.endsWith(change.text)) held + change.text else held
            activeStreamCount <= 1 -> runCatching { bridge.activeMarkdownText() }.getOrNull()?.takeIf { it.isNotBlank() } ?: change.text
            else -> change.text
        }
        if (writtenId == null) deltaFlow.value = "" else frames.threadFrames.live.finishAnswer(scopedId, writtenId)
        val isHidden = assembled.isBlank() || MobileWireFfi.isNoReplySuppressed(assembled)
        if (isHidden && threadFlows[scopedId] == null) return
        val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
        flow.update { current ->
            val base = current ?: defaultThreadSnapshot(scopedId)
            val itemId = change.itemId.ifBlank { null }?.let { frames.threadFrames.live.rowId(scopedId, it) } ?: "stream-${change.revision}"
            val existingIdx = base.items.indexOfLast { it.id == itemId }
            val existing = base.items.getOrNull(existingIdx)
            val nextItems = when {
                isHidden -> base.withoutRows(setOf(itemId)).items
                existing != null && existing.seq != null && !existing.isStreaming -> base.items.filterNot { it.id.startsWith("stream-") && it.id != existing.id }
                existing != null -> base.items.toMutableList().apply { set(existingIdx, existing.copy(body = assembled, isStreaming = false)) }
                else -> listOf(ThreadFeedItem(itemId, ThreadMessageKind.ASSISTANT, base.modelLabel, assembled, "now", isStreaming = false, createdAtEpochMs = clockMs())) +
                    base.items.filterNot { it.id.startsWith("stream-") }
            }
            // One answer is done. The turn goes on until the log ends it.
            base.copy(isStreaming = base.runBoundaries.openRun() != null, items = nextItems)
        }
    }

    private fun handlePhoneHelloConnected(environmentId: String, socketId: String) {
        if (attachedSockets[environmentId]?.socketId != socketId && socketId.isNotBlank()) {
            markSocketConnected(environmentId, socketId, incomingEpoch = 0L)
        }
    }

    fun paintHotShellFromCache() = outboxSync.paintHotShellFromCache()
    fun refreshInboxItems() = outboxSync.refreshInboxItems()

    /** Hydrates cold-start cards baseline & `after` cursor from R-18A unbounded SQLite KV/v3 first, else [cardsCursorStore]. */
    internal fun ensureCardsBaselineHydratedForCursor(environmentId: String) {
        if (environmentId.isBlank() || frames.cardsCursorFor(environmentId) != null) return
        val rustCursor = uniBridge?.getCardSyncCursor(environmentId)?.trim()?.takeIf { it.isNotEmpty() }
        if (rustCursor != null) {
            buildRustV3BaselineJson(environmentId, rustCursor)?.let { v3Baseline ->
                frames.restorePersistedCardsBaseline(environmentId, v3Baseline)?.let { restored ->
                    rpcCoordinator.updateSubscriptionCursor(environmentId, "ws:cards:$environmentId", restored)
                    return
                }
            }
        }
        val persisted = cardsCursorStore?.get("baseline:$environmentId")?.trim()?.takeIf { it.isNotEmpty() } ?: return
        val restoredCursor = frames.restorePersistedCardsBaseline(environmentId, persisted) ?: return
        rpcCoordinator.updateSubscriptionCursor(environmentId, "ws:cards:$environmentId", restoredCursor)
    }

    private fun buildRustV3BaselineJson(environmentId: String, cursorJson: String): String? {
        val bridge = uniBridge ?: return null
        val cursorObj = runCatching { JSONObject(cursorJson) }.getOrNull() ?: return null
        val localNodeMap = frames.localNodeIdToEnvironmentIdSnapshot()
        val targetMachineIds = LinkedHashSet<String>().apply {
            add(environmentId)
            val remotes = cursorObj.optJSONArray("remotes")
            if (remotes != null) {
                for (i in 0 until remotes.length()) {
                    val rawNode = remotes.optJSONObject(i)?.optString("nodeId", "")?.trim().orEmpty()
                    if (rawNode.isNotEmpty()) {
                        add(rawNode)
                        LiveGoatCoreClientProjections.canonicalizeMachineNodeId(rawNode, localNodeMap)?.let(::add)
                    }
                }
            }
        }
        val rawBlobs = ArrayList<String>()
        val seenKeys = HashSet<Pair<String, String>>()
        for (machineId in targetMachineIds) {
            var cursor: RustCardQueryCursor? = null
            val seenCursors = HashSet<RustCardQueryCursor>()
            var pages = 0
            while (true) {
                val page = bridge.queryRootCardsPage(
                    RustRootCardsPageQuery(
                        environmentId = machineId, rootOnly = false, archived = null,
                        cursor = cursor, limit = RUST_V3_HYDRATE_PAGE_LIMIT,
                    ),
                ) ?: return null
                for (rec in page.cards) {
                    val raw = rec.payload.takeIf { it.isNotEmpty() }?.toString(Charsets.UTF_8)?.trim() ?: return null
                    if (!raw.startsWith("{")) return null
                    val cardObj = runCatching { JSONObject(raw) }.getOrNull() ?: return null
                    // Fail closed on synthetic streaming placeholders so subscribe_cards performs a full initial sync.
                    if (cardObj.has("totalUtf16Len")) return null
                    if (seenKeys.add(rec.machineId to rec.threadId)) rawBlobs.add(raw)
                }
                if (!page.hasMore) break
                val next = page.nextCursor ?: return null
                pages += 1
                if (pages >= MAX_V3_HYDRATE_PAGES_PER_MACHINE || !seenCursors.add(next)) return null
                cursor = next
            }
        }
        return if (rawBlobs.isEmpty()) null else LiveGoatCoreClientCardsPolicy.serializePersistedBaseline(cursorObj, rawBlobs)
    }

    /** [wholeList] asks for every card again instead of the changes since the last one. */
    internal fun refreshCardsAndBotsInPlace(environmentId: String, wholeList: Boolean = false): Boolean {
        val attached = attachedSockets[environmentId] ?: return false
        val isHeld = firstCards.isHeld(environmentId)
        frames.botRoster.prepareInPlaceRefresh(environmentId, attached.socketId)
        if (!isHeld) firstCards.endOpenRequest(environmentId)
        // Again after the old subscription ended: a frame of it that was already on its way may have saved one.
        if (wholeList) frames.cardsStore.forgetCursor(environmentId)
        if (isHeld) return true // The request that waits for the hello brings the list.
        return firstCards.send(environmentId, LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(this, environmentId))
    }

    private fun persistCardsCursor(environmentId: String, cursorJson: String?) {
        if (environmentId.isBlank()) return
        val effectiveCursor = cursorJson?.takeIf { it.isNotBlank() && frames.cardPagesFor(environmentId).none { page -> page.remaining > 0 } }
        runCatching {
            if (effectiveCursor == null) uniBridge?.clearCardSyncCursor(environmentId)
            else uniBridge?.setCardSyncCursor(environmentId, effectiveCursor)
        }
        val baseline = if (effectiveCursor == null) null else frames.persistableCardsBaselineJson(environmentId)
        runCatching { cardsCursorStore?.put("baseline:$environmentId", baseline.orEmpty()) }
    }

    fun subscribeOnHost(scopeId: String, environmentId: String?, topic: String, params: JSONObject?, cursor: String? = null): Boolean =
        subscribeOnHostWithSubId(scopeId, environmentId, topic, params, cursor) != null

    fun subscribeOnHostWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?, cursor: String? = null): String? =
        dispatchSubscription(scopeId, environmentId, topic, params, cursor, fallbackToScopeIdOnBlankSubId = false)

    fun subscribeOnHostWithSubId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?, cursor: String? = null): String? =
        dispatchSubscription(scopeId, environmentId, topic, params, cursor, fallbackToScopeIdOnBlankSubId = true)

    internal fun sendSubscriptionFrame(
        attached: AttachedSocket,
        scopeId: String,
        topic: String,
        paramsJson: String?,
        cursor: String?,
        fallbackSubId: String?,
    ): String? {
        val wireScopeId = RpcScopeIdCompactor.compact(scopeId.ifBlank { "$topic:${attached.environmentId}" })
        val effectiveEpoch = maxOf(attached.attachmentEpoch, bridge.recordedAttachmentEpoch(attached.environmentId, attached.socketId) ?: 0L)
        return runCatching {
            val outbound = bridge.subscribeStream(
                scopeId = wireScopeId, environmentId = attached.environmentId, socketId = attached.socketId,
                attachmentEpoch = effectiveEpoch, topic = topic, paramsJson = paramsJson, cursor = cursor, sendViaPen = true,
            )
            val assigned = outbound.subscriptionId?.takeIf { it.isNotBlank() } ?: fallbackSubId
            if (!assigned.isNullOrBlank()) {
                if (scopeId.isNotBlank()) rpcCoordinator.bindSubscriptionId(attached.environmentId, scopeId, assigned)
                assigned
            } else null
        }.onFailure { err ->
            GoatCoreLog.w("Subscription dispatch failed env=${attached.environmentId} topic=$topic scopeId=$wireScopeId epoch=$effectiveEpoch", err)
        }.getOrNull()
    }

    private fun dispatchSubscription(
        scopeId: String, environmentId: String?, topic: String, params: JSONObject?, cursor: String?, fallbackToScopeIdOnBlankSubId: Boolean,
    ): String? {
        val attached = resolveAttachedSocket(environmentId) ?: return keepForNextConnection(scopeId, environmentId, topic, params)
        val sanitizedParams = if (topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS && !cursor.isNullOrBlank()) {
            LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(cursor, existingParamsJson = params?.toString())
        } else params
        val paramsStr = sanitizedParams?.toString()
        val registered = rpcCoordinator.registerSubscription(
            scopeId = scopeId, environmentId = attached.environmentId, socketId = attached.socketId,
            topic = topic, paramsJson = paramsStr, cursor = cursor,
        )
        val fallback = registered?.subscriptionId ?: if (fallbackToScopeIdOnBlankSubId) RpcScopeIdCompactor.compact(scopeId) else null
        return sendSubscriptionFrame(attached, scopeId, topic, paramsStr, cursor, fallback)
    }

    /** A Git or pull request screen that opens while its machine is away: the next connection subscribes for it. */
    private fun keepForNextConnection(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? {
        if (topic !in SCREEN_TOPICS || environmentId.isNullOrBlank() || hostLookup(environmentId) == null) return null
        rpcCoordinator.registerSubscription(
            scopeId = scopeId, environmentId = environmentId, socketId = "", topic = topic, paramsJson = params?.toString(), cursor = null,
        ) ?: return null
        return "waiting-${pageSubCounter.getAndIncrement()}-${RpcScopeIdCompactor.compact(scopeId)}"
            .also { rpcCoordinator.bindSubscriptionId(environmentId, scopeId, it) }
    }

    fun unsubscribeOnHost(environmentId: String?, subId: String) {
        if (subId.isBlank()) return
        val attached = resolveAttachedSocket(environmentId)
        val wireId = rpcCoordinator.unregisterSubscription(attached?.environmentId ?: environmentId.orEmpty(), subId)
        val removedByRust = runCatching { bridge.unsubscribeStream(attached?.socketId.orEmpty(), wireId, attached != null) }.getOrNull()
        if (removedByRust == null && attached != null) {
            sendFireAndForgetFrame(attached.environmentId, JSONObject().put("type", "unsubscribe").put("subId", wireId))
        }
    }

    suspend fun performCanonicalRpc(
        explicitEnvironmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val quotaEnv = resolveAttachedSocket(explicitEnvironmentId)?.environmentId ?: explicitEnvironmentId?.takeIf { it.isNotBlank() }
        if (quotaEnv != null && rpcCoordinator.isRevoked(quotaEnv)) {
            return CoreValueResult.Failure("Host revoked this device. Pair again.", errorCode = "revoked", isUnavailable = true)
        }
        val quotaToken = quotaEnv?.let { env ->
            rpcCoordinator.tryAcquirePendingQuota(env) ?: return CoreValueResult.Failure(
                LiveGoatCoreClientRpc.localizedBackpressureMessage(), errorCode = "pending_limit_exceeded", isUnavailable = true,
            )
        }
        return try {
            rpc.performCanonicalRpc(explicitEnvironmentId, method, params, clientRequestId, timeoutMs)
        } finally {
            if (quotaEnv != null && quotaToken != null) rpcCoordinator.releasePendingQuota(quotaEnv, quotaToken)
        }
    }

    suspend fun performRoutedRpc(
        targetEnvironmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val (transportEnv, machineRef) = if (params.has("machine")) targetEnvironmentId to null else resolveTransportAndMachine(targetEnvironmentId)
        val wireParams = if (machineRef != null && !params.has("machine")) JSONObject(params.toString()).put("machine", machineRef) else params
        return performCanonicalRpc(transportEnv, method, wireParams, clientRequestId, timeoutMs)
    }

    suspend fun dispatchReadyOutbox(attached: AttachedSocket, targetClientRequestId: String?, targetEntryId: String?): CoreActionResult {
        // The outbox holds this message, so its draft is not the only copy any more. A message of a bot chat first says so here.
        if (targetEntryId != null) currentCoroutineContext()[ThreadDraftHandOver]?.takeIf { !it.isAccepted }?.onOutboxAccepted()
        return outboxSync.dispatchReadyOutbox(attached, targetClientRequestId, targetEntryId)
    }
    fun refreshOutboxSnapshots() = outboxSync.refreshOutboxSnapshots()
    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId = outboxSync.resolveScopedThreadId(rawThreadId)
    /** Reading a page, and waiting for one that is being put in place, is no work for the main thread. */
    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult = withContext(ioDispatcher) { outboxSync.loadOlderThreadHistory(threadId) }
    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot = outboxSync.defaultThreadSnapshot(scopedThreadId)

    companion object {
        private const val MAX_DRAIN_BATCHES_PER_PASS: Int = 64
        private const val RUST_V3_HYDRATE_PAGE_LIMIT: Int = 256
        private const val MAX_V3_HYDRATE_PAGES_PER_MACHINE: Int = 64
        /** A bot chat on a Hub no connected computer has listed. The thread registry cannot reach it. */
        const val BOT_THREAD_SCOPE: String = "bot-thread:"
        const val MAX_CACHED_THREAD_FLOWS: Int = 16
        internal val SCREEN_TOPICS = setOf(
            "subscribe_vcs_branch", "subscribe_workspace", "subscribe_vcs_status", "subscribe_pull_request", "subscribe_pull_request_refreshes",
        )

        private fun isTestDispatcher(dispatcher: CoroutineDispatcher): Boolean =
            dispatcher.javaClass.name.contains("TestDispatcher")

        internal fun withCloseCause(state: SupervisorHostState, cause: String?): SupervisorHostState = when {
            cause == null -> state
            state is SupervisorHostState.Backoff && state.lastError == "transport_closed" -> state.copy(lastError = cause)
            state is SupervisorHostState.CircuitOpen && state.reason == "transport_closed" -> state.copy(reason = cause)
            else -> state
        }
    }
}
