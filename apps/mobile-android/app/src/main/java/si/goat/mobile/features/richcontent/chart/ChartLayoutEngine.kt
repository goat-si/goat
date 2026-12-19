package si.goat.mobile.features.richcontent.chart

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round
import kotlin.math.roundToInt
import kotlin.math.sin

/**
 * Deterministic chart layout engine for pie, donut, horizontal bars, scatter, and vertical
 * cartesian charts ported 1:1 from `packages/shared/src/chartJson.ts` (`computeChartLayout`).
 */

fun computeChartLayout(
    spec: NormalizedChartSpec,
    rawWidth: Int,
    opts: ChartLayoutOptions = ChartLayoutOptions(),
): ChartLayoutModel = computeChartLayout(spec, rawWidth.toDouble(), opts)

fun computeChartLayout(
    spec: NormalizedChartSpec,
    rawWidth: Double,
    opts: ChartLayoutOptions = ChartLayoutOptions(),
): ChartLayoutModel {
    val width = max(240, min(1600, if (rawWidth.isFinite()) rawWidth.roundToInt() else 560))
    val defaultHeight = computeChartHeight(spec)
    val height = opts.height?.let { max(140, min(520, it)) } ?: defaultHeight
    val hidden = opts.hiddenSeries

    val isPieLike = spec.type == ChartJsonType.PIE || spec.type == ChartJsonType.DONUT
    val legend = if (isPieLike) {
        spec.labels.mapIndexed { idx, label ->
            ChartLegendEntry(
                index = idx,
                name = label,
                colorIndex = idx % CHART_COLOR_TOKENS.size,
            )
        }
    } else {
        spec.series.mapIndexed { idx, s ->
            ChartLegendEntry(
                index = idx,
                name = s.name,
                color = s.color,
                colorIndex = s.colorIndex,
            )
        }
    }

    val activeSeriesIndices = spec.series.indices.filter { idx -> hidden == null || idx !in hidden }

    if (isPieLike) {
        return computePieLayout(spec, width, height, legend, hidden)
    }

    if (
        (spec.type == ChartJsonType.BAR ||
            spec.type == ChartJsonType.GROUPED_BAR ||
            spec.type == ChartJsonType.STACKED_BAR) &&
        spec.orientation == ChartOrientation.HORIZONTAL
    ) {
        return computeHorizontalBarLayout(spec, width, height, legend, activeSeriesIndices)
    }

    if (spec.type == ChartJsonType.SCATTER) {
        return computeScatterLayout(spec, width, height, legend, activeSeriesIndices)
    }

    return computeVerticalCartesianLayout(spec, width, height, legend, activeSeriesIndices)
}

private fun arcPath(
    cx: Double,
    cy: Double,
    outerR: Double,
    innerR: Double,
    startAngle: Double,
    endAngle: Double,
): String {
    val sweep = endAngle - startAngle
    if (sweep >= PI * 2.0 - 1e-4) {
        val mid = startAngle + PI
        return listOf(
            arcPath(cx, cy, outerR, innerR, startAngle, mid),
            arcPath(cx, cy, outerR, innerR, mid, startAngle + PI * 2.0 - 1e-5),
        ).joinToString(" ")
    }
    val largeArc = if (sweep > PI) 1 else 0
    val x1 = formatCoord(cx + outerR * cos(startAngle))
    val y1 = formatCoord(cy + outerR * sin(startAngle))
    val x2 = formatCoord(cx + outerR * cos(endAngle))
    val y2 = formatCoord(cy + outerR * sin(endAngle))
    val rOut = formatCoord(outerR)

    if (innerR <= 0.5) {
        return "M${formatCoord(cx)} ${formatCoord(cy)} L$x1 $y1 A$rOut $rOut 0 $largeArc 1 $x2 $y2 Z"
    }
    val ix1 = formatCoord(cx + innerR * cos(endAngle))
    val iy1 = formatCoord(cy + innerR * sin(endAngle))
    val ix2 = formatCoord(cx + innerR * cos(startAngle))
    val iy2 = formatCoord(cy + innerR * sin(startAngle))
    val rIn = formatCoord(innerR)
    return "M$x1 $y1 A$rOut $rOut 0 $largeArc 1 $x2 $y2 L$ix1 $iy1 A$rIn $rIn 0 $largeArc 0 $ix2 $iy2 Z"
}

