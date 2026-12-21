package si.goat.mobile.core.ffi

import si.goat.mobile.core.transport.PenChannel

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectPenHttpMediaUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun open(channel: PenChannel): DirectPenHttpMediaHandle {
        throw UnsupportedOperationException(
            "UniFFI PenHttpMedia bindings are not compiled in headless stub builds ($channel).",
        )
    }
}
