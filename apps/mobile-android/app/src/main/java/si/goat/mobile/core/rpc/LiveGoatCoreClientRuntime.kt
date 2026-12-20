package si.goat.mobile.core.rpc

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
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.fleetMachines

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
        activeEnvironmentIdProvider = { activeEnvironmentId },
    )

    private val rpc = LiveGoatCoreClientRpc(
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
        frames.onCardsCursorUpdated = { envId, cursorJson ->
            rpcCoordinator.updateSubscriptionCursor(envId, "ws:cards:$envId", cursorJson)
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
        rpcCoordinator.onSocketClosed(
            environmentId = environmentId,
            socketId = attached?.socketId.orEmpty(),
            closeCode = 1000,
        )
        rpcCoordinator.clearEnvironmentSubscriptions(environmentId)
        pendingSockets.remove(environmentId)?.let { bridge.closePenSocket(it, 1000, "user_disconnect") }
        attached
    }

    fun clearUserDisconnected(environmentId: String) {
        reconnect.clearUserDisconnected(environmentId)
        rpcCoordinator.clearRevocation(environmentId)
    }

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
        rpcCoordinator.removeScope(subEntry.first, "thread:$scopedId")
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
        val effectiveRelays = MobileWireFfi.resolvePenRelays(host.relays, host.direct, fallbackRelays)
        val effectiveFallbackRelays = if (host.direct.isNotEmpty() && host.relays.isEmpty()) emptyList() else fallbackRelays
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
        rpcCoordinator.onSocketClosed(
            environmentId = envId,
            socketId = socketId.ifBlank { active?.socketId.orEmpty() },
            closeCode = closeCode,
        )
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
        val rpcEpoch = rpcCoordinator.attachSocketOrNull(id, attached.socketId) ?: return
        reportPresence(attached)
        frames.botRoster.connect(id, attached.socketId, hostLookup(id)?.label ?: id)

        // Sync latest cursors before calling Rust RS-6 `replaySubscriptionsForEnvironment`.
        frames.cardsCursorFor(id)?.let { rpcCoordinator.updateSubscriptionCursor(id, "ws:cards:$id", it) }
        for ((scopedKey, _) in threadFlows) {
            frames.threadCursorFor(scopedKey)?.let {
                rpcCoordinator.updateSubscriptionCursor(id, "thread:$scopedKey", it)
            }
        }
        val replayed = rpcCoordinator.replaySubscriptionsForEnvironment(id, attached.socketId, rpcEpoch)
        val replayedScopes = HashSet<String>(replayed.size)
        var cardsSubOk = false
        for (sub in replayed) {
            if (sub.scopeId.isNotBlank()) replayedScopes.add(sub.scopeId)
            // Always dispatch replayed subscriptions through `bridge.subscribeStream` so
            // `NativeClientHandle.rpc()` stays in lockstep with `HostRpcClientHandle` (single
            // subscription registry, live cursors, working `unsubscribeStream` & `ingestRawFrame`).
            val dispatchedSubId = runCatching {
                bridge.subscribeStream(
                    scopeId = sub.scopeId.ifBlank { "${sub.topic}:$id" },
                    environmentId = id,
                    socketId = attached.socketId,
                    attachmentEpoch = attached.attachmentEpoch,
                    topic = sub.topic,
                    paramsJson = sub.paramsJson,
                    cursor = sub.cursor,
                    sendViaPen = true,
                ).subscriptionId?.takeIf { it.isNotBlank() } ?: sub.subscriptionId ?: sub.scopeId
            }.getOrNull()
            if (dispatchedSubId != null) {
                if (sub.scopeId.isNotBlank()) {
                    rpcCoordinator.bindSubscriptionId(id, sub.scopeId, dispatchedSubId)
                }
                if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS) cardsSubOk = true
                if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && sub.scopeId.startsWith("thread:")) {
                    val scopedId = sub.scopeId.removePrefix("thread:")
                    subscribedThreads.add(scopedId)
                    threadSubIdsByScopedId[scopedId] = id to dispatchedSubId
                }
            }
        }
        // Register initial host topics on first connect (or backfill any missing topic after partial replay).
        if ("ws:cards:$id" !in replayedScopes) {
            cardsSubOk = subscribeOnHost(
                scopeId = "ws:cards:$id",
                environmentId = id,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
                params = JSONObject().put("includeRemote", true),
                cursor = frames.cardsCursorFor(id),
            ) || cardsSubOk
        }
        for ((prefix, topic) in INITIAL_HOST_TOPICS) {
            val scopeId = "$prefix:$id"
            if (scopeId !in replayedScopes) {
                subscribeOnHost(scopeId, id, topic, null)
            }
        }
        activeThreadIdsByEnv[id]?.takeIf { it.isNotBlank() }?.let { activeRawTid ->
            ensureThreadSubscribed(HostScopedThreadId(id, activeRawTid))
        }

        if (!cardsSubOk) {
            frames.botRoster.fail(id, attached.socketId)
        } else {
            scope.launch {
                kotlinx.coroutines.delay(45_000)
                frames.botRoster.fail(id, attached.socketId)
            }
        }
        val outboxGen = monotonicOutboxGeneration(id, attached.attachmentEpoch)
        scope.launch {
            outboxSync.refreshInboxItems()
            bridge.onOutboxSocketReconnected(id, outboxGen, clockMs())
            outboxSync.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
        }
    }

    private fun monotonicOutboxGeneration(environmentId: String, attachmentEpoch: Long): Long {
        val current = maxOf(attachmentEpoch, latestEpochByEnv[environmentId] ?: 0L, 1L)
        latestEpochByEnv[environmentId] = current
        return current
    }

    private fun handleVisibleThreadDelta(change: NativeClientChange) {
        if (!MobileWireFfi.isAssistantMarkdownStream(change.streamKind)) return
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
            if (assembled.isNotBlank() && !MobileWireFfi.isNoReplySuppressed(assembled)) {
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
        workspaceFlow.update { current ->
            if (current.hosts == summaries) current else current.copy(hosts = summaries)
        }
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
        val allPaired = allHostsProvider()
        val paired = hostLookup(trimmed)
            ?: allPaired.firstOrNull { it.nodeId == trimmed }
        val summary = workspaceFlow.value.hosts.firstOrNull { it.id == trimmed || it.name == trimmed }
        // P0-01: MachineRef.nodeId MUST be the host device_id UUID (`environmentId`), NEVER `paired.nodeId`
        // (which is the 26-char base32 Pen QR transport identity). Delegate first to RS-9 `wire_resolve_machine_ref`.
        val candidateNodeId = paired?.environmentId?.trim()?.takeIf { it.isNotEmpty() }
            ?: summary?.id?.trim()?.takeIf { it.isNotEmpty() }
            ?: trimmed
        val rawNodeId = if (MobileWireFfi.isValidPenNodeId(candidateNodeId)) {
            allPaired.firstOrNull { it.nodeId == candidateNodeId }?.environmentId?.trim().orEmpty()
        } else {
            candidateNodeId
        }
        val ffiHosts = allPaired.map {
            MobileWireFfi.PairedHost(it.environmentId, it.nodeId, it.label)
        }
        MobileWireFfi.resolveMachineRef(rawNodeId, ffiHosts)?.let { resolved ->
            val resolvedName = paired?.label?.trim()?.takeIf { it.isNotEmpty() }
                ?: summary?.name?.trim()?.takeIf { it.isNotEmpty() }
                ?: resolved.name
            return JSONObject()
                .put("nodeId", resolved.nodeId)
                .put("name", sanitizeMachineDisplayName(resolvedName, resolved.nodeId))
        }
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
        return JSONObject().put("nodeId", safeNodeId).put("name", sanitizeMachineDisplayName(rawName, safeNodeId))
    }

    private fun sanitizeMachineDisplayName(raw: String, fallback: String): String =
        buildString(raw.length) {
            for (ch in raw) {
                val disallowed = ch.isISOControl() || ch == '\u2028' || ch == '\u2029'
                append(if (disallowed) ' ' else ch)
            }
        }
            .trim()
            .ifEmpty { fallback }
            .take(256)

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
        val paramsStr = params?.toString()
        val registered = rpcCoordinator.registerSubscription(
            scopeId = scopeId,
            environmentId = attached.environmentId,
            socketId = attached.socketId,
            topic = topic,
            paramsJson = paramsStr,
            cursor = cursor,
        )
        return runCatching {
            val outbound = bridge.subscribeStream(
                scopeId = scopeId,
                environmentId = attached.environmentId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                topic = topic,
                paramsJson = paramsStr,
                cursor = cursor,
                sendViaPen = true,
            )
            val assigned = outbound.subscriptionId?.takeIf { it.isNotBlank() } ?: registered?.subscriptionId
            if (!assigned.isNullOrBlank()) {
                rpcCoordinator.bindSubscriptionId(attached.environmentId, scopeId, assigned)
            }
            assigned
        }.getOrNull()
    }

    fun subscribeOnHostWithSubId(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
        cursor: String? = null,
    ): String? = subscribeOnHostWithId(scopeId, environmentId, topic, params, cursor)
        ?: if (resolveAttachedSocket(environmentId) != null) scopeId else null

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
            return CoreValueResult.Failure(
                message = "Host revoked this device. Pair again.",
                errorCode = "revoked",
                isUnavailable = true,
            )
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
            if (quotaEnv != null && quotaToken != null) {
                rpcCoordinator.releasePendingQuota(quotaEnv, quotaToken)
            }
        }
    }

    /**
     * Fleet-aware canonical RPC (`S1-01`): resolves direct hub OR fleet-relayed peer via
     * [resolveTransportAndMachine], attaching `machine: { nodeId, name }` automatically when
     * targeting a remote peer through its hub, and enforcing `RS-6` quota & revocation fencing.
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
        private const val WS_CLOSE_REVOKED: Int = 4401
        private const val MAX_DRAIN_BATCHES_PER_PASS: Int = 64
        const val DEFAULT_ZOMBIE_PROBE_TIMEOUT_MS: Long = 5_000L
        const val MAX_CACHED_THREAD_FLOWS: Int = 16

        private val INITIAL_HOST_TOPICS: List<Pair<String, String>> = listOf(
            "ws:projects" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS,
            "ws:providers" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS,
            "ws:usage" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_USAGE,
            "ws:inbox" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_INBOX,
            "ws:fleet" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET,
            "ws:fleet_summary" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET_SUMMARY,
            "ws:settings" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_SETTINGS,
            "ws:status" to LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS,
        )

        private fun isTestDispatcher(dispatcher: CoroutineDispatcher): Boolean =
            dispatcher.javaClass.name.contains("TestDispatcher")
    }
}

/** Replayed or registered host stream subscription emitted by `RS-6` [LiveHostRpcSessionCoordinator]. */
internal data class ReplayedHostSubscription(
    val subscriptionId: String?,
    val scopeId: String,
    val environmentId: String,
    val topic: String,
    val paramsJson: String?,
    val cursor: String?,
    val payloadJson: String?,
    val fromRustFfi: Boolean = false,
)

