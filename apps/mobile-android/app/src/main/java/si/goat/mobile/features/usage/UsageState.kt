package si.goat.mobile.features.usage

import androidx.compose.runtime.Immutable
import java.util.Locale
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.log10
import kotlin.math.pow

/** Time window selectable on the Usage Tokens & Cost screen. */
enum class UsageRange(
    val id: String,
    val label: String,
    val accessibilityLabel: String,
) {
    DAYS_7(id = "7d", label = "7d", accessibilityLabel = "Past 7 days"),
    DAYS_30(id = "30d", label = "30d", accessibilityLabel = "Past 30 days"),
    ALL(id = "all", label = "All", accessibilityLabel = "All time"),
}

/**
 * Canonical section order enforcing DESIGN.md §1.3 `PHIL-07` (Data Before Lists):
 * range selector & fleet status -> overview metric tiles -> monochrome daily tokens chart
 * -> model breakdown -> `By machine` list strictly at the very bottom.
 */
enum class UsageSectionKind {
    RANGE_AND_FLEET_STATUS,
    OVERVIEW_METRICS,
    DAILY_TOKENS_CHART,
    MODEL_BREAKDOWN,
    BY_MACHINE,
}

enum class UsageMachineStatus {
    REPORTING,
    UNREACHABLE,
    UNSUPPORTED,
}

@Immutable
data class UsageFleetStatus(
    val reportingCount: Int,
    val totalMachines: Int,
    val unreachableCount: Int = 0,
    val unsupportedCount: Int = 0,
    val isOffline: Boolean = false,
    val viaHostLabel: String? = null,
    val updatedLabel: String? = null,
) {
    val unavailableCount: Int
        get() = (unreachableCount + unsupportedCount).coerceAtLeast(0)

    val hasDegradedMachines: Boolean
        get() = isOffline || unavailableCount > 0

    /** Single-line summary surfaced directly beneath the range selector, even on empty ledgers. */
    fun summaryLine(): String {
        val viaSuffix = viaHostLabel?.takeIf { it.isNotBlank() }?.let { " · $it" }.orEmpty()
        return when {
            isOffline && totalMachines == 0 -> "Offline · No cached machines"
            isOffline -> "Offline · $reportingCount of $totalMachines machines cached$viaSuffix"
            totalMachines <= 0 -> "No machines connected"
            unavailableCount > 0 ->
                "$reportingCount of $totalMachines machines reporting · $unavailableCount unavailable$viaSuffix"
            totalMachines == 1 && reportingCount == 1 -> "1 machine reporting$viaSuffix"
            else -> "$reportingCount of $totalMachines machines reporting$viaSuffix"
        }
    }
}

@Immutable
data class UsageDailyBucket(
    val dayIso: String,
    val label: String,
    val totalTokens: Long,
    val costUsd: Double,
    val sessions: Int = 0,
)

@Immutable
data class UsageModelBreakdown(
    val modelId: String,
    val displayName: String,
    val providerName: String,
    val totalTokens: Long,
    val costUsd: Double?,
    val tokenShare: Double,
)

@Immutable
data class UsageMachineBreakdown(
    val nodeId: String,
    val name: String,
    val status: UsageMachineStatus,
    val totalTokens: Long?,
    val costUsd: Double?,
    val statusDetail: String? = null,
) {
    fun secondaryStatusLine(): String = when (status) {
        UsageMachineStatus.REPORTING -> costUsd?.let(UsageFormatting::formatUsd) ?: "Unpriced"
        UsageMachineStatus.UNREACHABLE ->
            statusDetail?.takeIf { it.isNotBlank() } ?: "Offline or asleep"
        UsageMachineStatus.UNSUPPORTED ->
            statusDetail?.takeIf { it.isNotBlank() } ?: "Update GOAT to share usage"
    }
}

/**
 * Aggregated Usage ledger snapshot for a [UsageRange].
 *
 * Intentionally omits `@Immutable` because it holds standard Kotlin [List] properties.
 */
