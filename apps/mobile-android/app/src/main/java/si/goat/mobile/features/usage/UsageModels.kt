package si.goat.mobile.features.usage

/**
 * Domain models for Usage (`SettingsUsage`, `SettingsUsageAccount`), Fleet overview,
 * subscription limits, scoped fleet/machine ledgers, and the home-screen usage widget.
 *
 * Mirrors RN `apps/mobile/src/features/usage/`, `packages/contracts/src/usage.ts`,
 * `packages/contracts/src/providerUsageLimits.ts`, and iOS PR #6557 `UsageModels.swift`.
 */

enum class UsageTab(val paramValue: String, val label: String) {
    FLEET("fleet", "Fleet"),
    LIMITS("limits", "Remaining"),
    USAGE("usage", "Tokens & cost"),
    ;

    companion object {
        fun fromParam(raw: String?): UsageTab? = when (raw?.trim()?.lowercase()) {
            "fleet" -> FLEET
            "limits" -> LIMITS
            "usage" -> USAGE
            else -> null
        }
    }
}

enum class UsageRange(
    val id: String,
    val label: String,
    val accessibilityLabel: String,
) {
    DAY_1("1d", "1D", "Today, by hour"),
    DAYS_7("7d", "7D", "Past 7 days"),
    DAYS_30("30d", "30D", "Past 30 days"),
    ALL("all", "All", "All time"),
}

enum class UsageMetric(val id: String, val label: String) {
    TOKENS("tokens", "Tokens"),
    COST("cost", "Cost"),
}

enum class UsageChartKind(val id: String, val label: String) {
    LINE("line", "Line"),
    BAR("bar", "Bar"),
}

enum class UsageLongRangeView(val id: String, val label: String) {
    HEATMAP("heatmap", "Heatmap"),
    CHART("chart", "Chart"),
}

enum class UsageResolution(val wireName: String) {
    DAY("day"),
    HOUR("hour"),
}

data class UsageWindowRequest(
    val sinceDay: String,
    val untilDay: String,
    val timeZone: String,
    val resolution: UsageResolution = UsageResolution.DAY,
    val sinceTimeIso: String? = null,
    val untilTimeIso: String? = null,
)

/**
 * Canonical provider display & chart stacking order from RN `usageProviders.ts:4-14`
 * and iOS PR #6557 `UsageModels.swift`.
 */
enum class UsageProviderKind(
    val id: String,
    val label: String,
    val widgetLabel: String = label,
) {
    CODEX("codex", "Codex", "Codex"),
    CLAUDE("claude", "Claude Code", "Claude"),
    GROK("grok", "Grok"),
    CURSOR("cursor", "Cursor"),
    OPENCODE("opencode", "OpenCode"),
    ANTIGRAVITY("antigravity", "Antigravity"),
    PI("pi", "Pi"),
    OMO("omo", "Omo"),
    MUSE("muse", "Muse"),
    ;

    companion object {
        val displayOrder: List<UsageProviderKind> = entries

        fun fromId(raw: String?): UsageProviderKind? = when (raw?.trim()?.lowercase()) {
            "codex", "openai", "openai-codex" -> CODEX
            "claude", "claudeagent", "claude-agent", "claude_agent", "anthropic" -> CLAUDE
            "grok", "xai" -> GROK
            "cursor" -> CURSOR
            "opencode" -> OPENCODE
            "antigravity", "gemini", "google" -> ANTIGRAVITY
            "pi" -> PI
            "omo" -> OMO
            "muse" -> MUSE
            else -> null
        }
    }
}

data class UsageProviderSlice(
    val provider: UsageProviderKind,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int = 0,
)

data class UsageDayBucket(
    val day: String,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int = 0,
    val byProvider: List<UsageProviderSlice> = emptyList(),
)

data class UsageHourlyBucket(
    val hourIso: String,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int = 0,
    val byProvider: List<UsageProviderSlice> = emptyList(),
)

data class UsageModelSummary(
    val modelId: String,
    val displayName: String,
    val provider: UsageProviderKind,
    val totalTokens: Long,
    val costUsd: Double?,
    val hasDailyBuckets: Boolean = true,
)

data class UsageCategoryCost(
    val inputUsd: Double = 0.0,
    val cacheReadUsd: Double = 0.0,
    val cacheWriteUsd: Double = 0.0,
    val outputUsd: Double = 0.0,
) {
    val splitTotalUsd: Double
        get() = inputUsd + cacheReadUsd + cacheWriteUsd + outputUsd

    fun unsplitUsd(totalCostUsd: Double): Double =
        (totalCostUsd - splitTotalUsd).coerceAtLeast(0.0)
}

data class UsageSpeedCost(
    val standardUsd: Double = 0.0,
    val fastUsd: Double = 0.0,
    val ultrafastUsd: Double = 0.0,
) {
    val premiumUsd: Double
        get() = fastUsd + ultrafastUsd

    fun resolvedStandardUsd(totalCostUsd: Double): Double =
        if (standardUsd > 0.0) standardUsd else (totalCostUsd - premiumUsd).coerceAtLeast(0.0)
}

