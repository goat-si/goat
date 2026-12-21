package si.goat.mobile.features.settings

import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.persistence.HotShellOverlayGoatCoreClient
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.settings.notifications.SettingsPreviewSuppression
import si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry
import si.goat.mobile.features.threads.detail.ModelPickerFavoritesStore
import java.lang.ref.WeakReference
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Beta 17 live `subscribe_settings` & `update_settings` bindings for [LiveSettingsSuiteService]:
 * - `B18-SET-01` (`#6886`): Host `hidePreviews` notification privacy read/write & preview suppression.
 * - `B18-SET-02` (`#6344`): Host `modelFavorites` read + `update_settings.setModelFavorites` write +
 *   per-environment persistence & union composer mirror in [ModelPickerFavoritesStore].
 *
 * Kept in a dedicated file so [LiveSettingsSuiteService.kt] stays strictly under the 800-line ratchet.
 */
internal class LiveSettingsBeta17State {
    val lastHostNotifsObjByEnv = ConcurrentHashMap<String, JSONObject>()
    val lastHostModelFavsObjByEnv = ConcurrentHashMap<String, JSONObject>()
    val confirmedModelFavoritesByEnv = ConcurrentHashMap<String, List<HostModelFavorite>>()
    val modelFavoritesWriteMutex = Mutex()
}

/**
 * Zero-reflection registry bridging production [CutoverGatedGoatCoreClient.settingsSuite] (which
 * forwards [SettingsSuiteService] without directly implementing [SettingsBeta17Service]) to the
 * live [LiveSettingsSuiteService] constructed post-cutover, while failing closed for pre-cutover
 * clients, [PreviewSettingsSuiteService], [UnconfiguredSettingsSuiteService], and test fakes.
 */
internal object LiveSettingsBeta17Registry {
    @Volatile private var liveServiceRef: WeakReference<LiveSettingsSuiteService>? = null
    @Volatile private var cutoverWrapperRef: WeakReference<SettingsSuiteService>? = null

    fun registerLiveService(service: LiveSettingsSuiteService) {
        liveServiceRef = WeakReference(service)
    }

    fun onClientAttached(client: GoatCoreClient) {
        ProviderAuthClientRegistry.onClientAttached(client)
        cutoverWrapperRef = if (client is CutoverGatedGoatCoreClient || client is HotShellOverlayGoatCoreClient) {
            WeakReference(client.settingsSuite)
        } else {
            null
        }
        (client.settingsSuite as? LiveSettingsSuiteService)?.let { live ->
            registerLiveService(live)
            live.attachComposerModelFavoritesSyncBridge()
        }
    }

    internal fun registerCutoverWrapperForTesting(wrapper: SettingsSuiteService?) {
        cutoverWrapperRef = wrapper?.let(::WeakReference)
    }

    internal fun resetForTesting() {
        liveServiceRef = null
        cutoverWrapperRef = null
    }

    fun resolveBeta17Service(service: SettingsSuiteService): SettingsBeta17Service? {
        if (service is SettingsBeta17Service) return service
        val cutoverWrapper = cutoverWrapperRef?.get() ?: return null
        if (service !== cutoverWrapper) return null
        return liveServiceRef?.get()
    }
}

internal fun LiveSettingsSuiteService.registerLiveBeta17Service() {
    LiveSettingsBeta17Registry.registerLiveService(this)
    ProviderAuthClientRegistry.registerLiveService(this)
    attachComposerModelFavoritesSyncBridge()
}

internal fun normalizeHostNotificationsJsonForHydration(rawNotifs: JSONObject): JSONObject {
    val copy = JSONObject(rawNotifs.toString())
    // Rust omits `hidePreviews` when false (`skip_serializing_if = "is_false"`), so a present
    // `settings.notifications` object without `hidePreviews` explicitly means `false`.
    if (!copy.has("hidePreviews") || copy.isNull("hidePreviews")) {
        copy.put("hidePreviews", false)
    }
    return copy
}

internal suspend fun LiveSettingsSuiteService.ensureLiveHostSettings(
    envId: String,
    timeoutMs: Long = 1_500L,
): JSONObject? {
    runtime.frames.hostSettingsFor(envId)?.let { return it }
    if (!runtime.isConnected(envId)) return null
    val scopeId = "ws:settings:probe:$envId:${freshCid()}"
    val subId = runtime.subscribeOnHostWithId(
        scopeId = scopeId,
        environmentId = envId,
        topic = LiveGoatCoreClient.TOPIC_SUBSCRIBE_SETTINGS,
        params = null,
    )
    // Fail fast when the subscription could not be opened (e.g., relayed peer or detached socket).
    if (subId.isNullOrBlank()) return runtime.frames.hostSettingsFor(envId)
    return try {
        var elapsedMs = 0L
        val limitMs = timeoutMs.coerceAtLeast(0L)
        while (true) {
            runtime.frames.hostSettingsFor(envId)?.let { return it }
            if (elapsedMs >= limitMs || !runtime.isConnected(envId)) break
            val step = minOf(10L, limitMs - elapsedMs)
            delay(step)
            elapsedMs += step
        }
        runtime.frames.hostSettingsFor(envId)
    } finally {
        runtime.unsubscribeOnHost(envId, subId)
    }
}