data class UsageLedgerSnapshot(
    val range: UsageRange,
    val fleetStatus: UsageFleetStatus,
    val totalTokens: Long,
    val costUsd: Double,
    val cachedInputTokens: Long,
    val cacheSavingsUsd: Double,
    val activeSessions: Int,
    val dailyBuckets: List<UsageDailyBucket>,
    val models: List<UsageModelBreakdown>,
    val machines: List<UsageMachineBreakdown>,
) {
    val isEmptyLedger: Boolean
        get() = totalTokens <= 0L &&
            dailyBuckets.all { it.totalTokens <= 0L } &&
            models.isEmpty()

    /** Bounded chart series (max 31 columns) so long histories never collapse. */
    val chartBuckets: List<UsageDailyBucket>
        get() = UsageChartMath.aggregateBuckets(dailyBuckets)

    val peakDailyTokens: Long
        get() = chartBuckets.maxOfOrNull { it.totalTokens } ?: 0L

    val activeDayCount: Int
        get() = dailyBuckets.count { it.totalTokens > 0L }

    val averageTokensPerActiveDay: Long
        get() = if (activeDayCount == 0) 0L else totalTokens / activeDayCount

    val cachedInputRatio: Double
        get() = if (totalTokens <= 0L) 0.0 else (cachedInputTokens.toDouble() / totalTokens.toDouble()).coerceIn(0.0, 1.0)

    val sortedModels: List<UsageModelBreakdown>
        get() = models.sortedWith(
            compareByDescending<UsageModelBreakdown> { it.totalTokens }
                .thenByDescending { it.costUsd ?: -1.0 }
                .thenBy { it.displayName },
        )
}

sealed interface UsageLoadState {
    data object Idle : UsageLoadState

    data object Loading : UsageLoadState

    data class Loaded(val snapshot: UsageLedgerSnapshot) : UsageLoadState

    data class Failed(
        val message: String,
        val previousSnapshot: UsageLedgerSnapshot? = null,
    ) : UsageLoadState
}

/** Presentation state exposed by [UsageViewModel]. */
data class UsageUiState(
    val selectedRange: UsageRange = UsageRange.DAYS_7,
    val loadState: UsageLoadState = UsageLoadState.Idle,
    val isRefreshing: Boolean = false,
    val selectedDayIso: String? = null,
    val selectedMachineId: String? = null,
    val selectedMachineLabel: String? = null,
    val fleetStatusFallback: UsageFleetStatus = UsageFleetStatus(
        reportingCount = 0,
        totalMachines = 0,
    ),
) {
    val currentSnapshot: UsageLedgerSnapshot?
        get() = when (val current = loadState) {
            is UsageLoadState.Loaded -> current.snapshot
            is UsageLoadState.Failed -> current.previousSnapshot
            UsageLoadState.Idle, UsageLoadState.Loading -> null
        }

    val fleetStatus: UsageFleetStatus
        get() = currentSnapshot?.fleetStatus ?: fleetStatusFallback

    val isEmptyLedger: Boolean
        get() = currentSnapshot?.isEmptyLedger == true

    val selectedBucket: UsageDailyBucket?
        get() {
            val iso = selectedDayIso ?: return null
            return currentSnapshot?.chartBuckets?.firstOrNull { it.dayIso == iso }
        }

    /**
     * Always resolves to a non-null display label whenever [selectedMachineId] is active,
     * even if a filtered or failed response omits the machine from [UsageLedgerSnapshot.machines].
     */
    val activeMachineFilterLabel: String?
        get() {
            val id = selectedMachineId ?: return null
            val fromSnapshot = currentSnapshot?.machines?.firstOrNull { it.nodeId == id }?.name
            return fromSnapshot?.takeIf { it.isNotBlank() }
                ?: selectedMachineLabel?.takeIf { it.isNotBlank() }
                ?: id
        }

    /**
     * Ordered sections to render, guaranteed to obey DESIGN.md §1.3 `PHIL-07`:
     * - [UsageSectionKind.RANGE_AND_FLEET_STATUS] is ALWAYS first (including on empty ledgers).
     * - Overview metrics, daily chart, and model breakdown precede variable-length lists.
     * - [UsageSectionKind.BY_MACHINE] is strictly LAST whenever machines exist.
     */
    val renderedSections: List<UsageSectionKind>
        get() {
            val sections = mutableListOf(UsageSectionKind.RANGE_AND_FLEET_STATUS)
            val snapshot = currentSnapshot ?: return sections
            if (!snapshot.isEmptyLedger) {
                sections += UsageSectionKind.OVERVIEW_METRICS
                sections += UsageSectionKind.DAILY_TOKENS_CHART
                if (snapshot.models.isNotEmpty()) {
                    sections += UsageSectionKind.MODEL_BREAKDOWN
                }
            }
            if (snapshot.machines.isNotEmpty()) {
                sections += UsageSectionKind.BY_MACHINE
            }
            return sections
        }
}

