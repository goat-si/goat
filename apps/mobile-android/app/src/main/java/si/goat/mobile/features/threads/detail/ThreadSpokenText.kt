package si.goat.mobile.features.threads.detail

import java.util.Locale
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/** Turns a Markdown answer into what a voice should say (apps/web/src/speech/markdownToSpeech.ts). */
internal object ThreadSpokenText {
    private const val MAX_CHUNK = 600
    private val FENCE = Regex("""^\s*(`{3,}|~{3,})([^\n]*)$""")
    private val LINE_MARK = Regex("""^(?:>[>\s]*)?(?:#{1,6}\s+|(?:[-*+]|\d{1,9}[.)])\s+(?:\[[ xX]]\s+)?)?""")
    // The limits keep a long line of backticks or open brackets from taking quadratic time.
    private val CODE = Regex("""(`{1,8})([^`]+)\1""")
    private val LINK = Regex("""!?\[([^\[\]\n]{0,400})]\([^)\n]{0,1000}\)""")
    private val REFERENCE = Regex("""!?\[([^\[\]\n]{1,400})]\[[^\[\]\n]{0,400}]""")
    private val FOOTNOTE = Regex("""\[\^[^\[\]\n]{1,100}]:?""")
    private val URL = Regex("""<?\bhttps?://[^\s)>]+>?""", RegexOption.IGNORE_CASE)
    private val COMMENT = Regex("""<!--[\s\S]*?(?:-->|$)""")
    private val TAG = Regex("""</?[A-Za-z][^<>\n]*>""")
    private val STRONG = Regex("""\*\*|~~|(?<!\w)__(?=\S)|(?<=\S)__(?!\w)""")
    private val EMPHASIS = Regex("""(?<![\w*])([*_])(?=\S)([^*_\n]+)(?<=\S)\1(?![\w*])""")
    private val SPACES = Regex("""\s+""")
    private val SENTENCE_END = Regex("""(?<=[.!?])\s+|(?<=[。！？])""")

    /** Empty when there is nothing to say. [codeSummary] stands in for a block of code. */
    fun of(markdown: String, codeSummary: String): String {
        val parts = mutableListOf<String>()
        var fence: String? = null
        for (line in COMMENT.replace(InlineMarkScanner.strip(markdown), " ").lineSequence()) {
            val mark = FENCE.find(line)
            val open = fence
            if (open != null) {
                // Only a bare fence of the same kind, at least as long, closes a block.
                if (mark != null && mark.groupValues[1].startsWith(open) && mark.groupValues[2].isBlank()) fence = null
                continue
            }
            if (mark != null && !(mark.groupValues[1].startsWith('`') && '`' in mark.groupValues[2])) {
                fence = mark.groupValues[1]
                parts += codeSummary
                continue
            }
            val text = line.trim()
            if (text.isEmpty() || isRule(text) || isTableRule(text)) continue
            parts += if (text.startsWith("|")) text.trim('|').split('|').map(::inline).filter(String::isNotEmpty).joinToString(", ")
            else inline(LINE_MARK.replaceFirst(text, ""))
        }
        return parts.filter(String::isNotBlank).joinToString(" ").replace(SPACES, " ").trim()
    }

    private fun isRule(text: String) = text.all { it in "-*_ \t" } && text.count { it in "-*_" } >= 3
    private fun isTableRule(text: String) = '|' in text && '-' in text && text.all { it in "|-: \t" }

    private fun inline(line: String): String = buildString {
        var from = 0
        for (code in CODE.findAll(line)) {
            append(prose(line.substring(from, code.range.first))).append(code.groupValues[2])
            from = code.range.last + 1
        }
        append(prose(line.substring(from)))
    }.replace(SPACES, " ").trim()

    private fun prose(text: String): String = text
        // Twice, for an image inside a link.
        .replace(LINK, "$1").replace(LINK, "$1").replace(FOOTNOTE, "").replace(REFERENCE, "$1").replace(URL, " ").replace(TAG, " ")
        .replace(STRONG, "").replace(EMPHASIS, "$2")

    /** Pieces an engine accepts: it refuses a text over 4,000 characters, and a stop acts between pieces at the latest. */
    fun chunks(spoken: String, limit: Int = MAX_CHUNK): List<String> {
        val out = mutableListOf<String>()
        val pending = StringBuilder()
        fun flush() { if (pending.isNotBlank()) out += pending.toString().trim(); pending.clear() }
        for (sentence in spoken.split(SENTENCE_END)) {
            if (pending.length + sentence.length > limit) flush()
            var rest = sentence
            while (rest.length > limit) {
                val space = rest.lastIndexOf(' ', limit)
                var cut = if (space > limit / 2) space else limit
                if (Character.isHighSurrogate(rest[cut - 1])) cut -= 1
                out += rest.substring(0, cut).trim()
                rest = rest.substring(cut).trimStart()
            }
            pending.append(rest).append(' ')
        }
        flush()
        return out
    }

    /** The language of the text by its script. Latin text is read in [ui], the language of the app. */
    fun locale(spoken: String, ui: Locale): Locale {
        fun count(vararg ranges: CharRange) = spoken.count { c -> ranges.any { c in it } }
        val hangul = count('\uAC00'..'\uD7AF', '\u3130'..'\u318F')
        val kana = count('\u3040'..'\u30FF')
        val han = count('\u4E00'..'\u9FFF')
        return when {
            hangul >= 2 && hangul >= kana -> Locale.KOREA
            kana >= 2 -> Locale.JAPAN
            han >= 2 -> if (ui.language == "ja") Locale.JAPAN else Locale.CHINA
            count('\u0400'..'\u04FF') >= 3 -> Locale.forLanguageTag("ru-RU")
            ui.language in setOf("ko", "ja", "zh", "ru") -> Locale.US
            else -> ui
        }
    }
}
