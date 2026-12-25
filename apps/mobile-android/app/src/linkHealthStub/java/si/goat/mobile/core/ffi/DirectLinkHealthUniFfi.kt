package si.goat.mobile.core.ffi

import si.goat.mobile.core.transport.SocketLinkHealth
import si.goat.mobile.core.transport.SupervisorFleetBinding

/** Compiled while the linked library has no link rules and no `client-ping/1`. `src/linkHealthDirect` takes over once it has them. */
internal object DirectLinkHealthUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    /** Gives the supervisor of [handle] the link rules of the library. */
    @Suppress("UNUSED_PARAMETER") fun attach(handle: Any, supervisor: SupervisorFleetBinding): SupervisorFleetBinding = supervisor

    @Suppress("UNUSED_PARAMETER") fun socketLinkHealth(transport: Any?, socketId: String): SocketLinkHealth? = null

    /** Null when the library cannot offer `client-ping/1`. */
    @Suppress("UNUSED_PARAMETER") fun offerTransportCapabilitiesWithPing(
        transport: Any?, socketId: String, reqId: String,
        includeZstd: Boolean, includeSchemaBinary: Boolean, includeTerminalBinary: Boolean, includeClientPing: Boolean,
    ): Boolean? = null

    @Suppress("UNUSED_PARAMETER") fun isClientPingGranted(transport: Any?, socketId: String): Boolean = false

    /** The id the answer carries, or null when nothing was sent. */
    @Suppress("UNUSED_PARAMETER") fun sendClientPing(transport: Any?, socketId: String): Long? = null

    /** False when the library cannot tell a stale tunnel from a working one. */
    fun penRetireStaleTunnels(): Boolean = false
}
