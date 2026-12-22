package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.threads.detail.ComposerContextDisplay
import si.goat.mobile.features.threads.detail.ComposerContextWireCodec

/**
 * What a person wrote, for bubbles, Copy, Find and task previews. The shared extractor turns the capabilities it knows
 * back into mentions. It leaves a block it cannot read in full as it is, and in a bot chat that block is dropped too:
 * it only holds instructions for the agent.
 */
internal object GoatBotUserText {
    private const val OPEN = "<goat_context version="
    private const val CLOSE = "</goat_context>"
    private const val MARKER_START = "[Capability: "
    private val MARKER = Regex("""\[Capability: ([^\[\];\n]*); ref=[A-Za-z0-9_-]*(?:\]|\z)""")

    fun shown(text: String): String {
        val mentions = ComposerContextDisplay.forCopy(text)
        if (OPEN !in mentions && MARKER_START !in mentions) return mentions
        return ComposerContextWireCodec.replaceOutsideCode(withoutBlock(mentions)) { segment ->
            MARKER.replace(segment) { "@" + it.groupValues[1] }
        }
    }

    /** A preview can cut the block short, so one without an end reaches to the end of the text. */
    private fun withoutBlock(text: String): String {
        val open = text.lastIndexOf(OPEN)
        if (open < 0 || (open > 0 && !text[open - 1].isWhitespace()) || isInsideFence(text, open)) return text
        val close = text.indexOf(CLOSE, open)
        val after = if (close < 0) "" else text.substring(close + CLOSE.length).trim()
        return listOf(text.substring(0, open).trimEnd(), after).filter(String::isNotEmpty).joinToString("\n\n")
    }

    /** Someone who pastes such a block as code means to show it. */
    private fun isInsideFence(text: String, at: Int): Boolean =
        text.substring(0, at).lineSequence().count { line -> line.trimStart().let { it.startsWith("```") || it.startsWith("~~~") } } % 2 == 1
}
