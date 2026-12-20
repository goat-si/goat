package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Internal Megazord runtime engine for [LiveGoatCoreClient]:
 * - Single coalesced pull-drain loop (bounded batches + `wakePending` re-arm, zero lost wakes)
 * - Per-environment socket map (`attachedSockets` + `pendingSockets`) with stale-socket filtering
 * - Continuous exponential-backoff reconnect (`#6715` parity) via [LiveGoatCoreClientReconnect]
 * - Host-isolated `PendingRpc` multiplexer & monotonic epoch-2 outbox generation tracking
 * - Delegates thread-page loading, outbox flush, and cache paint to [LiveGoatCoreClientOutboxSync]
 */
internal class LiveGoatCoreClientRuntime(
    private val penChannel: PenChannel,
    private val onAlertFrame: ((String, String) -> Unit)? = null,
    val bridge: NativeClientBridge,
    val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    val pairingFlow: MutableStateFlow<PairingState>,
    val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val hostLookup: (String) -> PersistedPairedHost?,
    private val allHostsProvider: () -> List<PersistedPairedHost>,
    private val reconnectHostCallback: ((PersistedPairedHost) -> Unit)? = null,
    val ioDispatcher: CoroutineDispatcher,
    val clockMs: () -> Long,
    reconnectBaseDelayMs: Long = LiveGoatCoreClientReconnect.DEFAULT_BASE_DELAY_MS,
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
    private val socketGenerationCounter = AtomicLong(1L)

    private val _activeEnvironmentFlow = MutableStateFlow<String?>(null)
    val activeEnvironmentFlow: kotlinx.coroutines.flow.StateFlow<String?> = _activeEnvironmentFlow

    var activeEnvironmentId: String?
        get() = _activeEnvironmentFlow.value
        set(value) {
            _activeEnvironmentFlow.value = value
        }

    private val attachedSockets = ConcurrentHashMap<String, AttachedSocket>()
    private val dialLocks = ConcurrentHashMap<String, Any>()
    private val managedHosts = ConcurrentHashMap.newKeySet<String>()
    private fun dialLock(id: String) = dialLocks.computeIfAbsent(id) { Any() }
    private val pendingSockets = ConcurrentHashMap<String, String>()
    private val latestEpochByEnv = ConcurrentHashMap<String, Long>()
    private val connectedSocketIdsByEnv = ConcurrentHashMap<String, String>()
    private val subscribedThreads = ConcurrentHashMap.newKeySet<String>()
    private val threadSubIdsByScopedId = ConcurrentHashMap<String, Pair<String, String>>()
    private val threadFlowLruLock = Any()
    private val threadFlowLru = LinkedHashMap<String, Long>(32, 0.75f, true)
    private val latestSeqByThread = ConcurrentHashMap<String, Long>()
    private val oldestLoadedSeqByThread = ConcurrentHashMap<String, Long>()
    private val lastRefusalReasonByEnv = ConcurrentHashMap<String, String>()
    private val lastInboundFrameMsByEnv = ConcurrentHashMap<String, Long>()
    private val pageSubCounter = AtomicLong(1L)
    private val zombieProbeCounter = AtomicLong(1L)
    internal val streamingSnapshotCopyCount = AtomicLong(0L)
    @Volatile private var wasBackgrounded = false

    internal val reconnect = LiveGoatCoreClientReconnect(
        scope = scope,
        hostLookup = hostLookup,
        allHostsProvider = allHostsProvider,
        isConnected = ::isConnected,
        hasPendingSocket = { envId -> pendingSockets.containsKey(envId) },
        reconnectHost = { host -> reconnectHostCallback?.invoke(host) },
        baseDelayMs = reconnectBaseDelayMs,
        dialLock = ::dialLock,
    )

    private val rpc = LiveGoatCoreClientRpc(
        bridge = bridge,
        resolveAttachedSocket = ::resolveAttachedSocket,
        clockMs = clockMs,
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
        resolveRouteTarget = ::resolveRouteTarget,
        activeEnvironmentIdProvider = { activeEnvironmentId },
        resolveTransportAndMachine = { envId -> resolveTransportAndMachine(envId) },
        monotonicOutboxGeneration = ::monotonicOutboxGeneration,
        performCanonicalRpc = { envId, method, params, cid -> performCanonicalRpc(envId, method, params, cid) },
        clockMs = clockMs,
    )

    init {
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
    }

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
        val attached = removeAttachedSocket(environmentId)
        pendingSockets.remove(environmentId)?.let { bridge.closePenSocket(it, 1000, "user_disconnect") }
        attached
    }

    fun clearUserDisconnected(environmentId: String) = reconnect.clearUserDisconnected(environmentId)

    fun retryOfflineHostsImmediately(reason: String) = reconnect.retryOfflineHostsImmediately(reason)

    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? = frames.inboxResolutionMeta(itemId)

    fun threadRequestTarget(requestId: String): Pair<String, String>? = frames.threadRequestTarget(requestId)

    fun isConnected(environmentId: String): Boolean {
        if (attachedSockets.containsKey(environmentId)) return true
        val peer = frames.fleetState.relayHubForMachine(environmentId)
        if (peer != null && peer.isOnline && attachedSockets.containsKey(peer.hubEnvironmentId)) return true
        val cardHub = frames.remoteCardHub(environmentId)
        return cardHub != null && attachedSockets.containsKey(cardHub.first)
    }

    /** Resolves direct paired socket OR fleet hub relay target for [environmentId]. */
    fun resolveRouteTarget(environmentId: String?): ResolvedRouteTarget? {
        val target = environmentId?.trim().orEmpty()
        if (target.isEmpty()) {
            val attached = resolveAttachedSocket(null) ?: return null
            return ResolvedRouteTarget(attached.environmentId, null)
        }
        if (attachedSockets.containsKey(target) || hostLookup(target) != null) {
            return ResolvedRouteTarget(target, null)
        }
        val peer = frames.fleetState.relayHubForMachine(target)
        if (peer != null) {
            return ResolvedRouteTarget(peer.hubEnvironmentId, peer.nodeId to peer.name)
        }
        val cardHub = frames.remoteCardHub(target)
        if (cardHub != null) {
            return ResolvedRouteTarget(cardHub.first, target to cardHub.second)
        }
        return null
    }

    fun hasPendingSocket(environmentId: String): Boolean = pendingSockets.containsKey(environmentId)

    fun connectedEnvironmentIds(): List<String> = attachedSockets.keys.toList()

    fun latestSeqForThread(scopedThreadId: String): Long =
        latestSeqByThread[scopedThreadId]?.coerceAtLeast(1L) ?: 1L

    fun oldestLoadedSeqForThread(scopedThreadId: String): Long? =
        oldestLoadedSeqByThread[scopedThreadId]?.takeIf { it > 0L }

    fun recordOldestLoadedSeq(scopedThreadId: String, minSeq: Long) {
        if (minSeq > 0L) {
            oldestLoadedSeqByThread.merge(scopedThreadId, minSeq, ::minOf)
        }
    }

    fun pairedHostIds(): Set<String> = allHostsProvider().mapTo(HashSet()) { it.environmentId }

    /**
     * Resolves the connected transport hub environment and optional remote `MachineRef` wire target
     * for local vs fleet-relayed RPCs (`resolve_request`, `answer_secret_request`, `handoff_take_over`,
     * `mark_read`, `memory_*`). Local directly-connected requests omit `machine`.
     */
    fun resolveTransportAndMachine(
        targetEnvironmentId: String?,
        remoteMachineNodeId: String? = null,
        remoteMachineName: String? = null,
    ): Pair<String?, JSONObject?> {
        if (!remoteMachineNodeId.isNullOrBlank()) {
            val transport = targetEnvironmentId?.takeIf { attachedSockets.containsKey(it) }
                ?: frames.fleetState.allMachines()
                    .firstOrNull { it.nodeId == remoteMachineNodeId && attachedSockets.containsKey(it.hubEnvironmentId) }
                    ?.hubEnvironmentId
                ?: frames.remoteCardHub(remoteMachineNodeId)?.first?.takeIf { attachedSockets.containsKey(it) }
                ?: activeEnvironmentId
            val ref = machineRefJson(remoteMachineNodeId).apply {
                remoteMachineName?.trim()?.takeIf { it.isNotEmpty() }?.let { put("name", it) }
            }
            return transport to ref
        }
        val target = targetEnvironmentId?.takeIf { it.isNotBlank() } ?: return activeEnvironmentId to null
        if (attachedSockets.containsKey(target)) return target to null
        val peer = frames.fleetState.allMachines().firstOrNull { !it.isLocalHub && it.nodeId == target }
        if (peer != null && attachedSockets.containsKey(peer.hubEnvironmentId)) {
            val ref = machineRefJson(peer.nodeId).put("name", peer.name)
            return peer.hubEnvironmentId to ref
        }
        val cardHub = frames.remoteCardHub(target)
        if (cardHub != null && attachedSockets.containsKey(cardHub.first)) {
            val ref = machineRefJson(target).put("name", cardHub.second)
            return cardHub.first to ref
        }
        return target to null
    }

    fun markBackgrounded() {
        wasBackgrounded = true
    }

    /**
     * Probes currently attached sockets on foreground return after backgrounding so half-open/zombie
     * sockets that died during OS Doze/sleep are closed and immediately redialed instead of hanging.
     */
    fun probeConnectedSocketsOnForeground(probeTimeoutMs: Long = DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS) {
        if (!wasBackgrounded) return
        wasBackgrounded = false
        val snapshot = attachedSockets.entries.toList()
        if (snapshot.isEmpty()) return
        for ((envId, attached) in snapshot) {
            val baselineInboundMs = lastInboundFrameMsByEnv[envId] ?: 0L
            val probeSeq = zombieProbeCounter.getAndIncrement()
            val probeSubId = "probe-$envId-$probeSeq"
            // Send the transient liveness subscribe/unsubscribe directly on the socket with a
            // self-owned `subId` so we neither leak a Rust `RpcMultiplexer` subscription slot nor
            // rely on fake-only `sub-$scopeId` naming when unsubscribing.
            val probeFrame = JSONObject()
                .put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS)
                .put("subId", probeSubId)
            val sent = sendFireAndForgetFrame(envId, probeFrame)
            if (!sent) {
                teardownZombieSocket(envId, attached, "zombie_probe_send_failed")
                continue
            }
            scope.launch {
                kotlinx.coroutines.delay(probeTimeoutMs)
                if (attachedSockets[envId] != attached) return@launch
                val latestInbound = lastInboundFrameMsByEnv[envId] ?: 0L
                if (latestInbound <= baselineInboundMs) {
                    GoatCoreLog.w("Foreground zombie socket detected env=$envId socket=${attached.socketId}; recycling")
                    teardownZombieSocket(envId, attached, "zombie_probe_timeout")
                } else {
                    unsubscribeOnHost(envId, probeSubId)
                }
            }
        }
    }

    private fun teardownZombieSocket(envId: String, attached: AttachedSocket, reason: String) {
        synchronized(dialLock(envId)) {
            if (attachedSockets[envId] != attached) return
            runCatching { bridge.closePenSocket(attached.socketId, 1006, reason) }
            handleTerminalSocketClose(
                envId = envId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                closeCode = 1006,
                explicitRefusalReason = null,
            )
        }
        reconnect.retryOfflineHostsImmediately(reason)
    }

    fun loadNextCardPage(environmentId: String? = null, projectKey: String? = null): Boolean {
        val nextPage = frames.cardPagesFor(environmentId, projectKey)
            .firstOrNull { it.parentThreadId == null && it.remaining > 0 && !it.before.isNullOrBlank() }
        if (nextPage != null) {
            val subSeq = pageSubCounter.getAndIncrement()
            val pageObj = if (nextPage.isListPage) {
                JSONObject()
                    .put("kind", "list")
                    .put("limit", 50)
                    .put("before", nextPage.before)
                    .apply {
                        nextPage.nodeId?.takeIf { it.isNotBlank() }?.let { put("nodeId", it) }
                    }
            } else {
                JSONObject()
                    .put("kind", "next")
                    .put("projectId", nextPage.projectId ?: JSONObject.NULL)
                    .put("before", nextPage.before ?: JSONObject.NULL)
                    .apply {
                        nextPage.nodeId?.takeIf { it.isNotBlank() }?.let { put("nodeId", it) }
                    }
            }
            val params = JSONObject()
                .put("includeRemote", true)
                .put("projectPage", pageObj)
            val scopePrefix = if (nextPage.isListPage) "ws:cards:list" else "ws:cards:page"
            val subId = subscribeOnHostWithSubId(
                scopeId = "$scopePrefix:$subSeq",
                environmentId = nextPage.environmentId,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
                params = params,
                cursor = null,
            ) ?: return false
            if (nextPage.isListPage) frames.markListPageSubId(subId)
            return true
        }
        val attached = resolveAttachedSocket(environmentId) ?: return false
        if (!frames.hostSupportsCapability(attached.environmentId, "fleet_thread_pages/1")) {
            return false
        }
        val subSeq = pageSubCounter.getAndIncrement()
        val listPage = JSONObject()
            .put("kind", "list")
            .put("limit", 50)
        val params = JSONObject()
            .put("includeRemote", true)
            .put("projectPage", listPage)
        val subId = subscribeOnHostWithSubId(
            scopeId = "ws:cards:list:$subSeq",
            environmentId = attached.environmentId,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            params = params,
            cursor = null,
        ) ?: return false
        frames.markListPageSubId(subId)
        return true
    }

    fun touchThreadFlow(scopedId: String) {
        if (scopedId.isBlank()) return
        synchronized(threadFlowLruLock) {
            threadFlowLru[scopedId] = clockMs()
        }
    }

    fun evictIdleThreadFlowsIfNeeded(maxEntries: Int = MAX_CACHED_THREAD_FLOWS) {
        val cap = maxEntries.coerceAtLeast(0)
        if (threadFlows.size <= cap) return
        val candidates = synchronized(threadFlowLruLock) {
            val ordered = ArrayList<String>(threadFlowLru.size + threadFlows.size)
            for (k in threadFlowLru.keys) ordered.add(k)
            for (k in threadFlows.keys) {
                if (!threadFlowLru.containsKey(k)) ordered.add(k)
            }
            ordered
        }
        var currentSize = threadFlows.size
        for (scopedId in candidates) {
            if (currentSize <= cap) break
            val flow = threadFlows[scopedId] ?: run {
                synchronized(threadFlowLruLock) { threadFlowLru.remove(scopedId) }
                continue
            }
            if (isThreadProtectedFromEviction(scopedId, flow)) continue
            unsubscribeThreadScoped(scopedId)
            if (threadFlows.remove(scopedId, flow)) {
                currentSize -= 1
                streamingDeltaFlows.remove(scopedId)
                latestSeqByThread.remove(scopedId)
                oldestLoadedSeqByThread.remove(scopedId)
                outboxSync.evictThread(scopedId)
                frames.evictThread(scopedId)
                synchronized(threadFlowLruLock) { threadFlowLru.remove(scopedId) }
            }
        }
    }

    private fun isThreadProtectedFromEviction(
        scopedId: String,
        flow: MutableStateFlow<ThreadDetailSnapshot?>,
    ): Boolean {
        if (flow.subscriptionCount.value > 0) return true
        val parsed = HostScopedThreadId.parse(scopedId, activeEnvironmentId.orEmpty())
        if (parsed.environmentId.isNotEmpty() && activeThreadIdsByEnv[parsed.environmentId] == parsed.threadId) {
            return true
        }
        val snap = flow.value
        if (snap != null && (snap.isStreaming || snap.outbox.isNotEmpty())) return true
        return false
    }

    fun ensureThreadSubscribed(scoped: HostScopedThreadId, loadInitialPage: Boolean = true) {
        if (scoped.environmentId.isEmpty() || scoped.threadId.isEmpty()) return
        touchThreadFlow(scoped.compositeId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId)
        val targetEnv = transportEnv ?: return
        if (!attachedSockets.containsKey(targetEnv)) return
        if (subscribedThreads.add(scoped.compositeId)) {
            val savedCursor = frames.threadCursorFor(scoped.compositeId)
            val params = JSONObject().apply {
                put("threadId", scoped.threadId)
                machineRef?.let { put("machine", it) }
            }
            val subId = subscribeOnHostWithSubId(
                scopeId = "thread:${scoped.compositeId}",
                environmentId = targetEnv,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD,
                params = params,
                cursor = savedCursor,
            )
            if (subId != null) {
                threadSubIdsByScopedId[scoped.compositeId] = targetEnv to subId
                if (loadInitialPage) {
                    scope.launch { outboxSync.loadThreadPage(scoped.compositeId) }
                }
            } else {
                subscribedThreads.remove(scoped.compositeId)
            }
        }
    }

    fun unsubscribeThread(environmentId: String, rawThreadId: String) {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return
        unsubscribeThreadScoped(HostScopedThreadId.format(environmentId, rawThreadId))
    }

    private fun unsubscribeThreadScoped(scopedId: String) {
        subscribedThreads.remove(scopedId)
        val subEntry = threadSubIdsByScopedId.remove(scopedId) ?: return
        unsubscribeOnHost(subEntry.first, subEntry.second)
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
        synchronized(dialLock(host.environmentId)) { openSerially(host, identity) }

    private fun openSerially(host: PersistedPairedHost, identity: PenPhoneIdentityRecord) {
        reconnect.cancelPendingTimer(host.environmentId)
        val gen = socketGenerationCounter.getAndIncrement()
        val socketId = "pen-${host.environmentId}-$gen"
        managedHosts.add(host.environmentId)
        val previousPending = pendingSockets.put(host.environmentId, socketId)
        if (previousPending != null && previousPending != socketId) {
            bridge.closePenSocket(previousPending, 1000, "superseded_pending")
        }
        val fallbackRelays = try {
            bridge.compiledRelays()
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            pendingSockets.remove(host.environmentId, socketId)
            throw cancelled
        } catch (_: Exception) {
            penChannel.compiledDefaultRelays()
        }
        // Only the active machine drives the header; dialing another paired machine must not relabel it.
        val active = activeEnvironmentId
        if (active == null || active == host.environmentId) {
            workspaceFlow.update {
                it.copy(
                    connectionState = CoreConnectionState.Connecting(host.label),
                    activeEnvironmentName = host.label,
                )
            }
        }
        val directOnly = host.direct.isNotEmpty() && host.relays.isEmpty()
        val effectiveRelays = if (directOnly) emptyList() else host.relays.ifEmpty { fallbackRelays }
        val effectiveFallbackRelays = if (directOnly) emptyList() else fallbackRelays
        try {
            bridge.openManagedSocket(
                environmentId = host.environmentId,
                options = PenOpenSocketRequest(
                    socketId = socketId,
                    generation = gen,
                    nodeId = host.nodeId,
                    remoteNoisePubB64 = host.remoteNoisePubB64,
                    localNoiseKeyB64 = identity.noiseKeyB64,
                    localSignKeyB64 = "",
                    relays = effectiveRelays,
                    fallbackRelays = effectiveFallbackRelays,
                    direct = host.direct,
                    service = LiveGoatCoreClientPairing.PEN_SERVICE_NAME,
                    wsPath = LiveGoatCoreClientPairing.PEN_WS_PATH,
                    timeoutMs = 30_000L,
                ),
                nowMs = clockMs(),
            )
            if (!isCurrentOrPendingSocket(host.environmentId, socketId)) {
                bridge.closePenSocket(socketId, 1000, "superseded_pending")
            }
        } catch (error: Throwable) {
            if (!pendingSockets.remove(host.environmentId, socketId)) throw error
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (activeEnvironmentId == host.environmentId) {
                workspaceFlow.update {
                    it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true)
                }
            }
            rebuildHostList()
            reconnect.scheduleBackoffIfEligible(host.environmentId)
            throw error
        }
    }

    fun scheduleDrain() {
        wakePending.set(true)
        if (!drainRunning.compareAndSet(false, true)) return
        scope.launch {
            try {
                while (wakePending.getAndSet(false)) {
                    var batches = 0
                    var hasMore = true
                    while (hasMore && batches < MAX_DRAIN_BATCHES_PER_PASS) {
                        val batch = runCatching { bridge.drainChanges(0L) }.getOrNull() ?: break
                        for (change in batch.changes) handleNativeChange(change)
                        hasMore = batch.hasMore
                        batches += 1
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
            NativeChangeKind.INBOX_SUMMARY_UPDATED -> {
                workspaceFlow.update { it.copy(needsYouCount = change.needsYouCount) }
                outboxSync.refreshInboxItems()
            }
            NativeChangeKind.WORKSPACE_INVALIDATED -> {
                outboxSync.paintHotShellFromCache()
                outboxSync.refreshInboxItems()
            }
            NativeChangeKind.OUTBOX_DELIVERED -> {
                if (change.clientRequestId.isNotBlank()) {
                    bridge.ackOutboxDelivered(change.clientRequestId, clockMs())
                    outboxSync.refreshOutboxSnapshots()
                }
            }
            NativeChangeKind.RESYNC_REQUESTED -> {
                if (change.threadId.isNotEmpty()) {
                    val scoped = HostScopedThreadId.format(change.environmentId, change.threadId)
                    scope.launch { outboxSync.loadThreadPage(scoped) }
                }
            }
            NativeChangeKind.RPC_PROGRESS_RECEIVED, NativeChangeKind.UNKNOWN -> Unit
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
        if (lock == null) attachCurrent(envId, socketId, incomingEpoch)
        else synchronized(lock) { attachCurrent(envId, socketId, incomingEpoch) }
    }

    private fun attachCurrent(envId: String, socketId: String, incomingEpoch: Long) {
        if (envId.isBlank() || socketId.isBlank()) return
        if (managedHosts.contains(envId) && pendingSockets[envId] != socketId &&
            attachedSockets[envId]?.socketId != socketId) return
        val existing = attachedSockets[envId]
        val prevEpoch = latestEpochByEnv[envId] ?: 0L
        val resolvedEpoch = when {
            existing != null && existing.socketId == socketId -> maxOf(incomingEpoch, existing.attachmentEpoch, prevEpoch, 1L)
            else -> maxOf(incomingEpoch, prevEpoch + 1L, 1L)
        }
        latestEpochByEnv[envId] = resolvedEpoch
        pendingSockets.remove(envId, socketId)
        lastRefusalReasonByEnv.remove(envId)
        reconnect.onConnected(envId)

        val attached = AttachedSocket(envId, socketId, resolvedEpoch)
        attachedSockets[envId] = attached
        lastInboundFrameMsByEnv[envId] = clockMs()
        if (activeEnvironmentId == null) activeEnvironmentId = envId
        val host = hostLookup(envId)
        val envName = host?.label ?: envId
        val routeKind = host?.routeKind ?: ConnectionRouteKind.PEN_RELAY
        if (activeEnvironmentId == envId) {
            workspaceFlow.update {
                it.copy(
                    connectionState = CoreConnectionState.Connected(
                        environmentId = envId,
                        environmentName = envName,
                        transportLabel = routeKind.label,
                        routeKind = routeKind,
                    ),
                    activeEnvironmentName = envName,
                    isOffline = false,
                )
            }
        }
        rebuildHostList()
        if (connectedSocketIdsByEnv.put(envId, socketId) != socketId) {
            onHostConnected(attached)
        }
    }

    private fun handleTerminalSocketClose(
        envId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        explicitRefusalReason: String?,
    ) {
        val active = attachedSockets[envId]
        val pendingId = pendingSockets[envId]
        val matchesActive = active != null && if (socketId.isNotBlank()) {
            active.socketId == socketId
        } else {
            attachmentEpoch == 0L || active.attachmentEpoch <= attachmentEpoch
        }
        val matchesPending = (pendingId != null && (socketId.isBlank() || pendingId == socketId))
        if (!matchesActive && !matchesPending) return
        // If a pending dial failed while an older socket is still actively connected, leave the active socket intact.
        if (!matchesActive && active != null) {
            if (pendingId != null && (socketId.isBlank() || pendingId == socketId)) {
                pendingSockets.remove(envId, pendingId)
            }
            return
        }
        if (matchesActive) {
            attachedSockets.remove(envId, active!!)
            frames.botRoster.disconnect(envId, active.socketId)
            connectedSocketIdsByEnv.remove(envId, active.socketId)
        }
        if (pendingId != null && (socketId.isBlank() || pendingId == socketId)) {
            pendingSockets.remove(envId, pendingId)
        }
        fun belongsToHub(scopedKey: String): Boolean {
            val parsedEnv = HostScopedThreadId.parse(scopedKey, activeEnvironmentId.orEmpty()).environmentId
            return parsedEnv == envId || resolveRouteTarget(parsedEnv)?.transportEnvironmentId == envId
        }
        subscribedThreads.removeAll { key -> belongsToHub(key) }
        threadSubIdsByScopedId.keys.removeAll { key -> belongsToHub(key) }
        for ((scopedKey, flow) in threadFlows) {
            if (belongsToHub(scopedKey)) {
                streamingDeltaFlows[scopedKey]?.value = ""
                flow.update { current ->
                    if (current == null || (!current.isStreaming && current.isOffline)) {
                        current
                    } else {
                        current.copy(isStreaming = false, isOffline = true)
                    }
                }
            }
        }
        rpc.failPendingRpcsForEnvironment(envId, "Host connection closed (${closeCode ?: 1006}).")
        frames.onEnvironmentDisconnected(envId)
        frames.fleetState.markHubDisconnected(envId)
        frames.notifyPreviewEnvironmentDisconnected(envId)

        val refusal = explicitRefusalReason ?: lastRefusalReasonByEnv.remove(envId)
        val isUnlisted = closeCode == WS_CLOSE_REVOKED && (refusal == null || refusal == "unlisted")
        if (isUnlisted) {
            reconnect.markRevoked(envId)
            val envName = hostLookup(envId)?.label ?: envId
            pairingFlow.value = PairingState.AuthExpired(envName, "Host revoked this device. Pair again.")
            if (activeEnvironmentId == envId) {
                workspaceFlow.update {
                    it.copy(
                        connectionState = CoreConnectionState.AuthExpired(envName, "Host revoked this device. Pair again."),
                        isOffline = true,
                    )
                }
            }
        } else {
            if (activeEnvironmentId == envId) {
                workspaceFlow.update {
                    it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true)
                }
            }
            reconnect.scheduleBackoffIfEligible(envId)
        }
        rebuildHostList()
    }

    @Volatile private var visible = true
    private val presenceSequence = AtomicLong()
    private val activeThreadIdsByEnv = ConcurrentHashMap<String, String>()

    fun reportVisibility(value: Boolean) {
        visible = value
        if (!value) activeThreadIdsByEnv.clear()
        attachedSockets.values.forEach(::reportPresence)
    }

    fun setActiveThreadPresence(environmentId: String, rawThreadId: String) {
        if (environmentId.isBlank() || rawThreadId.isBlank()) return
        val prev = activeThreadIdsByEnv.put(environmentId, rawThreadId)
        if (prev != rawThreadId) {
            attachedSockets[environmentId]?.let(::reportPresence)
        }
    }

    fun clearActiveThreadPresence(environmentId: String? = null, rawThreadId: String? = null) {
        if (environmentId == null) {
            if (activeThreadIdsByEnv.isEmpty()) return
            val cleared = activeThreadIdsByEnv.entries.map { it.key to it.value }
            activeThreadIdsByEnv.clear()
            attachedSockets.values.forEach(::reportPresence)
            for ((env, tid) in cleared) {
                unsubscribeThread(env, tid)
            }
            evictIdleThreadFlowsIfNeeded()
            return
        }
        if (rawThreadId == null) {
            val clearedThreadId = activeThreadIdsByEnv.remove(environmentId)
            if (clearedThreadId != null) {
                attachedSockets[environmentId]?.let(::reportPresence)
                unsubscribeThread(environmentId, clearedThreadId)
                evictIdleThreadFlowsIfNeeded()
            }
            return
        }
        val removedFromPresence = activeThreadIdsByEnv.remove(environmentId, rawThreadId)
        if (removedFromPresence) {
            attachedSockets[environmentId]?.let(::reportPresence)
        }
        // Always unsubscribe the navigated-away thread even if presence was cleared on background
        // or overwritten by direct thread-to-thread navigation on the same host.
        if (activeThreadIdsByEnv[environmentId] != rawThreadId) {
            unsubscribeThread(environmentId, rawThreadId)
            evictIdleThreadFlowsIfNeeded()
        }
    }

    fun reportPresenceForAll() {
        attachedSockets.values.forEach(::reportPresence)
    }

    @Synchronized private fun reportPresence(attached: AttachedSocket) {
        if (onAlertFrame == null || attachedSockets[attached.environmentId] != attached) return
        val activeThreads = org.json.JSONArray().apply {
            if (visible) {
                activeThreadIdsByEnv[attached.environmentId]?.takeIf { it.isNotBlank() }?.let(::put)
            }
        }
        val frame = JSONObject().put("type", "set_client_presence")
            .put("seq", presenceSequence.incrementAndGet()).put("deviceKind", "mobile")
            .put("focused", visible).put("visible", visible)
            .put("activeThreadIds", activeThreads).put("voiceActive", false)
            .put("bannersDeliverable", true)
        runCatching { bridge.sendRawTextFrame(attached.socketId, frame.toString()) }
            .onFailure { GoatCoreLog.w("Could not send phone presence") }
    }

    fun onHostConnected(attached: AttachedSocket) {
        val id = attached.environmentId
        reportPresence(attached)
        frames.botRoster.connect(id, attached.socketId, hostLookup(id)?.label ?: id)
        val cardsParams = JSONObject().put("includeRemote", true)
        val savedCardsCursor = frames.cardsCursorFor(id)
        if (!subscribeOnHost("ws:cards:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS, cardsParams, cursor = savedCardsCursor)) {
            frames.botRoster.fail(id, attached.socketId)
        } else scope.launch {
            kotlinx.coroutines.delay(45_000)
            frames.botRoster.fail(id, attached.socketId)
        }
        subscribeOnHost("ws:projects:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS, null)
        subscribeOnHost("ws:providers:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS, null)
        subscribeOnHost("ws:usage:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_USAGE, null)
        subscribeOnHost("ws:inbox:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_INBOX, null)
        subscribeOnHost("ws:fleet:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET, null)
        subscribeOnHost("ws:fleet_summary:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET_SUMMARY, null)
        subscribeOnHost("ws:settings:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_SETTINGS, null)
        subscribeOnHost("ws:status:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS, null)
        for ((scopedKey, flow) in threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedKey, activeEnvironmentId.orEmpty())
            val isActive = (parsed.environmentId.isNotEmpty() && activeThreadIdsByEnv[parsed.environmentId] == parsed.threadId) ||
                flow.subscriptionCount.value > 0
            if (!isActive) continue
            val routesThroughHub = parsed.environmentId == attached.environmentId ||
                resolveRouteTarget(parsed.environmentId)?.transportEnvironmentId == attached.environmentId
            if (routesThroughHub && parsed.threadId.isNotEmpty()) {
                ensureThreadSubscribed(parsed)
            }
        }
        val outboxGen = monotonicOutboxGeneration(attached.environmentId, attached.attachmentEpoch)
        scope.launch {
            outboxSync.refreshInboxItems()
            bridge.onOutboxSocketReconnected(attached.environmentId, outboxGen, clockMs())
            outboxSync.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
        }
    }

    private fun monotonicOutboxGeneration(environmentId: String, attachmentEpoch: Long): Long {
        val current = maxOf(attachmentEpoch, latestEpochByEnv[environmentId] ?: 0L, 1L)
        latestEpochByEnv[environmentId] = current
        return current
    }

    private fun handleVisibleThreadDelta(change: NativeClientChange) {
        val streamKind = change.streamKind?.trim()?.lowercase(java.util.Locale.US)
        if (streamKind != null && streamKind !in setOf("assistant", "assistant_text", "text", "message")) {
            return
        }
        if (frames.isNonAssistantStreamItem(change.environmentId, change.threadId, change.itemId)) return
        // Single-writer guard (`P0-08`): when raw `text_append` frames are driving this thread/item
        // in `LiveGoatCoreClientFrames.handleTextAppend`, skip non-final `VISIBLE_THREAD_DELTA`
        // appends so Rust ingest + Kotlin raw frame parsing never double-append streamed tokens.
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
            if (assembled.isNotBlank()) {
                val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
                flow.update { current ->
                    val base = current ?: defaultThreadSnapshot(scopedId)
                    val itemId = change.itemId.ifBlank { "stream-${change.revision}" }
                    val existingIdx = base.items.indexOfLast { it.id == itemId }
                    val existing = if (existingIdx >= 0) base.items[existingIdx] else null
                    // Never clobber an authoritative finalized item (with server seq/attachments/artifacts)
                    // if a coalesced VISIBLE_THREAD_DELTA(isFinal=true) drains after item.completed.
                    val nextItems = if (existing != null && existing.seq != null && !existing.isStreaming) {
                        base.items.filterNot { it.id.startsWith("stream-") && it.id != existing.id }
                    } else if (existingIdx >= 0 && existing != null) {
                        val merged = existing.copy(
                            body = assembled,
                            isStreaming = false,
                        )
                        base.items.toMutableList().apply { set(existingIdx, merged) }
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
            if (change.replace) {
                deltaFlow.value = change.text
            } else if (change.text.isNotEmpty()) {
                deltaFlow.update { it + change.text }
            }
            threadFlows[scopedId]?.update { current ->
                if (current == null || current.isStreaming) {
                    current
                } else {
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

    fun rebuildHostList() {
        val activeId = activeEnvironmentId
        val localHosts = allHostsProvider()
        val fleetMachines = frames.fleetState.allMachines()
        val localFleetByHub = fleetMachines.filter { it.isLocalHub }.associateBy { it.hubEnvironmentId }
        val knownIds = HashSet<String>(localHosts.size * 2)
        val summaries = ArrayList<HostConnectionSummary>(localHosts.size + fleetMachines.size)

        val newTaskEnvs = ArrayList<NewTaskEnvironment>(localHosts.size + fleetMachines.size)
        for (host in localHosts) {
            knownIds.add(host.environmentId)
            knownIds.add(host.nodeId)
            val online = attachedSockets.containsKey(host.environmentId)
            val localFleet = localFleetByHub[host.environmentId]
            summaries.add(
                HostConnectionSummary(
                    id = host.environmentId,
                    name = host.label,
                    routeKind = if (online) host.routeKind else ConnectionRouteKind.OFFLINE,
                    endpointSummary = host.direct.firstOrNull() ?: host.relays.firstOrNull().orEmpty(),
                    isActive = host.environmentId == activeId,
                    isOnline = online,
                    authExpired = reconnect.isRevoked(host.environmentId),
                    activeThreadCount = localFleet?.activeThreadCount ?: 0,
                ),
            )
            newTaskEnvs.add(
                NewTaskEnvironment(
                    environmentId = host.environmentId,
                    label = host.label,
                    phase = if (online) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE,
                    statusText = host.direct.firstOrNull() ?: host.relays.firstOrNull().orEmpty(),
                ),
            )
        }
        for (peer in fleetMachines) {
            if (peer.isLocalHub || peer.nodeId in knownIds || (peer.penNodeId.isNotEmpty() && peer.penNodeId in knownIds)) continue
            knownIds.add(peer.nodeId)
            if (peer.penNodeId.isNotEmpty()) knownIds.add(peer.penNodeId)
            summaries.add(
                HostConnectionSummary(
                    id = peer.nodeId,
                    name = peer.name,
                    routeKind = peer.routeKind,
                    endpointSummary = peer.endpointSummary,
                    isActive = peer.nodeId == activeId,
                    isOnline = peer.isOnline,
                    activeThreadCount = peer.activeThreadCount,
                ),
            )
            newTaskEnvs.add(
                NewTaskEnvironment(
                    environmentId = peer.nodeId,
                    label = peer.name,
                    phase = if (peer.isOnline) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE,
                    statusText = peer.endpointSummary,
                    fleet = NewTaskFleetMachine(
                        transportEnvironmentId = peer.hubEnvironmentId,
                        status = if (peer.isOnline) NewTaskFleetStatus.ONLINE else NewTaskFleetStatus.OFFLINE,
                    ),
                ),
            )
        }
        val activeConn = workspaceFlow.value.connectionState as? CoreConnectionState.Connected
        for (envId in attachedSockets.keys) {
            if (envId in knownIds) continue
            knownIds.add(envId)
            val localFleet = localFleetByHub[envId]
            val label = localFleet?.name?.takeIf { it.isNotBlank() }
                ?: activeConn?.takeIf { it.environmentId == envId }?.environmentName
                ?: envId
            summaries.add(
                HostConnectionSummary(
                    id = envId,
                    name = label,
                    routeKind = activeConn?.takeIf { it.environmentId == envId }?.routeKind ?: ConnectionRouteKind.PEN_RELAY,
                    endpointSummary = localFleet?.endpointSummary.orEmpty(),
                    isActive = envId == activeId,
                    isOnline = true,
                    activeThreadCount = localFleet?.activeThreadCount ?: 0,
                ),
            )
        }
        workspaceFlow.update { it.copy(hosts = summaries) }
        val projects = frames.allNewTaskProjects()
        newTaskCatalogFlow.value = NewTaskCatalog(
            attached = true,
            hasConnections = newTaskEnvs.isNotEmpty(),
            hasLoadedProjects = projects.isNotEmpty(),
            environments = newTaskEnvs,
            projects = projects,
        )
    }

    fun machineRefJson(machineId: String): JSONObject {
        val trimmed = machineId.trim()
        val paired = hostLookup(trimmed)
        val summary = workspaceFlow.value.hosts.firstOrNull { it.id == trimmed || it.name == trimmed }
        // P0-01: MachineRef.nodeId MUST be the host device_id UUID (`environmentId`), NEVER `paired.nodeId`
        // (which is the 26-char base32 Pen QR transport identity).
        val rawNodeId = paired?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary?.id?.trim()?.takeIf { it.isNotEmpty() }
            ?: trimmed
        val safeNodeId = buildString(rawNodeId.length) {
            for (ch in rawNodeId) {
                val ok = ch in 'A'..'Z' || ch in 'a'..'z' || ch in '0'..'9' || ch == '.' || ch == '_' || ch == '-'
                append(if (ok) ch else '-')
            }
        }
            .trimStart('.', '_', '-')
            .ifEmpty { "host" }
            .take(256)
        val rawName = paired?.label?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary?.name?.trim()?.takeIf { it.isNotEmpty() }
            ?: trimmed.ifEmpty { safeNodeId }
        val safeName = buildString(rawName.length) {
            for (ch in rawName) {
                val disallowed = ch.isISOControl() || ch == '\u2028' || ch == '\u2029'
                append(if (disallowed) ' ' else ch)
            }
        }
            .trim()
            .ifEmpty { safeNodeId }
            .take(256)
        return JSONObject().put("nodeId", safeNodeId).put("name", safeName)
    }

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
    ): String? {
        val attached = resolveAttachedSocket(environmentId) ?: return null
        return runCatching {
            val outbound = bridge.subscribeStream(
                scopeId = scopeId,
                environmentId = attached.environmentId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                topic = topic,
                paramsJson = params?.toString(),
                cursor = cursor,
                sendViaPen = true,
            )
            outbound.subscriptionId?.takeIf { it.isNotBlank() }
        }.getOrNull()
    }

    fun subscribeOnHostWithSubId(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String? = null,
    ): String? {
        val attached = resolveAttachedSocket(environmentId) ?: return null
        return runCatching {
            val outbound = bridge.subscribeStream(
                scopeId = scopeId,
                environmentId = attached.environmentId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                topic = topic,
                paramsJson = params?.toString(),
                cursor = cursor,
                sendViaPen = true,
            )
            outbound.subscriptionId?.takeIf { it.isNotBlank() } ?: scopeId
        }.getOrNull()
    }

    fun unsubscribeOnHost(environmentId: String?, subId: String) {
        if (subId.isBlank()) return
        val attached = resolveAttachedSocket(environmentId)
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
    ): CoreValueResult<String> =
        rpc.performCanonicalRpc(explicitEnvironmentId, method, params, clientRequestId, timeoutMs)

    /**
     * Fleet-aware canonical RPC (`S1-01`): resolves direct hub OR fleet-relayed peer via
     * [resolveTransportAndMachine], attaching `machine: { nodeId, name }` automatically when
     * targeting a remote peer through its hub.
     */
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
        return rpc.performCanonicalRpc(transportEnv, method, wireParams, clientRequestId, timeoutMs)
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
        private const val WS_CLOSE_REVOKED: Int = 4401
        private const val MAX_DRAIN_BATCHES_PER_PASS: Int = 64
        const val DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS: Long = 5_000L
        const val MAX_CACHED_THREAD_FLOWS: Int = 16

        private fun isTestDispatcher(dispatcher: CoroutineDispatcher): Boolean =
            dispatcher.javaClass.name.contains("TestDispatcher")
    }
}
