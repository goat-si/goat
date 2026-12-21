package si.goat.mobile.core.ffi

import android.os.Build
import si.goat.mobile.core.transport.PenChannel

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object DirectNativeClientUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun isAvailable(fingerprint: String? = Build.FINGERPRINT): Boolean = false

    fun availabilityDiagnostic(fingerprint: String? = Build.FINGERPRINT): String =
        if (fingerprint.equals("robolectric", ignoreCase = true)) {
            "robolectric_jvm_fingerprint"
        } else {
            "uniffi_stub_build"
        }

    fun wrapShellCache(rawHandle: Any?): RustShellCacheBackend? = rawHandle as? RustShellCacheBackend

    fun defaultManagedSocketOptions(): RustManagedSocketOptions? = null

    fun defaultRootCardsPageQuery(): RustRootCardsPageQuery? = null

    fun openSession(
        conversationsDbPath: String,
        shellStorePath: String?,
        penChannel: PenChannel,
        directHintsPath: String?,
    ): NativeClientFfiSession {
        throw UnsupportedOperationException(
            "UniFFI NativeClientHandle bindings are not compiled in headless stub builds ($penChannel).",
        )
    }
}
