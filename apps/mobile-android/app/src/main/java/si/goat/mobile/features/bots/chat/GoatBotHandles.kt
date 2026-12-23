package si.goat.mobile.features.bots.chat

/**
 * The Korean endings that turn a typed "@name" into "to name". iOS reads the same ones.
 *
 * "에게서" and "한테서" mean "from name": they name a bot without writing to it.
 */
internal object KoreanAddressParticles {
    private val ADDRESS = Regex("(?:(?:에게|한테|께)(?:만|도|는)?|에겐|한텐)$")
    private val SOURCE = Regex("(?:에게서|한테서)(?:만|도|는)?$")

    /** The name in front of an address ending, or null when [handle] has none. */
    fun strip(handle: String): String? = before(handle, ADDRESS)

    /** The name in front of a "from" ending, or null when [handle] has none. */
    fun source(handle: String): String? = before(handle, SOURCE)

    private fun before(handle: String, ending: Regex): String? {
        val match = ending.find(handle) ?: return null
        return handle.substring(0, match.range.first).takeIf { it.isNotEmpty() }
    }

    /** The bot a typed handle names. The whole handle comes first, so a bot whose name ends like this stays reachable. */
    fun <T> match(handle: String, find: (String) -> T?): T? = find(handle) ?: strip(handle)?.let(find)
}
