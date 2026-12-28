package si.goat.mobile.features.richcontent.mermaid

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import androidx.compose.ui.graphics.toArgb
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import kotlin.math.sin
import java.io.ByteArrayOutputStream

/** Whether there is a size to draw. A diagram with numbers far out of range has none, and a view or a bitmap of that size throws. */
internal val MermaidLayout.hasSize: Boolean get() = width.isFinite() && height.isFinite() && width > 0f && height > 0f

/** [renderMermaidToBitmap] for the full screen, at half or a quarter of the size when the memory does not hold it. Null when nothing fits. */
internal fun renderMermaidThatFits(
    layout: MermaidLayout,
    theme: MermaidThemePalette,
    longestSidePx: Int,
    render: (MermaidLayout, MermaidThemePalette, Int) -> Bitmap = ::renderMermaidToBitmap,
): Bitmap? {
    if (!layout.hasSize) return null
    for (side in listOf(longestSidePx, longestSidePx / 2, longestSidePx / 4)) {
        try {
            return render(layout, theme, side)
        } catch (_: OutOfMemoryError) {
            continue
        }
    }
    return null
}

/** [bitmap] as a PNG, or null when the memory does not hold it. */
internal fun mermaidPng(bitmap: Bitmap): ByteArray? = try {
    ByteArrayOutputStream().takeIf { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }?.toByteArray()
} catch (_: OutOfMemoryError) {
    null
}

/**
 * Renders a laid-out [MermaidLayout] into an Android [Bitmap] whose longest side is
 * [longestSidePx] (3072 px by default, matching RN `MermaidCodeBlock.tsx`) over the code block
 * background [MermaidThemePalette.background].
 */
fun renderMermaidToBitmap(
    layout: MermaidLayout,
    theme: MermaidThemePalette,
    longestSidePx: Int = MERMAID_EXPORT_LONGEST_SIDE_PX,
): Bitmap {
    val safeW = max(1f, layout.width)
    val safeH = max(1f, layout.height)
    val scale = longestSidePx.coerceAtLeast(1) / max(safeW, safeH)
    val outW = (safeW * scale).roundToInt().coerceAtLeast(1)
    val outH = (safeH * scale).roundToInt().coerceAtLeast(1)
    val bitmap = Bitmap.createBitmap(outW, outH, Bitmap.Config.ARGB_8888)
    bitmap.eraseColor(theme.background.toArgb())
    val canvas = Canvas(bitmap)
    canvas.drawColor(theme.background.toArgb())
    canvas.save()
    canvas.scale(scale, scale)
    drawMermaidLayout(canvas, layout, theme)
    canvas.restore()
    return bitmap
}

/**
 * Shared vector renderer drawing [layout] onto [canvas] in the layout's logical coordinate space.
 * Used directly by Compose `Canvas` (scaled to fit) and by [renderMermaidToBitmap].
 */
fun drawMermaidLayout(
    canvas: Canvas,
    layout: MermaidLayout,
    theme: MermaidThemePalette,
) {
    when (layout) {
        is MermaidLayout.GraphLayout -> drawGraph(canvas, layout, theme)
        is MermaidLayout.SequenceLayout -> drawSequence(canvas, layout, theme)
        is MermaidLayout.XYChartLayout -> drawXYChart(canvas, layout, theme)
    }
}

