package si.goat.mobile.features.usage

import java.util.Locale
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.RustHydratedThreadMetadata
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.settings.provideraccounts.LiveProviderAccountsStore
import si.goat.mobile.features.settings.provideraccounts.ProviderAccentPreferences
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelDetails
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerProviderSourceResolver
import si.goat.mobile.features.threads.ComposerRuntimeMode
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ProviderAccountLook
import si.goat.mobile.features.threads.ProviderAccountSeed
import si.goat.mobile.features.threads.maskProviderEmail
import si.goat.mobile.features.threads.maskProviderLabel
import si.goat.mobile.features.threads.providerAccountLooks
import si.goat.mobile.features.threads.providerInstanceDisplayName

/**
 * Thread-safe host catalog & usage-ledger store for [LiveGoatCoreClient]:
 * - Parses `HostFrame::Providers` for composer models, `providerInstanceId` resolution, and limits.
 * - Integrates R-19B `RustHydratedThreadMetadata` into canonical [ComposerSelection] snapshots.
 * - Delegates `HostFrame::Usage` / `query_usage` ledger projection and fleet aggregation to Rust
 *   `usage_project_ledger_json` / `usage_aggregate_fleet_json` via [DirectFleetBoardUsageUniFfi].
 */
internal class LiveGoatCoreClientUsageAndCatalog(
    private val clockMs: () -> Long,
) {
    private val lock = Any()
    private val usageOps = RustWave2UsageQueueAdapter.createHandle()
    internal val providerAccountsStore = LiveProviderAccountsStore()
    /** Colours picked on this phone. The live client replaces it with the stored ones before the first frame. */
    @Volatile internal var accentPreferences = ProviderAccentPreferences()
        set(value) { field = value; providerAccountsStore.accentPreferences = value }
    private class AccountSeeds(val pickEnvironmentId: String?, val seeds: List<ProviderAccountSeed>)
    private val accountSeedsByEnv = HashMap<String, AccountSeeds>()
    private val instanceByEnvAndModel = HashMap<String, LinkedHashMap<String, String>>()
    private val instancesByEnvAndModel = HashMap<String, HashMap<String, LinkedHashSet<String>>>()
    private val descriptorsByEnv = HashMap<String, HashMap<Pair<String, String>, ModelDescriptorsRecord>>()
    private val modelsByEnv = HashMap<String, List<ComposerModelOption>>()
    private val configuredWidgetProvidersByEnv = HashMap<String, Set<UsageProviderKind>>()
    private val providerDriversByEnv = HashMap<String, Map<String, String>>()
    private val limitGroupsByEnv = HashMap<String, List<UsageLimitGroup>>()
    private val usageLedgerByEnv = HashMap<String, JSONObject>()
    private val _providersVersion = MutableStateFlow(0L)
    val providersVersion: StateFlow<Long> = _providersVersion

    fun clearEnvironment(environmentId: String) {
        usageOps.removeEnvironmentUsage(environmentId)
        providerAccountsStore.clearEnvironment(environmentId)
        ProviderSlashCommandParser.clearEnvironment(environmentId)
        synchronized(lock) {
            instanceByEnvAndModel.remove(environmentId); instancesByEnvAndModel.remove(environmentId)
            descriptorsByEnv.remove(environmentId); modelsByEnv.remove(environmentId)
            configuredWidgetProvidersByEnv.remove(environmentId); limitGroupsByEnv.remove(environmentId)
            providerDriversByEnv.remove(environmentId)
            usageLedgerByEnv.remove(environmentId)
            accountSeedsByEnv.remove(environmentId)
        }
        _providersVersion.value += 1L
    }

    fun handleProvidersFrame(environmentId: String, root: JSONObject, canonicalEnvId: String? = null) {
        val providersArr = root.optJSONArray("providers") ?: return
        val wireTargetEnv = root.optJSONObject("machine")?.optNonNullString("nodeId")?.trim()?.ifEmpty { null } ?: environmentId
        val targetEnv = canonicalEnvId?.trim()?.ifEmpty { null } ?: wireTargetEnv
        if (root.isNull("machine")) providerAccountsStore.receiveProvidersFrame(environmentId, root)
        ProviderSlashCommandParser.parseAndStore(targetEnv, wireTargetEnv, providersArr)

        val instanceMap = LinkedHashMap<String, String>()
        val instancesMap = HashMap<String, LinkedHashSet<String>>()
        val descriptorMap = HashMap<Pair<String, String>, ModelDescriptorsRecord>()
        val modelOptions = ArrayList<ComposerModelOption>()
        val seenModels = HashSet<String>()
        val configuredProviders = LinkedHashSet<UsageProviderKind>()
        val driverMap = LinkedHashMap<String, String>()
        val limitGroups = ArrayList<UsageLimitGroup>()
        val nowMs = clockMs()
        val seeds = accountSeeds(environmentId.takeIf { root.isNull("machine") } ?: synchronized(lock) { accountSeedsByEnv[targetEnv]?.pickEnvironmentId }, providersArr)
        val looks = accountLooks(seeds)
        val usageLabels = HashMap<String, String>()
        root.optJSONArray("usage").forEachObj { usageLabels[it.optNonNullString("providerInstanceId").trim()] = it.optNonNullString("accountLabel") }

        providersArr.forEachObj { provider ->
            val instanceId = provider.optNonNullString("instanceId").trim()
            val rawDriver = provider.optNonNullString("driver").trim()
            if (instanceId.isNotEmpty() && rawDriver.isNotEmpty()) {
                driverMap[instanceId] = if (rawDriver == "acpRegistry" || rawDriver == "acp") {
                    provider.optNonNullString("acpAgentId").trim().ifEmpty { rawDriver }
                } else {
                    rawDriver
                }
            }
            if (provider.has("enabled") && !provider.optBoolean("enabled", true)) return@forEachObj
            val driver = rawDriver.ifEmpty { instanceId }
            // A person can call an account by its address. This name is only shown, so the address in it is masked too.
            val accountName = provider.optNonNullString("accountName").trim().ifEmpty { null }
            val providerLabel = providerInstanceDisplayName(driver, instanceId, provider.optNonNullString("displayName"), accountName)
            val auth = (provider.optJSONObject("probe") ?: provider).optJSONObject("auth")
            val accountLabel = maskProviderLabel(auth?.optNonNullString("label")) ?: maskProviderLabel(provider.optJSONObject("usage")?.optNonNullString("accountLabel"))
                ?: maskProviderLabel(usageLabels[instanceId])
            val maskedEmail = maskProviderEmail(auth?.optNonNullString("email"))
            val look = looks[instanceId] ?: ProviderAccountLook()
            val usageKind = UsageProviderKind.fromId(driver) ?: UsageProviderKind.fromId(instanceId)
            if (usageKind != null) configuredProviders.add(usageKind)
            val block = modelBlock(provider)
            val providerSources = ComposerProviderSourceResolver.parse(provider.optJSONObject("probe")?.optJSONArray("providerSources"))
            (provider.optJSONObject("probe")?.optJSONArray("models") ?: provider.optJSONArray("models")).forEachObj { rawModel ->
                val slug = rawModel.optNonNullString("slug").trim().ifEmpty { rawModel.optNonNullString("id").trim() }
                if (slug.isEmpty() || instanceId.isEmpty()) return@forEachObj
                val prev = instanceMap[slug]
                instanceMap[slug] = if (prev == null || prev == instanceId) instanceId else ""
                instancesMap.getOrPut(slug) { LinkedHashSet() }.add(instanceId)
                val desc = ModelSwitchOptionsSanitizer.parseModelDescriptors(rawModel)
                descriptorMap[instanceId to slug] = desc
                if (seenModels.add("$instanceId\u0000$slug")) {
                    val label = rawModel.optNonNullString("name").trim().ifEmpty { rawModel.optNonNullString("displayName").trim() }
                        .ifEmpty { rawModel.optNonNullString("label").trim() }.ifEmpty { slug }
                    val subProvider = rawModel.optNonNullString("subProvider").trim().ifEmpty { null }
                    modelOptions.add(ComposerModelOption(
                        id = slug, label = label, provider = providerLabel, providerInstanceId = instanceId, efforts = desc.uiEffortLabels(), modes = desc.uiModes(),
                        isDefault = rawModel.optBoolean("isDefault", false), isLegacy = rawModel.optBoolean("isLegacy", false),
                        subtitle = subProvider, subProvider = subProvider, providerSources = providerSources, isUnavailable = block != null,
                        defaultEffort = desc.defaultEffortLabel(), details = ComposerModelDetails(desc.traits(), block),
                        providerDriver = driver, providerAccountLabel = accountLabel,
                        providerMaskedEmail = maskedEmail, providerHasSiblings = look.hasSiblings,
                    ))
                }
            }
            val usageObj = provider.optJSONObject("usage")
            if (usageObj != null && usageKind != null) limitGroups.add(parseLimitGroup(targetEnv, usageKind, providerLabel, instanceId, usageObj, nowMs))
        }
        root.optJSONArray("usage").forEachObj { usageObj ->
            val instId = usageObj.optNonNullString("providerInstanceId").trim()
            val kind = UsageProviderKind.fromId(instId) ?: UsageProviderKind.fromId(instId.substringBefore(':').substringBefore('-')) ?: return@forEachObj
            configuredProviders.add(kind)
            if (limitGroups.none { it.id == "$targetEnv:$instId" }) limitGroups.add(parseLimitGroup(targetEnv, kind, kind.label, instId, usageObj, nowMs))
        }
        synchronized(lock) {
            // The colours are read under the lock, so one picked while the frame was parsed is not lost.
            val coloured = withAccents(modelOptions, seeds)
            for (env in if (wireTargetEnv != targetEnv) listOf(targetEnv, wireTargetEnv) else listOf(targetEnv)) {
                instanceByEnvAndModel[env] = instanceMap; instancesByEnvAndModel[env] = instancesMap
                descriptorsByEnv[env] = descriptorMap; modelsByEnv[env] = coloured
                accountSeedsByEnv[env] = seeds
                if (driverMap.isNotEmpty()) providerDriversByEnv[env] = driverMap
            }
            configuredWidgetProvidersByEnv[targetEnv] = configuredProviders
            limitGroupsByEnv[targetEnv] = limitGroups
        }
        _providersVersion.value += 1L
    }

    private fun accountSeeds(pickEnvironmentId: String?, providers: JSONArray): AccountSeeds {
        val seeds = ArrayList<ProviderAccountSeed>(providers.length())
        providers.forEachObj { provider ->
            val instanceId = provider.optNonNullString("instanceId").trim()
            val driver = provider.optNonNullString("driver").trim().ifEmpty { instanceId }
            if (instanceId.isNotEmpty()) seeds.add(ProviderAccountSeed(instanceId, driver, provider.optBoolean("enabled", true), provider.optNonNullString("accentColor")))
        }
        return AccountSeeds(pickEnvironmentId, seeds)
    }

    private fun accountLooks(accounts: AccountSeeds): Map<String, ProviderAccountLook> = providerAccountLooks(
        accounts.seeds.map { seed -> seed.copy(pickedAccent = accounts.pickEnvironmentId?.let { accentPreferences.get(it, seed.instanceId) }) },
    )

    private fun withAccents(models: List<ComposerModelOption>, accounts: AccountSeeds): List<ComposerModelOption> {
        val looks = accountLooks(accounts)
        return models.map { option -> looks[option.providerInstanceId]?.let { option.copy(providerAccentColor = it.accent) } ?: option }
    }

    /** Colours the models of [environmentId] again after a pick on this phone; answers the environments whose lists changed. */
    fun recolorAccounts(environmentId: String): Set<String> {
        providerAccountsStore.recolor(environmentId)
        val changed = synchronized(lock) {
            accountSeedsByEnv.filterValues { it.pickEnvironmentId == environmentId }.mapNotNull { (env, accounts) ->
                modelsByEnv[env] = withAccents(modelsByEnv[env] ?: return@mapNotNull null, accounts)
                env
            }.toSet()
        }
        _providersVersion.value += 1L
        return changed
    }

    /** Signed out or not installed, as RN `modelOptions.ts:331` reads it. An unknown state does not block a model. */
    private fun modelBlock(provider: JSONObject): ComposerModelBlock? {
        val probe = provider.optJSONObject("probe") ?: provider
        return when {
            probe.has("installed") && !probe.optBoolean("installed", true) -> ComposerModelBlock.NOT_INSTALLED
            probe.optJSONObject("auth")?.optNonNullString("status") == "unauthenticated" -> ComposerModelBlock.SIGNED_OUT
            else -> null
        }
    }

    fun handleUsageFrame(environmentId: String, root: JSONObject) {
        val snapshot = root.optJSONObject("snapshot") ?: root.optJSONObject("usageLedger")
            ?: root.optJSONObject("value")?.optJSONObject("usageLedger") ?: return
        synchronized(lock) { usageLedgerByEnv[environmentId] = snapshot }
    }

    fun availableModels(environmentId: String): List<ComposerModelOption> =
        synchronized(lock) { modelsByEnv[environmentId].orEmpty() }

    /** Maps `providerInstanceId -> driver` for [environmentId] from the machine's latest `providers` frame. */
    fun providerDriversFor(environmentId: String): Map<String, String> =
        synchronized(lock) { providerDriversByEnv[environmentId].orEmpty() }

    fun providerInstanceId(environmentId: String, modelId: String, preferredInstanceId: String? = null): String? = synchronized(lock) {
        val m = modelId.trim()
        val preferred = preferredInstanceId?.trim()?.ifEmpty { null }
        if (preferred != null) return@synchronized if (instancesByEnvAndModel[environmentId]?.get(m)?.contains(preferred) == true) preferred else null
        instanceByEnvAndModel[environmentId]?.get(m)?.takeIf { it.isNotEmpty() }
    }

    fun descriptorsFor(environmentId: String, instanceId: String, modelId: String, fallbackEnvId: String? = null): ModelDescriptorsRecord? = synchronized(lock) {
        val key = instanceId.trim() to modelId.trim()
        descriptorsByEnv[environmentId]?.get(key)
            ?: fallbackEnvId?.takeIf { it.isNotBlank() && it != environmentId }?.let { descriptorsByEnv[it]?.get(key) }
    }

    /** Projects R-19B `RustHydratedThreadMetadata` into a canonical [ComposerSelection] using cached catalog descriptors. */
    fun selectionFromHydratedMetadata(
        environmentId: String,
        hydrated: RustHydratedThreadMetadata,
        fallbackEnvId: String? = null,
    ): ComposerSelection? {
        val modelId = hydrated.modelId?.trim().orEmpty()
        if (modelId.isEmpty()) return null
        val env = hydrated.machineNodeId?.trim()?.ifEmpty { null } ?: environmentId
        val instanceId = hydrated.providerInstanceId?.trim()?.ifEmpty { null }
            ?: providerInstanceId(env, modelId)
            ?: fallbackEnvId?.takeIf { it.isNotBlank() && it != env }?.let { providerInstanceId(it, modelId) }
        val desc = instanceId?.let { descriptorsFor(env, it, modelId, fallbackEnvId) }
        val optionMap = LinkedHashMap<String, ComposerOptionValue>(hydrated.modelOptions.size)
        val wireOpts = JSONArray()
        for (opt in hydrated.modelOptions) {
            val value: Any = if (opt.isBool) opt.value.equals("true", ignoreCase = true) else opt.value
            ComposerOptionValue.fromJsonValue(value)?.let { optionMap[opt.id] = it }
            wireOpts.put(JSONObject().put("id", opt.id).put("value", value))
        }
        val effort = ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(wireOpts, desc)
        val label = (availableModels(env) + fallbackEnvId?.takeIf { it.isNotBlank() && it != env }?.let(::availableModels).orEmpty())
            .firstOrNull { it.id == modelId && (instanceId == null || it.providerInstanceId == instanceId) }?.label ?: modelId
        val mode = when (hydrated.interactionMode?.trim()?.lowercase(Locale.US)) {
            "plan" -> "Plan"; else -> "Code"
        }
        return ComposerSelection(
            modelId = modelId, modelLabel = label, providerInstanceId = instanceId, effort = effort,
            mode = mode, runtimeMode = hydrated.runtimeMode?.trim().orEmpty(), optionSelections = optionMap,
        )
    }

    fun buildChangeThreadParams(
        environmentId: String, rawThreadId: String, selection: ComposerSelection, current: ComposerSelection,
        fallbackEnvId: String? = null, explicitPersistence: Boolean? = null,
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
                CatalogLookup(instancesByEnvAndModel[envToUse]?.get(modelId), instanceByEnvAndModel[envToUse]?.get(modelId)?.ifEmpty { null }, instancesByEnvAndModel.containsKey(envToUse), envToUse)
            }
            val instance = ModelSwitchOptionsSanitizer.resolveInstanceId(
                selection.providerInstanceId, current, modelId, allowed, uniqueInstance, catalogLoaded,
            ) ?: return null
            val merged = LinkedHashMap<String, ComposerOptionValue>(current.optionSelections).apply { putAll(selection.optionSelections) }
            val sanitized = ModelSwitchOptionsSanitizer.buildSanitizedOptions(
                selection.effort, selection.mode, descriptorsFor(effectiveEnv, instance, modelId, fallbackEnvId), merged, explicitPersistence,
            )
            params.put("modelSelection", JSONObject().put("instanceId", instance).put("model", modelId).apply {
                if (sanitized.length() > 0) put("options", sanitized)
            })
        }
        val reqRt = ComposerRuntimeMode.fromRaw(selection.runtimeMode)?.wireValue
        val curRt = ComposerRuntimeMode.fromRaw(current.runtimeMode)?.wireValue
        val resolvedRt = if (reqRt != null && (reqRt != curRt || modelId.isEmpty())) reqRt else mapSelectionToRuntimeMode(selection.mode)
        resolvedRt?.let { params.put("runtimeMode", it) }
        mapSelectionToInteractionMode(selection.mode)?.let { mode ->
            // A host with Plan off refuses the whole change, so "plan" only goes to a provider that offers it.
            if (mode != "plan" || offersPlan(listOfNotNull(environmentId, fallbackEnvId), selection.providerInstanceId ?: current.providerInstanceId, modelId)) {
                params.put("interactionMode", mode)
            }
        }
        return params
    }

    /** The first of [environments] whose providers are known decides, so another computer never answers for the thread's own. */
    private fun offersPlan(environments: List<String>, instanceId: String?, modelId: String): Boolean =
        environments.map { ProviderSlashCommandParser.resolveFor(it, instanceId, modelId) }.firstOrNull { it.hasCatalogEntry }?.providerOffersPlan == true

    private data class CatalogLookup(val allowed: Set<String>?, val unique: String?, val loaded: Boolean, val env: String)

    fun buildUsageSnapshot(
        window: UsageWindowRequest, targetHosts: List<PersistedPairedHost>, connectedEnvIds: Set<String>, fetchedLedgers: Map<String, JSONObject>,
    ): UsageSnapshotData {
        val limitsSnapshot = synchronized(lock) { HashMap(limitGroupsByEnv) }
        val environments = targetHosts.map { host ->
            val envId = host.environmentId
            val configured = synchronized(lock) { configuredWidgetProvidersByEnv[envId].orEmpty() }
            val ledger = fetchedLedgers[envId] ?: synchronized(lock) { usageLedgerByEnv[envId] }
            parseLedgerToEnvironmentSummary(
                envId, host.label.ifBlank { envId }, envId, envId in connectedEnvIds, ledger, window, limitsSnapshot[envId].orEmpty(), configured,
            )
        }
        return UsageSnapshotData(window = window, environments = environments, peers = emptyList(), fleetOverview = UsageFleetHydrator.buildDefaultFleetOverview(targetHosts, connectedEnvIds))
    }

    /** Delegates fleet usage aggregation to Rust `usage_aggregate_fleet_json` (falling back to `UsageAndQueueOpsHandle`). */
    fun aggregateFleetUsageJson(
        environmentsJson: String, fleetOverviewJson: String? = null, nowEpochMs: Long = clockMs(),
    ): RustUsageQueueEnvelope =
        DirectFleetBoardUsageUniFfi.usageAggregateFleetJson(environmentsJson, fleetOverviewJson, nowEpochMs)
            ?: usageOps.fleetUsageSummaryJson(fleetOverviewJson, nowEpochMs)

    internal fun parseLedgerToEnvironmentSummary(
        environmentId: String, label: String, localNodeId: String, connected: Boolean, ledger: JSONObject?,
        window: UsageWindowRequest, cachedLimits: List<UsageLimitGroup> = emptyList(), configured: Set<UsageProviderKind> = emptySet(),
    ): UsageEnvironmentSummary {
        val resolvedLabel = label.ifBlank { environmentId }
        if (ledger != null) {
            val rawJson = ledger.toString()
            val since = if (window.resolution == UsageResolution.HOUR) window.untilDay else window.sinceDay
            val nowMs = clockMs()
            DirectFleetBoardUsageUniFfi.usageProjectLedgerJson(environmentId, resolvedLabel, rawJson, since, window.untilDay, nowMs, null)
                ?.let { decodeRustProjectedSummary(it, environmentId, resolvedLabel, localNodeId, connected, cachedLimits, configured) }
                ?.let { return it }
            runCatching { usageOps.recordEnvironmentUsageJson(environmentId, resolvedLabel, rawJson, since, window.untilDay, nowMs, null) }
        }
        return parseLedgerFallback(environmentId, resolvedLabel, localNodeId, connected, ledger, window, cachedLimits, configured)
    }

    private fun decodeRustProjectedSummary(
        envelope: RustUsageQueueEnvelope, environmentId: String, label: String, localNodeId: String,
        connected: Boolean, cachedLimits: List<UsageLimitGroup>, configured: Set<UsageProviderKind>,
    ): UsageEnvironmentSummary? {
        val root = runCatching { JSONObject(envelope.payloadJson) }.getOrNull() ?: return null
        val data = root.optJSONObject("data") ?: root
        val totals = data.optJSONObject("totals") ?: JSONObject()
        val providers = decodeProviderSlices(data.optJSONArray("providers"), nestedAgg = false)
        val models = decodeModels(data.optJSONArray("models"), nestedAgg = false)
        val daily = decodeRustBuckets(data.optJSONArray("daily")) { k, t, c, s, p -> UsageDayBucket(k, t, c, s, p) }
        val hourly = decodeRustBuckets(data.optJSONArray("hourly")) { k, t, c, s, p -> UsageHourlyBucket(k, t, c, s, p) }
        val derivedConfigured = LinkedHashSet(configured).apply {
            val arr = data.optJSONArray("configuredWidgetProviders")
            for (i in 0 until (arr?.length() ?: 0)) UsageProviderKind.fromId(arr?.optString(i, "").orEmpty())?.let(::add)
            providers.forEach { add(it.provider) }; cachedLimits.forEach { add(it.provider) }
        }
        return UsageEnvironmentSummary(
            environmentId = environmentId, label = label, localNodeId = localNodeId, connected = connected,
            enabled = data.optBoolean("enabled", true), hasSummary = true, progress = UsageEnvironmentProgress(UsageEnvProgressKind.READY),
            totalTokens = totals.optLong("totalTokens", 0L), costUsd = totals.optFiniteDouble("costUsd"),
            cachedInputTokens = totals.optLong("cachedInputTokens", 0L), uncachedInputTokens = totals.optLong("uncachedInputTokens", 0L),
            cacheWriteTokens = totals.optLong("cacheCreationTokens", 0L), outputTokens = totals.optLong("outputTokens", 0L),
            reasoningTokens = totals.optLong("reasoningTokens", 0L), sessions = totals.optInt("sessions", 0),
            recordCount = totals.optInt("records", 0), unpricedShare = totals.optFiniteDouble("unpricedShare"),
            daily = daily, hourly = hourly, providers = providers, models = models,
            limitGroups = cachedLimits, configuredWidgetProviders = derivedConfigured,
        )
    }

    private fun parseLedgerFallback(
        environmentId: String, label: String, localNodeId: String, connected: Boolean, ledger: JSONObject?,
        window: UsageWindowRequest, cachedLimits: List<UsageLimitGroup>, configured: Set<UsageProviderKind>,
    ): UsageEnvironmentSummary {
        val bucket = ledger?.let { selectLedgerBucket(it, window) }
        val totals = bucket?.optJSONObject("totals")
        val byProvider = decodeProviderSlices(bucket?.optJSONArray("byProvider"), nestedAgg = true)
        val byModel = decodeModels(bucket?.optJSONArray("byModel"), nestedAgg = true)
        val totalEvents = totals?.optLong("eventCount", 0L) ?: 0L
        val unpricedEvents = totals?.optLong("unpricedEventCount", 0L) ?: 0L
        val derivedConfigured = LinkedHashSet(configured).apply {
            byProvider.forEach { add(it.provider) }; cachedLimits.forEach { add(it.provider) }
        }
        return UsageEnvironmentSummary(
            environmentId = environmentId, label = label, localNodeId = localNodeId, connected = connected, enabled = true,
            hasSummary = ledger != null || cachedLimits.isNotEmpty() || connected,
            progress = UsageEnvironmentProgress(if (ledger != null || cachedLimits.isNotEmpty()) UsageEnvProgressKind.READY else UsageEnvProgressKind.LOADING),
            totalTokens = totals?.optLong("totalTokens", 0L) ?: 0L, costUsd = totals?.optFiniteDouble("effectiveCostUsd") ?: 0.0,
            cachedInputTokens = totals?.optLong("cacheReadTokens", 0L) ?: 0L, uncachedInputTokens = totals?.optLong("inputTokens", 0L) ?: 0L,
            cacheWriteTokens = totals?.optLong("cacheWriteTokens", 0L) ?: 0L, outputTokens = totals?.optLong("outputTokens", 0L) ?: 0L,
            reasoningTokens = totals?.optLong("reasoningTokens", 0L) ?: 0L, sessions = bucket?.optJSONArray("bySession")?.length() ?: 0,
            recordCount = totalEvents.coerceAtMost(Int.MAX_VALUE.toLong()).toInt(),
            unpricedShare = if (totalEvents > 0L) unpricedEvents.toDouble() / totalEvents.toDouble() else 0.0,
            daily = parseGroupedBuckets(bucket?.optJSONArray("byDay"), "day").map { (k, e) ->
                UsageDayBucket(k, e.sumOf { it.first.totalTokens }, e.sumOf { it.first.costUsd }, e.sumOf { it.second }, e.map { it.first })
            },
            hourly = parseGroupedBuckets(bucket?.optJSONArray("byHour"), "hour").map { (k, e) ->
                UsageHourlyBucket(k, e.sumOf { it.first.totalTokens }, e.sumOf { it.first.costUsd }, e.sumOf { it.second }, e.map { it.first })
            },
            providers = byProvider, models = byModel, limitGroups = cachedLimits, configuredWidgetProviders = derivedConfigured,
        )
    }

    private fun decodeProviderSlices(arr: JSONArray?, nestedAgg: Boolean): List<UsageProviderSlice> = buildList {
        arr.forEachObj { row ->
            val rawProv = row.optNonNullString("provider")
            val kind = (if (nestedAgg) RustWave2UsageQueueAdapter.normalizeProviderKind(rawProv) else rawProv)?.let(UsageProviderKind::fromId) ?: return@forEachObj
            val src = if (nestedAgg) row.optJSONObject("aggregate") ?: return@forEachObj else row
            val costKey = if (nestedAgg) "effectiveCostUsd" else "costUsd"
            add(UsageProviderSlice(kind, src.optLong("totalTokens", 0L), src.optFiniteDouble(costKey), if (nestedAgg) 0 else row.optInt("sessions", 0)))
        }
    }

    private fun decodeModels(arr: JSONArray?, nestedAgg: Boolean): List<UsageModelSummary> = buildList {
        arr.forEachObj { row ->
            val rawProv = row.optNonNullString("provider")
            val kind = (if (nestedAgg) RustWave2UsageQueueAdapter.normalizeProviderKind(rawProv) else rawProv)?.let(UsageProviderKind::fromId) ?: return@forEachObj
            val model = row.optNonNullString("model").trim().ifEmpty { return@forEachObj }
            val src = if (nestedAgg) row.optJSONObject("aggregate") ?: return@forEachObj else row
            val costKey = if (nestedAgg) "effectiveCostUsd" else "costUsd"
            add(UsageModelSummary(model, model, kind, src.optLong("totalTokens", 0L), src.optFiniteDouble(costKey)))
        }
    }

    private inline fun <T> decodeRustBuckets(arr: JSONArray?, build: (String, Long, Double, Int, List<UsageProviderSlice>) -> T): List<T> = buildList {
        arr.forEachObj { row ->
            val key = row.optNonNullString("key").trim().ifEmpty { return@forEachObj }
            add(build(key, row.optLong("totalTokens", 0L), row.optFiniteDouble("costUsd"), row.optInt("sessions", 0), decodeProviderSlices(row.optJSONArray("byProvider"), false)))
        }
    }

    private fun parseLimitGroup(
        environmentId: String, providerKind: UsageProviderKind, providerLabel: String, fallbackInstanceId: String, usageObj: JSONObject, nowMs: Long,
    ): UsageLimitGroup {
        val instId = usageObj.optNonNullString("providerInstanceId").trim().ifEmpty { fallbackInstanceId }
        val checkedAtMs = LiveGoatCoreClientProjections.parseRfc3339Ms(usageObj.optNonNullString("checkedAt")) ?: nowMs
        val statusRaw = usageObj.optNonNullString("status").trim().lowercase(Locale.US)
        val statusDetail = usageObj.optNonNullString("statusDetail").trim().ifEmpty { null }
        var anyExhausted = false
        val windows = buildList {
            usageObj.optJSONArray("windows").forEachObjIndexed { w, wObj ->
                val wId = wObj.optNonNullString("id").trim().ifEmpty { "window-$w" }
                val kind = when (wObj.optNonNullString("kind").trim().lowercase(Locale.US)) {
                    "session" -> UsageLimitWindowKind.SESSION; "weekly" -> UsageLimitWindowKind.WEEKLY; else -> UsageLimitWindowKind.OTHER
                }
                if (wObj.optBoolean("exhausted", false)) anyExhausted = true
                val dur = if (wObj.has("windowDurationMins") && !wObj.isNull("windowDurationMins")) wObj.optInt("windowDurationMins", 0).takeIf { it > 0 } else null
                add(UsageLimitWindow(wId, wObj.optNonNullString("label").trim().ifEmpty { wId }, kind, wObj.optFiniteDouble("usedPercent").coerceIn(0.0, 100.0),
                    LiveGoatCoreClientProjections.parseRfc3339Ms(wObj.optNonNullString("resetsAt")), dur))
            }
        }
        val accountStatus = when {
            statusRaw == "unavailable" -> UsageLimitAccountStatus.UNKNOWN
            anyExhausted -> UsageLimitAccountStatus.BLOCKED
            windows.isEmpty() -> UsageLimitAccountStatus.UNKNOWN
            else -> UsageLimitAccountStatus.READY
        }
        val accountLabel = maskProviderLabel(usageObj.optNonNullString("accountLabel"))
        val account = UsageLimitAccount(
            key = usageObj.optNonNullString("accountKey").trim().ifEmpty { "$environmentId:$instId" },
            accountId = instId.ifEmpty { providerKind.id }, environmentId = environmentId, provider = providerKind,
            displayName = accountLabel ?: providerLabel, email = accountLabel, status = accountStatus, note = statusDetail,
            sourceLabel = providerLabel, observedAtEpochMs = checkedAtMs, aggregated = true, windows = windows,
            resetCredits = parseResetCredits(usageObj.optJSONObject("resetCredits")),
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
        val nextCreditId = obj.optNonNullString("nextCreditId").trim().ifEmpty { null }
        val rawOptions = obj.optJSONArray("options")
        val options = if (rawOptions != null && rawOptions.length() > 0) {
            buildList(rawOptions.length()) {
                rawOptions.forEachObj { opt ->
                    val cid = opt.optNonNullString("creditId").trim(); val lbl = opt.optNonNullString("label").trim()
                    if (cid.isEmpty() || lbl.isEmpty()) return@forEachObj
                    add(UsageResetCreditOption(cid, lbl, opt.optInt("availableCount", 0).coerceAtLeast(0),
                        LiveGoatCoreClientProjections.parseRfc3339Ms(opt.optNonNullString("expiresAt")),
                        opt.optNonNullString("description").trim().ifEmpty { DEFAULT_RESET_CREDIT_DESC }))
                }
            }
        } else if (nextCreditId != null && availableCount > 0) {
            listOf(UsageResetCreditOption(nextCreditId, "Reset window", availableCount, nextExpiresAtMs, DEFAULT_RESET_CREDIT_DESC))
        } else emptyList()
        return UsageResetCredits(bankedCount = availableCount, nextExpiresAtEpochMs = nextExpiresAtMs, canManageProviders = true, options = options)
    }

    private fun selectLedgerBucket(ledger: JSONObject, window: UsageWindowRequest): JSONObject? {
        if (window.resolution == UsageResolution.HOUR) {
            return ledger.optJSONObject("today") ?: ledger.optJSONObject("week7d") ?: ledger.optJSONObject("all")
        }
        val s = LiveGoatCoreClientProjections.parseRfc3339Ms("${window.sinceDay.trim()}T00:00:00Z")
        val u = LiveGoatCoreClientProjections.parseRfc3339Ms("${window.untilDay.trim()}T00:00:00Z")
        val days = if (s != null && u != null) (((u - s) / 86_400_000L).toInt() + 1).coerceAtLeast(1) else 7
        val key = when (days) { in Int.MIN_VALUE..1 -> "today"; in 2..8 -> "week7d"; in 9..35 -> "month30d"; in 36..92 -> "quarter90d"; else -> "all" }
        return ledger.optJSONObject(key) ?: ledger.optJSONObject("week7d") ?: ledger.optJSONObject("all") ?: ledger.optJSONObject("today")
    }

    private fun parseGroupedBuckets(arr: JSONArray?, keyField: String): Map<String, List<Pair<UsageProviderSlice, Int>>> {
        val grouped = LinkedHashMap<String, MutableList<Pair<UsageProviderSlice, Int>>>()
        arr.forEachObj { row ->
            val bucketKey = row.optNonNullString(keyField).trim().ifEmpty { return@forEachObj }
            val kind = RustWave2UsageQueueAdapter.normalizeProviderKind(row.optNonNullString("provider"))?.let(UsageProviderKind::fromId) ?: return@forEachObj
            val agg = row.optJSONObject("aggregate") ?: return@forEachObj
            val sessions = row.optInt("sessionCount", 0)
            grouped.getOrPut(bucketKey) { ArrayList() }.add(
                UsageProviderSlice(kind, agg.optLong("totalTokens", 0L), agg.optFiniteDouble("effectiveCostUsd"), sessions) to sessions,
            )
        }
        return grouped
    }

    private inline fun JSONArray?.forEachObj(block: (JSONObject) -> Unit) {
        if (this == null) return
        for (i in 0 until length()) optJSONObject(i)?.let(block)
    }

    private inline fun JSONArray?.forEachObjIndexed(block: (Int, JSONObject) -> Unit) {
        if (this == null) return
        for (i in 0 until length()) optJSONObject(i)?.let { block(i, it) }
    }

    private fun JSONObject.optNonNullString(key: String): String = if (isNull(key)) "" else optString(key, "")
    private fun JSONObject.optFiniteDouble(key: String): Double = optDouble(key, 0.0).takeIf { !it.isNaN() && !it.isInfinite() } ?: 0.0

    companion object {
        private const val DEFAULT_RESET_CREDIT_DESC = "Redeeming a reset credit clears your current rate-limit window."

        internal fun mapEffortToWire(rawEffort: String): String? = when (rawEffort.trim().lowercase(Locale.US)) {
            "minimal", "min" -> "minimal"; "low" -> "low"; "medium", "med" -> "medium"; "high" -> "high"
            "xhigh", "extra high", "extra_high", "extra-high" -> "xhigh"; "max" -> "max"; "ultrabrowse" -> "ultrabrowse"; "persistent" -> "persistent"; else -> null
        }

        internal fun mapSelectionToRuntimeMode(rawMode: String): String? = ComposerRuntimeMode.fromRaw(rawMode)?.wireValue

        internal fun mapSelectionToInteractionMode(rawMode: String): String? = when (rawMode.trim().lowercase(Locale.US)) {
            "plan" -> "plan"; "code", "default" -> "default"; else -> null
        }

        internal fun encodeAttachmentWire(attachment: ComposerAttachment): JSONObject? {
            val id = attachment.id.trim(); val name = attachment.name.trim()
            val mimeType = attachment.mimeType?.trim().orEmpty(); val sizeBytes = attachment.sizeBytes ?: 0L
            if (id.isEmpty() || name.isEmpty() || mimeType.isEmpty() || sizeBytes <= 0L) return null
            val wireType = if (attachment.kind == AttachmentKind.IMAGE || mimeType.startsWith("image/", true)) "image" else "file"
            return JSONObject().put("type", wireType).put("id", id).put("name", name).put("mimeType", mimeType).put("sizeBytes", sizeBytes)
        }
    }
}
