package si.goat.mobile.core.transport

import kotlin.math.floor
import kotlin.math.min

/** Rust KEEPALIVE_PONG_TIMEOUT_MS (crates/goat2-client-core supervisor/types.rs). */
private const val SUPERVISOR_PONG_TIMEOUT_MS: Long = 10_000L

internal data class SupervisorFleetConfig(
    val maxActiveSockets: Int = LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS,
    val keepaliveIntervalMs: Long = LiveGoatCoreClientReconnect.DEFAULT_KEEPALIVE_INTERVAL_MS,
    val circuitFailureThreshold: Int = LiveGoatCoreClientReconnect.DEFAULT_CIRCUIT_FAILURE_THRESHOLD,
    val circuitCooldownMs: Long = LiveGoatCoreClientReconnect.DEFAULT_CIRCUIT_COOLDOWN_MS,
    val rngSeed: Long = LiveGoatCoreClientReconnect.nextRngSeed(),
)

internal data class SupervisorHostSpec(
    val environmentId: String,
    val displayName: String,
    val isHub: Boolean,
    val enabled: Boolean,
    val isDirectLan: Boolean,
)

internal enum class SupervisorEvictionKind {
    REPLACED,
    IDLE,
    SWITCH_GRACE,
    BACKGROUND,
    RACE_LOST,
    HOST_REMOVED,
    REVOKED,
    KEEPALIVE_TIMEOUT,
}

internal sealed interface SupervisorHostState {
    data object Disconnected : SupervisorHostState
    data class Connecting(val attempt: Int, val socketId: String, val startedAtMs: Long) : SupervisorHostState
    data class Connected(val socketId: String, val connectedAtMs: Long, val lastActivityAtMs: Long) : SupervisorHostState
    data class Backoff(val attempt: Int, val retryAtMs: Long, val lastError: String) : SupervisorHostState
    data class Suspended(val resumeDesired: Boolean, val suspendedAtMs: Long) : SupervisorHostState
    data class CircuitOpen(
        val openedAtMs: Long,
        val cooldownUntilMs: Long,
        val consecutiveFailures: Int,
        val reason: String,
    ) : SupervisorHostState
}

internal sealed interface SupervisorAction {
    data class DialSocket(val environmentId: String, val socketId: String, val delayMs: Long) : SupervisorAction
    data class CloseSocket(
        val environmentId: String,
        val socketId: String,
        val reason: SupervisorEvictionKind,
    ) : SupervisorAction
    data class SendKeepalivePing(val environmentId: String, val socketId: String) : SupervisorAction
    data class ProbeSocket(val environmentId: String, val socketId: String) : SupervisorAction
}

internal data class DialSlotDecision(
    val permitted: Boolean,
    val evictedEnvironmentIds: List<String> = emptyList(),
)

internal interface SupervisorFleetBinding : AutoCloseable {
    val isNativeRust: Boolean
    fun syncCatalog(hosts: List<SupervisorHostSpec>, homeHostId: String?): List<SupervisorAction>
    fun setHomeHost(environmentId: String?): List<SupervisorAction>
    fun focusHost(environmentId: String?, nowMs: Long): List<SupervisorAction>
    fun requestConnect(environmentId: String, nowMs: Long): List<SupervisorAction>
    fun onSocketConnected(environmentId: String, nowMs: Long): List<SupervisorAction>
    fun onSocketActivity(environmentId: String, nowMs: Long): Boolean
    fun onSocketClosed(environmentId: String, closeCode: Int?, reason: String, nowMs: Long): SupervisorHostState
    fun requestDisconnect(environmentId: String): List<SupervisorAction>
    fun revokeHost(environmentId: String): List<SupervisorAction>
    fun clearHostForManualRetry(environmentId: String): List<SupervisorAction>
    fun setForeground(active: Boolean, nowMs: Long): List<SupervisorAction>
    fun onNetworkPathChanged(nowMs: Long): List<SupervisorAction>
    fun tick(nowMs: Long): List<SupervisorAction>
    fun hostState(environmentId: String): SupervisorHostState
    fun isRevoked(environmentId: String): Boolean
    fun activeSocketCount(): Int