private fun drawGraph(
    canvas: Canvas,
    layout: MermaidLayout.GraphLayout,
    theme: MermaidThemePalette,
) {
    // 1. Subgraph containers (outermost first) in tactile monochrome Recessed Precision styling.
    if (layout.subgraphs.isNotEmpty()) {
        val sgBorderPaint = strokePaint(theme.border.toArgb(), 1.15f)
        val sgTitlePaint = textPaint(
            theme.foreground.copy(alpha = 0.88f).toArgb(),
            MermaidTextMeasure.SUBGRAPH_TITLE_FONT_SIZE,
            Paint.Align.LEFT,
            bold = true,
        )
        for (sg in layout.subgraphs.sortedBy { it.depth }) {
            val r = sg.rect
            val rectF = RectF(r.left, r.top, r.right, r.bottom)
            val fillAlpha = (0.045f + 0.025f * min(sg.depth, 3)).coerceAtMost(0.12f)
            val sgFillPaint = fillPaint(theme.foreground.copy(alpha = fillAlpha).toArgb())
            canvas.drawRoundRect(rectF, 12f, 12f, sgFillPaint)
            canvas.drawRoundRect(rectF, 12f, 12f, sgBorderPaint)

            val titleLines = sg.titleLines.ifEmpty {
                sg.subgraph.title.takeIf { it.isNotBlank() }?.split('\n').orEmpty()
            }
            if (titleLines.isNotEmpty()) {
                val fm = sgTitlePaint.fontMetrics
                val maxW = max(24f, r.width - 28f)
                for ((idx, line) in titleLines.withIndex()) {
                    val clipped = ellipsize(line, sgTitlePaint, maxW)
                    val baseline = sg.titlePos.y - fm.ascent + idx * MermaidTextMeasure.SUBGRAPH_TITLE_LINE_HEIGHT
                    canvas.drawText(clipped, sg.titlePos.x, baseline, sgTitlePaint)
                }
            }
        }
    }

    // 2. Edges and arrowheads.
    val linePaint = strokePaint(theme.line.toArgb(), 1.5f)
    val thickPaint = strokePaint(theme.line.toArgb(), 2.4f)
    val dashedPaint = strokePaint(theme.line.toArgb(), 1.5f).apply {
        pathEffect = DashPathEffect(floatArrayOf(6f, 4f), 0f)
    }
    val arrowFill = fillPaint(theme.line.toArgb())

    for (edge in layout.edges) {
        val path = Path().apply {
            moveTo(edge.start.x, edge.start.y)
            quadTo(edge.control.x, edge.control.y, edge.end.x, edge.end.y)
        }
        val paint = when {
            edge.edge.isDashed -> dashedPaint
            edge.edge.isThick -> thickPaint
            else -> linePaint
        }
        canvas.drawPath(path, paint)
        if (edge.edge.hasArrowhead) {
            drawArrowHead(canvas, edge.control, edge.end, arrowFill)
        }
    }

    // 3. Nodes with geometric shapes and centered multiline Korean/CJK labels.
    val fillSurface = fillPaint(theme.surface.toArgb())
    val fillAlt = fillPaint(theme.surfaceAlt.toArgb())
    val borderPaint = strokePaint(theme.border.toArgb(), 1.25f)
    val diamondBorderPaint = strokePaint(theme.accent.copy(alpha = 0.48f).toArgb(), 1.35f)
    val nodeText = textPaint(theme.foreground.toArgb(), MermaidTextMeasure.NODE_FONT_SIZE, Paint.Align.CENTER)

    for (item in layout.nodes) {
        val r = item.rect
        val rectF = RectF(r.left, r.top, r.right, r.bottom)
        when (item.node.shape) {
            MermaidNodeShape.RECTANGLE -> {
                canvas.drawRoundRect(rectF, 6f, 6f, fillSurface)
                canvas.drawRoundRect(rectF, 6f, 6f, borderPaint)
            }
            MermaidNodeShape.ROUNDED -> {
                canvas.drawRoundRect(rectF, 12f, 12f, fillSurface)
                canvas.drawRoundRect(rectF, 12f, 12f, borderPaint)
            }
            MermaidNodeShape.STADIUM -> {
                val radius = r.height / 2f
                canvas.drawRoundRect(rectF, radius, radius, fillSurface)
                canvas.drawRoundRect(rectF, radius, radius, borderPaint)
            }
            MermaidNodeShape.CIRCLE -> {
                canvas.drawOval(rectF, fillAlt)
                canvas.drawOval(rectF, borderPaint)
            }
            MermaidNodeShape.DIAMOND -> {
                val diamond = Path().apply {
                    moveTo(r.centerX, r.top)
                    lineTo(r.right, r.centerY)
                    lineTo(r.centerX, r.bottom)
                    lineTo(r.left, r.centerY)
                    close()
                }
                canvas.drawPath(diamond, fillAlt)
                canvas.drawPath(diamond, diamondBorderPaint)
            }
            MermaidNodeShape.HEXAGON -> {
                val inset = min(14f, r.width * 0.16f)
                val hex = Path().apply {
                    moveTo(r.left + inset, r.top)
                    lineTo(r.right - inset, r.top)
                    lineTo(r.right, r.centerY)
                    lineTo(r.right - inset, r.bottom)
                    lineTo(r.left + inset, r.bottom)
                    lineTo(r.left, r.centerY)
                    close()
                }
                canvas.drawPath(hex, fillAlt)
                canvas.drawPath(hex, borderPaint)
            }
            MermaidNodeShape.CYLINDER -> {
                drawCylinder(canvas, r, fillSurface, borderPaint)
            }
        }

        val lines = item.wrappedLines.ifEmpty { item.node.label.split('\n') }
        val maxTextW = if (item.node.shape == MermaidNodeShape.DIAMOND) r.width * 0.72f else r.width - 14f
        val centerY = r.centerY + if (item.node.shape == MermaidNodeShape.CYLINDER) 3f else 0f
        drawCenteredMultilineText(
            canvas = canvas,
            lines = lines,
            centerX = r.centerX,
            centerY = centerY,
            lineHeight = MermaidTextMeasure.NODE_LINE_HEIGHT,
            maxWidth = maxTextW,
            paint = nodeText,
        )
    }

    // 4. Edge label pills drawn last so crossing strokes never cut through labels.
    val labelBg = fillPaint(theme.background.toArgb())
    val labelBorder = strokePaint(theme.border.toArgb(), 1f)
    val labelText = textPaint(theme.muted.toArgb(), MermaidTextMeasure.EDGE_LABEL_FONT_SIZE, Paint.Align.CENTER)

    for (edge in layout.edges) {
        val lbl = edge.edge.label
        val center = edge.labelCenter
        if (!lbl.isNullOrBlank() && center != null) {
            val lines = lbl.split('\n')
            val textW = lines.maxOfOrNull { labelText.measureText(it) } ?: 0f
            val totalH = lines.size * MermaidTextMeasure.EDGE_LABEL_LINE_HEIGHT
            val padX = 7f
            val padY = 4f
            val bgRect = RectF(
                center.x - textW / 2f - padX,
                center.y - totalH / 2f - padY,
                center.x + textW / 2f + padX,
                center.y + totalH / 2f + padY,
            )
            canvas.drawRoundRect(bgRect, 6f, 6f, labelBg)
            canvas.drawRoundRect(bgRect, 6f, 6f, labelBorder)
            drawCenteredMultilineText(
                canvas = canvas,
                lines = lines,
                centerX = center.x,
                centerY = center.y,
                lineHeight = MermaidTextMeasure.EDGE_LABEL_LINE_HEIGHT,
                maxWidth = textW + 4f,
                paint = labelText,
            )
        }
    }
}

