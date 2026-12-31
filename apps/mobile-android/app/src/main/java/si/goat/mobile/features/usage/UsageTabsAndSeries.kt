package si.goat.mobile.features.usage

import kotlin.math.abs
import org.json.JSONObject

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

/** The numbers and the chart of the shown computers in one metric. */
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
    val providers: List<UsageShare<UsageProviderSlice>>,
    val models: List<UsageShare<UsageModelSummary>>,
    val columns: List<UsageChartColumn>,
    val bands: List<UsageStackedBand>,
    val scaleMax: Double,
    val usesHourlyColumns: Boolean,
    val heatmap: HeatmapLayoutSpec?,
    val categoryCost: UsageCategoryCost,
    val speedCost: UsageSpeedCost,
    val unpricedShare: Double,
    val periodOnlyModel: UsageModelSummary?,
    val showsLiveThreadSnapshots: Boolean,
    val duplicateTranscriptSources: List<String>,
    val sourceMessages: List<String>,
    val chatGptAccounts: List<String>,
    val externalUsageLinks: List<UsageExternalLink>,
    val tokensPerActiveUnit: Long,
) {
    val cachedInputShare: Double
        get() {
            val observed = cachedInputTokens + uncachedInputTokens
            return if (observed <= 0L) 0.0 else (cachedInputTokens.toDouble() / observed).coerceIn(0.0, 1.0)
        }

    val isEmpty: Boolean get() = totalTokens <= 0L && costUsd <= 0.0 && scaleMax <= 0.0 && models.isEmpty()
}

/**
 * Asks the shared core for the series of [selected] in one metric. A computer that may not be read, that speaks another
 * contract or that has no summary does not count. Years of history are a megabyte of JSON, so keep this off the main thread.
 */
internal fun projectUsageSeries(selected: List<UsageEnvironmentSummary>, range: UsageRange, metric: UsageMetric, today: String): MergedUsageSeries {
    val counted = selected.filter { it.canReadDiagnostics && it.contractMismatch == null && it.hasSummary }
    val series = UsageRustPayloads.series(counted, range, metric, today) ?: JSONObject()
    val totals = series.optJSONObject("totals") ?: JSONObject()
    val totalTokens = totals.optLong("totalTokens")
    val costUsd = totals.optFiniteDouble("costUsd")
    val sources = counted.flatMap { it.models }.groupBy { it.provider to it.modelId }
    val models = series.optJSONArray("models").mapObjects { row ->
        UsageRustPayloads.model(row)?.let { model ->
            val same = sources[model.provider to model.modelId].orEmpty()
            val named = model.copy(displayName = same.firstOrNull()?.displayName ?: model.displayName, hasDailyBuckets = same.any { it.hasDailyBuckets })
            UsageShare(named, row.optFiniteDouble("share"))
        }
    }
    val hourly = series.optBoolean("hourly")
    val activeUnits = series.optInt(if (hourly) "activeHourCount" else "activeDayCount")
    val transcripts = counted.mapNotNull { it.sharedTranscriptSource?.trim()?.ifEmpty { null } }.groupingBy { it }.eachCount()
    return MergedUsageSeries(
        totalTokens = totalTokens,
        costUsd = costUsd,
        cachedInputTokens = totals.optLong("cachedInputTokens"),
        uncachedInputTokens = totals.optLong("uncachedInputTokens"),
        cacheWriteTokens = totals.optLong("cacheCreationTokens"),
        outputTokens = totals.optLong("outputTokens"),
        reasoningTokens = totals.optLong("reasoningTokens"),
        cacheSavingsUsd = totals.optFiniteDouble("cacheSavingsUsd"),
        sessions = totals.optInt("sessions"),
        providers = series.optJSONArray("providers").mapObjects { row -> UsageRustPayloads.provider(row)?.let { UsageShare(it, row.optFiniteDouble("share")) } },
        models = models,
        columns = series.optJSONArray("columns").mapObjects(::chartColumn),
        bands = series.optJSONArray("bands").mapObjects(::chartBand),
        scaleMax = series.optFiniteDouble("scaleMax"),
        usesHourlyColumns = hourly,
        heatmap = series.optJSONObject("heatmap")?.let(::heatmap),
        categoryCost = UsageCategoryCost(
            inputUsd = counted.sumOf { it.categoryCost.inputUsd },
            cacheReadUsd = counted.sumOf { it.categoryCost.cacheReadUsd },
            cacheWriteUsd = counted.sumOf { it.categoryCost.cacheWriteUsd },
            outputUsd = counted.sumOf { it.categoryCost.outputUsd },
        ),
        speedCost = UsageSpeedCost(
            standardUsd = counted.sumOf { it.speedCost.standardUsd },
            fastUsd = counted.sumOf { it.speedCost.fastUsd },
            ultrafastUsd = counted.sumOf { it.speedCost.ultrafastUsd },
        ),
        unpricedShare = totals.optFiniteDouble("unpricedShare"),
        periodOnlyModel = models.singleOrNull()?.row?.takeIf { (totalTokens > 0L || costUsd > 0.0) && !it.hasDailyBuckets },
        showsLiveThreadSnapshots = counted.any { it.isThreadSnapshotOnly },
        duplicateTranscriptSources = transcripts.filterValues { it >= 2 }.keys.toList(),
        sourceMessages = selected.flatMap { it.sourceMessages }.map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
        chatGptAccounts = selected.flatMap { it.chatGptAccounts }.map { it.trim() }.filter { it.isNotEmpty() }.distinct(),
        externalUsageLinks = selected.flatMap { it.externalUsageLinks }.groupBy { it.url }.values.map { links ->
            links.first().copy(accounts = links.flatMap { it.accounts }.distinct(), message = links.firstNotNullOfOrNull { it.message })
        },
        tokensPerActiveUnit = if (activeUnits > 0) totalTokens / activeUnits else 0L,
    )
}

private fun chartColumn(row: JSONObject) = UsageChartColumn(
    key = row.optString("key"),
    startKey = row.optString("startKey"),
    endKey = if (row.isNull("endKey")) null else row.optString("endKey"),
    total = row.optFiniteDouble("total"),
    segments = row.optJSONArray("segments").mapObjects { part ->
        UsageProviderKind.byId(part.optString("provider"))?.let { UsageChartSegment(it, part.optFiniteDouble("value")) }
    },
)

private fun chartBand(row: JSONObject): UsageStackedBand? {
    val provider = UsageProviderKind.byId(row.optString("provider")) ?: return null
    val points = row.optJSONArray("points") ?: return null
    return UsageStackedBand(provider, (0 until points.length()).map { i -> points.getJSONArray(i).let { it.getDouble(0) to it.getDouble(1) } })
}

private fun heatmap(row: JSONObject) = HeatmapLayoutSpec(
    weeks = row.optInt("weeks"),
    cells = row.optJSONArray("days").mapObjects { day ->
        HeatmapCell(
            day = day.optString("date"), inRange = day.optBoolean("inRange"), totalTokens = day.optLong("totalTokens"),
            costUsd = day.optFiniteDouble("costUsd"), sessions = day.optInt("sessions"), grade = day.optInt("grade"),
        )
    },
    months = row.optJSONArray("months").mapObjects { HeatmapMonthMarker(it.optInt("week"), it.optInt("month")) },
    activeDayCount = row.optInt("activeDays"),
)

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
