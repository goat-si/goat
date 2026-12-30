package si.goat.mobile.core.ffi

/** Without the Rust library no link can be checked, so none opens. */
internal object DirectAppLinkUniFfi {
    fun read(rawUrl: String): RustAppLink? = null
}