/**
 * Read-before-write `hidePreviews` toggle (`B18-SET-01`, `#6886`):
 * Rust `update_settings` replaces the entire `HostNotificationSettings` object, so we MUST have
 * hydrated live host `settings` before writing so `agentScope` and `quietHours` are never clobbered.
 * Fails closed if the computer does not return its settings frame.
 */
internal suspend fun LiveSettingsSuiteService.applyHidePreviewsToggleImpl(
    envId: String?,
    value: Boolean,
): M4CResult<SettingsSuiteSnapshot> {
    val targetEnv = envId?.trim().orEmpty()
    if (targetEnv.isEmpty() || !runtime.isConnected(targetEnv)) {
        return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
    }
    val hostSettings = ensureLiveHostSettings(targetEnv)
        ?: return M4CResult.Failure(M4CServiceError.Offline("The computer did not return notification settings."))
    val merged = RustWave2SettingsAdapter.previewMergedNotificationsJson(
        currentHostNotificationsJson(targetEnv),
        JSONObject().put("hidePreviews", value),
    )
    return rpcOrFail(targetEnv, "update_settings", JSONObject().put("notifications", merged)) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull()
        val settingsObj = root?.optJSONObject("settings") ?: root
        val confirmedNotif = settingsObj?.optJSONObject("notifications")
        val normalized = confirmedNotif?.let(::normalizeHostNotificationsJsonForHydration)
        if (normalized != null) {
            runCatching { settingsStore.mergeNotificationPreferencesJson(targetEnv, normalized.toString()) }
            SettingsPreviewSuppression.record(targetEnv, normalized.optBoolean("hidePreviews", false))
        } else {
            // Real Rust host returns `{}` (`CommandValue::default()`); persist the confirmed merged payload.
            runCatching { settingsStore.mergeNotificationPreferencesJson(targetEnv, merged.toString()) }
            SettingsPreviewSuppression.record(targetEnv, value)
        }
        // Keep the pre-update frame identity recorded so loadSnapshot() won't overwrite with stale cache.
        hostSettings.optJSONObject("notifications")?.let { beta17.lastHostNotifsObjByEnv[targetEnv] = it }
        loadSnapshot()
    }
}

internal fun LiveSettingsSuiteService.syncHostModelFavoritesFromFrameIfFresh(
    envId: String?,
    hostSettings: JSONObject?,
) {
    if (envId.isNullOrBlank() || hostSettings == null) return
    val prev = beta17.lastHostModelFavsObjByEnv[envId]
    if (prev === hostSettings) return
    beta17.lastHostModelFavsObjByEnv[envId] = hostSettings
    // Rust omits `modelFavorites` when empty (`skip_serializing_if = "Vec::is_empty"`),
    // so a present `settings` object without `modelFavorites` explicitly means `emptyList()`.
    val favorites = HostModelFavorite.parseList(hostSettings.optJSONArray("modelFavorites")) ?: emptyList()
    beta17.confirmedModelFavoritesByEnv[envId] = favorites
    ModelPickerFavoritesStore.saveForEnvironment(contextProvider(), envId, favorites)
}

internal fun LiveSettingsSuiteService.mirrorLiveHostModelFavoritesIfPresent(
    envId: String?,
    hostSettings: JSONObject?,
) = syncHostModelFavoritesFromFrameIfFresh(envId, hostSettings)

internal fun LiveSettingsSuiteService.resolveModelFavoritesTargetEnvId(explicitEnvId: String? = null): String? {
    if (!explicitEnvId.isNullOrBlank()) {
        return explicitEnvId.takeIf { runtime.isDirectlyConnected(it) }
    }
    val scopeIds = scopeProvider().selectedEnvironmentIds
    // Empty explicit scope ("no machines selected") MUST NOT fall back to an unselected host.
    if (scopeIds != null && scopeIds.isEmpty()) return null
    val wsHosts = runtime.workspaceFlow.value.hosts
    // Only directly attached hosts accept `update_settings` (relayed peer frames carrying `machine`
    // are rejected by `phone_policy.rs` as `LocalUiOnly`).
    val eligible = wsHosts.filter { host ->
        runtime.isDirectlyConnected(host.id) && (scopeIds == null || host.id in scopeIds)
    }
    val preferredId = chosenHomeEnvId ?: runtime.activeEnvironmentId
    if (!preferredId.isNullOrBlank()) {
        eligible.firstOrNull { it.id == preferredId }?.let { return it.id }
    }
    eligible.firstOrNull()?.let { return it.id }
    // When an explicit non-null scope was selected and none of its hosts are directly connected, stay null.
    if (scopeIds != null) return null
    return runtime.activeEnvironmentId?.takeIf { runtime.isDirectlyConnected(it) }
}

