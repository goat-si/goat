package si.goat.mobile.features.usage

import java.time.Instant
import java.time.Month
import java.time.ZoneId
import java.time.format.TextStyle
import java.util.Locale

private const val HEATMAP_SHORT_MAX_WEEKS = 10

/** The days of [range], ending with today in [zoneId]. Only today without the shared core. */
fun usageRangeWindow(range: UsageRange, nowEpochMs: Long, zoneId: ZoneId): UsageWindowRequest {
    val today = usageDayKey(nowEpochMs, zoneId)
    val (since, until) = UsageRustPayloads.rangeDays(range, today) ?: (today to today)
    return UsageWindowRequest(sinceDay = since, untilDay = until, timeZone = zoneId.id)
}

internal fun usageDayKey(epochMs: Long, zoneId: ZoneId): String = Instant.ofEpochMilli(epochMs).atZone(zoneId).toLocalDate().toString()

/** A row with its part of the total in the chosen metric. */
data class UsageShare<T>(val row: T, val share: Double)

data class UsageChartSegment(val provider: UsageProviderKind, val value: Double)

/** One hour ("00" to "23"), one day, or several days of a long history. */
data class UsageChartColumn(
    val key: String,
    val startKey: String,
    val endKey: String?,
    val total: Double,
    val segments: List<UsageChartSegment>,
) {
    val label: String
        get() {
            startKey.toIntOrNull()?.let { return UsageFormatting.formatHourLabel(it) }
            val first = UsageFormatting.formatDayShort(startKey)
            return if (endKey == null) first else "$first – ${UsageFormatting.formatDayShort(endKey)}"
        }
}

/** One provider stacked on the ones before it, as (bottom, top) of each column. */
data class UsageStackedBand(val provider: UsageProviderKind, val points: List<Pair<Double, Double>>)

data class HeatmapCell(
    val day: String,
    val inRange: Boolean,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int,
    val grade: Int,
)

/** [month] is 1 to 12. */
data class HeatmapMonthMarker(val weekIndex: Int, val month: Int) {
    val label: String get() = Month.of(month).getDisplayName(TextStyle.SHORT, Locale.getDefault())
}

/** Whole weeks from Sunday to Saturday. Up to 10 weeks fit the card, longer ones scroll. */
data class HeatmapLayoutSpec(
    val weeks: Int,
    val cells: List<HeatmapCell>,
    val months: List<HeatmapMonthMarker>,
    val activeDayCount: Int,
) {
    val scrolls: Boolean get() = weeks > HEATMAP_SHORT_MAX_WEEKS
    val cellDp: Int get() = if (scrolls) 11 else 22
    val gapDp: Int get() = if (scrolls) 3 else 4
}

/** The part of the limit that would be left at an even pace. Null without a length and a reset time. */
fun evenPaceRemainingPercent(window: UsageLimitWindow, nowEpochMs: Long): Int? {
    val durationMins = window.windowDurationMins?.takeIf { it > 0 } ?: return null
    val resetsAt = window.resetsAtEpochMs ?: return null
    return RustWave2UsageQueueAdapter.calculateResetCountdown(resetsAt, nowEpochMs, durationMins)?.evenPaceRemainingPct
}
