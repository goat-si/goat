package si.goat.mobile.core.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.models.GoatCoreLog
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.ContinuationInterceptor
import kotlin.coroutines.coroutineContext

/**
 * Reconnect, backoff, circuit-breaker, quiet-keepalive, and 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2`
 * governor coordinator for [LiveGoatCoreClientRuntime], delegating directly to Rust
 * `SupervisorHandle` via [DirectSupervisorUniFfi] (zero reflection).
 */
internal class LiveGoatCoreClientReconnect(
    private val scope: CoroutineScope,
    private val hostLookup: (String) -> PersistedPairedHost?,
    private val allHostsProvider: () -> List<PersistedPairedHost>,
    private val isConnected: (String) -> Boolean,
    private val hasPendingSocket: (String) -> Boolean,
    private val reconnectHost: (PersistedPairedHost) -> Unit,
    @Suppress("UNUSED_PARAMETER")
    private val baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
    @Suppress("UNUSED_PARAMETER")
    private val maxDelayMs: Long = DEFAULT_MAX_DELAY_MS,
    private val dialLock: (String) -> Any = { it },
    @Suppress("UNUSED_PARAMETER")
    private val jitterMsProvider: (environmentId: String, rawDelayMs: Long) -> Long = { _, _ -> 0L },
    private val staggerWaveSize: Int = DEFAULT_STAGGER_WAVE_SIZE,
    private val staggerWaveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS,
    private val activeEnvironmentIdProvider: () -> String? = { null },
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val keepaliveIntervalMs: Long = DEFAULT_KEEPALIVE_INTERVAL_MS,
    private val circuitFailureThreshold: Int = DEFAULT_CIRCUIT_FAILURE_THRESHOLD,
    private val circuitCooldownMs: Long = DEFAULT_CIRCUIT_COOLDOWN_MS,
    rngSeed: Long = nextRngSeed(),
) {
    internal data class SocketMonitor(
        val environmentId: String,
        val isDirectLan: Boolean,
        val isSameSocketConnected: () -> Boolean,
        val lastInboundMsProvider: () -> Long,
        val onSendKeepalivePing: () -> String?,
        val onPongReceived: (String) -> Unit,
        val onKeepaliveTimeout: () -> Unit,
        val onKeepaliveSendFailed: () -> Unit,
        val onDirectEvicted: (SupervisorEvictionKind) -> Unit,
    )

    private val supervisor: SupervisorFleetBinding = DirectSupervisorUniFfi.create(
        SupervisorFleetConfig(
            maxActiveSockets = MAX_ACTIVE_MOBILE_SOCKETS,
            keepaliveIntervalMs = keepaliveIntervalMs,
            circuitFailureThreshold = circuitFailureThreshold,
            circuitCooldownMs = circuitCooldownMs,
            rngSeed = rngSeed,
        ),
    )

    private val userDisconnectedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val revokedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val reconnectJobs = ConcurrentHashMap<String, Job>()
    private val socketMonitors = ConcurrentHashMap<String, SocketMonitor>()
    private val lastSyncedInboundByEnv = ConcurrentHashMap<String, Long>()
    private val activeProbeSubIdByEnv = ConcurrentHashMap<String, String>()
    private val awaitingPongDeadlineByEnv = ConcurrentHashMap<String, Long>()
    private val directIdleDeadlineByEnv = ConcurrentHashMap<String, Long>()
    private val tickerLock = Any()

    @Volatile private var fleetTickerJob: Job? = null
    @Volatile private var foreground = true
    @Volatile private var homeHostId: String? = null
    @Volatile private var lastFocusedEnvId: String? = null
    @Volatile private var boundClockMs: (() -> Long)? = null

    fun bindClock(clock: () -> Long) {
        boundClockMs = clock
    }

    internal fun nowMs(): Long = boundClockMs?.invoke() ?: clockMs()

    internal fun isForeground(): Boolean = foreground

    internal fun activeSupervisorSocketCount(): Int = supervisor.activeSocketCount()

    internal fun supervisorState(environmentId: String): SupervisorHostState =
        supervisor.hostState(environmentId)

    internal fun hasActiveKeepaliveMonitor(): Boolean = fleetTickerJob?.isActive == true

    internal fun currentHomeHostId(): String? = homeHostId

    /** Explicitly promotes [environmentId] to Home Hub in the reconnect/supervisor governor (iOS seq 818 parity). */
    internal fun setHomeHostId(environmentId: String?) {
        val clean = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        homeHostId = clean
        if (clean != null) {
            directIdleDeadlineByEnv.remove(clean)
        }
        syncCatalog(preferredHomeId = clean, skipCloseForEnvId = clean)
        if (clean != null && isConnected(clean)) {
            supervisor.onSocketConnected(clean, nowMs())
        }
    }

    private fun syncCatalog(
        preferredHomeId: String? = null,
        skipCloseForEnvId: String? = null,
    ): List<SupervisorAction> {
        val hosts = allHostsProvider()
        val resolvedHome = homeHostId
            ?.takeIf { id -> hosts.isEmpty() || hosts.any { it.environmentId == id && it.isEnabled } }
            ?: preferredHomeId?.takeIf { id -> id.isNotBlank() && (hosts.isEmpty() || hosts.any { it.environmentId == id && it.isEnabled }) }
            ?: activeEnvironmentIdProvider()?.takeIf { id -> id.isNotBlank() && (hosts.isEmpty() || hosts.any { it.environmentId == id && it.isEnabled }) }
            ?: hosts.firstOrNull { it.isEnabled }?.environmentId
        if (resolvedHome != homeHostId) {
            homeHostId = resolvedHome
        }
        val specs = hosts.map { h ->
            SupervisorHostSpec(
                environmentId = h.environmentId,
                displayName = h.label,
                isHub = h.environmentId == resolvedHome,
                enabled = h.isEnabled,
                isDirectLan = h.routeKind == ConnectionRouteKind.DIRECT_LAN ||
                    h.routeKind == ConnectionRouteKind.TAILSCALE,
            )
        }
        val actions = supervisor.syncCatalog(specs, homeHostId)
        dispatchSupervisorActions(actions, nowMs(), skipCloseForEnvId = skipCloseForEnvId)
        return actions
    }

    /**
     * Central fleet-wide action dispatcher (P0-2 + P1-4c): ensures NO emitted `SendKeepalivePing`,
     * `ProbeSocket`, or `CloseSocket` command for ANY environment is dropped or stolen across hosts.
     */
    private fun dispatchSupervisorActions(
        actions: List<SupervisorAction>,
        nowMs: Long,
        skipCloseForEnvId: String? = null,
    ) {
        for (action in actions) {
            when (action) {
                is SupervisorAction.SendKeepalivePing -> handleKeepalivePrompt(action.environmentId, nowMs)
                is SupervisorAction.ProbeSocket -> handleKeepalivePrompt(action.environmentId, nowMs)
                is SupervisorAction.CloseSocket -> {
                    val envId = action.environmentId
                    if (skipCloseForEnvId != null && envId == skipCloseForEnvId &&
                        action.reason == SupervisorEvictionKind.REPLACED
                    ) {
                        continue
                    }
                    activeProbeSubIdByEnv.remove(envId)
                    awaitingPongDeadlineByEnv.remove(envId)
                    directIdleDeadlineByEnv.remove(envId)
                    val monitor = socketMonitors.remove(envId)
                    if (monitor != null && monitor.isSameSocketConnected()) {
                        if (action.reason == SupervisorEvictionKind.KEEPALIVE_TIMEOUT) {
                            monitor.onKeepaliveTimeout()
                        } else {
                            monitor.onDirectEvicted(action.reason)
                        }
                    }
                }
                is SupervisorAction.DialSocket -> Unit
            }
        }
    }

    private fun handleKeepalivePrompt(envId: String, nowMs: Long) {
        val monitor = socketMonitors[envId] ?: return
        if (!monitor.isSameSocketConnected()) {
            unregisterKeepaliveMonitor(envId)
            return
        }
        val probeSubId = monitor.onSendKeepalivePing()
        if (probeSubId == null) {
            // Send failure: Rust is still Connected (only emitted SendKeepalivePing), so use
            // onKeepaliveSendFailed -> scheduleBackoffIfEligible -> onSocketClosed (P1-3).
            unregisterKeepaliveMonitor(envId)
            monitor.onKeepaliveSendFailed()
            return
        }
        activeProbeSubIdByEnv[envId] = probeSubId
        awaitingPongDeadlineByEnv[envId] = nowMs + DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS
    }

    fun setForeground(active: Boolean) {
        foreground = active
        val now = nowMs()
        if (!active) {
            reconnectJobs.keys.toList().forEach(::cancelPendingTimer)
            stopFleetTicker()
            awaitingPongDeadlineByEnv.clear()
            activeProbeSubIdByEnv.clear()
        }
        val actions = supervisor.setForeground(active, now)
        dispatchSupervisorActions(actions, now)
        if (active) {
            // Re-arm timers for any restored 4430/CircuitOpen deadlines & restart fleet keepalive (P1-1, P1-4a).
            for (host in allHostsProvider()) {
                val id = host.environmentId
                val st = supervisor.hostState(id)
                if ((st is SupervisorHostState.CircuitOpen && st.cooldownUntilMs > now) ||
                    (st is SupervisorHostState.Backoff && st.lastError == "ERR_PEN_OVER_CAP" && st.retryAtMs > now)
                ) {
                    if (!hasPendingTimer(id) && eligible(id, supersedePending = false)) {
                        scheduleFromSupervisorState(id, st, now)
                    }
                }
            }
            if (socketMonitors.isNotEmpty()) {
                ensureFleetTickerRunning()
            }
        }
    }

    private fun eligible(id: String, supersedePending: Boolean = true): Boolean =
        foreground &&
            hostLookup(id)?.isEnabled == true &&
            !isConnected(id) &&
            !isRevoked(id) &&
            !isUserDisconnected(id) &&
            (supersedePending || !hasPendingSocket(id))

    private fun retry(id: String, supersedePending: Boolean = true) = synchronized(dialLock(id)) {
        val host = hostLookup(id)?.takeIf { it.isEnabled } ?: return
        if (!eligible(id, supersedePending)) return
        try {
            reconnectHost(host)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            GoatCoreLog.w("Automatic reconnect failed")
            scheduleBackoffIfEligible(id)
        }
    }

    fun markUserDisconnected(environmentId: String) = synchronized(dialLock(environmentId)) {
        userDisconnectedEnvs.add(environmentId)
        cancelPendingTimer(environmentId)
        unregisterKeepaliveMonitor(environmentId)
        supervisor.requestDisconnect(environmentId)
    }

    fun clearUserDisconnected(environmentId: String) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        cancelPendingTimer(environmentId)
        supervisor.clearHostForManualRetry(environmentId)
        syncCatalog()
    }

    fun markRevoked(environmentId: String) {
        revokedEnvs.add(environmentId)
        cancelPendingTimer(environmentId)
        unregisterKeepaliveMonitor(environmentId)
        supervisor.revokeHost(environmentId)
    }

    fun isRevoked(environmentId: String): Boolean =
        revokedEnvs.contains(environmentId) || supervisor.isRevoked(environmentId)

    fun isUserDisconnected(environmentId: String): Boolean = userDisconnectedEnvs.contains(environmentId)

    /**
     * Reserves a slot in Rust `SupervisorHandle` before opening a Pen socket, enforcing
     * 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2` (Home Hub + at most 1 ephemeral on-demand Direct peer).
     * Never dials >2 hosts on a 21..100-machine fleet startup sweep; evicts any older Direct peer
     * when a new remote machine is explicitly demanded.
     */
    fun reserveSlotForDial(
        environmentId: String,
        isExplicitDemand: Boolean,
        nowMs: Long = nowMs(),
    ): DialSlotDecision {
        if (hostLookup(environmentId)?.isEnabled == false) {
            return DialSlotDecision(permitted = false)
        }
        val hosts = allHostsProvider()
        syncCatalog(preferredHomeId = if (isExplicitDemand) environmentId else null)
        val home = homeHostId
        val isHome = home == null || home == environmentId
        if (!isHome && !isExplicitDemand && hosts.size > MAX_ACTIVE_MOBILE_SOCKETS) {
            return DialSlotDecision(permitted = false)
        }
        if (isExplicitDemand) {
            lastFocusedEnvId = environmentId
            val focusActions = supervisor.focusHost(environmentId, nowMs)
            dispatchSupervisorActions(focusActions, nowMs)
        }
        val stateBefore = supervisor.hostState(environmentId)
        if ((stateBefore is SupervisorHostState.CircuitOpen && stateBefore.cooldownUntilMs > nowMs) ||
            (stateBefore is SupervisorHostState.Backoff &&
                stateBefore.lastError == "ERR_PEN_OVER_CAP" &&
                stateBefore.retryAtMs > nowMs)
        ) {
            return DialSlotDecision(permitted = false)
        }
        val actions = supervisor.requestConnect(environmentId, nowMs)
        val evicted = actions
            .filterIsInstance<SupervisorAction.CloseSocket>()
            .map { it.environmentId }
            .filter { it != environmentId }
            .distinct()
        evicted.forEach { evEnv ->
            cancelPendingTimer(evEnv)
            unregisterKeepaliveMonitor(evEnv)
        }
        val dialed = actions.any { it is SupervisorAction.DialSocket && it.environmentId == environmentId }
        return DialSlotDecision(
            permitted = dialed || supervisor.hostState(environmentId) is SupervisorHostState.Connected,
            evictedEnvironmentIds = evicted,
        )
    }

    /**
     * Records socket connection in Rust `SupervisorHandle` WITHOUT wiping the backoff attempt
     * counter (enforcing the `>= 30s` healthy-uptime reset gate against flapping!).
     */
    fun onConnected(environmentId: String, nowMs: Long = nowMs(), managedByDial: Boolean = true) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        cancelPendingTimer(environmentId)
        syncCatalog()
        val actions = supervisor.onSocketConnected(environmentId, nowMs)
        if (managedByDial) {
            dispatchSupervisorActions(actions, nowMs)
        }
    }

    fun onSocketActivity(environmentId: String, nowMs: Long = nowMs()): Boolean =
        supervisor.onSocketActivity(environmentId, nowMs)

    fun focusHost(environmentId: String?, nowMs: Long = nowMs()): List<SupervisorAction> {
        lastFocusedEnvId = environmentId
        val actions = supervisor.focusHost(environmentId, nowMs)
        dispatchSupervisorActions(actions, nowMs)
        return actions
    }

    fun tickSupervisor(nowMs: Long = nowMs()): List<SupervisorAction> {
        val actions = supervisor.tick(nowMs)
        dispatchSupervisorActions(actions, nowMs)
        return actions
    }

    /** Cancels any sleeping backoff timer without wiping supervisor backoff attempt state. */
    fun cancelPendingTimer(environmentId: String) {
        reconnectJobs.remove(environmentId)?.cancel()
    }

    fun unregisterKeepaliveMonitor(environmentId: String) {
        socketMonitors.remove(environmentId)
        lastSyncedInboundByEnv.remove(environmentId)
        activeProbeSubIdByEnv.remove(environmentId)
        awaitingPongDeadlineByEnv.remove(environmentId)
        directIdleDeadlineByEnv.remove(environmentId)
        if (socketMonitors.isEmpty()) stopFleetTicker()
    }

    fun cancelKeepaliveMonitor(environmentId: String) = unregisterKeepaliveMonitor(environmentId)

    private fun stopFleetTicker() = synchronized(tickerLock) {
        fleetTickerJob?.cancel()
        fleetTickerJob = null
    }

    /** Cancels any pending timer AND resets manual backoff state for explicit user retry/disconnect. */
    fun resetBackoff(environmentId: String) {
        cancelPendingTimer(environmentId)
        supervisor.clearHostForManualRetry(environmentId)
    }

    fun hasPendingTimer(environmentId: String): Boolean =
        reconnectJobs[environmentId]?.isActive == true

    fun scheduleBackoffIfEligible(
        environmentId: String,
        closeCode: Int? = null,
        reason: String = "transport_closed",
        nowMs: Long = nowMs(),
    ) {
        if (!eligible(environmentId)) return
        if (isConnected(environmentId) || hasPendingSocket(environmentId)) return
        if (hasPendingTimer(environmentId)) return
        if (hostLookup(environmentId) == null) return

        syncCatalog()
        val nextState = supervisor.onSocketClosed(environmentId, closeCode, reason, nowMs)
        scheduleFromSupervisorState(environmentId, nextState, nowMs)
    }

    fun scheduleBackoffFromSupervisorState(environmentId: String, nowMs: Long = nowMs()) {
        if (!eligible(environmentId)) return
        if (isConnected(environmentId) || hasPendingSocket(environmentId)) return
        if (hasPendingTimer(environmentId)) return
        if (hostLookup(environmentId) == null) return

        scheduleFromSupervisorState(environmentId, supervisor.hostState(environmentId), nowMs)
    }

    private fun scheduleFromSupervisorState(
        environmentId: String,
        state: SupervisorHostState,
        nowMs: Long,
    ) {
        val (delayMs, attemptLabel) = when (state) {
            is SupervisorHostState.Backoff -> (state.retryAtMs - nowMs).coerceAtLeast(0L) to "attempt=${state.attempt}"
            is SupervisorHostState.CircuitOpen ->
                (state.cooldownUntilMs - nowMs).coerceAtLeast(0L) to "circuit_open(${state.consecutiveFailures})"
            else -> return
        }
        reconnectJobs.remove(environmentId)?.cancel()
        val job = scope.launch {
            delay(delayMs)
            coroutineContext[Job]?.let { currentJob ->
                reconnectJobs.remove(environmentId, currentJob)
            }
            if (isConnected(environmentId) ||
                hasPendingSocket(environmentId) ||
                userDisconnectedEnvs.contains(environmentId) ||
                revokedEnvs.contains(environmentId) ||
                hostLookup(environmentId)?.isEnabled != true ||
                !foreground
            ) {
                return@launch
            }
            val wakeNow = nowMs()
            val actions = supervisor.tick(wakeNow)
            dispatchSupervisorActions(actions, wakeNow)
            if (hostLookup(environmentId) != null) {
                GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId $attemptLabel delayMs=$delayMs")
            }
            retry(environmentId, supersedePending = false)
        }
        reconnectJobs[environmentId] = job
        if (!foreground) cancelPendingTimer(environmentId)
    }

    /**
     * Registers a connected socket on the single fleet-wide foreground keepalive & Direct-peer
     * eviction ticker (P0-2, P1-1, P1-2, P1-3).
     */
    fun registerKeepaliveMonitor(monitor: SocketMonitor) {
        val envId = monitor.environmentId
        val now = nowMs()
        socketMonitors[envId] = monitor
        lastSyncedInboundByEnv[envId] = monitor.lastInboundMsProvider()
        activeProbeSubIdByEnv.remove(envId)
        awaitingPongDeadlineByEnv.remove(envId)
        if (envId != homeHostId) {
            val idleMs = if (monitor.isDirectLan) DIRECT_LAN_IDLE_CLOSE_MS else DIRECT_RELAY_IDLE_CLOSE_MS
            directIdleDeadlineByEnv[envId] = now + idleMs
        } else {
            directIdleDeadlineByEnv.remove(envId)
        }
        if (foreground) {
            ensureFleetTickerRunning()
        }
    }

    private fun ensureFleetTickerRunning() = synchronized(tickerLock) {
        if (!foreground || socketMonitors.isEmpty()) return
        if (fleetTickerJob?.isActive == true) return
        val isTestDispatcher = scope.coroutineContext[ContinuationInterceptor]
            ?.javaClass?.name?.contains("TestDispatcher") == true
        fleetTickerJob = scope.launch {
            while (isActive && foreground && socketMonitors.isNotEmpty()) {
                val loopStart = nowMs()
                syncMonitorsAndFocus(loopStart)
                if (socketMonitors.isEmpty()) break

                val waitMs = computeNextFleetWakeMs(loopStart)
                delay(waitMs)
                if (!isActive || !foreground || socketMonitors.isEmpty()) break

                val afterDelay = nowMs()
                // Frozen or wall clock under TestDispatcher advancing virtual time: exit instead of spinning advanceUntilIdle().
                if (isTestDispatcher && (afterDelay - loopStart) < (waitMs / 2L).coerceAtLeast(1L)) {
                    break
                }

                syncMonitorsAndFocus(afterDelay)
                evictExpiredDirectIdlePeers(afterDelay)
                if (socketMonitors.isEmpty()) break

                val actions = supervisor.tick(afterDelay)
                dispatchSupervisorActions(actions, afterDelay)
            }
        }
    }

    private fun syncMonitorsAndFocus(now: Long) {
        val activeEnv = activeEnvironmentIdProvider()?.takeIf { it.isNotBlank() }
        if (activeEnv != null && activeEnv != lastFocusedEnvId) {
            lastFocusedEnvId = activeEnv
            val focusActions = supervisor.focusHost(activeEnv, now)
            dispatchSupervisorActions(focusActions, now)
        }
        for ((envId, monitor) in socketMonitors.entries.toList()) {
            if (!monitor.isSameSocketConnected()) {
                unregisterKeepaliveMonitor(envId)
                continue
            }
            val latestInbound = monitor.lastInboundMsProvider()
            val prevInbound = lastSyncedInboundByEnv[envId] ?: 0L
            if (latestInbound > prevInbound) {
                lastSyncedInboundByEnv[envId] = latestInbound
                val hadOutstandingKeepalive = activeProbeSubIdByEnv.remove(envId)
                awaitingPongDeadlineByEnv.remove(envId)
                supervisor.onSocketActivity(envId, latestInbound)
                if (hadOutstandingKeepalive != null) {
                    // Keepalive pong proves liveness, NOT application activity: do NOT extend Direct idle (P1-2b).
                    monitor.onPongReceived(hadOutstandingKeepalive)
                } else if (envId != homeHostId) {
                    val idleMs = if (monitor.isDirectLan) DIRECT_LAN_IDLE_CLOSE_MS else DIRECT_RELAY_IDLE_CLOSE_MS
                    directIdleDeadlineByEnv[envId] = latestInbound + idleMs
                }
            }
        }
    }

    private fun evictExpiredDirectIdlePeers(now: Long) {
        for ((envId, deadline) in directIdleDeadlineByEnv.entries.toList()) {
            if (envId == homeHostId || now < deadline) continue
            val monitor = socketMonitors[envId] ?: continue
            if (!monitor.isSameSocketConnected()) {
                unregisterKeepaliveMonitor(envId)
                continue
            }
            unregisterKeepaliveMonitor(envId)
            supervisor.requestDisconnect(envId)
            monitor.onDirectEvicted(SupervisorEvictionKind.IDLE)
        }
    }

    private fun computeNextFleetWakeMs(now: Long): Long {
        var minWait = keepaliveIntervalMs
        var hasDirectPeer = false
        for ((envId, _) in socketMonitors.entries) {
            if (envId != homeHostId) hasDirectPeer = true
            val pongDeadline = awaitingPongDeadlineByEnv[envId]
            if (pongDeadline != null) {
                minWait = minOf(minWait, (pongDeadline - now).coerceAtLeast(1L))
            } else {
                val lastInbound = lastSyncedInboundByEnv[envId] ?: now
                val elapsed = (now - lastInbound).coerceAtLeast(0L)
                minWait = minOf(minWait, (keepaliveIntervalMs - elapsed).coerceAtLeast(1L))
            }
            val idleDeadline = directIdleDeadlineByEnv[envId]
            if (idleDeadline != null) {
                minWait = minOf(minWait, (idleDeadline - now).coerceAtLeast(1L))
            }
        }
        // Only while an ephemeral Direct peer is open, step at <= 5s so returning focus to Home
        // triggers 15s SwitchGrace promptly (Home-only stays at full 45s quiet keepalive!).
        if (hasDirectPeer) {
            minWait = minOf(minWait, DIRECT_MONITOR_STEP_MS)
        }
        return minWait.coerceAtLeast(1L)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) {
        if (!foreground) return
        val now = nowMs()
        syncCatalog()
        if (reason == "network") {
            val netActions = supervisor.onNetworkPathChanged(now)
            dispatchSupervisorActions(netActions, now)
        }
        val activeId = activeEnvironmentIdProvider()?.trim()?.takeIf { it.isNotEmpty() }
        val homeId = homeHostId
        val eligibleHosts = allHostsProvider()
            .filter { it.isEnabled }
            .map { it.environmentId }
            .filter { eligible(it, supersedePending) }
            .sortedWith(
                compareByDescending<String> { it == homeId }
                    .thenByDescending { it == activeId },
            )
            .take(MAX_ACTIVE_MOBILE_SOCKETS)
        if (eligibleHosts.isEmpty()) return
        GoatCoreLog.i("Immediate Pen reconnect triggered reason=$reason hosts=${eligibleHosts.size}")
        val waveSize = staggerWaveSize.coerceAtLeast(1)
        eligibleHosts.forEachIndexed { index, id ->
            val st = supervisor.hostState(id)
            val blockedByOverCap = st is SupervisorHostState.Backoff &&
                st.lastError == "ERR_PEN_OVER_CAP" &&
                st.retryAtMs > now
            val blockedByCircuit = st is SupervisorHostState.CircuitOpen && st.cooldownUntilMs > now
            if (blockedByOverCap || blockedByCircuit) {
                if (!hasPendingTimer(id)) scheduleFromSupervisorState(id, st, now)
                return@forEachIndexed
            }
            cancelPendingTimer(id)
            val staggerDelayMs = computeWaveStaggerDelayMs(index, waveSize, staggerWaveDelayMs)
            if (staggerDelayMs <= 0L) {
                scope.launch { retry(id, supersedePending) }
            } else {
                val job = scope.launch {
                    delay(staggerDelayMs)
                    coroutineContext[Job]?.let { currentJob ->
                        reconnectJobs.remove(id, currentJob)
                    }
                    if (!eligible(id, supersedePending)) return@launch
                    retry(id, supersedePending)
                }
                reconnectJobs[id] = job
                if (!foreground) cancelPendingTimer(id)
            }
        }
    }

    companion object {
        const val MAX_ACTIVE_MOBILE_SOCKETS: Int = 2
        const val DEFAULT_BASE_DELAY_MS: Long = 1_000L
        const val DEFAULT_MAX_DELAY_MS: Long = 30_000L
        const val SUPERVISOR_BASE_DELAY_MS: Long = 300L
        const val SUPERVISOR_MAX_DELAY_MS: Long = 30_000L
        const val SUPERVISOR_HEALTHY_RESET_MS: Long = 30_000L
        const val WS_CLOSE_OVER_CAP: Int = 4430
        const val OVER_CAP_FLOOR_MS: Long = 60_000L
        const val DEFAULT_CIRCUIT_FAILURE_THRESHOLD: Int = 5
        const val DEFAULT_CIRCUIT_COOLDOWN_MS: Long = 60_000L
        const val DEFAULT_KEEPALIVE_INTERVAL_MS: Long = 45_000L
        const val DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS: Long = 10_000L
        const val QUIET_RESUME_MS: Long = 5_000L
        const val DIRECT_RELAY_IDLE_CLOSE_MS: Long = 60_000L
        const val DIRECT_LAN_IDLE_CLOSE_MS: Long = 300_000L
        const val DIRECT_SWITCH_GRACE_MS: Long = 15_000L
        const val DIRECT_BACKGROUND_CLOSE_MS: Long = 30_000L
        const val MOBILE_RESUME_SETTLE_MS: Long = 3_000L
        const val DIRECT_MONITOR_STEP_MS: Long = 5_000L
        const val DEFAULT_STAGGER_WAVE_SIZE: Int = 4
        const val DEFAULT_STAGGER_WAVE_DELAY_MS: Long = 120L

        private val seedCounter = AtomicLong(0x60A7_2026_1A1A_0001L)

        internal fun nextRngSeed(): Long =
            seedCounter.getAndAdd(0x9E37_79B9_7F4A_7C15UL.toLong())

        internal fun computeBackoffDelayMs(
            attempt: Int,
            baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
            maxDelayMs: Long = DEFAULT_MAX_DELAY_MS,
        ): Long {
            val shift = (attempt - 1).coerceIn(0, 5)
            val raw = baseDelayMs.coerceAtLeast(10L) shl shift
            return raw.coerceAtMost(maxDelayMs.coerceAtLeast(baseDelayMs))
        }

        internal fun computeWaveStaggerDelayMs(
            index: Int,
            waveSize: Int = DEFAULT_STAGGER_WAVE_SIZE,
            waveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS,
        ): Long {
            if (index < waveSize || waveDelayMs <= 0L) return 0L
            val waveIndex = index / waveSize
            val intraWaveSlot = index % waveSize
            return waveIndex * waveDelayMs + intraWaveSlot * 15L
        }
    }
}