/**
 * Seam over Rust `HostRpcClientHandle` (`LANE-RS-6`: `maxPendingPerEnv: 128`,
 * `replaySubscriptionsForEnvironment`, `4401` revocation fencing) so JVM unit tests can exercise
 * both Rust-bound and fallback paths without a native `.so`.
 */
internal interface RustRpcFfiAdapter {
    fun configuredMaxPendingPerEnv(): Int
    fun attachSocket(environmentId: String, socketId: String): Long
    fun clearRevocation(environmentId: String): Boolean
    fun onSocketClosed(environmentId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?): Boolean
    fun subscribe(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription?
    fun unsubscribe(subscriptionId: String): String?
    fun removeScope(scopeId: String) = Unit
    fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription>
}

private class UniFFIHostRpcAdapter(
    private val handle: Any,
    private val maxPendingPerEnv: Int,
) : RustRpcFfiAdapter {
    private val pkg = UniFFINativeClientBridge.PKG

    override fun configuredMaxPendingPerEnv(): Int = maxPendingPerEnv

    override fun attachSocket(environmentId: String, socketId: String): Long {
        val outcome = UniFFIReflectionSupport.invokeInstance(handle, "attachSocket", environmentId, socketId)
            ?: error("HostRpcClientHandle.attachSocket returned null")
        return UniFFIReflectionSupport.readLong(outcome, "attachmentEpoch")
    }

    override fun clearRevocation(environmentId: String): Boolean =
        UniFFIReflectionSupport.invokeInstance(handle, "clearRevocation", environmentId) as? Boolean ?: false

    override fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
    ): Boolean {
        val report = UniFFIReflectionSupport.invokeInstance(
            handle,
            "onSocketClosed",
            environmentId,
            socketId,
            attachmentEpoch,
            closeCode?.toUShort(),
        ) ?: return closeCode == 4401
        return UniFFIReflectionSupport.readBoolean(report, "revoked", closeCode == 4401)
    }

