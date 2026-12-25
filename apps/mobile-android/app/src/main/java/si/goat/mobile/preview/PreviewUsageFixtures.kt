package si.goat.mobile.preview

import java.time.LocalDate
import java.time.ZoneId
import java.time.ZonedDateTime
import java.time.format.DateTimeFormatter
import kotlin.math.roundToLong
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.usage.ScopedLedgerResultStatus
import si.goat.mobile.features.usage.ScopedUsageLedgerData
import si.goat.mobile.features.usage.UsageCategoryCost
import si.goat.mobile.features.usage.UsageDayBucket
import si.goat.mobile.features.usage.UsageEnvProgressKind
import si.goat.mobile.features.usage.UsageEnvironmentProgress
import si.goat.mobile.features.usage.UsageEnvironmentSummary
import si.goat.mobile.features.usage.UsageExternalLink
import si.goat.mobile.features.usage.UsageFleetCloudRun
import si.goat.mobile.features.usage.UsageFleetMachine
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageFleetThread
import si.goat.mobile.features.usage.UsageFleetThreadState
import si.goat.mobile.features.usage.UsageHourlyBucket
import si.goat.mobile.features.usage.UsageLimitAccount
import si.goat.mobile.features.usage.UsageLimitAccountStatus
import si.goat.mobile.features.usage.UsageLimitGroup
import si.goat.mobile.features.usage.UsageLimitOriginKind
import si.goat.mobile.features.usage.UsageLimitWindow
import si.goat.mobile.features.usage.UsageLimitWindowKind
import si.goat.mobile.features.usage.UsageMachineLedgerReport
import si.goat.mobile.features.usage.UsageMachineLedgerStatus
import si.goat.mobile.features.usage.UsageModelSummary
import si.goat.mobile.features.usage.UsagePeerMachine
import si.goat.mobile.features.usage.UsageProviderKind
import si.goat.mobile.features.usage.UsageProviderSlice
import si.goat.mobile.features.usage.UsageResetCreditOption
import si.goat.mobile.features.usage.UsageResetCreditOutcome
import si.goat.mobile.features.usage.UsageResetCreditStatus
import si.goat.mobile.features.usage.UsageResetCredits
import si.goat.mobile.features.usage.UsageResolution
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageSpeedCost
import si.goat.mobile.features.usage.UsageWindowRequest

/**
 * Deterministic preview/demo store for Usage (`SettingsUsage`, `SettingsUsageAccount`, Fleet,
 * Remaining limits, reset credits, and scoped fleet/machine ledgers) used strictly by
 * [PreviewGoatCoreClient] for tests, previews, and headless evidence.
 *
 * Production launches use [UnboundGoatCoreClient], which returns `Unavailable` from
 * [GoatCoreClient] defaults and never fabricates usage numbers.
 */
