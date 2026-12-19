package si.goat.mobile.features.usage

import java.time.Instant
import java.time.LocalDate
import java.time.YearMonth
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.temporal.ChronoUnit
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow
import kotlin.math.roundToInt
import si.goat.mobile.core.UsageDayBucket
import si.goat.mobile.core.UsageHourlyBucket
import si.goat.mobile.core.UsageLimitWindow
import si.goat.mobile.core.UsageMetric
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.core.UsageProviderSlice
import si.goat.mobile.core.UsageRange
import si.goat.mobile.core.UsageResolution
import si.goat.mobile.core.UsageWindowRequest

/** "All" asks for full history; no agent ledger predates this day. */
const val ALL_TIME_SINCE_DAY = "2000-01-01"

/** Minimum columns kept when trimming leading idle days on `All` so short histories still read as a month. */
const val ALL_MIN_COLUMNS = 30

/** Upper bound on columns drawn on a phone-width chart; longer spans fold contiguous days backward from newest. */
const val MAX_CHART_COLUMNS = 120

private const val MINUTE_MS = 60_000L
private const val HOUR_SECONDS = 3_600L
private const val HEATMAP_SHORT_MAX_WEEKS = 10
private const val HEATMAP_SHORT_CELL_DP = 22
private const val HEATMAP_SHORT_GAP_DP = 4
private const val HEATMAP_LONG_CELL_DP = 11
private const val HEATMAP_LONG_GAP_DP = 3
private const val HEATMAP_MONTH_MIN_WEEK_SPACING = 3

private val SHORT_MONTH_LABELS = arrayOf(
    "Jan", "Feb", "Mar", "Apr", "May", "Jun",
    "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
)

/**
 * Builds the host query window for [range] at [nowEpochMs] in [zoneId].
 *
 * Uses calendar arithmetic (`LocalDate.minusDays`) rather than fixed millisecond offsets so
 * 23-hour and 25-hour DST days never shift the boundary date.
 */
fun usageRangeWindow(
    range: UsageRange,
    nowEpochMs: Long,
    zoneId: ZoneId,
): UsageWindowRequest {
    val nowInstant = Instant.ofEpochMilli(nowEpochMs)
    val today = nowInstant.atZone(zoneId).toLocalDate()
    val untilDay = today.format(DateTimeFormatter.ISO_LOCAL_DATE)
    val tzId = zoneId.id
    return when (range) {
        UsageRange.DAY_1 -> {
            val midnightInstant = today.atStartOfDay(zoneId).toInstant()
            val flooredNowMs = Math.floorDiv(nowEpochMs, MINUTE_MS) * MINUTE_MS
            val minUntilMs = midnightInstant.toEpochMilli() + MINUTE_MS
            val untilInstant = Instant.ofEpochMilli(maxOf(flooredNowMs, minUntilMs))
            UsageWindowRequest(
                sinceDay = untilDay,
                untilDay = untilDay,
                timeZone = tzId,
                resolution = UsageResolution.HOUR,
                sinceTimeIso = midnightInstant.toString(),
                untilTimeIso = untilInstant.toString(),
            )
        }
        UsageRange.DAYS_7 -> UsageWindowRequest(
            sinceDay = today.minusDays(6L).format(DateTimeFormatter.ISO_LOCAL_DATE),
            untilDay = untilDay,
            timeZone = tzId,
            resolution = UsageResolution.DAY,
        )
        UsageRange.DAYS_30 -> UsageWindowRequest(
            sinceDay = today.minusDays(29L).format(DateTimeFormatter.ISO_LOCAL_DATE),
            untilDay = untilDay,
            timeZone = tzId,
            resolution = UsageResolution.DAY,
        )
        UsageRange.ALL -> UsageWindowRequest(
            sinceDay = ALL_TIME_SINCE_DAY,
            untilDay = untilDay,
            timeZone = tzId,
            resolution = UsageResolution.DAY,
        )
    }
}

