package si.goat.mobile.features.usage

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.DirectWave20UsageOmittedUniFfi
import si.goat.mobile.core.ffi.RustFfiOutcome
import si.goat.mobile.core.ffi.RustFleetHubUsageInput
import si.goat.mobile.core.ffi.RustFleetLedgerStatus
import si.goat.mobile.core.ffi.RustFleetUsageCollapseInput
import si.goat.mobile.core.ffi.RustMachineLedgerRow
import si.goat.mobile.core.ffi.RustMachineLedgerStatus
import si.goat.mobile.core.ffi.RustPairedNodeMapping
import si.goat.mobile.core.ffi.RustPeerScopedUsageStatus
import si.goat.mobile.core.ffi.RustUsageFleetTotals
import si.goat.mobile.core.ffi.RustUsagePeerCollapseScope

/** The usage calls of the shared core and their JSON. Without the core they answer nothing, and the screens show no usage. */
internal object UsageRustPayloads {
    private val core = DirectWave20UsageOmittedUniFfi

    /** The first and the last day of [range]. */
    fun rangeDays(range: UsageRange, today: String): Pair<String, String>? = DirectFleetBoardUsageUniFfi.usageRangeDays(range.id, today)

    /** The usage of one computer from its own ledger. */
    fun ledger(environmentId: String, label: String, rawJson: String, window: UsageWindowRequest, nowMs: Long): UsageEnvironmentSummary? =
        DirectFleetBoardUsageUniFfi.usageProjectLedgerJson(environmentId, label, rawJson, window.sinceDay, window.untilDay, nowMs)
            ?.let { parse(it.payloadJson)?.optJSONObject("data") }
            ?.let { environment(it, environmentId, label) }

    /** Adds up the answers of [hubs]. A computer that two hubs know counts once. */
    fun fleet(
        hubs: List<RustFleetHubUsageInput>, pairedNodes: List<RustPairedNodeMapping>, window: UsageWindowRequest, nowMs: Long,
    ): ScopedUsageLedgerData {
        val answer = core.usageAggregateFleetWithCollapse(
            RustFleetUsageCollapseInput(
                hubPayloads = hubs, pairedNodeMappings = pairedNodes, collapseScope = RustUsagePeerCollapseScope.AllEnvironments,
                sinceDay = window.sinceDay, untilDay = window.untilDay, nowEpochMs = nowMs,
            ),
        ).orNull() ?: return ScopedUsageLedgerData(ScopedLedgerResultStatus.FAILED, hubs.firstOrNull()?.hubLabel.orEmpty())
        val sum = answer.totals?.let { totals ->
            JSONObject().put("totals", totals.toJson()).put("providers", JSONArray(answer.providersJson))
                .put("models", JSONArray(answer.modelsJson)).put("daily", JSONArray(answer.dailyJson)).put("hourly", JSONArray(answer.hourlyJson))
        }
        return ScopedUsageLedgerData(
            status = when (answer.fleetLedgerStatus) {
                RustFleetLedgerStatus.READY -> ScopedLedgerResultStatus.READY
                RustFleetLedgerStatus.UNSUPPORTED -> ScopedLedgerResultStatus.UNSUPPORTED
                RustFleetLedgerStatus.FAILED -> ScopedLedgerResultStatus.FAILED
            },
            viaHostLabel = answer.fleetLedgerHost.orEmpty(),
            summary = sum?.let { environment(it, "fleet", "All machines") },
            machines = answer.machines.map { it.toReport() },
            omittedMachines = answer.omittedMachines.coerceIn(0L, Int.MAX_VALUE.toLong()).toInt(),
        )
    }

