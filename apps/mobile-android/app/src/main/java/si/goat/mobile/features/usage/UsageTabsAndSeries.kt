package si.goat.mobile.features.usage

import java.time.LocalDate
import java.time.ZoneId
import kotlin.math.abs
import si.goat.mobile.core.UsageCategoryCost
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
import si.goat.mobile.core.UsagePeerMachine
import si.goat.mobile.core.UsageProviderKind
import si.goat.mobile.core.UsageProviderSlice
import si.goat.mobile.core.UsageRange
import si.goat.mobile.core.UsageResolution
import si.goat.mobile.core.UsageSpeedCost
import si.goat.mobile.core.UsageTab
import si.goat.mobile.core.UsageWindowRequest

/** True when paired environments alone warrant the Fleet tab (mirrors RN `usageTabs.ts:26-33`). */
fun pairedFleetVisible(environments: List<UsageEnvironmentSummary>): Boolean {
    var reached = 0
    for (env in environments) {
        if (env.connected && env.hubEnabled) return true
        if (env.enabled || env.connected) reached += 1
    }
    return reached > 1
}

/** True when either paired environments or discovered mesh peers make Fleet visible. */
fun showsFleetTab(
    environments: List<UsageEnvironmentSummary>,
    peers: List<UsagePeerMachine>,
): Boolean = pairedFleetVisible(environments) || peers.isNotEmpty()

/**
 * Resolves the active Usage tab (RN `usageTabs.ts:43-56` + `UsageRouteScreen.tsx:149-154`):
 * passes `"limits"` when `!pairedFleetVisible` so late peers never yank the user from Remaining to Fleet.
 */
fun resolveUsageTab(
    choice: UsageTab?,
    param: String?,
    pairedFleetVisible: Boolean,
    fleetVisible: Boolean,
): UsageTab {
    val effectiveParam = param ?: if (pairedFleetVisible) null else UsageTab.LIMITS.paramValue
    val wanted = choice ?: UsageTab.fromParam(effectiveParam)
    return when (wanted) {
        UsageTab.USAGE -> UsageTab.USAGE
        UsageTab.LIMITS -> UsageTab.LIMITS
        UsageTab.FLEET, null -> if (fleetVisible) UsageTab.FLEET else UsageTab.LIMITS
    }
}

/**
 * Toggles [id] in the environment filter set, collapsing back to `null` ("all environments")
 * once every known environment is selected (RN `usageEnvironmentSelection.ts:4-16`).
 */
fun toggleUsageEnvironment(
    selected: Set<String>?,
    environments: List<UsageEnvironmentSummary>,
    id: String,
): Set<String>? {
    val ids = environments.map { it.environmentId }
    val next = ids.filterTo(LinkedHashSet()) { envId -> selected == null || envId in selected }
    if (id in ids && !next.remove(id)) next.add(id)
    return if (ids.all { it in next }) null else next
}

/** Only `30D` and `All` support the contribution heatmap view. */
fun heatmapRangeOf(range: UsageRange): UsageRange? = when (range) {
    UsageRange.DAYS_30, UsageRange.ALL -> range
    UsageRange.DAY_1, UsageRange.DAYS_7 -> null
}

data class MergedUsageSeries(
    val totalTokens: Long,
    val costUsd: Double,
    val cachedInputTokens: Long,
    val uncachedInputTokens: Long,
    val cacheWriteTokens: Long,
    val outputTokens: Long,
    val reasoningTokens: Long,
    val cacheSavingsUsd: Double,
    val sessions: Int,
    val recordCount: Int,
    val providers: List<UsageProviderSlice>,
    val models: List<UsageModelSummary>,
    val columns: List<UsageChartColumn>,
    val usesHourlyColumns: Boolean,
    val heatmap: HeatmapLayoutSpec?,
    val categoryCost: UsageCategoryCost,
    val speedCost: UsageSpeedCost,
    val unpricedShare: Double,
    val periodOnlyModel: UsageModelSummary?,
    val showsLiveThreadSnapshots: Boolean,
    val cursorKeychainEnvs: List<UsageEnvironmentSummary>,
    val duplicateTranscriptSources: List<String>,
    val sourceMessages: List<String>,
    val chatGptAccounts: List<String>,
    val externalUsageLinks: List<UsageExternalLink>,
    val activeUnitCount: Int,
    val tokensPerActiveUnit: Long,
    val excludedMismatchEnvs: List<UsageEnvironmentSummary> = emptyList(),
    val contributingEnvironmentIds: List<String> = emptyList(),
) {
    val observedInputTokens: Long get() = cachedInputTokens + uncachedInputTokens

    val cachedInputShare: Double
        get() = if (observedInputTokens <= 0L) 0.0 else (cachedInputTokens.toDouble() / observedInputTokens).coerceIn(0.0, 1.0)

    val isEmpty: Boolean
        get() = totalTokens <= 0L && costUsd <= 0.0 && columns.all { it.totalTokens <= 0L && it.costUsd <= 0.0 } && models.isEmpty()
}