internal suspend fun LiveSettingsSuiteService.loadHostModelFavoritesImpl(
    explicitEnvId: String? = null,
): M4CResult<HostModelFavoritesSnapshot> {
    val envId = resolveModelFavoritesTargetEnvId(explicitEnvId)
        ?: return M4CResult.Failure(M4CServiceError.Offline("No connected computer is available."))
    val hostSettings = ensureLiveHostSettings(envId)
    syncHostModelFavoritesFromFrameIfFresh(envId, hostSettings)
    val favorites = beta17.confirmedModelFavoritesByEnv[envId]
        ?: ModelPickerFavoritesStore.loadForEnvironment(contextProvider(), envId)
    val label = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name?.ifBlank { envId } ?: envId
    val options = runtime.frames.usageAndCatalog.availableModels(envId).map { model ->
        val providerId = model.providerInstanceId?.trim()?.takeIf { it.isNotEmpty() }
            ?: model.provider.trim().lowercase(Locale.US)
        HostModelFavoriteOption(
            provider = providerId,
            providerLabel = model.provider.ifBlank { providerId },
            model = model.id,
            displayName = model.label.ifBlank { model.id },
        )
    }
    return M4CResult.Success(
        HostModelFavoritesSnapshot(
            environmentId = envId,
            environmentLabel = label,
            canWrite = runtime.isDirectlyConnected(envId),
            favorites = favorites,
            availableModels = options,
        ),
    )
}

internal suspend fun LiveSettingsSuiteService.updateHostModelFavoritesImpl(
    environmentId: String,
    changes: List<HostModelFavoriteChange>,
): M4CResult<List<HostModelFavorite>> = beta17.modelFavoritesWriteMutex.withLock {
    val envId = environmentId.trim()
    if (envId.isEmpty() || !runtime.isDirectlyConnected(envId)) {
        return@withLock M4CResult.Failure(M4CServiceError.Offline("No connected computer is available."))
    }
    val hostSettings = runtime.frames.hostSettingsFor(envId)
    syncHostModelFavoritesFromFrameIfFresh(envId, hostSettings)
    val existing = beta17.confirmedModelFavoritesByEnv[envId]
        ?: ModelPickerFavoritesStore.loadForEnvironment(contextProvider(), envId)
    val validatedNext = HostModelFavorite.applyChanges(changes, existing).getOrElse { err ->
        return@withLock M4CResult.Failure(
            M4CServiceError.ValidationFailed(err.message ?: "Invalid favorite model change."),
        )
    }
    val changesArr = JSONArray()
    changes.forEach { changesArr.put(it.toWireJson()) }
    val params = JSONObject().put("setModelFavorites", changesArr)
    rpcOrFail(envId, "update_settings", params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull()
        val settingsObj = root?.optJSONObject("settings")
        val confirmed = if (settingsObj != null) {
            HostModelFavorite.parseList(settingsObj.optJSONArray("modelFavorites")) ?: emptyList()
        } else {
            validatedNext
        }
        runtime.frames.hostSettingsFor(envId)?.let { beta17.lastHostModelFavsObjByEnv[envId] = it }
        beta17.confirmedModelFavoritesByEnv[envId] = confirmed
        ModelPickerFavoritesStore.saveForEnvironment(contextProvider(), envId, confirmed)
        M4CResult.Success(confirmed)
    }
}

internal fun LiveSettingsSuiteService.attachComposerModelFavoritesSyncBridge() {
    ModelPickerFavoritesStore.setHostFavoriteSyncHandler { change ->
        val envId = resolveModelFavoritesTargetEnvId() ?: return@setHostFavoriteSyncHandler
        runtime.scope.launch(ioDispatcher) {
            val res = updateHostModelFavoritesImpl(envId, listOf(change))
            if (res is M4CResult.Failure) {
                val rollbackList = beta17.confirmedModelFavoritesByEnv[envId]
                    ?: ModelPickerFavoritesStore.loadForEnvironment(contextProvider(), envId)
                ModelPickerFavoritesStore.saveForEnvironment(contextProvider(), envId, rollbackList)
            }
        }
    }
}
