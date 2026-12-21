package si.goat.mobile.core.rpc

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RpcScopeIdCompactor
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost
import java.util.WeakHashMap

/**
 * Cohesive Pen socket open, attachment, terminal-close cleanup, revocation / `4430` over-cap /
 * circuit-breaker / quiet-keepalive / 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2` slot eviction, and
 * post-connect subscription replay / outbox drain lifecycle backing [LiveGoatCoreClientRuntime].
 */
internal object LiveGoatCoreClientRuntimeSocketLifecycle {
    private const val WS_CLOSE_REVOKED: Int = 4401
    private const val WS_CLOSE_OVER_CAP: Int = LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP
    private const val KEEPALIVE_TIMEOUT_REASON: String = "keepalive_timeout"
    private const val KEEPALIVE_SEND_FAILED_REASON: String = "keepalive_send_failed"

    private val remoteCardsOwnerLock = Any()
    private val remoteCardsOwnerByRuntime = WeakHashMap<LiveGoatCoreClientRuntime, String>()
    private val pendingHubHandoffByRuntime = WeakHashMap<LiveGoatCoreClientRuntime, String>()
    private val explicitDemandLock = Any()
    private val explicitDemandByRuntime = WeakHashMap<LiveGoatCoreClientRuntime, MutableSet<String>>()

    internal fun markExplicitDemand(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        val clean = environmentId.trim()
        if (clean.isEmpty()) return
        synchronized(explicitDemandLock) {
            explicitDemandByRuntime.getOrPut(rt) { HashSet() }.add(clean)
        }
    }

    internal fun consumeExplicitDemand(rt: LiveGoatCoreClientRuntime, environmentId: String): Boolean {
        val clean = environmentId.trim()
        if (clean.isEmpty()) return false
        return synchronized(explicitDemandLock) {
            explicitDemandByRuntime[rt]?.remove(clean) == true
        }
    }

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

    fun openSerially(
        rt: LiveGoatCoreClientRuntime,
        host: PersistedPairedHost,
        identity: PenPhoneIdentityRecord,
    ) {
        if (!host.isEnabled) {
            return
        }
        rt.reconnect.bindClock(rt.clockMs)
        val nowMs = rt.clockMs()
        val explicitDemand = consumeExplicitDemand(rt, host.environmentId) || rt.activeEnvironmentId == host.environmentId
        val decision = rt.reconnect.reserveSlotForDial(
            environmentId = host.environmentId,
            isExplicitDemand = explicitDemand,
            nowMs = nowMs,
        )
        if (!decision.permitted) {
            return
        }
        for (evictedEnvId in decision.evictedEnvironmentIds) {
            evictManagedSocket(rt, evictedEnvId, "evicted_direct_slot")
        }

        rt.reconnect.cancelPendingTimer(host.environmentId)
        val gen = rt.socketGenerationCounter.getAndIncrement()
        val socketId = "pen-${host.environmentId}-$gen"
        rt.managedHosts.add(host.environmentId)
        val previousPending = rt.pendingSockets.put(host.environmentId, socketId)
        if (previousPending != null && previousPending != socketId) {
            rt.bridge.closePenSocket(previousPending, 1000, "superseded_pending")
        }
        val fallbackRelays = try {
            rt.bridge.compiledRelays()
        } catch (cancelled: CancellationException) {
            rt.pendingSockets.remove(host.environmentId, socketId)
            throw cancelled
        } catch (_: Exception) {
            rt.penChannel.compiledDefaultRelays()
        }
        val active = rt.activeEnvironmentId
        if (active == null || active == host.environmentId) {
            rt.workspaceFlow.update {
                it.copy(connectionState = CoreConnectionState.Connecting(host.label), activeEnvironmentName = host.label)
            }
        }
        val effectiveRelays = MobileWireFfi.resolvePenRelays(host.relays, host.direct, fallbackRelays)
        val effectiveFallbackRelays = if (host.direct.isNotEmpty() && host.relays.isEmpty()) emptyList() else fallbackRelays
        try {
            rt.bridge.openManagedSocket(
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
                nowMs = nowMs,
            )
            if (!rt.isCurrentOrPendingSocket(host.environmentId, socketId)) {
                rt.bridge.closePenSocket(socketId, 1000, "superseded_pending")
            }
        } catch (error: Throwable) {
            if (!rt.pendingSockets.remove(host.environmentId, socketId)) throw error
            if (error is CancellationException) throw error
            if (rt.activeEnvironmentId == host.environmentId) {
                rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
            }
            rt.rebuildHostList()
            rt.reconnect.scheduleBackoffIfEligible(host.environmentId, nowMs = rt.clockMs())
            throw error
        }
    }

