package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily

/**
 * `<br>`, `<br/>` and `<br />` in any case are how a table cell breaks a line, since a pipe table's row is one line of
 * source (iOS `MarkdownTableCellLineBreaks`). This works on the parsed cell, so inline code keeps the tag as text and a
 * new line can never start a list or a heading.
 */
internal object MarkdownTableLineBreaks {
    private val BREAK_TAG = Regex("[ \\t]*<br[ \\t]*/?>[ \\t]*", RegexOption.IGNORE_CASE)
    private val PLACEHOLDER_TAGS = listOf(THREAD_CHIP_TAG, FILE_LINK_CHIP_TAG, LINK_ICON_TAG, INLINE_MATH_TAG)

    fun apply(cell: AnnotatedString): AnnotatedString {
        if (!cell.text.contains("<br", ignoreCase = true)) return cell
        val literal = cell.spanStyles.filter { it.item.fontFamily == FontFamily.Monospace }.map { it.start until it.end } +
            PLACEHOLDER_TAGS.flatMap { tag -> cell.getStringAnnotations(tag, 0, cell.length).map { it.start until it.end } }
        val breaks = BREAK_TAG.findAll(cell.text).map { it.range }
            .filter { tag -> literal.none { it.first <= tag.last && tag.first <= it.last } }.toList()
        if (breaks.isEmpty()) return cell
        return buildAnnotatedString {
            var cursor = 0
            for (tag in breaks) {
                if (cursor < tag.first) append(cell.subSequence(cursor, tag.first))
                append('\n')
                cursor = tag.last + 1
            }
            if (cursor < cell.length) append(cell.subSequence(cursor, cell.length))
        }
    }
}