internal class PreviewUsageStore(
    private val isOfflineProvider: () -> Boolean,
) {
    private var studioCreditsRemaining = 2
    private var cursorKeychainEnabled = false

    fun loadUsageSummary(
        window: UsageWindowRequest,
        environmentIds: Set<String>?,
    ): CoreValueResult<UsageSnapshotData> {
        if (isOfflineProvider()) {
            return CoreValueResult.Failure("Offline: could not reach usage hosts.", isUnavailable = true)
        }
        val allEnvs = buildEnvironments(window)
        val filtered = if (environmentIds == null) {
            allEnvs
        } else {
            allEnvs.filter { it.environmentId in environmentIds }
        }
        return CoreValueResult.Success(
            UsageSnapshotData(
                window = window,
                environments = filtered,
                peers = buildPeers(),
                fleetOverview = buildFleetOverview(),
            ),
        )
    }

    fun loadScopedUsageLedger(target: UsageScopedTarget): CoreValueResult<ScopedUsageLedgerData> {
        if (isOfflineProvider()) {
            return CoreValueResult.Failure("Offline: could not reach remote ledger.", isUnavailable = true)
        }
        val studioWindow = UsageWindowRequest(
            sinceDay = "2026-12-13",
            untilDay = "2026-12-19",
            timeZone = "UTC",
        )
        val machines = listOf(
            UsageMachineLedgerReport("node-studio", "Mac Studio", UsageMachineLedgerStatus.REPORTING, 2_820_000L, 18.40),
            UsageMachineLedgerReport("node-lidge", "lidge", UsageMachineLedgerStatus.REPORTING, 1_410_000L, 9.15),
            UsageMachineLedgerReport("node-mini", "Mac mini", UsageMachineLedgerStatus.UNREACHABLE),
        )
        return when (target) {
            UsageScopedTarget.Fleet -> {
                val summary = buildStudioEnvironment(studioWindow, scale = 1.5)
                CoreValueResult.Success(
                    ScopedUsageLedgerData(
                        status = ScopedLedgerResultStatus.READY,
                        viaHostLabel = "Mac Studio (Office)",
                        summary = summary,
                        machines = machines,
                        omittedMachines = 0,
                    ),
                )
            }
            is UsageScopedTarget.Machine -> {
                val report = machines.firstOrNull { it.nodeId == target.nodeId }
                val summary = if (report?.status == UsageMachineLedgerStatus.REPORTING) {
                    val scale = if (target.nodeId == "node-lidge") 0.5 else 1.0
                    buildStudioEnvironment(studioWindow, scale = scale).copy(
                        environmentId = target.nodeId,
                        label = target.name,
                    )
                } else {
                    null
                }
                CoreValueResult.Success(
                    ScopedUsageLedgerData(
                        status = ScopedLedgerResultStatus.READY,
                        viaHostLabel = "Mac Studio (Office)",
                        summary = summary,
                        machines = machines,
                    ),
                )
            }
        }
    }

    fun refreshUsageLimits(environmentIds: Set<String>?): CoreValueResult<UsageSnapshotData> {
        val window = UsageWindowRequest(
            sinceDay = "2026-12-13",
            untilDay = "2026-12-19",
            timeZone = "UTC",
        )
        return loadUsageSummary(window, environmentIds)
    }

    fun consumeResetCredit(
        environmentId: String,
        accountId: String,
        creditId: String?,
    ): CoreValueResult<UsageResetCreditOutcome> {
        if (isOfflineProvider()) {
            return CoreValueResult.Failure("Offline: could not redeem reset credit.", isUnavailable = true)
        }
        if (environmentId != "host-studio" || accountId.isBlank()) {
            return CoreValueResult.Success(UsageResetCreditOutcome(UsageResetCreditStatus.NOTHING_TO_RESET))
        }
        if (studioCreditsRemaining <= 0) {
            return CoreValueResult.Success(UsageResetCreditOutcome(UsageResetCreditStatus.NO_CREDIT))
        }
        studioCreditsRemaining -= 1
        return CoreValueResult.Success(
            UsageResetCreditOutcome(
                status = UsageResetCreditStatus.RESET,
                warning = creditId?.let { null },
            ),
        )
    }

    fun enableCursorKeychainUsage(environmentId: String): CoreActionResult {
        if (isOfflineProvider()) {
            return CoreActionResult.Unavailable("Offline: cannot update host settings.")
        }
        if (environmentId == "host-studio") {
            cursorKeychainEnabled = true
        }
        return CoreActionResult.Accepted
    }

    fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> {
        if (isOfflineProvider()) {
            return CoreValueResult.Failure("Offline: fleet unavailable.", isUnavailable = true)
        }
        return CoreValueResult.Success(buildFleetOverview())
    }

    private fun buildEnvironments(window: UsageWindowRequest): List<UsageEnvironmentSummary> {
        val studio = buildStudioEnvironment(window, scale = 1.0)
        val laptop = UsageEnvironmentSummary(
            environmentId = "host-laptop",
            label = "MacBook Pro (Travel)",
            localNodeId = "node-laptop",
            connected = false,
            enabled = true,
            hubEnabled = false,
            hasSummary = false,
            progress = UsageEnvironmentProgress(UsageEnvProgressKind.READY),
        )
        return listOf(studio, laptop)
    }

    private fun buildStudioEnvironment(
        window: UsageWindowRequest,
        scale: Double,
    ): UsageEnvironmentSummary {
        val allDays = generateDailySeries(untilDay = window.untilDay, scale = scale)
        val filteredDays = allDays.filter { it.day >= window.sinceDay && it.day <= window.untilDay }
        val hourly = if (window.resolution == UsageResolution.HOUR) {
            generateHourlySeries(window = window, scale = scale)
        } else {
            emptyList()
        }
        val totalTokens = filteredDays.sumOf { it.totalTokens }
        val costUsd = filteredDays.sumOf { it.costUsd }
        val sessions = filteredDays.sumOf { it.sessions }
        val codexTokens = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.CODEX }?.totalTokens ?: 0L
        }
        val codexCost = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.CODEX }?.costUsd ?: 0.0
        }
        val claudeTokens = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.CLAUDE }?.totalTokens ?: 0L
        }
        val claudeCost = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.CLAUDE }?.costUsd ?: 0.0
        }
        val geminiTokens = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.ANTIGRAVITY }?.totalTokens ?: 0L
        }
        val geminiCost = filteredDays.sumOf { d ->
            d.byProvider.firstOrNull { it.provider == UsageProviderKind.ANTIGRAVITY }?.costUsd ?: 0.0
        }
        val providers = listOfNotNull(
            UsageProviderSlice(UsageProviderKind.CODEX, codexTokens, codexCost, (sessions * 0.5).toInt())
                .takeIf { it.totalTokens > 0L },
            UsageProviderSlice(UsageProviderKind.CLAUDE, claudeTokens, claudeCost, (sessions * 0.35).toInt())
                .takeIf { it.totalTokens > 0L },
            UsageProviderSlice(UsageProviderKind.ANTIGRAVITY, geminiTokens, geminiCost, (sessions * 0.15).toInt())
                .takeIf { it.totalTokens > 0L },
        )
        val models = if (totalTokens > 0L) {
            listOf(
                UsageModelSummary("gpt-6.1-terra", "GPT-6.1 Terra", UsageProviderKind.CODEX, codexTokens, codexCost),
                UsageModelSummary(
                    "claude-opus-5-5",
                    "Claude Opus 5.5",
                    UsageProviderKind.CLAUDE,
                    claudeTokens,
                    claudeCost,
                ),
                UsageModelSummary(
                    "gemini-4-neon",
                    "Gemini 4 Neon",
                    UsageProviderKind.ANTIGRAVITY,
                    geminiTokens,
                    geminiCost,
                ),
            )
        } else {
            emptyList()
        }
        val cachedInput = (totalTokens * 0.64).roundToLong()
        val uncachedInput = (totalTokens * 0.21).roundToLong()
        val cacheWrite = (totalTokens * 0.06).roundToLong()
        val outputTokens = (totalTokens - cachedInput - uncachedInput).coerceAtLeast(0L)
        val reasoningTokens = (outputTokens * 0.38).roundToLong()
        return UsageEnvironmentSummary(
            environmentId = "host-studio",
            label = "Mac Studio (Office)",
            localNodeId = "node-studio",
            connected = true,
            enabled = true,
            hubEnabled = true,
            canReadDiagnostics = true,
            canManageProviders = true,
            hasSummary = true,
            totalTokens = totalTokens,
            costUsd = costUsd,
            cachedInputTokens = cachedInput,
            uncachedInputTokens = uncachedInput,
            cacheWriteTokens = cacheWrite,
            outputTokens = outputTokens,
            reasoningTokens = reasoningTokens,
            cacheSavingsUsd = costUsd * 0.58,
            sessions = sessions,
            recordCount = sessions * 6,
            unpricedShare = 0.04,
            categoryCost = UsageCategoryCost(
                inputUsd = costUsd * 0.26,
                cacheReadUsd = costUsd * 0.18,
                cacheWriteUsd = costUsd * 0.14,
                outputUsd = costUsd * 0.42,
            ),
            speedCost = UsageSpeedCost(
                standardUsd = costUsd * 0.78,
                fastUsd = costUsd * 0.17,
                ultrafastUsd = costUsd * 0.05,
            ),
            daily = filteredDays,
            hourly = hourly,
            providers = providers,
            models = models,
            limitGroups = buildStudioLimits(),
            configuredWidgetProviders = setOf(UsageProviderKind.CODEX, UsageProviderKind.CLAUDE),
            needsCursorKeychainEnable = !cursorKeychainEnabled,
            hasCursorAccount = cursorKeychainEnabled,
            externalUsageLinks = listOf(
                UsageExternalLink(
                    url = "https://chatgpt.com/#settings/Usage",
                    label = "ChatGPT shared usage",
                    accounts = listOf("alex@goat.si"),
                    message = "Open ChatGPT with the account you connected.",
                ),
            ),
            chatGptAccounts = listOf("alex@goat.si"),
        )
    }

    private fun generateDailySeries(untilDay: String, scale: Double): List<UsageDayBucket> {
        val anchor = runCatching { LocalDate.parse(untilDay) }.getOrElse { LocalDate.of(2026, 12, 19) }
        val pattern = listOf(
            Triple(410_000L, 2.60, 4),
            Triple(620_000L, 3.95, 6),
            Triple(280_000L, 1.75, 3),
            Triple(890_000L, 5.70, 8),
            Triple(540_000L, 3.40, 5),
            Triple(1_120_000L, 7.15, 10),
            Triple(740_000L, 4.80, 7),
            Triple(0L, 0.0, 0),
            Triple(490_000L, 3.10, 5),
            Triple(960_000L, 6.20, 9),
        )
        return (44 downTo 0).map { offset ->
            val date = anchor.minusDays(offset.toLong())
            val (baseTok, baseCost, baseSessions) = pattern[(44 - offset) % pattern.size]
            val tokens = (baseTok * scale).roundToLong()
            val cost = baseCost * scale
            val codexTok = (tokens * 0.50).roundToLong()
            val claudeTok = (tokens * 0.35).roundToLong()
            val geminiTok = (tokens - codexTok - claudeTok).coerceAtLeast(0L)
            UsageDayBucket(
                day = date.format(DateTimeFormatter.ISO_LOCAL_DATE),
                totalTokens = tokens,
                costUsd = cost,
                sessions = baseSessions,
                byProvider = if (tokens > 0L) {
                    listOf(
                        UsageProviderSlice(UsageProviderKind.CODEX, codexTok, cost * 0.48),
                        UsageProviderSlice(UsageProviderKind.CLAUDE, claudeTok, cost * 0.39),
                        UsageProviderSlice(UsageProviderKind.ANTIGRAVITY, geminiTok, cost * 0.13),
                    )
                } else {
                    emptyList()
                },
            )
        }
    }

    private fun generateHourlySeries(window: UsageWindowRequest, scale: Double): List<UsageHourlyBucket> {
        val zone = runCatching { ZoneId.of(window.timeZone) }.getOrElse { ZoneId.of("UTC") }
        val day = runCatching { LocalDate.parse(window.untilDay) }.getOrElse { LocalDate.of(2026, 12, 19) }
        val startOfDay = day.atStartOfDay(zone)
        val hourlyWeights = listOf(
            0L, 0L, 0L, 0L, 0L, 0L, 0L, 0L,
            45_000L, 120_000L, 195_000L, 160_000L, 70_000L, 110_000L, 215_000L, 145_000L,
            85_000L, 50_000L, 20_000L, 0L, 0L, 0L, 0L, 0L,
        )
        return hourlyWeights.mapIndexedNotNull { hour, raw ->
            if (raw <= 0L) return@mapIndexedNotNull null
            val instant: ZonedDateTime = startOfDay.plusHours(hour.toLong())
            val tokens = (raw * scale).roundToLong()
            val cost = tokens * 0.0000064
            val codexTok = (tokens * 0.55).roundToLong()
            val claudeTok = (tokens - codexTok).coerceAtLeast(0L)
            UsageHourlyBucket(
                hourIso = instant.toInstant().toString(),
                totalTokens = tokens,
                costUsd = cost,
                sessions = 1,
                byProvider = listOf(
                    UsageProviderSlice(UsageProviderKind.CODEX, codexTok, cost * 0.52),
                    UsageProviderSlice(UsageProviderKind.CLAUDE, claudeTok, cost * 0.48),
                ),
            )
        }
    }

    private fun buildStudioLimits(): List<UsageLimitGroup> {
        val observed = 1_797_645_000_000L // 2026-12-19T01:50:00Z
        val fiveHoursLater = observed + 3 * 3_600_000L + 15 * 60_000L
        val fourDaysLater = observed + 4 * 86_400_000L + 2 * 3_600_000L
        val codexSession = UsageLimitWindow(
            id = "codex-5h",
            label = "5-hour",
            kind = UsageLimitWindowKind.SESSION,
            usedPercent = if (studioCreditsRemaining < 2) 0.0 else 32.0,
            resetsAtEpochMs = fiveHoursLater,
            windowDurationMins = 300,
            restoresPercent = 100,
        )
        val codexWeekly = UsageLimitWindow(
            id = "codex-7d",
            label = "Weekly",
            kind = UsageLimitWindowKind.WEEKLY,
            usedPercent = 41.0,
            resetsAtEpochMs = fourDaysLater,
            windowDurationMins = 10_080,
        )
        val codexAccount = UsageLimitAccount(
            key = "codex:alex@goat.si",
            accountId = "acct-codex-1",
            environmentId = "host-studio",
            provider = UsageProviderKind.CODEX,
            displayName = "Alex Kim",
            email = "alex@goat.si",
            plan = "Pro",
            status = UsageLimitAccountStatus.READY,
            sourceLabel = "Mac Studio (Office)",
            environmentLabels = listOf("Mac Studio (Office)"),
            observedAtEpochMs = observed,
            windows = listOf(codexSession, codexWeekly),
            resetCredits = UsageResetCredits(
                bankedCount = studioCreditsRemaining,
                nextExpiresAtEpochMs = observed + 12 * 86_400_000L,
                canManageProviders = true,
                options = if (studioCreditsRemaining > 0) {
                    listOf(
                        UsageResetCreditOption(
                            creditId = "credit-5h",
                            label = "5-hour window",
                            remainingCount = studioCreditsRemaining,
                            expiresAtEpochMs = observed + 12 * 86_400_000L,
                            confirmDescription = "This uses 1 reset credit to clear the 5-hour Codex limit.",
                        ),
                    )
                } else {
                    emptyList()
                },
            ),
            accentHex = "#115EA6",
        )
        val claudeSession = UsageLimitWindow(
            id = "claude-5h",
            label = "5-hour",
            kind = UsageLimitWindowKind.SESSION,
            usedPercent = 92.0,
            resetsAtEpochMs = observed + 48 * 60_000L,
            windowDurationMins = 300,
        )
        val claudeWeekly = UsageLimitWindow(
            id = "claude-7d",
            label = "Weekly",
            kind = UsageLimitWindowKind.WEEKLY,
            usedPercent = 54.0,
            resetsAtEpochMs = observed + 3 * 86_400_000L,
            windowDurationMins = 10_080,
        )
        val claudeAccount = UsageLimitAccount(
            key = "claude:team@goat.si",
            accountId = "acct-claude-1",
            environmentId = "host-studio",
            provider = UsageProviderKind.CLAUDE,
            displayName = "Claude Max",
            email = "team@goat.si",
            plan = "Max 20x",
            status = UsageLimitAccountStatus.READY,
            sourceLabel = "Mac Studio (Office)",
            environmentLabels = listOf("Mac Studio (Office)"),
            zeroSpendCap = true,
            observedAtEpochMs = observed,
            windows = listOf(claudeSession, claudeWeekly),
            accentHex = "#99421C",
        )
        return listOf(
            UsageLimitGroup(
                id = "group-codex",
                provider = UsageProviderKind.CODEX,
                origin = UsageLimitOriginKind.POOL,
                title = "OpenAI Pool",
                detail = "Mac Studio (Office)",
                groupWindows = listOf(codexSession, codexWeekly),
                accounts = listOf(codexAccount),
            ),
            UsageLimitGroup(
                id = "group-claude",
                provider = UsageProviderKind.CLAUDE,
                origin = UsageLimitOriginKind.LOGIN,
                title = "Claude Code",
                detail = "Mac Studio (Office)",
                groupWindows = listOf(claudeSession, claudeWeekly),
                accounts = listOf(claudeAccount),
            ),
        )
    }

    private fun buildPeers(): List<UsagePeerMachine> = listOf(
        UsagePeerMachine(
            nodeId = "node-lidge",
            name = "lidge",
            viaEnvironmentId = "host-studio",
            online = true,
            limitGroups = listOf(
                UsageLimitGroup(
                    id = "peer-lidge-codex",
                    provider = UsageProviderKind.CODEX,
                    origin = UsageLimitOriginKind.LOGIN,
                    title = "Codex",
                    accounts = listOf(
                        UsageLimitAccount(
                            key = "peer:lidge:codex",
                            accountId = "acct-peer-1",
                            environmentId = "node-lidge",
                            provider = UsageProviderKind.CODEX,
                            displayName = "lidge-runner@goat.si",
                            email = "lidge-runner@goat.si",
                            status = UsageLimitAccountStatus.READY,
                            windows = listOf(
                                UsageLimitWindow(
                                    id = "peer-5h",
                                    label = "5-hour",
                                    kind = UsageLimitWindowKind.SESSION,
                                    usedPercent = 24.0,
                                    resetsAtEpochMs = 1_797_655_800_000L,
                                    windowDurationMins = 300,
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        ),
        UsagePeerMachine(
            nodeId = "node-mini",
            name = "Mac mini",
            viaEnvironmentId = "host-studio",
            online = false,
            stale = true,
        ),
    )

    private fun buildFleetOverview(): UsageFleetOverview = UsageFleetOverview(
        machines = listOf(
            UsageFleetMachine(
                id = "node-studio",
                environmentId = "host-studio",
                label = "Mac Studio (Office)",
                answering = true,
                connectionLabel = "Connected",
                subtitle = "Main computer · Direct LAN",
                threads = listOf(
                    UsageFleetThread(
                        threadId = "thread-1",
                        environmentId = "host-studio",
                        title = "Android Usage parity & charts",
                        state = UsageFleetThreadState.RUNNING,
                        agentLabel = "Codex",
                        subagentCount = 2,
                        provider = UsageProviderKind.CODEX,
                    ),
                    UsageFleetThread(
                        threadId = "thread-2",
                        environmentId = "host-studio",
                        title = "Approve relay key rotation",
                        state = UsageFleetThreadState.ATTENTION,
                        agentLabel = "Claude Code",
                        provider = UsageProviderKind.CLAUDE,
                    ),
                ),
            ),
            UsageFleetMachine(
                id = "node-lidge",
                environmentId = null,
                label = "lidge",
                answering = true,
                connectionLabel = "Connected",
                subtitle = "Linux build host",
                threads = emptyList(),
            ),
            UsageFleetMachine(
                id = "node-laptop",
                environmentId = "host-laptop",
                label = "MacBook Pro (Travel)",
                answering = false,
                connectionLabel = "Offline",
                subtitle = "Last seen 2h ago",
            ),
        ),
        cloudRuns = listOf(
            UsageFleetCloudRun(
                id = "cloud-run-1",
                threadId = "thread-1",
                environmentId = "host-studio",
                providerLabel = "Codex Cloud",
                title = "Run full Android unit test suite",
                statusLabel = "Running",
                holderLabel = "cloud-west-2",
                launcherLabel = "Mac Studio (Office)",
                isRunning = true,
            ),
        ),
    )
}