/**
 * Enumerates UTC ISO hour instants starting at [sinceTimeIso] stepping by `+3600s` absolute
 * [Instant] while strictly before [untilTimeIso] (DST-safe: yields 23 hours on spring-forward
 * and 25 hours on fall-back). Always emits at least `[sinceTimeIso]` when `until <= since`
 * or right at local midnight.
 */
fun enumerateHourStarts(sinceTimeIso: String, untilTimeIso: String): List<String> {
    val since = runCatching { Instant.parse(sinceTimeIso) }.getOrNull() ?: return emptyList()
    val until = runCatching { Instant.parse(untilTimeIso) }.getOrNull() ?: return emptyList()
    if (!until.isAfter(since)) return listOf(since.toString())
    val starts = mutableListOf<String>()
    var cursor = since
    while (cursor.isBefore(until)) {
        starts += cursor.toString()
        cursor = cursor.plusSeconds(HOUR_SECONDS)
    }
    return starts
}

/** Enumerates inclusive calendar dates `YYYY-MM-DD` from [sinceDay] through [untilDay]. */
fun enumerateDays(sinceDay: String, untilDay: String): List<String> {
    val start = runCatching { LocalDate.parse(sinceDay) }.getOrNull() ?: return emptyList()
    val end = runCatching { LocalDate.parse(untilDay) }.getOrNull() ?: return emptyList()
    if (end.isBefore(start)) return emptyList()
    val days = mutableListOf<String>()
    var cursor = start
    while (!cursor.isAfter(end)) {
        days += cursor.format(DateTimeFormatter.ISO_LOCAL_DATE)
        cursor = cursor.plusDays(1L)
    }
    return days
}

/**
 * True when hourly buckets can truthfully represent the day's chart (either hourly buckets carry
 * positive usage or daily buckets have no positive usage). False when daily buckets have positive
 * usage while hourly buckets are empty, so the chart falls back cleanly to daily bars.
 */
fun hourlyCoversDays(
    hourly: List<UsageHourlyBucket>,
    daily: List<UsageDayBucket>,
): Boolean {
    val hasHourlyData = hourly.any { it.totalTokens > 0L || it.costUsd > 0.0 }
    if (hasHourlyData) return true
    val hasDailyData = daily.any { it.totalTokens > 0L || it.costUsd > 0.0 }
    return !hasDailyData
}

data class UsageChartColumn(
    val key: String,
    val label: String,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int = 0,
    val byProvider: List<UsageProviderSlice> = emptyList(),
) {
    fun valueFor(metric: UsageMetric): Double = when (metric) {
        UsageMetric.TOKENS -> totalTokens.toDouble()
        UsageMetric.COST -> costUsd
    }
}

/**
 * Drops leading zero-activity columns on `All` while keeping at least the trailing [minColumns]
 * columns so a short or empty history never collapses to a single bar or stretches across decades.
 */
fun trimLeadingIdleDays(
    columns: List<UsageChartColumn>,
    minColumns: Int = ALL_MIN_COLUMNS,
): List<UsageChartColumn> {
    if (columns.isEmpty()) return emptyList()
    val safeMin = minColumns.coerceAtLeast(1)
    val firstActive = columns.indexOfFirst { it.totalTokens > 0L || it.costUsd > 0.0 }
    val latestStart = (columns.size - safeMin).coerceAtLeast(0)
    val startIndex = if (firstActive < 0) latestStart else minOf(firstActive, latestStart)
    return columns.drop(startIndex)
}

/**
 * Folds long column series into at most [maxColumns] contiguous buckets, grouping backward from
 * the newest end so the newest bucket is always full while the oldest absorbs any remainder.
 */
