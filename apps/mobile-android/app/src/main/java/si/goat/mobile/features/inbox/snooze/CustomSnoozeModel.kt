package si.goat.mobile.features.inbox.snooze

import androidx.compose.runtime.Immutable
import si.goat.mobile.designsystem.components.GoatDateFormats
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.TimeZone

enum class CustomSnoozeMode(val label: String) {
    DATE_AND_TIME("Date and time"),
    DURATION("Duration"),
}

enum class CustomSnoozeUnit(val label: String, val unitMs: Long) {
    MINUTES("Minutes", 60_000L),
    HOURS("Hours", 3_600_000L),
    DAYS("Days", 86_400_000L),
}

@Immutable
data class SnoozeDayOption(
    val dayOffset: Int,
    val year: Int,
    val month: Int,
    val dayOfMonth: Int,
    val label: String,
)

@Immutable
data class SnoozeDateSelection(
    val dayIndex: Int,
    val hour24: Int,
    val minute: Int,
) {
    val hour12Index: Int get() = (hour24 % 12).let { if (it == 0) 11 else it - 1 }
    val isPm: Boolean get() = hour24 >= 12

    fun withHour12(hour12OneBased: Int, pm: Boolean): SnoozeDateSelection {
        val normalized = hour12OneBased.coerceIn(1, 12)
        val next24 = when {
            pm && normalized == 12 -> 12
            pm -> normalized + 12
            !pm && normalized == 12 -> 0
            else -> normalized
        }
        return copy(hour24 = next24)
    }
}

sealed interface CustomSnoozeResolution {
    data class Valid(
        val snoozedUntilIsoUtc: String,
        val targetEpochMs: Long,
    ) : CustomSnoozeResolution

    data class Invalid(val message: String) : CustomSnoozeResolution
}

/**
 * Pure date/duration resolution and formatting for [CustomSnoozeSheet].
 * Mirrors RN `CustomSnoozeSheet` + `resolveCustomSnooze` (default +1h, 1..99 duration, future validation).
 */
object CustomSnoozeModel {
    const val PAST_DAYS_COUNT: Int = 3
    const val FUTURE_DAYS_COUNT: Int = 90
    const val DEFAULT_OFFSET_MS: Long = 3_600_000L
    const val DEFAULT_DURATION_AMOUNT: Int = 2
    const val MIN_DURATION_AMOUNT: Int = 1
    const val MAX_DURATION_AMOUNT: Int = 99

    const val ERROR_PAST_DATE: String = "Choose a date and time in the future."
    const val ERROR_INVALID_DURATION: String = "Enter a positive duration."

    fun buildDayOptions(
        nowMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): List<SnoozeDayOption> {
        val base = Calendar.getInstance(timeZone, locale).apply {
            timeInMillis = nowMs
            set(Calendar.HOUR_OF_DAY, 0)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }
        return (-PAST_DAYS_COUNT..FUTURE_DAYS_COUNT).map { offset ->
            val cal = (base.clone() as Calendar).apply { add(Calendar.DAY_OF_YEAR, offset) }
            val label = GoatDateFormats.formatDayOption(
                epochMs = cal.timeInMillis,
                dayOffset = offset,
                locale = locale,
                timeZone = timeZone,
            )
            SnoozeDayOption(
                dayOffset = offset,
                year = cal.get(Calendar.YEAR),
                month = cal.get(Calendar.MONTH),
                dayOfMonth = cal.get(Calendar.DAY_OF_MONTH),
                label = label,
            )
        }
    }

    /** Default initial selection: now + 1 hour (matching `CustomSnooze--default-in-one-hour.png`). */
    fun defaultDateSelection(
        nowMs: Long,
        days: List<SnoozeDayOption>,
        timeZone: TimeZone = TimeZone.getDefault(),
    ): SnoozeDateSelection {
        val target = Calendar.getInstance(timeZone).apply {
            timeInMillis = nowMs + DEFAULT_OFFSET_MS
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }
        val dayIndex = days.indexOfFirst {
            it.year == target.get(Calendar.YEAR) &&
                it.month == target.get(Calendar.MONTH) &&
                it.dayOfMonth == target.get(Calendar.DAY_OF_MONTH)
        }.takeIf { it >= 0 } ?: PAST_DAYS_COUNT
        return SnoozeDateSelection(
            dayIndex = dayIndex,
            hour24 = target.get(Calendar.HOUR_OF_DAY),
            minute = target.get(Calendar.MINUTE),
        )
    }

    fun resolveDateAndTime(
        days: List<SnoozeDayOption>,
        selection: SnoozeDateSelection,
        nowMs: Long,
        timeZone: TimeZone = TimeZone.getDefault(),
    ): CustomSnoozeResolution {
        val day = days.getOrNull(selection.dayIndex)
            ?: return CustomSnoozeResolution.Invalid(ERROR_PAST_DATE)
        val cal = Calendar.getInstance(timeZone).apply {
            clear()
            set(Calendar.YEAR, day.year)
            set(Calendar.MONTH, day.month)
            set(Calendar.DAY_OF_MONTH, day.dayOfMonth)
            set(Calendar.HOUR_OF_DAY, selection.hour24.coerceIn(0, 23))
            set(Calendar.MINUTE, selection.minute.coerceIn(0, 59))
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }
        val targetMs = cal.timeInMillis
        if (targetMs <= nowMs) {
            return CustomSnoozeResolution.Invalid(ERROR_PAST_DATE)
        }
        return CustomSnoozeResolution.Valid(
            snoozedUntilIsoUtc = formatRfc3339Utc(targetMs),
            targetEpochMs = targetMs,
        )
    }

    fun resolveDuration(
        amount: Int,
        unit: CustomSnoozeUnit,
        nowMs: Long,
    ): CustomSnoozeResolution {
        if (amount <= 0) {
            return CustomSnoozeResolution.Invalid(ERROR_INVALID_DURATION)
        }
        val targetMs = nowMs + amount.toLong() * unit.unitMs
        return CustomSnoozeResolution.Valid(
            snoozedUntilIsoUtc = formatRfc3339Utc(targetMs),
            targetEpochMs = targetMs,
        )
    }

    fun formatRfc3339Utc(epochMs: Long): String {
        val fmt = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }
        return fmt.format(Date(epochMs))
    }

    fun formatMinute(minute: Int): String = String.format(Locale.US, "%02d", minute.coerceIn(0, 59))
}