    // Wave 17-D: Cross-host Hub failover & one-hop machine interest folding (strictly additive)
    fun configureHubFailover(config: si.goat.mobile.core.ffi.RustHubFailoverConfig): Boolean = false
    fun setPreferredHub(preferredHubId: String?, nowMs: Long): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun setHubFailoverCandidates(
        preferredHubId: String?,
        candidates: List<si.goat.mobile.core.ffi.RustHubCandidate>,
        nowMs: Long,
    ): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun promoteStandbyHub(environmentId: String, nowMs: Long): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun reportHubHealth(
        environmentId: String,
        health: si.goat.mobile.core.ffi.RustHubHealth,
        nowMs: Long,
    ): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun resetHubFailoverFailures(nowMs: Long): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun setHubFailbackProbeAllowed(allowed: Boolean, nowMs: Long): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun hubFailoverState(): si.goat.mobile.core.ffi.RustHubFailoverState? = null
    fun hubFailoverNextDeadlineMs(nowMs: Long): Long? = null
    fun hubFailoverWatchedIds(): List<String> = emptyList()
    fun foldMachineInterest(
        input: si.goat.mobile.core.ffi.RustMachineInterestInput,
        nowMs: Long,
    ): si.goat.mobile.core.ffi.RustFoldedMachineInterestPlan? = null
    fun foldInterestLevels(
        levels: List<si.goat.mobile.core.ffi.RustMachineInterestLevel>,
        hidden: Boolean,
    ): si.goat.mobile.core.ffi.RustMachineInterestLevel? = null
}

internal fun createFallbackSupervisorBinding(config: SupervisorFleetConfig): SupervisorFleetBinding =
    FallbackSupervisorFleetBinding(config)

/**
 * Pure-JVM fallback mirroring Rust `crates/goat2-client-core/src/supervisor/` 1:1 when native
 * `libgoat2_client_ffi.so` is absent on headless JVM CI hosts:
 * - SplitMix64 AWS Full Jitter (`300ms..30s`)
 * - `>= 30s` healthy-uptime reset gate
 * - `4430` 60s over-cap floor
 * - 5-failure circuit breaker with half-open probe
 * - quiet keepalive; LiveGoatCoreClientReconnect decides how long an answer may take
 * - 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2` (Home Hub + at most 1 ephemeral Direct peer with 60s/300s idle & 15s switch grace)
 */