private fun drawSequence(
    canvas: Canvas,
    layout: MermaidLayout.SequenceLayout,
    theme: MermaidThemePalette,
) {
    val lifelinePaint = strokePaint(theme.border.toArgb(), 1.25f).apply {
        pathEffect = DashPathEffect(floatArrayOf(5f, 4f), 0f)
    }
    val boxFill = fillPaint(theme.surface.toArgb())
    val boxBorder = strokePaint(theme.border.toArgb(), 1.25f)
    val actorText = textPaint(theme.foreground.toArgb(), 12.5f, Paint.Align.CENTER, bold = true)

    // 1. Lifelines first so blocks and messages layer cleanly over them.
    for (p in layout.participants) {
        canvas.drawLine(p.lifelineX, p.topRect.bottom, p.lifelineX, p.bottomRect.top, lifelinePaint)
    }

    // 2. Control blocks (`alt`/`else`/`opt`/`loop`/`par`/`rect`/`critical`).
    if (layout.blocks.isNotEmpty()) {
        val blockBorder = strokePaint(theme.border.toArgb(), 1.1f)
        val dividerPaint = strokePaint(theme.border.toArgb(), 1f).apply {
            pathEffect = DashPathEffect(floatArrayOf(5f, 4f), 0f)
        }
        val badgeFill = fillPaint(theme.surfaceAlt.toArgb())
        val kindText = textPaint(theme.foreground.toArgb(), 12f, Paint.Align.LEFT, bold = true)
        val condText = textPaint(theme.muted.toArgb(), 12f, Paint.Align.LEFT)

        for (item in layout.blocks.sortedBy { it.block.depth }) {
            val r = item.rect
            val rf = RectF(r.left, r.top, r.right, r.bottom)
            val fillAlpha = (0.035f + 0.02f * min(item.block.depth, 3)).coerceAtMost(0.10f)
            canvas.drawRoundRect(rf, 8f, 8f, fillPaint(theme.foreground.copy(alpha = fillAlpha).toArgb()))
            canvas.drawRoundRect(rf, 8f, 8f, blockBorder)

            val kindLabel = item.block.kind
            val badgeW = kindText.measureText(kindLabel) + 14f
            val badgeH = 20f
            val badgeRect = RectF(r.left, r.top, min(r.right, r.left + badgeW), r.top + badgeH)
            canvas.drawRoundRect(badgeRect, 6f, 6f, badgeFill)
            drawCenteredText(canvas, kindLabel, r.left + 7f, r.top + badgeH / 2f, kindText)

            if (item.block.label.isNotBlank()) {
                val maxCondW = max(24f, r.right - (r.left + badgeW + 12f))
                val cond = ellipsize("[${item.block.label}]", condText, maxCondW)
                drawCenteredText(canvas, cond, r.left + badgeW + 6f, r.top + badgeH / 2f, condText)
            }

            for (div in item.dividers) {
                canvas.drawLine(r.left, div.y, r.right, div.y, dividerPaint)
                val divText = if (div.label.isNotBlank()) "[${div.kind} ${div.label}]" else "[${div.kind}]"
                val clipped = ellipsize(divText, condText, max(24f, r.width - 16f))
                drawCenteredText(canvas, clipped, r.left + 8f, div.y + 11f, condText)
            }
        }
    }

    // 3. Participant boxes (top and bottom).
    for (p in layout.participants) {
        for (rect in listOf(p.topRect, p.bottomRect)) {
            val rf = RectF(rect.left, rect.top, rect.right, rect.bottom)
            canvas.drawRoundRect(rf, 6f, 6f, boxFill)
            canvas.drawRoundRect(rf, 6f, 6f, boxBorder)
            val label = ellipsize(p.label, actorText, rect.width - 12f)
            drawCenteredText(canvas, label, rect.centerX, rect.centerY, actorText)
        }
    }

    // 4. Notes.
    if (layout.notes.isNotEmpty()) {
        val noteFill = fillPaint(theme.surfaceAlt.toArgb())
        val noteBorder = strokePaint(theme.border.toArgb(), 1f)
        val noteText = textPaint(theme.foreground.toArgb(), 12f, Paint.Align.CENTER)
        for (item in layout.notes) {
            val r = item.rect
            val rf = RectF(r.left, r.top, r.right, r.bottom)
            canvas.drawRoundRect(rf, 6f, 6f, noteFill)
            canvas.drawRoundRect(rf, 6f, 6f, noteBorder)
            val lines = item.wrappedLines.ifEmpty { item.note.text.split('\n') }
            drawCenteredMultilineText(
                canvas = canvas,
                lines = lines,
                centerX = r.centerX,
                centerY = r.centerY,
                lineHeight = 16f,
                maxWidth = r.width - 12f,
                paint = noteText,
            )
        }
    }

    // 5. Sequence messages.
    val solidArrow = strokePaint(theme.line.toArgb(), 1.5f)
    val dashedArrow = strokePaint(theme.line.toArgb(), 1.5f).apply {
        pathEffect = DashPathEffect(floatArrayOf(6f, 4f), 0f)
    }
    val arrowFill = fillPaint(theme.line.toArgb())
    val msgText = textPaint(theme.foreground.toArgb(), 12f, Paint.Align.CENTER)

    for (msg in layout.messages) {
        val paint = if (msg.message.isDashed) dashedArrow else solidArrow
        val msgLines = msg.message.label.split('\n')
        if (msg.isSelf) {
            val loopW = 30f
            val loopH = 18f
            val path = Path().apply {
                moveTo(msg.fromX, msg.y)
                lineTo(msg.fromX + loopW, msg.y)
                lineTo(msg.fromX + loopW, msg.y + loopH)
                lineTo(msg.fromX, msg.y + loopH)
            }
            canvas.drawPath(path, paint)
            drawArrowHead(
                canvas,
                MermaidPoint(msg.fromX + loopW, msg.y + loopH),
                MermaidPoint(msg.fromX, msg.y + loopH),
                arrowFill,
            )
            msgText.textAlign = Paint.Align.LEFT
            val startY = msg.y - 6f - (msgLines.size - 1) * 15.5f
            for ((idx, line) in msgLines.withIndex()) {
                canvas.drawText(line, msg.fromX + 6f, startY + idx * 15.5f, msgText)
            }
            msgText.textAlign = Paint.Align.CENTER
        } else {
            canvas.drawLine(msg.fromX, msg.y, msg.toX, msg.y, paint)
            drawArrowHead(
                canvas,
                MermaidPoint(msg.fromX, msg.y),
                MermaidPoint(msg.toX, msg.y),
                arrowFill,
            )
            val midX = (msg.fromX + msg.toX) / 2f
            val startY = msg.y - 7f - (msgLines.size - 1) * 15.5f
            for ((idx, line) in msgLines.withIndex()) {
                canvas.drawText(line, midX, startY + idx * 15.5f, msgText)
            }
        }
    }
}

