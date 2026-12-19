package si.goat.mobile.features.usage

import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.UsageContractMismatchDirection
import si.goat.mobile.core.UsageEnvProgressKind
import si.goat.mobile.core.UsageEnvironmentProgress
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsagePeerMachine
import si.goat.mobile.core.UsageRange
import si.goat.mobile.core.UsageResolution
import si.goat.mobile.core.UsageTab

class UsageTabsAndRangesTest {

    @Test
    fun pairedFleetVisibleRequiresConnectedHubOrMultipleReachedEnvs() {
        val singleConnected = UsageEnvironmentSummary(
            environmentId = "e1",
            label = "Office",
            connected = true,
            enabled = true,
            hubEnabled = false,
        )
        assertFalse(pairedFleetVisible(listOf(singleConnected)))

        val connectedHub = singleConnected.copy(hubEnabled = true)
        assertTrue(pairedFleetVisible(listOf(connectedHub)))

        val disconnectedHub = connectedHub.copy(connected = false)
        assertFalse(pairedFleetVisible(listOf(disconnectedHub)))

        val secondEnabled = UsageEnvironmentSummary(
            environmentId = "e2",
            label = "Travel",
            connected = false,
            enabled = true,
            hubEnabled = false,
        )
        assertTrue(pairedFleetVisible(listOf(singleConnected, secondEnabled)))

        val disabledSecond = secondEnabled.copy(enabled = false, connected = false)
        assertFalse(pairedFleetVisible(listOf(singleConnected, disabledSecond)))
    }

    @Test
    fun showsFleetTabAndResolveUsageTabNeverYanksReaderOnLatePeers() {
        val singleEnv = listOf(
            UsageEnvironmentSummary(environmentId = "e1", label = "Studio", connected = true, hubEnabled = false),
        )
        val peer = UsagePeerMachine(nodeId = "n1", name = "lidge", viaEnvironmentId = "e1", online = true)

        assertFalse(showsFleetTab(singleEnv, emptyList()))
        assertTrue(showsFleetTab(singleEnv, listOf(peer)))

        // Before peers arrive: defaults to Remaining (LIMITS).
        assertEquals(
            UsageTab.LIMITS,
            resolveUsageTab(choice = null, param = null, pairedFleetVisible = false, fleetVisible = false),
        )
        // Late peer arrives: fleetVisible turns true while pairedFleetVisible stays false -> MUST stay LIMITS.
        assertEquals(
            UsageTab.LIMITS,
            resolveUsageTab(choice = null, param = null, pairedFleetVisible = false, fleetVisible = true),
        )
        // Paired fleet visible from start -> opens on FLEET.
        assertEquals(
            UsageTab.FLEET,
            resolveUsageTab(choice = null, param = null, pairedFleetVisible = true, fleetVisible = true),
        )
        // Deep-link param="fleet" honors Fleet when visible, falls back to Limits when hidden.
        assertEquals(
            UsageTab.FLEET,
            resolveUsageTab(choice = null, param = "fleet", pairedFleetVisible = false, fleetVisible = true),
        )
        assertEquals(
            UsageTab.LIMITS,
            resolveUsageTab(choice = null, param = "fleet", pairedFleetVisible = false, fleetVisible = false),
        )
        // Explicit user choice always wins over param.
        assertEquals(
            UsageTab.USAGE,
            resolveUsageTab(choice = UsageTab.USAGE, param = "fleet", pairedFleetVisible = true, fleetVisible = true),
        )
    }

    @Test
    fun toggleUsageEnvironmentCollapsesToNullWhenAllSelected() {
        val envs = listOf(
            UsageEnvironmentSummary(environmentId = "a", label = "A"),
            UsageEnvironmentSummary(environmentId = "b", label = "B"),
        )
        assertEquals(setOf("b"), toggleUsageEnvironment(null, envs, "a"))
        assertNull(toggleUsageEnvironment(setOf("b"), envs, "a"))
        assertEquals(emptySet<String>(), toggleUsageEnvironment(setOf("b"), envs, "b"))
        assertNull(toggleUsageEnvironment(null, envs, "unknown"))
    }

    @Test
    fun heatmapRangeOfOnlyEnables30dAndAll() {
        assertNull(heatmapRangeOf(UsageRange.DAY_1))
        assertNull(heatmapRangeOf(UsageRange.DAYS_7))
        assertEquals(UsageRange.DAYS_30, heatmapRangeOf(UsageRange.DAYS_30))
        assertEquals(UsageRange.ALL, heatmapRangeOf(UsageRange.ALL))
    }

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

