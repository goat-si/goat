package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.runtime.MutableIntState
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextGeometricTransform
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.isUnspecified
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX

/** A formula may be this much taller than the line before the line grows: its box has empty space above the letters. */
private const val TALL_FORMULA_RATIO = 1.15f

private val PLACEHOLDER_TAGS = listOf(INLINE_MATH_TAG, THREAD_CHIP_TAG, FILE_LINK_CHIP_TAG, LINK_ICON_TAG)

/** A piece of a paragraph: text, or a formula too wide for the line. */
internal sealed interface MathFlowPiece {
    data class Prose(val text: AnnotatedString) : MathFlowPiece
    data class WideFormula(val tex: String) : MathFlowPiece
}

/**
 * Cuts [text] around every inline formula wider than [maxWidthPx], so the formula gets a line of its own that scrolls
 * sideways. Null when all of them fit.
 */
internal fun splitWideFormulas(text: AnnotatedString, maxWidthPx: Int, formulaWidthPx: (String) -> Float): List<MathFlowPiece>? {
    if (maxWidthPx <= 0) return null
    val wide = text.getStringAnnotations(INLINE_MATH_TAG, 0, text.length).filter { formulaWidthPx(it.item) > maxWidthPx }
    if (wide.isEmpty()) return null
    return buildList {
        var cursor = 0
        fun prose(end: Int) {
            var from = cursor
            var to = end
            while (from < to && text.text[from].isWhitespace()) from++
            while (to > from && text.text[to - 1].isWhitespace()) to--
            if (to > from) add(MathFlowPiece.Prose(text.subSequence(from, to)))
        }
        for (formula in wide.sortedBy { it.start }) {
            prose(formula.start)
            add(MathFlowPiece.WideFormula(formula.item))
            cursor = formula.end
        }
        prose(text.length)
    }
}

/** Text and style for a paragraph whose tall formulas need lines of their own height. */
internal data class ExpandingText(val text: AnnotatedString, val style: TextStyle)

/**
 * Compose sets one fixed height for every line of a paragraph with a line height, so a fraction would run into the
 * lines around it. With a formula taller than the line, the fixed height goes and each line takes its natural height.
 * The spaces then carry the usual line height: they are set in a larger size and narrowed back to their own width, so
 * lines without a formula keep their spacing.
 */
internal fun expandLinesForTallFormulas(
    text: AnnotatedString,
    style: TextStyle,
    inlineContent: Map<String, InlineTextContent>,
    measurer: TextMeasurer,
    density: Density,
): ExpandingText {
    if (style.lineHeight.isUnspecified || !style.fontSize.isSpecified) return ExpandingText(text, style)
    val fontPx = with(density) { style.fontSize.toPx() }
    val linePx = if (style.lineHeight.isEm) style.lineHeight.value * fontPx else with(density) { style.lineHeight.toPx() }
    val tall = text.getStringAnnotations(INLINE_MATH_TAG, 0, text.length).any { formula ->
        val height = inlineContent[INLINE_MATH_ID_PREFIX + formula.item]?.placeholder?.height
        height != null && with(density) { height.toPx() } > linePx * TALL_FORMULA_RATIO
    }
    if (!tall) return ExpandingText(text, style)
    val natural = style.copy(lineHeight = TextUnit.Unspecified)
    val scale = linePx / measurer.measure("x", natural, maxLines = 1).size.height.coerceAtLeast(1)
    if (scale <= 1f) return ExpandingText(text, natural)
    val strut = SpanStyle(fontSize = style.fontSize * scale, textGeometricTransform = TextGeometricTransform(scaleX = 1f / scale))
    val placeholders = PLACEHOLDER_TAGS.flatMap { tag -> text.getStringAnnotations(tag, 0, text.length) }.sortedBy { it.start }
    val expanded = AnnotatedString.Builder(text).apply {
        var next = 0
        text.text.forEachIndexed { index, char ->
            while (next < placeholders.size && placeholders[next].end <= index) next++
            val inPlaceholder = next < placeholders.size && placeholders[next].start <= index
            if (char == ' ' && !inPlaceholder) addStyle(strut, index, index + 1)
        }
    }.toAnnotatedString()
    return ExpandingText(expanded, natural)
}

/** Remembers the width this text may take. Unlike BoxWithConstraints it also works where a parent asks for intrinsic sizes. */
internal fun Modifier.recordMaxWidth(width: MutableIntState): Modifier = layout { measurable, constraints ->
    if (constraints.hasBoundedWidth && width.intValue != constraints.maxWidth) width.intValue = constraints.maxWidth
    val placeable = measurable.measure(constraints)
    layout(placeable.width, placeable.height) { placeable.placeRelative(0, 0) }
}
