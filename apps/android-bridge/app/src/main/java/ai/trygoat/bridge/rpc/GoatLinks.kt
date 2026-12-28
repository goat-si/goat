package ai.trygoat.bridge.rpc

/**
 * Links of the GOAT apps themselves. Any app can register these schemes, so only the apps listed here may get one. The table is the one
 * of the host (crates/goat2-phone/src/guards/goat_links.rs), and a test compares them.
 */
object GoatLinks {
    val PACKAGES: Map<String, List<String>> = mapOf(
        "goat2" to listOf("si.goat.goat2.mobile", "si.goat.goat2.native"),
        "goat2-dev" to listOf("si.goat.goat2.mobile.dev", "si.goat.goat2.native.dev"),
        "goat2-native" to listOf("si.goat.goat2.native"),
        "goat2-native-dev" to listOf("si.goat.goat2.native.dev"),
        "goat2-preview" to listOf("si.goat.goat2.native"),
    )

    /** A plain name after the scheme, without a port or a user, and then only characters that an address may have. */
    private val LINK = Regex(
        """([a-z0-9-]+)://[A-Za-z0-9_-]+(?:[/?#][A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=-]*+(?:%[0-9A-Fa-f]{2}[A-Za-z0-9._~:/?#\[\]@!$&'()*+,;=-]*+)*+)?""",
    )

    /** The apps that may take [url], or null when it is no link of a GOAT app. */
    fun packagesFor(url: String): List<String>? = LINK.matchEntire(url)?.let { PACKAGES[it.groupValues[1]] }
}
