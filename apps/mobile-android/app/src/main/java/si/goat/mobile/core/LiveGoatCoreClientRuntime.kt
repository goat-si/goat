package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Internal Megazord runtime engine for [LiveGoatCoreClient]:
 * - Single coalesced pull-drain loop (bounded batches + `wakePending` re-arm, zero lost wakes)
 * - Per-environment socket map (`attachedSockets`) + host-isolated `PendingRpc` multiplexer
 * - Bounded `earlyRpcResponses` (max 128) for synchronous/fast-path RPC answers
 * - Hot-shell `shell-store.sqlite` projection + live stream subscriptions (`subscribe_cards`,
 *   `subscribe_inbox`, `subscribe_fleet`, `subscribe_host_status`, `subscribe_thread`)
 * - Send-first Rust `ComposerOutboxHandle` dispatch & reconnect flush.
 */
internal class LiveGoatCoreClientRuntime(
    private val penChannel: PenChannel,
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
    private val reconnectBaseDelayMs: Long = DEFAULT_RECONNECT_BASE_DELAY_MS,
) {
    internal data class AttachedSocket(
        val environmentId: String,
        val socketId: String,
        val attachmentEpoch: Long,
    )

    val scope = CoroutineScope(SupervisorJob() + ioDispatcher)
    private val drainRunning = AtomicBoolean(false)
    private val wakePending = AtomicBoolean(false)
    private val socketGenerationCounter = AtomicLong(1L)

    @Volatile
    var activeEnvironmentId: String? = null

    private val attachedSockets = ConcurrentHashMap<String, AttachedSocket>()
    private val subscribedThreads = ConcurrentHashMap.newKeySet<String>()
    private val latestSeqByThread = ConcurrentHashMap<String, Long>()
    private val userDisconnectedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val lastRefusalReasonByEnv = ConcurrentHashMap<String, String>()
    private val reconnectJobs = ConcurrentHashMap<String, Job>()
    private val reconnectAttempts = ConcurrentHashMap<String, Int>()

    private val rpc = LiveGoatCoreClientRpc(
        bridge = bridge,
        resolveAttachedSocket = ::resolveAttachedSocket,
        clockMs = clockMs,
    )

    val frames = LiveGoatCoreClientFrames(
        workspaceFlow = workspaceFlow,
        threadFlows = threadFlows,
        latestSeqByThread = latestSeqByThread,
        defaultThreadSnapshot = ::defaultThreadSnapshot,
        isConnected = ::isConnected,
        onPhoneHelloConnected = ::handlePhoneHelloConnected,
        clockMs = clockMs,
    )

    init {
        bridge.setInboundFrameListener { envId, socketId, rawJson ->
            frames.handleInboundFrame(envId, socketId, rawJson)
        }
        bridge.setSocketCloseDetailListener { envId, _, _, _, refusalReason ->
            if (!refusalReason.isNullOrBlank()) {
                lastRefusalReasonByEnv[envId] = refusalReason
            }
        }
    }

    fun markUserDisconnected(environmentId: String) {
        userDisconnectedEnvs.add(environmentId)
        reconnectJobs.remove(environmentId)?.cancel()
    }

    fun clearUserDisconnected(environmentId: String) {
        userDisconnectedEnvs.remove(environmentId)
    }

    fun inboxResolutionMeta(itemId: String): InboxResolutionMeta? =
        frames.inboxResolutionMeta(itemId)

    fun threadRequestTarget(requestId: String): Pair<String, String>? =
        frames.threadRequestTarget(requestId)

    fun isConnected(environmentId: String): Boolean = attachedSockets.containsKey(environmentId)

    fun latestSeqForThread(scopedThreadId: String): Long =
        latestSeqByThread[scopedThreadId]?.coerceAtLeast(1L) ?: 1L

    fun ensureThreadSubscribed(scoped: HostScopedThreadId) {
        if (scoped.environmentId.isEmpty() || scoped.threadId.isEmpty()) return
        if (!attachedSockets.containsKey(scoped.environmentId)) return
        if (subscribedThreads.add(scoped.compositeId)) {
            subscribeOnHost(
                scopeId = "thread:${scoped.compositeId}",
                environmentId = scoped.environmentId,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD,
                params = JSONObject().apply { put("threadId", scoped.threadId) },
            )
            scope.launch { loadThreadPage(scoped.compositeId) }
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
        if (!explicitEnvironmentId.isNullOrBlank()) {
            // Strict host isolation: never fall back to another host when explicit env is offline.
            return attachedSockets[explicitEnvironmentId]
        }
        val active = activeEnvironmentId
        if (!active.isNullOrBlank()) return attachedSockets[active]
        return attachedSockets.values.firstOrNull()
    }

    fun removeAttachedSocket(environmentId: String): AttachedSocket? =
        attachedSockets.remove(environmentId)

    fun openManagedSocket(host: PersistedPairedHost, identity: PenPhoneIdentityRecord) {
        val gen = socketGenerationCounter.getAndIncrement()
        val socketId = "pen-${host.environmentId}-$gen"
        val fallbackRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())
        workspaceFlow.update {
            it.copy(
                connectionState = CoreConnectionState.Connecting(host.label),
                activeEnvironmentName = host.label,
            )
        }
        bridge.openManagedSocket(
            environmentId = host.environmentId,
            options = PenOpenSocketRequest(
                socketId = socketId,
                generation = gen,
                nodeId = host.nodeId,
                remoteNoisePubB64 = host.remoteNoisePubB64,
                localNoiseKeyB64 = identity.noiseKeyB64,
                // Leave empty so Rust PenIdentity::from_phone_noise_key derives the matching Ed25519 key.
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
                        for (change in batch.changes) {
                            handleNativeChange(change)
                        }
                        hasMore = batch.hasMore
                        batches += 1
                    }
                    if (hasMore) {
                        wakePending.set(true)
                    }
                }
            } finally {
                drainRunning.set(false)
                if (wakePending.get()) {
                    scheduleDrain()
                }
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
                refreshInboxItems()
            }
            NativeChangeKind.WORKSPACE_INVALIDATED -> {
                paintHotShellFromCache()
                refreshInboxItems()
            }
            NativeChangeKind.OUTBOX_DELIVERED -> {
                if (change.clientRequestId.isNotBlank()) {
                    bridge.ackOutboxDelivered(change.clientRequestId, clockMs())
                    refreshOutboxSnapshots()
                }
            }
            NativeChangeKind.RESYNC_REQUESTED -> {
                if (change.threadId.isNotEmpty()) {
                    val scoped = HostScopedThreadId.format(change.environmentId, change.threadId)
                    scope.launch { loadThreadPage(scoped) }
                }
            }
            NativeChangeKind.RPC_PROGRESS_RECEIVED,
            NativeChangeKind.UNKNOWN,
            -> Unit
        }
    }

    private fun handleSocketStateChanged(change: NativeClientChange) {
        val envId = change.environmentId
        if (change.connected) {
            userDisconnectedEnvs.remove(envId)
            lastRefusalReasonByEnv.remove(envId)
            reconnectAttempts.remove(envId)
            reconnectJobs.remove(envId)?.cancel()
            val attached = AttachedSocket(envId, change.socketId, change.attachmentEpoch)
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
            onHostConnected(attached)
        } else {
            val removed = attachedSockets[envId]?.takeIf {
                it.socketId == change.socketId || it.attachmentEpoch <= change.attachmentEpoch
            }
            if (removed != null) attachedSockets.remove(envId, removed)
            // Clear thread subscription state for this host so reconnect re-subscribes cleanly.
            subscribedThreads.removeAll { key ->
                HostScopedThreadId.parse(key, activeEnvironmentId.orEmpty()).environmentId == envId
            }
            rpc.failPendingRpcsForEnvironment(envId, "Host connection closed (${change.closeCode ?: 1006}).")
            val refusal = lastRefusalReasonByEnv.remove(envId)
            val isUnlisted = change.closeCode == WS_CLOSE_REVOKED &&
                (refusal == null || refusal == "unlisted")
            if (isUnlisted) {
                reconnectJobs.remove(envId)?.cancel()
                val envName = hostLookup(envId)?.label ?: envId
                pairingFlow.value = PairingState.AuthExpired(envName, "Host revoked this device. Pair again.")
                if (activeEnvironmentId == envId) {
                    workspaceFlow.update {
                        it.copy(
                            connectionState = CoreConnectionState.AuthExpired(
                                environmentName = envName,
                                message = "Host revoked this device. Pair again.",
                            ),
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
                scheduleReconnectIfEligible(envId)
            }
            rebuildHostList()
        }
    }

    private fun scheduleReconnectIfEligible(environmentId: String) {
        if (userDisconnectedEnvs.contains(environmentId)) return
        val host = hostLookup(environmentId) ?: return
        val reconnect = reconnectHostCallback ?: return
        val attempt = reconnectAttempts.compute(environmentId) { _, prev -> ((prev ?: 0) + 1).coerceAtMost(6) } ?: 1
        val delayMs = (reconnectBaseDelayMs shl (attempt - 1).coerceAtMost(3)).coerceAtMost(MAX_RECONNECT_DELAY_MS)
        reconnectJobs.remove(environmentId)?.cancel()
        reconnectJobs[environmentId] = scope.launch {
            delay(delayMs)
            if (isConnected(environmentId) || userDisconnectedEnvs.contains(environmentId)) return@launch
            val currentHost = hostLookup(environmentId) ?: return@launch
            GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId attempt=$attempt")
            runCatching { reconnect(currentHost) }
                .onFailure { err -> GoatCoreLog.w("Auto-reconnect failed env=$environmentId", err) }
        }
    }

    fun onHostConnected(attached: AttachedSocket) {
        subscribeOnHost("ws:cards:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS, null)
        subscribeOnHost("ws:projects:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_PROJECTS, null)
        subscribeOnHost("ws:inbox:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_INBOX, null)
        subscribeOnHost("ws:fleet:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_FLEET, null)
        subscribeOnHost("ws:status:${attached.environmentId}", attached.environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS, null)
        // Re-subscribe any already-observed threads belonging to this host after reconnect.
        for (scopedKey in threadFlows.keys) {
            val parsed = HostScopedThreadId.parse(scopedKey, activeEnvironmentId.orEmpty())
            if (parsed.environmentId == attached.environmentId && parsed.threadId.isNotEmpty()) {
                ensureThreadSubscribed(parsed)
            }
        }
        scope.launch {
            refreshBotsForEnvironment(attached.environmentId)
            refreshInboxItems()
            bridge.onOutboxSocketReconnected(attached.environmentId, attached.attachmentEpoch, clockMs())
            dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
        }
    }

    private fun handleVisibleThreadDelta(change: NativeClientChange) {
        val scopedId = HostScopedThreadId.format(change.environmentId, change.threadId)
        val deltaFlow = streamingDeltaFlows.getOrPut(scopedId) { MutableStateFlow("") }
        if (change.isFinal) {
            val assembled = runCatching { bridge.activeMarkdownText() }.getOrNull()
                ?: (deltaFlow.value + change.text)
            deltaFlow.value = ""
            if (assembled.isNotBlank()) {
                val flow = threadFlows.getOrPut(scopedId) { MutableStateFlow(defaultThreadSnapshot(scopedId)) }
                flow.update { current ->
                    val base = current ?: defaultThreadSnapshot(scopedId)
                    val itemId = change.itemId.ifBlank { "stream-${change.revision}" }
                    val existingIdx = base.items.indexOfLast { it.id == itemId }
                    val updatedItem = ThreadFeedItem(
                        id = itemId,
                        kind = ThreadMessageKind.ASSISTANT,
                        authorLabel = base.modelLabel,
                        body = assembled,
                        timestampLabel = "now",
                        isStreaming = false,
                    )
                    val nextItems = if (existingIdx >= 0) {
                        base.items.toMutableList().apply { set(existingIdx, updatedItem) }
                    } else {
                        base.items + updatedItem
                    }
                    base.copy(isStreaming = false, items = nextItems)
                }
            }
        } else {
            deltaFlow.update { it + change.text }
            threadFlows[scopedId]?.update { current -> current?.copy(isStreaming = true) }
        }
    }

    fun paintHotShellFromCache() {
        val cards = bridge.queryShellCards(environmentId = null, limit = 100)
        if (cards.isNotEmpty()) {
            val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
            val projected = LiveGoatCoreClientProjections.projectShellCards(cards, hostsMap, clockMs())
            workspaceFlow.update { current ->
                current.copy(
                    threads = projected,
                    cacheSummary = current.cacheSummary.copy(
                        cachedThreadsCount = projected.size,
                        durableMetadataPreserved = true,
                    ),
                )
            }
        }
        refreshInboxItems()
    }

    private fun handlePhoneHelloConnected(environmentId: String, socketId: String) {
        if (attachedSockets.containsKey(environmentId) || socketId.isBlank()) return
        val attached = AttachedSocket(environmentId, socketId, 1L)
        attachedSockets[environmentId] = attached
        if (activeEnvironmentId == null) activeEnvironmentId = environmentId
        val host = hostLookup(environmentId)
        val envName = host?.label ?: environmentId
        val routeKind = host?.routeKind ?: ConnectionRouteKind.PEN_RELAY
        if (activeEnvironmentId == environmentId) {
            workspaceFlow.update {
                it.copy(
                    connectionState = CoreConnectionState.Connected(environmentId, envName, routeKind.label, routeKind),
                    activeEnvironmentName = envName,
                    isOffline = false,
                )
            }
        }
        rebuildHostList()
        onHostConnected(attached)
    }

    fun refreshInboxItems() {
        if (frames.hasAuthoritativeInbox()) return
        val activity = bridge.listActivityItems(clockMs())
        if (activity.isEmpty()) return
        val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
        val projected = LiveGoatCoreClientProjections.projectActivityItems(activity, hostsMap, clockMs())
        val needsYou = projected.count { it.requiresAction }
        workspaceFlow.update { current ->
            current.copy(
                inboxItems = projected,
                needsYouCount = maxOf(current.needsYouCount, needsYou),
            )
        }
    }

    fun rebuildHostList() {
        val activeId = activeEnvironmentId
        val summaries = allHostsProvider().map { host ->
            val online = attachedSockets.containsKey(host.environmentId)
            HostConnectionSummary(
                id = host.environmentId,
                name = host.label,
                routeKind = if (online) host.routeKind else ConnectionRouteKind.OFFLINE,
                endpointSummary = host.direct.firstOrNull() ?: host.relays.firstOrNull().orEmpty(),
                isActive = host.environmentId == activeId,
                isOnline = online,
            )
        }
        workspaceFlow.update { it.copy(hosts = summaries) }
    }

    fun subscribeOnHost(
        scopeId: String,
        environmentId: String?,
        topic: String,
        params: JSONObject?,
    ): Boolean {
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

    suspend fun performCanonicalRpc(
        explicitEnvironmentId: String?,
        method: String,
        params: JSONObject,
        clientRequestId: String?,
        timeoutMs: Long = LiveGoatCoreClientRpc.DEFAULT_RPC_TIMEOUT_MS,
    ): CoreValueResult<String> =
        rpc.performCanonicalRpc(explicitEnvironmentId, method, params, clientRequestId, timeoutMs)

    suspend fun loadThreadPage(scopedThreadId: String) {
        val scoped = resolveScopedThreadId(scopedThreadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("before", MAX_SAFE_WIRE_INTEGER)
            put("limit", 50)
        }
        val res = performCanonicalRpc(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)
        if (res is CoreValueResult.Success) {
            val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
            for (item in page.items) {
                item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
                item.ask?.askId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
            }
            if (page.maxSeq > 0L) {
                latestSeqByThread[scoped.compositeId] = page.maxSeq
            }
            val outbox = LiveGoatCoreClientProjections.projectOutboxItems(
                bridge.listOutboxEntries(scoped.environmentId.ifBlank { null }),
                scoped.environmentId,
                scoped.threadId,
            )
            threadFlows.getOrPut(scoped.compositeId) {
                MutableStateFlow(defaultThreadSnapshot(scoped.compositeId))
            }.update { current ->
                (current ?: defaultThreadSnapshot(scoped.compositeId)).copy(
                    items = page.items,
                    outbox = outbox,
                    isOffline = !attachedSockets.containsKey(scoped.environmentId),
                )
            }
        }
    }

    suspend fun dispatchReadyOutbox(
        attached: AttachedSocket,
        targetClientRequestId: String?,
        targetEntryId: String?,
    ): CoreActionResult {
        val ready = bridge.takeReadyOutboxEntries(attached.environmentId, attached.attachmentEpoch, clockMs(), 32)
        var targetOutcome: CoreActionResult = CoreActionResult.Accepted
        for (entry in ready) {
            val parsed = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: JSONObject()
            val method = parsed.optString("rpcMethod", LiveGoatCoreClient.METHOD_SEND_INPUT)
            val params = parsed.optJSONObject("params") ?: parsed
            when (val res = performCanonicalRpc(attached.environmentId, method, params, entry.clientRequestId)) {
                is CoreValueResult.Success -> bridge.ackOutboxDelivered(entry.clientRequestId, clockMs())
                is CoreValueResult.Failure -> {
                    bridge.recordOutboxFailure(
                        clientRequestId = entry.clientRequestId,
                        socketGeneration = attached.attachmentEpoch,
                        error = res.message,
                        permanent = !res.isUnavailable,
                        nowMs = clockMs(),
                    )
                    if (entry.clientRequestId == targetClientRequestId || entry.entryId == targetEntryId) {
                        targetOutcome = if (res.isUnavailable) {
                            CoreActionResult.QueuedOffline(entry.entryId, "Delivery deferred; retrying when host responds.")
                        } else {
                            CoreActionResult.Rejected(res.message)
                        }
                    }
                }
            }
        }
        refreshOutboxSnapshots()
        return targetOutcome
    }

    fun refreshOutboxSnapshots() {
        val entries = bridge.listOutboxEntries(null)
        for ((scopedId, flow) in threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedId, activeEnvironmentId.orEmpty())
            val items = LiveGoatCoreClientProjections.projectOutboxItems(entries, parsed.environmentId, parsed.threadId)
            flow.update { current -> current?.copy(outbox = items) }
        }
    }

    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId =
        HostScopedThreadId.parse(rawThreadId, activeEnvironmentId.orEmpty())

    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot {
        val summary = workspaceFlow.value.threads.firstOrNull { it.id == scopedThreadId }
        return ThreadDetailSnapshot(
            threadId = scopedThreadId,
            title = summary?.title ?: "Thread",
            environmentName = summary?.environmentName ?: workspaceFlow.value.activeEnvironmentName ?: "Host",
            modelLabel = "Auto",
            isStreaming = false,
            items = emptyList(),
            isOffline = workspaceFlow.value.isOffline,
        )
    }

    private suspend fun refreshBotsForEnvironment(environmentId: String) {
        val envName = hostLookup(environmentId)?.label ?: environmentId
        val res = performCanonicalRpc(environmentId, LiveGoatCoreClient.METHOD_LIST_BOTS, JSONObject(), UUID.randomUUID().toString())
        if (res is CoreValueResult.Success) {
            val bots = LiveGoatCoreClientProjections.parseBotsList(res.value, envName)
            workspaceFlow.update { it.copy(bots = bots) }
        }
    }

    companion object {
        private const val WS_CLOSE_REVOKED: Int = 4401
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
        private const val MAX_DRAIN_BATCHES_PER_PASS: Int = 64
        private const val DEFAULT_RECONNECT_BASE_DELAY_MS: Long = 2_000L
        private const val MAX_RECONNECT_DELAY_MS: Long = 15_000L
    }
}
