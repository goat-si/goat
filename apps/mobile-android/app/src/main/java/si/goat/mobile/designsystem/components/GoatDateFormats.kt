package si.goat.mobile.designsystem.components

import android.text.format.DateFormat
import java.text.SimpleDateFormat
import java.util.Calendar
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * Unified locale-aware Korean / English date & time formatting utilities (P0-14).
 *
 * Eliminates mixed Korean/English concatenations (e.g. `"Today 오후 3:20"`, `"목, 12월 10 at 오후 4:15"`,
 * `"월 12월 21"`, `"12월 21"` missing `"일"`, `"Next reconnect at 오후 3:14:00"`) while remaining
 * deterministic in both Android runtime and pure-JVM unit tests.
 */
object GoatDateFormats {

    fun isKorean(locale: Locale = Locale.getDefault()): Boolean =
        locale.language.equals("ko", ignoreCase = true)

    fun formatClockTime(
        epochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
        is24Hour: Boolean = false,
        includeSeconds: Boolean = false,
    ): String {
        val pattern = when {
            is24Hour && includeSeconds -> "H:mm:ss"
            is24Hour -> "H:mm"
            isKorean(locale) && includeSeconds -> "a h:mm:ss"
            isKorean(locale) -> "a h:mm"
            includeSeconds -> bestPatternOr(locale, "hms", "h:mm:ss a")
            else -> bestPatternOr(locale, "hm", "h:mm a")
        }
        return formatWithPattern(epochMs, pattern, locale, timeZone)
    }

    fun formatMonthDay(
        epochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String {
        val pattern = if (isKorean(locale)) {
            "M월 d일"
        } else {
            bestPatternOr(locale, "MMMd", "MMM d")
        }
        return formatWithPattern(epochMs, pattern, locale, timeZone)
    }

    fun formatWeekdayMonthDay(
        epochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String {
        val pattern = if (isKorean(locale)) {
            "M월 d일 (E)"
        } else {
            bestPatternOr(locale, "EEEMMMd", "EEE, MMM d")
        }
        return formatWithPattern(epochMs, pattern, locale, timeZone)
    }

    fun formatShortYearDate(
        epochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String {
        val pattern = if (isKorean(locale)) {
            "yyyy. M. d."
        } else {
            bestPatternOr(locale, "yMd", "M/d/yyyy")
        }
        return formatWithPattern(epochMs, pattern, locale, timeZone)
    }

    /**
     * Locale-aware message clock timestamp matching RN `messageTimestamp.ts`:
     * same calendar day -> clock time; same year -> month/day; prior year -> year/month/day.
     */
    fun formatMessageTimestamp(
        epochMs: Long,
        nowEpochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
        is24Hour: Boolean = false,
    ): String {
        val target = calendarAt(epochMs, locale, timeZone)
        val now = calendarAt(nowEpochMs, locale, timeZone)
        val sameYear = target.get(Calendar.YEAR) == now.get(Calendar.YEAR)
        val sameDay = sameYear && target.get(Calendar.DAY_OF_YEAR) == now.get(Calendar.DAY_OF_YEAR)
        return when {
            sameDay -> formatClockTime(epochMs, locale, timeZone, is24Hour = is24Hour)
            sameYear -> formatMonthDay(epochMs, locale, timeZone)
            else -> formatShortYearDate(epochMs, locale, timeZone)
        }
    }

    /** Formats a snooze day picker option without mixing English relative labels with Korean dates. */
    fun formatDayOption(
        epochMs: Long,
        dayOffset: Int,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String = when (dayOffset) {
        0 -> if (isKorean(locale)) "오늘" else "Today"
        1 -> if (isKorean(locale)) "내일" else "Tomorrow"
        -1 -> if (isKorean(locale)) "어제" else "Yesterday"
        else -> formatWeekdayMonthDay(epochMs, locale, timeZone)
    }

    /** Formats a relative day + time label with matching language on both halves. */
    fun formatRelativeDayTime(
        epochMs: Long,
        nowEpochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
        is24Hour: Boolean = false,
    ): String {
        val dayDiff = calendarDayDiff(nowEpochMs, epochMs, locale, timeZone)
        val timeText = formatClockTime(epochMs, locale, timeZone, is24Hour = is24Hour)
        val ko = isKorean(locale)
        return when (dayDiff) {
            0 -> if (ko) "오늘 $timeText" else "Today $timeText"
            1 -> if (ko) "내일 $timeText" else "Tomorrow $timeText"
            -1 -> if (ko) "어제 $timeText" else "Yesterday $timeText"
            else -> {
                val datePart = formatWeekdayMonthDay(epochMs, locale, timeZone)
                if (ko) "$datePart $timeText" else "$datePart, $timeText"
            }
        }
    }

    /** Formats a day divider stamp (Today / Yesterday / localized weekday + date). */
    fun formatDayStamp(
        epochMs: Long,
        nowEpochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
    ): String {
        val dayDiff = calendarDayDiff(nowEpochMs, epochMs, locale, timeZone)
        val ko = isKorean(locale)
        return when (dayDiff) {
            0 -> if (ko) "오늘" else "Today"
            -1 -> if (ko) "어제" else "Yesterday"
            else -> formatWeekdayMonthDay(epochMs, locale, timeZone)
        }
    }

    /** Formats a reconnect countdown target without mixing English prefix and Korean time. */
    fun formatReconnectAt(
        epochMs: Long,
        locale: Locale = Locale.getDefault(),
        timeZone: TimeZone = TimeZone.getDefault(),
        is24Hour: Boolean = false,
    ): String {
        val timeText = formatClockTime(
            epochMs = epochMs,
            locale = locale,
            timeZone = timeZone,
            is24Hour = is24Hour,
            includeSeconds = true,
        )
        return if (isKorean(locale)) {
            "다음 재연결: $timeText"
        } else {
            "Next reconnect at $timeText"
        }
    }

    private fun formatWithPattern(
        epochMs: Long,
        pattern: String,
        locale: Locale,
        timeZone: TimeZone,
    ): String = SimpleDateFormat(pattern, locale).apply {
        this.timeZone = timeZone
    }.format(Date(epochMs))

    private fun bestPatternOr(locale: Locale, skeleton: String, fallback: String): String =
        runCatching {
            DateFormat.getBestDateTimePattern(locale, skeleton)?.takeIf { it.isNotBlank() }
        }.getOrNull() ?: fallback

    private fun calendarAt(epochMs: Long, locale: Locale, timeZone: TimeZone): Calendar =
        Calendar.getInstance(timeZone, locale).apply { timeInMillis = epochMs }

    private fun startOfDayMillis(epochMs: Long, locale: Locale, timeZone: TimeZone): Long =
        calendarAt(epochMs, locale, timeZone).apply {
            set(Calendar.HOUR_OF_DAY, 0)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
        }.timeInMillis

    private fun calendarDayDiff(
        fromEpochMs: Long,
        toEpochMs: Long,
        locale: Locale,
        timeZone: TimeZone,
    ): Int {
        val fromStart = startOfDayMillis(fromEpochMs, locale, timeZone)
        val toStart = startOfDayMillis(toEpochMs, locale, timeZone)
        // Round to nearest day to handle 23h/25h DST transitions cleanly.
        val diffMs = toStart - fromStart
        val halfDay = 12L * 3_600_000L
        return if (diffMs >= 0L) {
            ((diffMs + halfDay) / 86_400_000L).toInt()
        } else {
            ((diffMs - halfDay) / 86_400_000L).toInt()
        }
    }
}