    override fun subscribe(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription? {
        val topicClass = UniFFIReflectionSupport.loadClassOrNull("$pkg.FfiStreamTopic") ?: return null
        val ffiTopic = UniFFIReflectionSupport.constructRecord(topicClass, environmentId, topic, cursor)
        val raw = UniFFIReflectionSupport.invokeInstance(
            handle,
            "subscribe",
            scopeId,
            socketId,
            attachmentEpoch,
            ffiTopic,
            paramsJson,
        ) ?: return null
        return ReplayedHostSubscription(
            subscriptionId = UniFFIReflectionSupport.readNullableString(raw, "subscriptionId"),
            scopeId = scopeId,
            environmentId = environmentId,
            topic = topic,
            paramsJson = paramsJson,
            cursor = cursor,
            payloadJson = UniFFIReflectionSupport.readString(raw, "payloadJson"),
            fromRustFfi = true,
        )
    }

    override fun unsubscribe(subscriptionId: String): String? {
        val raw = UniFFIReflectionSupport.invokeInstance(handle, "unsubscribe", subscriptionId) ?: return null
        return UniFFIReflectionSupport.readNullableString(raw, "payloadJson")
    }

    override fun removeScope(scopeId: String) {
        runCatching { UniFFIReflectionSupport.invokeInstance(handle, "removeScope", scopeId) }
    }

    override fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription> {
        val list = UniFFIReflectionSupport.invokeInstance(
            handle,
            "replaySubscriptionsForEnvironment",
            environmentId,
            socketId,
            attachmentEpoch,
        ) as? List<*> ?: return emptyList()
        return list.filterNotNull().map { raw ->
            val payload = UniFFIReflectionSupport.readString(raw, "payloadJson")
            val parsed = runCatching { JSONObject(payload) }.getOrNull()
            val topic = parsed?.optString("type", "").orEmpty()
            val envId = UniFFIReflectionSupport.readString(raw, "environmentId", environmentId)
            val reconstructedScopeId = if (topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && parsed != null) {
                val rawTid = parsed.optString("threadId", "").trim()
                val machineNode = parsed.optJSONObject("machine")?.optString("nodeId", "")?.trim().orEmpty()
                if (rawTid.isNotEmpty()) {
                    "thread:${HostScopedThreadId.format(machineNode.ifEmpty { envId }, rawTid)}"
                } else {
                    ""
                }
            } else {
                ""
            }
            ReplayedHostSubscription(
                subscriptionId = UniFFIReflectionSupport.readNullableString(raw, "subscriptionId"),
                scopeId = reconstructedScopeId,
                environmentId = envId,
                topic = topic,
                paramsJson = null,
                cursor = null,
                payloadJson = payload,
                fromRustFfi = true,
            )
        }
    }

    companion object {
        fun tryCreate(maxPendingPerEnv: Int): UniFFIHostRpcAdapter? {
            if (!UniFFINativeClientBridge.isAvailable()) return null
            val pkg = UniFFINativeClientBridge.PKG
            val topLevel = UniFFIReflectionSupport.loadClassOrNull("$pkg.Goat_client_coreKt") ?: return null
            val handleClass = UniFFIReflectionSupport.loadClassOrNull("$pkg.HostRpcClientHandle") ?: return null
            return runCatching {
                val defaults = UniFFIReflectionSupport.invokeStatic(topLevel, "defaultRpcSessionConfig")
                val handle = if (defaults != null) {
                    val configured = configureMaxPendingPerEnv(defaults, maxPendingPerEnv)
                    val companion = handleClass.getDeclaredField("Companion").get(null)
                    companion?.let { UniFFIReflectionSupport.invokeInstance(it, "withConfig", configured) }
                        ?: UniFFIReflectionSupport.constructRecord(handleClass)
                } else {
                    UniFFIReflectionSupport.constructRecord(handleClass)
                }
                UniFFIHostRpcAdapter(handle, maxPendingPerEnv)
            }.getOrNull()
        }

        private fun configureMaxPendingPerEnv(defaults: Any, maxPendingPerEnv: Int): Any {
            if (UniFFIReflectionSupport.writeProperty(defaults, "maxPendingPerEnv", maxPendingPerEnv.toUInt())) {
                return defaults
            }
            return runCatching {
                UniFFIReflectionSupport.constructRecord(
                    defaults.javaClass,
                    UniFFIReflectionSupport.readProperty(defaults, "wireProtocol"),
                    UniFFIReflectionSupport.readLong(defaults, "maxFrameBytes"),
                    UniFFIReflectionSupport.readInt(defaults, "maxPendingRequests"),
                    maxPendingPerEnv,
                    UniFFIReflectionSupport.readInt(defaults, "maxActiveSubscriptions"),
                    UniFFIReflectionSupport.readLong(defaults, "defaultTimeoutMs"),
                    UniFFIReflectionSupport.readLong(defaults, "maxTimeoutMs"),
                )
            }.getOrDefault(defaults)
        }
    }
}

/**
 * Thread-safe `RS-6` Host RPC coordinator enforcing fair per-environment pending RPC quota
 * (`maxPendingPerEnv = 128`), `4401` revocation latching, epoch-fenced socket attachment, and
 * reconnect subscription replay via Rust `HostRpcClientHandle::replay_subscriptions_for_environment`.
 */
internal class LiveHostRpcSessionCoordinator(
    val maxPendingPerEnv: Int = DEFAULT_MAX_PENDING_PER_ENV,
    ffiAdapter: RustRpcFfiAdapter? = UniFFIHostRpcAdapter.tryCreate(maxPendingPerEnv.coerceAtLeast(1)),
) {
    private data class DesiredSubscription(
        val scopeId: String,
        val environmentId: String,
        val topic: String,
        val paramsJson: String?,
        var cursor: String?,
        var ffiSubscriptionId: String? = null,
        var bridgeSubscriptionId: String? = null,
    )

    private val lock = Any()
    private val effectiveMaxPending = maxPendingPerEnv.coerceAtLeast(1)
    private val ffi: RustRpcFfiAdapter? = ffiAdapter
    private val epochByEnv = HashMap<String, Long>()
    private val socketByEnv = HashMap<String, String>()
    private val revokedEnvs = HashSet<String>()
    private val pendingQuotaByEnv = HashMap<String, MutableSet<String>>()
    private val desiredByEnv = HashMap<String, LinkedHashMap<String, DesiredSubscription>>()
    private var quotaSeq = 0L

    fun isRevoked(environmentId: String): Boolean = synchronized(lock) {
        environmentId in revokedEnvs
    }

    fun clearRevocation(environmentId: String): Boolean = synchronized(lock) {
        val clearedLocal = revokedEnvs.remove(environmentId)
        val clearedRust = runCatching { ffi?.clearRevocation(environmentId) ?: false }.getOrDefault(false)
        clearedLocal || clearedRust
    }

    fun attachSocket(environmentId: String, socketId: String): Long =
        attachSocketOrNull(environmentId, socketId)
            ?: error("Cannot attach revoked or invalid RPC socket for env=$environmentId")

    fun attachSocketOrNull(environmentId: String, socketId: String): Long? = synchronized(lock) {
        if (environmentId.isBlank() || socketId.isBlank()) return@synchronized null
        if (environmentId in revokedEnvs) return@synchronized null
        val previousSocket = socketByEnv[environmentId]
        val localFfi = ffi
        val nextEpoch = if (localFfi != null) {
            runCatching { localFfi.attachSocket(environmentId, socketId) }.getOrNull() ?: return@synchronized null
        } else {
            (epochByEnv[environmentId] ?: 0L) + 1L
        }
        epochByEnv[environmentId] = nextEpoch
        socketByEnv[environmentId] = socketId
        if (previousSocket != socketId) {
            pendingQuotaByEnv.remove(environmentId)
        }
        nextEpoch
    }

    fun onSocketClosed(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long? = null,
        closeCode: Int?,
    ) = synchronized(lock) {
        if (environmentId.isBlank()) return@synchronized
        val activeSocket = socketByEnv[environmentId]
        if (socketId.isNotBlank() && activeSocket != null && activeSocket != socketId) return@synchronized
        val ownEpoch = epochByEnv[environmentId] ?: attachmentEpoch ?: 0L
        socketByEnv.remove(environmentId)
        pendingQuotaByEnv.remove(environmentId)
        val rustRevoked = runCatching {
            ffi?.onSocketClosed(environmentId, socketId, ownEpoch, closeCode) ?: false
        }.getOrDefault(false)
        if (closeCode == WS_CLOSE_REVOKED || rustRevoked) {
            revokedEnvs.add(environmentId)
            desiredByEnv.remove(environmentId)
        }
    }

    fun tryAcquirePendingQuota(environmentId: String): String? = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized null
        val bucket = pendingQuotaByEnv.getOrPut(environmentId) { HashSet() }
        if (bucket.size >= effectiveMaxPending) return@synchronized null
        val token = "q-${++quotaSeq}"
        bucket.add(token)
        token
    }

