package si.goat.mobile.features.richcontent.marks

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.features.richcontent.markdown.FILE_LINK_CHIP_TAG
import si.goat.mobile.features.richcontent.markdown.INLINE_MATH_TAG
import si.goat.mobile.features.richcontent.markdown.LINK_ICON_TAG
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLink
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLinkKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownTableCell
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.THREAD_CHIP_TAG

/** Annotation over marked words. Its item is the rank and the tone ([inlineMarkOf]). */
internal const val INLINE_MARK_TAG = "rich-inline-mark"
private const val MARK_WORD = ":mark"

private val CHIP_TAGS = listOf(THREAD_CHIP_TAG, LINK_ICON_TAG, FILE_LINK_CHIP_TAG)
private val ATOM_TAGS = CHIP_TAGS + listOf(LINK_TAG, INLINE_MATH_TAG)

internal fun inlineMarkOf(item: String): InlineMark? {
    val (rank, tone) = item.split(':').takeIf { it.size == 2 } ?: return null
    return InlineMark(rank.toIntOrNull() ?: return null, InlineMark.Tone.fromName(tone) ?: return null)
}

/** The marks of a finished text. Making a link tappable cuts a mark at the link, so pieces that touch are joined again. */
internal fun AnnotatedString.inlineMarks(): List<AnnotatedString.Range<InlineMark>> {
    val joined = ArrayList<AnnotatedString.Range<InlineMark>>()
    for (piece in getStringAnnotations(INLINE_MARK_TAG, 0, length).sortedBy { it.start }) {
        val mark = inlineMarkOf(piece.item) ?: continue
        val last = joined.lastOrNull()
        if (last != null && last.end == piece.start && last.item == mark) {
            joined[joined.lastIndex] = last.copy(end = piece.end)
        } else {
            joined += AnnotatedString.Range(mark, piece.start, piece.end)
        }
    }
    return joined
}

/**
 * This parsed text without mark syntax, with [look] on the marked words (iOS InlineMarkSpans.swift). Code, formulas, chips and
 * links are one piece each: a mark can cover them but never starts or ends inside. A text whose layout is not drawn over
 * ([drawsShapes] false) gets a plain background or underline.
 */
internal fun AnnotatedString.withInlineMarks(look: (InlineMark) -> GoatMarkTheme.Look?, drawsShapes: Boolean = true): AnnotatedString {
    if (!InlineMarkScanner.mayContain(text)) return this
    val masked = StringBuilder(text)
    fun blank(start: Int, end: Int) {
        for (index in start until end) masked.setCharAt(index, InlineMarkScanner.BLANK)
    }
    spanStyles.filter { it.item.fontFamily == FontFamily.Monospace }.forEach { blank(it.start, it.end) }
    ATOM_TAGS.forEach { tag -> getStringAnnotations(tag, 0, length).forEach { blank(it.start, it.end) } }
    getLinkAnnotations(0, length).forEach { blank(it.start, it.end) }
    val pieces = InlineMarkScanner.pieces(masked) ?: return this
    val source = this
    return buildAnnotatedString {
        for (piece in pieces) {
            val start = length
            append(source.subSequence(piece.start, piece.end))
            val mark = piece.mark ?: continue
            addStringAnnotation(INLINE_MARK_TAG, "${mark.rank}:${mark.tone.wireName}", start, length)
            val shown = look(mark) ?: continue
            if (shown.isBold) addStyle(SpanStyle(fontWeight = FontWeight.SemiBold), start, length)
            val ink = shown.ink
            if (ink == null) {
                if (!drawsShapes) addStyle(SpanStyle(textDecoration = TextDecoration.Underline), start, length)
                continue
            }
            // Code and chips keep their own ground, so they keep their own ink.
            forEachRunWithoutGround(source, piece.start, piece.end) { from, to ->
                val style = if (drawsShapes) SpanStyle(color = ink) else SpanStyle(color = ink, background = shown.color)
                addStyle(style, start + from - piece.start, start + to - piece.start)
            }
            // On a fill a link has the ink of the words around it, so a line shows that it is one. Chips have an icon.
            val links = source.getStringAnnotations(LINK_TAG, piece.start, piece.end) + source.getLinkAnnotations(piece.start, piece.end)
            for (link in links) {
                if (CHIP_TAGS.any { source.hasStringAnnotations(it, link.start, link.end) }) continue
                addStyle(SpanStyle(textDecoration = TextDecoration.Underline), start + link.start - piece.start, start + link.end - piece.start)
            }
        }
    }
}

private inline fun forEachRunWithoutGround(text: AnnotatedString, start: Int, end: Int, action: (Int, Int) -> Unit) {
    var from = start
    val grounds = text.spanStyles.filter { it.item.fontFamily == FontFamily.Monospace && it.start < end && it.end > start }.sortedBy { it.start }
    for (ground in grounds) {
        if (ground.start > from) action(from, ground.start)
        from = maxOf(from, ground.end)
    }
    if (from < end) action(from, end)
}

/** Two dollar signs in two marks read as one formula with mark syntax inside. That one is text. */
internal fun isMarkSyntaxInFormula(tex: String): Boolean = "$MARK_WORD[" in tex || "]{rank=" in tex || "]{tone=" in tex

/** Whether the bracket at [index] is the one of `:mark[`, which no link and no reference may take. */
internal fun isMarkBracket(text: CharSequence, index: Int): Boolean =
    index >= MARK_WORD.length && text.startsWith(MARK_WORD, index - MARK_WORD.length) && text.getOrNull(index - MARK_WORD.length - 1) != ':'

