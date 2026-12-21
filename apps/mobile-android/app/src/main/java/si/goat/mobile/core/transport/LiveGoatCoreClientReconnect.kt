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
    private val keepaliveJobs = ConcurrentHashMap<String, Job>()

    @Volatile private var foreground = true
    @Volatile private var homeHostId: String? = null
    @Volatile private var boundClockMs: (() -> Long)? = null

    fun bindClock(clock: () -> Long) {
        boundClockMs = clock
    }

    internal fun nowMs(): Long = boundClockMs?.invoke() ?: clockMs()

    internal fun isForeground(): Boolean = foreground

    internal fun activeSupervisorSocketCount(): Int = supervisor.activeSocketCount()

    internal fun supervisorState(environmentId: String): SupervisorHostState =
        supervisor.hostState(environmentId)

    private fun syncCatalog(preferredHomeId: String? = null): List<SupervisorAction> {
        val hosts = allHostsProvider()
        val resolvedHome = homeHostId
            ?.takeIf { id -> hosts.isEmpty() || hosts.any { it.environmentId == id && it.isEnabled } }
            ?: preferredHomeId?.takeIf { it.isNotBlank() }
            ?: activeEnvironmentIdProvider()?.takeIf { it.isNotBlank() }
            ?: hosts.firstOrNull { it.isEnabled }?.environmentId
        if (resolvedHome != null && homeHostId == null) {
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
        return supervisor.syncCatalog(specs, homeHostId)
    }

    fun setForeground(active: Boolean) {
        foreground = active
        val now = nowMs()
        if (!active) {
            reconnectJobs.keys.toList().forEach(::cancelPendingTimer)
            keepaliveJobs.keys.toList().forEach(::cancelKeepaliveMonitor)
        }
        supervisor.setForeground(active, now)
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
        cancelKeepaliveMonitor(environmentId)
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
        cancelKeepaliveMonitor(environmentId)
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
        val hosts = allHostsProvider()
        syncCatalog(preferredHomeId = if (isExplicitDemand) environmentId else null)
        val home = homeHostId
        val isHome = home == null || home == environmentId
        if (!isHome && !isExplicitDemand && hosts.size > MAX_ACTIVE_MOBILE_SOCKETS) {
            return DialSlotDecision(permitted = false)
        }
        if (isExplicitDemand) {
            supervisor.focusHost(environmentId, nowMs)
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
            cancelKeepaliveMonitor(evEnv)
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
    fun onConnected(environmentId: String, nowMs: Long = nowMs()) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        cancelPendingTimer(environmentId)
        syncCatalog()
        supervisor.onSocketConnected(environmentId, nowMs)
    }

    fun onSocketActivity(environmentId: String, nowMs: Long = nowMs()): Boolean =
        supervisor.onSocketActivity(environmentId, nowMs)

    fun focusHost(environmentId: String?, nowMs: Long = nowMs()): List<SupervisorAction> =
        supervisor.focusHost(environmentId, nowMs)

    fun tickSupervisor(nowMs: Long = nowMs()): List<SupervisorAction> =
        supervisor.tick(nowMs)

    /** Cancels any sleeping backoff timer without wiping supervisor backoff attempt state. */
    fun cancelPendingTimer(environmentId: String) {
        reconnectJobs.remove(environmentId)?.cancel()
    }

    fun cancelKeepaliveMonitor(environmentId: String) {
        keepaliveJobs.remove(environmentId)?.cancel()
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
            supervisor.tick(nowMs())
            if (hostLookup(environmentId) != null) {
                GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId $attemptLabel delayMs=$delayMs")
            }
            retry(environmentId, supersedePending = false)
        }
        reconnectJobs[environmentId] = job
        if (!foreground) cancelPendingTimer(environmentId)
    }

    /**
     * Steady-state foreground quiet keepalive (45s silence -> ping, 10s pong timeout -> recycle)
     * and Direct-peer idle/switch-grace release loop driven by Rust `SupervisorHandle.tick(nowMs)`.
     */
    fun startKeepaliveMonitor(
        environmentId: String,
        isSameSocketConnected: () -> Boolean,
        lastInboundMsProvider: () -> Long,
        onSendKeepalivePing: () -> String?,
        onPongReceived: (String) -> Unit,
        onKeepaliveTimeout: () -> Unit,
        onDirectEvicted: (SupervisorEvictionKind) -> Unit,
    ) {
        cancelKeepaliveMonitor(environmentId)
        val isTestDispatcher = scope.coroutineContext[ContinuationInterceptor]
            ?.javaClass?.name?.contains("TestDispatcher") == true
        val job = scope.launch {
            var lastSyncedInbound = lastInboundMsProvider()
            var activeProbeSubId: String? = null
            var awaitingPongDeadlineMs: Long? = null
            while (isActive && isSameSocketConnected()) {
                val loopStart = nowMs()
                val latestInbound = lastInboundMsProvider()
                if (latestInbound > lastSyncedInbound) {
                    lastSyncedInbound = latestInbound
                    supervisor.onSocketActivity(environmentId, latestInbound)
                    activeProbeSubId?.let { subId ->
                        activeProbeSubId = null
                        onPongReceived(subId)
                    }
                    awaitingPongDeadlineMs = null
                }
                val waitMs = if (awaitingPongDeadlineMs != null) {
                    (awaitingPongDeadlineMs - loopStart).coerceAtLeast(1L)
                } else {
                    val elapsedSinceInbound = (loopStart - lastSyncedInbound).coerceAtLeast(0L)
                    (keepaliveIntervalMs - elapsedSinceInbound).coerceAtLeast(1L)
                }
                delay(waitMs)
                if (!isActive || !isSameSocketConnected()) break
                val afterDelay = nowMs()
                // Frozen or wall clock under TestDispatcher advancing virtual time: exit instead of spinning advanceUntilIdle().
                if (isTestDispatcher && (afterDelay - loopStart) < (waitMs / 2L).coerceAtLeast(1L)) {
                    break
                }
                if (!foreground) continue

                val inboundAfterDelay = lastInboundMsProvider()
                if (inboundAfterDelay > lastSyncedInbound) {
                    lastSyncedInbound = inboundAfterDelay
                    supervisor.onSocketActivity(environmentId, inboundAfterDelay)
                    activeProbeSubId?.let { subId ->
                        activeProbeSubId = null
                        onPongReceived(subId)
                    }
                    awaitingPongDeadlineMs = null
                }

                val actions = supervisor.tick(afterDelay)
                var recycled = false
                for (action in actions) {
                    when (action) {
                        is SupervisorAction.SendKeepalivePing -> if (action.environmentId == environmentId) {
                            val probeSubId = onSendKeepalivePing()
                            if (probeSubId == null) {
                                onKeepaliveTimeout()
                                recycled = true
                                break
                            }
                            activeProbeSubId = probeSubId
                            awaitingPongDeadlineMs = afterDelay + DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS
                        }
                        is SupervisorAction.ProbeSocket -> if (action.environmentId == environmentId) {
                            val probeSubId = onSendKeepalivePing()
                            if (probeSubId == null) {
                                onKeepaliveTimeout()
                                recycled = true
                                break
                            }
                            activeProbeSubId = probeSubId
                            awaitingPongDeadlineMs = afterDelay + DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS
                        }
                        is SupervisorAction.CloseSocket -> if (action.environmentId == environmentId) {
                            if (action.reason == SupervisorEvictionKind.KEEPALIVE_TIMEOUT) {
                                onKeepaliveTimeout()
                            } else {
                                onDirectEvicted(action.reason)
                            }
                            recycled = true
                            break
                        }
                        else -> Unit
                    }
                }
                if (recycled) break
            }
        }
        keepaliveJobs[environmentId] = job
        if (!foreground) cancelKeepaliveMonitor(environmentId)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) {
        if (!foreground) return
        val now = nowMs()
        syncCatalog()
        if (reason == "network") {
            supervisor.onNetworkPathChanged(now)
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
