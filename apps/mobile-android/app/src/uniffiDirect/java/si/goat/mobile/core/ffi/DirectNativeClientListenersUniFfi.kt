package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiNativeWakeSignal
import expo.modules.goatpenrs.core.NativeClientHandle
import expo.modules.goatpenrs.core.NativeClientWakeListener
import expo.modules.goatpenrs.core.PenCloseEvent
import expo.modules.goatpenrs.core.PenOpenOptions
import expo.modules.goatpenrs.core.PenPathKind
import expo.modules.goatpenrs.core.PenSocketListener
import expo.modules.goatpenrs.core.PenTransportManager
import java.util.concurrent.Executor
import java.util.concurrent.RejectedExecutionException

/**
 * Direct compile-time UniFFI listener adapters (zero reflection, 100% R8-safe) for
 * `NativeClientWakeListener` and `PenSocketListener`.
 */
internal object DirectNativeClientListenersUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun subscribeWake(
        handle: Any,
        callbackExecutor: Executor,
        onWake: (revision: Long, pendingChanges: Long) -> Unit,
    ): Long? {
        val nativeHandle = handle as? NativeClientHandle ?: return null
        val listener = object : NativeClientWakeListener {
            override fun onNativeChangesAvailable(signal: FfiNativeWakeSignal) {
                val rev = signal.revision.toLong()
                val pending = signal.pendingChanges.toLong()
                try {
                    callbackExecutor.execute { runCatching { onWake(rev, pending) } }
                } catch (_: RejectedExecutionException) {
                }
            }
        }
        return nativeHandle.subscribeWake(listener).toLong()
    }

    fun openPenSocket(
        penTransport: Any,
        options: PenOpenSocketRequest,
        dispatcher: UniFFIPenSocketProxy.Dispatcher,
    ): Boolean {
        val nativeTransport = penTransport as? PenTransportManager ?: return false
        val ffiOpts = PenOpenOptions(
            socketId = options.socketId,
            generation = options.generation.coerceAtLeast(0L).toULong(),
            nodeId = options.nodeId,
            remoteNoisePubB64 = options.remoteNoisePubB64,
            localNoiseKeyB64 = options.localNoiseKeyB64,
            localSignKeyB64 = options.localSignKeyB64,
            relays = options.relays,
            fallbackRelays = options.fallbackRelays,
            direct = options.direct,
            service = options.service,
            wsPath = options.wsPath,
            timeoutMs = options.timeoutMs.coerceAtLeast(0L).toULong(),
        )
        val listener = object : PenSocketListener {
            override fun onOpen(socketId: String, generation: ULong, path: PenPathKind) {
                dispatcher.onOpen(socketId, path.name)
            }

            override fun onTextFrame(socketId: String, generation: ULong, text: String) {
                dispatcher.onTextFrame(socketId, text)
            }

            override fun onBinaryFrame(socketId: String, generation: ULong, data: ByteArray) {
                dispatcher.onBinaryFrame(socketId, data)
            }

            override fun onClose(event: PenCloseEvent) {
                dispatcher.onClose(
                    socketId = event.socketId,
                    code = event.code.toInt(),
                    reason = event.reason,
                    clean = event.clean,
                    refusalReason = event.refusalReason,
                    error = event.error,
                )
            }
        }
        nativeTransport.openSocket(ffiOpts, listener)
        return true
    }

    /** Ends the pause after an empty answer about direct addresses, and the requests for them that are on their way. */
    fun noteNetworkChanged(penTransport: Any) {
        (penTransport as? PenTransportManager)?.directHintCache()?.use { it.noteNetworkChanged() }
    }

    fun offerClientWsZstd(
        penTransport: Any,
        socketId: String,
        reqId: String,
        includeSchemaBinary: Boolean = false,
    ): Boolean {
        val nativeTransport = penTransport as? PenTransportManager ?: return false
        nativeTransport.offerClientWsZstd(socketId, reqId, includeSchemaBinary)
        return true
    }
}
