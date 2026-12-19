package si.goat.mobile.features.usage

import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.UsageContractMismatchDirection
import si.goat.mobile.core.UsageDayBucket
import si.goat.mobile.core.UsageEnvironmentSummary
import si.goat.mobile.core.UsageExternalLink
import si.goat.mobile.core.UsageHourlyBucket
import si.goat.mobile.core.UsageLimitAccount
import si.goat.mobile.core.UsageLimitGroup
import si.goat.mobile.core.UsageLimitOriginKind
import si.goat.mobile.core.UsageLimitWindow
import si.goat.mobile.core.UsageLimitWindowKind
import si.goat.mobile.core.UsageMetric
import si.goat.mobile.core.UsageModelSummary
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.core.UsageProviderSlice
import si.goat.mobile.core.UsageRange
import si.goat.mobile.core.UsageResolution
import si.goat.mobile.core.UsageWindowRequest

class UsageChartMathTest {

    @Test
    fun hourlyCoversDaysFallsBackWhenDailyHasTokensAndHourlyIsEmpty() {
        val dailyActive = listOf(UsageDayBucket(day = "2026-12-19", totalTokens = 10_000L, costUsd = 0.25))
        val hourlyActive = listOf(UsageHourlyBucket(hourIso = "2026-12-19T09:00:00Z", totalTokens = 10_000L, costUsd = 0.25))

        assertTrue(hourlyCoversDays(hourly = hourlyActive, daily = dailyActive))
        assertTrue(hourlyCoversDays(hourly = emptyList(), daily = emptyList()))
        assertFalse(hourlyCoversDays(hourly = emptyList(), daily = dailyActive))
    }

    @Test
    fun trimLeadingIdleDaysAndGroupChartColumnsFoldBackwardFromNewest() {
        val sixtyDays = List(60) { index ->
            val tokens = if (index == 55) 5_000L else 0L
            UsageChartColumn(key = "d-$index", label = "D$index", totalTokens = tokens, costUsd = 0.0)
        }
        val trimmedLate = trimLeadingIdleDays(sixtyDays)
        assertEquals(ALL_MIN_COLUMNS, trimmedLate.size)
        assertEquals("d-30", trimmedLate.first().key)

        val earlyActive = sixtyDays.toMutableList().apply {
            this[10] = this[10].copy(totalTokens = 9_000L)
        }
        val trimmedEarly = trimLeadingIdleDays(earlyActive)
        assertEquals(50, trimmedEarly.size)
        assertEquals("d-10", trimmedEarly.first().key)

        val thirtyFive = List(35) { i ->
            UsageChartColumn(
                key = "2026-11-${(i + 1).toString().padStart(2, '0')}",
                label = "D${i + 1}",
                totalTokens = 100L,
                costUsd = 0.5,
                sessions = 1,
                byProvider = listOf(UsageProviderSlice(UsageProviderKind.CODEX, 100L, 0.5, 1)),
            )
        }
        val grouped = groupChartColumns(thirtyFive, maxColumns = 18)
        assertEquals(18, grouped.size)
        // Oldest bucket absorbs remainder (1 day), newest bucket is full (2 days).
        assertEquals(100L, grouped.first().totalTokens)
        assertEquals(200L, grouped.last().totalTokens)
        assertTrue(grouped.last().key.contains(".."))
        assertTrue(grouped.last().label.contains(" – "))
        assertEquals(thirtyFive.sumOf { it.totalTokens }, grouped.sumOf { it.totalTokens })
        assertEquals(thirtyFive.sumOf { it.costUsd }, grouped.sumOf { it.costUsd }, 1e-6)
        assertEquals(thirtyFive.sumOf { it.sessions }, grouped.sumOf { it.sessions })
    }

