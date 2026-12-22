package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.NativeClientHandle
import si.goat.mobile.features.settings.ThreadBaselineCache

/**
 * Measures and removes offline copies through the Rust client that has their databases open. Android's own SQLite must
 * never open those files in this process: closing one would drop the locks Rust holds.
 */
internal object DirectThreadBaselineCacheUniFfi {
    fun open(bridge: NativeClientBridge): ThreadBaselineCache? = handleOf(bridge)?.let(::Adapter)

    /** This computer has sent all its cards since the last clear, so Rust may save its cursor again. */
    fun cardSyncRestarted(bridge: NativeClientBridge, environmentId: String) {
        handleOf(bridge)?.cardSyncRestarted(environmentId)
    }

    private fun handleOf(bridge: NativeClientBridge): NativeClientHandle? =
        (bridge as? UniFFINativeClientBridge)?.rawHandle as? NativeClientHandle

    private class Adapter(private val handle: NativeClientHandle) : ThreadBaselineCache {
        override fun sizes(): Map<String, Long> = handle.machineCacheSizes().machines.associate { it.machineId to it.totalBytes.toLong() }

        override fun clear(environmentId: String?) {
            if (environmentId != null) {
                handle.clearMachineCache(environmentId)
                return
            }
            handle.clearAllCaches()
            // Rust leaves these to the app. The next connection asks for them again (RN client-cache-state.ts).
            handle.penTransport().use { it.clearDirectAddrs() }
        }
    }
}
