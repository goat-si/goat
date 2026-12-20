package si.goat.mobile.core.ffi

import si.goat.mobile.features.devtools.diff.FfiDiffParseConfig
import si.goat.mobile.features.devtools.diff.RustDiffReadStoreBinding
import si.goat.mobile.features.devtools.files.RustFilesStoreAdapter
import si.goat.mobile.features.devtools.terminal.RustTerminalStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings are absent.
 */
internal object Wave2DirectDevToolsAndLiveViewUniFfi {
    fun defaultDiffParseConfig(): FfiDiffParseConfig? = null
    fun createDiffReadStore(config: FfiDiffParseConfig): RustDiffReadStoreBinding? = null
    fun createFilesStore(maxPreviewBytes: Long, maxSliceLines: Int): RustFilesStoreAdapter? = null
    fun createTerminalStore(resizeDebounceMs: Long): RustTerminalStoreAdapter? = null
    fun createLiveViewStore(environmentId: String): RustLiveViewStoreAdapter? = null
}