fun groupChartColumns(
    columns: List<UsageChartColumn>,
    maxColumns: Int = MAX_CHART_COLUMNS,
): List<UsageChartColumn> {
    if (maxColumns <= 0 || columns.size <= maxColumns) return columns
    val groupSize = ceil(columns.size.toDouble() / maxColumns.toDouble()).toInt().coerceAtLeast(1)
    val chunks = mutableListOf<List<UsageChartColumn>>()
    var end = columns.size
    while (end > 0) {
        val start = (end - groupSize).coerceAtLeast(0)
        chunks += columns.subList(start, end)
        end = start
    }
    chunks.reverse()
    return chunks.map { slice ->
        if (slice.size == 1) {
            slice.first()
        } else {
            val first = slice.first()
            val last = slice.last()
            UsageChartColumn(
                key = "${first.key}..${last.key}",
                label = "${first.label} – ${last.label}",
                totalTokens = slice.sumOf { it.totalTokens },
                costUsd = slice.sumOf { it.costUsd },
                sessions = slice.sumOf { it.sessions },
                byProvider = mergeProviderSlices(slice.flatMap { it.byProvider }),
            )
        }
    }
}

/** Clean human-readable Y-axis ceiling for zero, token counts, and fractional USD decimals. */
fun niceMax(peak: Double): Double {
    if (!peak.isFinite() || peak <= 0.0) return 0.0
    val rawStep = peak / 2.0
    val mag = 10.0.pow(floor(log10(rawStep)))
    val norm = rawStep / mag
    val factor = when {
        norm > 5.0 -> 10.0
        norm > 2.0 -> 5.0
        norm > 1.0 -> 2.0
        else -> 1.0
    }
    val step = factor * mag
    val nice = ceil(peak / step) * step
    return maxOf(nice, peak)
}

/**
 * A single provider's stacked band across chart columns, where each entry in [points] is
 * `(bottom, top)` in active metric units (cumulative per column, never a running sum across time).
 */
data class UsageStackedBand(
    val provider: UsageProviderKind,
    val points: List<Pair<Double, Double>>,
)

fun stackedLineBands(
    columns: List<UsageChartColumn>,
    metric: UsageMetric,
): List<UsageStackedBand> {
    if (columns.isEmpty()) return emptyList()
    val activeProviders = UsageProviderKind.displayOrder.filter { provider ->
        columns.any { col -> sliceMetricValue(col, provider, metric) > 0.0 }
    }
    if (activeProviders.isEmpty()) return emptyList()
    val below = DoubleArray(columns.size)
    return activeProviders.map { provider ->
        val points = columns.mapIndexed { index, col ->
            val value = sliceMetricValue(col, provider, metric).coerceAtLeast(0.0)
            val bottom = below[index]
            val top = bottom + value
            below[index] = top
            bottom to top
        }
        UsageStackedBand(provider = provider, points = points)
    }
}

data class HeatmapCell(
    val day: String,
    val weekIndex: Int,
    val dayOfWeek: Int,
    val inRange: Boolean,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int,
    val grade: Int,
)

data class HeatmapMonthMarker(
    val weekIndex: Int,
    val label: String,
)

data class HeatmapLayoutSpec(
    val weeks: Int,
    val cellDp: Int,
    val gapDp: Int,
    val scrolls: Boolean,
    val cells: List<HeatmapCell>,
    val months: List<HeatmapMonthMarker>,
    val activeDayCount: Int,
)

/**
 * Builds the Sunday-first contribution calendar layout for [sinceDay]..[untilDay].
 *
 * Quartile grades `1..4` are computed across positive in-range values for [metric] (`0` for
 * zero/out-of-range). Ranges up to 10 weeks use 22dp cells with 4dp gaps and fit without
 * scrolling; longer spans use 11dp cells with 3dp gaps and scroll horizontally.
 */
