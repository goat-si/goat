package si.goat.mobile.core.transport

import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.DirectLinkHealthUniFfi

/** What the connection to one computer does now (Rust `FfiLinkPhase`). */
enum class LinkPhase { CONNECTED, SYNCING, PROBING, RECONNECTING, DEGRADED, SUSPENDED, OFFLINE }

/** Rust `FfiLinkHealth`. [showSlowNotice] alone decides whether a screen may say that the connection is slow. */
internal data class LinkHealth(
    val environmentId: String,
    val phase: LinkPhase,
    val phaseElapsedMs: Long = 0L,
    val showSlowNotice: Boolean = false,
    val dialBlockedUntilMs: Long? = null,
    val nextRetryAtMs: Long? = null,
    val routeKind: String? = null,
    val viaHubId: String? = null,
    val smoothedRttMs: Long? = null,
    val lastRttMs: Long? = null,
    val lastInboundAgeMs: Long? = null,
)

/** Rust `FfiPenSocketLinkHealth`. [idleMs] counts from the last byte, also from one in the middle of a large frame. */
data class SocketLinkHealth(
    val socketId: String,
    val idleMs: Long,
    val uplinkBusy: Boolean,
    val showSlowNotice: Boolean = false,
    val generation: Long = 0L,
    val path: String? = null,
    val phaseElapsedMs: Long? = null,
    val hostSmoothedRttMs: Long? = null,
    val hostLastRttMs: Long? = null,
    val linkSmoothedRttMs: Long? = null,
)

/** What a supervisor hears about a socket right before each tick. */
internal data class LinkProgress(
    val idleMs: Long,
    val uplinkBusy: Boolean,
    /** A frame has arrived in part. The value is when the last whole one did, which names it. */
    val partialAfterMs: Long? = null,
) {
    /** What is under way now and makes an answer late, or null. Two values are equal while it is the same transfer. */
    val transfer: Any? get() = if (uplinkBusy) "upload" else partialAfterMs
}

/**
 * The link rules of Rust `SupervisorHandle`, under its names. [LocalLinkHealth] applies them while the linked library lacks them.
 * The `note` functions tell it what the Rust supervisor learns by itself.
 */
internal interface SupervisorLinkBinding {
    /** The supervisor itself says when a silent connection ends. Otherwise [KeepaliveMonitors] does. */
    val ownsKeepaliveDeadline: Boolean

    fun setForegroundKeepaliveEnabled(enabled: Boolean, nowMs: Long)
    fun setParallelReplacementEnabled(enabled: Boolean, nowMs: Long)
    fun onForegroundWake(nowMs: Long)
    fun onNetworkPathChange(nowMs: Long)
    fun onInboundProgress(environmentId: String, socketId: String, idleMs: Long, uplinkBusy: Boolean, nowMs: Long)
    fun onKeepalivePong(environmentId: String, socketId: String, nowMs: Long)
    fun setHostSyncing(environmentId: String, syncing: Boolean, nowMs: Long)
    fun linkHealth(environmentId: String, nowMs: Long): LinkHealth?
    fun nextDeadlineMs(nowMs: Long): Long?

    /** The second socket [socketId] the supervisor asked for ended, or was never dialled, before it took over. */
    fun onReplacementClosed(environmentId: String, socketId: String, closeCode: Int?, reason: String, nowMs: Long) = Unit
    /** Computers that need a second socket now. A Rust supervisor asks for them with its other commands. */
    fun takeDueReplacements(nowMs: Long): List<String> = emptyList()

    fun noteAsked(environmentId: String, nowMs: Long) = Unit
    fun noteDialling(environmentId: String, nowMs: Long) = Unit
    fun noteConnected(environmentId: String) = Unit
    fun noteLost(environmentId: String, nowMs: Long) = Unit
    fun noteOverCap(environmentId: String, nowMs: Long) = Unit
}

/**
 * After the network changed or the app came back: no old tunnel takes a new session. Only the stale ones where the library can
 * tell them apart, so a voice call keeps the tunnel that works. Returns how many tunnel sets were reached, when that is known.
 */
internal fun retireOldPenTunnels(): Int? = if (DirectLinkHealthUniFfi.penRetireStaleTunnels()) null else DirectCoreUtilityUniFfi.penRetireTunnels()
