package si.goat.mobile.core.ffi

import java.text.Normalizer

/** goat2-client-core composer_subagent/bot_address.rs for a JVM without the Rust library. */
internal object BotAddressStandIn {
    private val TO = Regex("(?:(?:에게|한테|께)[만도는]?|에겐|한텐)$")
    private val FROM = Regex("(?:(?:에게서|한테서)[만도는]?|에게선|한테선)$")
    private val SPACES = Regex("\\s+")
    private const val NAME_ENDS = ",:;!?、。，：；！？…"
    private const val MAX_ADDRESS_CHARS = 256

    private fun composed(text: String) = Normalizer.normalize(text, Normalizer.Form.NFC)
    private fun rawId(id: String) = id.trim().substringAfter("::")
    private fun isHandleChar(c: Char) = c.isLetterOrDigit() || c == '_' || c == '-'
    private fun key(value: String) = composed(value).trim().trimStart('@').lowercase().trim().replace(SPACES, " ")

    private fun split(text: String, endings: Regex): RustKoreanAddress? = endings.find(text)
        ?.let { RustKoreanAddress(text.substring(0, it.range.first), it.value) }?.takeIf { it.name.isNotBlank() }

    fun korean(text: String): RustKoreanAddress? = split(composed(text), TO)

    fun handle(name: String, botId: String): String {
        fun clean(value: String) = composed(value.trim()).trimStart('@').trim().replace(SPACES, "-").filter(::isHandleChar)
        return clean(name).split('-').filter { it.isNotEmpty() }.joinToString("-").ifEmpty { clean(rawId(botId)) }.ifEmpty { "bot" }
    }

    /** The bots of the clearest kind of name that fits: name, handle, id, id without the machine. */
    private fun named(key: String, bots: List<RustAddressableBot>): List<RustAddressableBot> {
        val wanted = key.trimEnd().ifEmpty { return emptyList() }
        val kinds = listOf<(RustAddressableBot) -> String>({ it.name }, { handle(it.name, it.botId) }, { it.botId }, { rawId(it.botId) })
        return kinds.firstNotNullOfOrNull { kind -> bots.filter { key(kind(it)) == wanted }.ifEmpty { null } }.orEmpty()
    }

    fun addressed(handle: String, bots: List<RustAddressableBot>): List<RustAddressableBot> {
        val key = key(handle)
        return named(key, bots).ifEmpty { split(key, TO)?.let { named(it.name, bots) }.orEmpty() }
    }

    private fun isSameBot(a: String, b: String) = if ("::" in a && "::" in b) a.trim() == b.trim() else rawId(a) == rawId(b)

    fun read(text: String, bots: List<RustAddressableBot>, currentBotId: String?, otherNames: List<String>): RustTypedBotAddress {
        val rest = text.trimStart().takeIf { it.startsWith('@') }?.drop(1).orEmpty()
        if (rest.isEmpty() || !isHandleChar(rest[0])) return RustTypedBotAddress.StayInChat
        val line = rest.substringBefore('\n').substringBefore('\r')
        fun endsName(at: Int) = at == line.length || line[at].isWhitespace() || line[at] in NAME_ENDS ||
            (line[at] == '.' && (at + 1 == rest.length || rest[at + 1].isWhitespace()))
        for (end in (0..minOf(line.length, MAX_ADDRESS_CHARS)).reversed().filter(::endsName)) {
            val name = line.substring(0, end)
            val found = addressed(name, bots)
            if (found.size > 1) return RustTypedBotAddress.Ambiguous("@" + name.trimEnd())
            found.singleOrNull()?.let { bot ->
                if (currentBotId != null && isSameBot(currentBotId, bot.botId)) return RustTypedBotAddress.StayInChat
                val message = rest.substring(end).removePrefix(".").trimStart { it in NAME_ENDS }.trimStart { it.isWhitespace() || it == ',' || it == ':' }
                return RustTypedBotAddress.Bot(bot.botId, bot.name.trim().ifEmpty { bot.botId }, message)
            }
            if (split(key(name), FROM)?.let { named(it.name, bots) }.orEmpty().isNotEmpty()) return RustTypedBotAddress.StayInChat
        }
        val handle = rest.takeWhile(::isHandleChar)
        val next = rest.getOrNull(handle.length)
        if (next != null && !next.isWhitespace() && next != ',' && next != ':') return RustTypedBotAddress.StayInChat
        if (otherNames.any { key(it).replace(' ', '-') == key(handle) }) return RustTypedBotAddress.StayInChat
        return RustTypedBotAddress.Unknown("@$handle")
    }
}
