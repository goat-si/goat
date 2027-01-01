package si.goat.mobile.core.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.DirectSupervisorUniFfi
import si.goat.mobile.core.ffi.RustFoldedMachineInterestPlan
import si.goat.mobile.core.ffi.RustHubCandidate
import si.goat.mobile.core.ffi.RustHubFailoverConfig
import si.goat.mobile.core.ffi.RustHubFailoverState
import si.goat.mobile.core.ffi.RustHubHealth
import si.goat.mobile.core.ffi.RustMachineInterestInput
import si.goat.mobile.core.ffi.RustMachineInterestLevel
import si.goat.mobile.core.models.GoatCoreLog
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.ContinuationInterceptor
import kotlin.coroutines.coroutineContext

/** Reconnect, backoff, keepalive and hub failover of [LiveGoatCoreClientRuntime]. The rules are those of the Rust `SupervisorHandle`. */
internal class LiveGoatCoreClientReconnect(
    private val scope: CoroutineScope,
    private val hostLookup: (String) -> PersistedPairedHost?,
    private val allHostsProvider: () -> List<PersistedPairedHost>,
    private val isConnected: (String) -> Boolean,
    private val hasPendingSocket: (String) -> Boolean,
    private val reconnectHost: (PersistedPairedHost) -> Unit,
    @Suppress("UNUSED_PARAMETER") private val baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
    private val dialLock: (String) -> Any = { it },
    @Suppress("UNUSED_PARAMETER") private val jitterMsProvider: (String, Long) -> Long = { _, _ -> 0L },
    private val staggerWaveSize: Int = DEFAULT_STAGGER_WAVE_SIZE,
    private val staggerWaveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS,
    private val activeEnvironmentIdProvider: () -> String? = { null },
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val keepaliveIntervalMs: Long = DEFAULT_KEEPALIVE_INTERVAL_MS,
    private val circuitFailureThreshold: Int = DEFAULT_CIRCUIT_FAILURE_THRESHOLD,
    private val circuitCooldownMs: Long = DEFAULT_CIRCUIT_COOLDOWN_MS,
    rngSeed: Long = nextRngSeed(),
    supervisorOverride: SupervisorFleetBinding? = null,
    private val pendingSocketOpenedAtMs: (String) -> Long? = { null },
    private val onStalledPendingSocket: ((String, Long) -> Unit)? = null,
    private val onHubFailoverChanged: ((RustHubFailoverState) -> Unit)? = null,
    internal val pendingDialTimeoutMs: Long = DEFAULT_PENDING_DIAL_TIMEOUT_MS,
    private val offlineWatchdogIntervalMs: Long = DEFAULT_OFFLINE_WATCHDOG_INTERVAL_MS,
    private val isRelayed: (String) -> Boolean = { false },
    /** How long a dial and an answer may take. A link that proved to be slow gets longer. */
    private val dialTimeoutFor: ((String) -> Long)? = null,
    private val pongTimeoutFor: (String) -> Long = { DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS },
    linkProgressOf: (String) -> LinkProgress? = { null },
    /** Dials a second socket beside the open one. Its second argument is the id the supervisor has for it. */
    private val onReplacementDue: ((String, String?) -> Unit)? = null,
    /** The supervisor withdrew a dial, its second argument. The third one, if there is one, takes its place. */
    private val onLegWithdrawn: ((String, String, String?) -> Unit)? = null,
) {
    internal fun dialTimeoutMs(environmentId: String): Long = dialTimeoutFor?.invoke(environmentId) ?: pendingDialTimeoutMs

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
        /** Whether the question with this id has its answer. Null: every frame counts as one. */
        val isAnswered: ((String) -> Boolean)? = null,
    )

    private val supervisor: SupervisorFleetBinding = supervisorOverride ?: DirectSupervisorUniFfi.create(
        SupervisorFleetConfig(MAX_ACTIVE_MOBILE_SOCKETS, keepaliveIntervalMs, circuitFailureThreshold, circuitCooldownMs, rngSeed),
    )

    private val userDisconnectedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val revokedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val reconnectJobs = ConcurrentHashMap<String, Job>()
    internal val link: SupervisorLinkBinding = supervisor.link ?: LocalLinkHealth(
        isConnected, { allHostsProvider().map { it.environmentId }.filter(isConnected) },
        { hostLookup(it)?.isEnabled == true && !isRevoked(it) && !isUserDisconnected(it) }, { supervisor.hostState(it) },
    )
    private val openedInBackground: MutableSet<String> = ConcurrentHashMap.newKeySet()
    internal val keepalive = KeepaliveMonitors(supervisor, link, pongTimeoutFor, linkProgressOf, { homeHostId }, ::unregisterKeepaliveMonitor)
    private val socketMonitors get() = keepalive.sockets
    internal val legs = SupervisorLegs(::socketInUse) { id, leg, next -> onLegWithdrawn?.invoke(id, leg, next) }
    private val tickerLock = Any()

    @Volatile private var fleetTickerJob: Job? = null
    @Volatile private var offlineWatchdogJob: Job? = null
    @Volatile private var offlineWatchdogDeadlineMs: Long = Long.MAX_VALUE
    @Volatile private var consecutiveTestWatchdogPasses: Int = 0
    @Volatile private var foreground = true
    @Volatile private var networkOffline = false
    @Volatile private var homeHostId: String? = null
    @Volatile private var lastFocusedEnvId: String? = null
    @Volatile private var lastObservedFailoverState: RustHubFailoverState? = null
    @Volatile private var lastSyncedCandidateIds: List<String> = emptyList()
    @Volatile private var boundClockMs: (() -> Long)? = null

    init {
        link.setForegroundKeepaliveEnabled(true, clockMs())
        if (onReplacementDue != null) link.setParallelReplacementEnabled(true, clockMs())
    }

    fun bindClock(clock: () -> Long) { boundClockMs = clock }
    internal fun linkSocketId(environmentId: String): String = keepalive.linkSocketId(environmentId)
    internal fun nowMs(): Long = boundClockMs?.invoke() ?: clockMs()
    internal fun isForeground(): Boolean = foreground
    internal fun isNetworkOffline(): Boolean = networkOffline
    internal fun setNetworkOffline(offline: Boolean) {
        networkOffline = offline
        if (offline) { reconnectJobs.keys.copyWhileShared().forEach(::cancelPendingTimer); stopFleetTicker(); stopOfflineWatchdog(); keepalive.forgetQuestions() }
    }
    internal fun activeSupervisorSocketCount(): Int = supervisor.activeSocketCount()
    internal fun trackedSocketId(environmentId: String): String? = supervisor.trackedSocketId(environmentId)
    internal fun supervisorState(environmentId: String): SupervisorHostState = supervisor.hostState(environmentId)
    internal fun hasActiveKeepaliveMonitor(): Boolean = fleetTickerJob?.isActive == true
    internal fun hasActiveOfflineWatchdog(): Boolean = offlineWatchdogJob?.isActive == true
    internal fun currentHomeHostId(): String? = supervisor.hubFailoverState()?.activeHubId ?: homeHostId

    internal fun configureHubFailover(config: RustHubFailoverConfig): Boolean = supervisor.configureHubFailover(config)
    internal fun setPreferredHub(preferredHubId: String?, nowMs: Long = nowMs()): RustHubFailoverState? =
        supervisor.setPreferredHub(preferredHubId, nowMs)?.also(::observeFailoverState)
    internal fun syncHubFailoverCandidates(preferredHubId: String? = homeHostId, nowMs: Long = nowMs()): RustHubFailoverState? {
        val enabledIds = failoverCandidateIds()
        lastSyncedCandidateIds = enabledIds
        return supervisor.setHubFailoverCandidates(
            preferredHubId,
            enabledIds.map { RustHubCandidate(it, desktopClass = true, standby = true) },
            nowMs,
        )?.also(::observeFailoverState)
    }

    private fun failoverCandidateIds(): List<String> =
        allHostsProvider().filter { it.isEnabled && !isRevoked(it.environmentId) && !isUserDisconnected(it.environmentId) }.map { it.environmentId }

    internal fun promoteStandbyHub(environmentId: String, nowMs: Long = nowMs()): RustHubFailoverState? {
        val clean = environmentId.trim().takeIf { it.isNotEmpty() } ?: return null
        val prevHome = homeHostId
        syncCatalog(preferredHomeId = clean, skipCloseForEnvId = clean)
        val state = supervisor.promoteStandbyHub(clean, nowMs)?.also(::observeFailoverState)
        if (state != null) applyHomeHubPromotion(clean, prevHome, nowMs)
        return state
    }

    internal fun reportHubHealth(environmentId: String, health: RustHubHealth, nowMs: Long = nowMs()): RustHubFailoverState? =
        supervisor.reportHubHealth(environmentId, health, nowMs)?.also(::observeFailoverState)
    internal fun resetHubFailoverFailures(nowMs: Long = nowMs()): RustHubFailoverState? =
        supervisor.resetHubFailoverFailures(nowMs)?.also(::observeFailoverState)
    internal fun setHubFailbackProbeAllowed(allowed: Boolean, nowMs: Long = nowMs()): RustHubFailoverState? =
        supervisor.setHubFailbackProbeAllowed(allowed, nowMs)?.also(::observeFailoverState)
    internal fun hubFailoverState(): RustHubFailoverState? = supervisor.hubFailoverState()
    internal fun hubFailoverNextDeadlineMs(nowMs: Long = nowMs()): Long? = supervisor.hubFailoverNextDeadlineMs(nowMs)
    internal fun hubFailoverWatchedIds(): List<String> = supervisor.hubFailoverWatchedIds()
    internal fun foldMachineInterest(input: RustMachineInterestInput, nowMs: Long = nowMs()): RustFoldedMachineInterestPlan? =
        supervisor.foldMachineInterest(input, nowMs)?.also { observeFailoverState(it.hubFailover) }
    internal fun foldInterestLevels(levels: List<RustMachineInterestLevel>, hidden: Boolean): RustMachineInterestLevel? =
        supervisor.foldInterestLevels(levels, hidden)

    private fun observeFailoverState(next: RustHubFailoverState) {
        val prev = lastObservedFailoverState
        lastObservedFailoverState = next
        val nextHub = next.activeHubId?.trim()?.takeIf { it.isNotEmpty() }
        if (nextHub != null && nextHub != homeHostId) {
            homeHostId = nextHub
            socketMonitors[nextHub]?.directIdleDeadlineMs = null
        }
        val transitioned = if (prev == null) next.failedOver else (prev.activeHubId != next.activeHubId || prev.failedOver != next.failedOver)
        if (transitioned) onHubFailoverChanged?.invoke(next)
        val probeId = next.failbackProbeId?.takeIf { it.isNotBlank() && it != prev?.failbackProbeId }
        if (probeId != null && eligible(probeId, supersedePending = false)) scope.launch { retry(probeId, supersedePending = false) }
    }

    private fun applyHomeHubPromotion(clean: String, prevHome: String?, now: Long) {
        homeHostId = clean
        socketMonitors[clean]?.directIdleDeadlineMs = null
        syncCatalog(preferredHomeId = clean, skipCloseForEnvId = clean)
        if (isConnected(clean)) {
            val keepPrevDirect = prevHome != null && prevHome != clean && isConnected(prevHome)
            val actions = supervisor.onSocketConnected(clean, now)
            dispatchSupervisorActions(actions, now, skipCloseForEnvId = if (keepPrevDirect) prevHome else null)
            if (keepPrevDirect) {
                val demoteActions = supervisor.onSocketConnected(prevHome!!, now)
                dispatchSupervisorActions(demoteActions, now)
                socketMonitors[prevHome]?.let { prevTracked ->
                    val idleMs = if (prevTracked.monitor.isDirectLan) DIRECT_LAN_IDLE_CLOSE_MS else DIRECT_RELAY_IDLE_CLOSE_MS
                    prevTracked.directIdleDeadlineMs = now + idleMs
                }
            }
        }
    }

    internal fun setHomeHostId(environmentId: String?) {
        val clean = environmentId?.trim()?.takeIf { it.isNotEmpty() }
        val prevHome = homeHostId
        val now = nowMs()
        homeHostId = clean
        if (clean == null) {
            syncCatalog(preferredHomeId = null)
            supervisor.setPreferredHub(null, now)?.also(::observeFailoverState)
            return
        }
        applyHomeHubPromotion(clean, prevHome, now)
        supervisor.setPreferredHub(clean, now)?.also(::observeFailoverState)
    }

    internal fun dialFailedOverHub(environmentId: String, nowMs: Long = nowMs()) {
        if (!foreground) return
        val st = supervisor.hostState(environmentId)
        if (st.isDialBlocked(nowMs)) {
            if (!hasPendingTimer(environmentId) && !hasPendingSocket(environmentId)) scheduleFromSupervisorState(environmentId, st, nowMs)
            armOfflineWatchdog(nowMs)
            return
        }
        if (eligible(environmentId, supersedePending = false)) {
            cancelPendingTimer(environmentId)
            scope.launch { retry(environmentId, supersedePending = false) }
        }
        armOfflineWatchdog(nowMs)
    }

    private fun syncCatalog(preferredHomeId: String? = null, skipCloseForEnvId: String? = null): List<SupervisorAction> {
        val hosts = allHostsProvider()
        val resolvedHome = listOfNotNull(homeHostId, preferredHomeId, activeEnvironmentIdProvider())
            .firstOrNull { id -> id.isNotBlank() && (hosts.isEmpty() || hosts.any { it.environmentId == id && it.isEnabled }) }
            ?: hosts.firstOrNull { it.isEnabled }?.environmentId
        if (resolvedHome != homeHostId) homeHostId = resolvedHome
        val specs = hosts.map { h ->
            SupervisorHostSpec(
                h.environmentId, h.label, h.environmentId == resolvedHome, h.isEnabled,
                h.routeKind == ConnectionRouteKind.DIRECT_LAN || h.routeKind == ConnectionRouteKind.TAILSCALE,
            )
        }
        val actions = supervisor.syncCatalog(specs, homeHostId).also { dispatchSupervisorActions(it, nowMs(), skipCloseForEnvId) }
        if (failoverCandidateIds() != lastSyncedCandidateIds) syncHubFailoverCandidates()
        return actions
    }

    private fun socketInUse(environmentId: String): String? = (supervisor.hostState(environmentId) as? SupervisorHostState.Connected)?.socketId

    private fun dispatchSupervisorActions(actions: List<SupervisorAction>, nowMs: Long, skipCloseForEnvId: String? = null) {
        for (action in legs.settle(actions) { it.environmentId == skipCloseForEnvId && it.reason == SupervisorEvictionKind.REPLACED }) {
            when (action) {
                is SupervisorAction.SendKeepalivePing -> keepalive.ask(action.environmentId, nowMs)
                is SupervisorAction.ProbeSocket -> keepalive.ask(action.environmentId, nowMs)
                is SupervisorAction.CloseSocket -> {
                    val envId = action.environmentId
                    if (skipCloseForEnvId != null && envId == skipCloseForEnvId && action.reason == SupervisorEvictionKind.REPLACED) continue
                    // The supervisor already counts on another socket of this computer. Whoever attaches that one closes this one.
                    val inUse = socketInUse(envId)
                    if (link.ownsKeepaliveDeadline && inUse != null && inUse != action.socketId) continue
                    val tracked = keepalive.forget(envId) ?: continue
                    if (tracked.monitor.isSameSocketConnected()) {
                        if (action.reason == SupervisorEvictionKind.KEEPALIVE_TIMEOUT) tracked.monitor.onKeepaliveTimeout()
                        else tracked.monitor.onDirectEvicted(action.reason)
                    }
                }
                // The app dials by itself what has no connection.
                is SupervisorAction.DialSocket -> if (link.ownsKeepaliveDeadline && isConnected(action.environmentId)) {
                    legs.await(action.environmentId, action.socketId)
                    onReplacementDue?.invoke(action.environmentId, action.socketId)
                }
            }
        }
    }

    fun setForeground(active: Boolean) {
        foreground = active
        val now = nowMs()
        if (!active) {
            reconnectJobs.keys.copyWhileShared().forEach(::cancelPendingTimer)
            stopFleetTicker()
            stopOfflineWatchdog()
            keepalive.forgetQuestions()
        }
        link.setForegroundKeepaliveEnabled(active, now)
        val actions = supervisor.setForeground(active, now)
        // What an answer from a notification opened in the background is new to the supervisor, and needs no second connection.
        val known = if (active) openedInBackground.toList().also(openedInBackground::removeAll).filter(isConnected) else emptyList()
        val all = actions + known.flatMap { supervisor.onSocketConnected(it, now) }
        dispatchSupervisorActions(all.filterNot { it is SupervisorAction.DialSocket && it.environmentId in known }, now)
        if (active) {
            for (host in allHostsProvider()) {
                val id = host.environmentId
                val st = supervisor.hostState(id)
                if (st.isDialBlocked(now) && !hasPendingTimer(id) && eligible(id, supersedePending = false)) {
                    scheduleFromSupervisorState(id, st, now)
                }
            }
            if (socketMonitors.isNotEmpty()) ensureFleetTickerRunning() else {
                consecutiveTestWatchdogPasses = 0
                armOfflineWatchdog(now)
            }
        }
    }

    private fun eligible(id: String, supersedePending: Boolean = true): Boolean =
        foreground && !networkOffline && hostLookup(id)?.isEnabled == true && !isConnected(id) &&
            !isRevoked(id) && !isUserDisconnected(id) && (supersedePending || !hasPendingSocket(id))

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
        if (!hasAnyOfflineEligibleHost()) stopOfflineWatchdog()
    }

    fun clearUserDisconnected(environmentId: String) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        cancelPendingTimer(environmentId)
        // An open socket stays in use beside the new dial, so the supervisor has to go on watching it.
        if (!isConnected(environmentId)) supervisor.clearHostForManualRetry(environmentId)
        syncCatalog()
    }

    fun markRevoked(environmentId: String) {
        revokedEnvs.add(environmentId)
        cancelPendingTimer(environmentId)
        unregisterKeepaliveMonitor(environmentId)
        supervisor.revokeHost(environmentId)
        if (!hasAnyOfflineEligibleHost()) stopOfflineWatchdog()
    }

    fun isRevoked(environmentId: String): Boolean = revokedEnvs.contains(environmentId) || supervisor.isRevoked(environmentId)
    fun isUserDisconnected(environmentId: String): Boolean = userDisconnectedEnvs.contains(environmentId)

    internal fun isDialBlocked(id: String, now: Long) = supervisor.hostState(id).isDialBlocked(now) || dialBlockedUntilMs(id, now) != null

    fun reserveSlotForDial(environmentId: String, isExplicitDemand: Boolean, nowMs: Long = nowMs()): DialSlotDecision {
        if (hostLookup(environmentId)?.isEnabled == false) return DialSlotDecision(permitted = false)
        if (legs.isReserved(environmentId)) return DialSlotDecision(permitted = !isDialBlocked(environmentId, nowMs))
        val hosts = allHostsProvider()
        syncCatalog(preferredHomeId = if (isExplicitDemand) environmentId else null)
        val isFailbackProbe = lastObservedFailoverState?.failbackProbeId?.let { it == environmentId } == true
        if (homeHostId != null && homeHostId != environmentId && !isExplicitDemand && !isFailbackProbe && !isConnected(environmentId) &&
            hosts.size > MAX_ACTIVE_MOBILE_SOCKETS
        ) {
            return DialSlotDecision(permitted = false)
        }
        if (isExplicitDemand) {
            lastFocusedEnvId = environmentId
            dispatchSupervisorActions(supervisor.focusHost(environmentId, nowMs), nowMs)
        }
        if (isDialBlocked(environmentId, nowMs)) return DialSlotDecision(permitted = false)
        // A second socket shares the slot of the open one, which the supervisor goes on counting on.
        if (isConnected(environmentId)) return DialSlotDecision(permitted = true)
        keepalive.forgetDroppedSocket(environmentId)
        val actions = legs.settle(supervisor.requestConnect(environmentId, nowMs)) { it.environmentId == environmentId }
        val evicted = actions.filterIsInstance<SupervisorAction.CloseSocket>()
            .map { it.environmentId }.filter { it != environmentId }.distinct()
        evicted.forEach { cancelPendingTimer(it); unregisterKeepaliveMonitor(it) }
        val (closes, others) = actions.partition { it is SupervisorAction.CloseSocket || it.environmentId == environmentId }
        val leg = closes.firstNotNullOfOrNull { it as? SupervisorAction.DialSocket }?.socketId
        if (leg != null) legs.expect(environmentId, leg, isSecond = false)
        dispatchSupervisorActions(others, nowMs)
        return DialSlotDecision(leg != null || supervisor.hostState(environmentId) is SupervisorHostState.Connected, evicted)
    }

    fun onConnected(environmentId: String, nowMs: Long = nowMs(), managedByDial: Boolean = true, isUnannounced: Boolean = false) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        cancelPendingTimer(environmentId)
        legs.release(environmentId)
        consecutiveTestWatchdogPasses = 0
        stopOfflineWatchdog()
        syncCatalog()
        if (isUnannounced) keepalive.forgetDroppedSocket(environmentId)
        if (!foreground) openedInBackground += environmentId
        supervisor.trackedSocketId(environmentId)?.let { legs.claim(environmentId, it) } // This socket is what that request was for.
        val actions = supervisor.onSocketConnected(environmentId, nowMs)
        if (managedByDial) dispatchSupervisorActions(actions, nowMs)
    }

    fun onSocketActivity(environmentId: String, nowMs: Long = nowMs()): Boolean = supervisor.onSocketActivity(environmentId, nowMs)
    fun focusHost(environmentId: String?, nowMs: Long = nowMs()): List<SupervisorAction> {
        lastFocusedEnvId = environmentId
        return supervisor.focusHost(environmentId, nowMs).also { dispatchSupervisorActions(it, nowMs) }
    }
    fun tickSupervisor(nowMs: Long = nowMs()): List<SupervisorAction> {
        keepalive.reportProgress(nowMs)
        val actions = supervisor.tick(nowMs).also { dispatchSupervisorActions(it, nowMs) }
        link.takeDueReplacements(nowMs).forEach { onReplacementDue?.invoke(it, null) }
        supervisor.hubFailoverState()?.let(::observeFailoverState)
        return actions
    }

    internal fun onForegroundWake(nowMs: Long) { link.onForegroundWake(nowMs); followLinkDeadlines(nowMs) }
    internal fun onNetworkPathChange(nowMs: Long) { link.onNetworkPathChange(nowMs); followLinkDeadlines(nowMs) }
    private fun followLinkDeadlines(nowMs: Long) {
        tickSupervisor(nowMs)
        stopFleetTicker() // It may sleep past the new deadline.
        ensureFleetTickerRunning()
    }

    /** Until when the relay refuses every dial of this computer (4430), or null. */
    private fun dialBlockedUntilMs(environmentId: String, nowMs: Long): Long? = link.linkHealth(environmentId, nowMs)?.dialBlockedUntilMs?.takeIf { it > nowMs }
    internal fun mayDialSecond(environmentId: String, nowMs: Long): Boolean =
        foreground && !networkOffline && !isRevoked(environmentId) && !isUserDisconnected(environmentId) && dialBlockedUntilMs(environmentId, nowMs) == null

    internal fun onNetworkLostForHost(environmentId: String, closeCode: Int = 1006, reason: String = "network_lost", nowMs: Long = nowMs()) {
        cancelPendingTimer(environmentId); unregisterKeepaliveMonitor(environmentId); legs.release(environmentId)
        supervisor.onSocketClosed(environmentId, closeCode, reason, nowMs); reportHubHealth(environmentId, RustHubHealth.DOWN, nowMs)
    }
    fun cancelPendingTimer(environmentId: String) { reconnectJobs.remove(environmentId)?.cancel() }
    fun unregisterKeepaliveMonitor(environmentId: String) { keepalive.forget(environmentId); if (socketMonitors.isEmpty()) stopFleetTicker() }
    private fun stopFleetTicker() = synchronized(tickerLock) { fleetTickerJob?.cancel(); fleetTickerJob = null }
    private fun stopOfflineWatchdog() = synchronized(tickerLock) { offlineWatchdogJob?.cancel(); offlineWatchdogJob = null; offlineWatchdogDeadlineMs = Long.MAX_VALUE }
    /** Ends the retry pause but keeps the host known: removing it would hand its hub role to a standby at once. */
    private fun endRetryPause(environmentId: String) { cancelPendingTimer(environmentId); supervisor.requestDisconnect(environmentId) }
    fun hasPendingTimer(environmentId: String): Boolean = reconnectJobs[environmentId]?.isActive == true

    fun scheduleBackoffIfEligible(environmentId: String, closeCode: Int? = null, reason: String = "transport_closed", nowMs: Long = nowMs()) {
        if (closeCode == WS_CLOSE_OVER_CAP) link.noteOverCap(environmentId, nowMs)
        if ((!foreground || networkOffline) && hostLookup(environmentId) != null && !isConnected(environmentId) && !hasPendingSocket(environmentId) &&
            !isRevoked(environmentId) && !isUserDisconnected(environmentId)
        ) supervisor.onSocketClosed(environmentId, closeCode, reason, nowMs) // Free supervisor slot without arming timer while backgrounded/offline.
        if (!eligible(environmentId) || isConnected(environmentId) || hasPendingSocket(environmentId) ||
            hasPendingTimer(environmentId) || hostLookup(environmentId) == null
        ) { armOfflineWatchdog(nowMs); return }
        syncCatalog()
        scheduleFromSupervisorState(environmentId, supervisor.onSocketClosed(environmentId, closeCode, reason, nowMs), nowMs)
        armOfflineWatchdog(nowMs)
    }

    /** Dials again after a fixed wait without counting a failure: the host answered, GOAT there is just not up yet. */
    internal fun scheduleRecheck(environmentId: String, waitMs: Long, nowMs: Long = nowMs()) {
        endRetryPause(environmentId)
        syncCatalog()
        if (eligible(environmentId, supersedePending = false)) armRetryTimer(environmentId, waitMs, "recheck")
        armOfflineWatchdog(nowMs)
    }

    internal fun isRetryBlocked(environmentId: String): Boolean = supervisor.hostState(environmentId).isDialBlocked(nowMs())

    /** Dials at once, skipping backoff and circuit breaker. Only the relay's own 4430 limit still has to run out. */
    internal fun redialNow(environmentId: String) {
        val now = nowMs()
        if (armAtFloorEnd(environmentId, now)) return
        val state = supervisor.hostState(environmentId)
        if (state.isOverCap && state.isDialBlocked(now)) {
            if (!hasPendingTimer(environmentId)) scheduleFromSupervisorState(environmentId, state, now)
            return
        }
        endRetryPause(environmentId)
        syncCatalog()
        retry(environmentId)
    }

    private fun armAtFloorEnd(environmentId: String, nowMs: Long): Boolean {
        val untilMs = dialBlockedUntilMs(environmentId, nowMs) ?: return false
        if (!hasPendingTimer(environmentId)) armRetryTimer(environmentId, untilMs - nowMs, "over_cap")
        return true
    }

    internal fun ensureRecoveryArmed(environmentId: String, nowMs: Long = nowMs()) {
        if (!foreground || (!hasPendingSocket(environmentId) && armAtFloorEnd(environmentId, nowMs)) || !isAutoRecoveryTarget(environmentId)) return
        val st = supervisor.hostState(environmentId)
        if (!hasPendingTimer(environmentId) && !hasPendingSocket(environmentId) && eligible(environmentId, supersedePending = false) &&
            (st is SupervisorHostState.Backoff || st is SupervisorHostState.CircuitOpen)
        ) if (st is SupervisorHostState.Backoff && st.retryAtMs <= nowMs) armRetryTimer(environmentId, OVERDUE_LINK_TICK_MS, "refused") // It was due.
        else scheduleFromSupervisorState(environmentId, st, nowMs)
        armOfflineWatchdog(nowMs)
    }

    private fun isAutoRecoveryTarget(environmentId: String): Boolean {
        val hosts = allHostsProvider()
        if (hosts.size <= MAX_ACTIVE_MOBILE_SOCKETS) return true
        val hub = currentHomeHostId() ?: activeEnvironmentIdProvider()?.takeIf { it.isNotBlank() } ?: hosts.firstOrNull { it.isEnabled }?.environmentId
        return hub == null || environmentId == hub
    }

    private fun scheduleFromSupervisorState(environmentId: String, state: SupervisorHostState, nowMs: Long) {
        val (delayMs, attemptLabel) = when (state) {
            is SupervisorHostState.Backoff ->
                (state.retryAtMs - nowMs).coerceIn(0L, if (state.isOverCap) OVER_CAP_FLOOR_MS else FOREGROUND_RETRY_CAP_MS) to "attempt=${state.attempt}"
            is SupervisorHostState.CircuitOpen -> (state.cooldownUntilMs - nowMs).coerceAtLeast(0L) to "circuit_open(${state.consecutiveFailures})"
            else -> return
        }
        armRetryTimer(environmentId, delayMs, attemptLabel)
    }

    private fun armRetryTimer(environmentId: String, delayMs: Long, attemptLabel: String) {
        reconnectJobs.remove(environmentId)?.cancel()
        val job = scope.launch {
            delay(delayMs)
            coroutineContext[Job]?.let { reconnectJobs.remove(environmentId, it) }
            if (!eligible(environmentId, supersedePending = false)) return@launch
            tickSupervisor(nowMs())
            if (hostLookup(environmentId) != null) GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId $attemptLabel delayMs=$delayMs")
            retry(environmentId, supersedePending = false)
        }
        reconnectJobs[environmentId] = job
        if (!foreground) cancelPendingTimer(environmentId)
    }

    fun registerKeepaliveMonitor(monitor: SocketMonitor) {
        val envId = monitor.environmentId
        val now = nowMs()
        stopOfflineWatchdog()
        val idleDeadline = if (envId != homeHostId) now + if (monitor.isDirectLan) DIRECT_LAN_IDLE_CLOSE_MS else DIRECT_RELAY_IDLE_CLOSE_MS else null
        keepalive.watch(TrackedMonitor(monitor, monitor.lastInboundMsProvider(), directIdleDeadlineMs = idleDeadline))
        if (foreground) ensureFleetTickerRunning()
    }

    private fun isTestDispatcherScope(): Boolean =
        scope.coroutineContext[ContinuationInterceptor]?.javaClass?.name?.contains("TestDispatcher") == true

    private fun ensureFleetTickerRunning() = synchronized(tickerLock) {
        if (!foreground || socketMonitors.isEmpty() || fleetTickerJob?.isActive == true) return
        val isTestDispatcher = isTestDispatcherScope()
        fleetTickerJob = scope.launch {
            while (isActive && foreground && socketMonitors.isNotEmpty()) {
                val loopStart = nowMs()
                syncMonitorsAndFocus(loopStart)
                if (socketMonitors.isEmpty()) break
                if (isTestDispatcher && socketMonitors.entries.all { (envId, t) ->
                        supervisor.hostState(envId) !is SupervisorHostState.Connected && t.directIdleDeadlineMs == null
                    }
                ) break
                val waitMs = computeNextFleetWakeMs(loopStart)
                delay(waitMs)
                if (!isActive || !foreground || socketMonitors.isEmpty()) break
                val afterDelay = nowMs()
                if (isTestDispatcher && (afterDelay - loopStart) < (waitMs / 2L).coerceAtLeast(1L)) break
                syncMonitorsAndFocus(afterDelay)
                keepalive.replaceSilent(afterDelay)
                keepalive.evictExpiredDirectIdle(afterDelay)
                if (socketMonitors.isEmpty()) break
                tickSupervisor(afterDelay)
                recoverUnconnectedHosts(afterDelay)
            }
        }
    }

    /** While another machine is connected the offline watchdog rests: replace hung dials and keep the selected machine retrying. */
    private fun recoverUnconnectedHosts(now: Long) {
        reapStalledPendingSockets(now)
        val id = activeEnvironmentIdProvider()?.takeIf { it.isNotBlank() } ?: return
        if (!eligible(id, supersedePending = false) || hasPendingTimer(id)) return
        val state = supervisor.hostState(id)
        if (state.isDialBlocked(now) || (state is SupervisorHostState.Backoff && state.retryAtMs > now)) {
            scheduleFromSupervisorState(id, state, now)
        } else {
            scope.launch { retry(id, supersedePending = false) }
        }
    }

    private fun hasAnyConnectedHost(): Boolean = allHostsProvider().any { isConnected(it.environmentId) }
    private fun hasAnyOfflineEligibleHost(): Boolean = allHostsProvider().any { h ->
        h.isEnabled && !isConnected(h.environmentId) && !isRevoked(h.environmentId) && !isUserDisconnected(h.environmentId)
    }

    /** Keeps an absolute deadline, so repeated calls never starve an earlier one, and arms itself again after every pass. */
    internal fun armOfflineWatchdog(now: Long = nowMs()): Unit = synchronized(tickerLock) {
        if (!foreground || networkOffline || hasAnyConnectedHost() || !hasAnyOfflineEligibleHost()) return stopOfflineWatchdog()
        val isTestDispatcher = isTestDispatcherScope()
        if (isTestDispatcher && consecutiveTestWatchdogPasses >= MAX_TEST_DISPATCHER_WATCHDOG_PASSES) return
        val waitMs = computeNextOfflineWatchdogWakeMs(now) ?: return stopOfflineWatchdog()
        val targetDeadline = now + waitMs
        val existing = offlineWatchdogJob
        if (existing != null && existing.isActive && offlineWatchdogDeadlineMs <= targetDeadline) return
        existing?.cancel()
        offlineWatchdogDeadlineMs = targetDeadline
        offlineWatchdogJob = scope.launch {
            val start = nowMs()
            delay(waitMs)
            synchronized(tickerLock) {
                if (offlineWatchdogJob == coroutineContext[Job]) {
                    offlineWatchdogJob = null
                    offlineWatchdogDeadlineMs = Long.MAX_VALUE
                }
            }
            if (!isActive || !foreground || hasAnyConnectedHost()) return@launch
            val afterDelay = nowMs()
            if (isTestDispatcher && (afterDelay - start) < (waitMs / 2L).coerceAtLeast(1L)) return@launch
            if (isTestDispatcher) consecutiveTestWatchdogPasses += 1
            runOfflineWatchdogPass(afterDelay)
        }
    }

    private fun computeNextOfflineWatchdogWakeMs(now: Long): Long? {
        var minWait: Long? = null
        fun consider(ms: Long) {
            val clamped = ms.coerceAtLeast(1L)
            minWait = if (minWait == null) clamped else minOf(minWait!!, clamped)
        }
        for (h in allHostsProvider()) {
            val id = h.environmentId
            if (!h.isEnabled || isRevoked(id) || isUserDisconnected(id)) continue
            if (hasPendingSocket(id)) {
                pendingSocketOpenedAtMs(id)?.let { consider((it + dialTimeoutMs(id)) - now) }
            } else if (!hasPendingTimer(id) && isAutoRecoveryTarget(id)) {
                when (val st = supervisor.hostState(id)) {
                    is SupervisorHostState.Backoff -> if (st.retryAtMs > now) consider(st.retryAtMs - now) else consider(offlineWatchdogIntervalMs)
                    is SupervisorHostState.CircuitOpen -> if (st.cooldownUntilMs > now) consider(st.cooldownUntilMs - now) else consider(offlineWatchdogIntervalMs)
                    else -> consider(offlineWatchdogIntervalMs)
                }
            }
        }
        supervisor.hubFailoverNextDeadlineMs(now)?.let { if (it > now) consider(it - now) }
        link.nextDeadlineMs(now)?.let { if (it > now) consider(it - now) }
        return minWait
    }

    private fun reapStalledPendingSockets(now: Long) {
        val handler = onStalledPendingSocket ?: return
        for (h in allHostsProvider()) {
            val id = h.environmentId
            val openedAt = if (h.isEnabled && !isConnected(id) && hasPendingSocket(id)) pendingSocketOpenedAtMs(id) else null
            if (openedAt != null && (now - openedAt) >= dialTimeoutMs(id)) handler(id, now)
        }
    }

    private fun runOfflineWatchdogPass(now: Long) {
        try {
            reapStalledPendingSockets(now)
            syncCatalog()
            tickSupervisor(now)
            if (!foreground || hasAnyConnectedHost()) return
            val allHosts = allHostsProvider()
            val maxTargets = if (allHosts.size > MAX_ACTIVE_MOBILE_SOCKETS) 1 else MAX_ACTIVE_MOBILE_SOCKETS
            val activeId = activeEnvironmentIdProvider()?.trim()?.takeIf { it.isNotEmpty() }
            val preferredHub = currentHomeHostId()
            val targets = allHosts
                .filter { it.isEnabled && !isConnected(it.environmentId) && !isRevoked(it.environmentId) && !isUserDisconnected(it.environmentId) }
                .sortedWith(compareByDescending<PersistedPairedHost> { it.environmentId == preferredHub }.thenByDescending { it.environmentId == activeId })
                .take(maxTargets)
            for (host in targets) {
                val id = host.environmentId
                val st = supervisor.hostState(id)
                if (st.isDialBlocked(now) || (st is SupervisorHostState.Backoff && st.retryAtMs > now)) {
                    if (!hasPendingTimer(id) && !hasPendingSocket(id)) scheduleFromSupervisorState(id, st, now)
                    continue
                }
                if (hasPendingSocket(id) || hasPendingTimer(id)) continue
                if (st is SupervisorHostState.Connecting) {
                    val closedState = supervisor.onSocketClosed(id, 1006, "stalled_connecting", now)
                    if (closedState.isDialBlocked(now) || (closedState is SupervisorHostState.Backoff && closedState.retryAtMs > now)) {
                        scheduleFromSupervisorState(id, closedState, now)
                        continue
                    }
                }
                GoatCoreLog.i("Foreground offline watchdog recovering stalled host env=$id state=${st::class.simpleName}")
                retry(id, supersedePending = false)
            }
        } finally {
            if (foreground && !hasAnyConnectedHost()) armOfflineWatchdog(nowMs())
        }
    }

    private fun syncMonitorsAndFocus(now: Long) {
        val activeEnv = activeEnvironmentIdProvider()?.takeIf { it.isNotBlank() }
        if (activeEnv != null && activeEnv != lastFocusedEnvId) {
            lastFocusedEnvId = activeEnv
            dispatchSupervisorActions(supervisor.focusHost(activeEnv, now), now)
        }
        keepalive.sync()
    }

    private fun computeNextFleetWakeMs(now: Long): Long {
        var minWait = keepaliveIntervalMs
        var hasDirectPeer = false
        for ((envId, tracked) in socketMonitors.entries) {
            if (envId != homeHostId) hasDirectPeer = true
            val pongDeadline = keepalive.nextCheckMs(tracked, now)
            val supState = supervisor.hostState(envId)
            if (pongDeadline != null) {
                minWait = minOf(minWait, (pongDeadline - now).coerceAtLeast(1L))
            } else if (supState is SupervisorHostState.Connected) {
                val effectiveLast = maxOf(tracked.lastSyncedInboundMs, supState.lastActivityAtMs)
                val remaining = keepaliveIntervalMs - (now - effectiveLast).coerceAtLeast(0L)
                minWait = minOf(minWait, if (remaining > 0L) remaining else DIRECT_MONITOR_STEP_MS)
            }
            tracked.directIdleDeadlineMs?.let { minWait = minOf(minWait, (it - now).coerceAtLeast(1L)) }
        }
        supervisor.hubFailoverNextDeadlineMs(now)?.let { if (it > now) minWait = minOf(minWait, (it - now).coerceAtLeast(1L)) }
        // The tick before this wait was given what was due, so a deadline that has passed must not spin.
        link.nextDeadlineMs(now)?.let { minWait = minOf(minWait, if (it > now) (it - now).coerceAtLeast(MIN_LINK_TICK_MS) else OVERDUE_LINK_TICK_MS) }
        for (h in allHostsProvider()) {
            val id = h.environmentId
            val openedAt = if (h.isEnabled && !isConnected(id) && hasPendingSocket(id)) pendingSocketOpenedAtMs(id) else null
            if (openedAt != null) minWait = minOf(minWait, openedAt + dialTimeoutMs(id) - now)
        }
        if (hasDirectPeer) minWait = minOf(minWait, DIRECT_MONITOR_STEP_MS)
        return minWait.coerceAtLeast(1L)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) {
        val wasNetworkOffline = reason == "network" && networkOffline
        if (reason == "network") networkOffline = false
        if (!foreground || networkOffline) return
        consecutiveTestWatchdogPasses = 0
        val now = nowMs(); reapStalledPendingSockets(now); syncCatalog()
        if (reason == "network") {
            if (wasNetworkOffline) {
                allHostsProvider().forEach { h -> val st = supervisor.hostState(h.environmentId); if (!st.isOverCap && !isRevoked(h.environmentId) && (st is SupervisorHostState.Backoff || st is SupervisorHostState.CircuitOpen)) endRetryPause(h.environmentId) }
                syncCatalog()
            }
            if (!link.ownsKeepaliveDeadline) dispatchSupervisorActions(supervisor.onNetworkPathChanged(now), now)
            resetHubFailoverFailures(now)
        } else if (reason == "foreground") {
            allHostsProvider().forEach { h -> val st = supervisor.hostState(h.environmentId); if (st is SupervisorHostState.CircuitOpen && !st.isOverCap && !isRevoked(h.environmentId)) endRetryPause(h.environmentId) }
            syncCatalog()
        }
        val activeId = activeEnvironmentIdProvider()?.trim()?.takeIf { it.isNotEmpty() }
        val homeId = currentHomeHostId()
        val eligibleHosts = allHostsProvider().filter { it.isEnabled }.map { it.environmentId }
            .filter { eligible(it, supersedePending) && (it == homeId || it == activeId || !isRelayed(it)) }
            .sortedWith(compareByDescending<String> { it == homeId }.thenByDescending { it == activeId })
            .take(MAX_ACTIVE_MOBILE_SOCKETS)
        if (eligibleHosts.isEmpty()) { armOfflineWatchdog(now); return }
        GoatCoreLog.i("Immediate Pen reconnect triggered reason=$reason hosts=${eligibleHosts.size}")
        val waveSize = staggerWaveSize.coerceAtLeast(1)
        eligibleHosts.forEachIndexed { index, id ->
            val st = supervisor.hostState(id)
            if (st.isDialBlocked(now)) { if (!hasPendingTimer(id)) scheduleFromSupervisorState(id, st, now); return@forEachIndexed }
            cancelPendingTimer(id)
            val staggerDelayMs = computeWaveStaggerDelayMs(index, waveSize, staggerWaveDelayMs)
            if (staggerDelayMs <= 0L) { scope.launch { retry(id, supersedePending) } } else {
                val job = scope.launch { delay(staggerDelayMs); coroutineContext[Job]?.let { reconnectJobs.remove(id, it) }; if (eligible(id, supersedePending)) retry(id, supersedePending) }
                reconnectJobs[id] = job; if (!foreground) cancelPendingTimer(id)
            }
        }
        armOfflineWatchdog(now)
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
        const val DEFAULT_KEEPALIVE_INTERVAL_MS: Long = 8_000L
        const val DEFAULT_KEEPALIVE_PONG_TIMEOUT_MS: Long = 3_000L
        const val QUIET_RESUME_MS: Long = 5_000L
        const val DIRECT_RELAY_IDLE_CLOSE_MS: Long = 60_000L
        const val DIRECT_LAN_IDLE_CLOSE_MS: Long = 300_000L
        const val DIRECT_SWITCH_GRACE_MS: Long = 15_000L
        const val DIRECT_BACKGROUND_CLOSE_MS: Long = 30_000L
        const val MOBILE_RESUME_SETTLE_MS: Long = 3_000L
        const val DIRECT_MONITOR_STEP_MS: Long = 5_000L
        private const val MIN_LINK_TICK_MS: Long = 50L
        private const val OVERDUE_LINK_TICK_MS: Long = 1_000L
        const val DEFAULT_PENDING_DIAL_TIMEOUT_MS: Long = 8_000L
        const val DEFAULT_OFFLINE_WATCHDOG_INTERVAL_MS: Long = 8_000L
        /** Matches Rust supervisor RECONNECT_MAX_DELAY_MS while the app is in front. In the background nothing dials. */
        const val FOREGROUND_RETRY_CAP_MS: Long = 30_000L
        private const val MAX_TEST_DISPATCHER_WATCHDOG_PASSES: Int = 6
        const val DEFAULT_STAGGER_WAVE_SIZE: Int = 4
        const val DEFAULT_STAGGER_WAVE_DELAY_MS: Long = 120L

        private val seedCounter = AtomicLong(0x60A7_2026_1A1A_0001L)
        internal fun nextRngSeed(): Long = seedCounter.getAndAdd(0x9E37_79B9_7F4A_7C15UL.toLong())
        internal fun computeBackoffDelayMs(attempt: Int, baseDelayMs: Long = DEFAULT_BASE_DELAY_MS, maxDelayMs: Long = DEFAULT_MAX_DELAY_MS): Long =
            (baseDelayMs.coerceAtLeast(10L) shl (attempt - 1).coerceIn(0, 5)).coerceAtMost(maxDelayMs.coerceAtLeast(baseDelayMs))
        internal fun computeWaveStaggerDelayMs(index: Int, waveSize: Int = DEFAULT_STAGGER_WAVE_SIZE, waveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS): Long =
            if (index < waveSize || waveDelayMs <= 0L) 0L else (index / waveSize) * waveDelayMs + (index % waveSize) * 15L
    }
}
