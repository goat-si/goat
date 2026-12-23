package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec

/** A place in the words of a message that opens [href]. */
internal data class BotUserLink(val start: Int, val end: Int, val title: String, val href: String)

internal data class BotUserWords(val text: String, val links: List<BotUserLink>)

/**
 * What a person wrote, for bubbles, Copy, Find and task previews. The shared extractor turns the capabilities it knows
 * back into mentions. It leaves a block it cannot read in full as it is, and in a bot chat that block is dropped too:
 * it only holds instructions for the agent.
 */
internal object GoatBotUserText {
    // Two code points Unicode reserves for use inside a program, so no message has them.
    private const val MARK_OPEN = '\uFDD0'
    private const val MARK_CLOSE = '\uFDD1'
    private const val THREAD_SCHEME = "-thread://v1/"
    private const val THREAD_PATTERN = """(?<!!)\[([^\[\]\n]{1,512})\]\(((?:goat|t3)-thread://v1/[^\s)]+)\)"""
    private val THREAD_LINK = Regex(THREAD_PATTERN)
    private val LINK = Regex(THREAD_PATTERN + """|https?://[^\s<>"]+""", RegexOption.IGNORE_CASE)
    private const val TAG = "<goat_context"
    private const val CLOSE = "</goat_context>"
    private const val MARKER_START = "[Capability: "
    private val MARKER = Regex("""\[Capability: ([^\[\];\n]*); ref=[A-Za-z0-9_-]*(?:\]|\z)""")
    private val BLOCK_START = Regex("""(?:^|\n)(<goat_context version="[^"\n]*">\r?\n)(?=<context )""")

    /**
     * The words where nothing draws links: Copy, Quote, Find, screen readers and previews. A thread reads "@title".
     * [isExcerpt] is for a preview the host shortened: it can end inside the block and have its line breaks removed.
     */
    fun shown(text: String, isExcerpt: Boolean = false): String {
        val words = withThreadLinks(text, isExcerpt)
        return if (THREAD_SCHEME !in words) words else ComposerContextWireCodec.replaceOutsideCode(words) { segment ->
            THREAD_LINK.replace(segment) { "@" + label(it.groupValues[1]) }
        }
    }

    /** The words of the bubble with the places that open something. Code stays as typed. */
    fun linked(text: String): BotUserWords {
        val source = withThreadLinks(text).filterNot { it == MARK_OPEN || it == MARK_CLOSE }
        if ("://" !in source) return BotUserWords(source, emptyList())
        val found = ArrayList<Pair<String, String>>()
        val marked = ComposerContextWireCodec.replaceOutsideCode(source) { segment ->
            LINK.replace(segment) { match ->
                val title = match.groups[1]?.value
                val address = if (title == null) withoutSentenceEnd(match.value) else match.groupValues[2]
                val rest = if (title == null) match.value.substring(address.length) else ""
                found += (if (title == null) address else label(title)) to address
                "$MARK_OPEN${found.lastIndex}$MARK_CLOSE$rest"
            }
        }
        val out = StringBuilder()
        val links = ArrayList<BotUserLink>()
        var cursor = 0
        while (true) {
            val open = marked.indexOf(MARK_OPEN, cursor)
            if (open < 0) break
            val close = marked.indexOf(MARK_CLOSE, open)
            val (title, address) = found[marked.substring(open + 1, close).toInt()]
            out.append(marked, cursor, open)
            links += BotUserLink(out.length, out.length + title.length, title, address)
            out.append(title)
            cursor = close + 1
        }
        out.append(marked, cursor, marked.length)
        return BotUserWords(out.toString(), links)
    }

    private fun label(title: String): String = title.replace("&#91;", "[").replace("&#93;", "]")

    /** An address without the punctuation of the sentence around it. A closing bracket stays when the address opened it. */
    private fun withoutSentenceEnd(address: String): String {
        var end = address.length
        while (end > 0) {
            val last = address[end - 1]
            val unopened = last == ')' && address.substring(0, end).let { part -> part.count { it == ')' } > part.count { it == '(' } }
            if (last in ".,;:!?'*]}" || unopened) end-- else break
        }
        return address.substring(0, end)
    }

    private fun withThreadLinks(text: String, isExcerpt: Boolean = false): String {
        val mentions = ComposerContextDisplay.forCopy(text)
        if (TAG !in mentions && MARKER_START !in mentions) return mentions
        val words = if (isExcerpt) beforeAnyTag(mentions) else withoutBlock(mentions)
        return ComposerContextWireCodec.replaceOutsideCode(words) { segment ->
            MARKER.replace(segment) { "@" + it.groupValues[1] }
        }
    }

    /**
     * Drops the block only where the app puts it: whole, on lines of its own, after everything the person wrote. Only
     * review comments can follow it. Any other mention of the tag is the person's own text.
     */
    private fun withoutBlock(text: String): String {
        val start = BLOCK_START.findAll(text).lastOrNull()?.groups?.get(1)?.range?.first ?: return text
        val close = text.indexOf(CLOSE, start)
        if (close < 0 || isInsideFence(text, start)) return text
        val after = text.substring(close + CLOSE.length).trim()
        if (after.isNotEmpty() && !after.startsWith("<review_comment")) return text
        return listOf(text.substring(0, start).trimEnd(), after).filter(String::isNotEmpty).joinToString("\n\n")
    }

    private fun beforeAnyTag(text: String): String {
        val start = text.lastIndexOf(TAG)
        return if (start < 0 || (start > 0 && !text[start - 1].isWhitespace())) text else text.substring(0, start).trimEnd()
    }

    private fun isInsideFence(text: String, at: Int): Boolean =
        text.substring(0, at).lineSequence().count { line -> line.trimStart().let { it.startsWith("```") || it.startsWith("~~~") } } % 2 == 1
}
