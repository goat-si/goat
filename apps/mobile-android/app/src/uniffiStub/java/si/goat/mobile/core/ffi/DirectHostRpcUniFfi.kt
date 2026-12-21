package si.goat.mobile.core.ffi

import si.goat.mobile.core.rpc.RustRpcFfiAdapter

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection.
 */
internal object DirectHostRpcUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun tryCreate(maxPendingPerEnv: Int): RustRpcFfiAdapter? = null
}