    /** The answer about one computer. [direct] when it came from that computer and not through another one. */
    fun machine(
        target: UsageScopedTarget.Machine, direct: Boolean, viaHostLabel: String, rawJson: String, window: UsageWindowRequest, nowMs: Long,
    ): ScopedUsageLedgerData {
        val name = target.name.ifBlank { target.nodeId }
        val answer = if (direct) {
            core.usageParseDirectMachinePayload(target.nodeId, name, rawJson, window.sinceDay, window.untilDay, nowMs)
        } else {
            core.usageParsePeerScopedPayload(target.nodeId, name, rawJson, window.sinceDay, window.untilDay, nowMs)
        }.orNull()
        val summary = answer?.summaryJson?.let(::parse)?.let { environment(it, target.nodeId, name) }
        val status = when (answer?.status) {
            RustPeerScopedUsageStatus.READY -> UsageMachineLedgerStatus.REPORTING
            RustPeerScopedUsageStatus.UNREACHABLE -> UsageMachineLedgerStatus.UNREACHABLE
            RustPeerScopedUsageStatus.UNSUPPORTED -> UsageMachineLedgerStatus.UNSUPPORTED
            RustPeerScopedUsageStatus.FAILED, null -> return ScopedUsageLedgerData(ScopedLedgerResultStatus.FAILED, viaHostLabel)
        }
        return ScopedUsageLedgerData(
            status = ScopedLedgerResultStatus.READY, viaHostLabel = viaHostLabel, summary = summary,
            machines = listOf(UsageMachineLedgerReport(target.nodeId, name, status, summary?.totalTokens, summary?.costUsd)),
        )
    }

    /** What the core makes of [environments] in one metric. */
    fun series(environments: List<UsageEnvironmentSummary>, range: UsageRange, metric: UsageMetric, today: String): JSONObject? =
        DirectFleetBoardUsageUniFfi.usageProjectSeriesJson(array(environments) { it.toJson() }.toString(), range.id, metric.id, today)?.let(::parse)

    private fun parse(json: String): JSONObject? = runCatching { JSONObject(json) }.getOrNull()

    private fun <T : Any> RustFfiOutcome<T, *>.orNull(): T? = (this as? RustFfiOutcome.Ok<T>)?.value

    private fun environment(data: JSONObject, environmentId: String, label: String): UsageEnvironmentSummary {
        val totals = data.optJSONObject("totals") ?: JSONObject()
        return UsageEnvironmentSummary(
            environmentId = environmentId, label = label, localNodeId = environmentId,
            totalTokens = totals.optLong("totalTokens"), costUsd = totals.optFiniteDouble("costUsd"),
            cachedInputTokens = totals.optLong("cachedInputTokens"), uncachedInputTokens = totals.optLong("uncachedInputTokens"),
            cacheWriteTokens = totals.optLong("cacheCreationTokens"), outputTokens = totals.optLong("outputTokens"),
            reasoningTokens = totals.optLong("reasoningTokens"), cacheSavingsUsd = totals.optFiniteDouble("cacheSavingsUsd"),
            sessions = totals.optInt("sessions"), recordCount = totals.optInt("records"), unpricedShare = totals.optFiniteDouble("unpricedShare"),
            daily = data.optJSONArray("daily").mapObjects {
                UsageDayBucket(it.optString("key"), it.optLong("totalTokens"), it.optFiniteDouble("costUsd"), it.optInt("sessions"), it.providers("byProvider"))
            },
            hourly = data.optJSONArray("hourly").mapObjects {
                UsageHourlyBucket(it.optString("key"), it.optLong("totalTokens"), it.optFiniteDouble("costUsd"), it.optInt("sessions"), it.providers("byProvider"))
            },
            providers = data.providers("providers"),
            models = data.optJSONArray("models").mapObjects(::model),
        )
    }

    private fun JSONObject.providers(key: String): List<UsageProviderSlice> = optJSONArray(key).mapObjects(::provider)

    fun provider(row: JSONObject): UsageProviderSlice? = UsageProviderKind.byId(row.optString("provider"))
        ?.let { UsageProviderSlice(it, row.optLong("totalTokens"), row.optFiniteDouble("costUsd"), row.optInt("sessions")) }