private fun computePieLayout(
    spec: NormalizedChartSpec,
    width: Int,
    height: Int,
    legend: List<ChartLegendEntry>,
    hidden: Set<Int>?,
): ChartLayoutModel {
    val firstSeries = spec.series.firstOrNull()
    val slices = mutableListOf<ChartSlicePrimitive>()
    val hitTargets = mutableListOf<ChartHitTarget>()
    val pad = 16.0
    val plotW = width - pad * 2.0
    val plotH = height - pad * 2.0
    val cx = round2(width / 2.0)
    val cy = round2(height / 2.0)
    val outerR = round2(max(32.0, min(plotW, plotH) * 0.44))
    val innerR = if (spec.type == ChartJsonType.DONUT) round2(outerR * 0.56) else 0.0

    data class VisibleSlice(val index: Int, val label: String, val value: Double)
    val visibleItems = mutableListOf<VisibleSlice>()
    if (firstSeries != null) {
        for (i in firstSeries.values.indices) {
            if (hidden != null && i in hidden) continue
            val value = firstSeries.values[i] ?: 0.0
            if (value > 0.0) {
                visibleItems.add(
                    VisibleSlice(
                        index = i,
                        label = spec.labels.getOrNull(i) ?: "#${i + 1}",
                        value = value,
                    ),
                )
            }
        }
    }

    val total = visibleItems.sumOf { it.value }
    var angle = -PI / 2.0
    for (item in visibleItems) {
        val frac = if (total > 0.0) item.value / total else 0.0
        val nextAngle = angle + frac * PI * 2.0
        val mid = (angle + nextAngle) / 2.0
        val labelR = if (innerR > 0.0) (innerR + outerR) / 2.0 else outerR * 0.62
        val centroidX = round2(cx + labelR * cos(mid))
        val centroidY = round2(cy + labelR * sin(mid))
        val formattedValue = formatChartValue(
            value = item.value,
            unit = spec.unit,
            prefix = firstSeries?.valuePrefix,
            suffix = firstSeries?.valueSuffix,
        )
        val pct = round(frac * 1000.0) / 10.0
        val pctText = if (pct == floor(pct)) pct.toLong().toString() else pct.toString()
        val colorIndex = item.index % CHART_COLOR_TOKENS.size
        slices.add(
            ChartSlicePrimitive(
                index = item.index,
                label = item.label,
                value = item.value,
                percentage = pct,
                formattedValue = formattedValue,
                path = arcPath(cx, cy, outerR, innerR, angle, nextAngle),
                colorIndex = colorIndex,
                centroidX = centroidX,
                centroidY = centroidY,
                startAngle = angle,
                endAngle = nextAngle,
                innerRadius = innerR,
                outerRadius = outerR,
                centerX = cx,
                centerY = cy,
            ),
        )
        hitTargets.add(
            ChartHitTarget(
                id = "slice-${item.index}",
                x = round2(centroidX - 22.0),
                y = round2(centroidY - 22.0),
                width = 44.0,
                height = 44.0,
                focusX = centroidX,
                focusY = centroidY,
                seriesIndex = 0,
                pointIndex = item.index,
                title = item.label,
                items = listOf(
                    ChartHitReadoutItem(
                        name = item.label,
                        value = "$formattedValue ($pctText%)",
                        colorIndex = colorIndex,
                    ),
                ),
            ),
        )
        angle = nextAngle
    }

    val donutCenter = if (spec.type == ChartJsonType.DONUT) {
        ChartDonutCenter(
            x = cx,
            y = cy,
            total = total,
            formattedTotal = formatChartValue(
                value = total,
                unit = spec.unit,
                prefix = firstSeries?.valuePrefix,
                suffix = firstSeries?.valueSuffix,
            ),
        )
    } else {
        null
    }

    return ChartLayoutModel(
        type = spec.type,
        orientation = ChartOrientation.VERTICAL,
        width = width,
        height = height,
        viewBox = "0 0 $width $height",
        plotArea = ChartPlotArea(x = pad, y = pad, width = plotW, height = plotH),
        xTicks = emptyList(),
        yTicks = emptyList(),
        gridLines = emptyList(),
        bars = emptyList(),
        lines = emptyList(),
        slices = slices,
        scatterPoints = emptyList(),
        legend = legend,
        hitTargets = hitTargets,
        donutCenter = donutCenter,
    )
}