enum class UsageContractMismatchDirection {
    SERVER_OLDER,
    CLIENT_OLDER,
}

enum class UsageEnvProgressKind {
    LOADING,
    STALE,
    PARTWAY,
    READY,
}

data class UsageEnvironmentProgress(
    val kind: UsageEnvProgressKind = UsageEnvProgressKind.READY,
    val updatingProviders: List<String> = emptyList(),
)

data class UsageExternalLink(
    val url: String,
    val label: String,
    val accounts: List<String> = emptyList(),
    val message: String? = null,
)

data class UsageLimitWindow(
    val id: String,
    val label: String,
    val kind: UsageLimitWindowKind = UsageLimitWindowKind.OTHER,
    val usedPercent: Double,
    val resetsAtEpochMs: Long? = null,
    val windowDurationMins: Int? = null,
    val restoresPercent: Int? = null,
) {
    val remainingPercent: Int
        get() = (100.0 - usedPercent.coerceIn(0.0, 100.0)).let { kotlin.math.round(it).toInt().coerceIn(0, 100) }
}

enum class UsageLimitWindowKind(val wireName: String) {
    SESSION("session"),
    WEEKLY("weekly"),
    OTHER("other"),
}

enum class UsageLimitAccountStatus(val label: String) {
    READY("Ready"),
    BLOCKED("Blocked"),
    UNKNOWN("No reading"),
    PAUSED("Paused"),
    REAUTH("Sign in again"),
}

enum class UsageLimitOriginKind(val label: String) {
    POOL("Shared pool"),
    LOGIN("Direct login"),
    PROXY("Proxy"),
}

data class UsageResetCreditOption(
    val creditId: String,
    val label: String,
    val remainingCount: Int,
    val expiresAtEpochMs: Long? = null,
    val confirmDescription: String,
)

data class UsageResetCredits(
    val bankedCount: Int,
    val nextExpiresAtEpochMs: Long? = null,
    val canManageProviders: Boolean = true,
    val unsupportedReason: String? = null,
    val options: List<UsageResetCreditOption> = emptyList(),
)

data class UsageLimitAccount(
    val key: String,
    val accountId: String,
    val environmentId: String,
    val provider: UsageProviderKind,
    val displayName: String,
    val email: String? = null,
    val plan: String? = null,
    val status: UsageLimitAccountStatus = UsageLimitAccountStatus.READY,
    val blockedUntilEpochMs: Long? = null,
    val note: String? = null,
    val alsoVia: List<String> = emptyList(),
    val sourceLabel: String = "",
    val environmentLabels: List<String> = emptyList(),
    val zeroSpendCap: Boolean = false,
    val observedAtEpochMs: Long = 0L,
    val aggregated: Boolean = true,
    val windows: List<UsageLimitWindow> = emptyList(),
    val resetCredits: UsageResetCredits? = null,
    val accentHex: String? = null,
)

data class UsageLimitGroup(
    val id: String,
    val provider: UsageProviderKind,
    val origin: UsageLimitOriginKind,
    val title: String,
    val detail: String? = null,
    val openCodexReadings: String? = null,
    val unreadableReason: String? = null,
    val poolBlocks: List<String> = emptyList(),
    val groupWindows: List<UsageLimitWindow> = emptyList(),
    val accounts: List<UsageLimitAccount> = emptyList(),
)

data class UsageEnvironmentSummary(
    val environmentId: String,
    val label: String,
    val localNodeId: String? = null,
    val connected: Boolean = true,
    val enabled: Boolean = true,
    val hubEnabled: Boolean = false,
    val canReadDiagnostics: Boolean = true,
    val canManageProviders: Boolean = true,
    val contractMismatch: UsageContractMismatchDirection? = null,
    val errorMessage: String? = null,
    val hasSummary: Boolean = true,
    val isThreadSnapshotOnly: Boolean = false,
    val progress: UsageEnvironmentProgress = UsageEnvironmentProgress(),
    val totalTokens: Long = 0L,
    val costUsd: Double = 0.0,
    val cachedInputTokens: Long = 0L,
    val uncachedInputTokens: Long = 0L,
    val cacheWriteTokens: Long = 0L,
    val outputTokens: Long = 0L,
    val reasoningTokens: Long = 0L,
    val cacheSavingsUsd: Double = 0.0,
    val sessions: Int = 0,
    val recordCount: Int = 0,
    val unpricedShare: Double = 0.0,
    val categoryCost: UsageCategoryCost = UsageCategoryCost(),
    val speedCost: UsageSpeedCost = UsageSpeedCost(),
    val daily: List<UsageDayBucket> = emptyList(),
    val hourly: List<UsageHourlyBucket> = emptyList(),
    val providers: List<UsageProviderSlice> = emptyList(),
    val models: List<UsageModelSummary> = emptyList(),
    val limitGroups: List<UsageLimitGroup> = emptyList(),
    val configuredWidgetProviders: Set<UsageProviderKind> = emptySet(),
    val needsCursorKeychainEnable: Boolean = false,
    val hasCursorAccount: Boolean = false,
    val sharedTranscriptSource: String? = null,
    val sourceMessages: List<String> = emptyList(),
    val externalUsageLinks: List<UsageExternalLink> = emptyList(),
    val chatGptAccounts: List<String> = emptyList(),
)

