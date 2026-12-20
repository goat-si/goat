package si.goat.mobile.features.richcontent.chart

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.min

/**
 * Resolved chart theme colors mirroring RN `NativeChartCard.tsx:53-74` and
 * `lib/htmlRenderTheme.ts` / `@goat2/shared/htmlRender` (`--chart-1..6`, `--foreground`,
 * `--muted-foreground`, `--border`, `--card`).
 */
@Immutable
data class ResolvedChartColors(
    val palette: List<Color>,
    val foreground: Color,
    val mutedForeground: Color,
    val grid: Color,
    val card: Color,
    val subtle: Color,
)

/**
 * Parses a CSS hex color (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`) into a Compose [Color]
 * without touching `android.graphics.Color` so pure JVM unit tests stay Robolectric-free.
 */
fun parseCssHexColor(raw: String): Color? {
    val trimmed = raw.trim()
    if (!trimmed.startsWith("#")) return null
    val hex = trimmed.substring(1)
    return when (hex.length) {
        3 -> {
            val r = hexDigit(hex[0]) ?: return null
            val g = hexDigit(hex[1]) ?: return null
            val b = hexDigit(hex[2]) ?: return null
            Color(red = r * 17, green = g * 17, blue = b * 17, alpha = 255)
        }
        4 -> {
            val r = hexDigit(hex[0]) ?: return null
            val g = hexDigit(hex[1]) ?: return null
            val b = hexDigit(hex[2]) ?: return null
            val a = hexDigit(hex[3]) ?: return null
            Color(red = r * 17, green = g * 17, blue = b * 17, alpha = a * 17)
        }
        6 -> {
            val r = hexByte(hex, 0) ?: return null
            val g = hexByte(hex, 2) ?: return null
            val b = hexByte(hex, 4) ?: return null
            Color(red = r, green = g, blue = b, alpha = 255)
        }
        8 -> {
            val r = hexByte(hex, 0) ?: return null
            val g = hexByte(hex, 2) ?: return null
            val b = hexByte(hex, 4) ?: return null
            val a = hexByte(hex, 6) ?: return null
            Color(red = r, green = g, blue = b, alpha = a)
        }
        else -> null
    }
}

private fun hexDigit(ch: Char): Int? = when (ch) {
    in '0'..'9' -> ch - '0'
    in 'a'..'f' -> ch - 'a' + 10
    in 'A'..'F' -> ch - 'A' + 10
    else -> null
}

private fun hexByte(hex: String, offset: Int): Int? {
    val hi = hexDigit(hex[offset]) ?: return null
    val lo = hexDigit(hex[offset + 1]) ?: return null
    return (hi shl 4) or lo
}

/**
 * Maps [GoatColorTokens] into chart colors matching RN `lib/htmlRenderTheme.ts` +
 * `packages/goat2-client/src/shared/htmlRender.ts`:
 * - `--chart-1` -> `colors.focus` (theme accent)
 * - `--chart-2..6` -> `CHART_DEFAULT_PALETTE_LIGHT/DARK[1..5]` (fixed data series palette)
 * - `--foreground` -> `colors.foreground`
 * - `--muted-foreground` -> `colors.foregroundMuted`
 * - `--border` -> `colors.border` (grid lines)
 * - `--card` -> `colors.card`
 */
fun resolveChartThemeColors(tokens: GoatColorTokens): ResolvedChartColors {
    val defaults = if (tokens.isDark) CHART_DEFAULT_PALETTE_DARK else CHART_DEFAULT_PALETTE_LIGHT
    val tokenVariables = buildMap<String, Color> {
        put("--chart-1", tokens.focus)
        for (i in 1 until CHART_COLOR_TOKENS.size) {
            val parsed = defaults.getOrNull(i)?.let(::parseCssHexColor)
            if (parsed != null) {
                put(CHART_COLOR_TOKENS[i], parsed)
            }
        }
        put("--foreground", tokens.foreground)
        put("--muted-foreground", tokens.foregroundMuted)
        put("--border", tokens.border)
        put("--card", tokens.card)
    }

    val fallbackFirst = parseCssHexColor(defaults.first()) ?: tokens.focus
    val palette = CHART_COLOR_TOKENS.mapIndexed { index, token ->
        tokenVariables[token]
            ?: defaults.getOrNull(index)?.let(::parseCssHexColor)
            ?: fallbackFirst
    }

    return ResolvedChartColors(
        palette = palette,
        foreground = tokenVariables["--foreground"] ?: tokens.foreground,
        mutedForeground = tokenVariables["--muted-foreground"] ?: tokens.foregroundMuted,
        grid = tokenVariables["--border"] ?: tokens.border,
        card = tokenVariables["--card"] ?: tokens.card,
        subtle = tokens.groupedCard,
    )
}

