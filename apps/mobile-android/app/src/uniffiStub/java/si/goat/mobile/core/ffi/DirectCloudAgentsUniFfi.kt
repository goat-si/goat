package si.goat.mobile.core.ffi

/** A build without the Rust library offers no cloud agents, so no rule is written twice. An app never contains this. */
internal object DirectCloudAgentsUniFfi {
    fun isAvailable(@Suppress("UNUSED_PARAMETER") hostStatusJson: String): Boolean = false

    fun project(@Suppress("UNUSED_PARAMETER") answerJson: String, @Suppress("UNUSED_PARAMETER") overviewJson: String): String = ""

    fun request(@Suppress("UNUSED_PARAMETER") stepJson: String): String = ""

    fun isDefinite(@Suppress("UNUSED_PARAMETER") code: String?): Boolean = false

    fun limitCents(@Suppress("UNUSED_PARAMETER") typed: String, @Suppress("UNUSED_PARAMETER") currentCents: Int?): Int? = null
}
