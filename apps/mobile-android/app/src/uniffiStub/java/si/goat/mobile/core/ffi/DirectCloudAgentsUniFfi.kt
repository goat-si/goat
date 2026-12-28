package si.goat.mobile.core.ffi

/** A build without the Rust library offers no cloud agents, so no rule is written twice. An app never contains this. */
internal object DirectCloudAgentsUniFfi {
    fun isAvailable(@Suppress("UNUSED_PARAMETER") hostStatusJson: String): Boolean = false

    fun project(@Suppress("UNUSED_PARAMETER") answerJson: String, @Suppress("UNUSED_PARAMETER") overviewJson: String): String = ""

    fun request(@Suppress("UNUSED_PARAMETER") stepJson: String): String = ""

    @Suppress("UNUSED_PARAMETER")
    fun stepOutcome(action: String, code: String?, held: String?): String = "lost"

    fun refreshSettles(@Suppress("UNUSED_PARAMETER") outcome: String, @Suppress("UNUSED_PARAMETER") waitedMs: Long): Boolean = false

    fun limitCents(@Suppress("UNUSED_PARAMETER") typed: String, @Suppress("UNUSED_PARAMETER") currentCents: Int?): Int? = null

    @Suppress("UNUSED_PARAMETER")
    fun startForm(overviewJson: String, inputJson: String): String = ""

    @Suppress("UNUSED_PARAMETER")
    fun startRequest(overviewJson: String, stepJson: String): String = ""

    fun projectPreflight(@Suppress("UNUSED_PARAMETER") answerJson: String): String = ""

    @Suppress("UNUSED_PARAMETER")
    fun startRetry(held: String?, isSame: Boolean): String = "ask"
}