data class UsagePeerMachine(
    val nodeId: String,
    val name: String,
    val viaEnvironmentId: String,
    val online: Boolean,
    val stale: Boolean = false,
    val limitGroups: List<UsageLimitGroup> = emptyList(),
) {
    /** True when this peer reports at least one actual subscription limit window reading (iOS seq 847 parity). */
    val hasLimitReadings: Boolean
        get() = limitGroups.any { group ->
            group.accounts.any { it.windows.isNotEmpty() } || group.groupWindows.isNotEmpty()
        }
}

data class UsageFleetThread(
    val threadId: String,
    val environmentId: String?,
    val title: String,
    val state: UsageFleetThreadState,
    val agentLabel: String,
    val subagentCount: Int = 0,
    val provider: UsageProviderKind = UsageProviderKind.CODEX,
)

enum class UsageFleetThreadState(val label: String) {
    RUNNING("Running"),
    ATTENTION("Needs you"),
    REPORTED("Reported"),
}

data class UsageFleetCloudRun(
    val id: String,
    val threadId: String?,
    val environmentId: String?,
    val providerLabel: String,
    val title: String,
    val statusLabel: String,
    val holderLabel: String,
    val launcherLabel: String,
    val isRunning: Boolean,
)

data class UsageFleetMachine(
    val id: String,
    val environmentId: String?,
    val label: String,
    val answering: Boolean,
    val connectionLabel: String,
    val subtitle: String? = null,
    val threads: List<UsageFleetThread> = emptyList(),
    val idleBillingOwner: String? = null,
    /** Running threads the machine counts that this phone has no card for. */
    val notLoadedCount: Int = 0,
) {
    val runningCount: Int get() = threads.count { it.state == UsageFleetThreadState.RUNNING } + notLoadedCount
    val attentionCount: Int get() = threads.count { it.state == UsageFleetThreadState.ATTENTION }
    val isBusy: Boolean get() = threads.isNotEmpty() || notLoadedCount > 0
}

data class UsageHubAccessNotice(
    val environmentId: String,
    val environmentLabel: String,
    val message: String,
)

data class UsageFleetOverview(
    val machines: List<UsageFleetMachine> = emptyList(),
    val cloudRuns: List<UsageFleetCloudRun> = emptyList(),
    val hubNotices: List<UsageHubAccessNotice> = emptyList(),
    val sshLaunchCount: Int = 0,
    val checkingRemoteHosts: Boolean = false,
) {
    val runningTotal: Int get() = machines.sumOf { it.runningCount } + cloudRuns.count { it.isRunning }
    val attentionTotal: Int get() = machines.sumOf { it.attentionCount }
    val machineCount: Int get() = machines.size
    val disconnectedCount: Int get() = machines.count { !it.answering }
    val answeringCount: Int get() = machines.count { it.answering }
}

data class UsageSnapshotData(
    val window: UsageWindowRequest,
    val environments: List<UsageEnvironmentSummary> = emptyList(),
    val peers: List<UsagePeerMachine> = emptyList(),
    val limitNotices: List<String> = emptyList(),
    val limitRefreshFailedLabels: List<String> = emptyList(),
    val fleetOverview: UsageFleetOverview = UsageFleetOverview(),
)

sealed interface UsageScopedTarget {
    data object Fleet : UsageScopedTarget
    data class Machine(val nodeId: String, val name: String) : UsageScopedTarget
}

enum class UsageMachineLedgerStatus {
    REPORTING,
    UNREACHABLE,
    UNSUPPORTED,
}

data class UsageMachineLedgerReport(
    val nodeId: String,
    val name: String,
    val status: UsageMachineLedgerStatus,
    val totalTokens: Long? = null,
    val costUsd: Double? = null,
)

enum class ScopedLedgerResultStatus {
    READY,
    UNSUPPORTED,
    FAILED,
}

data class ScopedUsageLedgerData(
    val status: ScopedLedgerResultStatus,
    val viaHostLabel: String,
    val summary: UsageEnvironmentSummary? = null,
    val machines: List<UsageMachineLedgerReport> = emptyList(),
    val omittedMachines: Int = 0,
)

enum class UsageResetCreditStatus(val message: String) {
    RESET("Reset applied. Your windows have cleared."),
    NOTHING_TO_RESET("Nothing to reset right now."),
    NO_CREDIT("No reset credit left."),
    ALREADY_REDEEMED("That credit was already redeemed."),
}

data class UsageResetCreditOutcome(
    val status: UsageResetCreditStatus,
    val warning: String? = null,
)
