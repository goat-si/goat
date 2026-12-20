package si.goat.mobile.features.richcontent.chart

import java.math.BigDecimal
import java.math.MathContext
import java.math.RoundingMode
import java.text.NumberFormat
import java.util.Locale
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan2
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.hypot
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.round

/**
 * Value formatting, 1-2-5 nice scale ticks, height heuristic, and touch hit-target lookup
 * ported from `packages/shared/src/chartJson.ts` and `NativeChartCard.tsx`.
 */

private val SUFFIX_UNITS = setOf("%", "°", "°C", "°F")
private val PREFIX_UNITS = setOf("$", "€", "£", "¥", "₩")

private fun formatTrimmedFixed(value: Double, decimals: Int): String {
    val bd = BigDecimal.valueOf(value)
        .setScale(decimals, RoundingMode.HALF_UP)
        .stripTrailingZeros()
    val plain = bd.toPlainString()
    return if (plain == "-0") "0" else plain
}

private fun formatFixed(value: Double, decimals: Int): String {
    val bd = BigDecimal.valueOf(value).setScale(decimals, RoundingMode.HALF_UP)
    val plain = bd.toPlainString()
    return if (plain == "-0.0") "0.0" else plain
}

private fun formatIntegerEnUs(value: Double): String {
    val clean = if (value == 0.0) 0.0 else value
    val nf = NumberFormat.getIntegerInstance(Locale.US)
    nf.isGroupingUsed = true
    return if (clean >= Long.MIN_VALUE.toDouble() && clean <= Long.MAX_VALUE.toDouble()) {
        nf.format(clean.toLong())
    } else {
        nf.format(clean)
    }
}

fun formatChartValue(
    value: Double,
    unit: String? = null,
    prefix: String? = null,
    suffix: String? = null,
): String {
    if (!value.isFinite()) return "\u2014"
    val absVal = abs(value)
    val numStr = when {
        absVal >= 1_000_000_000.0 -> "${formatTrimmedFixed(value / 1_000_000_000.0, 2)}B"
        absVal >= 1_000_000.0 -> "${formatTrimmedFixed(value / 1_000_000.0, 2)}M"
        absVal >= 10_000.0 -> "${formatTrimmedFixed(value / 1_000.0, 1)}K"
        value == floor(value) -> formatIntegerEnUs(value)
        absVal >= 100.0 -> formatFixed(value, 1)
        absVal >= 1.0 -> formatTrimmedFixed(value, 2)
        else -> formatTrimmedFixed(value, 3)
    }

    val p = prefix ?: ""
    val s = suffix ?: ""
    if (p.isNotEmpty() || s.isNotEmpty()) {
        return "$p$numStr$s"
    }
    if (unit.isNullOrEmpty()) return numStr
    if (unit in SUFFIX_UNITS) {
        return "$numStr$unit"
    }
    if (unit in PREFIX_UNITS) {
        return if (value < 0.0) "-$unit${numStr.removePrefix("-")}" else "$unit$numStr"
    }
    return "$numStr $unit"
}

/**
 * Generates nice 1-2-5 scale ticks spanning `[minVal, maxVal]` with non-finite/overflow guards.
 */
fun computeNiceTicks(
    minVal: Double,
    maxVal: Double,
    targetCount: Int = 5,
): NiceTicksResult {
    var lo = if (minVal.isFinite()) minVal else 0.0
    var hi = if (maxVal.isFinite()) maxVal else 1.0
    if (lo > hi) {
        val tmp = lo
        lo = hi
        hi = tmp
    }
    if (lo == hi) {
        when {
            lo == 0.0 -> hi = 1.0
            lo > 0.0 -> {
                lo = 0.0
                val expanded = hi * 1.2
                hi = if (expanded.isFinite()) expanded else hi
            }
            else -> {
                hi = 0.0
                val expanded = lo * 1.2
                lo = if (expanded.isFinite()) expanded else lo
            }
        }
    }
    val range = hi - lo
    if (!range.isFinite() || range <= 0.0) {
        return NiceTicksResult(min = 0.0, max = 1.0, step = 1.0, values = listOf(0.0, 1.0))
    }
    val rawStep = range / max(2, targetCount - 1)
    if (!rawStep.isFinite() || rawStep <= 0.0) {
        return NiceTicksResult(min = lo, max = hi, step = range, values = listOf(lo, hi))
    }
    val exp = floor(log10(rawStep))
    val mag = 10.0.pow(exp)
    if (!mag.isFinite() || mag <= 0.0) {
        return NiceTicksResult(min = lo, max = hi, step = range, values = listOf(lo, hi))
    }
    val frac = rawStep / mag
    val niceFrac = when {
        frac <= 1.0 -> 1.0
        frac <= 2.0 -> 2.0
        frac <= 5.0 -> 5.0
        else -> 10.0
    }
    val step = niceFrac * mag
    if (!step.isFinite() || step <= 0.0) {
        return NiceTicksResult(min = lo, max = hi, step = range, values = listOf(lo, hi))
    }
    val niceMin = floor(lo / step) * step
    val niceMax = ceil(hi / step) * step
    val span = niceMax - niceMin
    if (!niceMin.isFinite() || !niceMax.isFinite() || !span.isFinite() || span <= 0.0) {
        return NiceTicksResult(min = lo, max = hi, step = range, values = listOf(lo, hi))
    }

    val rawCount = round(span / step)
    val count = if (!rawCount.isFinite() || rawCount < 1.0 || rawCount > 11.0) {
        min(12, max(2, rawCount.coerceIn(1.0, 11.0).toInt() + 1))
    } else {
        min(12, max(2, rawCount.toInt() + 1))
    }

    val values = ArrayList<Double>(count)
    for (i in 0 until count) {
        val v = niceMin + i * step
        val clean = if (abs(v) < step * 1e-9) 0.0 else roundPrecision10(v)
        values.add(clean)
    }
    return NiceTicksResult(
        min = values.firstOrNull() ?: niceMin,
        max = values.lastOrNull() ?: niceMax,
        step = step,
        values = values,
    )
}

