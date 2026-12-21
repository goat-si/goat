package si.goat.mobile.features.usage

import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.settings.provideraccounts.LiveProviderAccountsStore
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection

/**
 * Thread-safe host catalog & usage-ledger store for [LiveGoatCoreClient]:
 * - Parses `HostFrame::Providers` (`subscribe_providers`) for composer model options,
 *   `(environmentId, modelId) -> providerInstanceId` resolution, and provider rate-limit windows.
 * - Delegates `HostFrame::Usage` / `query_usage` ledger projection and fleet aggregation to Rust
 *   `UsageAndQueueOpsHandle` (`usage_project_ledger_json` / `usage_aggregate_fleet_json`,
 *   `usage_queue.rs`) via [DirectFleetBoardUsageUniFfi], with a compact fallback for stub tests.
 * - Builds canonical `change_thread` and `send_input` payloads preserving model/effort/mode/attachments.
 */
internal class LiveGoatCoreClientUsageAndCatalog(
    private val clockMs: () -> Long,
) {
    private val lock = Any()
    private val usageOps = RustWave2UsageQueueAdapter.createHandle()
    internal val providerAccountsStore = LiveProviderAccountsStore()
    private val instanceByEnvAndModel = HashMap<String, LinkedHashMap<String, String>>()
    private val instancesByEnvAndModel = HashMap<String, HashMap<String, LinkedHashSet<String>>>()
    private val descriptorsByEnv = HashMap<String, HashMap<Pair<String, String>, ModelDescriptorsRecord>>()
    private val modelsByEnv = HashMap<String, List<ComposerModelOption>>()
    private val configuredWidgetProvidersByEnv = HashMap<String, Set<UsageProviderKind>>()
    private val limitGroupsByEnv = HashMap<String, List<UsageLimitGroup>>()
    private val usageLedgerByEnv = HashMap<String, JSONObject>()
    private val _providersVersion = MutableStateFlow(0L)
    val providersVersion: StateFlow<Long> = _providersVersion

    fun clearEnvironment(environmentId: String) {
        usageOps.removeEnvironmentUsage(environmentId)
        providerAccountsStore.clearEnvironment(environmentId)
        ProviderSlashCommandParser.clearEnvironment(environmentId)
        synchronized(lock) {
            instanceByEnvAndModel.remove(environmentId)
            instancesByEnvAndModel.remove(environmentId)
            descriptorsByEnv.remove(environmentId)
            modelsByEnv.remove(environmentId)
            configuredWidgetProvidersByEnv.remove(environmentId)
            limitGroupsByEnv.remove(environmentId)
            usageLedgerByEnv.remove(environmentId)
        }
        _providersVersion.value += 1L
    }

    fun handleProvidersFrame(environmentId: String, root: JSONObject, canonicalEnvId: String? = null) {
        val providersArr = root.optJSONArray("providers") ?: return
        val wireTargetEnv = root.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()
            ?.takeIf { it.isNotEmpty() } ?: environmentId
        val targetEnv = canonicalEnvId?.trim()?.takeIf { it.isNotEmpty() } ?: wireTargetEnv
        // Paired phones manage directly paired host providers only (iOS LiveGoatCoreClient+ProviderAccounts.swift:229).
        if (root.isNull("machine")) {
            providerAccountsStore.receiveProvidersFrame(environmentId, root)
        }
        ProviderSlashCommandParser.parseAndStore(targetEnv, wireTargetEnv, providersArr)
        val instanceMap = LinkedHashMap<String, String>()
        val instancesMap = HashMap<String, LinkedHashSet<String>>()
        val descriptorMap = HashMap<Pair<String, String>, ModelDescriptorsRecord>()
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

            val rawModels = provider.optJSONObject("probe")?.optJSONArray("models") ?: provider.optJSONArray("models")
            if (rawModels != null) {
                for (m in 0 until rawModels.length()) {
                    val rawModel = rawModels.optJSONObject(m) ?: continue
                    val slug = rawModel.optNonNullString("slug").trim()
                        .ifEmpty { rawModel.optNonNullString("id").trim() }
                    if (slug.isEmpty() || instanceId.isEmpty()) continue
                    val previous = instanceMap[slug]
                    instanceMap[slug] = if (previous == null || previous == instanceId) instanceId else ""
                    instancesMap.getOrPut(slug) { LinkedHashSet() }.add(instanceId)
                    val parsedDescriptors = ModelSwitchOptionsSanitizer.parseModelDescriptors(rawModel)
                    descriptorMap[instanceId to slug] = parsedDescriptors
                    if (seenModels.add("$instanceId\u0000$slug")) {
                        val displayName = rawModel.optNonNullString("name").trim()
                            .ifEmpty { rawModel.optNonNullString("displayName").trim() }
                            .ifEmpty { rawModel.optNonNullString("label").trim() }
                            .ifEmpty { slug }
                        val efforts = parsedDescriptors.uiEffortLabels()
                        modelOptions.add(
                            ComposerModelOption(
                                id = slug, label = displayName, provider = providerLabel,
                                providerInstanceId = instanceId,
                                efforts = efforts,
                                modes = parsedDescriptors.uiModes(),
                            ),
                        )
                    }
                }
            }
            val usageObj = provider.optJSONObject("usage")
            if (usageObj != null && usageKind != null) {
                limitGroups.add(parseLimitGroup(targetEnv, usageKind, providerLabel, instanceId, usageObj, nowMs))
            }
        }

        val topUsageArr = root.optJSONArray("usage")
        if (topUsageArr != null) {
            for (u in 0 until topUsageArr.length()) {
                val usageObj = topUsageArr.optJSONObject(u) ?: continue
                val instId = usageObj.optNonNullString("providerInstanceId").trim()
                val usageKind = UsageProviderKind.fromId(instId)
                    ?: UsageProviderKind.fromId(instId.substringBefore(':').substringBefore('-')) ?: continue
                configuredProviders.add(usageKind)
                if (limitGroups.none { it.id == "$targetEnv:$instId" }) {
                    limitGroups.add(parseLimitGroup(targetEnv, usageKind, usageKind.label, instId, usageObj, nowMs))
                }
            }
        }

        synchronized(lock) {
            instanceByEnvAndModel[targetEnv] = instanceMap
            instancesByEnvAndModel[targetEnv] = instancesMap
            descriptorsByEnv[targetEnv] = descriptorMap
            modelsByEnv[targetEnv] = modelOptions
            if (wireTargetEnv != targetEnv) {
                instanceByEnvAndModel[wireTargetEnv] = instanceMap
                instancesByEnvAndModel[wireTargetEnv] = instancesMap
                descriptorsByEnv[wireTargetEnv] = descriptorMap
                modelsByEnv[wireTargetEnv] = modelOptions
            }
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
        synchronized(lock) { usageLedgerByEnv[environmentId] = snapshot }
    }

    fun availableModels(environmentId: String): List<ComposerModelOption> =
        synchronized(lock) { modelsByEnv[environmentId].orEmpty() }

    fun providerInstanceId(
        environmentId: String,
        modelId: String,
        preferredInstanceId: String? = null,
    ): String? = synchronized(lock) {
        val normalizedModel = modelId.trim()
        val preferred = preferredInstanceId?.trim()?.takeIf { it.isNotEmpty() }
        if (preferred != null) {
            val validSet = instancesByEnvAndModel[environmentId]?.get(normalizedModel)
            return@synchronized if (validSet != null && preferred in validSet) preferred else null
        }
        instanceByEnvAndModel[environmentId]?.get(normalizedModel)?.takeIf { it.isNotEmpty() }
    }

    fun descriptorsFor(
        environmentId: String,
        instanceId: String,
        modelId: String,
        fallbackEnvId: String? = null,
    ): ModelDescriptorsRecord? = synchronized(lock) {
        val key = instanceId.trim() to modelId.trim()
        descriptorsByEnv[environmentId]?.get(key)
            ?: fallbackEnvId?.takeIf { it.isNotBlank() && it != environmentId }?.let { descriptorsByEnv[it]?.get(key) }
    }

    fun buildChangeThreadParams(
        environmentId: String,
        rawThreadId: String,
        selection: ComposerSelection,
        current: ComposerSelection,
        fallbackEnvId: String? = null,
        explicitPersistence: Boolean? = null,
    ): JSONObject? {
        val params = JSONObject().put("threadId", rawThreadId)
        val modelId = selection.modelId.trim()
        if (modelId.isNotEmpty()) {
            val (allowed, uniqueInstance, catalogLoaded, effectiveEnv) = synchronized(lock) {
                val primaryLoaded = instancesByEnvAndModel.containsKey(environmentId)
                val envToUse = when {
                    primaryLoaded && (instancesByEnvAndModel[environmentId]?.containsKey(modelId) == true || fallbackEnvId.isNullOrBlank()) -> environmentId
                    !fallbackEnvId.isNullOrBlank() && instancesByEnvAndModel.containsKey(fallbackEnvId) -> fallbackEnvId
                    else -> environmentId
                }
                val allowedSet = instancesByEnvAndModel[envToUse]?.get(modelId)
                val unique = instanceByEnvAndModel[envToUse]?.get(modelId)?.takeIf { it.isNotEmpty() }
                Quad(allowedSet, unique, instancesByEnvAndModel.containsKey(envToUse), envToUse)
            }
            val instance = ModelSwitchOptionsSanitizer.resolveInstanceId(
                requestedInstanceId = selection.providerInstanceId,
                currentSelection = current,
                modelId = modelId,
                allowedInstancesForModel = allowed,
                uniqueCatalogInstance = uniqueInstance,
                catalogLoadedForEnv = catalogLoaded,
            ) ?: return null
            val descriptors = descriptorsFor(effectiveEnv, instance, modelId, fallbackEnvId)
            val mergedExistingOptions = LinkedHashMap<String, ComposerOptionValue>(current.optionSelections).apply {
                putAll(selection.optionSelections)
            }
            val sanitizedOptions = ModelSwitchOptionsSanitizer.buildSanitizedOptions(
                effort = selection.effort,
                mode = selection.mode,
                descriptorRecord = descriptors,
                existingOptions = mergedExistingOptions,
                explicitPersistence = explicitPersistence,
            )
            val selectionObj = JSONObject().put("instanceId", instance).put("model", modelId).apply {
                if (sanitizedOptions.length() > 0) {
                    put("options", sanitizedOptions)
                }
            }
            params.put("modelSelection", selectionObj)
        }
        val requestedRuntime = ComposerRuntimeMode.fromRaw(selection.runtimeMode)?.wireValue
        val currentRuntime = ComposerRuntimeMode.fromRaw(current.runtimeMode)?.wireValue
        val resolvedRuntime = when {
            requestedRuntime != null && (requestedRuntime != currentRuntime || modelId.isEmpty()) -> requestedRuntime
            else -> mapSelectionToRuntimeMode(selection.mode)
        }
        resolvedRuntime?.let { params.put("runtimeMode", it) }
        mapSelectionToInteractionMode(selection.mode)?.let { params.put("interactionMode", it) }
        return params
    }

    private data class Quad<A, B, C, D>(val a: A, val b: B, val c: C, val d: D)

    fun buildUsageSnapshot(
        window: UsageWindowRequest,
        targetHosts: List<PersistedPairedHost>,
        connectedEnvIds: Set<String>,
        fetchedLedgers: Map<String, JSONObject>,
    ): UsageSnapshotData {
        val limitsSnapshot = synchronized(lock) { HashMap(limitGroupsByEnv) }
        val environments = targetHosts.map { host ->
            val envId = host.environmentId
            val cachedLimits = limitsSnapshot[envId].orEmpty()
            val configured = synchronized(lock) { configuredWidgetProvidersByEnv[envId].orEmpty() }
            val ledger = fetchedLedgers[envId] ?: synchronized(lock) { usageLedgerByEnv[envId] }
            parseLedgerToEnvironmentSummary(
                environmentId = envId,
                label = host.label.ifBlank { envId },
                localNodeId = host.environmentId,
                connected = envId in connectedEnvIds,
                ledger = ledger,
                window = window,
                cachedLimits = cachedLimits,
                configured = configured,
            )
        }
        val fleetOverview = UsageFleetHydrator.buildDefaultFleetOverview(targetHosts, connectedEnvIds)
        return UsageSnapshotData(
            window = window,
            environments = environments,
            peers = emptyList(),
            fleetOverview = fleetOverview,
        )
    }

    /** Delegates fleet usage aggregation to Rust `usage_aggregate_fleet_json` (falling back to `UsageAndQueueOpsHandle`). */
    fun aggregateFleetUsageJson(
        environmentsJson: String,
        fleetOverviewJson: String? = null,
        nowEpochMs: Long = clockMs(),
    ): RustUsageQueueEnvelope =
        DirectFleetBoardUsageUniFfi.usageAggregateFleetJson(environmentsJson, fleetOverviewJson, nowEpochMs)
            ?: usageOps.fleetUsageSummaryJson(fleetOverviewJson, nowEpochMs)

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
        val resolvedLabel = label.ifBlank { environmentId }
        if (ledger != null) {
            val rawLedgerJson = ledger.toString()
            val effectiveSince = if (window.resolution == UsageResolution.HOUR) window.untilDay else window.sinceDay
            val nowMs = clockMs()
            DirectFleetBoardUsageUniFfi.usageProjectLedgerJson(
                environmentId = environmentId,
                label = resolvedLabel,
                rawLedgerJson = rawLedgerJson,
                sinceDay = effectiveSince,
                untilDay = window.untilDay,
                nowEpochMs = nowMs,
                fallbackLimitsJson = null,
            )?.let { envelope ->
                decodeRustProjectedSummary(
                    envelope = envelope,
                    environmentId = environmentId,
                    label = resolvedLabel,
                    localNodeId = localNodeId,
                    connected = connected,
                    cachedLimits = cachedLimits,
                    configured = configured,
                )?.let { return it }
            }
            runCatching {
                usageOps.recordEnvironmentUsageJson(
                    environmentId = environmentId,
                    label = resolvedLabel,
                    rawLedgerJson = rawLedgerJson,
                    sinceDay = effectiveSince,
                    untilDay = window.untilDay,
                    nowEpochMs = nowMs,
                    fallbackLimitsJson = null,
                )
            }
        }
        return parseLedgerFallback(
            environmentId, resolvedLabel, localNodeId, connected, ledger, window, cachedLimits, configured,
        )
    }

    private fun decodeRustProjectedSummary(
        envelope: RustUsageQueueEnvelope,
        environmentId: String,
        label: String,
        localNodeId: String,
        connected: Boolean,
        cachedLimits: List<UsageLimitGroup>,
        configured: Set<UsageProviderKind>,
    ): UsageEnvironmentSummary? {
        val root = runCatching { JSONObject(envelope.payloadJson) }.getOrNull() ?: return null
        val data = root.optJSONObject("data") ?: root
        val totals = data.optJSONObject("totals") ?: JSONObject()
        val providers = buildList {
            val arr = data.optJSONArray("providers")
            for (i in 0 until (arr?.length() ?: 0)) {
                val row = arr?.optJSONObject(i) ?: continue
                val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
                add(UsageProviderSlice(kind, row.optLong("totalTokens", 0L), row.optFiniteDouble("costUsd"), row.optInt("sessions", 0)))
            }
        }
        val models = buildList {
            val arr = data.optJSONArray("models")
            for (i in 0 until (arr?.length() ?: 0)) {
                val row = arr?.optJSONObject(i) ?: continue
                val kind = UsageProviderKind.fromId(row.optNonNullString("provider")) ?: continue
                val model = row.optNonNullString("model").trim().ifEmpty { continue }
                add(UsageModelSummary(model, model, kind, row.optLong("totalTokens", 0L), row.optFiniteDouble("costUsd")))
            }
        }
        fun decodeBuckets(arr: JSONArray?): List<Pair<String, Triple<Long, Double, Pair<Int, List<UsageProviderSlice>>>>> = buildList {
            for (i in 0 until (arr?.length() ?: 0)) {
                val row = arr?.optJSONObject(i) ?: continue
                val key = row.optNonNullString("key").trim().ifEmpty { continue }
                val slices = buildList {
                    val byProv = row.optJSONArray("byProvider")
                    for (j in 0 until (byProv?.length() ?: 0)) {
                        val p = byProv?.optJSONObject(j) ?: continue
                        val k = UsageProviderKind.fromId(p.optNonNullString("provider")) ?: continue
                        add(UsageProviderSlice(k, p.optLong("totalTokens", 0L), p.optFiniteDouble("costUsd"), p.optInt("sessions", 0)))
                    }
                }
                add(key to Triple(row.optLong("totalTokens", 0L), row.optFiniteDouble("costUsd"), row.optInt("sessions", 0) to slices))
            }
        }
        val daily = decodeBuckets(data.optJSONArray("daily")).map { (k, v) ->
            UsageDayBucket(k, v.first, v.second, v.third.first, v.third.second)
        }
        val hourly = decodeBuckets(data.optJSONArray("hourly")).map { (k, v) ->
            UsageHourlyBucket(k, v.first, v.second, v.third.first, v.third.second)
        }
        val derivedConfigured = LinkedHashSet<UsageProviderKind>().apply {
            addAll(configured)
            val rustConfigured = data.optJSONArray("configuredWidgetProviders")
            for (i in 0 until (rustConfigured?.length() ?: 0)) {
                UsageProviderKind.fromId(rustConfigured?.optString(i, "").orEmpty())?.let(::add)
            }
            providers.forEach { add(it.provider) }
            cachedLimits.forEach { add(it.provider) }
        }
        return UsageEnvironmentSummary(
            environmentId = environmentId,
            label = label,
            localNodeId = localNodeId,
            connected = connected,
            enabled = data.optBoolean("enabled", true),
            hasSummary = true,
            progress = UsageEnvironmentProgress(kind = UsageEnvProgressKind.READY),
            totalTokens = totals.optLong("totalTokens", 0L),
            costUsd = totals.optFiniteDouble("costUsd"),
            cachedInputTokens = totals.optLong("cachedInputTokens", 0L),
            uncachedInputTokens = totals.optLong("uncachedInputTokens", 0L),
            cacheWriteTokens = totals.optLong("cacheCreationTokens", 0L),
            outputTokens = totals.optLong("outputTokens", 0L),
            reasoningTokens = totals.optLong("reasoningTokens", 0L),
            sessions = totals.optInt("sessions", 0),
            recordCount = totals.optInt("records", 0),
            unpricedShare = totals.optFiniteDouble("unpricedShare"),
            daily = daily,
            hourly = hourly,
            providers = providers,
            models = models,
            limitGroups = cachedLimits,
            configuredWidgetProviders = derivedConfigured,
        )
    }

    private fun parseLedgerFallback(
        environmentId: String,
        label: String,
        localNodeId: String,
        connected: Boolean,
        ledger: JSONObject?,
        window: UsageWindowRequest,
        cachedLimits: List<UsageLimitGroup>,
        configured: Set<UsageProviderKind>,
    ): UsageEnvironmentSummary {
        val bucket = ledger?.let { selectLedgerBucket(it, window) }
        val totals = bucket?.optJSONObject("totals")
        val byProvider = buildList {
            val arr = bucket?.optJSONArray("byProvider")
            for (i in 0 until (arr?.length() ?: 0)) {
                val row = arr?.optJSONObject(i) ?: continue
                val kind = RustWave2UsageQueueAdapter.normalizeProviderKind(row.optNonNullString("provider"))?.let(UsageProviderKind::fromId) ?: continue
                val agg = row.optJSONObject("aggregate") ?: continue
                add(UsageProviderSlice(kind, agg.optLong("totalTokens", 0L), agg.optFiniteDouble("effectiveCostUsd")))
            }
        }
        val byModel = buildList {
            val arr = bucket?.optJSONArray("byModel")
            for (i in 0 until (arr?.length() ?: 0)) {
                val row = arr?.optJSONObject(i) ?: continue
                val kind = RustWave2UsageQueueAdapter.normalizeProviderKind(row.optNonNullString("provider"))?.let(UsageProviderKind::fromId) ?: continue
                val modelId = row.optNonNullString("model").trim().ifEmpty { continue }
                val agg = row.optJSONObject("aggregate") ?: continue
                add(UsageModelSummary(modelId, modelId, kind, agg.optLong("totalTokens", 0L), agg.optFiniteDouble("effectiveCostUsd")))
            }
        }
        val totalEvents = totals?.optLong("eventCount", 0L) ?: 0L
        val unpricedEvents = totals?.optLong("unpricedEventCount", 0L) ?: 0L
        val derivedConfigured = LinkedHashSet<UsageProviderKind>().apply {
            addAll(configured)
            byProvider.forEach { add(it.provider) }
            cachedLimits.forEach { add(it.provider) }
        }
        return UsageEnvironmentSummary(
            environmentId = environmentId,
            label = label,
            localNodeId = localNodeId,
            connected = connected,
            enabled = true,
            hasSummary = ledger != null || cachedLimits.isNotEmpty() || connected,
            progress = UsageEnvironmentProgress(
                kind = if (ledger != null || cachedLimits.isNotEmpty()) UsageEnvProgressKind.READY else UsageEnvProgressKind.LOADING,
            ),
            totalTokens = totals?.optLong("totalTokens", 0L) ?: 0L,
            costUsd = totals?.optFiniteDouble("effectiveCostUsd") ?: 0.0,
            cachedInputTokens = totals?.optLong("cacheReadTokens", 0L) ?: 0L,
            uncachedInputTokens = totals?.optLong("inputTokens", 0L) ?: 0L,
            cacheWriteTokens = totals?.optLong("cacheWriteTokens", 0L) ?: 0L,
            outputTokens = totals?.optLong("outputTokens", 0L) ?: 0L,
            reasoningTokens = totals?.optLong("reasoningTokens", 0L) ?: 0L,
            sessions = bucket?.optJSONArray("bySession")?.length() ?: 0,
            recordCount = totalEvents.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(),
            unpricedShare = if (totalEvents > 0L) unpricedEvents.toDouble() / totalEvents.toDouble() else 0.0,
            daily = parseGroupedBuckets(bucket?.optJSONArray("byDay"), "day").map { (k, e) ->
                UsageDayBucket(k, e.sumOf { it.first.totalTokens }, e.sumOf { it.first.costUsd }, e.sumOf { it.second }, e.map { it.first })
            },
            hourly = parseGroupedBuckets(bucket?.optJSONArray("byHour"), "hour").map { (k, e) ->
                UsageHourlyBucket(k, e.sumOf { it.first.totalTokens }, e.sumOf { it.first.costUsd }, e.sumOf { it.second }, e.map { it.first })
            },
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
    ): UsageLimitGroup {
        val instId = usageObj.optNonNullString("providerInstanceId").trim().ifEmpty { fallbackInstanceId }
        val checkedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(usageObj.optNonNullString("checkedAt")) ?: nowMs
        val statusRaw = usageObj.optNonNullString("status").trim().lowercase(Locale.US)
        val statusDetail = usageObj.optNonNullString("statusDetail").trim().takeIf { it.isNotEmpty() }
        val windowsArr = usageObj.optJSONArray("windows") ?: JSONArray()
        var anyExhausted = false
        val windows = buildList(windowsArr.length()) {
            for (w in 0 until windowsArr.length()) {
                val wObj = windowsArr.optJSONObject(w) ?: continue
                val wId = wObj.optNonNullString("id").trim().ifEmpty { "window-$w" }
                val kind = when (wObj.optNonNullString("kind").trim().lowercase(Locale.US)) {
                    "session" -> UsageLimitWindowKind.SESSION; "weekly" -> UsageLimitWindowKind.WEEKLY; else -> UsageLimitWindowKind.OTHER
                }
                if (wObj.optBoolean("exhausted", false)) anyExhausted = true
                add(
                    UsageLimitWindow(
                        id = wId,
                        label = wObj.optNonNullString("label").trim().ifEmpty { wId },
                        kind = kind,
                        usedPercent = wObj.optFiniteDouble("usedPercent").coerceIn(0.0, 100.0),
                        resetsAtEpochMs = LiveGoatCoreClientProjections.parseRfc3339Ms(wObj.optNonNullString("resetsAt")),
                        windowDurationMins = if (wObj.has("windowDurationMins") && !wObj.isNull("windowDurationMins")) wObj.optInt("windowDurationMins", 0).takeIf { it > 0 } else null,
                    ),
                )
            }
        }
        val accountStatus = when {
            statusRaw == "unavailable" -> UsageLimitAccountStatus.UNKNOWN
            anyExhausted -> UsageLimitAccountStatus.BLOCKED
            windows.isEmpty() -> UsageLimitAccountStatus.UNKNOWN
            else -> UsageLimitAccountStatus.READY
        }
        val accountLabel = usageObj.optNonNullString("accountLabel").trim().takeIf { it.isNotEmpty() }
        val resetCredits = parseResetCredits(usageObj.optJSONObject("resetCredits"))
        val account = UsageLimitAccount(
            key = usageObj.optNonNullString("accountKey").trim().ifEmpty { "$environmentId:$instId" },
            accountId = instId.ifEmpty { providerKind.id },
            environmentId = environmentId, provider = providerKind, displayName = accountLabel ?: providerLabel,
            email = accountLabel, status = accountStatus, note = statusDetail, sourceLabel = providerLabel,
            observedAtEpochMs = checkedAtMs, aggregated = true, windows = windows, resetCredits = resetCredits,
        )
        return UsageLimitGroup(
            id = "$environmentId:$instId", provider = providerKind, origin = UsageLimitOriginKind.LOGIN,
            title = providerLabel, detail = statusDetail, groupWindows = windows, accounts = listOf(account),
        )
    }

    private fun parseResetCredits(obj: JSONObject?): UsageResetCredits? {
        if (obj == null) return null
        val availableCount = obj.optInt("availableCount", -1).takeIf { it >= 0 } ?: return null
        val nextExpiresAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(obj.optNonNullString("nextExpiresAt"))
        val nextCreditId = obj.optNonNullString("nextCreditId").trim().takeIf { it.isNotEmpty() }
        val rawOptions = obj.optJSONArray("options")
        val options = if (rawOptions != null && rawOptions.length() > 0) {
            buildList(rawOptions.length()) {
                for (i in 0 until rawOptions.length()) {
                    val opt = rawOptions.optJSONObject(i) ?: continue
                    val cid = opt.optNonNullString("creditId").trim()
                    val label = opt.optNonNullString("label").trim()
                    if (cid.isEmpty() || label.isEmpty()) continue
                    val count = opt.optInt("availableCount", 0).coerceAtLeast(0)
                    val desc = opt.optNonNullString("description").trim()
                        .ifEmpty { "Redeeming a reset credit clears your current rate-limit window." }
                    add(
                        UsageResetCreditOption(
                            creditId = cid,
                            label = label,
                            remainingCount = count,
                            expiresAtEpochMs = LiveGoatCoreClientProjections.parseRfc3339Ms(opt.optNonNullString("expiresAt")),
                            confirmDescription = desc,
                        ),
                    )
                }
            }
        } else if (nextCreditId != null && availableCount > 0) {
            listOf(
                UsageResetCreditOption(
                    creditId = nextCreditId,
                    label = "Reset window",
                    remainingCount = availableCount,
                    expiresAtEpochMs = nextExpiresAtMs,
                    confirmDescription = "Redeeming a reset credit clears your current rate-limit window.",
                ),
            )
        } else {
            emptyList()
        }
        return UsageResetCredits(
            bankedCount = availableCount,
            nextExpiresAtEpochMs = nextExpiresAtMs,
            canManageProviders = true,
            options = options,
        )
    }

    private fun selectLedgerBucket(ledger: JSONObject, window: UsageWindowRequest): JSONObject? {
        if (window.resolution == UsageResolution.HOUR) {
            return ledger.optJSONObject("today") ?: ledger.optJSONObject("week7d") ?: ledger.optJSONObject("all")
        }
        val s = LiveGoatCoreClientProjections.parseRfc3339Ms("${window.sinceDay.trim()}T00:00:00Z")
        val u = LiveGoatCoreClientProjections.parseRfc3339Ms("${window.untilDay.trim()}T00:00:00Z")
        val days = if (s != null && u != null) (((u - s) / 86_400_000L).toInt() + 1).coerceAtLeast(1) else 7
        val key = when (days) {
            in Int.MIN_VALUE..1 -> "today"; in 2..8 -> "week7d"; in 9..35 -> "month30d"; in 36..92 -> "quarter90d"; else -> "all"
        }
        return ledger.optJSONObject(key) ?: ledger.optJSONObject("week7d") ?: ledger.optJSONObject("all") ?: ledger.optJSONObject("today")
    }

    private fun parseGroupedBuckets(arr: JSONArray?, keyField: String): Map<String, List<Pair<UsageProviderSlice, Int>>> {
        if (arr == null) return emptyMap()
        val grouped = LinkedHashMap<String, MutableList<Pair<UsageProviderSlice, Int>>>()
        for (i in 0 until arr.length()) {
            val row = arr.optJSONObject(i) ?: continue
            val bucketKey = row.optNonNullString(keyField).trim().ifEmpty { continue }
            val kind = RustWave2UsageQueueAdapter.normalizeProviderKind(row.optNonNullString("provider"))?.let(UsageProviderKind::fromId) ?: continue
            val agg = row.optJSONObject("aggregate") ?: continue
            val sessions = row.optInt("sessionCount", 0)
            grouped.getOrPut(bucketKey) { ArrayList() }.add(
                UsageProviderSlice(kind, agg.optLong("totalTokens", 0L), agg.optFiniteDouble("effectiveCostUsd"), sessions) to sessions,
            )
        }
        return grouped
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    private fun JSONObject.optFiniteDouble(key: String): Double =
        optDouble(key, 0.0).takeIf { !it.isNaN() && !it.isInfinite() } ?: 0.0

    companion object {
        internal fun mapEffortToWire(rawEffort: String): String? = when (rawEffort.trim().lowercase(Locale.US)) {
            "minimal", "min" -> "minimal"
            "low" -> "low"
            "medium", "med" -> "medium"
            "high" -> "high"
            "xhigh", "extra high", "extra_high", "extra-high" -> "xhigh"
            "max" -> "max"
            "persistent" -> "persistent"
            else -> null
        }

        internal fun mapSelectionToRuntimeMode(rawMode: String): String? =
            ComposerRuntimeMode.fromRaw(rawMode)?.wireValue

        internal fun mapSelectionToInteractionMode(rawMode: String): String? = when (rawMode.trim().lowercase(Locale.US)) {
            "plan" -> "plan"; "code", "default" -> "default"; else -> null
        }

        internal fun encodeAttachmentWire(attachment: ComposerAttachment): JSONObject? {
            val id = attachment.id.trim()
            val name = attachment.name.trim()
            val mimeType = attachment.mimeType?.trim().orEmpty()
            val sizeBytes = attachment.sizeBytes ?: 0L
            if (id.isEmpty() || name.isEmpty() || mimeType.isEmpty() || sizeBytes <= 0L) return null
            val wireType = if (attachment.kind == AttachmentKind.IMAGE || mimeType.startsWith("image/", ignoreCase = true)) "image" else "file"
            return JSONObject().put("type", wireType).put("id", id).put("name", name).put("mimeType", mimeType).put("sizeBytes", sizeBytes)
        }
    }
}