/**
 * Merges selected environments into a single chart/breakdown series.
 * Environments with `!canReadDiagnostics` or `contractMismatch != null` (or `!hasSummary`) are
 * strictly excluded from totals, providers, models, and chart columns.
 */
fun mergeUsageEnvironments(
    environments: List<UsageEnvironmentSummary>,
    selectedIds: Set<String>?,
    range: UsageRange,
    window: UsageWindowRequest,
    metric: UsageMetric,
    zoneId: ZoneId,
): MergedUsageSeries {
    val selected = if (selectedIds == null) environments else environments.filter { it.environmentId in selectedIds }
    val excludedMismatch = selected.filter { it.contractMismatch != null }
    val contributing = selected.filter { it.canReadDiagnostics && it.contractMismatch == null && it.hasSummary }

    val totalTokens = contributing.sumOf { it.totalTokens }
    val costUsd = contributing.sumOf { it.costUsd }
    val recordCount = contributing.sumOf { it.recordCount.coerceAtLeast(0) }
    val unpricedShare = if (recordCount > 0) {
        (contributing.sumOf { it.unpricedShare.coerceIn(0.0, 1.0) * it.recordCount.coerceAtLeast(0) } / recordCount)
            .coerceIn(0.0, 1.0)
    } else {
        0.0
    }

    val providers = mergeAndSortProviders(contributing, metric)
    val models = mergeAndSortModels(contributing, metric)
    val mergedDaily = mergeDailyBuckets(contributing)
    val mergedHourly = mergeHourlyBuckets(contributing)

    val sinceTimeIso = window.sinceTimeIso
    val untilTimeIso = window.untilTimeIso
    val canUseHourly = range == UsageRange.DAY_1 &&
        window.resolution == UsageResolution.HOUR &&
        sinceTimeIso != null &&
        untilTimeIso != null &&
        hourlyCoversDays(mergedHourly, mergedDaily)

    val rawColumns: List<UsageChartColumn>
    val heatmapSinceDay: String
    if (canUseHourly) {
        val byHour = mergedHourly.associateBy { it.hourIso }
        rawColumns = enumerateHourStarts(sinceTimeIso!!, untilTimeIso!!).map { hourIso ->
            val b = byHour[hourIso]
            UsageChartColumn(
                key = hourIso,
                label = UsageFormatting.formatHourLabel(hourIso, zoneId),
                totalTokens = b?.totalTokens ?: 0L,
                costUsd = b?.costUsd ?: 0.0,
                sessions = b?.sessions ?: 0,
                byProvider = b?.byProvider.orEmpty(),
            )
        }
        heatmapSinceDay = window.sinceDay
    } else {
        val byDay = mergedDaily.associateBy { it.day }
        val effectiveSince = resolveEffectiveSinceDay(range, window, mergedDaily)
        val unTrimmed = enumerateDays(effectiveSince, window.untilDay).map { day ->
            val b = byDay[day]
            UsageChartColumn(
                key = day,
                label = UsageFormatting.formatDayShort(day),
                totalTokens = b?.totalTokens ?: 0L,
                costUsd = b?.costUsd ?: 0.0,
                sessions = b?.sessions ?: 0,
                byProvider = b?.byProvider.orEmpty(),
            )
        }
        rawColumns = if (range == UsageRange.ALL) trimLeadingIdleDays(unTrimmed, ALL_MIN_COLUMNS) else unTrimmed
        heatmapSinceDay = rawColumns.firstOrNull()?.key ?: window.sinceDay
    }

    val activeUnitCount = rawColumns.count { it.totalTokens > 0L || it.costUsd > 0.0 }
    val columns = groupChartColumns(rawColumns, MAX_CHART_COLUMNS)
    val heatmap = heatmapRangeOf(range)?.let {
        buildHeatmapLayout(mergedDaily, heatmapSinceDay, window.untilDay, metric)
    }
    val transcriptCounts = linkedMapOf<String, Int>()
    contributing.forEach { env ->
        env.sharedTranscriptSource?.trim()?.takeIf { it.isNotEmpty() }?.let { src ->
            transcriptCounts[src] = (transcriptCounts[src] ?: 0) + 1
        }
    }
    val externalLinks = linkedMapOf<String, UsageExternalLink>()
    selected.flatMap { it.externalUsageLinks }.forEach { link ->
        val existing = externalLinks[link.url]
        externalLinks[link.url] = if (existing == null) {
            link.copy(accounts = link.accounts.distinct())
        } else {
            existing.copy(
                accounts = (existing.accounts + link.accounts).distinct(),
                message = existing.message ?: link.message,
            )
        }
    }

    return MergedUsageSeries(
        totalTokens = totalTokens,
        costUsd = costUsd,
        cachedInputTokens = contributing.sumOf { it.cachedInputTokens },
        uncachedInputTokens = contributing.sumOf { it.uncachedInputTokens },
        cacheWriteTokens = contributing.sumOf { it.cacheWriteTokens },
        outputTokens = contributing.sumOf { it.outputTokens },
        reasoningTokens = contributing.sumOf { it.reasoningTokens },
        cacheSavingsUsd = contributing.sumOf { it.cacheSavingsUsd },
        sessions = contributing.sumOf { it.sessions },
        recordCount = recordCount,
        providers = providers,
        models = models,
        columns = columns,
        usesHourlyColumns = canUseHourly,
        heatmap = heatmap,
        categoryCost = UsageCategoryCost(
            inputUsd = contributing.sumOf { it.categoryCost.inputUsd },
            cacheReadUsd = contributing.sumOf { it.categoryCost.cacheReadUsd },
            cacheWriteUsd = contributing.sumOf { it.categoryCost.cacheWriteUsd },
            outputUsd = contributing.sumOf { it.categoryCost.outputUsd },
        ),
        speedCost = UsageSpeedCost(
            standardUsd = contributing.sumOf { it.speedCost.standardUsd },
            fastUsd = contributing.sumOf { it.speedCost.fastUsd },
            ultrafastUsd = contributing.sumOf { it.speedCost.ultrafastUsd },
        ),
        unpricedShare = unpricedShare,
        periodOnlyModel = models.singleOrNull()?.takeIf { (totalTokens > 0L || costUsd > 0.0) && !it.hasDailyBuckets },
        showsLiveThreadSnapshots = contributing.any { it.isThreadSnapshotOnly },
        cursorKeychainEnvs = selected.filter { it.connected && it.needsCursorKeychainEnable && !it.hasCursorAccount },
        duplicateTranscriptSources = transcriptCounts.filterValues { it >= 2 }.keys.toList(),
        sourceMessages = selected.flatMap { it.sourceMessages }.map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
        chatGptAccounts = selected.flatMap { it.chatGptAccounts }.map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
        externalUsageLinks = externalLinks.values.toList(),
        activeUnitCount = activeUnitCount,
        tokensPerActiveUnit = if (activeUnitCount > 0) totalTokens / activeUnitCount else 0L,
        excludedMismatchEnvs = excludedMismatch,
        contributingEnvironmentIds = contributing.map { it.environmentId },
    )
}