fun resolveSeriesColor(
    explicitColor: String?,
    colorIndex: Int,
    palette: List<Color>,
    fallback: Color = Color.Unspecified,
): Color {
    if (explicitColor != null) {
        val parsed = parseCssHexColor(explicitColor)
        if (parsed != null) return parsed
    }
    if (palette.isEmpty()) return fallback
    val safeIndex = ((colorIndex % palette.size) + palette.size) % palette.size
    return palette[safeIndex]
}

@Composable
internal fun NativeChartCanvas(
    spec: NormalizedChartSpec,
    layout: ChartLayoutModel,
    colors: ResolvedChartColors,
    selectedTarget: ChartHitTarget?,
    displayTitle: String?,
    onSelectTarget: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val textMeasurer = rememberTextMeasurer()
    val isPieLike = spec.type == ChartJsonType.PIE || spec.type == ChartJsonType.DONUT
    val a11yLabel = if (selectedTarget != null) {
        formatReadoutText(selectedTarget)
    } else {
        stringResource(R.string.chart_canvas_a11y, displayTitle ?: spec.type.wireValue)
    }

    val tickTextStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 14.sp,
        color = colors.mutedForeground,
        fontFeatureSettings = GoatTokens.TabularFontFeature,
    )
    val valueTextStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.Normal,
        fontSize = 12.sp,
        lineHeight = 14.sp,
        color = colors.foreground,
        fontFeatureSettings = GoatTokens.TabularFontFeature,
    )
    val donutCenterStyle = TextStyle(
        fontFamily = FontFamily.SansSerif,
        fontWeight = FontWeight.SemiBold,
        fontSize = 14.sp,
        lineHeight = 18.sp,
        color = colors.foreground,
        fontFeatureSettings = GoatTokens.TabularFontFeature,
    )

    Canvas(
        modifier = modifier
            .fillMaxSize()
            .semantics { contentDescription = a11yLabel }
            .pointerInput(layout) {
                detectTapGestures { offset ->
                    if (size.width <= 0 || size.height <= 0) return@detectTapGestures
                    val scaleX = size.width.toDouble() / layout.width.toDouble()
                    val scaleY = size.height.toDouble() / layout.height.toDouble()
                    if (scaleX <= 0.0 || scaleY <= 0.0) return@detectTapGestures
                    val lx = offset.x.toDouble() / scaleX
                    val ly = offset.y.toDouble() / scaleY
                    val hit = findHitTargetAt(layout, lx, ly)
                    if (hit != null) {
                        onSelectTarget(hit.id)
                    }
                }
            },
    ) {
        if (size.width <= 1f || size.height <= 1f || layout.width <= 0 || layout.height <= 0) {
            return@Canvas
        }
        val sx = size.width / layout.width.toFloat()
        val sy = size.height / layout.height.toFloat()
        val sMin = min(sx, sy)

        // 1. Grid lines
        val gridStroke = 1f * sMin
        for (grid in layout.gridLines) {
            drawLine(
                color = colors.grid.copy(alpha = 0.55f),
                start = Offset((grid.x1 * sx).toFloat(), (grid.y1 * sy).toFloat()),
                end = Offset((grid.x2 * sx).toFloat(), (grid.y2 * sy).toFloat()),
                strokeWidth = gridStroke,
            )
        }

        // 2. Y axis ticks
        for (tick in layout.yTicks) {
            drawAnchoredText(
                textMeasurer = textMeasurer,
                text = tick.label,
                style = tickTextStyle,
                x = ((layout.plotArea.x - 6.0) * sx).toFloat(),
                centerY = (tick.pos * sy).toFloat(),
                anchor = ChartTextAnchor.END,
            )
        }

        // 3. X axis ticks
        val xTickCenterY = ((layout.plotArea.y + layout.plotArea.height + 12.0) * sy).toFloat()
        for (tick in layout.xTicks) {
            drawAnchoredText(
                textMeasurer = textMeasurer,
                text = tick.label,
                style = tickTextStyle,
                x = (tick.pos * sx).toFloat(),
                centerY = xTickCenterY,
                anchor = ChartTextAnchor.MIDDLE,
            )
        }

        // 4. Optional X axis title
        if (!spec.xLabel.isNullOrEmpty() && !isPieLike) {
            drawAnchoredText(
                textMeasurer = textMeasurer,
                text = spec.xLabel,
                style = tickTextStyle,
                x = ((layout.plotArea.x + layout.plotArea.width / 2.0) * sx).toFloat(),
                centerY = ((layout.height - 8.0) * sy).toFloat(),
                anchor = ChartTextAnchor.MIDDLE,
            )
        }

        // 5. Selection focus guide line for cartesian charts
        if (selectedTarget != null && !isPieLike) {
            val dashEffect = PathEffect.dashPathEffect(floatArrayOf(3f * sMin, 3f * sMin), 0f)
            if (spec.orientation == ChartOrientation.HORIZONTAL) {
                val fy = (selectedTarget.focusY * sy).toFloat()
                drawLine(
                    color = colors.mutedForeground,
                    start = Offset((layout.plotArea.x * sx).toFloat(), fy),
                    end = Offset(((layout.plotArea.x + layout.plotArea.width) * sx).toFloat(), fy),
                    strokeWidth = 1f * sMin,
                    pathEffect = dashEffect,
                )
            } else {
                val fx = (selectedTarget.focusX * sx).toFloat()
                drawLine(
                    color = colors.mutedForeground,
                    start = Offset(fx, (layout.plotArea.y * sy).toFloat()),
                    end = Offset(fx, ((layout.plotArea.y + layout.plotArea.height) * sy).toFloat()),
                    strokeWidth = 1f * sMin,
                    pathEffect = dashEffect,
                )
            }
        }

        // 6. Bars (vertical, horizontal, grouped, stacked)
        for (bar in layout.bars) {
            val fill = resolveSeriesColor(bar.color, bar.colorIndex, colors.palette, colors.foreground)
            val isSelected = selectedTarget != null && selectedTarget.pointIndex == bar.pointIndex
            val alpha = if (selectedTarget == null || isSelected) 0.94f else 0.45f
            val corner = (bar.rx * sMin).toFloat()
            drawRoundRect(
                color = fill.copy(alpha = alpha),
                topLeft = Offset((bar.x * sx).toFloat(), (bar.y * sy).toFloat()),
                size = Size((bar.width * sx).toFloat(), (bar.height * sy).toFloat()),
                cornerRadius = CornerRadius(corner, corner),
            )
            if (spec.showValues) {
                val labelCenterY = if (spec.orientation == ChartOrientation.HORIZONTAL) {
                    ((bar.y + bar.height / 2.0) * sy).toFloat()
                } else {
                    ((bar.valueLabelY - 4.0) * sy).toFloat()
                }
                drawAnchoredText(
                    textMeasurer = textMeasurer,
                    text = bar.formattedValue,
                    style = valueTextStyle,
                    x = (bar.valueLabelX * sx).toFloat(),
                    centerY = labelCenterY,
                    anchor = bar.valueLabelAnchor,
                )
            }
        }

        // 7. Lines & Areas
        for (line in layout.lines) {
            val strokeColor = resolveSeriesColor(line.color, line.colorIndex, colors.palette, colors.foreground)
            for (seg in line.segments) {
                if (seg.points.isEmpty()) continue
                if (seg.baselineY != null) {
                    val areaPath = Path().apply {
                        val first = seg.points.first()
                        val last = seg.points.last()
                        moveTo((first.x * sx).toFloat(), (first.y * sy).toFloat())
                        for (idx in 1 until seg.points.size) {
                            val pt = seg.points[idx]
                            lineTo((pt.x * sx).toFloat(), (pt.y * sy).toFloat())
                        }
                        lineTo((last.x * sx).toFloat(), (seg.baselineY * sy).toFloat())
                        lineTo((first.x * sx).toFloat(), (seg.baselineY * sy).toFloat())
                        close()
                    }
                    drawPath(path = areaPath, color = strokeColor.copy(alpha = 0.18f))
                }
                if (seg.points.size >= 2) {
                    val strokePath = Path().apply {
                        val first = seg.points.first()
                        moveTo((first.x * sx).toFloat(), (first.y * sy).toFloat())
                        for (idx in 1 until seg.points.size) {
                            val pt = seg.points[idx]
                            lineTo((pt.x * sx).toFloat(), (pt.y * sy).toFloat())
                        }
                    }
                    drawPath(
                        path = strokePath,
                        color = strokeColor,
                        style = Stroke(
                            width = 2.2f * sMin,
                            cap = StrokeCap.Round,
                            join = StrokeJoin.Round,
                        ),
                    )
                }
            }
            val showMarkers = line.points.size <= 48
            for (pt in line.points) {
                val isSelected = selectedTarget != null && selectedTarget.pointIndex == pt.pointIndex
                if (!showMarkers && !isSelected) continue
                val radius = (if (isSelected) 5f else 3f) * sMin
                val center = Offset((pt.x * sx).toFloat(), (pt.y * sy).toFloat())
                drawCircle(color = strokeColor, radius = radius, center = center)
                drawCircle(
                    color = colors.card,
                    radius = radius,
                    center = center,
                    style = Stroke(width = 1.5f * sMin),
                )
            }
        }

        // 8. Pie / Donut slices
        if (layout.slices.isNotEmpty()) {
            for (slice in layout.slices) {
                val fill = resolveSeriesColor(slice.color, slice.colorIndex, colors.palette, colors.foreground)
                val targetId = "slice-${slice.index}"
                val isSelected = selectedTarget?.id == targetId
                val alpha = if (selectedTarget == null || isSelected) 0.95f else 0.45f
                val path = buildSlicePath(slice, sx, sy, sMin)
                drawPath(path = path, color = fill.copy(alpha = alpha))
                drawPath(
                    path = path,
                    color = colors.card,
                    style = Stroke(width = (if (isSelected) 2.5f else 1.5f) * sMin),
                )
            }
            layout.donutCenter?.let { center ->
                val centerText = center.formattedTotal.ifEmpty {
                    formatChartValue(center.total, spec.unit)
                }
                drawAnchoredText(
                    textMeasurer = textMeasurer,
                    text = centerText,
                    style = donutCenterStyle,
                    x = (center.x * sx).toFloat(),
                    centerY = (center.y * sy).toFloat(),
                    anchor = ChartTextAnchor.MIDDLE,
                )
            }
        }

        // 9. Scatter points
        for (point in layout.scatterPoints) {
            val fill = resolveSeriesColor(point.color, point.colorIndex, colors.palette, colors.foreground)
            val targetId = "scatter-${point.seriesIndex}-${point.pointIndex}"
            val isSelected = selectedTarget?.id == targetId
            val alpha = if (selectedTarget == null || isSelected) 0.88f else 0.40f
            val radius = ((if (isSelected) point.r + 2.0 else point.r) * sMin).toFloat()
            val center = Offset((point.x * sx).toFloat(), (point.y * sy).toFloat())
            drawCircle(color = fill.copy(alpha = alpha), radius = radius, center = center)
            drawCircle(
                color = colors.card,
                radius = radius,
                center = center,
                style = Stroke(width = 1.5f * sMin),
            )
        }
    }
}

