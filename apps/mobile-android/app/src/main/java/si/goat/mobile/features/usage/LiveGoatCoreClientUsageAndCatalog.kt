package si.goat.mobile.features.usage

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.transport.PersistedPairedHost

/**
 * Thread-safe host catalog & usage-ledger store for [LiveGoatCoreClient]:
 * - Parses `HostFrame::Providers` (`subscribe_providers`) for composer model options,
 *   `(environmentId, modelId) -> providerInstanceId` resolution, and provider rate-limit windows
 *   (`ProviderWireUsage` -> [UsageLimitGroup] / [UsageLimitAccount] / [UsageLimitWindow]) used by
 *   `UsageScreen` and the Android home-screen widget (`N11-205`).
 * - Parses `HostFrame::Usage` and `query_usage` (`value.usageLedger`) into [UsageEnvironmentSummary]
 *   / [UsageSnapshotData] (`N11-205`).
 * - Builds canonical `change_thread` and `send_input` payloads preserving composer model, effort,
 *   mode, and attachments (`N11-202`).
 */
internal class LiveGoatCoreClientUsageAndCatalog(
    private val clockMs: () -> Long,
) {
    private val lock = Any()
    private val instanceByEnvAndModel = HashMap<String, LinkedHashMap<String, String>>()
    private val modelsByEnv = HashMap<String, List<ComposerModelOption>>()
    private val configuredWidgetProvidersByEnv = HashMap<String, Set<UsageProviderKind>>()
    private val limitGroupsByEnv = HashMap<String, List<UsageLimitGroup>>()
    private val usageLedgerByEnv = HashMap<String, JSONObject>()
    private val _providersVersion = MutableStateFlow(0L)
    val providersVersion: StateFlow<Long> = _providersVersion

    fun clearEnvironment(environmentId: String) {
        synchronized(lock) {
            instanceByEnvAndModel.remove(environmentId)
            modelsByEnv.remove(environmentId)
            configuredWidgetProvidersByEnv.remove(environmentId)
            limitGroupsByEnv.remove(environmentId)
            usageLedgerByEnv.remove(environmentId)
        }
        _providersVersion.value += 1L
    }

    fun handleProvidersFrame(environmentId: String, root: JSONObject) {
        val providersArr = root.optJSONArray("providers") ?: return
        val targetEnv = root.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()
            ?.takeIf { it.isNotEmpty() } ?: environmentId
        val instanceMap = LinkedHashMap<String, String>()
        val modelOptions = ArrayList<ComposerModelOption>()
        val seenModels = HashSet<String>()
        val configuredProviders = LinkedHashSet<UsageProviderKind>()
        val limitGroups = ArrayList<UsageLimitGroup>()
        val nowMs = clockMs()

        for (i in 0 until providersArr.length()) {
            val provider = providersArr.optJSONObject(i) ?: continue
            if (provider.has("enabled") && !provider.optBoolean("enabled", true)) continue
            val instanceId = provider.optNonNullString("instanceId").trim()
            val driver = provider.optNonNullString("driver").trim().ifEmpty { instanceId }
            val providerLabel = provider.optNonNullString("displayName").trim()
                .ifEmpty { driver.replaceFirstChar { it.uppercaseChar() } }
            val usageKind = UsageProviderKind.fromId(driver) ?: UsageProviderKind.fromId(instanceId)
            if (usageKind != null) configuredProviders.add(usageKind)

            val probe = provider.optJSONObject("probe")
            val rawModels = probe?.optJSONArray("models") ?: provider.optJSONArray("models")
            if (rawModels != null) {
                for (m in 0 until rawModels.length()) {
                    val rawModel = rawModels.optJSONObject(m) ?: continue
                    val slug = rawModel.optNonNullString("slug").trim()
                        .ifEmpty { rawModel.optNonNullString("id").trim() }
                    if (slug.isEmpty() || instanceId.isEmpty()) continue
                    // Until the picker carries an instance, a duplicate slug cannot identify a provider.
                    val previous = instanceMap[slug]
                    instanceMap[slug] = if (previous == null || previous == instanceId) instanceId else ""
                    if (seenModels.add(slug)) {
                        val displayName = rawModel.optNonNullString("name").trim()
                            .ifEmpty { rawModel.optNonNullString("displayName").trim() }
                            .ifEmpty { slug }
                        val caps = rawModel.optJSONObject("capabilities")
                        val supportsReasoning = caps?.optBoolean("supportsReasoning", false)
                            ?: rawModel.optBoolean("supportsReasoningEffort", false)
                        val efforts = if (supportsReasoning) listOf("Low", "Medium", "High") else emptyList()
                        modelOptions.add(
                            ComposerModelOption(
                                id = slug,
                                label = displayName,
                                provider = providerLabel,
                                providerInstanceId = instanceId,
                                efforts = efforts,
                                modes = listOf("Code", "Plan", "Auto"),
                            ),
                        )
                    }
                }
            }

            val usageObj = provider.optJSONObject("usage")
            if (usageObj != null && usageKind != null) {
                parseLimitGroup(
                    environmentId = targetEnv,
                    providerKind = usageKind,
                    providerLabel = providerLabel,
                    fallbackInstanceId = instanceId,
                    usageObj = usageObj,
                    nowMs = nowMs,
                )?.let(limitGroups::add)
            }
        }

        // Some hosts emit top-level `usage` array alongside `providers`.
        val topUsageArr = root.optJSONArray("usage")
        if (topUsageArr != null) {
            for (u in 0 until topUsageArr.length()) {
                val usageObj = topUsageArr.optJSONObject(u) ?: continue
                val instId = usageObj.optNonNullString("providerInstanceId").trim()
                val usageKind = UsageProviderKind.fromId(instId)
                    ?: UsageProviderKind.fromId(instId.substringBefore(':').substringBefore('-'))
                    ?: continue
                configuredProviders.add(usageKind)
                if (limitGroups.none { it.id == "$targetEnv:$instId" }) {
                    parseLimitGroup(
                        environmentId = targetEnv,
                        providerKind = usageKind,
                        providerLabel = usageKind.label,
                        fallbackInstanceId = instId,
                        usageObj = usageObj,
                        nowMs = nowMs,
                    )?.let(limitGroups::add)
                }
            }
        }

        synchronized(lock) {
            instanceByEnvAndModel[targetEnv] = instanceMap
            modelsByEnv[targetEnv] = modelOptions.filter { !instanceMap[it.id].isNullOrEmpty() }
            configuredWidgetProvidersByEnv[targetEnv] = configuredProviders
            limitGroupsByEnv[targetEnv] = limitGroups
        }
        _providersVersion.value += 1L
    }

    fun handleUsageFrame(environmentId: String, root: JSONObject) {
        val snapshot = root.optJSONObject("snapshot")
            ?: root.optJSONObject("usageLedger")
            ?: root.optJSONObject("value")?.optJSONObject("usageLedger")
            ?: return
        synchronized(lock) {
            usageLedgerByEnv[environmentId] = snapshot
        }
    }

    fun availableModels(environmentId: String): List<ComposerModelOption> =
        synchronized(lock) { modelsByEnv[environmentId].orEmpty() }

    fun providerInstanceId(environmentId: String, modelId: String): String? =
        synchronized(lock) { instanceByEnvAndModel[environmentId]?.get(modelId.trim())?.takeIf { it.isNotEmpty() } }

    fun buildChangeThreadParams(
        environmentId: String,
        rawThreadId: String,
        selection: ComposerSelection,
        current: ComposerSelection,
    ): JSONObject? {
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
        }
        val modelId = selection.modelId.trim()
        if (modelId.isNotEmpty()) {
            // A reported model may precede the catalog. Keep the thread's exact instance
            // for an effort change, and never bind an unrecognized slug to the first provider.
            val instance = current.providerInstanceId?.takeIf { current.modelId == modelId }
                ?: providerInstanceId(environmentId, modelId) ?: return null
            val explicit = selection.providerInstanceId
            if (explicit != null && explicit != instance &&
                !(explicit == current.providerInstanceId && modelId != current.modelId)) return null
            val selectionObj = JSONObject().apply {
                put("instanceId", instance)
                put("model", modelId)
                val effortWire = mapEffortToWire(selection.effort)
                if (effortWire != null) {
                    val options = JSONArray().put(
                        JSONObject().apply {
                            put("id", "reasoningEffort")
                            put("value", effortWire)
                        },
                    )
                    put("options", options)
                }
            }
            params.put("modelSelection", selectionObj)
        }
        mapSelectionToRuntimeMode(selection.mode)?.let { params.put("runtimeMode", it) }
        mapSelectionToInteractionMode(selection.mode)?.let { params.put("interactionMode", it) }
        return params
    }

    fun buildUsageSnapshot(
        window: UsageWindowRequest,
        targetHosts: List<PersistedPairedHost>,
        connectedEnvIds: Set<String>,
        fetchedLedgers: Map<String, JSONObject>,
    ): UsageSnapshotData {
        val environments = ArrayList<UsageEnvironmentSummary>(targetHosts.size)
        for (host in targetHosts) {
            val envId = host.environmentId
            val connected = envId in connectedEnvIds
            val cachedLimits = synchronized(lock) { limitGroupsByEnv[envId].orEmpty() }
            val configured = synchronized(lock) { configuredWidgetProvidersByEnv[envId].orEmpty() }
            val ledger = fetchedLedgers[envId] ?: synchronized(lock) { usageLedgerByEnv[envId] }
            environments.add(
                parseLedgerToEnvironmentSummary(
                    environmentId = envId,
                    label = host.label.ifBlank { envId },
                    // P1-15: Host MachineRef.nodeId is host.environmentId (UUID), NOT Pen transport host.nodeId.
                    localNodeId = host.environmentId,
                    connected = connected,
                    ledger = ledger,
                    window = window,
                    cachedLimits = cachedLimits,
                    configured = configured,
                ),
            )
        }
        return UsageSnapshotData(window = window, environments = environments)
    }

    internal fun parseLedgerToEnvironmentSummary(
        environmentId: String,
        label: String,
        localNodeId: String,
        connected: Boolean,
        ledger: JSONObject?,
        window: UsageWindowRequest,
        cachedLimits: List<UsageLimitGroup> = emptyList(),
        configured: Set<UsageProviderKind> = emptySet(),
    ): UsageEnvironmentSummary {
        val bucket = ledger?.let { selectLedgerBucket(it, window) }
        val totals = bucket?.optJSONObject("totals")
        val byProvider = parseProviderSlices(bucket?.optJSONArray("byProvider"))
        val byModel = parseModelSummaries(bucket?.optJSONArray("byModel"))
        val byDay = parseDailyBuckets(bucket?.optJSONArray("byDay"))
        val byHour = parseHourlyBuckets(bucket?.optJSONArray("byHour"))
        val totalEvents = totals?.optLong("eventCount", 0L) ?: 0L
        val unpricedEvents = totals?.optLong("unpricedEventCount", 0L) ?: 0L
        val unpricedShare = if (totalEvents > 0L) unpricedEvents.toDouble() / totalEvents.toDouble() else 0.0
        val derivedConfigured = LinkedHashSet<UsageProviderKind>().apply {
            addAll(configured)
            byProvider.forEach { add(it.provider) }
            cachedLimits.forEach { add(it.provider) }
        }
        return UsageEnvironmentSummary(
            environmentId = environmentId,
            label = label.ifBlank { environmentId },
            localNodeId = localNodeId,
            connected = connected,
            enabled = true,
            hasSummary = ledger != null || cachedLimits.isNotEmpty() || connected,
            progress = UsageEnvironmentProgress(
                kind = if (ledger != null || cachedLimits.isNotEmpty()) UsageEnvProgressKind.READY else UsageEnvProgressKind.LOADING,
            ),
            totalTokens = totals?.optLong("totalTokens", 0L) ?: 0L,
            costUsd = totals?.optDouble("effectiveCostUsd", 0.0)?.takeIf { !it.isNaN() } ?: 0.0,
            cachedInputTokens = totals?.optLong("cacheReadTokens", 0L) ?: 0L,
            uncachedInputTokens = totals?.optLong("inputTokens", 0L) ?: 0L,
            cacheWriteTokens = totals?.optLong("cacheWriteTokens", 0L) ?: 0L,
            outputTokens = totals?.optLong("outputTokens", 0L) ?: 0L,
            reasoningTokens = totals?.optLong("reasoningTokens", 0L) ?: 0L,
            sessions = bucket?.optJSONArray("bySession")?.length() ?: 0,
            recordCount = totalEvents.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(),
            unpricedShare = unpricedShare,
            daily = byDay,
            hourly = byHour,
            providers = byProvider,
            models = byModel,
            limitGroups = cachedLimits,
            configuredWidgetProviders = derivedConfigured,
        )
    }

    private fun parseLimitGroup(
        environmentId: String,
        providerKind: UsageProviderKind,
        providerLabel: String,
        fallbackInstanceId: String,
        usageObj: JSONObject,
        nowMs: Long,
    ): UsageLimitGroup? {
        val instId = usageObj.optNonNullString("providerInstanceId").trim().ifEmpty { fallbackInstanceId }
        val checkedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(usageObj.optNonNullString("checkedAt")) ?: nowMs
        val statusRaw = usageObj.optNonNullString("status").trim().lowercase(Locale.US)
        val statusDetail = usageObj.optNonNullString("statusDetail").trim().takeIf { it.isNotEmpty() }
        val windowsArr = usageObj.optJSONArray("windows") ?: JSONArray()
        val windows = ArrayList<UsageLimitWindow>(windowsArr.length())
        var anyExhausted = false
        for (w in 0 until windowsArr.length()) {
            val wObj = windowsArr.optJSONObject(w) ?: continue
            val wId = wObj.optNonNullString("id").trim().ifEmpty { "window-$w" }
            val label = wObj.optNonNullString("label").trim().ifEmpty { wId }
            val kind = when (wObj.optNonNullString("kind").trim().lowercase(Locale.US)) {
                "session" -> UsageLimitWindowKind.SESSION
                "weekly" -> UsageLimitWindowKind.WEEKLY
                else -> UsageLimitWindowKind.OTHER
            }
            val usedPercent = wObj.optDouble("usedPercent", 0.0).takeIf { !it.isNaN() }?.coerceIn(0.0, 100.0) ?: 0.0
            val resetsAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(wObj.optNonNullString("resetsAt"))
            val durationMins = if (wObj.has("windowDurationMins") && !wObj.isNull("windowDurationMins")) {
                wObj.optInt("windowDurationMins", 0).takeIf { it > 0 }
            } else {
                null
            }
            if (wObj.optBoolean("exhausted", false)) anyExhausted = true
            windows.add(
                UsageLimitWindow(
                    id = wId,
                    label = label,
                    kind = kind,
                    usedPercent = usedPercent,
                    resetsAtEpochMs = resetsAtMs,
                    windowDurationMins = durationMins,
                ),
            )
        }
        val accountStatus = when {
            statusRaw == "unavailable" -> UsageLimitAccountStatus.UNKNOWN
            anyExhausted -> UsageLimitAccountStatus.BLOCKED
            windows.isEmpty() -> UsageLimitAccountStatus.UNKNOWN
            else -> UsageLimitAccountStatus.READY
        }
        val accountKey = usageObj.optNonNullString("accountKey").trim().ifEmpty { "$environmentId:$instId" }
        val accountLabel = usageObj.optNonNullString("accountLabel").trim().takeIf { it.isNotEmpty() }
        val account = UsageLimitAccount(
            key = accountKey,
            accountId = instId.ifEmpty { providerKind.id },
            environmentId = environmentId,
            provider = providerKind,
            displayName = accountLabel ?: providerLabel,
            email = accountLabel,
            status = accountStatus,
            note = statusDetail,
            sourceLabel = providerLabel,
            observedAtEpochMs = checkedAtMs,
            aggregated = true,
            windows = windows,
        )
        return UsageLimitGroup(
            id = "$environmentId:$instId",
            provider = providerKind,
            origin = UsageLimitOriginKind.LOGIN,
            title = providerLabel,
            detail = statusDetail,
            groupWindows = windows,
            accounts = listOf(account),
        )
    }

    private fun selectLedgerBucket(ledger: JSONObject, window: UsageWindowRequest): JSONObject? {
        if (window.resolution == UsageResolution.HOUR) {
            return ledger.optJSONObject("today") ?: ledger.optJSONObject("week7d") ?: ledger.optJSONObject("all")
        }
        val spanDays = estimateWindowDays(window.sinceDay, window.untilDay)
        val key = when {
            spanDays <= 1 -> "today"
            spanDays <= 8 -> "week7d"
            spanDays <= 35 -> "month30d"
            spanDays <= 92 -> "quarter90d"
            else -> "all"
        }
        return ledger.optJSONObject(key)
            ?: ledger.optJSONObject("week7d")
            ?: ledger.optJSONObject("all")
            ?: ledger.optJSONObject("today")
    }

    private fun estimateWindowDays(sinceDay: String, untilDay: String): Int {
        val s = LiveGoatCoreClientProjections.parseRfc3339Ms("${sinceDay.trim()}T00:00:00Z") ?: return 7
        val u = LiveGoatCoreClientProjections.parseRfc3339Ms("${untilDay.trim()}T00:00:00Z") ?: return 7
        val diff = ((u - s) / 86_400_000L).toInt()
        return (diff + 1).coerceAtLeast(1)
    }

    private fun parseProviderSlices(arr: JSONArray?): List<UsageProviderSlice> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
                val agg = row.optJSONObject("aggregate") ?: continue
                add(
                    UsageProviderSlice(
                        provider = kind,
                        totalTokens = agg.optLong("totalTokens", 0L),
                        costUsd = agg.optDouble("effectiveCostUsd", 0.0).takeIf { !it.isNaN() } ?: 0.0,
                    ),
                )
            }
        }
    }

    private fun parseModelSummaries(arr: JSONArray?): List<UsageModelSummary> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val row = arr.optJSONObject(i) ?: continue
                val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
                val modelId = row.optNonNullString("model").trim().ifEmpty { continue }
                val agg = row.optJSONObject("aggregate") ?: continue
                add(
                    UsageModelSummary(
                        modelId = modelId,
                        displayName = modelId,
                        provider = kind,
                        totalTokens = agg.optLong("totalTokens", 0L),
                        costUsd = agg.optDouble("effectiveCostUsd", 0.0).takeIf { !it.isNaN() },
                    ),
                )
            }
        }
    }

    private fun parseDailyBuckets(arr: JSONArray?): List<UsageDayBucket> {
        if (arr == null) return emptyList()
        val grouped = LinkedHashMap<String, MutableList<Pair<UsageProviderSlice, Int>>>()
        for (i in 0 until arr.length()) {
            val row = arr.optJSONObject(i) ?: continue
            val day = row.optNonNullString("day").trim().ifEmpty { continue }
            val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
            val agg = row.optJSONObject("aggregate") ?: continue
            val sessions = row.optInt("sessionCount", 0)
            val slice = UsageProviderSlice(
                provider = kind,
                totalTokens = agg.optLong("totalTokens", 0L),
                costUsd = agg.optDouble("effectiveCostUsd", 0.0).takeIf { !it.isNaN() } ?: 0.0,
                sessions = sessions,
            )
            grouped.getOrPut(day) { ArrayList() }.add(slice to sessions)
        }
        return grouped.entries.map { (day, entries) ->
            UsageDayBucket(
                day = day,
                totalTokens = entries.sumOf { it.first.totalTokens },
                costUsd = entries.sumOf { it.first.costUsd },
                sessions = entries.sumOf { it.second },
                byProvider = entries.map { it.first },
            )
        }
    }

    private fun parseHourlyBuckets(arr: JSONArray?): List<UsageHourlyBucket> {
        if (arr == null) return emptyList()
        val grouped = LinkedHashMap<String, MutableList<Pair<UsageProviderSlice, Int>>>()
        for (i in 0 until arr.length()) {
            val row = arr.optJSONObject(i) ?: continue
            val hour = row.optNonNullString("hour").trim().ifEmpty { continue }
            val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
            val agg = row.optJSONObject("aggregate") ?: continue
            val sessions = row.optInt("sessionCount", 0)
            val slice = UsageProviderSlice(
                provider = kind,
                totalTokens = agg.optLong("totalTokens", 0L),
                costUsd = agg.optDouble("effectiveCostUsd", 0.0).takeIf { !it.isNaN() } ?: 0.0,
                sessions = sessions,
            )
            grouped.getOrPut(hour) { ArrayList() }.add(slice to sessions)
        }
        return grouped.entries.map { (hour, entries) ->
            UsageHourlyBucket(
                hourIso = hour,
                totalTokens = entries.sumOf { it.first.totalTokens },
                costUsd = entries.sumOf { it.first.costUsd },
                sessions = entries.sumOf { it.second },
                byProvider = entries.map { it.first },
            )
        }
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    companion object {
        internal fun mapEffortToWire(rawEffort: String): String? = when (rawEffort.trim().lowercase(Locale.US)) {
            "minimal" -> "minimal"
            "low" -> "low"
            "medium", "med" -> "medium"
            "high" -> "high"
            "xhigh" -> "xhigh"
            "max" -> "max"
            else -> null
        }

        internal fun mapSelectionToRuntimeMode(rawMode: String): String? = when (rawMode.trim().lowercase(Locale.US)) {
            "approval-required", "approval_required", "ask" -> "approval-required"
            "auto-accept-edits", "auto_accept_edits", "edits" -> "auto-accept-edits"
            "auto" -> "auto"
            "full-access", "full_access", "full" -> "full-access"
            else -> null
        }

        internal fun mapSelectionToInteractionMode(rawMode: String): String? = when (rawMode.trim().lowercase(Locale.US)) {
            "plan" -> "plan"
            "code", "default" -> "default"
            else -> null
        }

        internal fun encodeAttachmentWire(attachment: ComposerAttachment): JSONObject? {
            val id = attachment.id.trim()
            val name = attachment.name.trim()
            val mimeType = attachment.mimeType?.trim().orEmpty()
            val sizeBytes = attachment.sizeBytes ?: 0L
            if (id.isEmpty() || name.isEmpty() || mimeType.isEmpty() || sizeBytes <= 0L) return null
            val wireType = if (attachment.kind == AttachmentKind.IMAGE || mimeType.startsWith("image/", ignoreCase = true)) {
                "image"
            } else {
                "file"
            }
            return JSONObject().apply {
                put("type", wireType)
                put("id", id)
                put("name", name)
                put("mimeType", mimeType)
                put("sizeBytes", sizeBytes)
            }
        }
    }
}