    fun releasePendingQuota(environmentId: String, token: String) = synchronized(lock) {
        val bucket = pendingQuotaByEnv[environmentId] ?: return@synchronized
        bucket.remove(token)
        if (bucket.isEmpty()) pendingQuotaByEnv.remove(environmentId)
    }

    fun registerSubscription(
        scopeId: String,
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long? = null,
        topic: String,
        paramsJson: String?,
        cursor: String?,
    ): ReplayedHostSubscription? = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized null
        val bucket = desiredByEnv.getOrPut(environmentId) { LinkedHashMap() }
        if (scopeId.startsWith("thread:") && !bucket.containsKey(scopeId)) {
            val threadKeys = bucket.keys.filter { it.startsWith("thread:") }
            if (threadKeys.size >= MAX_RETAINED_THREAD_SUBSCRIPTIONS_PER_ENV) {
                val evictedKey = threadKeys.first()
                val evicted = bucket.remove(evictedKey)
                evicted?.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
                runCatching { ffi?.removeScope(evictedKey) }
            }
        }
        val ownEpoch = epochByEnv[environmentId] ?: attachmentEpoch ?: 1L
        val desired = DesiredSubscription(scopeId, environmentId, topic, paramsJson, cursor)
        val rustSub = runCatching {
            ffi?.subscribe(scopeId, environmentId, socketId, ownEpoch, topic, paramsJson, cursor)
        }.getOrNull()
        desired.ffiSubscriptionId = rustSub?.subscriptionId
        bucket[scopeId] = desired
        rustSub ?: ReplayedHostSubscription(
            subscriptionId = null,
            scopeId = scopeId,
            environmentId = environmentId,
            topic = topic,
            paramsJson = paramsJson,
            cursor = cursor,
            payloadJson = null,
            fromRustFfi = false,
        )
    }

    fun bindSubscriptionId(environmentId: String, scopeId: String, subscriptionId: String) = synchronized(lock) {
        desiredByEnv[environmentId]?.get(scopeId)?.bridgeSubscriptionId = subscriptionId
    }

    fun updateSubscriptionCursor(environmentId: String, scopeId: String, cursor: String) = synchronized(lock) {
        desiredByEnv[environmentId]?.get(scopeId)?.cursor = cursor
    }

    fun unregisterSubscription(environmentId: String, subscriptionId: String) = synchronized(lock) {
        val bucket = desiredByEnv[environmentId]
        val matched = bucket?.values?.firstOrNull {
            it.bridgeSubscriptionId == subscriptionId || it.ffiSubscriptionId == subscriptionId
        }
        if (matched != null) {
            bucket.remove(matched.scopeId)
            matched.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
            runCatching { ffi?.removeScope(matched.scopeId) }
        } else {
            runCatching { ffi?.unsubscribe(subscriptionId) }
        }
    }

    fun removeScope(environmentId: String, scopeId: String) = synchronized(lock) {
        val removed = desiredByEnv[environmentId]?.remove(scopeId)
        removed?.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
        runCatching { ffi?.removeScope(scopeId) }
    }

    fun clearEnvironmentSubscriptions(environmentId: String) {
        synchronized(lock) {
            val removed = desiredByEnv.remove(environmentId)?.values.orEmpty()
            for (sub in removed) {
                sub.ffiSubscriptionId?.let { runCatching { ffi?.unsubscribe(it) } }
                runCatching { ffi?.removeScope(sub.scopeId) }
            }
        }
    }

    fun replaySubscriptionsForEnvironment(
        environmentId: String,
        socketId: String,
        attachmentEpoch: Long,
    ): List<ReplayedHostSubscription> = synchronized(lock) {
        if (environmentId.isBlank() || environmentId in revokedEnvs) return@synchronized emptyList()
        if (socketByEnv[environmentId] != socketId) return@synchronized emptyList()
        val expectedEpoch = epochByEnv[environmentId] ?: return@synchronized emptyList()
        if (attachmentEpoch != expectedEpoch) return@synchronized emptyList()
        val retained = desiredByEnv[environmentId]?.values?.toList().orEmpty()
        if (retained.isEmpty()) return@synchronized emptyList()
        val localFfi = ffi
        if (localFfi != null) {
            val fromRust = runCatching {
                localFfi.replaySubscriptionsForEnvironment(environmentId, socketId, attachmentEpoch)
            }.getOrNull().orEmpty()
            if (fromRust.isNotEmpty()) {
                val claimed = HashSet<Int>(fromRust.size)
                val matchedFrames = ArrayList<ReplayedHostSubscription>(fromRust.size)
                for (frame in fromRust) {
                    val exactScopeIdx = if (frame.scopeId.isNotEmpty()) {
                        retained.indexOfFirst { it.scopeId == frame.scopeId }
                    } else {
                        -1
                    }
                    val matchedIdx = when {
                        exactScopeIdx >= 0 && exactScopeIdx !in claimed -> exactScopeIdx
                        else -> retained.indices.firstOrNull { i ->
                            i !in claimed && retained[i].topic == frame.topic &&
                                (frame.paramsJson == null || retained[i].paramsJson == frame.paramsJson)
                        } ?: retained.indices.firstOrNull { i -> i !in claimed && retained[i].topic == frame.topic }
                            ?: -1
                    }
                    if (matchedIdx < 0) continue
                    claimed.add(matchedIdx)
                    val meta = retained[matchedIdx]
                    if (!frame.subscriptionId.isNullOrBlank()) {
                        meta.ffiSubscriptionId = frame.subscriptionId
                    }
                    // Prefer the latest cursor tracked in `desiredByEnv` over any stale initial cursor.
                    matchedFrames.add(
                        frame.copy(
                            scopeId = frame.scopeId.ifEmpty { meta.scopeId },
                            paramsJson = frame.paramsJson ?: meta.paramsJson,
                            cursor = meta.cursor ?: frame.cursor,
                        ),
                    )
                }
                if (matchedFrames.isNotEmpty()) return@synchronized matchedFrames
            }
        }
        retained.map { sub ->
            ReplayedHostSubscription(
                subscriptionId = sub.bridgeSubscriptionId ?: sub.ffiSubscriptionId,
                scopeId = sub.scopeId,
                environmentId = sub.environmentId,
                topic = sub.topic,
                paramsJson = sub.paramsJson,
                cursor = sub.cursor,
                payloadJson = null,
                fromRustFfi = false,
            )
        }
    }

    companion object {
        const val DEFAULT_MAX_PENDING_PER_ENV: Int = 128
        const val MAX_RETAINED_THREAD_SUBSCRIPTIONS_PER_ENV: Int = 8
        private const val WS_CLOSE_REVOKED: Int = 4401
    }
}
