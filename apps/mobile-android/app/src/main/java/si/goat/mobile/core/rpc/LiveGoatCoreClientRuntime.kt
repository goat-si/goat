package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Internal Megazord runtime engine for [LiveGoatCoreClient]:
 * - Single coalesced pull-drain loop (bounded batches + `wakePending` re-arm, zero lost wakes)
 * - Per-environment socket map (`attachedSockets` + `pendingSockets`) with stale-socket filtering
 * - Continuous exponential-backoff reconnect (`#6715` parity) via [LiveGoatCoreClientReconnect]
 * - Host-isolated `PendingRpc` multiplexer & monotonic epoch-2 outbox generation tracking
 * - Delegates routing/presence/LRU to [LiveGoatCoreClientRuntimeRouting], socket lifecycle to
 *   [LiveGoatCoreClientRuntimeSocketLifecycle], RS-6 coordination to [LiveHostRpcSessionCoordinator],
 *   and thread-page/outbox sync to [LiveGoatCoreClientOutboxSync]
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
    internal data class AttachedSocket(
        val environmentId: String,
        val socketId: String,
        val attachmentEpoch: Long,
    )

    internal data class ResolvedRouteTarget(
        val transportEnvironmentId: String,
        val remoteMachine: Pair<String, String>? = null,
    )

    val newTaskCatalogFlow = MutableStateFlow(NewTaskCatalog.NotAttached)
    val scope = CoroutineScope(SupervisorJob() + ioDispatcher)

    private val drainRunning = AtomicBoolean(false)
    private val wakePending = AtomicBoolean(false)
    internal val socketGenerationCounter = AtomicLong(1L)

    private val _activeEnvironmentFlow = MutableStateFlow<String?>(null)
    val activeEnvironmentFlow: StateFlow<String?> = _activeEnvironmentFlow

    var activeEnvironmentId: String?
        get() = _activeEnvironmentFlow.value
        set(value) {
            _activeEnvironmentFlow.value = value
        }

    internal val attachedSockets = ConcurrentHashMap<String, AttachedSocket>()
    internal val dialLocks = ConcurrentHashMap<String, Any>()
    internal val managedHosts = ConcurrentHashMap.newKeySet<String>()
    internal fun dialLock(id: String) = dialLocks.computeIfAbsent(id) { Any() }
    internal val pendingSockets = ConcurrentHashMap<String, String>()
    internal val latestEpochByEnv = ConcurrentHashMap<String, Long>()
    internal val connectedSocketIdsByEnv = ConcurrentHashMap<String, String>()
    internal val subscribedThreads = ConcurrentHashMap.newKeySet<String>()
    internal val threadSubIdsByScopedId = ConcurrentHashMap<String, Pair<String, String>>()
    internal val threadFlowLruLock = Any()
    internal val threadFlowLru = LinkedHashMap<String, Long>(32, 0.75f, true)
    internal val latestSeqByThread = ConcurrentHashMap<String, Long>()
    internal val oldestLoadedSeqByThread = ConcurrentHashMap<String, Long>()
    internal val lastRefusalReasonByEnv = ConcurrentHashMap<String, String>()
    internal val lastInboundFrameMsByEnv = ConcurrentHashMap<String, Long>()
    internal val activeTransportPathByEnv = ConcurrentHashMap<String, String>()
    internal val pageSubCounter = AtomicLong(1L)
    internal val zombieProbeCounter = AtomicLong(1L)
    internal val streamingSnapshotCopyCount = AtomicLong(0L)
    @Volatile internal var wasBackgrounded = false
    @Volatile internal var visible = true
    internal val presenceLock = Any()
    internal val presenceSequence = AtomicLong()
    internal val activeThreadIdsByEnv = ConcurrentHashMap<String, String>()

    internal val reconnect = LiveGoatCoreClientReconnect(
        scope = scope,
        hostLookup = hostLookup,
        allHostsProvider = allHostsProvider,
        isConnected = ::isConnected,
        hasPendingSocket = { envId -> pendingSockets.containsKey(envId) },
        reconnectHost = { host -> reconnectHostCallback?.invoke(host) },
        baseDelayMs = reconnectBaseDelayMs,
        dialLock = ::dialLock,
        activeEnvironmentIdProvider = { activeEnvironmentId },
    )

    internal val rpc = LiveGoatCoreClientRpc(
        bridge = bridge,
        resolveAttachedSocket = ::resolveAttachedSocket,
        clockMs = clockMs,
    )

    internal val rpcCoordinator = LiveHostRpcSessionCoordinator(
        maxPendingPerEnv = LiveHostRpcSessionCoordinator.DEFAULT_MAX_PENDING_PER_ENV,
    )

    val frames = LiveGoatCoreClientFrames(
        workspaceFlow = workspaceFlow,
        threadFlows = threadFlows,
        streamingDeltaFlows = streamingDeltaFlows,
        latestSeqByThread = latestSeqByThread,
        defaultThreadSnapshot = ::defaultThreadSnapshot,
        isConnected = ::isConnected,
        onPhoneHelloConnected = ::handlePhoneHelloConnected,
        onFleetUpdated = ::rebuildHostList,
        onThreadReset = { scopedId -> oldestLoadedSeqByThread.remove(scopedId) },
        pairedHostsProvider = allHostsProvider,
        clockMs = clockMs,
        coalesceScope = scope,
        coalesceYieldOnly = isTestDispatcher(ioDispatcher),
    )

    internal val outboxSync = LiveGoatCoreClientOutboxSync(
        bridge = bridge,
        workspaceFlow = workspaceFlow,
        threadFlows = threadFlows,
        streamingDeltaFlows = streamingDeltaFlows,
        latestSeqByThread = latestSeqByThread,
        oldestLoadedSeqByThread = oldestLoadedSeqByThread,
        frames = frames,
        isConnected = ::isConnected,
        isAttachedSocketCurrent = { envId, socketId -> attachedSockets[envId]?.socketId == socketId },
        resolveRouteTarget = ::resolveRouteTarget,
        activeEnvironmentIdProvider = { activeEnvironmentId },
        resolveTransportAndMachine = { envId -> resolveTransportAndMachine(envId) },
        monotonicOutboxGeneration = ::monotonicOutboxGeneration,
        performCanonicalRpc = { envId, method, params, cid -> performCanonicalRpc(envId, method, params, cid) },
        clockMs = clockMs,
    )

    init {
        frames.onCardsCursorUpdated = { envId, cursorJson ->
            rpcCoordinator.updateSubscriptionCursor(envId, "ws:cards:$envId", cursorJson)
            persistCardsCursor(envId, cursorJson)
        }
        frames.onThreadCursorUpdated = { transportEnvId, scopedId, cursorJson ->
            rpcCoordinator.updateSubscriptionCursor(transportEnvId, "thread:$scopedId", cursorJson)
        }
        bridge.setInboundFrameListener { envId, socketId, rawJson ->
            if (isCurrentOrPendingSocket(envId, socketId)) {
                lastInboundFrameMsByEnv[envId] = clockMs()
                val frameType = frames.handleInboundFrame(envId, socketId, rawJson)
                if (frameType == null || frameType == "phone_alert" || frameType == "notification_dismissed") {
                    onAlertFrame?.invoke(envId, rawJson)
                }
            }
        }
        bridge.setSocketCloseDetailListener { envId, socketId, code, _, refusalReason ->
            synchronized(dialLock(envId)) {
                if (!refusalReason.isNullOrBlank() && isCurrentOrPendingSocket(envId, socketId)) {
                    lastRefusalReasonByEnv[envId] = refusalReason
                }
                if (socketId.isNotBlank() && pendingSockets[envId] == socketId) {
                    handleTerminalSocketClose(envId, socketId, 0L, code, refusalReason)
                }
            }
        }
        bridge.setSocketOpenPathListener { envId, socketId, path ->
            if (isCurrentOrPendingSocket(envId, socketId) && path.isNotBlank()) {
                activeTransportPathByEnv[envId] = path.trim().uppercase()
                rebuildHostList()
            }
        }
    }

    fun isObservedDirectPath(environmentId: String): Boolean =
        activeTransportPathByEnv[environmentId].equals("DIRECT", ignoreCase = true)

    fun isCurrentOrPendingSocket(environmentId: String, socketId: String): Boolean {
        if (socketId.isBlank()) return true
        val active = attachedSockets[environmentId]
        val pending = pendingSockets[environmentId]
        if (active == null && pending == null) return !managedHosts.contains(environmentId)
        return active?.socketId == socketId || pending == socketId
    }

    fun disconnect(environmentId: String): AttachedSocket? = synchronized(dialLock(environmentId)) {
        reconnect.markUserDisconnected(environmentId)
        managedHosts.add(environmentId)
        activeTransportPathByEnv.remove(environmentId)
        val attached = removeAttachedSocket(environmentId)
        frames.onEnvironmentDisconnected(environmentId)
        rpcCoordinator.onSocketClosed(environmentId, attached?.socketId.orEmpty(), closeCode = 1000)
        rpcCoordinator.clearEnvironmentSubscriptions(environmentId)
        pendingSockets.remove(environmentId)?.let { bridge.closePenSocket(it, 1000, "user_disconnect") }
        attached
    }

    fun clearUserDisconnected(environmentId: String) {
        reconnect.clearUserDisconnected(environmentId)
        rpcCoordinator.clearRevocation(environmentId)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) =
        reconnect.retryOfflineHostsImmediately(reason, supersedePending)
    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = frames.inboxResolutionMeta(itemId)
    fun threadRequestTarget(requestId: String): Pair<String, String>? = frames.threadRequestTarget(requestId)
    fun hasPendingSocket(environmentId: String): Boolean = pendingSockets.containsKey(environmentId)
    fun connectedEnvironmentIds(): List<String> = attachedSockets.keys.toList()
    fun latestSeqForThread(scopedThreadId: String): Long = latestSeqByThread[scopedThreadId]?.coerceAtLeast(1L) ?: 1L
    fun oldestLoadedSeqForThread(scopedThreadId: String): Long? = oldestLoadedSeqByThread[scopedThreadId]?.takeIf { it > 0L }
    fun pairedHostIds(): Set<String> = allHostsProvider().mapTo(HashSet()) { it.environmentId }
    fun markBackgrounded() { wasBackgrounded = true }

    fun recordOldestLoadedSeq(scopedThreadId: String, minSeq: Long) {
        if (minSeq > 0L) oldestLoadedSeqByThread.merge(scopedThreadId, minSeq, ::minOf)
    }

    fun resolveRouteTarget(environmentId: String?): ResolvedRouteTarget? =
        LiveGoatCoreClientRuntimeRouting.resolveRouteTarget(this, environmentId)

    fun resolveTransportAndMachine(
        targetEnvironmentId: String?,
        remoteMachineNodeId: String? = null,
        remoteMachineName: String? = null,
        wireRemoteMachineNodeId: String? = null,
    ): Pair<String?, JSONObject?> =
        LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(
            this, targetEnvironmentId, remoteMachineNodeId, remoteMachineName, wireRemoteMachineNodeId,
        )

    fun probeConnectedSocketsOnForeground(probeTimeoutMs: Long = DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS) =
        LiveGoatCoreClientRuntimeRouting.probeConnectedSocketsOnForeground(this, probeTimeoutMs)

    fun loadNextCardPage(environmentId: String? = null, projectKey: String? = null): Boolean =
        LiveGoatCoreClientRuntimeRouting.loadNextCardPage(this, environmentId, projectKey)

    fun loadLaunchChildrenPage(parentKey: String): Boolean =
        LiveGoatCoreClientRuntimeRouting.loadLaunchChildrenPage(this, parentKey)

    fun touchThreadFlow(scopedId: String) = LiveGoatCoreClientRuntimeRouting.touchThreadFlow(this, scopedId)

    fun evictIdleThreadFlowsIfNeeded(maxEntries: Int = MAX_CACHED_THREAD_FLOWS) =
        LiveGoatCoreClientRuntimeRouting.evictIdleThreadFlowsIfNeeded(this, maxEntries)

    fun ensureThreadSubscribed(scoped: HostScopedThreadId, loadInitialPage: Boolean = true) =
        LiveGoatCoreClientRuntimeRouting.ensureThreadSubscribed(this, scoped, loadInitialPage)

    fun unsubscribeThread(environmentId: String, rawThreadId: String) =
        LiveGoatCoreClientRuntimeRouting.unsubscribeThread(this, environmentId, rawThreadId)

    fun reportVisibility(value: Boolean) = LiveGoatCoreClientRuntimeRouting.reportVisibility(this, value)

    fun setActiveThreadPresence(environmentId: String, rawThreadId: String) =
        LiveGoatCoreClientRuntimeRouting.setActiveThreadPresence(this, environmentId, rawThreadId)

    fun clearActiveThreadPresence(environmentId: String? = null, rawThreadId: String? = null) =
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
        return runCatching {
            bridge.sendRawTextFrame(attached.socketId, frame.toString())
            true
        }.getOrDefault(false)
    }

    fun resolveAttachedSocket(explicitEnvironmentId: String?): AttachedSocket? {
        if (!explicitEnvironmentId.isNullOrBlank()) return attachedSockets[explicitEnvironmentId]
        val active = activeEnvironmentId
        if (!active.isNullOrBlank()) return attachedSockets[active]
        return attachedSockets.values.firstOrNull()
    }

    private fun removeAttachedSocket(environmentId: String): AttachedSocket? {
        connectedSocketIdsByEnv.remove(environmentId)
        return attachedSockets.remove(environmentId)?.also { frames.botRoster.disconnect(environmentId, it.socketId) }
    }

    fun openManagedSocket(host: PersistedPairedHost, identity: PenPhoneIdentityRecord) =
        synchronized(dialLock(host.environmentId)) { LiveGoatCoreClientRuntimeSocketLifecycle.openSerially(this, host, identity) }

    fun onHostConnected(attached: AttachedSocket) =
        LiveGoatCoreClientRuntimeSocketLifecycle.onHostConnected(this, attached)

    internal fun handleTerminalSocketClose(
        envId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        explicitRefusalReason: String?,
    ) = LiveGoatCoreClientRuntimeSocketLifecycle.handleTerminalSocketClose(
        this, envId, socketId, attachmentEpoch, closeCode, explicitRefusalReason,
    )

    internal fun monotonicOutboxGeneration(environmentId: String, attachmentEpoch: Long): Long {
        val current = maxOf(attachmentEpoch, latestEpochByEnv[environmentId] ?: 0L, 1L)
        latestEpochByEnv[environmentId] = current
        return current
    }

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
                        val batch = runCatching { bridge.drainChanges(0L) }.getOrNull() ?: break
                        for (change in batch.changes) {
                            when (change.kind) {
                                NativeChangeKind.INBOX_SUMMARY_UPDATED -> {
                                    latestNeedsYouCount = change.needsYouCount
                                    pendingInboxRefresh = true
                                }
                                NativeChangeKind.WORKSPACE_INVALIDATED -> {
                                    pendingWorkspaceInvalidation = true
                                    pendingInboxRefresh = true
                                }
                                else -> handleNativeChange(change)
                            }
                        }
                        hasMore = batch.hasMore
                        batches += 1
                    }
                    // Coalesce burst WORKSPACE_INVALIDATED / INBOX_SUMMARY_UPDATED wakes once per pass.
                    latestNeedsYouCount?.let { count ->
                        workspaceFlow.update { current ->
                            if (current.needsYouCount == count) current else current.copy(needsYouCount = count)
                        }
                    }
                    if (pendingWorkspaceInvalidation) {
                        outboxSync.paintHotShellFromCache()
                    } else if (pendingInboxRefresh) {
                        outboxSync.refreshInboxItems()
                    }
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
            NativeChangeKind.SOCKET_STATE_CHANGED -> handleSocketStateChanged(change)
            NativeChangeKind.RPC_RESPONSE_RECEIVED -> rpc.handleRpcResponse(change)
            NativeChangeKind.VISIBLE_THREAD_DELTA -> handleVisibleThreadDelta(change)
            NativeChangeKind.OUTBOX_DELIVERED -> if (change.clientRequestId.isNotBlank()) {
                bridge.ackOutboxDelivered(change.clientRequestId, clockMs())
                outboxSync.refreshOutboxSnapshots()
            }
            NativeChangeKind.RESYNC_REQUESTED -> if (change.threadId.isNotEmpty()) {
                val scoped = HostScopedThreadId.format(change.environmentId, change.threadId)
                scope.launch { outboxSync.loadThreadPage(scoped) }
            }
            else -> Unit
        }
    }

    private fun handleSocketStateChanged(change: NativeClientChange) = synchronized(dialLock(change.environmentId)) {
        if (change.connected) {
            markSocketConnected(change.environmentId, change.socketId, change.attachmentEpoch)
        } else {
            handleTerminalSocketClose(
                envId = change.environmentId,
                socketId = change.socketId,
                attachmentEpoch = change.attachmentEpoch,
                closeCode = change.closeCode,
                explicitRefusalReason = null,
            )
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
        // Single-writer guard (`P0-08`): skip non-final VISIBLE_THREAD_DELTA when raw text_append drives stream.
        val rawDriven = frames.isRawTextAppendDriven(change.environmentId, change.threadId, change.itemId)
        if (!change.isFinal && rawDriven) return
        val resolvedEnv = change.machineNodeId?.trim()?.takeIf { it.isNotEmpty() }
            ?: frames.resolveStreamScopeEnv(change.environmentId, change.threadId)
        val scopedId = HostScopedThreadId.format(resolvedEnv, change.threadId)
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        if (change.isFinal) {
            val activeStreamCount = streamingDeltaFlows.values.count { it.value.isNotEmpty() }
            val assembled = when {
                change.replace && change.text.isNotBlank() -> change.text
                else -> deltaFlow.value.takeIf { it.isNotBlank() }
                    ?.let { existing ->
                        if (!rawDriven && change.text.isNotEmpty() && !existing.endsWith(change.text)) existing + change.text else existing
                    }
                    ?: if (activeStreamCount <= 1) {
                        runCatching { bridge.activeMarkdownText() }.getOrNull()?.takeIf { it.isNotBlank() }
                            ?: change.text
                    } else {
                        change.text
                    }
            }
            deltaFlow.value = ""
            frames.clearRawStreamBuffer(scopedId)
            if (assembled.isNotBlank() && !MobileWireFfi.isNoReplySuppressed(assembled)) {
                val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
                flow.update { current ->
                    val base = current ?: defaultThreadSnapshot(scopedId)
                    val itemId = change.itemId.ifBlank { "stream-${change.revision}" }
                    val existingIdx = base.items.indexOfLast { it.id == itemId }
                    val existing = if (existingIdx >= 0) base.items[existingIdx] else null
                    val nextItems = if (existing != null && existing.seq != null && !existing.isStreaming) {
                        base.items.filterNot { it.id.startsWith("stream-") && it.id != existing.id }
                    } else if (existingIdx >= 0 && existing != null) {
                        base.items.toMutableList().apply { set(existingIdx, existing.copy(body = assembled, isStreaming = false)) }
                    } else {
                        val updatedItem = ThreadFeedItem(
                            id = itemId,
                            kind = ThreadMessageKind.ASSISTANT,
                            authorLabel = base.modelLabel,
                            body = assembled,
                            timestampLabel = "now",
                            isStreaming = false,
                            createdAtEpochMs = clockMs(),
                        )
                        listOf(updatedItem) + base.items.filterNot { it.id.startsWith("stream-") }
                    }
                    base.copy(isStreaming = false, items = nextItems)
                }
            } else {
                threadFlows[scopedId]?.update { current ->
                    if (current == null || !current.isStreaming) current else current.copy(isStreaming = false)
                }
            }
        } else {
            if (change.replace) deltaFlow.value = change.text
            else if (change.text.isNotEmpty()) deltaFlow.update { it + change.text }
            threadFlows[scopedId]?.update { current ->
                if (current == null || current.isStreaming) current
                else {
                    streamingSnapshotCopyCount.incrementAndGet()
                    current.copy(isStreaming = true)
                }
            }
        }
    }

    private fun handlePhoneHelloConnected(environmentId: String, socketId: String) {
        if (attachedSockets[environmentId]?.socketId == socketId || socketId.isBlank()) return
        markSocketConnected(environmentId, socketId, incomingEpoch = 0L)
    }

    fun paintHotShellFromCache() = outboxSync.paintHotShellFromCache()
    fun refreshInboxItems() = outboxSync.refreshInboxItems()

    internal fun ensureCardsBaselineHydratedForCursor(environmentId: String) {
        if (environmentId.isBlank() || frames.cardsCursorFor(environmentId) != null) return
        val persisted = cardsCursorStore?.get(cardsBaselineKey(environmentId))?.trim()?.takeIf { it.isNotEmpty() }
            ?: return
        val restoredCursor = frames.restorePersistedCardsBaseline(environmentId, persisted) ?: return
        rpcCoordinator.updateSubscriptionCursor(environmentId, "ws:cards:$environmentId", restoredCursor)
    }

    /**
     * In-place Bots/Cards refresh on an already-connected host (Beta .12 P1-3): resets
     * `botRoster.subscription` & error state, unsubscribes any prior `ws:cards:$environmentId`,
     * and re-subscribes `ws:cards:$environmentId` cleanly without mutating socket epochs or
     * replaying unrelated topics/outbox.
     */
    internal fun refreshCardsAndBotsInPlace(environmentId: String): Boolean {
        val attached = attachedSockets[environmentId] ?: return false
        val scopeId = "ws:cards:$environmentId"
        frames.botRoster.prepareInPlaceRefresh(environmentId, attached.socketId)
        rpcCoordinator.subscriptionIdForScope(environmentId, scopeId)?.let { prevSubId ->
            unsubscribeOnHost(environmentId, prevSubId)
        }
        val savedCursor = frames.cardsCursorFor(environmentId)
        val includeRemote = LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(this, environmentId)
        return subscribeOnHost(
            scopeId = scopeId,
            environmentId = environmentId,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                cursor = savedCursor,
                includeRemote = includeRemote,
            ),
            cursor = savedCursor,
        )
    }

    private fun persistCardsCursor(environmentId: String, cursorJson: String?) {
        if (environmentId.isBlank()) return
        val baseline = if (cursorJson.isNullOrBlank()) null else frames.persistableCardsBaselineJson(environmentId)
        runCatching {
            cardsCursorStore?.put(cardsBaselineKey(environmentId), baseline.orEmpty())
        }
    }

    private fun cardsBaselineKey(environmentId: String): String = "baseline:$environmentId"

    fun subscribeOnHost(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String? = null,
    ): Boolean = subscribeOnHostWithSubId(scopeId, environmentId, topic, params, cursor) != null

    fun subscribeOnHostWithId(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String? = null,
    ): String? = dispatchSubscription(scopeId, environmentId, topic, params, cursor, fallbackToScopeIdOnBlankSubId = false)

    fun subscribeOnHostWithSubId(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String? = null,
    ): String? = dispatchSubscription(scopeId, environmentId, topic, params, cursor, fallbackToScopeIdOnBlankSubId = true)

    private fun dispatchSubscription(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String?,
        fallbackToScopeIdOnBlankSubId: Boolean,
    ): String? {
        val attached = resolveAttachedSocket(environmentId) ?: return null
        val sanitizedParams = if (topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS && !cursor.isNullOrBlank()) {
            LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                cursor = cursor,
                existingParamsJson = params?.toString(),
            )
        } else {
            params
        }
        val paramsStr = sanitizedParams?.toString()
        val registered = rpcCoordinator.registerSubscription(
            scopeId = scopeId,
            environmentId = attached.environmentId,
            socketId = attached.socketId,
            topic = topic,
            paramsJson = paramsStr,
            cursor = cursor,
        )
        val wireScopeId = RpcScopeIdCompactor.compact(scopeId)
        val effectiveEpoch = maxOf(
            attached.attachmentEpoch,
            bridge.recordedAttachmentEpoch(attached.environmentId, attached.socketId) ?: 0L,
        )
        return runCatching {
            val outbound = bridge.subscribeStream(
                scopeId = wireScopeId,
                environmentId = attached.environmentId,
                socketId = attached.socketId,
                attachmentEpoch = effectiveEpoch,
                topic = topic,
                paramsJson = paramsStr,
                cursor = cursor,
                sendViaPen = true,
            )
            val assigned = outbound.subscriptionId?.takeIf { it.isNotBlank() } ?: registered?.subscriptionId
            if (!assigned.isNullOrBlank()) {
                rpcCoordinator.bindSubscriptionId(attached.environmentId, scopeId, assigned)
                assigned
            } else if (fallbackToScopeIdOnBlankSubId) {
                wireScopeId
            } else {
                null
            }
        }.onFailure { err ->
            GoatCoreLog.w(
                "Subscription dispatch failed env=${attached.environmentId} topic=$topic scopeId=$wireScopeId epoch=$effectiveEpoch",
                err,
            )
        }.getOrNull()
    }

    fun unsubscribeOnHost(environmentId: String?, subId: String) {
        if (subId.isBlank()) return
        val attached = resolveAttachedSocket(environmentId)
        rpcCoordinator.unregisterSubscription(attached?.environmentId ?: environmentId.orEmpty(), subId)
        val removedByRust = runCatching {
            bridge.unsubscribeStream(
                socketId = attached?.socketId.orEmpty(),
                subscriptionId = subId,
                sendViaPen = attached != null,
            )
        }.getOrNull()
        if (removedByRust == null && attached != null) {
            sendFireAndForgetFrame(attached.environmentId, JSONObject().put("type", "unsubscribe").put("subId", subId))
        }
    }

    suspend fun performCanonicalRpc(
        explicitEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val quotaEnv = resolveAttachedSocket(explicitEnvironmentId)?.environmentId
            ?: explicitEnvironmentId?.takeIf { it.isNotBlank() }
        if (quotaEnv != null && rpcCoordinator.isRevoked(quotaEnv)) {
            return CoreValueResult.Failure("Host revoked this device. Pair again.", errorCode = "revoked", isUnavailable = true)
        }
        val quotaToken = if (quotaEnv != null) {
            rpcCoordinator.tryAcquirePendingQuota(quotaEnv)
                ?: return CoreValueResult.Failure(
                    message = LiveGoatCoreClientRpc.localizedBackpressureMessage(),
                    errorCode = "pending_limit_exceeded",
                    isUnavailable = true,
                )
        } else {
            null
        }
        return try {
            rpc.performCanonicalRpc(explicitEnvironmentId, method, params, clientRequestId, timeoutMs)
        } finally {
            if (quotaEnv != null && quotaToken != null) rpcCoordinator.releasePendingQuota(quotaEnv, quotaToken)
        }
    }

    suspend fun performRoutedRpc(
        targetEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> {
        val (transportEnv, machineRef) = if (params.has("machine")) {
            targetEnvironmentId to null
        } else {
            resolveTransportAndMachine(targetEnvironmentId)
        }
        val wireParams = if (machineRef != null && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return performCanonicalRpc(transportEnv, method, wireParams, clientRequestId, timeoutMs)
    }

    suspend fun dispatchReadyOutbox(
        attached: AttachedSocket,
        targetClientRequestId: String?,
        targetEntryId: String?,
    ): CoreActionResult = outboxSync.dispatchReadyOutbox(attached, targetClientRequestId, targetEntryId)

    fun refreshOutboxSnapshots() = outboxSync.refreshOutboxSnapshots()
    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId = outboxSync.resolveScopedThreadId(rawThreadId)
    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult = outboxSync.loadOlderThreadHistory(threadId)
    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot = outboxSync.defaultThreadSnapshot(scopedThreadId)

    companion object {
        private const val MAX_DRAIN_BATCHES_PER_PASS: Int = 64
        const val DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS: Long = 5_000L
        const val MAX_CACHED_THREAD_FLOWS: Int = 16

        private fun isTestDispatcher(dispatcher: CoroutineDispatcher): Boolean =
            dispatcher.javaClass.name.contains("TestDispatcher")
    }
}