    @Test
    fun formattingCoversTokensUsdRatiosDurationsDatesMaskingAndStatusCopy() {
        assertEquals("0", UsageFormatting.formatTokens(0L))
        assertEquals("842", UsageFormatting.formatTokens(842L))
        assertEquals("1.25K", UsageFormatting.formatTokens(1_250L))
        assertEquals("12.3K", UsageFormatting.formatTokens(12_300L))
        assertEquals("3.82M", UsageFormatting.formatTokens(3_820_000L))
        assertEquals("1.20B", UsageFormatting.formatTokens(1_200_000_000L))

        assertEquals("$0.00", UsageFormatting.formatUsd(0.0))
        assertEquals("$18.50", UsageFormatting.formatUsd(18.5))
        assertEquals("$1,240", UsageFormatting.formatUsd(1240.0))
        assertEquals("$0.00", UsageFormatting.formatUsd(Double.NaN))

        assertEquals("0%", UsageFormatting.formatPercent(0.0))
        assertEquals("<1%", UsageFormatting.formatPercent(0.004))
        assertEquals("42%", UsageFormatting.formatPercent(0.42))
        assertEquals("12,345", UsageFormatting.formatCount(12_345))

        assertEquals("1.6x", UsageFormatting.formatRatio(savingsUsd = 16.0, rawCostUsd = 10.0))
        assertNull(UsageFormatting.formatRatio(savingsUsd = 0.0, rawCostUsd = 10.0))
        assertNull(UsageFormatting.formatRatio(savingsUsd = 5.0, rawCostUsd = 0.0))

        assertEquals("0m", UsageFormatting.formatDuration(0L))
        assertEquals("<1m", UsageFormatting.formatDuration(35_000L))
        assertEquals("48m", UsageFormatting.formatDuration(48 * 60_000L))
        assertEquals("3h 15m", UsageFormatting.formatDuration((3 * 60 + 15) * 60_000L))
        assertEquals("4d 2h", UsageFormatting.formatDuration((4 * 24 + 2) * 3_600_000L))

        val now = 1_797_645_000_000L
        assertEquals("↻ 0m", UsageFormatting.formatResetCountdown(now - 5_000L, now))
        assertEquals("↻ <1m", UsageFormatting.formatResetCountdown(now + 20_000L, now))
        assertEquals("↻ 3h 15m", UsageFormatting.formatResetCountdown(now + (3 * 60 + 15) * 60_000L, now))
        assertNull(UsageFormatting.formatResetCountdown(null, now))

        val utc = ZoneId.of("UTC")
        assertEquals("Dec 19", UsageFormatting.formatDayShort("2026-12-19"))
        assertEquals("Sat, Dec 19, 2026", UsageFormatting.formatDayLong("2026-12-19"))
        assertEquals("09:00", UsageFormatting.formatHourLabel("2026-12-19T09:00:00Z", utc))
        val resetEpoch = ZonedDateTime.of(2026, 12, 19, 5, 5, 0, 0, utc).toInstant().toEpochMilli()
        assertEquals("Dec 19, 2026, 5:05 AM", UsageFormatting.formatResetDateTime(resetEpoch, utc))

        assertEquals("a•••@goat.si", UsageFormatting.maskAccountEmail("alex@goat.si"))
        assertEquals("Alex Kim", UsageFormatting.maskAccountEmail("Alex Kim"))

        assertEquals(
            "Mac Studio runs an older server version and is excluded from totals.",
            UsageFormatting.formatContractMismatch("Mac Studio", UsageContractMismatchDirection.SERVER_OLDER),
        )
        assertEquals(
            "This client is older than the server on Mac Studio; its usage is excluded from totals.",
            UsageFormatting.formatContractMismatch("Mac Studio", UsageContractMismatchDirection.CLIENT_OLDER),
        )

        val baseEnv = UsageEnvironmentSummary(environmentId = "e1", label = "Studio", connected = true, hasSummary = true)
        assertEquals("Usage up to date", UsageFormatting.usageEnvironmentStatus(baseEnv))
        assertEquals("Updating usage…", UsageFormatting.usageEnvironmentStatus(baseEnv, refreshing = true))
        assertEquals(
            "Loading usage…",
            UsageFormatting.usageEnvironmentStatus(baseEnv.copy(progress = UsageEnvironmentProgress(UsageEnvProgressKind.LOADING))),
        )
        assertEquals(
            "Updating Codex…",
            UsageFormatting.usageEnvironmentStatus(
                baseEnv.copy(progress = UsageEnvironmentProgress(UsageEnvProgressKind.PARTWAY, listOf("codex"))),
            ),
        )
        assertEquals(
            "Updating 2 providers…",
            UsageFormatting.usageEnvironmentStatus(
                baseEnv.copy(progress = UsageEnvironmentProgress(UsageEnvProgressKind.PARTWAY, listOf("codex", "claude"))),
            ),
        )
        assertEquals(
            "Disconnected · showing saved usage",
            UsageFormatting.usageEnvironmentStatus(baseEnv.copy(connected = false, hasSummary = true)),
        )
        assertEquals(
            "Waiting for connection…",
            UsageFormatting.usageEnvironmentStatus(baseEnv.copy(connected = false, hasSummary = false)),
        )
        assertEquals(
            "Timed out. Showing saved totals.",
            UsageFormatting.usageEnvironmentStatus(baseEnv.copy(errorMessage = "Timed out.", hasSummary = true)),
        )
        assertEquals(
            "Timed out.",
            UsageFormatting.usageEnvironmentStatus(baseEnv.copy(errorMessage = "Timed out.", hasSummary = false)),
        )
    }
}