/**
 * Folds duplicate subscription limit accounts across environments sharing `(provider, email)`,
 * `(provider, key)`, or inferred rolling reset timestamps (`0s` for Codex, `2s` for others;
 * mirrors RN `inferredLimitAccounts.ts`).
 */
fun deduplicateLimitGroups(
    environments: List<UsageEnvironmentSummary>,
    selectedIds: Set<String>?,
): List<UsageLimitGroup> {
    val selected = if (selectedIds == null) environments else environments.filter { it.environmentId in selectedIds }
    if (selected.isEmpty()) return emptyList()

    val groupBuckets = LinkedHashMap<Triple<UsageProviderKind, UsageLimitOriginKind, String>, LimitGroupBucket>()
    val clusters = mutableListOf<LimitAccountCluster>()

    for (env in selected) {
        for (group in env.limitGroups) {
            val bucket = groupBuckets.getOrPut(Triple(group.provider, group.origin, group.title)) {
                LimitGroupBucket(template = group)
            }
            group.detail?.trim()?.takeIf { it.isNotEmpty() }?.let(bucket.details::add)
            bucket.poolBlocks.addAll(group.poolBlocks)
            for (account in group.accounts) {
                val normalized = account.withEnvironmentLabel(env.label)
                val match = clusters.firstOrNull { cluster ->
                    matchesCluster(cluster.members, cluster.origin, group.origin, normalized)
                }
                if (match != null) {
                    match.members += normalized
                } else {
                    clusters += LimitAccountCluster(group.origin, bucket, mutableListOf(normalized))
                }
            }
        }
    }

    clusters.forEach { it.owner.accounts += mergeAccountCluster(it.members) }
    return groupBuckets.values.mapNotNull { bucket ->
        val hasContent = bucket.accounts.isNotEmpty() ||
            bucket.template.unreadableReason != null ||
            bucket.poolBlocks.isNotEmpty() ||
            bucket.template.groupWindows.isNotEmpty()
        if (!hasContent) return@mapNotNull null
        bucket.template.copy(
            detail = bucket.details.takeIf { it.isNotEmpty() }?.joinToString(" · "),
            poolBlocks = bucket.poolBlocks.toList(),
            accounts = bucket.accounts.toList(),
        )
    }
}