private fun drawXYChart(
    canvas: Canvas,
    layout: MermaidLayout.XYChartLayout,
    theme: MermaidThemePalette,
) {
    val gridPaint = strokePaint(theme.border.toArgb(), 1f)
    val axisPaint = strokePaint(theme.line.toArgb(), 1.5f)
    val tickText = textPaint(theme.muted.toArgb(), 12f, Paint.Align.RIGHT)
    val xLabelText = textPaint(theme.muted.toArgb(), 12f, Paint.Align.CENTER)

    if (!layout.title.isNullOrBlank()) {
        val titlePaint = textPaint(theme.foreground.toArgb(), 13.5f, Paint.Align.CENTER, bold = true)
        canvas.drawText(layout.title, layout.width / 2f, layout.titleY, titlePaint)
    }

    val plot = layout.plotRect
    for (tick in layout.yTicks) {
        canvas.drawLine(plot.left, tick.y, plot.right, tick.y, gridPaint)
        drawCenteredText(canvas, tick.label, plot.left - 8f, tick.y, tickText)
    }
    canvas.drawLine(plot.left, plot.top, plot.left, plot.bottom, axisPaint)
    canvas.drawLine(plot.left, plot.bottom, plot.right, plot.bottom, axisPaint)

    val seriesColors = listOf(theme.accent, theme.secondarySeries, theme.tertiarySeries)

    for (bar in layout.bars) {
        val color = seriesColors[bar.seriesIndex % seriesColors.size].copy(alpha = 0.85f)
        val rf = RectF(bar.rect.left, bar.rect.top, bar.rect.right, bar.rect.bottom)
        canvas.drawRoundRect(rf, 3f, 3f, fillPaint(color.toArgb()))
    }

    val bgHalo = strokePaint(theme.background.toArgb(), 1.5f)
    for (line in layout.lines) {
        if (line.points.isEmpty()) continue
        val color = seriesColors[line.seriesIndex % seriesColors.size]
        val linePaint = strokePaint(color.toArgb(), 2.2f)
        val dotFill = fillPaint(color.toArgb())
        val path = Path().apply {
            moveTo(line.points.first().x, line.points.first().y)
            for (pt in line.points.drop(1)) lineTo(pt.x, pt.y)
        }
        canvas.drawPath(path, linePaint)
        for (pt in line.points) {
            canvas.drawCircle(pt.x, pt.y, 3.5f, dotFill)
            canvas.drawCircle(pt.x, pt.y, 3.5f, bgHalo)
        }
    }

    for ((label, x) in layout.xLabels) {
        canvas.drawText(label, x, plot.bottom + 18f, xLabelText)
    }
}

