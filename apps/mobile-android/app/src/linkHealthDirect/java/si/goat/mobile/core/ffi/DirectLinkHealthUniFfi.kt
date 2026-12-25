package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiLinkHealth
import expo.modules.goatpenrs.core.FfiLinkPhase
import expo.modules.goatpenrs.core.FfiSupervisorException
import expo.modules.goatpenrs.core.PenTransportException
import expo.modules.goatpenrs.core.PenTransportManager
import expo.modules.goatpenrs.core.SupervisorHandle
import expo.modules.goatpenrs.core.penRetireStaleTunnels as nativePenRetireStaleTunnels
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.transport.LinkHealth
import si.goat.mobile.core.transport.LinkPhase
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.SocketLinkHealth
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.core.transport.SupervisorLinkBinding
import java.util.concurrent.ConcurrentHashMap

/** The link rules of Rust `SupervisorHandle` and the `client-ping/1` calls of `PenTransportManager` (zero reflection, R8-safe). */
internal object DirectLinkHealthUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    /** Gives the supervisor of [handle] the link rules of the library. */
    fun attach(handle: Any, supervisor: SupervisorFleetBinding): SupervisorFleetBinding =
        (handle as? SupervisorHandle)?.let { NativeLinkSupervisor(it, supervisor) } ?: supervisor

    fun socketLinkHealth(transport: Any?, socketId: String): SocketLinkHealth? = ask(transport) { manager ->
        manager.socketLinkHealth(socketId)?.let { raw ->
            SocketLinkHealth(
                socketId = raw.socketId, idleMs = raw.idleMs.toLong(), uplinkBusy = raw.uplinkBusy, showSlowNotice = raw.showSlowNotice,
                generation = raw.generation.toLong(), path = raw.path?.toString(), phaseElapsedMs = raw.phaseElapsedMs?.toLong(),
                hostSmoothedRttMs = raw.hostSmoothedRttMs?.toLong(), hostLastRttMs = raw.hostLastRttMs?.toLong(),
                linkSmoothedRttMs = raw.linkSmoothedRttMs?.toLong(),
            )
        }
    }

    /** Null when the library cannot offer `client-ping/1`. */
    fun offerTransportCapabilitiesWithPing(
        transport: Any?, socketId: String, reqId: String,
        includeZstd: Boolean, includeSchemaBinary: Boolean, includeTerminalBinary: Boolean, includeClientPing: Boolean,
    ): Boolean? {
        val manager = transport as? PenTransportManager ?: return null
        manager.offerTransportCapabilitiesWithPing(socketId, reqId, includeZstd, includeSchemaBinary, includeTerminalBinary, includeClientPing)
        return true
    }

    fun isClientPingGranted(transport: Any?, socketId: String): Boolean = ask(transport) { it.isClientPingGranted(socketId) } ?: false

    /** The id the answer carries, or null when nothing was sent. */
    fun sendClientPing(transport: Any?, socketId: String): Long? = ask(transport) { it.sendClientPing(socketId).toLong() }

    /** False when the library cannot tell a stale tunnel from a working one. */
    fun penRetireStaleTunnels(): Boolean = try {
        nativePenRetireStaleTunnels()
        true
    } catch (_: LinkageError) {
        false
    }

    private inline fun <T> ask(transport: Any?, call: (PenTransportManager) -> T?): T? = try {
        (transport as? PenTransportManager)?.let(call)
    } catch (_: PenTransportException) {
        null
    } catch (_: LinkageError) {
        null
    }
}

/**
 * [inner] knows one socket for each computer, the newest that was dialled. While a second one is on its way, or after it failed, that
 * is not the one in use, so what happens to the socket in use goes to [handle] under the id the supervisor has for it.
 */
