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
import androidx.compose.ui.text.TextStyle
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
fun isRenderableInlineMath(tex: String): Boolean =
    !readsAsProse(tex) && parseMathTex(tex, display = false) is MathParseResult.Supported

/**
 * Text between two prices (`5$입니다. 할인가는 3$입니다`) looks like a formula of Korean letters. A formula with letters
 * outside ASCII has a TeX command, a script or an equals sign. Without a command it holds neither a sentence end nor two
 * words side by side.
 */
private fun readsAsProse(tex: String): Boolean {
    if ('\\' in tex || tex.none { it.code >= 0x80 && it.isLetter() }) return false
    if (tex.none { it == '^' || it == '_' || it == '=' }) return true
    var previous = ' '
    var spaced = false
    for (char in tex) {
        if (char.isWhitespace()) {
            spaced = true
            continue
        }
        if (spaced && previous in ".!?") return true
        val words = spaced && previous.isLetterOrDigit() && char.isLetterOrDigit()
        if (words && (previous.code >= 0x80 || char.code >= 0x80)) return true
        previous = char
        spaced = false
    }
    return false
}

/** A placeholder [height] tall whose formula starts [top] below its upper edge. */
internal data class InlineMathBox(val height: Float, val top: Float)

/**
 * The placeholder that puts a formula's baseline on the text's baseline. Compose can only centre a placeholder on the
 * letters, whose middle is [textCentre] above the baseline, so the box reaches equally far above and below that middle.
 */
internal fun baselineAlignedBox(layout: MathLayoutBox, textCentre: Float, pad: Float): InlineMathBox {
    val above = layout.baseline - textCentre
    val below = layout.height - layout.baseline + textCentre
    val half = maxOf(above, below) + pad
    return InlineMathBox(height = half * 2f, top = half - above)
}

/**
 * The inline contents for the formulas of a paragraph in [style]: each placeholder takes the formula's laid-out size,
 * shares the text's baseline, and draws with [drawMathLayout], as block math draws.
 */
@Composable
internal fun rememberInlineMathContent(texs: List<String>, style: TextStyle, ink: Color): Map<String, InlineTextContent> {
    if (texs.isEmpty()) return emptyMap()
    val density = LocalDensity.current
    val textMeasurer = rememberTextMeasurer()
    return remember(texs, style, density, ink, textMeasurer) {
        val fontSizePx = with(density) { (if (style.fontSize.isSpecified) style.fontSize else 16.sp).toPx() }
        val letters = textMeasurer.measure("x", style.copy(lineHeight = TextUnit.Unspecified), maxLines = 1)
        val textCentre = letters.firstBaseline - letters.size.height / 2f
        val measurer = composeMathTextMeasurer(textMeasurer, density, ink)
        texs.distinct().mapNotNull { tex ->
            val root = (parseMathTex(tex, display = false) as? MathParseResult.Supported)?.root ?: return@mapNotNull null
            val layout = layoutMath(root, fontSizePx, measurer)
            val box = baselineAlignedBox(layout, textCentre, INLINE_MATH_PAD_PX)
            val placeholder = with(density) {
                Placeholder(
                    width = (layout.width + 2 * INLINE_MATH_PAD_PX).toSp(),
                    height = box.height.toSp(),
                    placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                )
            }
            INLINE_MATH_ID_PREFIX + tex to InlineTextContent(placeholder) {
                Canvas(Modifier.fillMaxSize()) {
                    drawMathLayout(layout, textMeasurer, density, ink, INLINE_MATH_PAD_PX, box.top)
                }
            }
        }.toMap()
    }
}
