package si.goat.mobile.features.devtools.diff

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.prs.review.ReviewWordDiff
import si.goat.mobile.features.richcontent.code.SyntaxHighlighter
import si.goat.mobile.features.richcontent.code.resolveHighlightLanguage

/** The coloured text of one diff line, with tabs widened as [normalizeDiffLineText] does. */
data class DiffLineStyle(
    val text: AnnotatedString,
    /** The characters that differ from the line it replaces or that replaces it. */
    val changed: List<IntRange> = emptyList(),
)

/** Syntax colours and changed words of a file's diff (RN features/review/useNativeReviewDiffHighlighting.ts). */
internal object DiffLineStyles {
    /** [contextLines] are the unchanged lines revealed around the hunks. */
    fun build(detail: DiffFileDetail, isDark: Boolean, contextLines: List<List<DiffLineItem>> = emptyList()): Map<DiffLineItem, DiffLineStyle> {
        val language = resolveHighlightLanguage(path = detail.summary.path)
        val styles = HashMap<DiffLineItem, DiffLineStyle>()
        for (lines in detail.hunks.map { it.lines } + contextLines) {
            // Each side is read as the code it is, so a comment or string opened on a removed line does not colour the new ones.
            val before = highlight(lines.filter { it.kind == DiffLineKind.DELETION || it.kind == DiffLineKind.CONTEXT }, language, isDark)
            val after = highlight(lines.filter { it.kind == DiffLineKind.ADDITION || it.kind == DiffLineKind.CONTEXT }, language, isDark)
            val changed = changedWords(lines)
            for (line in lines) {
                val text = (if (line.kind == DiffLineKind.DELETION) before[line] else after[line]) ?: continue
                styles[line] = DiffLineStyle(text, changed[line].orEmpty())
            }
        }
        return styles
    }

    private fun highlight(lines: List<DiffLineItem>, language: String, isDark: Boolean): Map<DiffLineItem, AnnotatedString> {
        if (lines.isEmpty()) return emptyMap()
        val texts = lines.map { normalizeDiffLineText(it.content) }
        val coloured = SyntaxHighlighter.highlightLines(texts.joinToString("\n"), language, isDark)
        return lines.withIndex().associate { (index, line) ->
            // A stray line break inside a line would shift every line after it, so the text decides whether it still fits.
            line to (coloured.getOrNull(index)?.takeIf { it.text == texts[index] } ?: AnnotatedString(texts[index]))
        }
    }

    /** Pairs the removed lines of a change with the added lines that follow them, first with first. */
    private fun changedWords(lines: List<DiffLineItem>): Map<DiffLineItem, List<IntRange>> {
        val ranges = HashMap<DiffLineItem, List<IntRange>>()
        var at = 0
        while (at < lines.size) {
            val removed = lines.runFrom(at, DiffLineKind.DELETION)
            val added = lines.runFrom(at + removed.size, DiffLineKind.ADDITION)
            removed.zip(added).forEach { (old, new) ->
                val (gone, come) = ReviewWordDiff.ranges(normalizeDiffLineText(old.content), normalizeDiffLineText(new.content))
                ranges[old] = gone
                ranges[new] = come
            }
            at += maxOf(1, removed.size + added.size)
        }
        return ranges
    }

    private fun List<DiffLineItem>.runFrom(start: Int, kind: DiffLineKind): List<DiffLineItem> =
        subList(start.coerceAtMost(size), size).takeWhile { it.kind == kind }

    /** The part of [style] that [rendered] draws from [start] on; its first character is the +, - or wrap mark. */
    fun compose(rendered: String, start: Int, style: DiffLineStyle?, mark: Color, word: Color): AnnotatedString {
        val code = rendered.drop(1)
        val end = start + code.length
        val source = style?.text?.takeIf { it.length >= end && it.text.regionMatches(start, code, 0, code.length) }
        return buildAnnotatedString {
            append(rendered.take(1))
            addStyle(SpanStyle(color = mark), 0, length)
            if (source == null) append(code) else append(source.subSequence(start, end))
            if (source == null) return@buildAnnotatedString
            for (range in style.changed) {
                val from = maxOf(range.first, start)
                val to = minOf(range.last + 1, end)
                if (from < to) addStyle(SpanStyle(background = word), 1 + from - start, 1 + to - start)
            }
        }
    }
}

/** The styles of the shown file, worked out off the main thread. Lines are plain until they are there. */
@Composable
internal fun rememberDiffLineStyles(detail: DiffFileDetail?, gaps: List<DiffContextGap>): Map<DiffLineItem, DiffLineStyle> {
    val isDark = GoatTheme.colors.isDark
    val styles by produceState(emptyMap<DiffLineItem, DiffLineStyle>(), detail, gaps, isDark) {
        value = if (detail == null) emptyMap() else withContext(Dispatchers.Default) {
            DiffLineStyles.build(detail, isDark, gaps.flatMap { listOf(it.linesAfterPrevious, it.linesBeforeNext) })
        }
    }
    return styles
}