private fun drawCylinder(
    canvas: Canvas,
    r: MermaidRect,
    fillPaint: Paint,
    borderPaint: Paint,
) {
    val capH = min(12f, r.height * 0.24f)
    val topOval = RectF(r.left, r.top, r.right, r.top + capH)
    val bottomOval = RectF(r.left, r.bottom - capH, r.right, r.bottom)
    val body = Path().apply {
        moveTo(r.left, topOval.centerY())
        lineTo(r.left, bottomOval.centerY())
        quadTo(r.centerX, r.bottom + capH * 0.25f, r.right, bottomOval.centerY())
        lineTo(r.right, topOval.centerY())
        close()
    }
    canvas.drawPath(body, fillPaint)
    canvas.drawOval(topOval, fillPaint)
    val outline = Path().apply {
        moveTo(r.left, topOval.centerY())
        lineTo(r.left, bottomOval.centerY())
        quadTo(r.centerX, r.bottom + capH * 0.25f, r.right, bottomOval.centerY())
        lineTo(r.right, topOval.centerY())
    }
    canvas.drawPath(outline, borderPaint)
    canvas.drawOval(topOval, borderPaint)
}

private fun drawArrowHead(
    canvas: Canvas,
    from: MermaidPoint,
    to: MermaidPoint,
    paint: Paint,
) {
    val angle = atan2((to.y - from.y).toDouble(), (to.x - from.x).toDouble())
    val headLen = 8.5
    val spread = Math.toRadians(28.0)
    val x1 = to.x - (headLen * cos(angle - spread)).toFloat()
    val y1 = to.y - (headLen * sin(angle - spread)).toFloat()
    val x2 = to.x - (headLen * cos(angle + spread)).toFloat()
    val y2 = to.y - (headLen * sin(angle + spread)).toFloat()
    val path = Path().apply {
        moveTo(to.x, to.y)
        lineTo(x1, y1)
        lineTo(x2, y2)
        close()
    }
    canvas.drawPath(path, paint)
}

