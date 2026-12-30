package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.PenChannel as NativePenChannel
import expo.modules.goatpenrs.core.PenHttpCompletion
import expo.modules.goatpenrs.core.PenHttpFailure
import expo.modules.goatpenrs.core.PenHttpMedia
import expo.modules.goatpenrs.core.defaultPenHttpMediaConfig
import si.goat.mobile.core.transport.PenChannel

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for `PenHttpMedia`
 * and `PenHttpCompletion`.
 */
internal object DirectPenHttpMediaUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun open(channel: PenChannel): DirectPenHttpMediaHandle {
        val nativeChannel = when (channel) {
            PenChannel.DEV -> NativePenChannel.DEV
            PenChannel.RELEASE -> NativePenChannel.RELEASE
        }
        val service = PenHttpMedia(defaultPenHttpMediaConfig(nativeChannel))
        return DirectHandle(service)
    }

    private class DirectHandle(private val service: PenHttpMedia) : DirectPenHttpMediaHandle {
        override fun fetchToSink(
            requestJson: String,
            onSuccess: (String) -> Unit,
            onFailure: (String) -> Unit,
        ) {
            service.fetchToSink(requestJson, completion(onSuccess, onFailure))
        }

        override fun uploadBytes(
            requestJson: String,
            body: ByteArray,
            onSuccess: (String) -> Unit,
            onFailure: (String) -> Unit,
        ) {
            service.uploadBytes(requestJson, body, null, completion(onSuccess, onFailure))
        }

        override fun uploadFile(
            requestJson: String,
            onSuccess: (String) -> Unit,
            onFailure: (String) -> Unit,
        ) {
            service.upload(requestJson, completion(onSuccess, onFailure))
        }

        override fun registerMediaProxyRoute(
            requestJson: String,
            onSuccess: (String) -> Unit,
            onFailure: (String) -> Unit,
        ) {
            service.registerMediaProxyRoute(requestJson, completion(onSuccess, onFailure))
        }

        override fun unregisterMediaProxyRoute(routeUrl: String) {
            service.unregisterMediaProxyRoute(routeUrl)
        }

        override fun cancel(requestId: String) {
            service.cancel(requestId)
        }

        override fun evict() {
            service.evict()
        }

        private fun completion(
            onSuccess: (String) -> Unit,
            onFailure: (String) -> Unit,
        ): PenHttpCompletion = object : PenHttpCompletion {
            override fun onSuccess(resultJson: String) = onSuccess(resultJson)
            override fun onFailure(failure: PenHttpFailure) = onFailure(failure.message)
        }
    }
}
