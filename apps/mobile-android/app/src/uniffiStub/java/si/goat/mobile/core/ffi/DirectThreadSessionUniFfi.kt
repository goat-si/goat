package si.goat.mobile.core.ffi

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectThreadSessionUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun create(): RustThreadSessionBinding? = null

    fun wrap(rawHandle: Any?): RustThreadSessionBinding? = rawHandle as? RustThreadSessionBinding
}
