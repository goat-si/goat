package si.goat.mobile.core.ffi

import si.goat.mobile.features.settings.ThreadBaselineCache

/** Builds without the Rust library keep no saved threads. */
internal object DirectThreadBaselineCacheUniFfi {
    @Suppress("UNUSED_PARAMETER")
    fun open(bridge: NativeClientBridge): ThreadBaselineCache? = null

    @Suppress("UNUSED_PARAMETER")
    fun cardSyncRestarted(bridge: NativeClientBridge, environmentId: String) = Unit
}
