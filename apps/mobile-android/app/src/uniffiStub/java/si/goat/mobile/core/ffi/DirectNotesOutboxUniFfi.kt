package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection.
 */
internal object DirectNotesOutboxUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun openFromBridge(
        bridge: NativeClientBridge,
        forceShellReopen: Boolean,
    ): Pair<RustNotesStoreBackend, Boolean>? =
        (bridge as? UniFFINativeClientBridge)?.openNotesStoreBackend(forceShellReopen)
}
