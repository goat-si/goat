package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.unit.dp

/** 14dp box, 1.5dp round strokes, one ink (RN `WorkLogMicroGlyph.tsx`). Device and bubble use platform icons. */
@Composable
fun ThreadWorkGlyphView(glyph: ThreadWorkGlyph, color: Color, modifier: Modifier = Modifier) {
    when (glyph) {
        ThreadWorkGlyph.DEVICE -> Icon(Icons.Outlined.Smartphone, null, tint = color, modifier = modifier.size(14.dp))
        ThreadWorkGlyph.CHAT ->
            Icon(Icons.Outlined.ChatBubbleOutline, null, tint = color, modifier = modifier.size(14.dp))
        else -> Canvas(modifier = modifier.size(14.dp)) { drawMicroGlyph(glyph, color) }
    }
}

private fun DrawScope.drawMicroGlyph(glyph: ThreadWorkGlyph, color: Color) {
    val unit = size.minDimension / 14f
    val stroke = Stroke(width = 1.5f * unit, cap = StrokeCap.Round, join = StrokeJoin.Round)
    fun p(x: Float, y: Float) = Offset(x * unit, y * unit)
    fun line(x1: Float, y1: Float, x2: Float, y2: Float) =
        drawLine(color, p(x1, y1), p(x2, y2), strokeWidth = stroke.width, cap = StrokeCap.Round)
    fun ring(cx: Float, cy: Float, r: Float) =
        drawCircle(color, radius = r * unit, center = p(cx, cy), style = stroke)
    when (glyph) {
        ThreadWorkGlyph.COMMAND -> {
            val path = Path().apply {
                moveTo(2.75f * unit, 4.25f * unit)
                lineTo(6f * unit, 7f * unit)
                lineTo(2.75f * unit, 9.75f * unit)
            }
            drawPath(path, color, style = stroke)
            line(7.25f, 10.25f, 11.25f, 10.25f)
        }
        ThreadWorkGlyph.THOUGHT -> {
            ring(7f, 7f, 4.5f)
            drawCircle(color, radius = 1.45f * unit, center = p(7f, 7f))
        }
        ThreadWorkGlyph.FANOUT -> {
            ring(3.25f, 7f, 1.35f)
            ring(10.75f, 3.75f, 1.35f)
            ring(10.75f, 10.25f, 1.35f)
            line(4.6f, 6.4f, 9.4f, 4.3f)
            line(4.6f, 7.6f, 9.4f, 9.7f)
        }
        ThreadWorkGlyph.FILE -> {
            val path = Path().apply {
                moveTo(4f * unit, 2.25f * unit)
                lineTo(8.25f * unit, 2.25f * unit)
                lineTo(10.75f * unit, 4.75f * unit)
                lineTo(10.75f * unit, 11.75f * unit)
                lineTo(4f * unit, 11.75f * unit)
                close()
                moveTo(8.25f * unit, 2.25f * unit)
                lineTo(8.25f * unit, 4.75f * unit)
                lineTo(10.75f * unit, 4.75f * unit)
            }
            drawPath(path, color, style = stroke)
        }
        ThreadWorkGlyph.DIFF -> {
            line(7f, 2.75f, 7f, 8.25f)
            line(4.25f, 5.5f, 9.75f, 5.5f)
            line(4.25f, 11f, 9.75f, 11f)
        }
        ThreadWorkGlyph.SEARCH -> {
            ring(6.25f, 6.25f, 3.6f)
            line(9f, 9f, 11.5f, 11.5f)
        }
        ThreadWorkGlyph.DEVICE, ThreadWorkGlyph.CHAT -> drawRect(color, size = Size.Zero)
    }
}