private fun roundPrecision10(v: Double): Double {
    if (!v.isFinite() || v == 0.0) return 0.0
    return BigDecimal(v, MathContext(10, RoundingMode.HALF_UP)).toDouble()
}

internal fun round2(n: Double): Double = round(n * 100.0) / 100.0

internal fun formatCoord(n: Double): String {
    val r = round2(n)
    return if (r == floor(r)) r.toLong().toString() else r.toString()
}

internal fun truncateAxisLabel(label: String, maxChars: Int): String =
    if (label.length > maxChars) "${label.substring(0, max(1, maxChars - 1))}\u2026" else label

fun computeChartHeight(spec: NormalizedChartSpec): Int {
    if (
        (spec.type == ChartJsonType.BAR ||
            spec.type == ChartJsonType.GROUPED_BAR ||
            spec.type == ChartJsonType.STACKED_BAR) &&
        spec.orientation == ChartOrientation.HORIZONTAL
    ) {
        val rows = max(1, spec.labels.size)
        val perRow = if (spec.type == ChartJsonType.GROUPED_BAR) {
            max(30, spec.series.size * 14 + 12)
        } else {
            34
        }
        return min(420, max(200, 48 + rows * perRow))
    }
    if (spec.title != null && spec.showLegend) return 260
    return 240
}

/**
 * Resolves a tap coordinate `(x, y)` in chart layout space to the matching [ChartHitTarget],
 * honoring the RN `MIN_TOUCH_HIT_SIZE` (>= 44) touch target floor for cartesian/scatter charts
 * and radial slice geometry for pie/donut charts.
 */
fun findHitTargetAt(
    layout: ChartLayoutModel,
    x: Double,
    y: Double,
    minTouchHitSize: Double = MIN_TOUCH_HIT_SIZE,
): ChartHitTarget? {
    if (layout.hitTargets.isEmpty()) return null

    if (layout.slices.isNotEmpty()) {
        val first = layout.slices.first()
        val cx = first.centerX
        val cy = first.centerY
        val dx = x - cx
        val dy = y - cy
        val dist = hypot(dx, dy)
        val slop = 6.0
        val minR = max(0.0, first.innerRadius - slop)
        val maxR = first.outerRadius + slop
        if (dist < minR || dist > maxR) return null
        val startRef = -PI / 2.0
        var relAngle = atan2(dy, dx) - startRef
        while (relAngle < 0.0) relAngle += PI * 2.0
        while (relAngle >= PI * 2.0) relAngle -= PI * 2.0
        val slice = layout.slices.firstOrNull { s ->
            val sStart = s.startAngle - startRef
            val sEnd = s.endAngle - startRef
            relAngle >= sStart && relAngle <= sEnd
        } ?: layout.slices.lastOrNull()
        return slice?.let { s -> layout.hitTargets.firstOrNull { it.id == "slice-${s.index}" } }
    }

    var bestTarget: ChartHitTarget? = null
    var bestDistSq = Double.POSITIVE_INFINITY
    for (target in layout.hitTargets) {
        val hitW = max(minTouchHitSize, target.width)
        val hitH = max(minTouchHitSize, target.height)
        val hitX = max(0.0, min(layout.width - hitW, target.x - (hitW - target.width) / 2.0))
        val hitY = max(0.0, min(layout.height - hitH, target.y - (hitH - target.height) / 2.0))
        if (x >= hitX && x <= hitX + hitW && y >= hitY && y <= hitY + hitH) {
            val dx = x - target.focusX
            val dy = y - target.focusY
            val distSq = dx * dx + dy * dy
            if (distSq < bestDistSq) {
                bestDistSq = distSq
                bestTarget = target
            }
        }
    }
    return bestTarget
}