    fun model(row: JSONObject): UsageModelSummary? = UsageProviderKind.byId(row.optString("provider"))?.let {
        val model = row.optString("model")
        UsageModelSummary(model, model, it, row.optLong("totalTokens"), if (row.isNull("costUsd")) null else row.optFiniteDouble("costUsd"))
    }

    private fun RustMachineLedgerRow.toReport() = UsageMachineLedgerReport(
        nodeId = id, name = name, totalTokens = totals?.totalTokens, costUsd = totals?.costUsd,
        status = when (status) {
            RustMachineLedgerStatus.REPORTING -> UsageMachineLedgerStatus.REPORTING
            RustMachineLedgerStatus.UNSUPPORTED -> UsageMachineLedgerStatus.UNSUPPORTED
            RustMachineLedgerStatus.UNREACHABLE -> UsageMachineLedgerStatus.UNREACHABLE
        },
    )

    private fun RustUsageFleetTotals.toJson() = totalsJson(
        totalTokens, costUsd, sessions, cachedInputTokens, uncachedInputTokens, cacheCreationTokens, outputTokens, reasoningTokens,
        cacheSavingsUsd, unpricedShare, records,
    )

    private fun UsageEnvironmentSummary.toJson(): JSONObject = JSONObject()
        .put("environmentId", environmentId).put("label", label)
        .put("totals", totalsJson(
            totalTokens, costUsd, sessions, cachedInputTokens, uncachedInputTokens, cacheWriteTokens, outputTokens, reasoningTokens,
            cacheSavingsUsd, unpricedShare, recordCount,
        ))
        .put("providers", array(providers) { it.toJson() })
        .put("models", array(models) {
            JSONObject().put("id", "${it.provider.id}:${it.modelId}").put("provider", it.provider.id).put("model", it.modelId)
                .put("totalTokens", it.totalTokens).put("costUsd", it.costUsd ?: JSONObject.NULL)
        })
        .put("daily", array(daily) { bucketJson(it.day, it.totalTokens, it.costUsd, it.sessions, it.byProvider) })
        .put("hourly", array(hourly) { bucketJson(it.hourIso, it.totalTokens, it.costUsd, it.sessions, it.byProvider) })

    private fun totalsJson(
        totalTokens: Long, costUsd: Double, sessions: Int, cachedInput: Long, uncachedInput: Long, cacheCreation: Long, output: Long,
        reasoning: Long, cacheSavingsUsd: Double, unpricedShare: Double, records: Int,
    ): JSONObject = JSONObject()
        .put("totalTokens", totalTokens).put("costUsd", costUsd).put("sessions", sessions).put("cachedInputTokens", cachedInput)
        .put("uncachedInputTokens", uncachedInput).put("cacheCreationTokens", cacheCreation).put("outputTokens", output)
        .put("reasoningTokens", reasoning).put("cacheSavingsUsd", cacheSavingsUsd).put("unpricedShare", unpricedShare).put("records", records)

    private fun bucketJson(key: String, tokens: Long, costUsd: Double, sessions: Int, byProvider: List<UsageProviderSlice>): JSONObject =
        JSONObject().put("key", key).put("totalTokens", tokens).put("costUsd", costUsd).put("sessions", sessions)
            .put("byProvider", array(byProvider) { it.toJson() })

    private fun UsageProviderSlice.toJson(): JSONObject =
        JSONObject().put("provider", provider.id).put("totalTokens", totalTokens).put("costUsd", costUsd).put("sessions", sessions)

    private inline fun <T> array(rows: List<T>, json: (T) -> JSONObject): JSONArray = JSONArray().apply { rows.forEach { put(json(it)) } }
}

internal inline fun <T : Any> JSONArray?.mapObjects(transform: (JSONObject) -> T?): List<T> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { i -> optJSONObject(i)?.let(transform) }

internal fun JSONObject.optFiniteDouble(key: String): Double = optDouble(key, 0.0).takeIf(Double::isFinite) ?: 0.0
