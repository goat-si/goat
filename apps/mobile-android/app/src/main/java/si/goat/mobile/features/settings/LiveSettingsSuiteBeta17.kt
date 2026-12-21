package si.goat.mobile.features.settings

import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.notifications.SettingsPreviewSuppression
import si.goat.mobile.features.threads.detail.ModelPickerFavoritesStore
import java.util.Locale

/**
 * Beta 17 live `subscribe_settings` & `update_settings` bindings for [LiveSettingsSuiteService]:
 * - `B18-SET-01` (`#6886`): Host `hidePreviews` notification privacy read/write & preview suppression.
 * - `B18-SET-02` (`#6344`): Host `modelFavorites` read + `update_settings.setModelFavorites` write +
 *   per-environment persistence & union composer mirror in [ModelPickerFavoritesStore].
 *
 * Kept in a dedicated file so [LiveSettingsSuiteService.kt] stays strictly under the 800-line ratchet.
 */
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
        if (!subId.isNullOrBlank()) {
            runtime.unsubscribeOnHost(envId, subId)
        }
    }
}

internal fun LiveSettingsSuiteService.planHidePreviewsToggleImpl(
    envId: String?,
    value: Boolean,
): LiveSettingsSuiteService.PlannedHostRpc {
    val merged = RustWave2SettingsAdapter.previewMergedNotificationsJson(
        currentHostNotificationsJson(envId),
        JSONObject().put("hidePreviews", value),
    )
    return LiveSettingsSuiteService.PlannedHostRpc(
        method = "update_settings",
        params = JSONObject().put("notifications", merged),
        onSuccess = { raw ->
            if (!envId.isNullOrBlank()) {
                val root = runCatching { JSONObject(raw) }.getOrNull()
                val settingsObj = root?.optJSONObject("settings") ?: root
                val confirmedNotif = settingsObj?.optJSONObject("notifications")
                val normalized = confirmedNotif?.let(::normalizeHostNotificationsJsonForHydration)
                if (normalized != null) {
                    runCatching { settingsStore.mergeNotificationPreferencesJson(envId, normalized.toString()) }
                    SettingsPreviewSuppression.record(envId, normalized.optBoolean("hidePreviews", false))
                } else {
                    SettingsPreviewSuppression.record(envId, value)
                }
            }
        },
    )
}

internal class LiveSettingsBeta17State {
    val lastHostNotifsObjByEnv = java.util.concurrent.ConcurrentHashMap<String, JSONObject>()
    val lastHostModelFavsObjByEnv = java.util.concurrent.ConcurrentHashMap<String, JSONObject>()
    val confirmedModelFavoritesByEnv = java.util.concurrent.ConcurrentHashMap<String, List<HostModelFavorite>>()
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
        return explicitEnvId.takeIf { id ->
            runtime.isConnected(id) || runtime.workspaceFlow.value.hosts.any { it.id == id && it.isOnline }
        }
    }
    val scopeIds = LiveSettingsSuiteRuntimeBindings.currentScope.selectedEnvironmentIds
    val wsHosts = runtime.workspaceFlow.value.hosts
    val eligible = wsHosts.filter { host ->
        val online = host.isOnline || runtime.isConnected(host.id)
        online && (scopeIds == null || host.id in scopeIds)
    }
    val preferredId = chosenHomeEnvId ?: runtime.activeEnvironmentId
    if (!preferredId.isNullOrBlank()) {
        eligible.firstOrNull { it.id == preferredId }?.let { return it.id }
    }
    eligible.firstOrNull()?.let { return it.id }
    return targetEnvironmentId()?.takeIf { runtime.isConnected(it) }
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
            canWrite = runtime.isConnected(envId),
            favorites = favorites,
            availableModels = options,
        ),
    )
}

internal suspend fun LiveSettingsSuiteService.updateHostModelFavoritesImpl(
    environmentId: String,
    changes: List<HostModelFavoriteChange>,
): M4CResult<List<HostModelFavorite>> {
    val envId = environmentId.trim()
    if (envId.isEmpty() || !runtime.isConnected(envId)) {
        return M4CResult.Failure(M4CServiceError.Offline("No connected computer is available."))
    }
    val hostSettings = runtime.frames.hostSettingsFor(envId)
    syncHostModelFavoritesFromFrameIfFresh(envId, hostSettings)
    val existing = beta17.confirmedModelFavoritesByEnv[envId]
        ?: ModelPickerFavoritesStore.loadForEnvironment(contextProvider(), envId)
    val validatedNext = HostModelFavorite.applyChanges(changes, existing).getOrElse { err ->
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(err.message ?: "Invalid favorite model change."),
        )
    }
    val changesArr = JSONArray()
    changes.forEach { changesArr.put(it.toWireJson()) }
    val params = JSONObject().put("setModelFavorites", changesArr)
    return rpcOrFail(envId, "update_settings", params) { raw ->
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
            if (res is M4CResult.Failure && res.error is M4CServiceError.ValidationFailed) {
                beta17.confirmedModelFavoritesByEnv[envId]?.let { confirmed ->
                    ModelPickerFavoritesStore.saveForEnvironment(contextProvider(), envId, confirmed)
                }
            }
        }
    }
}
