package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.GoatBotDeferredSwitchState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.usage.ModelDescriptorsRecord
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong

/** Generation-fenced optimistic bot model override that expires or clears on authoritative host state. */
internal data class PendingBotModelOverride(
    val selection: ComposerSelection,
    val generation: Long,
    val createdAtMs: Long,
    val baselineProfileJson: String?,
    val scopedThreadKey: String?,
)

/** Locally observed deferred cross-provider switch while a bot turn is actively running. */
internal data class PendingBotDeferredSwitch(
    val targetModelId: String,
    val targetModelLabel: String,
    val targetProviderInstanceId: String,
    val targetProviderLabel: String,
    val runId: String,
    val scopedThreadKey: String,
)

/**
 * Pure & RPC helpers for `S1-P0-14`:
 * - Descriptor-driven option sanitization (`thought_level`, `reasoningEffort`, `"Extra High"` -> `"xhigh"`,
 *   stripping unsupported options so host `explicit_pick` never rejects).
 * - Generation-fenced `localModelOverride` with baseline-change and TTL auto-clear (never locks forever).
 * - Preserves `threadModels` untouched during active cross-provider runs and projects `deferredModelSwitch`.
 */
internal object LiveGoatBotModelSelection {
    private const val OVERRIDE_TTL_MS: Long = 15_000L

    fun normalizeEffortDisplayLabel(
        rawEffort: String,
        descriptors: ModelDescriptorsRecord? = null,
    ): String {
        val trimmed = rawEffort.trim()
        if (trimmed.isEmpty()) return ""
        val lower = trimmed.lowercase(Locale.US)
        descriptors?.reasoningDescriptor()?.wireValueToLabel?.get(lower)?.let { return it }
        return when (lower) {
            "xhigh", "extra high", "extra_high", "extra-high" -> "Extra High"
            "minimal", "min" -> "Minimal"
            "low" -> "Low"
            "medium", "med" -> "Medium"
            "high" -> "High"
            "max" -> "Max"
            else -> ModelSwitchOptionsSanitizer.formatDisplayLabel(trimmed)
        }
    }

    fun canonicalEffortKey(rawEffort: String): String = when (rawEffort.trim().lowercase(Locale.US)) {
        "xhigh", "extra high", "extra_high", "extra-high" -> "xhigh"
        "minimal", "min" -> "minimal"
        "medium", "med" -> "medium"
        else -> rawEffort.trim().lowercase(Locale.US)
    }

    fun parseModelSelectionWithDescriptors(
        raw: String?,
        descriptors: ModelDescriptorsRecord? = null,
    ): ParsedBotModelSelection? {
        val obj = raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
        val instanceId = obj.string("instanceId") ?: return null
        val modelId = obj.string("model") ?: return null
        val rawLabel = ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(
            options = obj.optJSONArray("options"),
            descriptorRecord = descriptors,
        )
        val effort = normalizeEffortDisplayLabel(rawLabel, descriptors)
        return ParsedBotModelSelection(instanceId = instanceId, modelId = modelId, reasoningEffort = effort)
    }

    fun isActiveRun(scopedKey: String?, runtime: LiveGoatCoreClientRuntime): Boolean {
        if (scopedKey.isNullOrBlank()) return false
        if (runtime.threadFlows[scopedKey]?.value?.isStreaming == true) return true
        return runtime.workspaceFlow.value.threads.firstOrNull { it.id == scopedKey }?.isRunning == true
    }

