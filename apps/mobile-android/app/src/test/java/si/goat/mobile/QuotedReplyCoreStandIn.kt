package si.goat.mobile

import java.io.File
import org.json.JSONObject
import si.goat.mobile.core.ffi.LegacyQuote
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.ffi.QuotedReplyCore

/**
 * The quote rules for JVM tests, which have no Rust library. The app never has this class. It holds no Markdown rules: it looks answers up in
 * the shared vectors (`crates/goat2-client-core/tests/fixtures/quoted-reply.json`) and passes every other text through as it is, so the
 * tests here say nothing about how the library cleans, cuts or splits a text that is not a vector.
 */
internal class QuotedReplyCoreStandIn : QuotedReplyCore {
    override fun excerpt(markdown: String): String = excerpts[markdown] ?: markdown.trim()

    override fun splitLegacy(text: String, hasAttachments: Boolean): LegacyQuote? = legacy[text to hasAttachments]

    override fun fallbackText(quote: QuotedMessage, text: String): String {
        val stored = quote.selectedText ?: quote.excerpt
        return if (isCommand(text)) text else fallback[stored to text] ?: (stored.lines().joinToString("\n") { if (it.isBlank()) ">" else "> $it" } + "\n\n$text")
    }

    override fun isCommand(text: String): Boolean = COMMAND.containsMatchIn(text)

    override fun fromJson(json: String): QuotedMessage? {
        val wire = JSONObject(json)
        fun text(key: String) = if (wire.isNull(key)) null else wire.optString(key)
        val excerpt = text("excerpt")?.takeIf(String::isNotBlank) ?: return null
        return QuotedMessage(
            excerpt, text("messageId"), text("selectedText"), text("authorLabel"), text("authorKind"), text("authorBotId"), text("sourceThreadId"), text("sourceMachineId"),
        )
    }

    override fun toJson(quote: QuotedMessage): String? = if (quote.excerpt.isBlank()) null else JSONObject().put("excerpt", quote.excerpt)
        .putOpt("messageId", quote.messageId).putOpt("selectedText", quote.selectedText).putOpt("authorLabel", quote.authorLabel)
        .putOpt("authorKind", quote.authorKind).putOpt("authorBotId", quote.authorBotId)
        .putOpt("sourceThreadId", quote.sourceThreadId).putOpt("sourceMachineId", quote.sourceMachineId).toString()

    companion object {
        private val COMMAND = Regex("^/[A-Za-z][A-Za-z0-9_:-]*(\\s|$)")
        val vectors: JSONObject by lazy {
            generateSequence(File("").absoluteFile) { it.parentFile }
                .map { File(it, "crates/goat2-client-core/tests/fixtures/quoted-reply.json") }.first(File::isFile).readText().let(::JSONObject)
        }

        fun cases(section: String): List<JSONObject> = vectors.getJSONArray(section).let { all -> (0 until all.length()).map(all::getJSONObject) }

        private val excerpts by lazy { cases("excerpt").associate { it.getString("markdown") to it.getString("expect") } }
        private val legacy by lazy {
            cases("legacy").associate { case ->
                val split = case.optJSONObject("expect")
                (case.getString("text") to case.optBoolean("attachments")) to
                    split?.let { LegacyQuote(it.getString("quoted"), it.getString("excerpt"), it.getString("body")) }
            }
        }
        private val fallback by lazy {
            cases("fallback").associate { case ->
                val quote = case.getJSONObject("quote")
                (quote.optString("selectedText").ifEmpty { quote.getString("excerpt") } to case.getString("text")) to case.getString("expect")
            }
        }
    }
}
