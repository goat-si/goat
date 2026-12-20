package si.goat.mobile.features.richcontent.chart

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/**
 * Vertical cartesian layout (vertical bar, grouped-bar, stacked-bar, line, area)
 * ported 1:1 from `packages/shared/src/chartJson.ts` (`computeChartLayout`).
 */
internal fun computeVerticalCartesianLayout(
    spec: NormalizedChartSpec,
    width: Int,
    height: Int,
    legend: List<ChartLegendEntry>,
    activeSeriesIndices: List<Int>,
): ChartLayoutModel {
    val padTop = 18.0
    val padRight = 18.0
    val padBottom = if (spec.xLabel != null) 44.0 else 32.0

    val isBarLike =
        spec.type == ChartJsonType.BAR ||
            spec.type == ChartJsonType.GROUPED_BAR ||
            spec.type == ChartJsonType.STACKED_BAR
    val includeZero = isBarLike || spec.type == ChartJsonType.AREA

    var minVal = if (includeZero) 0.0 else Double.POSITIVE_INFINITY
    var maxVal = if (includeZero) 0.0 else Double.NEGATIVE_INFINITY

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
    if (!minVal.isFinite() || !maxVal.isFinite()) {
        minVal = 0.0
        maxVal = 1.0
    }

    val yScale = computeNiceTicks(minVal, maxVal, 5)
    val yTickLabels = yScale.values.map { v -> formatChartValue(v, spec.unit) }
    val maxYLabelLen = yTickLabels.maxOfOrNull { it.length } ?: 1
    val padLeft = min(88.0, max(44.0, maxYLabelLen * 7.0 + 14.0))
    val plotX = padLeft
    val plotY = padTop
    val plotW = max(80.0, width - padLeft - padRight)
    val plotH = max(60.0, height - padTop - padBottom)

    val ySpan = (yScale.max - yScale.min).let { if (it == 0.0) 1.0 else it }
    fun yOf(v: Double): Double = round2(plotY + plotH - ((v - yScale.min) / ySpan) * plotH)
    val zeroY = yOf(max(yScale.min, min(yScale.max, 0.0)))

    val yTicks = yScale.values.mapIndexed { idx, v ->
        ChartTick(value = v, pos = yOf(v), label = yTickLabels.getOrNull(idx) ?: v.toString())
    }
    val gridLines = yTicks.map { t ->
        ChartGridLine(x1 = plotX, y1 = t.pos, x2 = round2(plotX + plotW), y2 = t.pos)
    }

    val count = max(1, spec.labels.size)
    val maxXLabels = max(2, floor(plotW / 64.0).toInt())
    val labelStride = max(1, ceil(count.toDouble() / maxXLabels).toInt())
    val slotW = plotW / count
    fun xCenterOf(i: Int): Double =
        if (isBarLike || count == 1) {
            round2(plotX + slotW * (i + 0.5))
        } else {
            round2(plotX + (i.toDouble() / (count - 1)) * plotW)
        }

    val xTicks = mutableListOf<ChartTick>()
    for (i in 0 until count) {
        if (i % labelStride == 0 || i == count - 1) {
            xTicks.add(
                ChartTick(
                    value = i.toDouble(),
                    pos = xCenterOf(i),
                    label = truncateAxisLabel(spec.labels.getOrNull(i) ?: "#${i + 1}", 14),
                ),
            )
        }
    }

    val bars = mutableListOf<ChartBarPrimitive>()
    val lines = mutableListOf<ChartLinePrimitive>()
    val hitTargets = mutableListOf<ChartHitTarget>()

    if (isBarLike) {
        val activeCount = max(1, activeSeriesIndices.size)
        for (i in 0 until count) {
            val slotLeft = plotX + i * slotW
            val groupPad = max(3.0, slotW * 0.16)
            val groupW = max(6.0, slotW - groupPad * 2.0)
            val items = mutableListOf<ChartHitReadoutItem>()
            var posAcc = 0.0
            var negAcc = 0.0
            var topY = zeroY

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

                val bx: Double
                val bw: Double
                val y0: Double
                val y1: Double
                if (spec.type == ChartJsonType.STACKED_BAR) {
                    val base = if (value >= 0.0) posAcc else negAcc
                    val next = base + value
                    if (value >= 0.0) posAcc = next else negAcc = next
                    y0 = yOf(base)
                    y1 = yOf(next)
                    bx = round2(slotLeft + groupPad)
                    bw = round2(groupW)
                } else {
                    val barGap = if (activeCount > 1) 2.0 else 0.0
                    bw = round2(max(3.0, (groupW - barGap * (activeCount - 1)) / activeCount))
                    bx = round2(slotLeft + groupPad + aIdx * (bw + barGap))
                    y0 = zeroY
                    y1 = yOf(value)
                }

                val by = round2(min(y0, y1))
                val bh = round2(max(1.5, abs(y1 - y0)))
                if (by < topY) topY = by

                bars.add(
                    ChartBarPrimitive(
                        x = bx,
                        y = by,
                        width = bw,
                        height = bh,
                        rx = min(3.0, bw / 2.0),
                        seriesIndex = sIdx,
                        pointIndex = i,
                        color = s.color,
                        colorIndex = s.colorIndex,
                        label = spec.labels.getOrNull(i) ?: "#${i + 1}",
                        seriesName = s.name,
                        value = value,
                        formattedValue = formattedValue,
                        valueLabelX = round2(bx + bw / 2.0),
                        valueLabelY = round2(
                            if (value >= 0.0) {
                                max(plotY + 10.0, by - 4.0)
                            } else {
                                min(plotY + plotH - 2.0, by + bh + 11.0)
                            },
                        ),
                        valueLabelAnchor = ChartTextAnchor.MIDDLE,
                    ),
                )
            }

            if (items.isNotEmpty()) {
                hitTargets.add(
                    ChartHitTarget(
                        id = "col-$i",
                        x = round2(slotLeft),
                        y = plotY,
                        width = round2(slotW),
                        height = plotH,
                        focusX = xCenterOf(i),
                        focusY = topY,
                        seriesIndex = activeSeriesIndices.firstOrNull() ?: 0,
                        pointIndex = i,
                        title = spec.labels.getOrNull(i) ?: "#${i + 1}",
                        items = items,
                    ),
                )
            }
        }
    } else {
        for (sIdx in activeSeriesIndices) {
            val s = spec.series[sIdx]
            val pts = mutableListOf<ChartLinePointPrimitive>()
            val strokeSegments = mutableListOf<String>()
            val areaSegments = mutableListOf<String>()
            val canvasSegments = mutableListOf<ChartLineSegment>()
            var segPoints = mutableListOf<ChartCanvasPoint>()

            fun flushSegment() {
                if (segPoints.isEmpty()) return
                val cmd = segPoints.mapIndexed { idx, p ->
                    "${if (idx == 0) "M" else "L"}${formatCoord(p.x)} ${formatCoord(p.y)}"
                }.joinToString(" ")
                strokeSegments.add(cmd)
                if (spec.type == ChartJsonType.AREA) {
                    val first = segPoints.first()
                    val last = segPoints.last()
                    areaSegments.add(
                        "$cmd L${formatCoord(last.x)} ${formatCoord(zeroY)} L${formatCoord(first.x)} ${formatCoord(zeroY)} Z",
                    )
                    canvasSegments.add(ChartLineSegment(points = segPoints.toList(), baselineY = zeroY))
                } else {
                    canvasSegments.add(ChartLineSegment(points = segPoints.toList(), baselineY = null))
                }
                segPoints = mutableListOf()
            }

            for (i in 0 until count) {
                val value = s.values.getOrNull(i)
                if (value == null) {
                    flushSegment()
                    continue
                }
                val px = xCenterOf(i)
                val py = yOf(value)
                segPoints.add(ChartCanvasPoint(x = px, y = py))
                pts.add(
                    ChartLinePointPrimitive(
                        x = px,
                        y = py,
                        pointIndex = i,
                        label = spec.labels.getOrNull(i) ?: "#${i + 1}",
                        value = value,
                        formattedValue = formatChartValue(value, spec.unit, s.valuePrefix, s.valueSuffix),
                    ),
                )
            }
            flushSegment()

            lines.add(
                ChartLinePrimitive(
                    seriesIndex = sIdx,
                    seriesName = s.name,
                    color = s.color,
                    colorIndex = s.colorIndex,
                    strokePath = strokeSegments.joinToString(" "),
                    areaPath = if (spec.type == ChartJsonType.AREA && areaSegments.isNotEmpty()) {
                        areaSegments.joinToString(" ")
                    } else {
                        null
                    },
                    points = pts,
                    segments = canvasSegments,
                ),
            )
        }

        val colW = if (count == 1) plotW else plotW / count
        for (i in 0 until count) {
            val items = mutableListOf<ChartHitReadoutItem>()
            var focusY = plotY + plotH / 2.0
            var hasFocus = false
            for (sIdx in activeSeriesIndices) {
                val s = spec.series[sIdx]
                val value = s.values.getOrNull(i) ?: continue
                if (!hasFocus) {
                    focusY = yOf(value)
                    hasFocus = true
                }
                items.add(
                    ChartHitReadoutItem(
                        name = s.name,
                        value = formatChartValue(value, spec.unit, s.valuePrefix, s.valueSuffix),
                        color = s.color,
                        colorIndex = s.colorIndex,
                    ),
                )
            }
            if (items.isNotEmpty()) {
                val cx = xCenterOf(i)
                hitTargets.add(
                    ChartHitTarget(
                        id = "pt-$i",
                        x = round2(max(plotX, cx - colW / 2.0)),
                        y = plotY,
                        width = round2(colW),
                        height = plotH,
                        focusX = cx,
                        focusY = focusY,
                        seriesIndex = activeSeriesIndices.firstOrNull() ?: 0,
                        pointIndex = i,
                        title = spec.labels.getOrNull(i) ?: "#${i + 1}",
                        items = items,
                    ),
                )
            }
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
        bars = bars,
        lines = lines,
        slices = emptyList(),
        scatterPoints = emptyList(),
        legend = legend,
        hitTargets = hitTargets,
    )
}