    fun resolveSelectedModel(
        scopedKey: String?,
        isPrimarySessionThread: Boolean,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        pendingOverride: PendingBotModelOverride?,
        clearOverride: (Long) -> Unit,
        envIdForDescriptors: String?,
        fallbackEnvId: String?,
    ): ComposerSelection? {
        val rawParsed = parseBotModelSelectionJson(profile?.modelJson)
        val profileDescriptors = rawParsed?.let { parsed ->
            envIdForDescriptors?.let { env ->
                runtime.frames.usageAndCatalog.descriptorsFor(env, parsed.instanceId, parsed.modelId, fallbackEnvId)
            }
        }
        val profileModel = parseModelSelectionWithDescriptors(profile?.modelJson, profileDescriptors)

        var effectiveOverride = pendingOverride
        if (effectiveOverride != null) {
            val nowMs = runtime.clockMs()
            val expired = nowMs - effectiveOverride.createdAtMs > OVERRIDE_TTL_MS
            val threadChanged = effectiveOverride.scopedThreadKey != null &&
                scopedKey != null &&
                effectiveOverride.scopedThreadKey != scopedKey
            val baselineChanged = effectiveOverride.baselineProfileJson != null &&
                profile?.modelJson != null &&
                profile.modelJson != effectiveOverride.baselineProfileJson
            val matchesProfile = profileModel != null &&
                effectiveOverride.selection.modelId == profileModel.modelId &&
                (effectiveOverride.selection.providerInstanceId.isNullOrBlank() ||
                    effectiveOverride.selection.providerInstanceId == profileModel.instanceId) &&
                canonicalEffortKey(effectiveOverride.selection.effort) == canonicalEffortKey(profileModel.reasoningEffort)
            if (expired || threadChanged || baselineChanged || matchesProfile) {
                clearOverride(effectiveOverride.generation)
                effectiveOverride = null
            }
        }

        val threadModel = scopedKey?.let { runtime.frames.threadModels.current(it) }
            ?.takeIf { it.modelId.isNotBlank() }
        val profileSelection = profileModel?.let {
            ComposerSelection(
                modelId = it.modelId,
                modelLabel = it.modelId,
                effort = it.reasoningEffort,
                providerInstanceId = it.instanceId,
            )
        }
        val authoritative = if (isPrimarySessionThread) {
            profileSelection ?: threadModel
        } else {
            threadModel ?: profileSelection
        }
        val base = effectiveOverride?.selection
            ?: authoritative
            ?: availableModels.firstOrNull()?.let {
                ComposerSelection(
                    modelId = it.id,
                    modelLabel = it.label,
                    effort = it.efforts.firstOrNull().orEmpty(),
                    providerInstanceId = it.providerInstanceId,
                )
            }
            ?: return null
        val matched = ComposerModelOption.resolve(
            models = availableModels,
            modelId = base.modelId,
            providerInstanceId = base.providerInstanceId,
        )
        return base.copy(
            modelLabel = matched?.label?.takeIf { it.isNotBlank() } ?: base.modelLabel.ifBlank { base.modelId },
            providerInstanceId = base.providerInstanceId?.takeIf { it.isNotBlank() } ?: matched?.providerInstanceId,
        )
    }

    fun resolveDeferredSwitch(
        scopedKey: String?,
        activeRunId: String?,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        pendingDeferred: PendingBotDeferredSwitch?,
        clearDeferred: () -> Unit,
    ): GoatBotDeferredSwitchState? {
        if (activeRunId.isNullOrBlank() || scopedKey.isNullOrBlank()) {
            if (pendingDeferred != null) clearDeferred()
            return null
        }
        val threadModel = runtime.frames.threadModels.current(scopedKey)
        val runningInstance = threadModel.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }

        // 1. Authoritative wire `pendingDeferredSwitch` on BotProfile/BotRecord if present.
        val wirePending = profile?.pendingDeferredSwitch
        if (wirePending != null) {
            if (runningInstance != null && runningInstance == wirePending.instanceId) {
                if (pendingDeferred != null) clearDeferred()
                return null
            }
            val opt = ComposerModelOption.resolve(availableModels, wirePending.modelId, wirePending.instanceId)
            return GoatBotDeferredSwitchState(
                targetModelId = wirePending.modelId,
                targetModelLabel = opt?.label?.takeIf { it.isNotBlank() } ?: wirePending.modelId,
                targetProviderInstanceId = wirePending.instanceId,
                targetProviderLabel = opt?.provider?.takeIf { it.isNotBlank() } ?: wirePending.instanceId,
                runId = activeRunId,
            )
        }