    @Test
    fun niceMaxAndStackedLineBandsPreserveCanonicalOrderAndVerticalStacks() {
        assertEquals(0.0, niceMax(0.0), 0.0)
        assertEquals(0.0, niceMax(-5.0), 0.0)
        assertEquals(0.04, niceMax(0.03), 1e-9)
        assertEquals(0.5, niceMax(0.42), 1e-9)
        assertEquals(10.0, niceMax(7.15), 1e-9)
        assertEquals(20.0, niceMax(18.5), 1e-9)
        assertEquals(2_000_000.0, niceMax(1_120_000.0), 1e-6)

        val columns = listOf(
            UsageChartColumn(
                key = "2026-12-18",
                label = "Dec 18",
                totalTokens = 300L,
                costUsd = 3.0,
                byProvider = listOf(
                    UsageProviderSlice(UsageProviderKind.CLAUDE, 200L, 2.0),
                    UsageProviderSlice(UsageProviderKind.CODEX, 100L, 1.0),
                ),
            ),
            UsageChartColumn(
                key = "2026-12-19",
                label = "Dec 19",
                totalTokens = 500L,
                costUsd = 5.0,
                byProvider = listOf(
                    UsageProviderSlice(UsageProviderKind.CODEX, 500L, 5.0),
                ),
            ),
        )
        val bands = stackedLineBands(columns, UsageMetric.TOKENS)
        assertEquals(listOf(UsageProviderKind.CODEX, UsageProviderKind.CLAUDE), bands.map { it.provider })
        assertEquals(listOf(0.0 to 100.0, 0.0 to 500.0), bands[0].points)
        assertEquals(listOf(100.0 to 300.0, 500.0 to 500.0), bands[1].points)
    }

    @Test
    fun buildHeatmapLayoutEnforcesWeekSizingQuartileGradesAndMonthSpacing() {
        val thirtyDays = enumerateDays("2026-11-20", "2026-12-19").mapIndexed { idx, day ->
            val tokens = when (idx % 5) {
                0 -> 0L
                1 -> 100L
                2 -> 300L
                3 -> 700L
                else -> 1_500L
            }
            UsageDayBucket(day = day, totalTokens = tokens, costUsd = tokens * 0.001, sessions = if (tokens > 0) 1 else 0)
        }
        val shortMap = buildHeatmapLayout(thirtyDays, "2026-11-20", "2026-12-19", UsageMetric.TOKENS)
        assertTrue(shortMap.weeks <= 10)
        assertEquals(22, shortMap.cellDp)
        assertEquals(4, shortMap.gapDp)
        assertFalse(shortMap.scrolls)
        assertEquals(shortMap.weeks * 7, shortMap.cells.size)
        assertEquals(24, shortMap.activeDayCount)

        val inRangeGrades = shortMap.cells.filter { it.inRange }.map { it.grade }.toSet()
        assertEquals(setOf(0, 1, 2, 3, 4), inRangeGrades)
        assertTrue(shortMap.cells.filter { !it.inRange }.all { it.grade == 0 })

        // Month markers must never be closer than 3 weeks apart.
        for (i in 1 until shortMap.months.size) {
            assertTrue(shortMap.months[i].weekIndex - shortMap.months[i - 1].weekIndex >= 3)
        }

        val longMap = buildHeatmapLayout(emptyList(), "2026-08-01", "2026-12-19", UsageMetric.COST)
        assertTrue(longMap.weeks > 10)
        assertEquals(11, longMap.cellDp)
        assertEquals(3, longMap.gapDp)
        assertTrue(longMap.scrolls)
        for (i in 1 until longMap.months.size) {
            assertTrue(longMap.months[i].weekIndex - longMap.months[i - 1].weekIndex >= 3)
        }
    }

    @Test
    fun evenPaceRemainingPercentGuardsInputsAndClamps() {
        val now = 1_797_645_000_000L
        val halfLeft = UsageLimitWindow(
            id = "w1",
            label = "5-hour",
            kind = UsageLimitWindowKind.SESSION,
            usedPercent = 40.0,
            resetsAtEpochMs = now + 150 * 60_000L,
            windowDurationMins = 300,
        )
        assertEquals(50, evenPaceRemainingPercent(halfLeft, now))
        assertEquals(0, evenPaceRemainingPercent(halfLeft.copy(resetsAtEpochMs = now - 1_000L), now))
        assertEquals(100, evenPaceRemainingPercent(halfLeft.copy(resetsAtEpochMs = now + 900 * 60_000L), now))
        assertNull(evenPaceRemainingPercent(halfLeft.copy(windowDurationMins = null), now))
        assertNull(evenPaceRemainingPercent(halfLeft.copy(windowDurationMins = 0), now))
        assertNull(evenPaceRemainingPercent(halfLeft.copy(resetsAtEpochMs = null), now))
    }