private class FallbackSupervisorFleetBinding(
    private val config: SupervisorFleetConfig,
) : SupervisorFleetBinding {
    override val isNativeRust: Boolean = false

    private val lock = Any()
    private var rngState: ULong = config.rngSeed.toULong()
    private var nextSockSeq: Long = 0L
    private var foreground: Boolean = true
    private var homeHostId: String? = null
    private var focusedHostId: String? = null
    private var homeSlot: Slot? = null
    private var directSlot: Slot? = null
    private var directDeadlineMs: Long? = null
    private var directDeadlineReason: SupervisorEvictionKind? = null
    private var directSettlePending: Boolean = false
    private val catalog = LinkedHashMap<String, SupervisorHostSpec>()
    private val hosts = LinkedHashMap<String, HostEntry>()

    private data class Slot(
        val isHome: Boolean,
        val environmentId: String,
        val socketId: String,
        val isDirectLan: Boolean,
        var connected: Boolean,
    )

    private class HostEntry {
        var state: SupervisorHostState = SupervisorHostState.Disconnected
        var desired: Boolean = false
        var revoked: Boolean = false
        var consecutiveFailures: Int = 0
        var circuitOpenUntilMs: Long? = null
        var lastError: String = ""
        var attempt: Int = 0
        var connectedAtMs: Long? = null
        var overCapUntilMs: Long? = null
        var lastKeepaliveSentAtMs: Long? = null
        var awaitingPongDeadlineMs: Long? = null

        fun ceilingMs(): Long {
            val shift = attempt.coerceIn(0, 30)
            val mult = 1L shl shift
            val raw = if (mult > Long.MAX_VALUE / LiveGoatCoreClientReconnect.SUPERVISOR_BASE_DELAY_MS) {
                LiveGoatCoreClientReconnect.SUPERVISOR_MAX_DELAY_MS
            } else {
                LiveGoatCoreClientReconnect.SUPERVISOR_BASE_DELAY_MS * mult
            }
            return min(raw, LiveGoatCoreClientReconnect.SUPERVISOR_MAX_DELAY_MS)
        }

        fun overCapActiveUntil(nowMs: Long): Long? = overCapUntilMs?.takeIf { it > nowMs }

        fun nextDelayMs(nowMs: Long, unitSample: Double): Long {
            val clamped = if (unitSample.isFinite()) unitSample.coerceIn(0.0, 1.0) else 0.5
            val jitter = floor(ceilingMs().toDouble() * clamped).toLong()
            attempt += 1
            val until = overCapUntilMs
            if (until != null) {
                if (until <= nowMs) {
                    overCapUntilMs = null
                    return jitter
                }
                return maxOf(jitter, until - nowMs)
            }
            return jitter
        }

        fun onConnected(nowMs: Long) {
            connectedAtMs = nowMs
        }

        fun onDisconnected(nowMs: Long) {
            val connectedAt = connectedAtMs
            if (connectedAt != null && (nowMs - connectedAt) >= LiveGoatCoreClientReconnect.SUPERVISOR_HEALTHY_RESET_MS) {
                attempt = 0
            }
            connectedAtMs = null
        }

        fun recordOverCap(nowMs: Long): Long {
            val until = nowMs + LiveGoatCoreClientReconnect.OVER_CAP_FLOOR_MS
            val next = overCapUntilMs?.let { maxOf(it, until) } ?: until
            overCapUntilMs = next
            return next
        }
    }

    private fun nextUnitDoubleLocked(): Double {
        rngState += 0x9E37_79B9_7F4A_7C15uL
        var z = rngState
        z = (z xor (z shr 30)) * 0xBF58_476D_1CE4_E5B9uL
        z = (z xor (z shr 27)) * 0x94D0_49BB_1331_11EBuL
        val bits = (z xor (z shr 31)) shr 11
        return bits.toDouble() / (1uL shl 53).toDouble()
    }

    private fun allocateSocketIdLocked(envId: String): String {
        nextSockSeq += 1L
        return "sock-$envId-$nextSockSeq"
    }

    private fun entryLocked(envId: String): HostEntry = hosts.getOrPut(envId) { HostEntry() }

    private fun isHomeRoleLocked(envId: String): Boolean {
        if (config.maxActiveSockets <= 1) return true
        homeHostId?.let { return it == envId }
        val existingHome = homeSlot ?: return true
        return existingHome.environmentId == envId
    }

    private fun armDirectTimerLocked(nowMs: Long) {
        val direct = directSlot
        if (direct == null || !direct.connected) {
            directDeadlineMs = null
            directDeadlineReason = null
            directSettlePending = false
            return
        }
        when {
            !foreground -> {
                directDeadlineMs = nowMs + LiveGoatCoreClientReconnect.DIRECT_BACKGROUND_CLOSE_MS
                directDeadlineReason = SupervisorEvictionKind.BACKGROUND
                directSettlePending = false
            }
            focusedHostId != null && focusedHostId != direct.environmentId -> {
                directDeadlineMs = nowMs + LiveGoatCoreClientReconnect.DIRECT_SWITCH_GRACE_MS
                directDeadlineReason = SupervisorEvictionKind.SWITCH_GRACE
                directSettlePending = false
            }
            else -> {
                val idleMs = if (direct.isDirectLan) {
                    LiveGoatCoreClientReconnect.DIRECT_LAN_IDLE_CLOSE_MS
                } else {
                    LiveGoatCoreClientReconnect.DIRECT_RELAY_IDLE_CLOSE_MS
                }
                directDeadlineMs = nowMs + idleMs
                directDeadlineReason = SupervisorEvictionKind.IDLE
                directSettlePending = false
            }
        }
    }

    private fun evictDirectSlotLocked(reason: SupervisorEvictionKind, actions: MutableList<SupervisorAction>) {
        val slot = directSlot ?: return
        directSlot = null
        directDeadlineMs = null
        directDeadlineReason = null
        directSettlePending = false
        actions += SupervisorAction.CloseSocket(slot.environmentId, slot.socketId, reason)
        hosts[slot.environmentId]?.let { entry ->
            if (reason != SupervisorEvictionKind.BACKGROUND) entry.desired = false
            entry.awaitingPongDeadlineMs = null
            entry.state = SupervisorHostState.Disconnected
        }
    }

    private fun evictHomeSlotLocked(reason: SupervisorEvictionKind, actions: MutableList<SupervisorAction>) {
        val slot = homeSlot ?: return
        homeSlot = null
        actions += SupervisorAction.CloseSocket(slot.environmentId, slot.socketId, reason)
        hosts[slot.environmentId]?.let { entry ->
            if (reason != SupervisorEvictionKind.BACKGROUND) entry.desired = false
            entry.awaitingPongDeadlineMs = null
            entry.state = SupervisorHostState.Disconnected
        }
    }

    private fun clearHostSlotLocked(envId: String) {
        if (homeSlot?.environmentId == envId) homeSlot = null
        if (directSlot?.environmentId == envId) {
            directSlot = null
            directDeadlineMs = null
            directDeadlineReason = null
            directSettlePending = false
        }
    }

    private fun onTransportFailureLocked(
        envId: String,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ): SupervisorHostState {
        clearHostSlotLocked(envId)
        val sample = nextUnitDoubleLocked()
        val entry = entryLocked(envId)
        entry.awaitingPongDeadlineMs = null
        entry.onDisconnected(nowMs)
        if (closeCode == LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP) {
            entry.recordOverCap(nowMs)
        }
        val safeReason = if (closeCode == LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP) {
            "ERR_PEN_OVER_CAP"
        } else {
            reason.ifBlank { "transport_closed" }
        }
        entry.lastError = safeReason

        if (entry.revoked || !entry.desired) {
            entry.state = SupervisorHostState.Disconnected
            return entry.state
        }
        if (!foreground) {
            entry.state = SupervisorHostState.Suspended(resumeDesired = true, suspendedAtMs = nowMs)
            return entry.state
        }
        entry.consecutiveFailures += 1
        if (entry.consecutiveFailures >= config.circuitFailureThreshold) {
            val baseUntil = nowMs + config.circuitCooldownMs
            val until = entry.overCapActiveUntil(nowMs)?.let { maxOf(it, baseUntil) } ?: baseUntil
            entry.circuitOpenUntilMs = until
            entry.state = SupervisorHostState.CircuitOpen(
                openedAtMs = nowMs,
                cooldownUntilMs = until,
                consecutiveFailures = entry.consecutiveFailures,
                reason = safeReason,
            )
            return entry.state
        }
        val delayMs = entry.nextDelayMs(nowMs, sample)
        entry.state = SupervisorHostState.Backoff(
            attempt = entry.attempt,
            retryAtMs = nowMs + delayMs,
            lastError = safeReason,
        )
        return entry.state
    }

    override fun syncCatalog(hosts: List<SupervisorHostSpec>, homeHostId: String?): List<SupervisorAction> =
        synchronized(lock) {
            val actions = mutableListOf<SupervisorAction>()
            for (h in hosts) catalog[h.environmentId] = h
            if (!homeHostId.isNullOrBlank()) {
                this.homeHostId = homeHostId
                if (directSlot?.environmentId == homeHostId) {
                    evictDirectSlotLocked(SupervisorEvictionKind.REPLACED, actions)
                }
            }
            actions
        }

    override fun setHomeHost(environmentId: String?): List<SupervisorAction> = synchronized(lock) {
        val actions = mutableListOf<SupervisorAction>()
        homeHostId = environmentId
        if (environmentId != null && directSlot?.environmentId == environmentId) {
            evictDirectSlotLocked(SupervisorEvictionKind.REPLACED, actions)
        }
        actions
    }

    override fun focusHost(environmentId: String?, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        focusedHostId = environmentId
        if (directSlot?.connected == true) armDirectTimerLocked(nowMs)
        emptyList()
    }

    override fun requestConnect(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val actions = mutableListOf<SupervisorAction>()
        val entry = entryLocked(environmentId)
        if (entry.revoked) return@synchronized actions
        entry.desired = true
        if (!foreground) {
            if (entry.state !is SupervisorHostState.Connected) {
                entry.state = SupervisorHostState.Suspended(resumeDesired = true, suspendedAtMs = nowMs)
            }
            return@synchronized actions
        }
        val circuitUntil = entry.circuitOpenUntilMs
        if (circuitUntil != null && circuitUntil > nowMs) return@synchronized actions
        val capUntil = entry.overCapActiveUntil(nowMs)
        if (capUntil != null) {
            if (entry.state !is SupervisorHostState.Connected && entry.state !is SupervisorHostState.Backoff) {
                entry.state = SupervisorHostState.Backoff(entry.attempt, capUntil, "ERR_PEN_OVER_CAP")
            }
            return@synchronized actions
        }

        val isHome = isHomeRoleLocked(environmentId)
        val sockId = allocateSocketIdLocked(environmentId)
        val isDirectLan = catalog[environmentId]?.isDirectLan == true
        if (isHome) {
            if (directSlot?.environmentId == environmentId) evictDirectSlotLocked(SupervisorEvictionKind.REPLACED, actions)
            if (homeSlot != null && homeSlot!!.environmentId != environmentId) {
                evictHomeSlotLocked(SupervisorEvictionKind.REPLACED, actions)
            }
            if (homeHostId == null) homeHostId = environmentId
            homeSlot = Slot(true, environmentId, sockId, isDirectLan, connected = false)
        } else {
            if (directSlot != null && directSlot!!.environmentId != environmentId) {
                evictDirectSlotLocked(SupervisorEvictionKind.REPLACED, actions)
            }
            directDeadlineMs = null
            directDeadlineReason = null
            directSettlePending = false
            directSlot = Slot(false, environmentId, sockId, isDirectLan, connected = false)
        }
        entry.state = SupervisorHostState.Connecting(entry.attempt + 1, sockId, nowMs)
        actions += SupervisorAction.DialSocket(environmentId, sockId, 0L)
        actions
    }

    override fun onSocketConnected(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val actions = mutableListOf<SupervisorAction>()
        val entry = entryLocked(environmentId)
        entry.desired = true
        val existingSlot = when {
            homeSlot?.environmentId == environmentId -> homeSlot
            directSlot?.environmentId == environmentId -> directSlot
            else -> null
        }
        val sockId = if (existingSlot != null) {
            existingSlot.connected = true
            if (!existingSlot.isHome) armDirectTimerLocked(nowMs)
            existingSlot.socketId
        } else {
            val isHome = isHomeRoleLocked(environmentId)
            val newId = allocateSocketIdLocked(environmentId)
            val isDirectLan = catalog[environmentId]?.isDirectLan == true
            if (isHome) {
                if (homeSlot != null && homeSlot!!.environmentId != environmentId) {
                    evictHomeSlotLocked(SupervisorEvictionKind.REPLACED, actions)
                }
                if (homeHostId == null) homeHostId = environmentId
                homeSlot = Slot(true, environmentId, newId, isDirectLan, connected = true)
            } else {
                if (directSlot != null && directSlot!!.environmentId != environmentId) {
                    evictDirectSlotLocked(SupervisorEvictionKind.REPLACED, actions)
                }
                directSlot = Slot(false, environmentId, newId, isDirectLan, connected = true)
                armDirectTimerLocked(nowMs)
            }
            newId
        }
        entry.consecutiveFailures = 0
        entry.circuitOpenUntilMs = null
        entry.onConnected(nowMs)
        entry.lastKeepaliveSentAtMs = null
        entry.awaitingPongDeadlineMs = null
        entry.state = SupervisorHostState.Connected(sockId, nowMs, nowMs)
        actions
    }

    override fun onSocketActivity(environmentId: String, nowMs: Long): Boolean = synchronized(lock) {
        val entry = hosts[environmentId] ?: return@synchronized false
        val state = entry.state as? SupervisorHostState.Connected ?: return@synchronized false
        val effective = maxOf(state.lastActivityAtMs, nowMs)
        entry.state = state.copy(lastActivityAtMs = effective)
        entry.awaitingPongDeadlineMs = null
        if (directSlot?.environmentId == environmentId &&
            directSlot?.connected == true &&
            foreground &&
            directDeadlineReason == SupervisorEvictionKind.IDLE
        ) {
            val prev = directDeadlineMs ?: 0L
            armDirectTimerLocked(effective)
            directDeadlineMs = maxOf(directDeadlineMs ?: 0L, prev)
        }
        true
    }

    override fun onSocketClosed(
        environmentId: String,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ): SupervisorHostState = synchronized(lock) {
        val entry = entryLocked(environmentId)
        val current = entry.state
        if (current is SupervisorHostState.CircuitOpen && current.cooldownUntilMs > nowMs) {
            return@synchronized current
        }
        if (!entry.desired && !entry.revoked) entry.desired = true
        onTransportFailureLocked(environmentId, closeCode, reason, nowMs)
    }

    override fun requestDisconnect(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        val actions = mutableListOf<SupervisorAction>()
        if (homeSlot?.environmentId == environmentId) {
            val s = homeSlot!!
            homeSlot = null
            actions += SupervisorAction.CloseSocket(environmentId, s.socketId, SupervisorEvictionKind.REPLACED)
        }
        if (directSlot?.environmentId == environmentId) {
            val s = directSlot!!
            directSlot = null
            directDeadlineMs = null
            directDeadlineReason = null
            actions += SupervisorAction.CloseSocket(environmentId, s.socketId, SupervisorEvictionKind.REPLACED)
        }
        val entry = entryLocked(environmentId)
        entry.desired = false
        entry.consecutiveFailures = 0
        entry.circuitOpenUntilMs = null
        entry.awaitingPongDeadlineMs = null
        entry.state = SupervisorHostState.Disconnected
        actions
    }

    override fun revokeHost(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        val actions = requestDisconnect(environmentId)
        val entry = entryLocked(environmentId)
        entry.revoked = true
        entry.desired = false
        entry.state = SupervisorHostState.Disconnected
        actions
    }

    override fun clearHostForManualRetry(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        clearHostSlotLocked(environmentId)
        hosts.remove(environmentId)
        emptyList()
    }

    override fun setForeground(active: Boolean, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val prev = foreground
        foreground = active
        if (prev == active) return@synchronized emptyList()
        val actions = mutableListOf<SupervisorAction>()
        if (!active) {
            if (homeSlot?.connected == false) {
                val s = homeSlot!!
                homeSlot = null
                actions += SupervisorAction.CloseSocket(s.environmentId, s.socketId, SupervisorEvictionKind.BACKGROUND)
            }
            if (directSlot?.connected == false) {
                val s = directSlot!!
                directSlot = null
                directDeadlineMs = null
                actions += SupervisorAction.CloseSocket(s.environmentId, s.socketId, SupervisorEvictionKind.BACKGROUND)
            } else if (directSlot?.connected == true) {
                armDirectTimerLocked(nowMs)
            }
            for (entry in hosts.values) {
                entry.awaitingPongDeadlineMs = null
                if (!entry.revoked && entry.desired &&
                    entry.state !is SupervisorHostState.Connected &&
                    entry.state !is SupervisorHostState.Suspended
                ) {
                    entry.state = SupervisorHostState.Suspended(resumeDesired = true, suspendedAtMs = nowMs)
                }
            }
        } else {
            if (directSlot?.connected == true) armDirectTimerLocked(nowMs)
            for ((envId, entry) in hosts) {
                if (entry.revoked) continue
                val st = entry.state
                if (st is SupervisorHostState.Connected) {
                    if ((nowMs - st.lastActivityAtMs) >= LiveGoatCoreClientReconnect.QUIET_RESUME_MS) {
                        if (entry.awaitingPongDeadlineMs == null) {
                            entry.awaitingPongDeadlineMs = nowMs + SUPERVISOR_PONG_TIMEOUT_MS
                        }
                        actions += SupervisorAction.ProbeSocket(envId, st.socketId)
                    }
                    continue
                }
                if (!entry.desired || st is SupervisorHostState.Connecting) continue
                // Mirror Rust governor_lifecycle::reconcile_eligible_hosts (P1-4a): restore active
                // CircuitOpen / 4430 Backoff deadlines out of Suspended instead of stranding offline.
                val circuitUntil = entry.circuitOpenUntilMs
                val overCapUntil = entry.overCapActiveUntil(nowMs)
                when {
                    circuitUntil != null && circuitUntil > nowMs -> {
                        entry.state = SupervisorHostState.CircuitOpen(
                            openedAtMs = nowMs,
                            cooldownUntilMs = circuitUntil,
                            consecutiveFailures = entry.consecutiveFailures,
                            reason = entry.lastError.ifBlank { "circuit_open" },
                        )
                    }
                    overCapUntil != null -> {
                        entry.state = SupervisorHostState.Backoff(
                            attempt = entry.attempt,
                            retryAtMs = overCapUntil,
                            lastError = "ERR_PEN_OVER_CAP",
                        )
                    }
                    st is SupervisorHostState.Suspended && st.resumeDesired -> {
                        entry.attempt = 0
                        entry.state = SupervisorHostState.Disconnected
                    }
                }
            }
        }
        actions
    }

    override fun onNetworkPathChanged(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        for (entry in hosts.values) {
            entry.attempt = 0
            if (!entry.revoked && entry.overCapActiveUntil(nowMs) == null) {
                entry.consecutiveFailures = 0
                entry.circuitOpenUntilMs = null
                if (entry.state is SupervisorHostState.CircuitOpen) {
                    entry.state = SupervisorHostState.Disconnected
                }
            }
        }
        emptyList()
    }

    override fun tick(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val actions = mutableListOf<SupervisorAction>()
        val deadline = directDeadlineMs
        val reason = directDeadlineReason
        if (deadline != null && reason != null && nowMs >= deadline) {
            if (reason == SupervisorEvictionKind.BACKGROUND && !directSettlePending) {
                directSettlePending = true
                directDeadlineMs = nowMs + LiveGoatCoreClientReconnect.MOBILE_RESUME_SETTLE_MS
            } else {
                evictDirectSlotLocked(reason, actions)
            }
        }
        val expiredKeepalives = mutableListOf<Pair<String, String>>()
        for ((envId, entry) in hosts) {
            if (entry.revoked) continue
            when (val st = entry.state) {
                is SupervisorHostState.Connected -> {
                    if (!foreground) continue
                    val pongDeadline = entry.awaitingPongDeadlineMs
                    if (pongDeadline != null && nowMs >= pongDeadline) {
                        entry.awaitingPongDeadlineMs = null
                        entry.lastKeepaliveSentAtMs = null
                        expiredKeepalives += envId to st.socketId
                        continue
                    }
                    if ((nowMs - st.lastActivityAtMs) >= config.keepaliveIntervalMs) {
                        val lastSent = entry.lastKeepaliveSentAtMs
                        if (lastSent == null || (nowMs - lastSent) >= config.keepaliveIntervalMs) {
                            entry.lastKeepaliveSentAtMs = nowMs
                            if (entry.awaitingPongDeadlineMs == null) {
                                entry.awaitingPongDeadlineMs = nowMs + SUPERVISOR_PONG_TIMEOUT_MS
                            }
                            actions += SupervisorAction.SendKeepalivePing(envId, st.socketId)
                        }
                    }
                }
                is SupervisorHostState.CircuitOpen -> {
                    if (foreground && nowMs >= st.cooldownUntilMs && entry.desired && entry.overCapActiveUntil(nowMs) == null) {
                        entry.circuitOpenUntilMs = null
                    }
                }
                else -> Unit
            }
        }
        for ((envId, sockId) in expiredKeepalives) {
            actions += SupervisorAction.CloseSocket(envId, sockId, SupervisorEvictionKind.KEEPALIVE_TIMEOUT)
            onTransportFailureLocked(envId, null, "timeout", nowMs)
        }
        actions
    }

    override fun hostState(environmentId: String): SupervisorHostState = synchronized(lock) {
        hosts[environmentId]?.state ?: SupervisorHostState.Disconnected
    }

    override fun isRevoked(environmentId: String): Boolean = synchronized(lock) {
        hosts[environmentId]?.revoked == true
    }

    override fun activeSocketCount(): Int = synchronized(lock) {
        (if (homeSlot != null) 1 else 0) + (if (directSlot != null) 1 else 0)
    }

    override fun close() = Unit
}