private class NativeLinkSupervisor(
    private val handle: SupervisorHandle,
    private val inner: SupervisorFleetBinding,
) : SupervisorFleetBinding by inner, SupervisorLinkBinding {
    override val link: SupervisorLinkBinding get() = this
    override val ownsKeepaliveDeadline = true

    /**
     * Until when the relay refuses more (4430). Rust hears that only for sockets it asked for, and [inner] only for the one in use, so
     * the pause of a second socket is kept here. Neither a manual retry nor a socket that is still open ends it.
     */
    private val overCapUntilMs = ConcurrentHashMap<String, Long>()

    override fun noteOverCap(environmentId: String, nowMs: Long) {
        overCapUntilMs.merge(environmentId, nowMs + LiveGoatCoreClientReconnect.OVER_CAP_FLOOR_MS, ::maxOf)
    }

    private fun overCapUntil(environmentId: String, nowMs: Long): Long? {
        val until = overCapUntilMs[environmentId] ?: return null
        if (until > nowMs) return until
        overCapUntilMs.remove(environmentId, until)
        return null
    }

    private fun socketInUse(environmentId: String): String? = (inner.hostState(environmentId) as? SupervisorHostState.Connected)?.socketId

    override fun onSocketActivity(environmentId: String, nowMs: Long): Boolean {
        val socketId = socketInUse(environmentId) ?: return inner.onSocketActivity(environmentId, nowMs)
        return call("onSocketActivity") { handle.onSocketActivity(environmentId, socketId, nowMs.u()); true } ?: false
    }

    override fun onSocketClosed(environmentId: String, closeCode: Int?, reason: String, nowMs: Long): SupervisorHostState {
        val inUse = socketInUse(environmentId)
        val state = inner.onSocketClosed(environmentId, closeCode, reason, nowMs)
        if (inUse == null || (state as? SupervisorHostState.Connected)?.socketId != inUse) return state
        onReplacementClosed(environmentId, inUse, closeCode, reason, nowMs)
        return inner.hostState(environmentId)
    }

    override fun onReplacementClosed(environmentId: String, socketId: String, closeCode: Int?, reason: String, nowMs: Long) {
        call("onSocketClosed") { handle.onSocketClosed(environmentId, socketId, closeCode?.takeIf { it in 0..65_535 }?.toUShort(), reason, nowMs.u()) }
    }

    override fun setForegroundKeepaliveEnabled(enabled: Boolean, nowMs: Long) {
        call("setForegroundKeepaliveEnabled") { handle.setForegroundKeepaliveEnabled(enabled, nowMs.u()) }
    }

    override fun setParallelReplacementEnabled(enabled: Boolean, nowMs: Long) {
        call("setParallelReplacementEnabled") { handle.setParallelReplacementEnabled(enabled, nowMs.u()) }
    }

    // The report repeats what the next tick hands out as commands.
    override fun onForegroundWake(nowMs: Long) { call("onForegroundWake") { handle.onForegroundWake(nowMs.u()) } }
    override fun onNetworkPathChange(nowMs: Long) { call("onNetworkPathChange") { handle.onNetworkPathChange(nowMs.u()) } }

    override fun onInboundProgress(environmentId: String, socketId: String, idleMs: Long, uplinkBusy: Boolean, nowMs: Long) {
        call("onInboundProgress") { handle.onInboundProgress(environmentId, socketId, idleMs.u(), uplinkBusy, nowMs.u()) }
    }

    override fun onKeepalivePong(environmentId: String, socketId: String, nowMs: Long) {
        call("onKeepalivePong") { handle.onKeepalivePong(environmentId, socketId, nowMs.u()) }
    }

    override fun setHostSyncing(environmentId: String, syncing: Boolean, nowMs: Long) {
        call("setHostSyncing") { handle.setHostSyncing(environmentId, syncing, nowMs.u()) }
    }

    override fun linkHealth(environmentId: String, nowMs: Long): LinkHealth? {
        val until = overCapUntil(environmentId, nowMs)
        val health = call("linkHealth") { handle.linkHealth(environmentId, nowMs.u()).toDomain() } ?: return null
        return if (until == null) health else health.copy(dialBlockedUntilMs = maxOf(until, health.dialBlockedUntilMs ?: until))
    }
    override fun nextDeadlineMs(nowMs: Long): Long? = call("nextDeadlineMs") { handle.nextDeadlineMs(nowMs.u())?.toLong() }

    private fun Long.u(): ULong = coerceAtLeast(0L).toULong()

    private inline fun <T> call(name: String, block: () -> T): T? = try {
        block()
    } catch (error: FfiSupervisorException) {
        GoatCoreLog.w("SupervisorHandle.$name was refused: ${error.message}")
        null
    }
}

private fun FfiLinkHealth.toDomain() = LinkHealth(
    environmentId = environmentId,
    phase = when (phase) {
        FfiLinkPhase.CONNECTED -> LinkPhase.CONNECTED
        FfiLinkPhase.SYNCING -> LinkPhase.SYNCING
        FfiLinkPhase.PROBING -> LinkPhase.PROBING
        FfiLinkPhase.RECONNECTING -> LinkPhase.RECONNECTING
        FfiLinkPhase.DEGRADED -> LinkPhase.DEGRADED
        FfiLinkPhase.SUSPENDED -> LinkPhase.SUSPENDED
        FfiLinkPhase.OFFLINE -> LinkPhase.OFFLINE
    },
    phaseElapsedMs = phaseElapsedMs.toLong(), showSlowNotice = showSlowNotice, dialBlockedUntilMs = dialBlockedUntilMs?.toLong(),
    nextRetryAtMs = nextRetryAtMs?.toLong(), routeKind = routeKind?.toString(), viaHubId = viaHubId,
    smoothedRttMs = smoothedRttMs?.toLong(), lastRttMs = lastRttMs?.toLong(), lastInboundAgeMs = lastInboundAgeMs?.toLong(),
)
