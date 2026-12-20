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
    ioDispatcher: CoroutineDispatcher,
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

    @Volatile
    var activeEnvironmentId: String? = null

    private val attachedSockets = ConcurrentHashMap<String, AttachedSocket>()
    private val dialLocks = ConcurrentHashMap<String, Any>()
    private val managedHosts = ConcurrentHashMap.newKeySet<String>()
    private fun dialLock(id: String) = dialLocks.computeIfAbsent(id) { Any() }
    private val pendingSockets = ConcurrentHashMap<String, String>()
    private val latestEpochByEnv = ConcurrentHashMap<String, Long>()
    private val connectedSocketIdsByEnv = ConcurrentHashMap<String, String>()
    private val subscribedThreads = ConcurrentHashMap.newKeySet<String>()
    private val latestSeqByThread = ConcurrentHashMap<String, Long>()
    private val lastRefusalReasonByEnv = ConcurrentHashMap<String, String>()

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
        clockMs = clockMs,
    )

    private val outboxSync = LiveGoatCoreClientOutboxSync(
        bridge = bridge,
        workspaceFlow = workspaceFlow,
        threadFlows = threadFlows,
        streamingDeltaFlows = streamingDeltaFlows,
        latestSeqByThread = latestSeqByThread,
        frames = frames,
        isConnected = ::isConnected,
        resolveRouteTarget = ::resolveRouteTarget,
        activeEnvironmentIdProvider = { activeEnvironmentId },
        monotonicOutboxGeneration = ::monotonicOutboxGeneration,
        performCanonicalRpc = { envId, method, params, cid -> performCanonicalRpc(envId, method, params, cid) },
        clockMs = clockMs,
    )

    init {
        bridge.setInboundFrameListener { envId, socketId, rawJson ->
            if (isCurrentOrPendingSocket(envId, socketId)) {
                frames.handleInboundFrame(envId, socketId, rawJson)
                onAlertFrame?.invoke(envId, rawJson)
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

    fun latestSeqForThread(scopedThreadId: String): Long =
        latestSeqByThread[scopedThreadId]?.coerceAtLeast(1L) ?: 1L

    fun ensureThreadSubscribed(scoped: HostScopedThreadId) {
        if (scoped.environmentId.isEmpty() || scoped.threadId.isEmpty()) return
        val route = resolveRouteTarget(scoped.environmentId) ?: return
        if (!attachedSockets.containsKey(route.transportEnvironmentId)) return
        if (subscribedThreads.add(scoped.compositeId)) {
            val params = JSONObject().apply {
                put("threadId", scoped.threadId)
                route.remoteMachine?.let { (nodeId, name) ->
                    put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                }
            }
            subscribeOnHost(
                scopeId = "thread:${scoped.compositeId}",
                environmentId = route.transportEnvironmentId,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD,
                params = params,
            )
            scope.launch { outboxSync.loadThreadPage(scoped.compositeId) }
        }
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
                    relays = host.relays.ifEmpty { fallbackRelays },
                    fallbackRelays = fallbackRelays,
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
        for ((scopedKey, flow) in threadFlows) {
            if (belongsToHub(scopedKey)) {
                streamingDeltaFlows[scopedKey]?.value = ""
                flow.update { current -> current?.copy(isStreaming = false, isOffline = true) }
            }
        }
        rpc.failPendingRpcsForEnvironment(envId, "Host connection closed (${closeCode ?: 1006}).")
        frames.fleetState.markHubDisconnected(envId)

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

    fun reportVisibility(value: Boolean) {
        visible = value
        attachedSockets.values.forEach(::reportPresence)
    }

    @Synchronized private fun reportPresence(attached: AttachedSocket) {
        if (onAlertFrame == null || attachedSockets[attached.environmentId] != attached) return
        val frame = JSONObject().put("type", "set_client_presence")
            .put("seq", presenceSequence.incrementAndGet()).put("deviceKind", "mobile")
            .put("focused", visible).put("visible", visible)
            .put("activeThreadIds", org.json.JSONArray()).put("voiceActive", false)
            .put("bannersDeliverable", true)
        runCatching { bridge.sendRawTextFrame(attached.socketId, frame.toString()) }
            .onFailure { GoatCoreLog.w("Could not send phone presence") }
    }

    fun onHostConnected(attached: AttachedSocket) {
        val id = attached.environmentId
        reportPresence(attached)
        frames.botRoster.connect(id, attached.socketId, hostLookup(id)?.label ?: id)
        if (!subscribeOnHost("ws:cards:$id", id, LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS, null)) {
            frames.botRoster.fail(id, attached.socketId)
        } else scope.launch {
            kotlinx.coroutines.delay(45_000)
            frames.botRoster.fail(id, attached.socketId)
        }
        subscribeOnHost("ws:projects:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS, null)
        subscribeOnHost("ws:providers:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROVIDERS, null)
        subscribeOnHost("ws:usage:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_USAGE, null)
        subscribeOnHost("ws:inbox:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_INBOX, null)
        subscribeOnHost("ws:fleet:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET, null)
        subscribeOnHost("ws:status:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS, null)
        for (scopedKey in threadFlows.keys) {
            val parsed = HostScopedThreadId.parse(scopedKey, activeEnvironmentId.orEmpty())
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
        val scopedId = HostScopedThreadId.format(change.environmentId, change.threadId)
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        if (change.isFinal) {
            val assembled = runCatching { bridge.activeMarkdownText() }.getOrNull()?.takeIf { it.isNotBlank() }
                ?: (deltaFlow.value + change.text)
            deltaFlow.value = ""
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
                threadFlows[scopedId]?.update { current -> current?.copy(isStreaming = false) }
            }
        } else if (change.text.isNotEmpty()) {
            deltaFlow.update { it + change.text }
            threadFlows[scopedId]?.update { current -> current?.copy(isStreaming = true) }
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
        val rawNodeId = paired?.nodeId?.trim()?.takeIf { it.isNotEmpty() }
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

    fun subscribeOnHost(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): Boolean {
        val attached = resolveAttachedSocket(environmentId) ?: return false
        return runCatching {
            bridge.subscribeStream(
                scopeId = scopeId,
                environmentId = attached.environmentId,
                socketId = attached.socketId,
                attachmentEpoch = attached.attachmentEpoch,
                topic = topic,
                paramsJson = params?.toString(),
                cursor = null,
                sendViaPen = true,
            )
            true
        }.getOrDefault(false)
    }

    fun unsubscribeOnHost(environmentId: String?, subId: String) {
        if (subId.isBlank()) return
        sendFireAndForgetFrame(environmentId, JSONObject().put("type", "unsubscribe").put("subId", subId))
    }

    suspend fun performCanonicalRpc(
        explicitEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> =
        rpc.performCanonicalRpc(explicitEnvironmentId, method, params, clientRequestId, timeoutMs)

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
    }
}
