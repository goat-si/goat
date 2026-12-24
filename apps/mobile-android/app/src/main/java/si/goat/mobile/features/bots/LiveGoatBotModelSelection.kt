package si.goat.mobile.features.bots

import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport.withRoute
import si.goat.mobile.features.bots.chat.GoatBotDeferredSwitchState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.accountFor
import si.goat.mobile.features.threads.newtask.optionIn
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
    val baselineThreadModelSignature: String?,
    val isPrimarySessionThread: Boolean,
    val scopedThreadKey: String?,
    val baselineRuntimeMode: String? = null,
)

/** Locally observed deferred cross-provider switch while a primary bot turn is actively running. */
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
 * - Generation-fenced `localModelOverride` using pre-RPC baseline + TTL auto-clear (never snaps back
 *   before `bot_changed` and never locks forever).
 * - Primary session threads update via `update_bot` without mutating `threadModels` mid-run and project
 *   `deferredModelSwitch`; secondary chat tabs update via `change_thread` and never show primary deferred banners.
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

    private fun threadModelSignature(sel: ComposerSelection?): String? {
        if (sel == null || sel.modelId.isBlank()) return null
        return "${sel.providerInstanceId.orEmpty()}|${sel.modelId}|${canonicalEffortKey(sel.effort)}|${sel.runtimeMode}"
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
        val threadModel = scopedKey?.let { runtime.frames.threadModels.current(it) }
            ?.takeIf { it.modelId.isNotBlank() }

        var effectiveOverride = pendingOverride
        if (effectiveOverride != null) {
            val nowMs = runtime.clockMs()
            val expired = nowMs - effectiveOverride.createdAtMs > OVERRIDE_TTL_MS
            val threadChanged = (effectiveOverride.scopedThreadKey != null &&
                scopedKey != null &&
                effectiveOverride.scopedThreadKey != scopedKey) ||
                effectiveOverride.isPrimarySessionThread != isPrimarySessionThread
            val shouldClear = if (isPrimarySessionThread) {
                val baselineChanged = profile?.modelJson != null &&
                    (profile.modelJson != effectiveOverride.baselineProfileJson ||
                        profile.runtimeMode != effectiveOverride.baselineRuntimeMode)
                val matchesProfile = profileModel != null &&
                    effectiveOverride.selection.modelId == profileModel.modelId &&
                    (effectiveOverride.selection.providerInstanceId.isNullOrBlank() ||
                        effectiveOverride.selection.providerInstanceId == profileModel.instanceId) &&
                    canonicalEffortKey(effectiveOverride.selection.effort) == canonicalEffortKey(profileModel.reasoningEffort) &&
                    LiveGoatBotRuntimeMode.same(effectiveOverride.selection.runtimeMode, profile?.runtimeMode)
                expired || threadChanged || baselineChanged || matchesProfile
            } else {
                val curSig = threadModelSignature(threadModel)
                val baselineChanged = curSig != null && curSig != effectiveOverride.baselineThreadModelSignature
                val matchesThread = threadModel != null &&
                    effectiveOverride.selection.modelId == threadModel.modelId &&
                    (effectiveOverride.selection.providerInstanceId.isNullOrBlank() ||
                        effectiveOverride.selection.providerInstanceId == threadModel.providerInstanceId) &&
                    canonicalEffortKey(effectiveOverride.selection.effort) == canonicalEffortKey(threadModel.effort) &&
                    LiveGoatBotRuntimeMode.same(effectiveOverride.selection.runtimeMode, threadModel.runtimeMode)
                expired || threadChanged || baselineChanged || matchesThread
            }
            if (shouldClear) {
                clearOverride(effectiveOverride.generation)
                effectiveOverride = null
            }
        }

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
            runtimeMode = effectiveOverride?.selection?.runtimeMode
                ?: LiveGoatBotRuntimeMode.current(isPrimarySessionThread, profile, threadModel).englishLabel,
        )
    }

    fun resolveDeferredSwitch(
        scopedKey: String?,
        isPrimarySessionThread: Boolean,
        activeRunId: String?,
        profile: LiveBotProfile?,
        availableModels: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        pendingDeferred: PendingBotDeferredSwitch?,
        clearDeferred: () -> Unit,
    ): GoatBotDeferredSwitchState? {
        // Secondary chat tabs own their own thread via `change_thread`; never project the bot's
        // primary session deferred switch onto a secondary chat tab.
        if (!isPrimarySessionThread) return null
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
                targetProviderLabel = opt?.accountFor(wirePending.instanceId)?.provider?.takeIf { it.isNotBlank() } ?: wirePending.instanceId,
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
                targetProviderLabel = opt?.accountFor(nextProfile.instanceId)?.provider?.takeIf { it.isNotBlank() } ?: nextProfile.instanceId,
                runId = activeRunId,
            )
        }

        return null
    }

    /**
     * The one account that has [modelId], when the chosen account belongs to another provider: a switch from Claude to a Codex
     * model can still carry the old account. Another account of the same provider is never taken; it has its own sign-in and limits.
     * Only for a switch: with a model of [current] the person kept the model, and "default" names a different model per provider.
     */
    private fun otherProviderOf(instanceId: String, modelId: String, available: List<ComposerModelOption>, current: Set<String>): ComposerModelOption? {
        if (modelId in current || modelId.equals("default", ignoreCase = true)) return null
        val driver = available.firstOrNull { it.providerInstanceId == instanceId }?.providerDriver ?: return null
        return available.filter { it.id == modelId }.singleOrNull()?.takeIf { it.providerDriver != null && it.providerDriver != driver }
    }

    suspend fun performSelectModel(
        selection: ComposerSelection,
        route: BotTargetRoute,
        profile: LiveBotProfile?,
        botKey: String,
        rawTid: String?,
        isPrimarySessionThread: Boolean,
        available: List<ComposerModelOption>,
        runtime: LiveGoatCoreClientRuntime,
        generationCounter: AtomicLong,
        freshCid: () -> String,
        onCacheRemoteProfile: (LiveBotProfile) -> Unit,
        onSetOverride: (PendingBotModelOverride) -> Unit,
        onClearOverrideIfGeneration: (Long) -> Unit,
        onSetDeferred: (PendingBotDeferredSwitch?) -> Unit,
        pendingOverride: PendingBotModelOverride?,
        relayedModeRefusal: () -> String,
        buildResult: (LiveBotProfile?) -> si.goat.mobile.features.bots.chat.GoatBotFullSnapshot,
    ): M4CResult<si.goat.mobile.features.bots.chat.GoatBotFullSnapshot> {
        val transport = route.transportEnvId
            ?: return M4CResult.Failure(M4CServiceError.Offline("No host connected."))
        val modelId = selection.modelId.trim()
        if (modelId.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Choose an available model."))
        }
        val requestedInst = selection.providerInstanceId?.takeIf { it.isNotBlank() }
        val resolvedOption = if (requestedInst != null) {
            val current = setOfNotNull(
                (profile?.parsedModel ?: parseBotModelSelectionJson(profile?.modelJson))?.modelId,
                rawTid?.let { runtime.frames.threadModels.current(HostScopedThreadId.format(route.effectiveEnvId, it)).modelId },
            )
            selection.optionIn(available) ?: otherProviderOf(requestedInst, modelId, available, current)
        } else {
            ComposerModelOption.resolve(available, modelId)
        }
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

        val generation = generationCounter.incrementAndGet()
        val scopedKey = rawTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
        val preRpcProfileJson = profile?.modelJson
        val preRpcThreadModel = scopedKey?.let { runtime.frames.threadModels.current(it) }
        val preRpcThreadSig = threadModelSignature(preRpcThreadModel)
        val mode = LiveGoatBotRuntimeMode.plan(
            requested = selection.runtimeMode,
            current = LiveGoatBotRuntimeMode.current(isPrimarySessionThread, profile, preRpcThreadModel?.takeIf { it.modelId.isNotBlank() }),
            pending = pendingOverride?.takeIf { it.scopedThreadKey == scopedKey }?.selection?.runtimeMode,
        )
        // The host takes a model change only for a computer behind this one (phone_roster.rs model_change).
        if (mode.changed && route.isRemoteHub) return M4CResult.Failure(M4CServiceError.ValidationFailed(relayedModeRefusal()))
        val runningBefore = isActiveRun(scopedKey, runtime)
        val currentThreadInst = preRpcThreadModel?.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
            ?: profile?.parsedModel?.instanceId?.trim()?.takeIf { it.isNotEmpty() }

        // Secondary chat tabs switch via `change_thread` (matching iOS `LiveGoatCoreClient+BotSessionModels.swift:52-68`),
        // leaving the bot's primary `defaultModelSelection` untouched.
        if (!isPrimarySessionThread && rawTid != null) {
            val changeParams = JSONObject()
                .put("threadId", rawTid)
                .put("modelSelection", modelObj)
                .apply { if (mode.changed) put("runtimeMode", mode.mode.wireValue) }
                .withRoute(route, runtime, includeExpectedPoolOwner = false)
            return when (val res = runtime.performCanonicalRpc(transport, LiveGoatCoreClient.METHOD_CHANGE_THREAD, changeParams, freshCid())) {
                is CoreValueResult.Failure -> {
                    onClearOverrideIfGeneration(generation)
                    M4CResult.Failure(
                        if (res.isUnavailable) M4CServiceError.Offline(res.message)
                        else M4CServiceError.ValidationFailed(res.message),
                    )
                }
                is CoreValueResult.Success -> {
                    if (generation != generationCounter.get()) {
                        return M4CResult.Success(buildResult(profile))
                    }
                    val effectiveEffort = if (sanitizedOptions.length() > 0) {
                        normalizeEffortDisplayLabel(
                            ModelSwitchOptionsSanitizer.extractReasoningEffortLabel(sanitizedOptions, descriptors),
                            descriptors,
                        )
                    } else {
                        ""
                    }
                    val effectiveLabel = resolvedOption?.label?.takeIf { it.isNotBlank() }
                        ?: selection.modelLabel.ifBlank { modelId }
                    val resolvedSel = ComposerSelection(
                        modelId = modelId,
                        modelLabel = effectiveLabel,
                        effort = effectiveEffort,
                        mode = selection.mode,
                        providerInstanceId = inst,
                        runtimeMode = mode.mode.englishLabel,
                    )
                    if (scopedKey != null) {
                        runtime.frames.threadModels.apply(
                            scopedKey,
                            JSONObject().put("modelSelection", modelObj).put("runtimeMode", mode.mode.wireValue),
                        )
                    }
                    onSetOverride(
                        PendingBotModelOverride(
                            selection = resolvedSel,
                            generation = generation,
                            createdAtMs = runtime.clockMs(),
                            baselineProfileJson = preRpcProfileJson,
                            baselineThreadModelSignature = preRpcThreadSig,
                            isPrimarySessionThread = false,
                            scopedThreadKey = scopedKey,
                        ),
                    )
                    M4CResult.Success(buildResult(profile))
                }
            }
        }

        val params = JSONObject().put("botId", botKey).put("defaultModelSelection", modelObj)
            .apply { if (mode.changed) put("runtimeMode", mode.mode.wireValue) }
            .withRoute(route, runtime, includeExpectedPoolOwner = route.isRemoteHub)

        return when (val res = runtime.performCanonicalRpc(transport, "update_bot", params, freshCid())) {
            is CoreValueResult.Failure -> {
                onClearOverrideIfGeneration(generation)
                M4CResult.Failure(
                    if (res.isUnavailable) M4CServiceError.Offline(res.message)
                    else M4CServiceError.ValidationFailed(res.message),
                )
            }
            is CoreValueResult.Success -> {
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
                    runtimeMode = mode.mode.englishLabel,
                )
                // Store PRE-RPC `preRpcProfileJson` as baseline so refreshes before async `bot_changed`
                // arrives keep the optimistic pick instead of snapping back immediately!
                onSetOverride(
                    PendingBotModelOverride(
                        selection = resolvedSel,
                        generation = generation,
                        createdAtMs = runtime.clockMs(),
                        baselineProfileJson = preRpcProfileJson,
                        baselineThreadModelSignature = preRpcThreadSig,
                        isPrimarySessionThread = true,
                        scopedThreadKey = scopedKey,
                        baselineRuntimeMode = profile?.runtimeMode,
                    ),
                )

                val effectiveTid = rawTid ?: parsedBot?.session?.takeIf { it.isNotBlank() }
                    ?.let(LiveGoatBotFullSupport::stripRawThreadId)
                val effectiveScopedKey = effectiveTid?.let { HostScopedThreadId.format(route.effectiveEnvId, it) }
                val runningNow = runningBefore || isActiveRun(effectiveScopedKey, runtime)
                val isCrossProvider = currentThreadInst != null && currentThreadInst != effectiveInst
                val wireDeferred = parsedBot?.pendingDeferredSwitch != null

                if (runningNow && (isCrossProvider || wireDeferred)) {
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
