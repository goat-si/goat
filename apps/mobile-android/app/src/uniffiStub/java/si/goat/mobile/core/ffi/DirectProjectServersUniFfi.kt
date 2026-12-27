package si.goat.mobile.core.ffi

/** A build without the Rust library shows no project servers, so no rule is written twice. An app never contains this. */
@Suppress("UNUSED_PARAMETER")
internal object DirectProjectServersUniFfi {
    fun isAvailable(hostStatusJson: String): Boolean = false

    fun request(stepJson: String): String = ""

    fun project(replyJson: String, canOperate: Boolean, canWriteSettings: Boolean): String = ""

    fun logs(replyJson: String): String = ""

    fun failure(code: String?): String = "unsure"
}
