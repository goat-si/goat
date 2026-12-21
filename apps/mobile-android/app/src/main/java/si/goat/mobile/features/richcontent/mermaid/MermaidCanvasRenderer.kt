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
import kotlin.math.roundToInt
import kotlin.math.sin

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
    val linePaint = strokePaint(theme.line.toArgb(), 1.5f)
    val dashedPaint = strokePaint(theme.line.toArgb(), 1.5f).apply {
        pathEffect = DashPathEffect(floatArrayOf(6f, 4f), 0f)
    }
    val arrowFill = fillPaint(theme.line.toArgb())
    val labelBg = fillPaint(theme.background.toArgb())
    val labelBorder = strokePaint(theme.border.toArgb(), 1f)
    val labelText = textPaint(theme.muted.toArgb(), 11.5f, Paint.Align.CENTER)

    for (edge in layout.edges) {
        val path = Path().apply {
            moveTo(edge.start.x, edge.start.y)
            quadTo(edge.control.x, edge.control.y, edge.end.x, edge.end.y)
        }
        canvas.drawPath(path, if (edge.edge.isDashed) dashedPaint else linePaint)
        drawArrowHead(canvas, edge.control, edge.end, arrowFill)
    }

    // Draw edge label pills in a second pass after all strokes so crossing edges never strike through pills.
    for (edge in layout.edges) {
        val lbl = edge.edge.label
        val center = edge.labelCenter
        if (!lbl.isNullOrBlank() && center != null) {
            val textW = labelText.measureText(lbl)
            val padX = 6f
            val padY = 3.5f
            val bgRect = RectF(
                center.x - textW / 2f - padX,
                center.y - 8f - padY,
                center.x + textW / 2f + padX,
                center.y + 6f + padY,
            )
            canvas.drawRoundRect(bgRect, 6f, 6f, labelBg)
            canvas.drawRoundRect(bgRect, 6f, 6f, labelBorder)
            drawCenteredText(canvas, lbl, center.x, center.y, labelText)
        }
    }

    val fillSurface = fillPaint(theme.surface.toArgb())
    val fillAlt = fillPaint(theme.surfaceAlt.toArgb())
    val borderPaint = strokePaint(theme.border.toArgb(), 1.25f)
    val nodeText = textPaint(theme.foreground.toArgb(), 13f, Paint.Align.CENTER, bold = false)

    for (item in layout.nodes) {
        val r = item.rect
        val rectF = RectF(r.left, r.top, r.right, r.bottom)
        when (item.node.shape) {
            MermaidNodeShape.RECTANGLE -> {
                canvas.drawRoundRect(rectF, 4f, 4f, fillSurface)
                canvas.drawRoundRect(rectF, 4f, 4f, borderPaint)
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
                canvas.drawPath(diamond, borderPaint)
            }
        }
        val clipped = ellipsize(item.node.label, nodeText, r.width - 14f)
        drawCenteredText(canvas, clipped, r.centerX, r.centerY, nodeText)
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

    for (p in layout.participants) {
        canvas.drawLine(p.lifelineX, p.topRect.bottom, p.lifelineX, p.bottomRect.top, lifelinePaint)
        for (rect in listOf(p.topRect, p.bottomRect)) {
            val rf = RectF(rect.left, rect.top, rect.right, rect.bottom)
            canvas.drawRoundRect(rf, 6f, 6f, boxFill)
            canvas.drawRoundRect(rf, 6f, 6f, boxBorder)
            val label = ellipsize(p.name, actorText, rect.width - 12f)
            drawCenteredText(canvas, label, rect.centerX, rect.centerY, actorText)
        }
    }

    val solidArrow = strokePaint(theme.line.toArgb(), 1.5f)
    val dashedArrow = strokePaint(theme.line.toArgb(), 1.5f).apply {
        pathEffect = DashPathEffect(floatArrayOf(6f, 4f), 0f)
    }
    val arrowFill = fillPaint(theme.line.toArgb())
    val msgText = textPaint(theme.foreground.toArgb(), 11.5f, Paint.Align.CENTER)

    for (msg in layout.messages) {
        val paint = if (msg.message.isDashed) dashedArrow else solidArrow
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
            canvas.drawText(msg.message.label, msg.fromX + 6f, msg.y - 6f, msgText)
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
            canvas.drawText(msg.message.label, midX, msg.y - 7f, msgText)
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
    val tickText = textPaint(theme.muted.toArgb(), 11f, Paint.Align.RIGHT)
    val xLabelText = textPaint(theme.muted.toArgb(), 11f, Paint.Align.CENTER)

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

private fun ellipsize(text: String, paint: Paint, maxWidth: Float): String {
    if (maxWidth <= 0f || paint.measureText(text) <= maxWidth) return text
    val ellipsis = "…"
    val ellipsisW = paint.measureText(ellipsis)
    var end = text.length
    while (end > 1 && paint.measureText(text, 0, end) + ellipsisW > maxWidth) {
        end--
    }
    return text.substring(0, end) + ellipsis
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