data class ResolvedUsageAccountDetail(
    val group: UsageLimitGroup,
    val account: UsageLimitAccount,
    val selectedWindow: UsageLimitWindow?,
)

fun findAccountDetail(
    groups: List<UsageLimitGroup>,
    accountKey: String,
    windowId: String?,
    windowKind: UsageLimitWindowKind?,
): ResolvedUsageAccountDetail? {
    for (group in groups) {
        val account = group.accounts.firstOrNull { it.key == accountKey || it.accountId == accountKey } ?: continue
        val selectedWindow = windowId?.let { id ->
            account.windows.firstOrNull { it.id == id } ?: group.groupWindows.firstOrNull { it.id == id }
        } ?: windowKind?.let { kind ->
            account.windows.firstOrNull { it.kind == kind } ?: group.groupWindows.firstOrNull { it.kind == kind }
        } ?: account.windows.firstOrNull() ?: group.groupWindows.firstOrNull()
        return ResolvedUsageAccountDetail(group = group, account = account, selectedWindow = selectedWindow)
    }
    return null
}

private fun mergeAndSortProviders(contributing: List<UsageEnvironmentSummary>, metric: UsageMetric): List<UsageProviderSlice> {
    val merged = mergeProviderSlices(contributing.flatMap { it.providers })
    val comparator = when (metric) {
        UsageMetric.COST -> compareByDescending<UsageProviderSlice> { it.costUsd }
            .thenByDescending { it.totalTokens }.thenBy { it.provider.ordinal }
        UsageMetric.TOKENS -> compareByDescending<UsageProviderSlice> { it.totalTokens }
            .thenByDescending { it.costUsd }.thenBy { it.provider.ordinal }
    }
    return merged.sortedWith(comparator)
}

