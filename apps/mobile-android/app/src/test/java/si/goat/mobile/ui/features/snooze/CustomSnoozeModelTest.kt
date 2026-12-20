package si.goat.mobile.ui.features.snooze

import java.util.Calendar
import java.util.Locale
import java.util.TimeZone
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.inbox.snooze.CustomSnoozeModel
import si.goat.mobile.features.inbox.snooze.CustomSnoozeResolution
import si.goat.mobile.features.inbox.snooze.CustomSnoozeUnit
import si.goat.mobile.features.inbox.snooze.SnoozeDateSelection

class CustomSnoozeModelTest {
    private val utc = TimeZone.getTimeZone("UTC")

    private fun utcMs(year: Int, monthZeroBased: Int, day: Int, hour: Int, minute: Int): Long =
        Calendar.getInstance(utc).apply {
            clear()
            set(year, monthZeroBased, day, hour, minute, 0)
        }.timeInMillis

    @Test
    fun defaultDateSelectionStartsOneHourFromNow() {
        val nowMs = utcMs(2026, Calendar.DECEMBER, 19, 11, 0)
        val days = CustomSnoozeModel.buildDayOptions(nowMs, Locale.US, utc)
        val selection = CustomSnoozeModel.defaultDateSelection(nowMs, days, utc)

        assertEquals("Today", days[selection.dayIndex].label)
        assertEquals(12, selection.hour24)
        assertEquals(0, selection.minute)
        assertTrue(selection.isPm)
        assertEquals(11, selection.hour12Index) // 12 PM -> index 11 in 1..12

        val resolved = CustomSnoozeModel.resolveDateAndTime(days, selection, nowMs, utc)
        assertTrue(resolved is CustomSnoozeResolution.Valid)
        assertEquals("2026-12-19T12:00:00Z", (resolved as CustomSnoozeResolution.Valid).snoozedUntilIsoUtc)
    }

    @Test
    fun twelveHourConversionHandlesMidnightAndNoonCorrectly() {
        val base = SnoozeDateSelection(dayIndex = 3, hour24 = 0, minute = 15)
        assertEquals(0, base.withHour12(12, pm = false).hour24)
        assertFalse(base.withHour12(12, pm = false).isPm)
        assertEquals(12, base.withHour12(12, pm = true).hour24)
        assertTrue(base.withHour12(12, pm = true).isPm)
        assertEquals(1, base.withHour12(1, pm = false).hour24)
        assertEquals(13, base.withHour12(1, pm = true).hour24)
        assertEquals(23, base.withHour12(11, pm = true).hour24)
    }

    @Test
    fun pastOrPresentDateIsRejectedWithRnErrorCopy() {
        val nowMs = utcMs(2026, Calendar.DECEMBER, 19, 11, 0)
        val days = CustomSnoozeModel.buildDayOptions(nowMs, Locale.US, utc)
        val pastSelection = SnoozeDateSelection(
            dayIndex = CustomSnoozeModel.PAST_DAYS_COUNT - 1,
            hour24 = 10,
            minute = 0,
        )
        val result = CustomSnoozeModel.resolveDateAndTime(days, pastSelection, nowMs, utc)
        assertTrue(result is CustomSnoozeResolution.Invalid)
        assertEquals(CustomSnoozeModel.ERROR_PAST_DATE, (result as CustomSnoozeResolution.Invalid).message)
    }

    @Test
    fun durationResolvesMinutesHoursDaysAndRejectsNonPositive() {
        val nowMs = utcMs(2026, Calendar.DECEMBER, 19, 11, 0)

        val mins = CustomSnoozeModel.resolveDuration(30, CustomSnoozeUnit.MINUTES, nowMs)
        assertEquals("2026-12-19T11:30:00Z", (mins as CustomSnoozeResolution.Valid).snoozedUntilIsoUtc)

        val hours = CustomSnoozeModel.resolveDuration(2, CustomSnoozeUnit.HOURS, nowMs)
        assertEquals("2026-12-19T13:00:00Z", (hours as CustomSnoozeResolution.Valid).snoozedUntilIsoUtc)

        val days = CustomSnoozeModel.resolveDuration(1, CustomSnoozeUnit.DAYS, nowMs)
        assertEquals("2026-12-20T11:00:00Z", (days as CustomSnoozeResolution.Valid).snoozedUntilIsoUtc)

        val invalid = CustomSnoozeModel.resolveDuration(0, CustomSnoozeUnit.HOURS, nowMs)
        assertTrue(invalid is CustomSnoozeResolution.Invalid)
        assertEquals(CustomSnoozeModel.ERROR_INVALID_DURATION, (invalid as CustomSnoozeResolution.Invalid).message)
    }
}