private fun drawCenteredText(canvas: Canvas, text: String, x: Float, centerY: Float, paint: Paint) {
    val fm = paint.fontMetrics
    val baseline = centerY - (fm.ascent + fm.descent) / 2f
    canvas.drawText(text, x, baseline, paint)
}

private fun drawCenteredMultilineText(
    canvas: Canvas,
    lines: List<String>,
    centerX: Float,
    centerY: Float,
    lineHeight: Float,
    maxWidth: Float,
    paint: Paint,
) {
    if (lines.isEmpty()) return
    val totalHeight = lines.size * lineHeight
    val firstCenterY = centerY - totalHeight / 2f + lineHeight / 2f
    for ((idx, line) in lines.withIndex()) {
        val clipped = ellipsize(line, paint, maxWidth)
        drawCenteredText(canvas, clipped, centerX, firstCenterY + idx * lineHeight, paint)
    }
}

private fun ellipsize(text: String, paint: Paint, maxWidth: Float): String {
    if (maxWidth <= 0f || paint.measureText(text) <= maxWidth) return text
    val ellipsis = "…"
    val available = (maxWidth - paint.measureText(ellipsis)).coerceAtLeast(0f)
    if (available <= 0f) return ellipsis
    var end = paint.breakText(text, true, available, null)
    if (end <= 0 || end > text.length) {
        // Fallback binary search in O(log N) if breakText is unavailable in a test shadow.
        var lo = 1
        var hi = text.length
        while (lo < hi) {
            val mid = (lo + hi + 1) ushr 1
            if (paint.measureText(text, 0, mid) <= available) lo = mid else hi = mid - 1
        }
        end = lo
    }
    if (end in 1 until text.length && Character.isHighSurrogate(text[end - 1])) {
        end = max(1, end - 1)
    }
    return text.substring(0, end.coerceIn(1, text.length)) + ellipsis
}

private fun fillPaint(argb: Int): Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    color = argb
    style = Paint.Style.FILL
}

private fun strokePaint(argb: Int, width: Float): Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    color = argb
    style = Paint.Style.STROKE
    strokeWidth = width
    strokeCap = Paint.Cap.ROUND
    strokeJoin = Paint.Join.ROUND
}

private fun textPaint(
    argb: Int,
    sizePx: Float,
    align: Paint.Align,
    bold: Boolean = false,
): Paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
    color = argb
    textSize = sizePx
    textAlign = align
    typeface = if (bold) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
}