private fun mergeAndSortModels(contributing: List<UsageEnvironmentSummary>, metric: UsageMetric): List<UsageModelSummary> {
    val byKey = LinkedHashMap<Pair<String, UsageProviderKind>, UsageModelSummary>()
    for (model in contributing.flatMap { it.models }) {
        val key = model.modelId to model.provider
        val prev = byKey[key]
        byKey[key] = if (prev == null) {
            model
        } else {
            val combinedCost = if (prev.costUsd == null && model.costUsd == null) null else (prev.costUsd ?: 0.0) + (model.costUsd ?: 0.0)
            prev.copy(
                totalTokens = prev.totalTokens + model.totalTokens,
                costUsd = combinedCost,
                hasDailyBuckets = prev.hasDailyBuckets || model.hasDailyBuckets,
            )
        }
    }
    val comparator = when (metric) {
        UsageMetric.COST -> compareByDescending<UsageModelSummary> { it.costUsd ?: -1.0 }
            .thenByDescending { it.totalTokens }.thenBy { it.displayName }
        UsageMetric.TOKENS -> compareByDescending<UsageModelSummary> { it.totalTokens }
            .thenByDescending { it.costUsd ?: -1.0 }.thenBy { it.displayName }
    }
    return byKey.values.sortedWith(comparator)
}

private fun mergeDailyBuckets(contributing: List<UsageEnvironmentSummary>): List<UsageDayBucket> {
    val byDay = LinkedHashMap<String, UsageDayBucket>()
    for (b in contributing.flatMap { it.daily }) {
        val prev = byDay[b.day]
        byDay[b.day] = if (prev == null) {
            b.copy(byProvider = mergeProviderSlices(b.byProvider))
        } else {
            UsageDayBucket(
                day = b.day,
                totalTokens = prev.totalTokens + b.totalTokens,
                costUsd = prev.costUsd + b.costUsd,
                sessions = prev.sessions + b.sessions,
                byProvider = mergeProviderSlices(prev.byProvider + b.byProvider),
            )
        }
    }
    return byDay.values.sortedBy { it.day }
}

private fun mergeHourlyBuckets(contributing: List<UsageEnvironmentSummary>): List<UsageHourlyBucket> {
    val byHour = LinkedHashMap<String, UsageHourlyBucket>()
    for (b in contributing.flatMap { it.hourly }) {
        val prev = byHour[b.hourIso]
        byHour[b.hourIso] = if (prev == null) {
            b.copy(byProvider = mergeProviderSlices(b.byProvider))
        } else {
            UsageHourlyBucket(
                hourIso = b.hourIso,
                totalTokens = prev.totalTokens + b.totalTokens,
                costUsd = prev.costUsd + b.costUsd,
                sessions = prev.sessions + b.sessions,
                byProvider = mergeProviderSlices(prev.byProvider + b.byProvider),
            )
        }
    }
    return byHour.values.sortedBy { it.hourIso }
}

private fun resolveEffectiveSinceDay(
    range: UsageRange,
    window: UsageWindowRequest,
    mergedDaily: List<UsageDayBucket>,
): String {
    if (range != UsageRange.ALL) return window.sinceDay
    val untilLocal = runCatching { LocalDate.parse(window.untilDay) }.getOrNull() ?: return window.sinceDay
    val windowSince = runCatching { LocalDate.parse(window.sinceDay) }.getOrNull() ?: untilLocal
    val minStart = untilLocal.minusDays((ALL_MIN_COLUMNS - 1).toLong())
    val firstActive = mergedDaily
        .filter { it.totalTokens > 0L || it.costUsd > 0.0 }
        .mapNotNull { runCatching { LocalDate.parse(it.day) }.getOrNull() }
        .minOrNull()
    val desired = if (firstActive != null && firstActive.isBefore(minStart)) firstActive else minStart
    return (if (desired.isBefore(windowSince)) windowSince else desired).toString()
}

private fun UsageLimitAccount.withEnvironmentLabel(envLabel: String): UsageLimitAccount {
    val labels = buildList {
        addAll(environmentLabels.filter { it.isNotBlank() })
        if (isEmpty() && sourceLabel.isNotBlank()) add(sourceLabel)
        if (isEmpty() && envLabel.isNotBlank()) add(envLabel)
    }.distinct()
    return copy(environmentLabels = labels)
}

private class LimitGroupBucket(
    val template: UsageLimitGroup,
    val details: LinkedHashSet<String> = LinkedHashSet(),
    val poolBlocks: LinkedHashSet<String> = LinkedHashSet(),
    val accounts: MutableList<UsageLimitAccount> = mutableListOf(),
)

private class LimitAccountCluster(
    val origin: UsageLimitOriginKind,
    val owner: LimitGroupBucket,
    val members: MutableList<UsageLimitAccount>,
)

