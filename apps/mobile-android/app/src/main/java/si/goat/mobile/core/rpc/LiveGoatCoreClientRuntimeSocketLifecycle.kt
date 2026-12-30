package si.goat.mobile.core.rpc

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RustHubFailoverState
import si.goat.mobile.core.ffi.RustHubHealth
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.transport.DialSlotDecision
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost
import java.util.WeakHashMap

/**
 * Cohesive Pen socket open, attachment, terminal-close cleanup, revocation / `4430` over-cap /
 * circuit-breaker / quiet-keepalive / 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2` slot eviction,
 * Wave 17-D Hub failover handoff, and post-connect subscription replay backing [LiveGoatCoreClientRuntime].
 */
internal object LiveGoatCoreClientRuntimeSocketLifecycle {
    /** Pen's "not admitted": this phone was removed ("unlisted"), or GOAT on the host is not running right now. */
    private const val WS_CLOSE_NOT_ADMITTED: Int = 4401
    private const val REFUSAL_UNREGISTERED: String = "unregistered"
    // The waits of React Native's packages/client-runtime/src/goat2/session.ts.
    private const val SESSION_ENDED_REDIAL_MS: Long = 3_000L
    private const val UNREGISTERED_RECHECK_MS: Long = 5_000L
    private const val REFUSED_RECHECK_MS: Long = 30_000L
    private const val WS_CLOSE_OVER_CAP: Int = LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP
    private const val KEEPALIVE_TIMEOUT_REASON: String = "keepalive_timeout"
    private const val KEEPALIVE_SEND_FAILED_REASON: String = "keepalive_send_failed"
    private const val PENDING_DIAL_TIMEOUT_REASON: String = "pending_dial_timeout"
    private const val BACKGROUND_CLOSE_REASON: String = "background"
    internal const val REPLACED_REASON: String = "replaced"

    private class RuntimeState {
        var remoteCardsOwner: String? = null
        var pendingHubHandoff: String? = null
        val explicitDemand = HashSet<String>()
        val connectingEnvs = HashSet<String>()
    }

    private val stateLock = Any()
    private val stateByRuntime = WeakHashMap<LiveGoatCoreClientRuntime, RuntimeState>()
    private fun stateFor(rt: LiveGoatCoreClientRuntime): RuntimeState = stateByRuntime.getOrPut(rt) { RuntimeState() }

    /**
     * A paired computer says in its own host_status whether it passes rewinds and version switches on to other computers
     * (PR #7061). Until it does, and after a disconnect, MobileWireFfi refuses them.
     */
    private val branchingStatusListener: (String, JSONObject) -> Unit = { envId, frame ->
        if (frame.opt("type") == "host_status" && frame.isNull("machine")) {
            val flags = MobileWireFfi.branchingGateFlags(isAnnounced = frame.opt("remoteConversationBranching") == true)
            synchronized(stateLock) { stateByRuntime.keys.filter { it.attachedSockets.containsKey(envId) } }
                .forEach { it.rpc.setHostGateFlags(envId, flags) }
        }
    }

    internal fun markExplicitDemand(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        val clean = environmentId.trim()
        if (clean.isNotEmpty()) synchronized(stateLock) { stateFor(rt).explicitDemand.add(clean) }
    }

