package si.goat.mobile.features.threads.composer

import java.net.URLDecoder
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.OffsetMapping
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.input.VisualTransformation
import si.goat.mobile.designsystem.theme.GoatTheme

/** A mention stored as a Markdown link, such as `[@Browser](capability:browser)`, and the [label] shown in its place. */
internal data class ComposerMentionLink(val start: Int, val end: Int, val label: String, val target: String = "", val copied: String = label)

/**
 * Mentions of capabilities, apps, threads and staged context. The draft keeps the link, which the wire codecs read; the
 * person only ever sees the label, and edits a mention as one piece.
 */
internal object ComposerMentionLinks {
    private const val TARGET =
        """(?:(?:goat-context|t3-context)://v1/[^\s)]{1,200}|(?:goat|t3)-thread://v1/[^\s)]{1,400}|capability:(?:browser|computer-use|phone)|(?:app|thread):[^)\s]{1,2048})"""
    private val LINK = Regex("""(?<!!)\[([^\[\]\n]{1,512})\]\(($TARGET)\)""")
    private val FILE_LINK = Regex("""(?<!!)\[((?:\\.|[^\[\]\n\\]){1,512})\]\((?:<([^<>\n]{1,4096})>|([^()\s<>]{1,4096}))\)""")
    private val TARGET_ONLY = Regex(TARGET)
    private val THREAD_TARGET = Regex("""^thread:(?:[^:]+:)?([^:]+)$""")
    private val CAPABILITY_TARGET = Regex("""(?:capability:|(?:goat-context|t3-context)://v1/(?:capability|phone-capability)/).+""")

    /** The thread a `thread:id` or `thread:computer:id` mention names. */
    fun threadIdOf(target: String): String? =
        THREAD_TARGET.matchEntire(target)?.groupValues?.get(1)?.let { runCatching { URLDecoder.decode(it.replace("+", "%2B"), "UTF-8") }.getOrDefault(it) }

    fun isMentionTarget(target: String): Boolean = TARGET_ONLY.matches(target)

    /** What stands for the link: "@Browser" for a capability, otherwise the name it was given. */
    fun labelFor(rawLabel: String, target: String): String {
        val label = rawLabel.replace("&#91;", "[").replace("&#93;", "]").replace("\\\\", "\\").trim()
        return if (CAPABILITY_TARGET.matches(target) && !label.startsWith("@")) "@$label" else label
    }

    /** The mention links of [text] outside code, in order. */
    fun find(text: String): List<ComposerMentionLink> {
        if ("](" !in text) return emptyList()
        val links = LINK.findAll(text).map { match ->
            ComposerMentionLink(match.range.first, match.range.last + 1, labelFor(match.groupValues[1], match.groupValues[2]), match.groupValues[2])
        }.filter { it.label.isNotEmpty() }.toList().let { mentions -> mentions + fileLinks(text, mentions) }.sortedBy { it.start }
        if (links.isEmpty()) return links
        val code = ComposerInlineTokens.codeRanges(text)
        // A link quoted as code is an example. One whose own title holds a code span is still a mention.
        return if (code.isEmpty()) links else links.filter { link -> code.none { (from, to) -> from <= link.start && link.end <= to } }
    }

    /** Files and folders picked with @: the field shows the name, a copy gives the whole path. */
    private fun fileLinks(text: String, mentions: List<ComposerMentionLink>): List<ComposerMentionLink> = FILE_LINK.findAll(text).mapNotNull { match ->
        val start = match.range.first
        if (mentions.any { start < it.end && match.range.last >= it.start }) return@mapNotNull null
        val target = match.groupValues[2].ifEmpty { match.groupValues[3] }
        val path = ComposerInlineTokens.resolveCanonicalFileLinkPath(match.groupValues[1], target) ?: return@mapNotNull null
        ComposerMentionLink(start, match.range.last + 1, "@" + path.substringAfterLast('/').substringAfterLast('\\'), target, copied = path)
    }.toList()

    /** [text] with mentions as their labels, for copying. A thread link stays: it still opens the thread where it is pasted. */
    fun plain(text: String): String {
        val links = find(text).filterNot { it.target.startsWith("goat-thread://") || it.target.startsWith("t3-thread://") }
        if (links.isEmpty()) return text
        return buildString {
            var cursor = 0
            for (link in links) {
                append(text, cursor, link.start).append(link.copied)
                cursor = link.end
            }
            append(text, cursor, text.length)
        }
    }