private data class NormalizedRollingWindow(val shapeKey: String, val resetSecond: Long?, val isRolling: Boolean)

private fun normalizedRollingWindows(account: UsageLimitAccount): List<NormalizedRollingWindow>? {
    val windows = mutableListOf<NormalizedRollingWindow>()
    var rollingCount = 0
    for (w in account.windows) {
        val resetSec = w.resetsAtEpochMs?.takeIf { it > 0L }?.let { it / 1_000L }
        val used = if (w.usedPercent.isFinite()) w.usedPercent else 0.0
        if (resetSec == null && used <= 0.0) continue
        val isRolling = resetSec != null && (resetSec % 60L) != 0L
        if (isRolling) rollingCount += 1
        windows += NormalizedRollingWindow("${w.id}:${w.kind.wireName}:${w.windowDurationMins ?: "-"}", resetSec, isRolling)
    }
    if (rollingCount == 0) return null
    windows.sortBy { it.shapeKey }
    return windows
}

private fun matchesCluster(
    cluster: List<UsageLimitAccount>,
    clusterOrigin: UsageLimitOriginKind,
    candidateOrigin: UsageLimitOriginKind,
    candidate: UsageLimitAccount,
): Boolean {
    val anchor = cluster.first()
    if (anchor.provider != candidate.provider) return false
    if (cluster.any { it.environmentId == candidate.environmentId }) return false

    val anchorEmail = anchor.email?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
    val candEmail = candidate.email?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
    if (candEmail != null && anchorEmail != null && candEmail == anchorEmail) return true
    if (candEmail == null && anchorEmail == null && anchor.key.isNotBlank() && anchor.key == candidate.key) return true
    if (candEmail != null || anchorEmail != null) return false
    if (clusterOrigin == UsageLimitOriginKind.POOL || candidateOrigin == UsageLimitOriginKind.POOL) return false
    if (anchor.plan?.trim()?.lowercase().orEmpty() != candidate.plan?.trim()?.lowercase().orEmpty()) return false

    val candWindows = normalizedRollingWindows(candidate) ?: return false
    val clusterWindows = cluster.map { normalizedRollingWindows(it) ?: return false }
    if (clusterWindows.any { it.size != candWindows.size }) return false
    val toleranceSec = if (candidate.provider == UsageProviderKind.CODEX) 0L else 2L
    for (i in candWindows.indices) {
        val nw = candWindows[i]
        val nwSec = nw.resetSecond
        var minSec = nwSec
        var maxSec = nwSec
        for (mw in clusterWindows.map { it[i] }) {
            val mwSec = mw.resetSecond
            if (mw.shapeKey != nw.shapeKey || (mwSec == null) != (nwSec == null)) return false
            if (mwSec != null && nwSec != null) {
                if ((!mw.isRolling || !nw.isRolling) && mwSec != nwSec) return false
                minSec = minOf(minSec ?: mwSec, mwSec)
                maxSec = maxOf(maxSec ?: mwSec, mwSec)
            }
        }
        if (minSec != null && maxSec != null && abs(maxSec - minSec) > toleranceSec) return false
    }
    return true
}

private fun mergeAccountCluster(cluster: List<UsageLimitAccount>): UsageLimitAccount {
    if (cluster.size == 1) return cluster.first()
    val primary = cluster.maxByOrNull { it.observedAtEpochMs } ?: cluster.first()
    val mergedLabels = cluster.flatMap { it.environmentLabels }.filter { it.isNotBlank() }.distinct()
    val mergedAlsoVia = cluster.flatMap { it.alsoVia }.filter { it.isNotBlank() }.distinct()
    val mergedCredits = cluster.mapNotNull { it.resetCredits }
        .maxByOrNull { (if (it.canManageProviders) 1_000_000 else 0) + it.bankedCount }
    return primary.copy(
        environmentLabels = mergedLabels,
        alsoVia = mergedAlsoVia,
        sourceLabel = if (mergedLabels.size > 1) mergedLabels.joinToString(" · ") else primary.sourceLabel,
        resetCredits = mergedCredits ?: primary.resetCredits,
    )
}