    fun attachCurrent(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        socketId: String,
        incomingEpoch: Long,
    ) {
        if (envId.isBlank() || socketId.isBlank()) return
        if (rt.managedHosts.contains(envId) && rt.pendingSockets[envId] != socketId &&
            rt.attachedSockets[envId]?.socketId != socketId) return
        rt.reconnect.bindClock(rt.clockMs)
        val nowMs = rt.clockMs()
        val existing = rt.attachedSockets[envId]
        val prevEpoch = rt.latestEpochByEnv[envId] ?: 0L
        val bridgeEpoch = rt.bridge.recordedAttachmentEpoch(envId, socketId) ?: 0L
        val resolvedEpoch = when {
            existing != null && existing.socketId == socketId -> maxOf(incomingEpoch, bridgeEpoch, existing.attachmentEpoch, prevEpoch, 1L)
            else -> maxOf(incomingEpoch, bridgeEpoch, prevEpoch + 1L, 1L)
        }
        rt.latestEpochByEnv[envId] = resolvedEpoch
        rt.pendingSockets.remove(envId, socketId)
        rt.lastRefusalReasonByEnv.remove(envId)
        rt.reconnect.onConnected(envId, nowMs, managedByDial = rt.managedHosts.contains(envId))

        val attached = LiveGoatCoreClientRuntime.AttachedSocket(envId, socketId, resolvedEpoch)
        rt.attachedSockets[envId] = attached
        rt.lastInboundFrameMsByEnv[envId] = nowMs
        if (rt.activeEnvironmentId == null) rt.activeEnvironmentId = envId
        val host = rt.hostLookup(envId)
        val envName = host?.label ?: envId
        val routeKind = host?.routeKind ?: ConnectionRouteKind.PEN_RELAY
        if (rt.activeEnvironmentId == envId) {
            rt.workspaceFlow.update {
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
        rt.rebuildHostList()
        if (rt.connectedSocketIdsByEnv.put(envId, socketId) != socketId) {
            onHostConnected(rt, attached)
            startQuietKeepalive(rt, attached)
        }
    }

    private fun startQuietKeepalive(
        rt: LiveGoatCoreClientRuntime,
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
    ) {
        val envId = attached.environmentId
        val host = rt.hostLookup(envId)
        val isDirectLan = host?.routeKind == ConnectionRouteKind.DIRECT_LAN ||
            host?.routeKind == ConnectionRouteKind.TAILSCALE
        rt.reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                environmentId = envId,
                isDirectLan = isDirectLan,
                isSameSocketConnected = { rt.attachedSockets[envId] == attached },
                lastInboundMsProvider = { rt.lastInboundFrameMsByEnv[envId] ?: 0L },
                onSendKeepalivePing = {
                    val probeSeq = rt.zombieProbeCounter.getAndIncrement()
                    val probeSubId = "keepalive-$envId-$probeSeq"
                    val pingFrame = JSONObject()
                        .put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS)
                        .put("subId", probeSubId)
                    if (rt.sendFireAndForgetFrame(envId, pingFrame)) probeSubId else null
                },
                onPongReceived = { probeSubId ->
                    rt.unsubscribeOnHost(envId, probeSubId)
                },
                onKeepaliveTimeout = {
                    synchronized(rt.dialLock(envId)) {
                        if (rt.attachedSockets[envId] != attached) return@synchronized
                        GoatCoreLog.w("Quiet keepalive pong timeout env=$envId socket=${attached.socketId}; recycling")
                        runCatching { rt.bridge.closePenSocket(attached.socketId, 1006, KEEPALIVE_TIMEOUT_REASON) }
                        handleTerminalSocketClose(
                            rt = rt,
                            envId = envId,
                            socketId = attached.socketId,
                            attachmentEpoch = attached.attachmentEpoch,
                            closeCode = 1006,
                            explicitRefusalReason = KEEPALIVE_TIMEOUT_REASON,
                        )
                    }
                },
                onKeepaliveSendFailed = {
                    synchronized(rt.dialLock(envId)) {
                        if (rt.attachedSockets[envId] != attached) return@synchronized
                        GoatCoreLog.w("Quiet keepalive ping send failed env=$envId socket=${attached.socketId}; recycling")
                        runCatching { rt.bridge.closePenSocket(attached.socketId, 1006, KEEPALIVE_SEND_FAILED_REASON) }
                        handleTerminalSocketClose(
                            rt = rt,
                            envId = envId,
                            socketId = attached.socketId,
                            attachmentEpoch = attached.attachmentEpoch,
                            closeCode = 1006,
                            explicitRefusalReason = KEEPALIVE_SEND_FAILED_REASON,
                        )
                    }
                },
                onDirectEvicted = { reason ->
                    GoatCoreLog.i("Evicting ephemeral direct socket env=$envId reason=$reason")
                    evictManagedSocket(rt, envId, reason.name.lowercase())
                },
            ),
        )
    }

    /**
     * Lock-free cross-environment eviction (P0-1): never acquires `dialLock(envId)` while a caller
     * may already hold `dialLock(otherEnvId)`, eliminating ABBA deadlock cleanly using atomic
     * `ConcurrentHashMap.remove` operations.
     */
    private fun evictManagedSocket(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        reason: String,
    ) {
        rt.reconnect.cancelPendingTimer(envId)
        rt.reconnect.unregisterKeepaliveMonitor(envId)
        val active = rt.attachedSockets.remove(envId)
        val pending = rt.pendingSockets.remove(envId)
        rt.activeTransportPathByEnv.remove(envId)
        if (active != null) {
            clearRemoteCardsOwnerIfMatches(rt, envId)
            rt.frames.botRoster.disconnect(envId, active.socketId)
            rt.connectedSocketIdsByEnv.remove(envId, active.socketId)
            runCatching { rt.bridge.closePenSocket(active.socketId, 1000, reason) }
            rt.rpcCoordinator.onSocketClosed(envId, active.socketId, closeCode = 1000)
        }
        if (pending != null && pending != active?.socketId) {
            runCatching { rt.bridge.closePenSocket(pending, 1000, reason) }
        }
        if (active != null || pending != null) {
            cleanupEnvironmentSessionState(rt, envId, closeCode = 1000)
            rt.rebuildHostList()
        }
    }

    private fun cleanupEnvironmentSessionState(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        closeCode: Int?,
    ) {
        fun belongsToHub(scopedKey: String): Boolean {
            val parsedEnv = HostScopedThreadId.parse(scopedKey, rt.activeEnvironmentId.orEmpty()).environmentId
            return parsedEnv == envId || rt.resolveRouteTarget(parsedEnv)?.transportEnvironmentId == envId
        }
        rt.subscribedThreads.removeAll { key -> belongsToHub(key) }
        rt.threadSubIdsByScopedId.keys.removeAll { key -> belongsToHub(key) }
        for ((scopedKey, flow) in rt.threadFlows) {
            if (belongsToHub(scopedKey)) {
                rt.streamingDeltaFlows[scopedKey]?.value = ""
                flow.update { current ->
                    if (current == null || (!current.isStreaming && current.isOffline)) current
                    else current.copy(isStreaming = false, isOffline = true)
                }
            }
        }
        rt.rpc.failPendingRpcsForEnvironment(envId, "Host connection closed (${closeCode ?: 1006}).")
        rt.frames.onEnvironmentDisconnected(envId)
        rt.frames.fleetState.markHubDisconnected(envId)
        rt.frames.notifyPreviewEnvironmentDisconnected(envId)
    }

    fun handleTerminalSocketClose(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        socketId: String,
        attachmentEpoch: Long,
        closeCode: Int?,
        explicitRefusalReason: String?,
    ) {
        val active = rt.attachedSockets[envId]
        val pendingId = rt.pendingSockets[envId]
        val matchesActive = active != null && if (socketId.isNotBlank()) {
            active.socketId == socketId
        } else {
            attachmentEpoch == 0L || active.attachmentEpoch <= attachmentEpoch
        }
        val matchesPending = (pendingId != null && (socketId.isBlank() || pendingId == socketId))
        if (!matchesActive && !matchesPending) return
        if (!matchesActive && active != null) {
            if (pendingId != null && (socketId.isBlank() || pendingId == socketId)) {
                rt.pendingSockets.remove(envId, pendingId)
            }
            return
        }
        rt.reconnect.bindClock(rt.clockMs)
        rt.reconnect.cancelKeepaliveMonitor(envId)
        if (matchesActive) {
            clearRemoteCardsOwnerIfMatches(rt, envId)
            rt.attachedSockets.remove(envId, active!!)
            rt.activeTransportPathByEnv.remove(envId)
            rt.frames.botRoster.disconnect(envId, active.socketId)
            rt.connectedSocketIdsByEnv.remove(envId, active.socketId)
        }
        if (pendingId != null && (socketId.isBlank() || pendingId == socketId)) {
            rt.pendingSockets.remove(envId, pendingId)
        }
        cleanupEnvironmentSessionState(rt, envId, closeCode)
        rt.rpcCoordinator.onSocketClosed(envId, socketId.ifBlank { active?.socketId.orEmpty() }, closeCode = closeCode)

        val nowMs = rt.clockMs()
        val refusal = explicitRefusalReason ?: rt.lastRefusalReasonByEnv.remove(envId)
        val isUnlisted = closeCode == WS_CLOSE_REVOKED && (refusal == null || refusal == "unlisted")
        if (isUnlisted) {
            rt.reconnect.markRevoked(envId)
            val envName = rt.hostLookup(envId)?.label ?: envId
            rt.pairingFlow.value = PairingState.AuthExpired(envName, "Host revoked this device. Pair again.")
            if (rt.activeEnvironmentId == envId) {
                rt.workspaceFlow.update {
                    it.copy(
                        connectionState = CoreConnectionState.AuthExpired(envName, "Host revoked this device. Pair again."),
                        isOffline = true,
                    )
                }
            }
        } else {
            if (rt.activeEnvironmentId == envId) {
                rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
            }
            when {
                closeCode == WS_CLOSE_OVER_CAP -> {
                    GoatCoreLog.w("Pen socket over-cap (4430) env=$envId; enforcing >=60s backoff floor")
                    rt.reconnect.scheduleBackoffIfEligible(
                        environmentId = envId,
                        closeCode = WS_CLOSE_OVER_CAP,
                        reason = "ERR_PEN_OVER_CAP",
                        nowMs = nowMs,
                    )
                }
                refusal == KEEPALIVE_TIMEOUT_REASON -> {
                    // SupervisorHandle.tick() already recorded this timeout failure & entered Backoff/CircuitOpen.
                    rt.reconnect.scheduleBackoffFromSupervisorState(envId, nowMs)
                }
                else -> {
                    rt.reconnect.scheduleBackoffIfEligible(
                        environmentId = envId,
                        closeCode = closeCode,
                        reason = refusal ?: "transport_closed",
                        nowMs = nowMs,
                    )
                }
            }
        }
        rt.rebuildHostList()
        for ((scopedKey, flow) in rt.threadFlows) {
            val parsedEnv = HostScopedThreadId.parse(scopedKey, rt.activeEnvironmentId.orEmpty()).environmentId
            if (parsedEnv.isEmpty() || !rt.isConnected(parsedEnv)) {
                flow.update { cur -> if (cur == null || cur.isOffline) cur else cur.copy(isOffline = true) }
            }
        }
    }

    /** Tears down an active or pending socket cleanly for immediate redial (e.g. Custom Direct Address edit). */
    internal fun teardownForRedial(
        rt: LiveGoatCoreClientRuntime,
        envId: String,
        reason: String,
    ) {
        evictManagedSocket(rt, envId, reason)
    }

    /** Releases remote-cards ownership and pending handoff for [environmentId] (e.g. when disabled). */
    internal fun clearRemoteCardsOwner(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        clearRemoteCardsOwnerIfMatches(rt, environmentId)
        synchronized(remoteCardsOwnerLock) {
            if (pendingHubHandoffByRuntime[rt] == environmentId) {
                pendingHubHandoffByRuntime.remove(rt)
            }
        }
    }

    /**
     * Defers remote-cards Hub handoff until [newHubId] finishes connecting, so an already-connected
     * prior Hub keeps streaming remote fleet cards with zero dark gap while the new Hub dials.
     */
    internal fun scheduleHubRemoteCardsHandoff(rt: LiveGoatCoreClientRuntime, newHubId: String) {
        val cleanHub = newHubId.trim()
        if (cleanHub.isEmpty()) return
        synchronized(remoteCardsOwnerLock) {
            pendingHubHandoffByRuntime[rt] = cleanHub
        }
    }

    private fun resubscribeCardsOnHost(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String,
        includeRemote: Boolean,
    ) {
        val scopeId = "ws:cards:$environmentId"
        rt.rpcCoordinator.subscriptionIdForScope(environmentId, scopeId)?.let { prevSubId ->
            rt.unsubscribeOnHost(environmentId, prevSubId)
        }
        val cursor = rt.frames.cardsCursorFor(environmentId)
        rt.subscribeOnHost(
            scopeId = scopeId,
            environmentId = environmentId,
            topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
            params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                cursor = cursor,
                includeRemote = includeRemote,
            ),
            cursor = cursor,
        )
    }

    /**
     * Transfers the single `includeRemote = true` remote-cards slot onto newly promoted Hub [newHubId],
     * unsubscribing and downgrading any previously connected Hub socket to `includeRemote = false`
     * and promoting [newHubId] if it is already attached (iOS seq 818 Hub promotion parity).
     */
    internal fun handoffHubRemoteCards(rt: LiveGoatCoreClientRuntime, newHubId: String) {
        val cleanHub = newHubId.trim()
        if (cleanHub.isEmpty()) return
        val hosts = rt.allHostsProvider()
        val hubHost = hosts.firstOrNull { it.environmentId == cleanHub }
        if (hubHost != null && !hubHost.isEnabled) return

        val previousOwner = synchronized(remoteCardsOwnerLock) {
            pendingHubHandoffByRuntime.remove(rt)
            val prev = remoteCardsOwnerByRuntime[rt]
            remoteCardsOwnerByRuntime[rt] = cleanHub
            prev
        }
        if (previousOwner != null && previousOwner != cleanHub && rt.attachedSockets.containsKey(previousOwner)) {
            resubscribeCardsOnHost(rt, previousOwner, includeRemote = false)
        }
        if (rt.attachedSockets.containsKey(cleanHub)) {
            resubscribeCardsOnHost(rt, cleanHub, includeRemote = true)
        }
    }

    private fun clearRemoteCardsOwnerIfMatches(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        synchronized(remoteCardsOwnerLock) {
            if (remoteCardsOwnerByRuntime[rt] == environmentId) {
                remoteCardsOwnerByRuntime.remove(rt)
            }
        }
    }

    /**
     * Enforces strictly one socket holding `includeRemote = true` per runtime (`B18-PERF-09`):
     * - Disabled hosts never claim `includeRemote = true` and cannot starve enabled hosts.
     * - If another attached, enabled socket already holds the Hub `includeRemote = true` slot
     *   (e.g. after `switchActiveHost` onto Direct Peer #2 while Hub #1 stays connected), Direct
     *   Peer #2 receives `includeRemote = false` to prevent a 2x remote card flood.
     * - If no other attached, enabled socket holds the Hub slot (e.g. Hub #1 reconnecting after
     *   a drop while Peer #2 stayed on `includeRemote = false`), the connecting enabled socket
     *   claims `includeRemote = true` so the relayed fleet never goes dark.
     */
    internal fun shouldIncludeRemoteForSocket(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String,
    ): Boolean = evaluateRemoteCardsSlot(rt, environmentId, claimIfAllowed = false)

    private fun acquireRemoteCardsSlot(rt: LiveGoatCoreClientRuntime, environmentId: String): Boolean =
        evaluateRemoteCardsSlot(rt, environmentId, claimIfAllowed = true)

    private fun evaluateRemoteCardsSlot(
        rt: LiveGoatCoreClientRuntime,
        environmentId: String,
        claimIfAllowed: Boolean,
    ): Boolean {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return false
        val hosts = rt.allHostsProvider()
        val enabledIds = hosts.filter { it.isEnabled }.map { it.environmentId }
        if (hosts.isNotEmpty() && cleanEnv !in enabledIds) return false
        val effectiveIds = enabledIds.ifEmpty { hosts.map { it.environmentId } }
        val effectiveActive = rt.activeEnvironmentId?.takeIf { effectiveIds.isEmpty() || it in effectiveIds }

        synchronized(remoteCardsOwnerLock) {
            val currentOwner = remoteCardsOwnerByRuntime[rt]
            if (currentOwner != null) {
                val ownerStillConnected = rt.attachedSockets.containsKey(currentOwner)
                val ownerStillEnabled = effectiveIds.isEmpty() || currentOwner in effectiveIds
                if (ownerStillConnected && ownerStillEnabled) {
                    return currentOwner == cleanEnv
                }
                remoteCardsOwnerByRuntime.remove(rt)
            }
            val policySaysHub = LiveGoatCoreClientCardsPolicy.shouldIncludeRemoteCards(
                environmentId = cleanEnv,
                activeEnvironmentId = effectiveActive,
                pairedHostIds = effectiveIds,
            )
            // If the active host is already attached WITHOUT owning remote cards (e.g. switched active
            // to Direct Peer #2 while it held includeRemote=false, then Hub #1 reconnected), let this
            // connecting enabled socket reclaim the Hub remote-cards slot so the fleet never goes dark.
            val allowed = policySaysHub || (effectiveActive != null && rt.attachedSockets.containsKey(effectiveActive))
            if (allowed && claimIfAllowed) {
                remoteCardsOwnerByRuntime[rt] = cleanEnv
            }
            return allowed
        }
    }

    fun onHostConnected(
        rt: LiveGoatCoreClientRuntime,
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
    ) {
        val id = attached.environmentId
        val rpcEpoch = rt.rpcCoordinator.attachSocketOrNull(id, attached.socketId) ?: return
        var promotedDeferredHub = false
        val deferredPreviousOwner = synchronized(remoteCardsOwnerLock) {
            if (pendingHubHandoffByRuntime[rt] == id) {
                pendingHubHandoffByRuntime.remove(rt)
                promotedDeferredHub = true
                val prev = remoteCardsOwnerByRuntime[rt]
                remoteCardsOwnerByRuntime[rt] = id
                prev?.takeIf { it != id }
            } else {
                null
            }
        }
        if (promotedDeferredHub) {
            rt.reconnect.setHomeHostId(id)
        }
        if (deferredPreviousOwner != null && rt.attachedSockets.containsKey(deferredPreviousOwner)) {
            resubscribeCardsOnHost(rt, deferredPreviousOwner, includeRemote = false)
        }
        val includeRemoteForSocket = acquireRemoteCardsSlot(rt, id)
        // Ensure `client_ws.zstd/1` (+ pinned dict) is negotiated before `subscribe_cards` (idempotent per socketId).
        runCatching {
            rt.bridge.offerClientWsZstd(
                socketId = attached.socketId,
                reqId = "transport-${attached.socketId}",
                includeSchemaBinary = false,
            )
        }
        LiveGoatCoreClientRuntimeRouting.reportPresence(rt, attached)
        rt.frames.botRoster.connect(id, attached.socketId, rt.hostLookup(id)?.label ?: id)

        rt.ensureCardsBaselineHydratedForCursor(id)
        rt.frames.cardsCursorFor(id)?.let { rt.rpcCoordinator.updateSubscriptionCursor(id, "ws:cards:$id", it) }
        for ((scopedKey, _) in rt.threadFlows) {
            rt.frames.threadCursorFor(scopedKey)?.let {
                rt.rpcCoordinator.updateSubscriptionCursor(id, "thread:$scopedKey", it)
            }
        }
        val replayed = rt.rpcCoordinator.replaySubscriptionsForEnvironment(id, attached.socketId, rpcEpoch)
        val replayedScopes = HashSet<String>(replayed.size)
        var cardsSubOk = false
        for (sub in replayed) {
            // Never replay one-shot card pagination scopes on reconnect (P2-1).
            if (sub.scopeId.startsWith("ws:cards:list:") || sub.scopeId.startsWith("ws:cards:page:")) {
                rt.rpcCoordinator.removeScope(id, sub.scopeId)
                continue
            }
            if (sub.scopeId.isNotBlank()) replayedScopes.add(sub.scopeId)
            val isMainCardsScope = sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS &&
                (sub.scopeId.isBlank() || sub.scopeId == "ws:cards:$id")
            val effectiveCursor = if (isMainCardsScope) rt.frames.cardsCursorFor(id) else sub.cursor
            val effectiveParamsJson = if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS) {
                LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                    cursor = effectiveCursor,
                    includeRemote = includeRemoteForSocket,
                    existingParamsJson = sub.paramsJson,
                ).put("includeRemote", includeRemoteForSocket).toString()
            } else {
                sub.paramsJson
            }
            val rawScopeId = sub.scopeId.ifBlank { "${sub.topic}:$id" }
            val wireScopeId = RpcScopeIdCompactor.compact(rawScopeId)
            val effectiveEpoch = maxOf(
                attached.attachmentEpoch,
                rt.bridge.recordedAttachmentEpoch(id, attached.socketId) ?: 0L,
            )
            val dispatchedSubId = runCatching {
                rt.bridge.subscribeStream(
                    scopeId = wireScopeId,
                    environmentId = id,
                    socketId = attached.socketId,
                    attachmentEpoch = effectiveEpoch,
                    topic = sub.topic,
                    paramsJson = effectiveParamsJson,
                    cursor = effectiveCursor,
                    sendViaPen = true,
                ).subscriptionId?.takeIf { it.isNotBlank() } ?: sub.subscriptionId ?: wireScopeId
            }.onFailure { err ->
                GoatCoreLog.w(
                    "Reconnect subscription replay failed env=$id topic=${sub.topic} scopeId=$wireScopeId epoch=$effectiveEpoch",
                    err,
                )
            }.getOrNull()
            if (dispatchedSubId != null) {
                if (sub.scopeId.isNotBlank()) rt.rpcCoordinator.bindSubscriptionId(id, sub.scopeId, dispatchedSubId)
                if (isMainCardsScope) cardsSubOk = true
                if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && sub.scopeId.startsWith("thread:")) {
                    val scopedId = sub.scopeId.removePrefix("thread:")
                    rt.subscribedThreads.add(scopedId)
                    rt.threadSubIdsByScopedId[scopedId] = id to dispatchedSubId
                    val snap = rt.threadFlows[scopedId]?.value
                    if (snap == null || !snap.hasLoadedHistory || snap.loadError != null) {
                        rt.scope.launch { rt.outboxSync.loadThreadPage(scopedId) }
                    }
                }
            }
        }
        if ("ws:cards:$id" !in replayedScopes) {
            val savedCursor = rt.frames.cardsCursorFor(id)
            cardsSubOk = rt.subscribeOnHost(
                scopeId = "ws:cards:$id",
                environmentId = id,
                topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS,
                params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(
                    cursor = savedCursor,
                    includeRemote = includeRemoteForSocket,
                ),
                cursor = savedCursor,
            ) || cardsSubOk
        }
        for ((prefix, topic) in INITIAL_HOST_TOPICS) {
            val scopeId = "$prefix:$id"
            if (scopeId !in replayedScopes) rt.subscribeOnHost(scopeId, id, topic, null)
        }
        for ((scopedKey, flow) in rt.threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedKey, id)
            val parsedEnv = parsed.environmentId
            val online = parsedEnv.isNotEmpty() && rt.isConnected(parsedEnv)
            flow.update { cur -> if (cur == null || cur.isOffline == !online) cur else cur.copy(isOffline = !online) }
            val snap = flow.value
            val isObserved = flow.subscriptionCount.value > 0
            val (transportEnv, _) = LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(rt, parsedEnv)
            if (online && isObserved && (parsedEnv == id || transportEnv == id) &&
                (snap == null || !snap.hasLoadedHistory || snap.loadError != null)
            ) {
                rt.ensureThreadSubscribed(parsed, loadInitialPage = true)
            }
        }
        for ((activeEnv, activeRawTid) in rt.activeThreadIdsByEnv.entries.toList()) {
            if (activeRawTid.isBlank()) continue
            val (transportEnv, _) = LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(rt, activeEnv)
            if ((activeEnv == id || transportEnv == id) && rt.isConnected(activeEnv)) {
                rt.ensureThreadSubscribed(HostScopedThreadId(activeEnv, activeRawTid), loadInitialPage = true)
            }
        }
        if (!cardsSubOk) {
            rt.frames.botRoster.fail(id, attached.socketId)
        } else {
            rt.scope.launch {
                delay(45_000)
                rt.frames.botRoster.fail(id, attached.socketId)
            }
        }
        val outboxGen = rt.monotonicOutboxGeneration(id, attached.attachmentEpoch)
        rt.scope.launch {
            rt.outboxSync.refreshInboxItems()
            rt.bridge.onOutboxSocketReconnected(id, outboxGen, rt.clockMs())
            rt.outboxSync.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
        }
    }
}
