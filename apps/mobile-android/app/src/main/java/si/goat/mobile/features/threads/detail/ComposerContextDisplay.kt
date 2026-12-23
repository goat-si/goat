package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.composer.ComposerReviewComments
import si.goat.mobile.features.threads.composer.ComposerMentionLinks

/**
 * The host stores a turn's capabilities in the message text: a marker where the person wrote the mention, and a trailing
 * `<goat_context version="1">` block with instructions for the agent. This turns such a message back into what the person
 * wrote (apps/web/src/composer/composerCapabilityContext.ts `extractCapabilityContextForDisplay`).
 */
internal object ComposerContextDisplay {
    private const val OPEN = "<goat_context version=\"1\">"
    private const val CLOSE = "</goat_context>"
    private const val ENTRY_CLOSE = "</context>"
    private const val IDS = "capability_browser|capability_computer-use|capability_phone"
    private val MARKER = Regex("""\[Capability: [^\[\];\n]*; ref=($IDS)\]""")
    private val CAPABILITY_LINK = Regex("""(?<!!)\[[^\[\]\n]*\]\(goat-context://v1/(?:capability|phone-capability)/($IDS)\)""")
    private val KIND = Regex("""\bkind="([^"]*)"""")
    private val ID = Regex("""\bid="([^"]*)"""")
    private val REVIEW_COMMENTS = Regex("""(?:\s*<review_comment\b[^>]*>[\s\S]*?</review_comment>\s*)*""")

    private class Capability(val displayLink: String, val draftLink: String)

    private val CAPABILITIES = mapOf(
        "capability_browser" to Capability("[Browser](goat-context://v1/capability/capability_browser)", "[@Browser](capability:browser)"),
        "capability_computer-use" to
            Capability("[Computer](goat-context://v1/capability/capability_computer-use)", "[@Computer](capability:computer-use)"),
        "capability_phone" to Capability("[Phone](goat-context://v1/phone-capability/capability_phone)", "[@Phone](capability:phone)"),
    )

    private class Entry(val raw: String, val capabilityId: String?)

    /** Markdown for a message bubble: mentions as links, without the block for the agent. Other text is untouched. */
    fun forDisplay(text: String): String = extract(text) ?: text

    /** Plain text for copying, sharing, searching and one-line previews: "@Browser" where the mention stands. */
    fun forCopy(text: String): String = ComposerMentionLinks.plain(forDisplay(text))

    /** [forCopy] of only what the person wrote: no standing instructions, and review comments as words. */
    fun forReading(text: String): String = forCopy(ComposerReviewComments.plain(StandingInstructionsParser.split(text).text))

    /** The text the composer edits. Sending it again adds the block again. */
    fun forDraft(text: String): String {
        val shown = forDisplay(StandingInstructionsParser.split(text).text)
        if ("](goat-context://v1/" !in shown) return shown
        return ComposerContextWireCodec.replaceOutsideCode(shown) { segment ->
            CAPABILITY_LINK.replace(segment) { CAPABILITIES.getValue(it.groupValues[1]).draftLink }
        }
    }

    private fun extract(text: String): String? {
        val open = text.lastIndexOf(OPEN)
        if (open < 0 || (open > 0 && text[open - 1] != '\n')) return null
        val close = text.indexOf(CLOSE, open + OPEN.length)
        if (close < 0) return null
        val after = text.substring(close + CLOSE.length)
        if (after.isNotBlank() && !REVIEW_COMMENTS.matches(after)) return null
        val inner = text.substring(open + OPEN.length, close)
        if (!(inner.startsWith("\n") || inner.startsWith("\r\n")) || !inner.endsWith("\n")) return null
        val entries = entriesOf(inner) ?: return null
        val offered = entries.mapNotNullTo(HashSet()) { it.capabilityId }
        if (offered.isEmpty()) return null

        val found = HashSet<String>()
        val body = ComposerContextWireCodec.replaceOutsideCode(text.substring(0, bodyEnd(text, open))) { segment ->
            MARKER.replace(segment) { match ->
                val id = match.groupValues[1]
                if (id !in offered) match.value else CAPABILITIES.getValue(id).displayLink.also { found += id }
            }
        }
        if (found.isEmpty()) return null
        // Entries this app does not know stay visible, as they do on the web.
        val rest = entries.filter { it.capabilityId == null || it.capabilityId !in found }
        return listOf(
            body,
            if (rest.isEmpty()) "" else rest.joinToString("\n", prefix = "$OPEN\n", postfix = "\n$CLOSE") { it.raw },
            after.trim(),
        ).filter { it.isNotEmpty() }.joinToString("\n\n")
    }

    /** The send codecs put one blank line before the block. */
    private fun bodyEnd(text: String, open: Int): Int {
        val before = text.substring(0, open)
        return open - when {
            before.endsWith("\r\n\r\n") -> 4
            before.endsWith("\n\n") -> 2
            before.endsWith("\n") -> 1
            else -> 0
        }
    }

    private fun entriesOf(inner: String): List<Entry>? {
        val entries = ArrayList<Entry>()
        var at = 0
        while (true) {
            while (at < inner.length && (inner[at] == '\n' || inner[at] == '\r')) at++
            if (at >= inner.length) return entries.ifEmpty { null }
            if (!inner.startsWith("<context ", at)) return null
            val tagEnd = inner.indexOf('>', at)
            if (tagEnd < 0) return null
            val header = inner.substring(at, tagEnd + 1)
            val selfClosing = header.endsWith("/>")
            val end = if (selfClosing) tagEnd + 1 else {
                val closing = inner.indexOf(ENTRY_CLOSE, tagEnd + 1)
                if (closing < 0) return null
                closing + ENTRY_CLOSE.length
            }
            val id = ID.find(header)?.groupValues?.get(1)
            val known = !selfClosing && KIND.find(header)?.groupValues?.get(1) == "capability" && id in CAPABILITIES
            entries += Entry(inner.substring(at, end), id.takeIf { known })
            at = end
        }
    }
}