/** Repository seam plugged into [UsageViewModel] (live Rust/Pen host or test double). */
interface UsageLedgerRepository {
    suspend fun loadUsage(
        range: UsageRange,
        machineId: String? = null,
    ): Result<UsageLedgerSnapshot>
}

/** Pure math helpers for the monochrome interactive daily tokens bar chart. */
object UsageChartMath {
    const val DEFAULT_MAX_COLUMNS = 31

    /**
     * Bounds long daily series (e.g. 120d / 365d on `All`) into at most [maxColumns] contiguous
     * period buckets, grouping backward from the newest day (matching RN `usageChartData.ts`)
     * so the most recent period is always a full bucket while preserving exact token, cost,
     * and session sums.
     */
    fun aggregateBuckets(
        buckets: List<UsageDailyBucket>,
        maxColumns: Int = DEFAULT_MAX_COLUMNS,
    ): List<UsageDailyBucket> {
        if (maxColumns <= 0 || buckets.size <= maxColumns) return buckets
        val groupSize = ceil(buckets.size.toDouble() / maxColumns.toDouble()).toInt().coerceAtLeast(1)
        val chunks = mutableListOf<List<UsageDailyBucket>>()
        var end = buckets.size
        while (end > 0) {
            val start = (end - groupSize).coerceAtLeast(0)
            chunks += buckets.subList(start, end)
            end = start
        }
        chunks.reverse()
        return chunks.map { chunk ->
            if (chunk.size == 1) {
                chunk.first()
            } else {
                val first = chunk.first()
                val last = chunk.last()
                UsageDailyBucket(
                    dayIso = "${first.dayIso}..${last.dayIso}",
                    label = "${first.label}–${last.label}",
                    totalTokens = chunk.sumOf { it.totalTokens },
                    costUsd = chunk.sumOf { it.costUsd },
                    sessions = chunk.sumOf { it.sessions },
                )
            }
        }
    }

    fun niceScaleMax(peak: Long): Long {
        if (peak <= 0L) return 0L
        val rawStep = peak.toDouble() / 2.0
        val mag = 10.0.pow(floor(log10(rawStep)))
        val norm = rawStep / mag
        val step = (
            when {
                norm > 5.0 -> 10.0
                norm > 2.0 -> 5.0
                norm > 1.0 -> 2.0
                else -> 1.0
            }
            ) * mag
        return (ceil(peak.toDouble() / step) * step).toLong().coerceAtLeast(peak)
    }
}

/** Deterministic tabular-numeral formatters mirroring `@goat2/shared/usageFormat`. */
object UsageFormatting {
    fun formatTokens(tokens: Long): String {
        val safe = tokens.coerceAtLeast(0L)
        return when {
            safe >= 1_000_000_000L -> String.format(Locale.US, "%.2fB", safe / 1_000_000_000.0)
            safe >= 1_000_000L -> String.format(Locale.US, "%.2fM", safe / 1_000_000.0)
            safe >= 10_000L -> String.format(Locale.US, "%.1fK", safe / 1_000.0)
            safe >= 1_000L -> String.format(Locale.US, "%.2fK", safe / 1_000.0)
            else -> safe.toString()
        }
    }

    fun formatUsd(usd: Double): String {
        val safe = if (usd.isFinite() && usd > 0.0) usd else 0.0
        return when {
            safe >= 1_000.0 -> String.format(Locale.US, "$%,.0f", safe)
            else -> String.format(Locale.US, "$%.2f", safe)
        }
    }

    fun formatPercent(share: Double): String {
        val clamped = if (share.isFinite()) share.coerceIn(0.0, 1.0) else 0.0
        val pct = clamped * 100.0
        return when {
            pct <= 0.0 -> "0%"
            pct < 1.0 -> "<1%"
            else -> String.format(Locale.US, "%.0f%%", pct)
        }
    }

