package si.goat.mobile.core.ffi

import si.goat.mobile.features.git.RustGitWriteStoreBinding
import si.goat.mobile.features.prs.data.RustPrStoreBinding

/**
 * Compile-time stub seam used ONLY on headless CI hosts when generated UniFFI bindings are absent.
 */
internal object Wave2DirectGitAndPrUniFfi {
    fun createGitWriteStore(environmentId: String, repoPath: String): RustGitWriteStoreBinding? = null
    fun createPrStore(): RustPrStoreBinding? = null
}