        // 2. Locally observed deferred switch from mid-run `selectModel` on this device.
        if (pendingDeferred != null && pendingDeferred.scopedThreadKey == scopedKey) {
            if (runningInstance != null && runningInstance == pendingDeferred.targetProviderInstanceId) {
                clearDeferred()
                return null
            }
            return GoatBotDeferredSwitchState(
                targetModelId = pendingDeferred.targetModelId,
                targetModelLabel = pendingDeferred.targetModelLabel,
                targetProviderInstanceId = pendingDeferred.targetProviderInstanceId,
                targetProviderLabel = pendingDeferred.targetProviderLabel,
                runId = activeRunId,
            )
        }

        // 3. Cross-device RN parity (`deferredProviderSwitch.ts`): active turn still runs on
        //    provider A while the bot's `defaultModelSelection` already targets provider B.
        val nextProfile = profile?.parsedModel ?: parseBotModelSelectionJson(profile?.modelJson)
        if (runningInstance != null && nextProfile != null && runningInstance != nextProfile.instanceId) {
            val opt = ComposerModelOption.resolve(availableModels, nextProfile.modelId, nextProfile.instanceId)
            return GoatBotDeferredSwitchState(
                targetModelId = nextProfile.modelId,
                targetModelLabel = opt?.label?.takeIf { it.isNotBlank() } ?: nextProfile.modelId,
                targetProviderInstanceId = nextProfile.instanceId,
                targetProviderLabel = opt?.provider?.takeIf { it.isNotBlank() } ?: nextProfile.instanceId,
                runId = activeRunId,
            )
        }