    fun formatCount(count: Int): String = String.format(Locale.US, "%,d", count.coerceAtLeast(0))
}

/** Deterministic fixture repository for Compose previews and dev harness verification. */
object PreviewUsageLedgerRepository : UsageLedgerRepository {
    override suspend fun loadUsage(
        range: UsageRange,
        machineId: String?,
    ): Result<UsageLedgerSnapshot> {
        val scale = when (range) {
            UsageRange.DAYS_7 -> 1
            UsageRange.DAYS_30 -> 4
            UsageRange.ALL -> 11
        }
        val baseBuckets = listOf(
            UsageDailyBucket("2026-12-13", "Dec 13", 310_000L * scale, 1.95 * scale, 3 * scale),
            UsageDailyBucket("2026-12-14", "Dec 14", 490_000L * scale, 3.10 * scale, 4 * scale),
            UsageDailyBucket("2026-12-15", "Dec 15", 220_000L * scale, 1.40 * scale, 2 * scale),
            UsageDailyBucket("2026-12-16", "Dec 16", 680_000L * scale, 4.25 * scale, 6 * scale),
            UsageDailyBucket("2026-12-17", "Dec 17", 540_000L * scale, 3.35 * scale, 5 * scale),
            UsageDailyBucket("2026-12-18", "Dec 18", 890_000L * scale, 5.60 * scale, 7 * scale),
            UsageDailyBucket("2026-12-19", "Dec 19", 610_000L * scale, 3.85 * scale, 5 * scale),
        )
        val machines = listOf(
            UsageMachineBreakdown(
                nodeId = "mac-studio",
                name = "Mac Studio",
                status = UsageMachineStatus.REPORTING,
                totalTokens = 2_390_000L * scale,
                costUsd = 14.90 * scale,
            ),
            UsageMachineBreakdown(
                nodeId = "lidge",
                name = "lidge",
                status = UsageMachineStatus.REPORTING,
                totalTokens = 1_350_000L * scale,
                costUsd = 8.60 * scale,
            ),
            UsageMachineBreakdown(
                nodeId = "macmini-ts",
                name = "Mac mini",
                status = UsageMachineStatus.UNREACHABLE,
                totalTokens = null,
                costUsd = null,
                statusDetail = "Offline or asleep",
            ),
        )
        val machineFactor = when (machineId) {
            "mac-studio" -> 0.64
            "lidge" -> 0.36
            else -> 1.0
        }
        val buckets = baseBuckets.map { bucket ->
            bucket.copy(
                totalTokens = (bucket.totalTokens * machineFactor).toLong(),
                costUsd = bucket.costUsd * machineFactor,
            )
        }
        val totalTokens = buckets.sumOf { it.totalTokens }
        val costUsd = buckets.sumOf { it.costUsd }
        val models = listOf(
            UsageModelBreakdown(
                modelId = "claude-sonnet-4",
                displayName = "Claude Sonnet 4",
                providerName = "Anthropic",
                totalTokens = (totalTokens * 0.56).toLong(),
                costUsd = costUsd * 0.58,
                tokenShare = 0.56,
            ),
            UsageModelBreakdown(
                modelId = "gpt-6.3-astra",
                displayName = "GPT-6.3 Astra",
                providerName = "OpenAI",
                totalTokens = (totalTokens * 0.31).toLong(),
                costUsd = costUsd * 0.30,
                tokenShare = 0.31,
            ),
            UsageModelBreakdown(
                modelId = "gemini-4-neon",
                displayName = "Gemini 4 Neon",
                providerName = "Google",
                totalTokens = (totalTokens * 0.13).toLong(),
                costUsd = costUsd * 0.12,
                tokenShare = 0.13,
            ),
        )
        return Result.success(
            UsageLedgerSnapshot(
                range = range,
                fleetStatus = UsageFleetStatus(
                    reportingCount = 2,
                    totalMachines = 3,
                    unreachableCount = 1,
                    viaHostLabel = "Mac Studio",
                ),
                totalTokens = totalTokens,
                costUsd = costUsd,
                cachedInputTokens = (totalTokens * 0.68).toLong(),
                cacheSavingsUsd = costUsd * 0.54,
                activeSessions = buckets.sumOf { it.sessions },
                dailyBuckets = buckets,
                models = models,
                machines = machines,
            ),
        )
    }
}