fun buildHeatmapLayout(
    daily: List<UsageDayBucket>,
    sinceDay: String,
    untilDay: String,
    metric: UsageMetric,
): HeatmapLayoutSpec {
    val start = runCatching { LocalDate.parse(sinceDay) }.getOrNull()
    val end = runCatching { LocalDate.parse(untilDay) }.getOrNull()
    if (start == null || end == null || end.isBefore(start)) {
        return HeatmapLayoutSpec(
            weeks = 0,
            cellDp = HEATMAP_SHORT_CELL_DP,
            gapDp = HEATMAP_SHORT_GAP_DP,
            scrolls = false,
            cells = emptyList(),
            months = emptyList(),
            activeDayCount = 0,
        )
    }

    val dailyByIso = linkedMapOf<String, UsageDayBucket>()
    for (bucket in daily) {
        val prev = dailyByIso[bucket.day]
        dailyByIso[bucket.day] = if (prev == null) {
            bucket
        } else {
            prev.copy(
                totalTokens = prev.totalTokens + bucket.totalTokens,
                costUsd = prev.costUsd + bucket.costUsd,
                sessions = prev.sessions + bucket.sessions,
                byProvider = mergeProviderSlices(prev.byProvider + bucket.byProvider),
            )
        }
    }

    val startDow = sundayFirstDayOfWeek(start)
    val endDow = sundayFirstDayOfWeek(end)
    val gridStart = start.minusDays(startDow.toLong())
    val gridEnd = end.plusDays((6 - endDow).toLong())
    val totalGridDays = ChronoUnit.DAYS.between(gridStart, gridEnd).toInt() + 1
    val weeks = totalGridDays / 7
    val scrolls = weeks > HEATMAP_SHORT_MAX_WEEKS
    val cellDp = if (scrolls) HEATMAP_LONG_CELL_DP else HEATMAP_SHORT_CELL_DP
    val gapDp = if (scrolls) HEATMAP_LONG_GAP_DP else HEATMAP_SHORT_GAP_DP

    val positives = mutableListOf<Double>()
    run {
        var cursor: LocalDate = start
        while (!cursor.isAfter(end)) {
            val iso = cursor.format(DateTimeFormatter.ISO_LOCAL_DATE)
            val bucket = dailyByIso[iso]
            val value = bucketMetricValue(bucket, metric)
            if (value > 0.0) positives += value
            cursor = cursor.plusDays(1L)
        }
    }
    positives.sort()

    val q25 = linearQuartile(positives, 0.25)
    val q50 = linearQuartile(positives, 0.50)
    val q75 = linearQuartile(positives, 0.75)
    val allPositiveEqual = positives.isNotEmpty() && positives.first() == positives.last()

    val cells = ArrayList<HeatmapCell>(totalGridDays)
    val months = mutableListOf<HeatmapMonthMarker>()
    var lastSeenYearMonth: YearMonth? = null
    var lastMarkerWeek = -HEATMAP_MONTH_MIN_WEEK_SPACING

    for (weekIndex in 0 until weeks) {
        var weekAnchorMonth: YearMonth? = null
        for (dayOfWeek in 0..6) {
            val date = gridStart.plusDays((weekIndex * 7 + dayOfWeek).toLong())
            val inRange = !date.isBefore(start) && !date.isAfter(end)
            val iso = date.format(DateTimeFormatter.ISO_LOCAL_DATE)
            val bucket = if (inRange) dailyByIso[iso] else null
            val tokens = bucket?.totalTokens ?: 0L
            val cost = bucket?.costUsd ?: 0.0
            val sessions = bucket?.sessions ?: 0
            val value = if (inRange) bucketMetricValue(bucket, metric) else 0.0
            val grade = when {
                !inRange || value <= 0.0 -> 0
                allPositiveEqual -> 4
                value <= q25 -> 1
                value <= q50 -> 2
                value <= q75 -> 3
                else -> 4
            }
            cells += HeatmapCell(
                day = iso,
                weekIndex = weekIndex,
                dayOfWeek = dayOfWeek,
                inRange = inRange,
                totalTokens = tokens,
                costUsd = cost,
                sessions = sessions,
                grade = grade,
            )
            if (inRange) {
                val ym = YearMonth.from(date)
                if (weekAnchorMonth == null || date.dayOfMonth == 1) {
                    weekAnchorMonth = ym
                }
            }
        }
        if (weekAnchorMonth != null && weekAnchorMonth != lastSeenYearMonth) {
            lastSeenYearMonth = weekAnchorMonth
            if (weekIndex - lastMarkerWeek >= HEATMAP_MONTH_MIN_WEEK_SPACING) {
                months += HeatmapMonthMarker(
                    weekIndex = weekIndex,
                    label = SHORT_MONTH_LABELS[weekAnchorMonth.monthValue - 1],
                )
                lastMarkerWeek = weekIndex
            }
        }
    }

    return HeatmapLayoutSpec(
        weeks = weeks,
        cellDp = cellDp,
        gapDp = gapDp,
        scrolls = scrolls,
        cells = cells,
        months = months,
        activeDayCount = positives.size,
    )
}

