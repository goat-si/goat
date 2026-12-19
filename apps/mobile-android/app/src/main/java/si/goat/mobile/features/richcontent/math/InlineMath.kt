package si.goat.mobile.features.richcontent.math

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.isSpecified
import androidx.compose.ui.unit.sp

/** Inline-content id of an inline formula: this prefix, then its TeX. */
const val INLINE_MATH_ID_PREFIX = "goat-math:"

private const val INLINE_MATH_PAD_PX = 2f

/** An inline `$tex$` or `$$tex$$` span in a paragraph, and the index after its closing delimiter. */
data class InlineMathSpan(val tex: String, val end: Int)

/**
 * md4c's `latexMath` inline spans, which RN turns on with the math setting (EnrichedMarkdownText.tsx:314-317): `$tex$`
 * or `$$tex$$` on one line, the opener not followed and the closer not preceded by whitespace. The scan stops at the
 * first matching delimiter, so "$5 and $10" stays text, and every `$` is looked at once.
 */
fun matchInlineMath(text: String, start: Int): InlineMathSpan? {
    if (start >= text.length || text[start] != '$') return null
    val delimiter = if (text.startsWith("$$", start)) "$$" else "$"
    val from = start + delimiter.length
    if (from >= text.length || text[from].isWhitespace() || text[from] == '$') return null
    var index = from
    while (index < text.length) {
        val char = text[index]
        if (char == '\n') return null
        if (char == '\\') {
            index += 2
            continue
        }
        if (text.startsWith(delimiter, index)) {
            if (text[index - 1].isWhitespace()) return null
            return InlineMathSpan(text.substring(from, index), index + delimiter.length)
        }
        if (char == '$') return null
        index++
    }
    return null
}

/** Whether [tex] is inside the native math subset, so an inline span renders as math instead of staying text. */
fun isRenderableInlineMath(tex: String): Boolean = parseMathTex(tex) is MathParseResult.Supported

/**
 * The inline contents for the formulas of a paragraph: each placeholder takes the formula's laid-out size at the
 * paragraph's [fontSize] and draws it with [drawMathLayout], as block math draws.
 */
@Composable
internal fun rememberInlineMathContent(texs: List<String>, fontSize: TextUnit, ink: Color): Map<String, InlineTextContent> {
    if (texs.isEmpty()) return emptyMap()
    val density = LocalDensity.current
    val textMeasurer = rememberTextMeasurer()
    val fontSizePx = with(density) { (if (fontSize.isSpecified) fontSize else 16.sp).toPx() }
    return remember(texs, fontSizePx, density, ink, textMeasurer) {
        val measurer = composeMathTextMeasurer(textMeasurer, density, ink)
        texs.distinct().mapNotNull { tex ->
            val root = (parseMathTex(tex) as? MathParseResult.Supported)?.root ?: return@mapNotNull null
            val layout = layoutMath(root, fontSizePx, measurer)
            val placeholder = with(density) {
                Placeholder(
                    width = (layout.width + 2 * INLINE_MATH_PAD_PX).toSp(),
                    height = (layout.height + 2 * INLINE_MATH_PAD_PX).toSp(),
                    placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                )
            }
            INLINE_MATH_ID_PREFIX + tex to InlineTextContent(placeholder) {
                Canvas(Modifier.fillMaxSize()) {
                    drawMathLayout(layout, textMeasurer, density, ink, INLINE_MATH_PAD_PX, INLINE_MATH_PAD_PX)
                }
            }
        }.toMap()
    }
}
