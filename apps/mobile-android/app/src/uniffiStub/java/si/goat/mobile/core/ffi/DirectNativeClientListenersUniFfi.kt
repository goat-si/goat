package si.goat.mobile.core.ffi

import java.util.concurrent.Executor

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectNativeClientListenersUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun subscribeWake(
        handle: Any,
        callbackExecutor: Executor,
        onWake: (revision: Long, pendingChanges: Long) -> Unit,
    ): Long? = null

    fun openPenSocket(
        penTransport: Any,
        options: PenOpenSocketRequest,
        dispatcher: UniFFIPenSocketProxy.Dispatcher,
    ): Boolean = false

    fun offerClientWsZstd(
        penTransport: Any,
        socketId: String,
        reqId: String,
        includeSchemaBinary: Boolean = false,
    ): Boolean = false

    @Suppress("UNUSED_PARAMETER") fun noteNetworkChanged(penTransport: Any) = Unit
}
