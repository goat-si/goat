package si.goat.mobile.features.richcontent.math

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance

/**
 * Renders a display LaTeX formula natively with Compose [TextMeasurer] and [Canvas].
 * Expressions outside the bounded LaTeX subset or exceeding [MathLimits] fall back cleanly to
 * [HighlightedCodeBlock] with `language = "math"`, matching RN when math rendering is off.
 */
@Composable
fun NativeMathBlock(
    tex: String,
    modifier: Modifier = Modifier,
    fallbackCode: String = tex,
    isFinal: Boolean = true,
) {
    val parsed = remember(tex) { parseMathTex(tex, display = true) }
    when (parsed) {
        is MathParseResult.Unsupported -> {
            HighlightedCodeBlock(
                code = fallbackCode,
                language = "math",
                modifier = modifier,
                isFinal = isFinal,
            )
        }
        is MathParseResult.Supported -> {
            NativeMathCanvas(
                ast = parsed.root,
                tex = tex,
                modifier = modifier,
            )
        }
    }
}

private val DISPLAY_FORMULA_STYLE = TextStyle(fontSize = 18.sp)

@Composable
internal fun NativeMathCanvas(
    ast: MathNode,
    tex: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val ink = colors.foreground
    val density = LocalDensity.current
    val textMeasurer = rememberTextMeasurer()
    val fontSize = LocalGoatTextAppearance.current.text(DISPLAY_FORMULA_STYLE).fontSize
    val baseFontSizePx = with(density) { fontSize.toPx() }

    val layout = remember(ast, baseFontSizePx, density) {
        layoutMath(ast, baseFontSizePx, composeMathTextMeasurer(textMeasurer, density, ink))
    }

    val widthDp = with(density) { (layout.width + 8f).toDp() }
    val heightDp = with(density) { (layout.height + 8f).toDp() }
    val mathA11y = stringResource(R.string.math_expression_a11y, tex.trim())

    Box(
        modifier = modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(vertical = 8.dp, horizontal = 4.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = mathA11y
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(modifier = Modifier.size(width = widthDp, height = heightDp)) {
            drawMathLayout(layout, textMeasurer, density, ink, padX = 4f, padY = 4f)
        }
    }
}

/** A [MathTextMeasurer] over Compose's [TextMeasurer] in the math fonts. */
internal fun composeMathTextMeasurer(textMeasurer: TextMeasurer, density: Density, ink: Color): MathTextMeasurer =
    MathTextMeasurer { text, fontSizePx, style ->
        val sp = with(density) { fontSizePx.toSp() }
        val result = textMeasurer.measure(
            text = text,
            style = mathTextStyle(sp, style, ink),
            softWrap = false,
            maxLines = 1,
        )
        MeasuredMathText(
            width = result.size.width.toFloat(),
            height = result.size.height.toFloat(),
            baseline = result.firstBaseline,
        )
    }

/** Draws a laid-out formula, its top left at ([padX], [padY]); block and inline math share it. */
internal fun DrawScope.drawMathLayout(
    layout: MathLayoutBox,
    textMeasurer: TextMeasurer,
    density: Density,
    ink: Color,
    padX: Float,
    padY: Float,
) {
    for (op in layout.ops) {
        when (op) {
            is MathDrawOp.Text -> {
                val sp = with(density) { op.fontSizePx.toSp() }
                drawText(
                    textMeasurer = textMeasurer,
                    text = op.text,
                    topLeft = Offset(op.x + padX, op.y + padY),
                    style = mathTextStyle(sp, op.style, ink),
                    softWrap = false,
                    maxLines = 1,
                )
            }
            is MathDrawOp.Line -> {
                drawLine(
                    color = ink,
                    start = Offset(op.startX + padX, op.startY + padY),
                    end = Offset(op.endX + padX, op.endY + padY),
                    strokeWidth = op.strokeWidth,
                    cap = StrokeCap.Square,
                )
            }
            is MathDrawOp.Radical -> drawRadical(op, padX, padY, ink)
            is MathDrawOp.HorizontalBrace -> drawHorizontalBrace(op, padX, padY, ink)
            is MathDrawOp.Delimiter -> drawDelimiter(op, padX, padY, ink)
        }
    }
}

private fun mathTextStyle(
    fontSize: androidx.compose.ui.unit.TextUnit,
    style: MathTextStyle,
    color: Color,
): TextStyle = when (style) {
    MathTextStyle.ITALIC -> TextStyle(
        fontFamily = FontFamily.Serif,
        fontStyle = FontStyle.Italic,
        fontWeight = FontWeight.Normal,
        fontSize = fontSize,
        color = color,
    )
    MathTextStyle.UPRIGHT -> TextStyle(
        fontFamily = FontFamily.Serif,
        fontStyle = FontStyle.Normal,
        fontWeight = FontWeight.Normal,
        fontSize = fontSize,
        color = color,
    )
    MathTextStyle.BOLD_UPRIGHT -> TextStyle(
        fontFamily = FontFamily.Serif,
        fontStyle = FontStyle.Normal,
        fontWeight = FontWeight.Bold,
        fontSize = fontSize,
        color = color,
    )
    MathTextStyle.BOLD_ITALIC -> TextStyle(
        fontFamily = FontFamily.Serif,
        fontStyle = FontStyle.Italic,
        fontWeight = FontWeight.Bold,
        fontSize = fontSize,
        color = color,
    )
    MathTextStyle.SANS -> TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontStyle = FontStyle.Normal,
        fontWeight = FontWeight.Normal,
        fontSize = fontSize,
        color = color,
    )
    MathTextStyle.MONO -> TextStyle(
        fontFamily = FontFamily.Monospace,
        fontStyle = FontStyle.Normal,
        fontWeight = FontWeight.Normal,
        fontSize = fontSize,
        color = color,
    )
}

