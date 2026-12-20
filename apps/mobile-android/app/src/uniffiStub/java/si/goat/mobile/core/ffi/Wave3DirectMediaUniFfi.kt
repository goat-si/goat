package si.goat.mobile.core.ffi

import si.goat.mobile.features.media.studio.PenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.PenMediaDiskCacheConfig
import si.goat.mobile.features.media.studio.RustMediaStudioStoreBinding

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings
 * (`expo.modules.goatpenrs.core.*`) are absent. Zero reflection; release builds always compile
 * `src/uniffiDirect/java` instead (`-PgoatRequireNativeFfi=true`).
 */
internal object Wave3DirectMediaUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = false

    fun createMediaStudioStore(
        environmentId: String,
        maxCacheBytes: Long,
        maxCacheEntries: Int,
    ): RustMediaStudioStoreBinding? = null

    fun openPenMediaDiskCache(config: PenMediaDiskCacheConfig): PenMediaDiskCacheBackend? = null
}