private fun buildSlicePath(
    slice: ChartSlicePrimitive,
    sx: Float,
    sy: Float,
    sMin: Float,
): Path {
    val cx = (slice.centerX * sx).toFloat()
    val cy = (slice.centerY * sy).toFloat()
    val outerR = (slice.outerRadius * sMin).toFloat()
    val innerR = (slice.innerRadius * sMin).toFloat()
    val outerRect = Rect(cx - outerR, cy - outerR, cx + outerR, cy + outerR)
    val innerRect = Rect(cx - innerR, cy - innerR, cx + innerR, cy + innerR)
    val startDeg = Math.toDegrees(slice.startAngle).toFloat()
    val sweepDeg = Math.toDegrees(slice.endAngle - slice.startAngle).toFloat()

    return Path().apply {
        if (sweepDeg >= 359.99f) {
            if (innerR <= 0.5f) {
                addOval(outerRect)
            } else {
                fillType = PathFillType.EvenOdd
                addOval(outerRect)
                addOval(innerRect)
            }
        } else if (innerR <= 0.5f) {
            moveTo(cx, cy)
            arcTo(rect = outerRect, startAngleDegrees = startDeg, sweepAngleDegrees = sweepDeg, forceMoveTo = false)
            close()
        } else {
            arcTo(rect = outerRect, startAngleDegrees = startDeg, sweepAngleDegrees = sweepDeg, forceMoveTo = true)
            arcTo(
                rect = innerRect,
                startAngleDegrees = startDeg + sweepDeg,
                sweepAngleDegrees = -sweepDeg,
                forceMoveTo = false,
            )
            close()
        }
    }
}

private fun DrawScope.drawAnchoredText(
    textMeasurer: TextMeasurer,
    text: String,
    style: TextStyle,
    x: Float,
    centerY: Float,
    anchor: ChartTextAnchor,
) {
    if (text.isEmpty()) return
    val measured = textMeasurer.measure(
        text = text,
        style = style,
        maxLines = 1,
        overflow = TextOverflow.Clip,
    )
    val w = measured.size.width.toFloat()
    val h = measured.size.height.toFloat()
    val rawLeft = when (anchor) {
        ChartTextAnchor.START -> x
        ChartTextAnchor.MIDDLE -> x - w / 2f
        ChartTextAnchor.END -> x - w
    }
    val maxLeft = (size.width - w).coerceAtLeast(0f)
    val maxTop = (size.height - h).coerceAtLeast(0f)
    val left = rawLeft.coerceIn(0f, maxLeft)
    val top = (centerY - h / 2f).coerceIn(0f, maxTop)
    drawText(
        textLayoutResult = measured,
        topLeft = Offset(left, top),
    )
}