    /**
     * [next], unless the edit or the caret would end up inside a mention. The hidden part of a link cannot be edited
     * sensibly, so touching it removes the whole mention, and the caret stays at one of its edges.
     */
    fun keepWhole(previous: TextFieldValue, next: TextFieldValue): TextFieldValue {
        val links = find(previous.text)
        if (links.isEmpty()) return next
        if (previous.text == next.text) {
            val snapped = TextRange(
                snapCaret(links, previous.selection.start, next.selection.start),
                snapCaret(links, previous.selection.end, next.selection.end),
            )
            return if (snapped == next.selection) next else next.copy(selection = snapped)
        }
        // Text typed or pasted over a selection replaces exactly that. Its ends are never inside a mention.
        if (!previous.selection.collapsed && replaces(previous, next.text)) return next
        val edit = editBetween(previous.text, next.text, next.selection.max)
        val touched = links.filter { link ->
            if (edit.removedEnd > edit.removedStart) {
                link.start < edit.removedEnd && link.end > edit.removedStart
            } else {
                link.start < edit.removedStart && edit.removedStart < link.end
            }
        }
        if (touched.isEmpty()) return next
        val inserted = next.text.substring(edit.removedStart, next.text.length - (previous.text.length - edit.removedEnd))
        val onlyInserts = edit.removedEnd == edit.removedStart
        val from = if (onlyInserts) touched.last().end else minOf(edit.removedStart, touched.first().start)
        val to = if (onlyInserts) from else maxOf(edit.removedEnd, touched.last().end)
        if (from == edit.removedStart && to == edit.removedEnd) return next
        return TextFieldValue(previous.text.replaceRange(from, to, inserted), TextRange(from + inserted.length))
    }

    private fun replaces(previous: TextFieldValue, next: String): Boolean {
        val kept = previous.text.length - previous.selection.length
        return next.length >= kept && next.startsWith(previous.text.substring(0, previous.selection.min)) &&
            next.endsWith(previous.text.substring(previous.selection.max))
    }

    private fun snapCaret(links: List<ComposerMentionLink>, before: Int, now: Int): Int {
        val link = links.firstOrNull { it.start < now && now < it.end } ?: return now
        return if (before <= link.start) link.end else link.start
    }

    private class Edit(val removedStart: Int, val removedEnd: Int)

    /** The replaced part of [previous]. An edit ends at the [caret], which settles which of two equal letters went away. */
    private fun editBetween(previous: String, next: String, caret: Int): Edit {
        val common = previous.commonSuffixWith(next).length
        val suffix = (next.length - caret).coerceIn(0, common)
        val prefix = previous.commonPrefixWith(next).length.coerceAtMost(minOf(previous.length, next.length) - suffix)
        return Edit(prefix, previous.length - suffix)
    }
}

/** Caret positions between the stored text and the text with labels. Inside a label they go to its nearer edge. */
internal class ComposerMentionOffsetMapping(private val links: List<ComposerMentionLink>) : OffsetMapping {
    override fun originalToTransformed(offset: Int): Int {
        var hidden = 0
        for (link in links) {
            if (offset <= link.start) break
            hidden += link.end - link.start - link.label.length
            if (offset < link.end) return link.end - hidden
        }
        return offset - hidden
    }

    override fun transformedToOriginal(offset: Int): Int {
        var hidden = 0
        for (link in links) {
            val shownStart = link.start - hidden
            val shownEnd = shownStart + link.label.length
            if (offset <= shownStart) break
            if (offset < shownEnd) return if (offset - shownStart < shownEnd - offset) link.start else link.end
            hidden += link.end - link.start - link.label.length
        }
        return offset + hidden
    }
}

/** Shows mentions as labels in a field without the thread composer's other highlights. */
@Composable
internal fun rememberMentionLabels(): VisualTransformation {
    val colors = GoatTheme.colors
    return remember(colors) { ComposerInlineTokenVisualTransformation(colors, includeSlashCommands = false, highlightsTokens = false) }
}