private fun computeHorizontalBarLayout(
    spec: NormalizedChartSpec,
    width: Int,
    height: Int,
    legend: List<ChartLegendEntry>,
    activeSeriesIndices: List<Int>,
): ChartLayoutModel {
    val maxLabelLen = min(18, max(6, spec.labels.maxOfOrNull { it.length } ?: 6))
    val padLeft = min(140.0, max(64.0, maxLabelLen * 7.0 + 16.0))
    val padRight = if (spec.showValues) 52.0 else 20.0
    val padTop = 14.0
    val padBottom = 32.0
    val plotX = padLeft
    val plotY = padTop
    val plotW = max(80.0, width - padLeft - padRight)
    val plotH = max(60.0, height - padTop - padBottom)

    var minVal = 0.0
    var maxVal = 0.0
    if (spec.type == ChartJsonType.STACKED_BAR) {
        for (i in spec.labels.indices) {
            var posSum = 0.0
            var negSum = 0.0
            for (sIdx in activeSeriesIndices) {
                val v = spec.series[sIdx].values.getOrNull(i)
                if (v != null) {
                    if (v >= 0.0) posSum += v else negSum += v
                }
            }
            if (posSum > maxVal) maxVal = posSum
            if (negSum < minVal) minVal = negSum
        }
    } else {
        for (sIdx in activeSeriesIndices) {
            for (v in spec.series[sIdx].values) {
                if (v != null) {
                    if (v > maxVal) maxVal = v
                    if (v < minVal) minVal = v
                }
            }
        }
    }

    val scale = computeNiceTicks(minVal, maxVal, 5)
    val rawSpan = scale.max - scale.min
    val span = if (rawSpan == 0.0) 1.0 else rawSpan
    fun xOf(v: Double): Double = round2(plotX + ((v - scale.min) / span) * plotW)
    val zeroX = xOf(0.0)

    val xTicks = scale.values.map { v ->
        ChartTick(value = v, pos = xOf(v), label = formatChartValue(v, spec.unit))
    }
    val gridLines = xTicks.map { t ->
        ChartGridLine(x1 = t.pos, y1 = plotY, x2 = t.pos, y2 = round2(plotY + plotH))
    }

    val rows = max(1, spec.labels.size)
    val rowStep = plotH / rows
    val yTicks = spec.labels.mapIndexed { idx, lbl ->
        ChartTick(
            value = idx.toDouble(),
            pos = round2(plotY + rowStep * (idx + 0.5)),
            label = truncateAxisLabel(lbl, 18),
        )
    }

    val bars = mutableListOf<ChartBarPrimitive>()
    val hitTargets = mutableListOf<ChartHitTarget>()
    val activeCount = max(1, activeSeriesIndices.size)

    for (i in spec.labels.indices) {
        val rowTop = plotY + i * rowStep
        val groupPad = max(3.0, rowStep * 0.16)
        val groupH = max(6.0, rowStep - groupPad * 2.0)
        val items = mutableListOf<ChartHitReadoutItem>()
        var posAcc = 0.0
        var negAcc = 0.0

        for (aIdx in activeSeriesIndices.indices) {
            val sIdx = activeSeriesIndices[aIdx]
            val s = spec.series[sIdx]
            val value = s.values.getOrNull(i) ?: continue
            val formattedValue = formatChartValue(value, spec.unit, s.valuePrefix, s.valueSuffix)
            items.add(
                ChartHitReadoutItem(
                    name = s.name,
                    value = formattedValue,
                    color = s.color,
                    colorIndex = s.colorIndex,
                ),
            )

            val x0: Double
            val x1: Double
            val by: Double
            val bh: Double
            if (spec.type == ChartJsonType.STACKED_BAR) {
                val base = if (value >= 0.0) posAcc else negAcc
                val next = base + value
                if (value >= 0.0) posAcc = next else negAcc = next
                x0 = xOf(base)
                x1 = xOf(next)
                by = round2(rowTop + groupPad)
                bh = round2(groupH)
            } else {
                x0 = zeroX
                x1 = xOf(value)
                val barGap = if (activeCount > 1) 2.0 else 0.0
                bh = round2(max(4.0, (groupH - barGap * (activeCount - 1)) / activeCount))
                by = round2(rowTop + groupPad + aIdx * (bh + barGap))
            }

            val bx = round2(min(x0, x1))
            val bw = round2(max(1.5, abs(x1 - x0)))
            bars.add(
                ChartBarPrimitive(
                    x = bx,
                    y = by,
                    width = bw,
                    height = bh,
                    rx = min(3.0, bh / 2.0),
                    seriesIndex = sIdx,
                    pointIndex = i,
                    color = s.color,
                    colorIndex = s.colorIndex,
                    label = spec.labels.getOrNull(i) ?: "#${i + 1}",
                    seriesName = s.name,
                    value = value,
                    formattedValue = formattedValue,
                    valueLabelX = round2(if (value >= 0.0) bx + bw + 5.0 else bx - 5.0),
                    valueLabelY = round2(by + bh / 2.0 + 4.0),
                    valueLabelAnchor = if (value >= 0.0) ChartTextAnchor.START else ChartTextAnchor.END,
                ),
            )
        }

        if (items.isNotEmpty()) {
            hitTargets.add(
                ChartHitTarget(
                    id = "row-$i",
                    x = plotX,
                    y = round2(rowTop),
                    width = plotW,
                    height = round2(rowStep),
                    focusX = round2(plotX + plotW / 2.0),
                    focusY = round2(rowTop + rowStep / 2.0),
                    seriesIndex = activeSeriesIndices.firstOrNull() ?: 0,
                    pointIndex = i,
                    title = spec.labels.getOrNull(i) ?: "#${i + 1}",
                    items = items,
                ),
            )
        }
    }

    return ChartLayoutModel(
        type = spec.type,
        orientation = ChartOrientation.HORIZONTAL,
        width = width,
        height = height,
        viewBox = "0 0 $width $height",
        plotArea = ChartPlotArea(x = plotX, y = plotY, width = plotW, height = plotH),
        xTicks = xTicks,
        yTicks = yTicks,
        gridLines = gridLines,
        bars = bars,
        lines = emptyList(),
        slices = emptyList(),
        scatterPoints = emptyList(),
        legend = legend,
        hitTargets = hitTargets,
    )
}

