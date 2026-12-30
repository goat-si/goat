package si.goat.mobile.features.usage

import java.time.ZoneId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UsageChartMathTest {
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