private fun DrawScope.drawRadical(op: MathDrawOp.Radical, padX: Float, padY: Float, color: Color) {
    val x0 = op.x + padX
    val y0 = op.y + padY
    val hw = op.hookWidth
    val h = op.bodyHeight
    val stroke = Stroke(width = op.strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val path = Path().apply {
        moveTo(x0, y0 + h * 0.62f)
        lineTo(x0 + hw * 0.25f, y0 + h * 0.54f)
        lineTo(x0 + hw * 0.55f, y0 + h * 0.96f)
        lineTo(x0 + hw, y0 + op.strokeWidth * 0.5f)
        lineTo(x0 + hw + op.bodyWidth, y0 + op.strokeWidth * 0.5f)
    }
    drawPath(path = path, color = color, style = stroke)
}

private fun DrawScope.drawHorizontalBrace(op: MathDrawOp.HorizontalBrace, padX: Float, padY: Float, color: Color) {
    val left = op.x + padX
    val right = left + op.width
    val center = (left + right) * 0.5f
    val tip = if (op.over) op.y + padY else op.y + padY + op.height
    val ends = if (op.over) op.y + padY + op.height else op.y + padY
    val middle = (tip + ends) * 0.5f
    val curl = minOf(op.height, op.width * 0.25f)
    val path = Path().apply {
        moveTo(left, ends)
        quadraticTo(left, middle, left + curl, middle)
        lineTo(center - curl, middle)
        quadraticTo(center, middle, center, tip)
        quadraticTo(center, middle, center + curl, middle)
        lineTo(right - curl, middle)
        quadraticTo(right, middle, right, ends)
    }
    drawPath(path = path, color = color, style = Stroke(op.strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round))
}

private fun DrawScope.drawDelimiter(op: MathDrawOp.Delimiter, padX: Float, padY: Float, color: Color) {
    val x = op.x + padX
    val y = op.y + padY
    val w = op.width
    val h = op.height
    val stroke = Stroke(width = op.strokeWidth, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val path = Path()
    when (op.delimiter) {
        MathDelimiter.NONE -> return
        MathDelimiter.LPAREN -> {
            path.moveTo(x + w * 0.85f, y)
            path.quadraticTo(x + w * 0.05f, y + h * 0.5f, x + w * 0.85f, y + h)
        }
        MathDelimiter.RPAREN -> {
            path.moveTo(x + w * 0.15f, y)
            path.quadraticTo(x + w * 0.95f, y + h * 0.5f, x + w * 0.15f, y + h)
        }
        MathDelimiter.LBRACKET -> {
            path.moveTo(x + w * 0.85f, y)
            path.lineTo(x + w * 0.25f, y)
            path.lineTo(x + w * 0.25f, y + h)
            path.lineTo(x + w * 0.85f, y + h)
        }
        MathDelimiter.RBRACKET -> {
            path.moveTo(x + w * 0.15f, y)
            path.lineTo(x + w * 0.75f, y)
            path.lineTo(x + w * 0.75f, y + h)
            path.lineTo(x + w * 0.15f, y + h)
        }
        MathDelimiter.LBRACE -> {
            val mid = y + h * 0.5f
            path.moveTo(x + w * 0.85f, y)
            path.cubicTo(x + w * 0.35f, y, x + w * 0.55f, mid, x + w * 0.12f, mid)
            path.cubicTo(x + w * 0.55f, mid, x + w * 0.35f, y + h, x + w * 0.85f, y + h)
        }
        MathDelimiter.RBRACE -> {
            val mid = y + h * 0.5f
            path.moveTo(x + w * 0.15f, y)
            path.cubicTo(x + w * 0.65f, y, x + w * 0.45f, mid, x + w * 0.88f, mid)
            path.cubicTo(x + w * 0.45f, mid, x + w * 0.65f, y + h, x + w * 0.15f, y + h)
        }
        MathDelimiter.PIPE -> {
            drawLine(color, Offset(x + w * 0.5f, y), Offset(x + w * 0.5f, y + h), op.strokeWidth)
            return
        }
        MathDelimiter.DOUBLE_PIPE -> {
            drawLine(color, Offset(x + w * 0.3f, y), Offset(x + w * 0.3f, y + h), op.strokeWidth)
            drawLine(color, Offset(x + w * 0.7f, y), Offset(x + w * 0.7f, y + h), op.strokeWidth)
            return
        }
        MathDelimiter.LFLOOR -> {
            path.moveTo(x + w * 0.25f, y)
            path.lineTo(x + w * 0.25f, y + h)
            path.lineTo(x + w * 0.85f, y + h)
        }
        MathDelimiter.RFLOOR -> {
            path.moveTo(x + w * 0.75f, y)
            path.lineTo(x + w * 0.75f, y + h)
            path.lineTo(x + w * 0.15f, y + h)
        }
        MathDelimiter.LCEIL -> {
            path.moveTo(x + w * 0.85f, y)
            path.lineTo(x + w * 0.25f, y)
            path.lineTo(x + w * 0.25f, y + h)
        }
        MathDelimiter.RCEIL -> {
            path.moveTo(x + w * 0.15f, y)
            path.lineTo(x + w * 0.75f, y)
            path.lineTo(x + w * 0.75f, y + h)
        }
        MathDelimiter.LANGLE -> {
            path.moveTo(x + w * 0.85f, y)
            path.lineTo(x + w * 0.15f, y + h * 0.5f)
            path.lineTo(x + w * 0.85f, y + h)
        }
        MathDelimiter.RANGLE -> {
            path.moveTo(x + w * 0.15f, y)
            path.lineTo(x + w * 0.85f, y + h * 0.5f)
            path.lineTo(x + w * 0.15f, y + h)
        }
    }
    drawPath(path = path, color = color, style = stroke)
}