    @Test
    fun mergeUsageEnvironmentsExcludesIncompatibleAndNoDiagnosticsEnvs() {
        val window = UsageWindowRequest(
            sinceDay = "2026-12-19",
            untilDay = "2026-12-19",
            timeZone = "UTC",
            resolution = UsageResolution.HOUR,
            sinceTimeIso = "2026-12-19T00:00:00Z",
            untilTimeIso = "2026-12-19T04:00:00Z",
        )
        val envGood = UsageEnvironmentSummary(
            environmentId = "good",
            label = "Studio",
            totalTokens = 1_000L,
            costUsd = 2.0,
            recordCount = 10,
            unpricedShare = 0.2,
            sharedTranscriptSource = "/shared/logs",
            daily = listOf(UsageDayBucket("2026-12-19", 1_000L, 2.0, 2)),
            providers = listOf(
                UsageProviderSlice(UsageProviderKind.CODEX, 400L, 1.5),
                UsageProviderSlice(UsageProviderKind.CLAUDE, 600L, 0.5),
            ),
            models = listOf(
                UsageModelSummary("m1", "Model 1", UsageProviderKind.CODEX, 1_000L, 2.0, hasDailyBuckets = false),
            ),
            externalUsageLinks = listOf(UsageExternalLink("https://chatgpt.com", "ChatGPT", listOf("a@goat.si"))),
        )
        val envGood2 = UsageEnvironmentSummary(
            environmentId = "good2",
            label = "Linux",
            totalTokens = 500L,
            costUsd = 1.0,
            recordCount = 30,
            unpricedShare = 0.6,
            isThreadSnapshotOnly = true,
            sharedTranscriptSource = "/shared/logs",
            externalUsageLinks = listOf(UsageExternalLink("https://chatgpt.com", "ChatGPT", listOf("b@goat.si"))),
        )
        val envMismatch = UsageEnvironmentSummary(
            environmentId = "old",
            label = "Old Host",
            contractMismatch = UsageContractMismatchDirection.SERVER_OLDER,
            totalTokens = 9_999L,
            costUsd = 99.0,
        )
        val envNoDiag = UsageEnvironmentSummary(
            environmentId = "locked",
            label = "Restricted",
            canReadDiagnostics = false,
            totalTokens = 8_888L,
            costUsd = 88.0,
        )

        val mergedCost = mergeUsageEnvironments(
            environments = listOf(envGood, envGood2, envMismatch, envNoDiag),
            selectedIds = null,
            range = UsageRange.DAY_1,
            window = window,
            metric = UsageMetric.COST,
            zoneId = ZoneId.of("UTC"),
        )
        assertEquals(1_500L, mergedCost.totalTokens)
        assertEquals(3.0, mergedCost.costUsd, 1e-6)
        // Weighted unpriced share: (0.2*10 + 0.6*30) / 40 = 0.5.
        assertEquals(0.5, mergedCost.unpricedShare, 1e-6)
        // Sorted by COST -> Codex ($1.5) before Claude ($0.5).
        assertEquals(listOf(UsageProviderKind.CODEX, UsageProviderKind.CLAUDE), mergedCost.providers.map { it.provider })
        // Empty hourly with positive daily triggers daily fallback.
        assertFalse(mergedCost.usesHourlyColumns)
        assertEquals(1, mergedCost.columns.size)
        assertNotNull(mergedCost.periodOnlyModel)
        assertTrue(mergedCost.showsLiveThreadSnapshots)
        assertEquals(listOf("/shared/logs"), mergedCost.duplicateTranscriptSources)
        assertEquals(listOf("a@goat.si", "b@goat.si"), mergedCost.externalUsageLinks.single().accounts)

        val mergedTokens = mergeUsageEnvironments(
            environments = listOf(envGood, envGood2),
            selectedIds = null,
            range = UsageRange.DAY_1,
            window = window,
            metric = UsageMetric.TOKENS,
            zoneId = ZoneId.of("UTC"),
        )
        // Sorted by TOKENS -> Claude (600) before Codex (400).
        assertEquals(listOf(UsageProviderKind.CLAUDE, UsageProviderKind.CODEX), mergedTokens.providers.map { it.provider })
    }

