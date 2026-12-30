package si.goat.mobile.core.transport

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
    // Not at the top of the file: a build without the library also compiles the stand-in file of the same name.
    private companion object {
        const val OVER_CAP_ERROR = "ERR_PEN_OVER_CAP"
    }

    /** The relay has no room for another phone. */
    val isOverCap: Boolean
        get() = (this as? CircuitOpen)?.reason == OVER_CAP_ERROR || (this as? Backoff)?.lastError == OVER_CAP_ERROR

    fun isDialBlocked(nowMs: Long): Boolean =
        (this is CircuitOpen && cooldownUntilMs > nowMs) || (this is Backoff && lastError == OVER_CAP_ERROR && retryAtMs > nowMs)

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
    val environmentId: String

    data class DialSocket(override val environmentId: String, val socketId: String, val delayMs: Long) : SupervisorAction
    data class CloseSocket(
        override val environmentId: String,
        val socketId: String,
        val reason: SupervisorEvictionKind,
    ) : SupervisorAction
    data class SendKeepalivePing(override val environmentId: String, val socketId: String) : SupervisorAction
    data class ProbeSocket(override val environmentId: String, val socketId: String) : SupervisorAction
}

internal data class DialSlotDecision(
    val permitted: Boolean,
    val evictedEnvironmentIds: List<String> = emptyList(),
)

internal interface SupervisorFleetBinding : AutoCloseable {
    val isNativeRust: Boolean
    /** The link rules of the library, or null when it has none. */
    val link: SupervisorLinkBinding? get() = null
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
    /** The id of the dial the supervisor waits for, or of the socket that came of it. Null once it gave that dial up. */
    fun trackedSocketId(environmentId: String): String? = null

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
