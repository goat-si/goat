package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.RustRpcFfiAdapter

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection.
 */
internal object DirectHostRpcUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun tryCreate(maxPendingPerEnv: Int): RustRpcFfiAdapter? = null

    fun defaultRemoteCommandGateFlags(): RustRemoteCommandGateFlags? = null

    fun allSupportedRemoteCommandGateFlags(): RustRemoteCommandGateFlags? = null

    fun buildRoutedRpcEnvelope(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable

    fun buildRoutedRpcEnvelopeWithGates(
        method: String,
        paramsJson: String,
        targetNodeId: String,
        targetMachineName: String?,
        transportEnvId: String,
        reqId: String,
        clientRequestId: String?,
        gateFlags: RustRemoteCommandGateFlags?,
    ): RustRoutedRpcResult = RustRoutedRpcResult.Unavailable
}