private fun computeScatterLayout(
    spec: NormalizedChartSpec,
    width: Int,
    height: Int,
    legend: List<ChartLegendEntry>,
    activeSeriesIndices: List<Int>,
): ChartLayoutModel {
    val padTop = 18.0
    val padRight = 18.0
    val padBottom = if (spec.xLabel != null) 44.0 else 32.0

    var xMin = Double.POSITIVE_INFINITY
    var xMax = Double.NEGATIVE_INFINITY
    var yMin = Double.POSITIVE_INFINITY
    var yMax = Double.NEGATIVE_INFINITY
    for (sIdx in activeSeriesIndices) {
        for (pt in spec.series[sIdx].points.orEmpty()) {
            if (pt.x < xMin) xMin = pt.x
            if (pt.x > xMax) xMax = pt.x
            if (pt.y < yMin) yMin = pt.y
            if (pt.y > yMax) yMax = pt.y
        }
    }
    if (!xMin.isFinite()) {
        xMin = 0.0
        xMax = 1.0
        yMin = 0.0
        yMax = 1.0
    }
    val xScale = computeNiceTicks(xMin, xMax, 5)
    val yScale = computeNiceTicks(yMin, yMax, 5)
    val yTickLabels = yScale.values.map { v -> formatChartValue(v, spec.unit) }
    val maxYLabelLen = yTickLabels.maxOfOrNull { it.length } ?: 1
    val padLeft = min(86.0, max(44.0, maxYLabelLen * 7.0 + 14.0))
    val plotX = padLeft
    val plotY = padTop
    val plotW = max(80.0, width - padLeft - padRight)
    val plotH = max(60.0, height - padTop - padBottom)

    val xSpan = (xScale.max - xScale.min).let { if (it == 0.0) 1.0 else it }
    val ySpan = (yScale.max - yScale.min).let { if (it == 0.0) 1.0 else it }
    fun xOf(v: Double): Double = round2(plotX + ((v - xScale.min) / xSpan) * plotW)
    fun yOf(v: Double): Double = round2(plotY + plotH - ((v - yScale.min) / ySpan) * plotH)

    val xTicks = xScale.values.map { v -> ChartTick(value = v, pos = xOf(v), label = formatChartValue(v)) }
    val yTicks = yScale.values.mapIndexed { idx, v ->
        ChartTick(value = v, pos = yOf(v), label = yTickLabels.getOrNull(idx) ?: v.toString())
    }
    val gridLines = yTicks.map { t ->
        ChartGridLine(x1 = plotX, y1 = t.pos, x2 = round2(plotX + plotW), y2 = t.pos)
    } + xTicks.map { t ->
        ChartGridLine(x1 = t.pos, y1 = plotY, x2 = t.pos, y2 = round2(plotY + plotH))
    }

    val scatterPoints = mutableListOf<ChartScatterPointPrimitive>()
    val hitTargets = mutableListOf<ChartHitTarget>()

    for (sIdx in activeSeriesIndices) {
        val s = spec.series[sIdx]
        val pts = s.points.orEmpty()
        for (pIdx in pts.indices) {
            val pt = pts[pIdx]
            val px = xOf(pt.x)
            val py = yOf(pt.y)
            val formattedX = formatChartValue(pt.x)
            val formattedY = formatChartValue(pt.y, spec.unit, s.valuePrefix, s.valueSuffix)
            val ptTitle = pt.label ?: "${s.name} #${pIdx + 1}"
            scatterPoints.add(
                ChartScatterPointPrimitive(
                    x = px,
                    y = py,
                    r = 4.5,
                    seriesIndex = sIdx,
                    pointIndex = pIdx,
                    seriesName = s.name,
                    label = ptTitle,
                    xVal = pt.x,
                    yVal = pt.y,
                    formattedX = formattedX,
                    formattedY = formattedY,
                    color = s.color,
                    colorIndex = s.colorIndex,
                ),
            )
            hitTargets.add(
                ChartHitTarget(
                    id = "scatter-$sIdx-$pIdx",
                    x = round2(px - 14.0),
                    y = round2(py - 14.0),
                    width = 28.0,
                    height = 28.0,
                    focusX = px,
                    focusY = py,
                    seriesIndex = sIdx,
                    pointIndex = pIdx,
                    title = ptTitle,
                    items = listOf(
                        ChartHitReadoutItem(
                            name = s.name,
                            value = "($formattedX, $formattedY)",
                            color = s.color,
                            colorIndex = s.colorIndex,
                        ),
                    ),
                ),
            )
        }
    }

    return ChartLayoutModel(
        type = spec.type,
        orientation = ChartOrientation.VERTICAL,
        width = width,
        height = height,
        viewBox = "0 0 $width $height",
        plotArea = ChartPlotArea(x = plotX, y = plotY, width = plotW, height = plotH),
        xTicks = xTicks,
        yTicks = yTicks,
        gridLines = gridLines,
        bars = emptyList(),
        lines = emptyList(),
        slices = emptyList(),
        scatterPoints = scatterPoints,
        legend = legend,
        hitTargets = hitTargets,
    )
}
