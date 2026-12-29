package si.goat.mobile.features.usage

import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime
import org.junit.Assert.assertEquals
import org.junit.Test

class UsageTabsAndRangesTest {
    @Test
    fun usageRangeWindowUsesCalendarArithmeticAcrossDstAndClampsMidnight1d() {
        val ny = ZoneId.of("America/New_York")

        // 2026-03-08 is US spring-forward (23h day). 7D ending 2026-03-10 must start 2026-03-04.
        val afterSpringForwardMs = ZonedDateTime.of(2026, 3, 10, 0, 30, 0, 0, ny).toInstant().toEpochMilli()
        val sevenDay = usageRangeWindow(UsageRange.DAYS_7, afterSpringForwardMs, ny)
        assertEquals("2026-03-04", sevenDay.sinceDay)
        assertEquals("2026-03-10", sevenDay.untilDay)
        assertEquals(UsageResolution.DAY, sevenDay.resolution)
        assertEquals("America/New_York", sevenDay.timeZone)

        // 2026-11-01 is US fall-back (25h day). 30D ending 2026-11-05 must start 2026-10-07.
        val afterFallBackMs = ZonedDateTime.of(2026, 11, 5, 14, 0, 0, 0, ny).toInstant().toEpochMilli()
        val thirtyDay = usageRangeWindow(UsageRange.DAYS_30, afterFallBackMs, ny)
        assertEquals("2026-10-07", thirtyDay.sinceDay)
        assertEquals("2026-11-05", thirtyDay.untilDay)

        // ALL starts at 2000-01-01.
        val allWin = usageRangeWindow(UsageRange.ALL, afterFallBackMs, ny)
        assertEquals(ALL_TIME_SINCE_DAY, allWin.sinceDay)
        assertEquals("2026-11-05", allWin.untilDay)

        // 1D right after midnight (00:00:12) floors to midnight so untilTime clamps to midnight + 60s.
        val justAfterMidnight = ZonedDateTime.of(2026, 12, 19, 0, 0, 12, 0, ZoneId.of("UTC"))
        val day1Midnight = usageRangeWindow(UsageRange.DAY_1, justAfterMidnight.toInstant().toEpochMilli(), ZoneId.of("UTC"))
        assertEquals("2026-12-19", day1Midnight.sinceDay)
        assertEquals("2026-12-19", day1Midnight.untilDay)
        assertEquals(UsageResolution.HOUR, day1Midnight.resolution)
        assertEquals("2026-12-19T00:00:00Z", day1Midnight.sinceTimeIso)
        assertEquals("2026-12-19T00:01:00Z", day1Midnight.untilTimeIso)

        // 1D mid-day floors seconds off untilTimeIso.
        val midDay = ZonedDateTime.of(2026, 12, 19, 14, 37, 49, 0, ZoneId.of("UTC"))
        val day1Mid = usageRangeWindow(UsageRange.DAY_1, midDay.toInstant().toEpochMilli(), ZoneId.of("UTC"))
        assertEquals("2026-12-19T14:37:00Z", day1Mid.untilTimeIso)
    }

    @Test
    fun enumerateHourStartsHandlesDstDaysAndGuaranteedSingleHour() {
        val ny = ZoneId.of("America/New_York")

        // Spring-forward day (2026-03-08) has 23 absolute hours.
        val springStart = LocalDate.of(2026, 3, 8).atStartOfDay(ny).toInstant().toString()
        val springEnd = LocalDate.of(2026, 3, 9).atStartOfDay(ny).toInstant().toString()
        assertEquals(23, enumerateHourStarts(springStart, springEnd).size)

        // Fall-back day (2026-11-01) has 25 absolute hours.
        val fallStart = LocalDate.of(2026, 11, 1).atStartOfDay(ny).toInstant().toString()
        val fallEnd = LocalDate.of(2026, 11, 2).atStartOfDay(ny).toInstant().toString()
        assertEquals(25, enumerateHourStarts(fallStart, fallEnd).size)

        // Equal or inverted bounds still guarantee 1 hour.
        val midnight = "2026-12-19T00:00:00Z"
        assertEquals(listOf(midnight), enumerateHourStarts(midnight, midnight))
        assertEquals(listOf(midnight), enumerateHourStarts(midnight, "2026-12-18T23:00:00Z"))
    }
}