    internal fun consumeExplicitDemand(rt: LiveGoatCoreClientRuntime, environmentId: String): Boolean {
        val clean = environmentId.trim()
        return clean.isNotEmpty() && synchronized(stateLock) { stateByRuntime[rt]?.explicitDemand?.remove(clean) == true }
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

    fun openSerially(rt: LiveGoatCoreClientRuntime, host: PersistedPairedHost, identity: PenPhoneIdentityRecord) {
        if (!host.isEnabled) return
        rt.reconnect.bindClock(rt.clockMs)
        val nowMs = rt.clockMs()
        val requested = consumeExplicitDemand(rt, host.environmentId)
        val explicitDemand = requested
        val decision = if (requested && !rt.reconnect.isForeground() && !rt.isConnected(host.environmentId)) {
            // For an answer from a notification, or for a new push token (BackgroundSocketClose). The supervisor dials nothing in the
            // background, and what the person looks at stays as it is.
            rt.reconnect.keepalive.forgetDroppedSocket(host.environmentId)
            DialSlotDecision(permitted = !rt.reconnect.isDialBlocked(host.environmentId, nowMs))
        } else rt.reconnect.reserveSlotForDial(host.environmentId, explicitDemand, nowMs)
        if (!decision.permitted) {
            rt.reconnect.ensureRecoveryArmed(host.environmentId, nowMs)
            return
        }
        decision.evictedEnvironmentIds.forEach { evictManagedSocket(rt, it, "evicted_direct_slot") }
        // The open socket stays in use until this one is open too.
        val isSecond = rt.attachedSockets.containsKey(host.environmentId)

        rt.reconnect.cancelPendingTimer(host.environmentId)
        val gen = rt.socketGenerationCounter.getAndIncrement()
        val socketId = "pen-${host.environmentId}-$gen"
        rt.managedHosts.add(host.environmentId)
        val keys = LiveGoatCoreClientRuntime.DialledKeys(socketId, host.remoteNoisePubB64, identity.noisePubB64)
        if (!isSecond) rt.dialledKeysByEnv[host.environmentId] = keys
        val previousPending = rt.pendingSockets.put(host.environmentId, socketId)
        rt.pendingSocketOpenedAtMs[host.environmentId] = nowMs
        rt.reconnect.legs.bind(host.environmentId, socketId)
        rt.closeCauseByEnv.remove(host.environmentId)
        if (previousPending != null && previousPending != socketId) runCatching { rt.bridge.closePenSocket(previousPending, 1000, "superseded_pending") }
        val fallbackRelays = try {
            rt.bridge.compiledRelays()
        } catch (cancelled: CancellationException) {
            rt.pendingSockets.remove(host.environmentId, socketId)
            rt.pendingSocketOpenedAtMs.remove(host.environmentId)
            throw cancelled
        } catch (_: Exception) {
            rt.penChannel.compiledDefaultRelays()
        }
        if (!isSecond && (rt.activeEnvironmentId == null || rt.activeEnvironmentId == host.environmentId)) {
            rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Connecting(host.label), activeEnvironmentName = host.label) }
        }
        val effectiveRelays = MobileWireFfi.resolvePenRelays(host.relays, host.direct, fallbackRelays)
        val effectiveFallbackRelays = if (host.direct.isNotEmpty() && host.relays.isEmpty()) emptyList() else fallbackRelays
        try {
            rt.bridge.clearHostRevocation(host.environmentId)
            rt.bridge.openManagedSocket(
                environmentId = host.environmentId,
                options = PenOpenSocketRequest(
                    socketId = socketId, generation = gen, nodeId = host.nodeId, remoteNoisePubB64 = host.remoteNoisePubB64,
                    localNoiseKeyB64 = identity.noiseKeyB64, localSignKeyB64 = "", relays = effectiveRelays,
                    fallbackRelays = effectiveFallbackRelays, direct = host.direct,
                    service = LiveGoatCoreClientPairing.PEN_SERVICE_NAME, wsPath = LiveGoatCoreClientPairing.PEN_WS_PATH, timeoutMs = 30_000L,
                ),
                nowMs = nowMs,
            )
            if (!rt.isCurrentOrPendingSocket(host.environmentId, socketId)) runCatching { rt.bridge.closePenSocket(socketId, 1000, "superseded_pending") }
            else rt.reconnect.ensureRecoveryArmed(host.environmentId, nowMs)
            if (!isSecond) rt.linkHealth.onDialling(host.environmentId)
            else {
                rt.linkHealth.onSecondDialled(host.environmentId, keys)
                if (requested) rt.fastRecovery.probeNow(host.environmentId) // Nothing would find a dead older one if this dial fails.
            }
        } catch (error: Throwable) {
            if (!rt.pendingSockets.remove(host.environmentId, socketId)) throw error
            rt.pendingSocketOpenedAtMs.remove(host.environmentId)
            if (error is CancellationException) throw error
            if (isSecond) {
                rt.linkHealth.onSecondFailed(host.environmentId, null, "dial_failed")
                throw error
            }
            rt.reconnect.legs.release(host.environmentId)
            if (rt.activeEnvironmentId == host.environmentId) {
                rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
            }
            rt.rebuildHostList()
            rt.reconnect.scheduleBackoffIfEligible(host.environmentId, nowMs = rt.clockMs())
            throw error
        }
    }

    internal fun evictStalledPendingSocket(rt: LiveGoatCoreClientRuntime, envId: String, nowMs: Long) {
        synchronized(rt.dialLock(envId)) {
            if (rt.attachedSockets.containsKey(envId)) { rt.pendingSocketOpenedAtMs.remove(envId); return }
            val stalledSocketId = rt.pendingSockets[envId] ?: run { rt.pendingSocketOpenedAtMs.remove(envId); return }
            val openedAt = rt.pendingSocketOpenedAtMs[envId] ?: return
            if ((nowMs - openedAt) < rt.reconnect.dialTimeoutMs(envId)) return
            rt.fastRecovery.onDialStalled(envId)
            GoatCoreLog.w("Reaping stalled pending Pen socket env=$envId socket=$stalledSocketId at $nowMs")
            runCatching { rt.bridge.closePenSocket(stalledSocketId, 1006, PENDING_DIAL_TIMEOUT_REASON) }
            handleTerminalSocketClose(rt, envId, stalledSocketId, 0L, 1006, PENDING_DIAL_TIMEOUT_REASON)
        }
    }

    fun attachCurrent(rt: LiveGoatCoreClientRuntime, envId: String, socketId: String, incomingEpoch: Long) {
        if (envId.isBlank() || socketId.isBlank()) return
        if (rt.managedHosts.contains(envId) && rt.pendingSockets[envId] != socketId && rt.attachedSockets[envId]?.socketId != socketId) return
        if (rt.linkHealth.isWithdrawn(envId, socketId)) return // Its close is on the way, and the older socket goes on.
        rt.reconnect.bindClock(rt.clockMs)
        val nowMs = rt.clockMs()
        val existing = rt.attachedSockets[envId]
        val prevEpoch = rt.latestEpochByEnv[envId] ?: 0L
        val bridgeEpoch = rt.bridge.recordedAttachmentEpoch(envId, socketId) ?: 0L
        val resolvedEpoch = if (existing != null && existing.socketId == socketId) {
            maxOf(incomingEpoch, bridgeEpoch, existing.attachmentEpoch, prevEpoch, 1L)
        } else {
            maxOf(incomingEpoch, bridgeEpoch, prevEpoch + 1L, 1L)
        }
        rt.latestEpochByEnv[envId] = resolvedEpoch
        val attached = LiveGoatCoreClientRuntime.AttachedSocket(envId, socketId, resolvedEpoch)
        // Before the first frame can come in or go out over the new socket. The hello is the first one, and says what the bots allow.
        if (rt.connectedSocketIdsByEnv[envId] != socketId) {
            rt.firstCards.startConnection(envId, socketId)
            rt.frames.botRoster.connect(envId, socketId, rt.hostLookup(envId)?.label ?: envId)
        }
        rt.attachedSockets[envId] = attached
        // Only now, so that the socket is in one of the two at every moment. Gone from there already means it was closed on the way.
        val wasPending = rt.pendingSockets.remove(envId, socketId)
        if (!wasPending && existing?.socketId != socketId && rt.managedHosts.contains(envId)) {
            rt.attachedSockets.remove(envId, attached)
            rt.firstCards.endConnection(envId)
            rt.frames.botRoster.disconnect(envId, socketId)
            // Whoever closed it ended the whole connection of this computer. The one it was to replace may have been out of sight then.
            if (existing != null) {
                rt.linkHealth.onLost(envId)
                rt.connectedSocketIdsByEnv.remove(envId, existing.socketId)
                rt.rpcCoordinator.onSocketClosed(envId, existing.socketId, closeCode = 1000)
                runCatching { rt.bridge.closePenSocket(existing.socketId, 1000, "replaced") }
            }
            rt.rebuildHostList()
            rt.reconnect.armOfflineWatchdog() // This may have been the last connected machine.
            return
        }
        rt.pendingSocketOpenedAtMs.remove(envId)
        rt.lastRefusalReasonByEnv.remove(envId)
        // Also before [onAttached] forgets who asked for this socket.
        rt.reconnect.onConnected(
            envId, nowMs, managedByDial = rt.managedHosts.contains(envId),
            isUnannounced = existing?.socketId != socketId && !rt.linkHealth.isSecondAnnounced(envId),
        )
        rt.linkHealth.onAttached(envId, socketId)
        synchronized(stateLock) { stateFor(rt) }
        HostLiveFeatureFrameBus.register(branchingStatusListener) // The bus keeps one copy.
        if (existing != null && existing.socketId != socketId) rt.linkHealth.onTakenOver(envId, existing)
        rt.lastInboundFrameMsByEnv[envId] = nowMs
        if (rt.activeEnvironmentId == null) rt.activeEnvironmentId = envId
        val host = rt.hostLookup(envId)
        val envName = host?.label ?: envId
        val routeKind = host?.routeKind ?: ConnectionRouteKind.PEN_RELAY
        if (rt.activeEnvironmentId == envId) {
            rt.workspaceFlow.update {
                it.copy(
                    connectionState = CoreConnectionState.Connected(envId, envName, routeKind.label, routeKind),
                    activeEnvironmentName = envName, isOffline = false,
                )
            }
        }
        rt.rebuildHostList()
        rt.reconnect.reportHubHealth(envId, RustHubHealth.HEALTHY, nowMs)
        if (rt.connectedSocketIdsByEnv.put(envId, socketId) != socketId) {
            onHostConnected(rt, attached)
            startQuietKeepalive(rt, attached)
        }
    }

    internal fun startQuietKeepalive(rt: LiveGoatCoreClientRuntime, attached: LiveGoatCoreClientRuntime.AttachedSocket) {
        val envId = attached.environmentId
        val host = rt.hostLookup(envId)
        val isDirectLan = host?.routeKind == ConnectionRouteKind.DIRECT_LAN || host?.routeKind == ConnectionRouteKind.TAILSCALE
        rt.reconnect.registerKeepaliveMonitor(
            LiveGoatCoreClientReconnect.SocketMonitor(
                environmentId = envId,
                isDirectLan = isDirectLan,
                isSameSocketConnected = { rt.attachedSockets[envId] == attached },
                lastInboundMsProvider = { maxOf(rt.lastInboundFrameMsByEnv[envId] ?: 0L, rt.lastAnswerMsByEnv[envId] ?: 0L) },
                onSendKeepalivePing = { rt.fastRecovery.askQuietly(attached) },
                onPongReceived = rt.fastRecovery::endQuestion,
                isAnswered = { rt.fastRecovery.isAnswered(it) },
                // Launched: they take the dial lock, and whoever reports this can hold the one of another computer.
                onKeepaliveTimeout = { rt.scope.launch { rt.fastRecovery.replace(attached, KEEPALIVE_TIMEOUT_REASON) } },
                onKeepaliveSendFailed = { rt.scope.launch { rt.fastRecovery.replace(attached, KEEPALIVE_SEND_FAILED_REASON) } },
                onDirectEvicted = { reason ->
                    GoatCoreLog.i("Evicting ephemeral direct socket env=$envId reason=$reason")
                    evictManagedSocket(rt, envId, reason.name.lowercase())
                },
            ),
        )
    }

    /** The app rests and does not need this connection. For the phone it is one that the system closed, so opening the app dials again. */
    internal fun closeInBackground(rt: LiveGoatCoreClientRuntime, envId: String) {
        synchronized(rt.dialLock(envId)) {
            val attached = rt.attachedSockets[envId] ?: return
            if (rt.reconnect.isForeground()) return
            GoatCoreLog.i("Closing the connection of env=$envId in the background: its alerts come by push")
            runCatching { rt.bridge.closePenSocket(attached.socketId, 1000, BACKGROUND_CLOSE_REASON) }
            handleTerminalSocketClose(rt, envId, attached.socketId, attached.attachmentEpoch, 1000, null)
        }
        // The app came to the front meanwhile and found this connection still open.
        if (rt.reconnect.isForeground()) rt.retryOfflineHostsImmediately(reason = "foreground", supersedePending = false)
    }

    private fun evictManagedSocket(rt: LiveGoatCoreClientRuntime, envId: String, reason: String, keepsSecond: Boolean = false) {
        rt.reconnect.cancelPendingTimer(envId)
        rt.reconnect.unregisterKeepaliveMonitor(envId)
        val active = rt.attachedSockets.remove(envId)
        val pending = if (keepsSecond) null else rt.pendingSockets.remove(envId)
        if (!keepsSecond) rt.pendingSocketOpenedAtMs.remove(envId)
        rt.activeTransportPathByEnv.remove(envId)
        if (active != null) {
            clearRemoteCardsOwnerIfMatches(rt, envId)
            rt.frames.botRoster.disconnect(envId, active.socketId)
            rt.connectedSocketIdsByEnv.remove(envId, active.socketId)
            runCatching { rt.bridge.closePenSocket(active.socketId, 1000, reason) }
            rt.rpcCoordinator.onSocketClosed(envId, active.socketId, closeCode = 1000)
        }
        if (pending != null && pending != active?.socketId) runCatching { rt.bridge.closePenSocket(pending, 1000, reason) }
        if (active != null || pending != null) {
            rt.linkHealth.onLost(envId)
            cleanupEnvironmentSessionState(rt, envId, closeCode = 1000)
            rt.rebuildHostList()
        }
        rt.reconnect.armOfflineWatchdog() // This may have been the last connected machine.
    }

    private fun cleanupEnvironmentSessionState(rt: LiveGoatCoreClientRuntime, envId: String, closeCode: Int?) {
        fun belongsToHub(scopedKey: String): Boolean {
            val parsedEnv = HostScopedThreadId.parse(scopedKey, rt.activeEnvironmentId.orEmpty()).environmentId
            return parsedEnv == envId || rt.resolveRouteTarget(parsedEnv)?.transportEnvironmentId == envId
        }
        // The connection that carries a subscription decides. A paired computer can also be subscribed through a hub.
        val carriers = rt.threadSubIdsByScopedId.mapValues { it.value.first }
        fun wentAway(scopedKey: String) = carriers[scopedKey]?.let { it == envId } ?: belongsToHub(scopedKey)
        rt.subscribedThreads.removeAll { wentAway(it) }
        rt.threadSubIdsByScopedId.keys.removeAll { wentAway(it) }
        for ((scopedKey, flow) in rt.threadFlows) {
            // Only the connection is gone. The log says whether the turn ended, once it is back.
            if (wentAway(scopedKey)) flow.update { cur -> if (cur == null || cur.isOffline) cur else cur.copy(isOffline = true) }
        }
        rt.rpc.failPendingRpcsForEnvironment(envId, "Host connection closed (${closeCode ?: 1006}).")
        rt.frames.onEnvironmentDisconnected(envId)
        rt.frames.fleetState.markHubDisconnected(envId)
        rt.frames.notifyPreviewEnvironmentDisconnected(envId)
    }

    fun handleTerminalSocketClose(
        rt: LiveGoatCoreClientRuntime, envId: String, socketId: String, attachmentEpoch: Long, closeCode: Int?, explicitRefusalReason: String?,
    ) {
        var active = rt.attachedSockets[envId]
        val pendingId = rt.pendingSockets[envId]
        val matchesActive = active != null && if (socketId.isNotBlank()) active.socketId == socketId else attachmentEpoch == 0L || active.attachmentEpoch <= attachmentEpoch
        val matchesPending = pendingId != null && (socketId.isBlank() || pendingId == socketId)
        if (!matchesActive && !matchesPending) return
        if (!matchesActive && active != null) {
            if (!rt.pendingSockets.remove(envId, pendingId)) return
            rt.pendingSocketOpenedAtMs.remove(envId)
            if (closeCode != WS_CLOSE_NOT_ADMITTED || (explicitRefusalReason ?: rt.lastRefusalReasonByEnv[envId]) != LiveHostRpcSessionCoordinator.REFUSAL_UNLISTED) {
                rt.lastRefusalReasonByEnv.remove(envId)
                if (closeCode == WS_CLOSE_OVER_CAP) rt.reconnect.link.noteOverCap(envId, rt.clockMs())
                rt.linkHealth.onSecondFailed(envId, closeCode, "transport_closed")
                return
            }
            evictManagedSocket(rt, envId, "unlisted") // This phone was removed, so the older socket is not welcome either.
            active = null
        }
        rt.reconnect.bindClock(rt.clockMs)
        rt.reconnect.unregisterKeepaliveMonitor(envId)
        if (matchesActive) {
            clearRemoteCardsOwnerIfMatches(rt, envId)
            rt.attachedSockets.remove(envId, active!!)
            rt.activeTransportPathByEnv.remove(envId)
            rt.frames.botRoster.disconnect(envId, active.socketId)
            rt.connectedSocketIdsByEnv.remove(envId, active.socketId)
            rt.linkHealth.onLost(envId)
        }
        if (matchesPending && rt.pendingSockets.remove(envId, pendingId)) {
            rt.pendingSocketOpenedAtMs.remove(envId)
            rt.reconnect.legs.release(envId)
        }
        cleanupEnvironmentSessionState(rt, envId, closeCode)

        val nowMs = rt.clockMs()
        val effectiveSocketId = socketId.ifBlank { active?.socketId ?: pendingId.orEmpty() }
        val refusal = explicitRefusalReason
            ?: rt.lastRefusalReasonByEnv.remove(envId)
            ?: effectiveSocketId.takeIf { it.isNotBlank() }?.let { rt.managedSocketInfo(it)?.refusalReason?.takeIf(String::isNotBlank) }
        rt.rpcCoordinator.onSocketClosed(
            envId, socketId.ifBlank { active?.socketId.orEmpty() }, closeCode = closeCode, refusalReason = refusal,
        )
        val isUnlisted = closeCode == WS_CLOSE_NOT_ADMITTED && refusal == LiveHostRpcSessionCoordinator.REFUSAL_UNLISTED
        if (isUnlisted) {
            rt.reconnect.markRevoked(envId)
            rt.reconnect.syncHubFailoverCandidates(nowMs = nowMs)
            rt.scope.launch { LiveGoatCoreClientHostConnector.clearRevokedHostForRuntime(rt, envId) }
            val envName = rt.hostLookup(envId)?.label ?: envId
            rt.pairingFlow.value = PairingState.AuthExpired(envName, "Host revoked this device. Pair again.")
            if (rt.activeEnvironmentId == envId) {
                rt.workspaceFlow.update {
                    it.copy(connectionState = CoreConnectionState.AuthExpired(envName, "Host revoked this device. Pair again."), isOffline = true)
                }
            }
        } else {
            if (rt.activeEnvironmentId == envId) rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
            when {
                closeCode == WS_CLOSE_OVER_CAP -> {
                    GoatCoreLog.w("Pen socket over-cap (4430) env=$envId; enforcing >=60s backoff floor")
                    rt.reconnect.scheduleBackoffIfEligible(envId, WS_CLOSE_OVER_CAP, "ERR_PEN_OVER_CAP", nowMs)
                }
                closeCode == WS_CLOSE_NOT_ADMITTED -> {
                    val waitMs = when {
                        refusal == REFUSAL_UNREGISTERED -> UNREGISTERED_RECHECK_MS
                        matchesActive -> SESSION_ENDED_REDIAL_MS
                        else -> REFUSED_RECHECK_MS
                    }
                    if (refusal == null && !matchesActive && rt.activeEnvironmentId == envId) {
                        // An older Pen gives no reason, so both causes are possible: name them and keep asking.
                        val name = rt.hostLookup(envId)?.label ?: envId
                        val message = "GOAT on $name is not running, or $name no longer lists this phone. If GOAT is running there, pair this phone again."
                        rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Error(message)) }
                    }
                    GoatCoreLog.i("GOAT on env=$envId is not running right now (4401); asking again in $waitMs ms")
                    rt.reconnect.scheduleRecheck(envId, waitMs, nowMs)
                }
                else -> {
                    val offlineCause = if (closeCode == 4404 || closeCode == 4429) "closed $closeCode" else null
                    if (refusal == null && offlineCause != null) rt.closeCauseByEnv[envId] = offlineCause
                    rt.reconnect.scheduleBackoffIfEligible(envId, closeCode, refusal ?: offlineCause ?: "transport_closed", nowMs)
                }
            }
            rt.reconnect.reportHubHealth(envId, RustHubHealth.DOWN, nowMs)
        }
        rt.rebuildHostList()
        for ((scopedKey, flow) in rt.threadFlows) {
            val parsedEnv = HostScopedThreadId.parse(scopedKey, rt.activeEnvironmentId.orEmpty()).environmentId
            if (parsedEnv.isEmpty() || !rt.isConnected(parsedEnv)) {
                flow.update { cur -> if (cur == null || cur.isOffline) cur else cur.copy(isOffline = true) }
            }
        }
    }

    /** [keepsSecond]: a dial that is on its way goes on. */
    internal fun teardownForRedial(rt: LiveGoatCoreClientRuntime, envId: String, reason: String, keepsSecond: Boolean = false) =
        evictManagedSocket(rt, envId, reason, keepsSecond)

    internal fun clearRemoteCardsOwner(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        synchronized(stateLock) {
            val st = stateByRuntime[rt] ?: return
            if (st.remoteCardsOwner == environmentId) st.remoteCardsOwner = null
            if (st.pendingHubHandoff == environmentId) st.pendingHubHandoff = null
        }
    }

    internal fun scheduleHubRemoteCardsHandoff(rt: LiveGoatCoreClientRuntime, newHubId: String) {
        val cleanHub = newHubId.trim()
        if (cleanHub.isNotEmpty()) synchronized(stateLock) { stateFor(rt).pendingHubHandoff = cleanHub }
    }

    internal fun onHubFailoverChanged(rt: LiveGoatCoreClientRuntime, state: RustHubFailoverState) {
        val activeHub = state.activeHubId?.trim()?.takeIf { it.isNotEmpty() } ?: return
        if (rt.hostLookup(activeHub)?.isEnabled == false) return
        val skipInlineHandoff = synchronized(stateLock) {
            val st = stateByRuntime[rt]
            st != null && (activeHub in st.connectingEnvs || st.remoteCardsOwner == activeHub)
        }
        if (rt.attachedSockets.containsKey(activeHub)) {
            if (!skipInlineHandoff) handoffHubRemoteCards(rt, activeHub)
        } else {
            scheduleHubRemoteCardsHandoff(rt, activeHub)
            rt.reconnect.dialFailedOverHub(activeHub, rt.clockMs())
        }
    }

    internal fun handoffHubRemoteCards(rt: LiveGoatCoreClientRuntime, newHubId: String) {
        val cleanHub = newHubId.trim()
        if (cleanHub.isEmpty() || rt.allHostsProvider().firstOrNull { it.environmentId == cleanHub }?.isEnabled == false) return
        val previousOwner = synchronized(stateLock) {
            val st = stateFor(rt)
            st.pendingHubHandoff = null
            st.remoteCardsOwner.also { st.remoteCardsOwner = cleanHub }
        }
        if (previousOwner == cleanHub && rt.rpcCoordinator.subscriptionIdForScope(cleanHub, "ws:cards:$cleanHub") != null) return
        if (previousOwner != null && previousOwner != cleanHub && rt.attachedSockets.containsKey(previousOwner)) {
            rt.firstCards.replaceOpenRequest(previousOwner, includeRemote = false)
        }
        if (rt.attachedSockets.containsKey(cleanHub)) rt.firstCards.replaceOpenRequest(cleanHub, includeRemote = true)
    }

    private fun clearRemoteCardsOwnerIfMatches(rt: LiveGoatCoreClientRuntime, environmentId: String) {
        synchronized(stateLock) { if (stateByRuntime[rt]?.remoteCardsOwner == environmentId) stateByRuntime[rt]?.remoteCardsOwner = null }
    }

    internal fun shouldIncludeRemoteForSocket(rt: LiveGoatCoreClientRuntime, environmentId: String): Boolean =
        evaluateRemoteCardsSlot(rt, environmentId, claimIfAllowed = false)

    private fun evaluateRemoteCardsSlot(rt: LiveGoatCoreClientRuntime, environmentId: String, claimIfAllowed: Boolean): Boolean {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return false
        val hosts = rt.allHostsProvider()
        val enabledIds = hosts.filter { it.isEnabled }.map { it.environmentId }
        if (hosts.isNotEmpty() && cleanEnv !in enabledIds) return false
        val effectiveIds = enabledIds.ifEmpty { hosts.map { it.environmentId } }
        val effectiveActive = rt.activeEnvironmentId?.takeIf { effectiveIds.isEmpty() || it in effectiveIds }

        synchronized(stateLock) {
            val st = stateFor(rt)
            val owner = st.remoteCardsOwner
            if (owner != null) {
                if (rt.attachedSockets.containsKey(owner) && (effectiveIds.isEmpty() || owner in effectiveIds)) return owner == cleanEnv
                st.remoteCardsOwner = null
            }
            val policySaysHub = LiveGoatCoreClientCardsPolicy.shouldIncludeRemoteCards(cleanEnv, effectiveActive, effectiveIds)
            val allowed = policySaysHub || (effectiveActive != null && rt.attachedSockets.containsKey(effectiveActive))
            if (allowed && claimIfAllowed) st.remoteCardsOwner = cleanEnv
            return allowed
        }
    }

    /**
     * [replaceSubscriptions]: the socket is live and already carries its subscriptions. Everything
     * that keeps up with a new id is asked for again, each ending its older copy; other screens keep what they hold.
     */
    fun onHostConnected(
        rt: LiveGoatCoreClientRuntime,
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        replaceSubscriptions: Boolean = false,
    ) {
        val id = attached.environmentId
        val rpcEpoch = rt.rpcCoordinator.attachSocketOrNull(id, attached.socketId) ?: run {
            if (!replaceSubscriptions) rt.firstCards.endConnection(id)
            return
        }
        if (!replaceSubscriptions) rt.fastRecovery.onConnected(id) // Before the first list arrives, which can start a load.
        var promotedDeferredHub = false
        val deferredPreviousOwner = synchronized(stateLock) {
            val st = stateFor(rt)
            st.connectingEnvs.add(id)
            if (st.pendingHubHandoff == id) {
                st.pendingHubHandoff = null
                promotedDeferredHub = true
                st.remoteCardsOwner.also { st.remoteCardsOwner = id }?.takeIf { it != id }
            } else null
        }
        if (!replaceSubscriptions) rt.firstCards.startConnection(id, attached.socketId)
        try {
            if (promotedDeferredHub) rt.reconnect.promoteStandbyHub(id, rt.clockMs()) ?: rt.reconnect.setHomeHostId(id)
            if (deferredPreviousOwner != null && rt.attachedSockets.containsKey(deferredPreviousOwner)) {
                rt.firstCards.replaceOpenRequest(deferredPreviousOwner, includeRemote = false)
            }
            val includeRemoteForSocket = evaluateRemoteCardsSlot(rt, id, claimIfAllowed = true)
            runCatching {
                rt.bridge.offerTransportCapabilitiesWithPing(
                    attached.socketId,
                    "transport-${attached.socketId}",
                    includeZstd = true,
                    includeSchemaBinary = false,
                    includeTerminalBinary = true,
                    includeClientPing = true,
                )
            }
            LiveGoatCoreClientRuntimeRouting.reportPresence(rt, attached)
            rt.frames.botRoster.connect(id, attached.socketId, rt.hostLookup(id)?.label ?: id)

            rt.ensureCardsBaselineHydratedForCursor(id)
            rt.firstCards.cursor(id)?.let { rt.rpcCoordinator.updateSubscriptionCursor(id, "ws:cards:$id", it) }
            for ((scopedKey, _) in rt.threadFlows) {
                rt.frames.threadCursorFor(scopedKey)?.let { rt.rpcCoordinator.updateSubscriptionCursor(id, "thread:$scopedKey", it) }
            }
            // The request that still waits brings the list.
            val leavesHeldCards = replaceSubscriptions && rt.firstCards.isHeld(id)
            val replayed = rt.rpcCoordinator.replaySubscriptionsForEnvironment(id, attached.socketId, rpcEpoch)
            val replayedScopes = HashSet<String>(replayed.size)
            val threadsWithoutPage = ArrayList<String>()
            var cardsSubOk = false
            // Also with the hello already here: the hub can change until the request goes out.
            val waitsForHello = !replaceSubscriptions
            for (sub in replayed) {
                if (sub.scopeId.startsWith("ws:cards:list:") || sub.scopeId.startsWith("ws:cards:page:")) {
                    rt.rpcCoordinator.removeScope(id, sub.scopeId)
                    continue
                }
                val threadScope = sub.scopeId.removePrefix("thread:").takeIf { sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && it != sub.scopeId }
                val carrier = threadScope?.let { rt.threadSubIdsByScopedId[it]?.first }
                if (carrier != null && carrier != id && rt.attachedSockets.containsKey(carrier)) {
                    rt.rpcCoordinator.removeScope(id, sub.scopeId) // It lives on another connection now.
                    continue
                }
                // Its messages come first, as when it is opened. The live subscription follows once they are there.
                if (!replaceSubscriptions && threadScope != null && rt.screenThreads[threadScope] == true && rt.outboxSync.needsPage(threadScope)) {
                    rt.rpcCoordinator.removeScope(id, sub.scopeId)
                    // A connection that takes the place of a working one leaves these, and the thread would count as subscribed.
                    rt.subscribedThreads.remove(threadScope)
                    rt.threadSubIdsByScopedId.remove(threadScope)
                    threadsWithoutPage += threadScope
                    continue
                }
                if (sub.scopeId.isNotBlank()) replayedScopes.add(sub.scopeId)
                if (replaceSubscriptions && !isSharedScope(sub.scopeId, id) && !followsNewIds(sub.topic)) continue
                val isMainCardsScope = sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS && (sub.scopeId.isBlank() || sub.scopeId == "ws:cards:$id")
                if (isMainCardsScope && leavesHeldCards) continue
                if (isMainCardsScope && waitsForHello) {
                    rt.rpcCoordinator.removeScope(id, sub.scopeId)
                    continue
                }
                val effectiveCursor = if (isMainCardsScope) rt.firstCards.cursor(id) else sub.cursor
                val effectiveParamsJson = if (sub.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS) {
                    rt.firstCards.params(id, effectiveCursor, includeRemoteForSocket, sub.paramsJson)
                        .put("includeRemote", includeRemoteForSocket).toString()
                } else sub.paramsJson
                val fallbackId = sub.subscriptionId ?: sub.scopeId.ifBlank { "${sub.topic}:$id" }
                val chatScope = sub.scopeId.removePrefix(LiveGoatCoreClientRuntime.BOT_THREAD_SCOPE).takeIf { it != sub.scopeId }
                (threadScope ?: chatScope)?.let { rt.frames.coverage.subscribes(it, hasCursor = effectiveCursor != null) }
                val olderId = if (replaceSubscriptions) rt.rpcCoordinator.subscriptionIdForScope(id, sub.scopeId) else null
                val dispatchedSubId = rt.sendSubscriptionFrame(attached, sub.scopeId, sub.topic, effectiveParamsJson, effectiveCursor, fallbackId)
                if (olderId != null && dispatchedSubId != null && olderId != dispatchedSubId) {
                    if (isMainCardsScope) rt.firstCards.noteEnded(id, olderId)
                    runCatching { rt.bridge.unsubscribeStream(attached.socketId, olderId, true) }
                }
                if (dispatchedSubId != null) {
                    if (isMainCardsScope) cardsSubOk = true
                    if (chatScope != null) rt.frames.coverage.continueFilling(chatScope)
                    if (threadScope != null) {
                        rt.subscribedThreads.add(threadScope)
                        rt.threadSubIdsByScopedId[threadScope] = id to dispatchedSubId
                        rt.outboxSync.openLoader.attach(rt)
                        rt.frames.coverage.continueFilling(threadScope)
                        if (rt.outboxSync.needsPage(threadScope)) rt.scope.launch { rt.outboxSync.loadThreadPage(threadScope) }
                    }
                }
            }
            if ("ws:cards:$id" !in replayedScopes && !waitsForHello && !leavesHeldCards) {
                cardsSubOk = rt.firstCards.send(id, includeRemoteForSocket) || cardsSubOk
            }
            for ((prefix, topic) in INITIAL_HOST_TOPICS) {
                val scopeId = "$prefix:$id"
                if (scopeId !in replayedScopes) rt.subscribeOnHost(scopeId, id, topic, null)
            }
            threadsWithoutPage.forEach { rt.ensureThreadSubscribed(HostScopedThreadId.parse(it, id), loadInitialPage = true) }
            for ((scopedKey, flow) in rt.threadFlows) {
                val parsed = HostScopedThreadId.parse(scopedKey, id)
                val parsedEnv = parsed.environmentId
                val online = parsedEnv.isNotEmpty() && rt.isConnected(parsedEnv)
                flow.update { cur -> if (cur == null || cur.isOffline == !online) cur else cur.copy(isOffline = !online) }
                val isObserved = flow.subscriptionCount.value > 0
                val (transportEnv, _) = LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(rt, parsedEnv)
                if (online && isObserved && (parsedEnv == id || transportEnv == id) &&
                    (rt.outboxSync.needsPage(scopedKey) || (rt.screenThreads[scopedKey] == true && scopedKey !in rt.subscribedThreads))
                ) {
                    rt.ensureThreadSubscribed(parsed, loadInitialPage = true)
                }
            }
            for ((activeEnv, activeRawTid) in rt.activeThreadIdsByEnv.entries.copyWhileShared()) {
                if (activeRawTid.isBlank()) continue
                val (transportEnv, _) = LiveGoatCoreClientRuntimeRouting.resolveTransportAndMachine(rt, activeEnv)
                if ((activeEnv == id || transportEnv == id) && rt.isConnected(activeEnv)) {
                    rt.ensureThreadSubscribed(HostScopedThreadId(activeEnv, activeRawTid), loadInitialPage = true)
                }
            }
            rt.threadRetry.onConnected(attached)
            if (waitsForHello) rt.firstCards.hold(id, attached.socketId)
            else if (!leavesHeldCards) rt.firstCards.limitRosterWait(id, attached.socketId, isSent = cardsSubOk)
            val outboxGen = rt.monotonicOutboxGeneration(id, attached.attachmentEpoch)
            rt.scope.launch {
                rt.outboxSync.refreshInboxItems()
                rt.bridge.onOutboxSocketReconnected(id, outboxGen, rt.clockMs())
                rt.outboxSync.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
            }
        } finally {
            if (!replaceSubscriptions) rt.firstCards.finishConnection(id, attached.socketId)
            synchronized(stateLock) { stateByRuntime[rt]?.connectingEnvs?.remove(id) }
        }
    }

    /** Screens that keep up with a new subscription id: they look it up, or the coordinator translates it. */
    private fun followsNewIds(topic: String): Boolean =
        topic in LiveGoatCoreClientRuntime.SCREEN_TOPICS || topic in LiveHostRpcSessionCoordinator.FIRST_ID_TOPICS

    private fun isSharedScope(scopeId: String, environmentId: String): Boolean =
        scopeId.startsWith("thread:") || scopeId.startsWith("ws:providers:remote:") || scopeId == "ws:cards:$environmentId" ||
            INITIAL_HOST_TOPICS.any { (prefix, _) -> scopeId == "$prefix:$environmentId" }
}