/**
 * Repairs what the Rust parser did to marks: a formula made of two of them is text, a bare link gives back the end of its mark,
 * `:mark[label](url)` gets its brackets back around the link, and labels lose the syntax inside them.
 */
internal fun RustRichMarkdownText.repairedForMarks(): RustRichMarkdownText {
    if (!text.contains(MARK_WORD) && !InlineMarkScanner.mayContain(text) && mathRanges.none { isMarkSyntaxInFormula(it.tex) }) return this
    val hasOpener = text.contains("$MARK_WORD[")
    val out = StringBuilder(text.length)
    val newRuns = ArrayList<RustRichMarkdownInlineRun>(runs.size)
    val newLinks = ArrayList(links)
    fun emit(run: RustRichMarkdownInlineRun, value: String) {
        val start = out.length
        out.append(value)
        newRuns += run.copy(displayUtf16Start = start, displayUtf16End = out.length)
    }
    fun bracket(value: String) = emit(RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT), value)
    var markedLink: Int? = null
    runs.forEachIndexed { index, run ->
        val start = run.displayUtf16Start.coerceIn(0, text.length)
        val value = text.substring(start, run.displayUtf16End.coerceIn(start, text.length))
        if (markedLink != null && run.linkIndex != markedLink) {
            bracket("]")
            markedLink = null
        }
        val link = run.linkIndex?.let(links::getOrNull)
        val tex = run.mathIndex?.let(mathRanges::getOrNull)?.tex
        when {
            tex != null && isMarkSyntaxInFormula(tex) -> emit(run.copy(kind = RustRichMarkdownRunKind.TEXT, mathIndex = null), InlineMarkScanner.guardingEscapes("$$tex$"))
            link != null && run.kind == RustRichMarkdownRunKind.TEXT -> {
                val end = if (link.kind == RustMarkdownLinkKind.AUTOLINK && hasOpener) unmatchedBracket(value) else -1
                if (end > 0) {
                    newLinks += RustMarkdownLink(link.kind, link.href.dropLast(value.length - end), link.title, link.blockedReason)
                    emit(run.copy(linkIndex = newLinks.lastIndex), value.substring(0, end))
                    emit(run.copy(linkIndex = null), value.substring(end))
                } else {
                    emit(run, InlineMarkScanner.strip(value))
                }
            }
            else -> {
                emit(run, value)
                val next = runs.getOrNull(index + 1)?.linkIndex
                if (run.kind == RustRichMarkdownRunKind.TEXT && next != null && isMarkBracket(value, value.length)) {
                    bracket("[")
                    markedLink = next
                }
            }
        }
    }
    if (markedLink != null) bracket("]")
    return copy(text = out.toString(), runs = newRuns, links = newLinks)
}

/** Gives code and formulas the backslashes back that the parser did not get to see. */
internal fun RustRichMarkdownDocument.restoringEscapesInCode(): RustRichMarkdownDocument {
    fun restore(text: String) = InlineMarkScanner.restoringEscapes(text)
    fun restore(text: RustRichMarkdownText): RustRichMarkdownText {
        val restored = StringBuilder(text.text)
        for (run in text.runs) {
            if (run.kind != RustRichMarkdownRunKind.CODE && run.kind != RustRichMarkdownRunKind.INLINE_MATH && run.kind != RustRichMarkdownRunKind.DISPLAY_MATH) continue
            val start = run.displayUtf16Start.coerceIn(0, restored.length)
            val end = run.displayUtf16End.coerceIn(start, restored.length)
            restored.replace(start, end, restore(restored.substring(start, end)))
        }
        return text.copy(text = restored.toString(), mathRanges = text.mathRanges.map { it.copy(tex = restore(it.tex)) })
    }
    fun restore(cell: RustRichMarkdownTableCell) = cell.copy(text = restore(cell.text))
    return copy(
        blocks = blocks.map { block ->
            block.copy(
                nodes = block.nodes.map { node ->
                    val kind = when (val kind = node.kind) {
                        is RustRichMarkdownNodeKind.Paragraph -> kind.copy(text = restore(kind.text))
                        is RustRichMarkdownNodeKind.Heading -> kind.copy(text = restore(kind.text))
                        is RustRichMarkdownNodeKind.CodeBlock -> kind.copy(code = restore(kind.code))
                        is RustRichMarkdownNodeKind.MathBlock -> kind.copy(tex = restore(kind.tex), raw = restore(kind.raw))
                        is RustRichMarkdownNodeKind.Table -> kind.copy(header = kind.header.map(::restore), rows = kind.rows.map { it.map(::restore) })
                        is RustRichMarkdownNodeKind.Details -> kind.copy(summaryText = kind.summaryText?.let(::restore))
                        is RustRichMarkdownNodeKind.BlockQuote, is RustRichMarkdownNodeKind.ListBlock,
                        is RustRichMarkdownNodeKind.ListItem, RustRichMarkdownNodeKind.ThematicBreak,
                        -> kind
                    }
                    node.copy(kind = kind)
                },
            )
        },
    )
}

private fun unmatchedBracket(label: String): Int {
    var depth = 0
    label.forEachIndexed { index, char ->
        if (char == '[') depth++
        if (char == ']') {
            if (depth == 0) return index
            depth--
        }
    }
    return -1
}
