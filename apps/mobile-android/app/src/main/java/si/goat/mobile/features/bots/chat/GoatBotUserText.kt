package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec

/**
 * What a person wrote, for bubbles, Copy, Find and task previews. The shared extractor turns the capabilities it knows
 * back into mentions. It leaves a block it cannot read in full as it is, and in a bot chat that block is dropped too:
 * it only holds instructions for the agent.
 */
internal object GoatBotUserText {
    private const val TAG = "<goat_context"
    private const val CLOSE = "</goat_context>"
    private const val MARKER_START = "[Capability: "
    private val MARKER = Regex("""\[Capability: ([^\[\];\n]*); ref=[A-Za-z0-9_-]*(?:\]|\z)""")
    private val BLOCK_START = Regex("""(?:^|\n)(<goat_context version="[^"\n]*">\r?\n)(?=<context )""")

    /** [isExcerpt] is for a preview the host shortened: it can end inside the block and have its line breaks removed. */
    fun shown(text: String, isExcerpt: Boolean = false): String {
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