/**
 * Expected remaining budget percentage (`0..100`) if usage were consumed at a uniform pace across
 * [window], or `null` when duration or reset timestamp is missing/non-positive.
 */
fun evenPaceRemainingPercent(window: UsageLimitWindow, nowEpochMs: Long): Int? {
    val durationMins = window.windowDurationMins ?: return null
    if (durationMins <= 0) return null
    val resetsAt = window.resetsAtEpochMs ?: return null
    val durationMs = durationMins.toLong() * MINUTE_MS
    val remainingMs = (resetsAt - nowEpochMs).coerceIn(0L, durationMs)
    return ((remainingMs.toDouble() / durationMs.toDouble()) * 100.0)
        .roundToInt()
        .coerceIn(0, 100)
}

private fun sundayFirstDayOfWeek(date: LocalDate): Int = date.dayOfWeek.value % 7

private fun bucketMetricValue(bucket: UsageDayBucket?, metric: UsageMetric): Double {
    if (bucket == null) return 0.0
    return when (metric) {
        UsageMetric.TOKENS -> bucket.totalTokens.toDouble()
        UsageMetric.COST -> bucket.costUsd
    }
}

private fun sliceMetricValue(
    column: UsageChartColumn,
    provider: UsageProviderKind,
    metric: UsageMetric,
): Double {
    var sum = 0.0
    for (slice in column.byProvider) {
        if (slice.provider == provider) {
            sum += when (metric) {
                UsageMetric.TOKENS -> slice.totalTokens.toDouble()
                UsageMetric.COST -> slice.costUsd
            }
        }
    }
    return sum
}

private fun linearQuartile(sorted: List<Double>, p: Double): Double {
    if (sorted.isEmpty()) return 0.0
    val pos = (sorted.size - 1) * p
    val low = floor(pos).toInt().coerceIn(0, sorted.lastIndex)
    val high = ceil(pos).toInt().coerceIn(0, sorted.lastIndex)
    if (low == high) return sorted[low]
    val weight = pos - low
    return sorted[low] + (sorted[high] - sorted[low]) * weight
}

internal fun mergeProviderSlices(slices: List<UsageProviderSlice>): List<UsageProviderSlice> {
    if (slices.isEmpty()) return emptyList()
    val byProvider = LinkedHashMap<UsageProviderKind, UsageProviderSlice>()
    for (slice in slices) {
        val prev = byProvider[slice.provider]
        byProvider[slice.provider] = if (prev == null) {
            slice
        } else {
            UsageProviderSlice(
                provider = slice.provider,
                totalTokens = prev.totalTokens + slice.totalTokens,
                costUsd = prev.costUsd + slice.costUsd,
                sessions = prev.sessions + slice.sessions,
            )
        }
    }
    return UsageProviderKind.displayOrder.mapNotNull { kind ->
        byProvider[kind]?.takeIf { it.totalTokens > 0L || it.costUsd > 0.0 || it.sessions > 0 }
    }
}
