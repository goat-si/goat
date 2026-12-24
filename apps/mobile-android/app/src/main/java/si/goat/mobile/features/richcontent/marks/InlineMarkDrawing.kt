package si.goat.mobile.features.richcontent.marks

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatMarkTheme

/** Draws the marks of [text] behind it (iOS InlineMarkDrawing.swift). [layout] is read while drawing, so a new one only redraws. */
internal fun Modifier.drawInlineMarks(
    text: AnnotatedString,
    look: (InlineMark) -> GoatMarkTheme.Look?,
    layout: () -> TextLayoutResult?,
): Modifier {
    val marks = text.inlineMarks().mapNotNull { mark -> look(mark.item)?.let { Triple(mark.start, mark.end, it) } }
    if (marks.isEmpty()) return this
    return drawBehind {
        // A text that changed is drawn once with the layout before it.
        val result = layout()?.takeIf { it.layoutInput.text.length == text.length } ?: return@drawBehind
        for ((start, end, shown) in marks) drawMark(result, start, end, shown)
    }
}

private fun DrawScope.drawMark(layout: TextLayoutResult, start: Int, end: Int, look: GoatMarkTheme.Look) {
    val font = layout.layoutInput.style.fontSize.takeIf { it.isSp }?.toPx() ?: return
    for (line in layout.getLineForOffset(start)..layout.getLineForOffset(end)) {
        val from = maxOf(start, layout.getLineStart(line))
        val to = minOf(end, layout.getLineEnd(line, visibleEnd = true))
        if (from >= to) continue
        val bounds = layout.getPathForRange(from, to).getBounds()
        if (bounds.width <= 0f) continue
        val baseline = layout.getLineBaseline(line)
        // The line can be higher than its letters. The mark is as high as the letters.
        val letters = Rect(bounds.left, baseline - font * 0.95f, bounds.right, baseline + font * 0.25f)
        // Half a dp to the sides, which is the room between two letters: more would run under the comma after the mark.
        fun fill(dx: Float, dy: Int, radius: Int) {
            val x = dx.dp.toPx()
            val y = dy.dp.toPx()
            drawRoundRect(
                look.color, Offset(letters.left - x, letters.top - y), Size(letters.width + 2 * x, letters.height + 2 * y), CornerRadius(radius.dp.toPx()),
            )
        }
        when (look.shape) {
            GoatMarkTheme.Shape.HIGHLIGHTER -> fill(dx = 0f, dy = 0, radius = 2)
            GoatMarkTheme.Shape.PLATE -> fill(dx = 0.5f, dy = 0, radius = 4)
            // A rounder corner would cut into the foot of a "p".
            GoatMarkTheme.Shape.PILL -> fill(dx = 0.5f, dy = 0, radius = 6)
            // A fill across the line would run under words that are not marked, and a bar at one side is ruled out (DESIGN.md INV-02).
            GoatMarkTheme.Shape.BAND -> fill(dx = 0.5f, dy = 2, radius = 0)
            GoatMarkTheme.Shape.UNDERLINE -> {
                val y = baseline + font * 0.14f
                drawLine(look.color, Offset(letters.left, y), Offset(letters.right, y), strokeWidth = look.lineWidthDp.dp.toPx())
            }
            GoatMarkTheme.Shape.NONE -> Unit
        }
    }
}

/** Says after the text which of its words are good, a warning, a danger or the main point. */
@Composable
internal fun Modifier.describeInlineMarks(text: AnnotatedString): Modifier {
    val marks = text.inlineMarks()
    if (marks.isEmpty()) return this
    val good = stringResource(R.string.rich_mark_good)
    val warning = stringResource(R.string.rich_mark_warning)
    val danger = stringResource(R.string.rich_mark_danger)
    val important = stringResource(R.string.rich_mark_important)
    val described = marks.mapNotNull { mark ->
        val label = when (mark.item.tone) {
            InlineMark.Tone.GOOD -> good
            InlineMark.Tone.WARN -> warning
            InlineMark.Tone.DANGER -> danger
            InlineMark.Tone.NEUTRAL -> if (mark.item.rank == 1) important else return@mapNotNull null
        }
        "$label: ${text.text.substring(mark.start, mark.end)}"
    }
    return if (described.isEmpty()) this else semantics { stateDescription = described.joinToString(", ") }
}