    @Test
    fun deduplicateLimitGroupsFoldsSharedEmailAndRollingResetsAndFindsDetail() {
        val rollingResetMs = 1_797_645_017_000L // second % 60 == 17 (rolling)
        val roundMinuteMs = 1_797_645_060_000L // second % 60 == 0 (not rolling)

        val env1 = UsageEnvironmentSummary(
            environmentId = "e1",
            label = "Mac Studio",
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "g-ag-1",
                    provider = UsageProviderKind.ANTIGRAVITY,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Antigravity",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "e1:ag:0",
                            accountId = "ag-1",
                            environmentId = "e1",
                            provider = UsageProviderKind.ANTIGRAVITY,
                            displayName = "Antigravity",
                            plan = "pro",
                            observedAtEpochMs = 1_000L,
                            windows = listOf(
                                UsageLimitWindow("5h", "5-hour", UsageLimitWindowKind.SESSION, 100.0, rollingResetMs, 300),
                            ),
                        ),
                    ),
                ),
                UsageLimitGroup(
                    id = "g-codex-1",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "e1:codex:0",
                            accountId = "cx-1",
                            environmentId = "e1",
                            provider = UsageProviderKind.CODEX,
                            displayName = "Codex A",
                            windows = listOf(
                                UsageLimitWindow("5h", "5-hour", UsageLimitWindowKind.SESSION, 50.0, roundMinuteMs, 300),
                            ),
                        ),
                    ),
                ),
            ),
        )
        val env2 = UsageEnvironmentSummary(
            environmentId = "e2",
            label = "lidge",
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "g-ag-2",
                    provider = UsageProviderKind.ANTIGRAVITY,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Antigravity",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "e2:ag:0",
                            accountId = "ag-2",
                            environmentId = "e2",
                            provider = UsageProviderKind.ANTIGRAVITY,
                            displayName = "Antigravity",
                            plan = "pro",
                            observedAtEpochMs = 2_000L,
                            windows = listOf(
                                // Within 2s rolling tolerance for non-Codex.
                                UsageLimitWindow("5h", "5-hour", UsageLimitWindowKind.SESSION, 100.0, rollingResetMs + 2_000L, 300),
                            ),
                        ),
                    ),
                ),
                UsageLimitGroup(
                    id = "g-codex-2",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "e2:codex:0",
                            accountId = "cx-2",
                            environmentId = "e2",
                            provider = UsageProviderKind.CODEX,
                            displayName = "Codex B",
                            windows = listOf(
                                // Round-minute unattributed account must NOT falsely merge.
                                UsageLimitWindow("5h", "5-hour", UsageLimitWindowKind.SESSION, 50.0, roundMinuteMs, 300),
                            ),
                        ),
                    ),
                ),
            ),
        )

        val groups = deduplicateLimitGroups(listOf(env1, env2), selectedIds = null)
        val agGroup = groups.first { it.provider == UsageProviderKind.ANTIGRAVITY }
        assertEquals(1, agGroup.accounts.size)
        assertEquals(listOf("Mac Studio", "lidge"), agGroup.accounts.single().environmentLabels)

        val codexGroup = groups.first { it.provider == UsageProviderKind.CODEX }
        assertEquals(2, codexGroup.accounts.size)

        val detail = findAccountDetail(groups, agGroup.accounts.single().key, windowId = null, windowKind = UsageLimitWindowKind.SESSION)
        assertNotNull(detail)
        assertEquals("5h", detail?.selectedWindow?.id)
        assertNull(findAccountDetail(groups, "missing-key", windowId = null, windowKind = null))
    }
}