        return null
    }

    suspend fun performSelectModel(
        selection: ComposerSelection,
        route: BotTargetRoute,
        profile: LiveBotProfile?,
        botKey: String,
        rawTid: String?,
        available: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        generationCounter: AtomicLong,
        freshCid: () -> String,
        onCacheRemoteProfile: (LiveBotProfile) -> Unit,
        onSetOverride: (PendingBotModelOverride) -> Unit,
        onClearOverrideIfGeneration: (Long) -> Unit,
        onSetDeferred: (PendingBotDeferredSwitch?) -> Unit,
        buildResult: (LiveBotProfile?) -> si.goat.mobile.features.bots.chat.GoatBotFullSnapshot,
    ): M4CResult<si.goat.mobile.features.bots.chat.GoatBotFullSnapshot> {
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val modelId = selection.modelId.trim()
        if (modelId.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose an available model."))
        }
        val requestedInst = selection.providerInstanceId?.takeIf { it.isNotBlank() }
        val matching = available.filter { it.id == modelId }
        val resolvedOption = ComposerModelOption.resolve(available, modelId, requestedInst)
            ?: if (!modelId.equals("default", ignoreCase = true) && matching.size == 1) matching.single() else null
        val inst = resolvedOption?.providerInstanceId?.takeIf { it.isNotBlank() }
            ?: route.targetNodeId?.let { runtime.frames.usageAndCatalog.providerInstanceId(it, modelId, requestedInst) }
            ?: runtime.frames.usageAndCatalog.providerInstanceId(transport, modelId, requestedInst)
            ?: requestedInst?.takeIf { available.isEmpty() }
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose an available model on this computer."))

        val primaryCatalogEnv = route.effectiveEnvId ?: transport
        val descriptors = runtime.frames.usageAndCatalog.descriptorsFor(
            environmentId = primaryCatalogEnv,
            instanceId = inst,
            modelId = modelId,
            fallbackEnvId = transport,
        )
        val sanitizedOptions = ModelSwitchOptionsSanitizer.buildSanitizedOptions(
            effort = selection.effort,
            mode = selection.mode,
            descriptorRecord = descriptors,
        )
        val modelObj = JSONObject().put("instanceId", inst).put("model", modelId).apply {
            if (sanitizedOptions.length() > 0) put("options", sanitizedOptions)
        }
        val params = JSONObject().put("botId", botKey).put("defaultModelSelection", modelObj)
            .withRoute(route, runtime, includeExpectedPoolOwner = route.isRemoteHub)

        val generation = generationCounter.incrementAndGet()
        val scopedKey = rawTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
        val runningBefore = isActiveRun(scopedKey, runtime)
        val currentThreadInst = scopedKey?.let { runtime.frames.threadModels.current(it).providerInstanceId }
            ?.trim()?.takeIf { it.isNotEmpty() }
            ?: profile?.parsedModel?.instanceId?.trim()?.takeIf { it.isNotEmpty() }

        return when (val res = runtime.performCanonicalRpc(transport, "update_bot", params, freshCid())) {
            is CoreValueResult.Failure -> {
                onClearOverrideIfGeneration(generation)
                M4CResult.Failure(
                    if (res.isUnavailable) M4CServiceError.Offline(res.message)
                    else M4CServiceError.ValidationFailed(res.message),
                )
            }
            is CoreValueResult.Success -> {
                // Generation fence: discard stale response if a newer selectModel call superseded this one.
                if (generation != generationCounter.get()) {
                    return M4CResult.Success(buildResult(profile))
                }
                val parsedBot = runCatching { JSONObject(res.value).optJSONObject("bot") }
                    .getOrNull()?.let(::parseLiveBotProfile)
                val parsedSel = parseModelSelectionWithDescriptors(parsedBot?.modelJson, descriptors)
                val effectiveModelId = parsedSel?.modelId ?: modelId
                val effectiveInst = parsedSel?.instanceId ?: inst
                val effectiveEffort = if (parsedSel != null) {
                    parsedSel.reasoningEffort
                } else if (sanitizedOptions.length() > 0) {
                    normalizeEffortDisplayLabel(
                        ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(sanitizedOptions, descriptors),
                        descriptors,
                    )
                } else {
                    ""
                }
                val effectiveLabel = resolvedOption?.label?.takeIf { it.isNotBlank() }
                    ?: selection.modelLabel.ifBlank { effectiveModelId }
                val effectiveProviderLabel = resolvedOption?.provider?.takeIf { it.isNotBlank() } ?: effectiveInst

                val resolvedSel = ComposerSelection(
                    modelId = effectiveModelId,
                    modelLabel = effectiveLabel,
                    effort = effectiveEffort,
                    mode = selection.mode,
                    providerInstanceId = effectiveInst,
                )
                onSetOverride(
                    PendingBotModelOverride(
                        selection = resolvedSel,
                        generation = generation,
                        createdAtMs = runtime.clockMs(),
                        baselineProfileJson = parsedBot?.modelJson ?: profile?.modelJson,
                        scopedThreadKey = scopedKey,
                    ),
                )

                val effectiveTid = rawTid ?: parsedBot?.session?.takeIf { it.isNotBlank() }
                    ?.let(LiveGoatBotFullSupport::stripRawThreadId)
                val effectiveScopedKey = effectiveTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
                val runningNow = runningBefore || isActiveRun(effectiveScopedKey, runtime)
                val isCrossProvider = currentThreadInst != null && currentThreadInst != effectiveInst
                val wireDeferred = parsedBot?.pendingDeferredSwitch != null

                if (runningNow && (isCrossProvider || wireDeferred)) {
                    // Do NOT mutate threadModels mid-run: host keeps active turn on original provider
                    // and applies the switch on the next turn (or immediately if user taps "Switch now").
                    if (effectiveScopedKey != null) {
                        onSetDeferred(
                            PendingBotDeferredSwitch(
                                targetModelId = effectiveModelId,
                                targetModelLabel = effectiveLabel,
                                targetProviderInstanceId = effectiveInst,
                                targetProviderLabel = effectiveProviderLabel,
                                runId = effectiveScopedKey,
                                scopedThreadKey = effectiveScopedKey,
                            ),
                        )
                    }
                } else {
                    onSetDeferred(null)
                    if (effectiveScopedKey != null && !runningNow) {
                        runtime.frames.threadModels.apply(
                            effectiveScopedKey,
                            JSONObject().put("modelSelection", modelObj),
                        )
                    }
                }

                if (route.isRemoteHub && parsedBot != null && !route.targetNodeId.isNullOrBlank()) {
                    onCacheRemoteProfile(parsedBot)
                }
                M4CResult.Success(buildResult(parsedBot ?: profile))
            }
        }
    }
}
