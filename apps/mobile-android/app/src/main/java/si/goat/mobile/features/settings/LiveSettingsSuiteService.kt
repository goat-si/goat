package si.goat.mobile.features.settings

import android.content.Context
import androidx.annotation.VisibleForTesting
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.push.postSettingsTest
import si.goat.mobile.core.push.prepareAlertPermission
import si.goat.mobile.core.rpc.HostHttpErrorBody
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.bots.LiveBotProfile
import si.goat.mobile.features.settings.bot.BotConnectorBindings
import si.goat.mobile.features.settings.bot.ChannelSupportStore
import si.goat.mobile.features.settings.bot.PreferencesPendingChannelOAuthStore
import si.goat.mobile.features.settings.bot.SettingsApprovalScope
import si.goat.mobile.features.settings.bot.SettingsBotAlerts
import si.goat.mobile.features.settings.bot.SettingsConnectorGrant
import si.goat.mobile.features.settings.bot.connectapps.GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED
import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.machines.EnvironmentUpdateReport
import si.goat.mobile.features.settings.machines.HostLanConnectionsStore
import si.goat.mobile.features.settings.machines.PhonePermissionStore
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryCache
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.memory.SettingsMemoryStatusStore
import si.goat.mobile.features.settings.memory.SettingsMemoryWriter
import si.goat.mobile.features.settings.memory.MemoryRemovedBackup
import si.goat.mobile.features.settings.memory.MemoryUndoResult
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.forgetMemoryV2Impl
import si.goat.mobile.features.settings.memory.loadMemoryFilesV2Impl
import si.goat.mobile.features.settings.memory.loadMemoryHistoryRunsV2Impl
import si.goat.mobile.features.settings.memory.readMemoryFileV2Impl
import si.goat.mobile.features.settings.memory.removeMemoryWithUndoV2Impl
import si.goat.mobile.features.settings.memory.revertMemoryHistoryRunV2Impl
import si.goat.mobile.features.settings.memory.saveMemoryFileV2Impl
import si.goat.mobile.features.settings.memory.searchMemoryV2Impl
import si.goat.mobile.features.settings.memory.undoRemoveMemoryV2Impl
import si.goat.mobile.features.settings.memory.updateMemoryConfigV2Impl
import si.goat.mobile.features.settings.memory.writeMemoryFileV2Impl
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

internal object LiveSettingsSuiteRuntimeBindings {
    @Volatile var appContext: Context? = null
    @Volatile var liveViewHttp: LiveViewHostRpc? = null
    @Volatile var cloudCalls: Wave12GCloudCoreCalls? = null
    @Volatile var currentScope: SettingsScope = SettingsScope()

    fun attach(context: Context?, client: GoatCoreClient?) {
        if (context != null) appContext = context.applicationContext ?: context
        if (client != null) {
            liveViewHttp = client as? LiveViewHostRpc
            cloudCalls = client as? Wave12GCloudCoreCalls
            LiveSettingsBeta17Registry.onClientAttached(client)
            AttachedLiveSettings.onClientAttached(client)
        }
    }

    fun updateScope(scope: SettingsScope) { currentScope = scope }
}

/**
 * Live [SettingsSuiteService] backed by canonical GOAT 2 host RPCs, Pen HTTP endpoints,
 * Rust `PreferencesStoreHandle` (`RustPreferencesStoreBinding`), and Rust Wave-2
 * `SettingsSuiteStoreHandle` (`RustSettingsSuiteStoreBinding`).
 */
internal class LiveSettingsSuiteService(
    internal val runtime: LiveGoatCoreClientRuntime,
    internal val reconnectHost: suspend (String) -> CoreActionResult,
    internal val removeHost: suspend (String) -> CoreActionResult,
    internal val switchActiveHost: suspend (String) -> CoreActionResult,
    internal val updateHostConnection: suspend (String, String, String) -> CoreActionResult = { _, _, _ ->
        CoreActionResult.Unavailable("Connection editing is not attached.")
    },
    internal val addHostDirectAddress: (String, String) -> CoreActionResult = { _, _ ->
        CoreActionResult.Unavailable("Direct address storage is not attached.")
    },
    internal val removeHostDirectAddress: (String, String) -> CoreActionResult = { _, _ ->
        CoreActionResult.Unavailable("Direct address storage is not attached.")
    },
    internal val pairedHostLookup: (String) -> PersistedPairedHost? = { null },
    private val accountHttpOverride: (suspend (envId: String, method: String, path: String, body: JSONObject?) -> Pair<Int, String>)? = null,
    internal val contextProvider: () -> Context? = { LiveSettingsSuiteRuntimeBindings.appContext },
    private val liveViewHttpProvider: () -> LiveViewHostRpc? = { LiveSettingsSuiteRuntimeBindings.liveViewHttp },
    internal val cloudCallsProvider: () -> Wave12GCloudCoreCalls? = { LiveSettingsSuiteRuntimeBindings.cloudCalls },
    private val testNotificationPoster: ((Context) -> Boolean)? = null,
    internal val browserUrlLauncher: ((String) -> Boolean)? = null,
    internal val scopeProvider: () -> SettingsScope = { LiveSettingsSuiteRuntimeBindings.currentScope },
    internal val versionLabelProvider: () -> String = { defaultVersionLabel() },
    internal val preferencesStore: RustPreferencesStoreBinding = RustPreferencesStoreAdapter.open(),
    internal val settingsStore: RustSettingsSuiteStoreBinding = RustWave2SettingsAdapter.openSettingsStore(),
    internal val ioDispatcher: CoroutineDispatcher = runtime.ioDispatcher,
) : SettingsSuiteService, SettingsBeta16Service, SettingsBeta17Service, SettingsPartialSource, SettingsMemoryWriter {

    internal data class CachedServerMeta(val serverVersion: String? = null, val platform: String? = null, val availableVersion: String? = null)
    /** [environmentId] is set when the call belongs to one computer, whichever one Settings shows. */
    internal data class PlannedHostRpc(val method: String, val params: JSONObject, val environmentId: String? = null, val onSuccess: ((String) -> Unit)? = null)

    /** Only tests change it, to reach the open Google gate. */
    @VisibleForTesting
    internal var googleDisconnectPurgeConfirmationUIImplemented = GOOGLE_DISCONNECT_PURGE_CONFIRMATION_UI_IMPLEMENTED

    internal val localPrefsStore = SettingsLocalPrefsStore(contextProvider)
    internal val appCaches by lazy { newAppCaches() }
    internal val machineEnabledOverrides = ConcurrentHashMap<String, Boolean>()

    private val confirmedHostTogglesByEnv = ConcurrentHashMap<String, ConcurrentHashMap<String, Boolean>>()
    private val lastHostSettingsRawByEnv = ConcurrentHashMap<String, String>()
    internal val beta17 = LiveSettingsBeta17State()
    init { registerLiveBeta17Service(); AttachedLiveSettings.register(this); HostLanConnectionsStore.attach(); ChannelSupportStore.attach(); SettingsHostPermissionStore.attach(); PhonePermissionStore.attach(); SettingsMemoryStatusStore.attach() }
    internal val lastDirectFailureByEnv = ConcurrentHashMap<String, String>()
    internal val lastUpdateReportByEnv = ConcurrentHashMap<String, EnvironmentUpdateReport>()
    internal val channels = si.goat.mobile.features.settings.bot.BotChannelOperationsClient(::openBrowserUrl, { runtime.clockMs() }, PreferencesPendingChannelOAuthStore(contextProvider), ChannelSupportStore::current, ::performScopedRpc)
    internal val cachedFallbacksByBot = ConcurrentHashMap<String, List<BotFallbackEntry>>()
    internal val confirmedFastRoutingByKey = ConcurrentHashMap<String, Pair<LiveBotProfile, JSONObject>>()
    internal val confirmedBotAlertsByEnv = ConcurrentHashMap<String, Pair<JSONObject?, SettingsBotAlerts>>()
    internal val cachedBotExcludeSharedMemoryByKey = ConcurrentHashMap<String, Boolean>()
    internal val cachedBotInstructionsByKey = ConcurrentHashMap<String, String>()
    internal val cachedBotSessionThreadByKey = ConcurrentHashMap<String, String>()
    internal val hydratedBotEnvs = ConcurrentHashMap.newKeySet<String>()
    internal val cachedServerMetaByEnv = ConcurrentHashMap<String, CachedServerMeta>()
    internal val cachedVoiceByEnv = ConcurrentHashMap<String, SettingsVoiceEnvironmentState>()
    internal val knownDecisionsById = ConcurrentHashMap<String, SettingsDecisionItem>()
    internal val cachedTasksByEnv = ConcurrentHashMap<String, List<SettingsScheduledTask>>()
    internal val memoryCache = SettingsMemoryCache()
    internal val cachedConnectorsByEnv = ConcurrentHashMap<String, List<SettingsConnector>>()
    internal val cachedConnectorSurfaceHashByEnv = ConcurrentHashMap<String, ConcurrentHashMap<String, String>>()
    internal val cachedBotConnectorBindingsByEnv = ConcurrentHashMap<String, Map<String, BotConnectorBindings>>()
    internal val cachedConnectorGrantsByEnv = ConcurrentHashMap<String, List<SettingsConnectorGrant>>()
    internal val cachedConnectorsLoadFailedByEnv = ConcurrentHashMap<String, Boolean>()
    internal val selectedConnectorBotIdByEnv = ConcurrentHashMap<String, String>()
    internal val cachedConnectorOAuthUrlById = ConcurrentHashMap<String, String>()
    internal val cachedApprovalsByEnv = ConcurrentHashMap<String, List<SettingsConnectorApproval>>()
    internal val cachedChannelsByEnv = ConcurrentHashMap<String, List<SettingsChannel>>()
    internal val cachedMemoryByEnv = ConcurrentHashMap<String, List<SettingsMemoryItem>>()
    internal val revokedDeviceIds = ConcurrentHashMap.newKeySet<String>()
    internal val confirmedServerControlsByEnv = ConcurrentHashMap<String, SettingsServerControls>()
    internal val computerUseByEnv = ConcurrentHashMap<String, ComputerUseSignal>()
    internal val computerUseAskedAtByEnv = ConcurrentHashMap<String, Long>()
    internal val cachedReadinessByEnv = ConcurrentHashMap<String, si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness>()
    internal val cachedSkillsByEnv = ConcurrentHashMap<String, si.goat.mobile.features.settings.pages.SettingsSkillsSnapshot>()

    @Volatile internal var cachedAccountState: SettingsAccountState? = null
    @Volatile internal var accountStatusError: String? = null
    @Volatile internal var cachedWebSessions: List<SettingsWebSession> = emptyList()
    @Volatile internal var pendingWebSessionRevokeNotice: Boolean = false
    @Volatile internal var webSessionsError: String? = null
    @Volatile internal var lastIncludeClosedDecisions: Boolean = false
    @Volatile internal var chosenHomeEnvId: String? = null
    @Volatile internal var cacheSizes = SettingsCacheSizes()
    internal val partialSnapshots = MutableSharedFlow<SettingsPartialSnapshot>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    override val partials: SharedFlow<SettingsPartialSnapshot> get() = partialSnapshots
    override val workspaceChanges: kotlinx.coroutines.flow.StateFlow<si.goat.mobile.core.models.WorkspaceSnapshot> get() = runtime.workspaceFlow

    internal fun preferencesStoreSnapshot(): RustClientPreferences = preferencesStore.snapshot()
    internal fun settingsStoreRevision(envId: String): Long = settingsStore.revision(envId)
    internal fun lastConnectorOAuthUrl(connectorId: String): String? = cachedConnectorOAuthUrlById[connectorId]
    internal fun freshCid(): String = "crq-${UUID.randomUUID()}"
    internal fun botCacheKey(envId: String?, botId: String): String = "${envId.orEmpty()}:$botId"
    internal fun desktopOnlyFailure(message: String): M4CResult.Failure = M4CResult.Failure(M4CServiceError.ValidationFailed(message))

    internal fun snapshotLocalPrefs(): Triple<Map<String, Boolean>, Map<String, Int>, Map<String, Int>> =
        localPrefsStore.snapshot()

    internal fun confirmedHostTogglesFor(envId: String?, hostSettings: JSONObject?): Map<String, Boolean> {
        if (envId.isNullOrBlank()) return emptyMap()
        hostSettings?.toString()?.let { rawStr ->
            if (lastHostSettingsRawByEnv[envId]?.let { it != rawStr } == true) confirmedHostTogglesByEnv.remove(envId)
            lastHostSettingsRawByEnv[envId] = rawStr
        }
        return confirmedHostTogglesByEnv[envId]?.let(::HashMap) ?: emptyMap()
    }

    private fun recordConfirmedHostToggle(envId: String?, controlId: String, value: Boolean) {
        if (envId.isNullOrBlank()) return
        runtime.frames.hostSettingsFor(envId)?.toString()?.let { lastHostSettingsRawByEnv[envId] = it }
        confirmedHostTogglesByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }[controlId] = value
    }

    internal fun targetEnvironmentId(explicitEnvId: String? = null): String? {
        if (!explicitEnvId.isNullOrBlank()) return explicitEnvId
        val scopeIds = scopeProvider().selectedEnvironmentIds
        if (!scopeIds.isNullOrEmpty()) {
            val wsHosts = runtime.workspaceFlow.value.hosts
            return scopeIds.firstOrNull { id -> runtime.isConnected(id) || wsHosts.any { it.id == id && it.isOnline } } ?: scopeIds.first()
        }
        return runtime.activeEnvironmentId
            ?: runtime.workspaceFlow.value.hosts.firstOrNull { it.isOnline || runtime.isConnected(it.id) }?.id
            ?: runtime.workspaceFlow.value.hosts.firstOrNull()?.id
            ?: runtime.pairedHostIds().firstOrNull()
    }

    internal suspend fun performScopedRpc(targetEnvId: String?, method: String, params: JSONObject): CoreValueResult<String> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(targetEnvironmentId(targetEnvId))
        val effectiveParams = if (machineRef != null && method in MACHINE_ROUTABLE_RPCS && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else params
        return runtime.performCanonicalRpc(transportEnv, method, effectiveParams, freshCid())
    }

    internal suspend fun <T> rpcOrFail(targetEnvId: String?, method: String, params: JSONObject, onSuccess: suspend (String) -> M4CResult<T>): M4CResult<T> =
        when (val res = performScopedRpc(targetEnvId, method, params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> onSuccess(res.value)
        }

    internal suspend fun invokeAccountHttpOverride(envId: String, method: String, path: String, body: JSONObject?): CoreValueResult<Pair<Int, String>>? =
        accountHttpOverride?.let { fn ->
            try { CoreValueResult.Success(fn(envId, method, path, body)) }
            catch (t: Throwable) { CoreValueResult.Failure(t.message?.trim().orEmpty().ifEmpty { "HTTP transport failed." }, isUnavailable = true) }
        }

    internal suspend fun performHostHttp(envId: String, method: String, path: String, body: JSONObject? = null): Pair<Int, String>? {
        accountHttpOverride?.let { return runCatching { it(envId, method, path, body) }.getOrNull() }
        val http = liveViewHttpProvider() ?: return null
        val (transportEnv, _) = runtime.resolveTransportAndMachine(envId)
        val res = if (method.equals("GET", ignoreCase = true)) http.performDeviceHttpGet(transportEnv ?: envId, path)
        else http.performDeviceHttpPost(transportEnv ?: envId, path, body?.toString() ?: "{}")
        return when (res) {
            is CoreValueResult.Success -> 200 to res.value
            is CoreValueResult.Failure -> HostHttpErrorBody.decode(res)
                ?: ((HTTP_STATUS_REGEX.find(res.message)?.groupValues?.getOrNull(1)?.toIntOrNull() ?: if (res.isUnavailable) 503 else 500) to JSONObject().put("error", res.message).toString())
        }
    }

    private suspend fun postAccountHttp(
        envId: String?,
        path: String,
        body: JSONObject,
        errorForStatus: (Int) -> String,
        onSuccess: suspend (String) -> M4CResult<SettingsSuiteSnapshot>,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val httpRes = performHostHttp(target, "POST", path, body)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(httpRes.second, errorForStatus(httpRes.first))))
        }
        return onSuccess(httpRes.second)
    }

    internal fun resolvedMainBotId(envId: String?): String {
        if (!envId.isNullOrBlank()) {
            runtime.frames.botRoster.machines.value[envId]?.profiles?.values?.firstOrNull { it.entry.isMain }?.entry?.id?.takeIf { it.isNotBlank() }?.let { return it }
            runtime.frames.fleetState.hostStatus(envId)?.poolMain?.botId?.takeIf { it.isNotBlank() }?.let { return it }
        }
        val bots = runtime.workspaceFlow.value.bots
        return bots.firstOrNull { it.isMain && (envId == null || it.rosterEnvironmentId == envId) }?.id?.takeIf { it.isNotBlank() }
            ?: bots.firstOrNull { it.isMain }?.id?.takeIf { it.isNotBlank() } ?: CANONICAL_MAIN_BOT_ID
    }

    internal fun currentHostNotificationsJson(envId: String?): JSONObject {
        if (envId.isNullOrBlank()) {
            return JSONObject(settingsStore.snapshotSectionJson("default", RustSettingsSection.NOTIFICATIONS).payloadJson).optJSONObject("data") ?: JSONObject()
        }
        val hostNotifs = runtime.frames.hostSettingsFor(envId)?.optJSONObject("notifications")
        if (hostNotifs != null && beta17.lastHostNotifsObjByEnv[envId] !== hostNotifs) {
            beta17.lastHostNotifsObjByEnv[envId] = hostNotifs
            runCatching { settingsStore.mergeNotificationPreferencesJson(envId, normalizeHostNotificationsJsonForHydration(hostNotifs).toString()) }
        }
        return JSONObject(settingsStore.snapshotSectionJson(envId, RustSettingsSection.NOTIFICATIONS).payloadJson).optJSONObject("data") ?: JSONObject()
    }

    internal fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    internal fun CoreActionResult.toM4cFailureOrNull(): M4CResult.Failure? = when (this) {
        CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
        is CoreActionResult.Unavailable -> M4CResult.Failure(M4CServiceError.Offline(reason))
        is CoreActionResult.Rejected -> M4CResult.Failure(M4CServiceError.ValidationFailed(message))
    }

    override fun localSnapshot(): SettingsSuiteSnapshot { restoreComputerThemeChoiceImpl(); return buildSnapshotImpl() }

    override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
        restoreComputerThemeChoiceImpl()
        TemporaryWebSessionAlerts.bind(runtime.frames.temporaryWebSessionAlertsByEnv)
        loadSectionsImpl(targetEnvironmentId())
        return M4CResult.Success(buildSnapshotImpl())
    }

    internal suspend fun refreshAccountAndWebSessions(envId: String) = coroutineScope {
        launch { refreshAccountStatus(envId) }
        launch { refreshWebSessions(envId) }
    }

    private suspend fun refreshAccountStatus(envId: String) {
        val ws = runtime.workspaceFlow.value
        val hostLabel = ws.hosts.firstOrNull { it.id == envId }?.name.orEmpty()
        val runningCount = ws.threads.count { it.isRunning }
        val statusPair = performHostHttp(envId, "GET", "/api/account/status")
        if (statusPair != null && statusPair.first in 200..299) {
            runCatching { JSONObject(statusPair.second) }.getOrNull()?.let {
                cachedAccountState = mergeRefreshedAccountStatusImpl(it, hostLabel, runningCount)
                accountStatusError = null
            }
        } else {
            val endpointUnsupported = statusPair == null || statusPair.first in setOf(404, 405, 501)
            val cloudSnap = (cloudCallsProvider()?.refreshCloudAccount() as? CoreValueResult.Success)?.value
            if (cloudSnap != null && (cloudSnap.account != null || endpointUnsupported)) {
                val acc = cloudSnap.account
                cachedAccountState = SettingsAccountState(acc != null, acc?.email?.takeIf { it.isNotBlank() } ?: "GOAT", acc?.email.orEmpty(), acc?.accountId.orEmpty(), "Google", SettingsAccountPlan.FREE, acc != null && acc.machines.isNotEmpty(), hostLabel, false, runningCount, statusLoaded = true)
                accountStatusError = null
            } else {
                accountStatusError = statusPair?.let { LiveSettingsSuiteParsers.extractHttpError(it.second, "Could not load account status.") } ?: "Could not load account status."
            }
        }
    }

    private suspend fun refreshWebSessions(envId: String) {
        val answer = performHostHttp(envId, "GET", "/api/account/web-sessions")
        val root = answer?.takeIf { it.first in 200..299 }?.let { runCatching { JSONObject(it.second) }.getOrNull() }
        // A computer without this route has no web sessions. Any other missing answer says nothing about them.
        webSessionsError = if (root != null || answer?.first in NO_SUCH_ROUTE) null else WEB_SESSIONS_FAILED
        if (root == null) return
        cachedWebSessions = LiveSettingsSuiteParsers.parseWebSessions(root)
        val pendingIds = root.optJSONArray("pendingRevocations")
        pendingWebSessionRevokeNotice = root.optBoolean("pendingRevokeAll", false) || (pendingIds != null && pendingIds.length() > 0)
    }

    override suspend fun revokeConnectorGrant(environmentId: String?, grantKey: String): M4CResult<SettingsSuiteSnapshot> {
        val target = environmentId?.takeIf { it.isNotBlank() }
            ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        if (!runtime.isConnected(target) || isRelayedImpl(target) || targetEnvironmentId() != target) {
            return M4CResult.Failure(M4CServiceError.Offline("The computer for this approval is offline or changed."))
        }
        return applyConnectorGrantRevokeImpl(target, grantKey)
    }

    override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId().let { if (mutation.isAboutBotPageBots) botPageEnvironmentImpl(it) else it }
        val connectId = (mutation as? SettingsMutation.Act)?.id?.takeIf { it.startsWith(SettingsControlIds.CHANNEL_CONNECT_PREFIX) }
        if (connectId != null) return connectChannelImpl(connectId.removePrefix(SettingsControlIds.CHANNEL_CONNECT_PREFIX))
        when (mutation) {
            is SettingsMutation.RunConfirmed -> return applyConfirmed(envId, mutation.confirmation)
            is SettingsMutation.SetConnectorAccess -> return applyConnectorAccessImpl(envId, mutation.connectorId, mutation.access, mutation.botId)
            is SettingsMutation.CompleteConnectorOAuth -> return applyConnectorOAuthCompleteImpl(envId, mutation.state, mutation.code)
            is SettingsMutation.SaveConnectorSecret -> return applyConnectorVaultSecretImpl(envId, mutation.connectorId, mutation.slotName, mutation.value)
            is SettingsMutation.Toggle -> {
                when (mutation.id) {
                    SettingsControlIds.NOTIFICATIONS_HIDE_PREVIEWS -> return applyHidePreviewsToggleImpl(envId, mutation.value)
                    SettingsControlIds.NOTIFICATIONS_QUIET -> return applyHostNotificationsPatchImpl(envId, JSONObject().put("quietHours", JSONObject().put("enabled", mutation.value)))
                    SettingsControlIds.NOTIFICATIONS_NEEDS_YOU -> return applyHostNotificationsPatchImpl(envId, JSONObject().put("muteExemptNeedsYou", mutation.value))
                    SettingsControlIds.NOTIFICATIONS_ONLY_AWAY -> return applyHostNotificationsPatchImpl(envId, JSONObject().put("phoneOnlyWhenAway", mutation.value))
                }
                if (mutation.id == SettingsControlIds.GOAT_BOT_FAST_REPLIES) return applyFastRepliesImpl(envId, mutation.value)
                desktopOnlyToggleMessageImpl(mutation.id)?.let { return desktopOnlyFailure(it) }
            }
            is SettingsMutation.Choose -> {
                when (mutation.id) {
                    SettingsControlIds.NOTIFICATIONS_QUIET_PRESET -> {
                        val p = SettingsNotificationsModel.QUIET_WINDOW_PRESETS.getOrNull(mutation.index) ?: return loadSnapshot()
                        return applyHostNotificationsPatchImpl(envId, JSONObject().put("quietHours", JSONObject().put("start", p.start).put("end", p.end)))
                    }
                    SettingsControlIds.NOTIFICATIONS_FINISHED -> {
                        val mode = SettingsFinishedTurnAlerts.entries.getOrNull(mutation.index) ?: return loadSnapshot()
                        val wire = when (mode) { SettingsFinishedTurnAlerts.OFF -> "off"; SettingsFinishedTurnAlerts.WHEN_UNFOCUSED -> "unfocused"; SettingsFinishedTurnAlerts.LONG_RUNS -> "long_only"; SettingsFinishedTurnAlerts.ALWAYS -> "always" }
                        return applyHostNotificationsPatchImpl(envId, JSONObject().put("turnCompleteMode", wire))
                    }
                    SettingsControlIds.NOTIFICATIONS_GRACE -> {
                        val grace = SettingsDesktopGrace.entries.getOrNull(mutation.index) ?: return loadSnapshot()
                        val secs = when (grace) { SettingsDesktopGrace.IMMEDIATE -> 0; SettingsDesktopGrace.SECONDS_15 -> 15; SettingsDesktopGrace.SECONDS_30 -> 30; SettingsDesktopGrace.SECONDS_60 -> 60 }
                        return applyHostNotificationsPatchImpl(envId, JSONObject().put("heldEscalationSecs", secs))
                    }
                }
                if (mutation.id.startsWith(PR_ROUTING_CONTROL_PREFIX)) return applyPullRequestRoutingImpl(mutation.id.removePrefix(PR_ROUTING_CONTROL_PREFIX), mutation.index)
                if (mutation.id == SettingsControlIds.GOAT_BOT_ALERTS) return applyBotAlertsImpl(envId, mutation.index)
                desktopOnlyChooseMessageImpl(mutation.id)?.let { return desktopOnlyFailure(it) }
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_ACCESS_PREFIX)) {
                    val access = SettingsConnectorAccess.entries.getOrNull(mutation.index) ?: return loadSnapshot()
                    return applyConnectorAccessImpl(envId, mutation.id.removePrefix(SettingsControlIds.CONNECTOR_ACCESS_PREFIX), access)
                }
            }
            is SettingsMutation.Act -> {
                val id = mutation.id
                when {
                    id.startsWith("connector.approve.") || id.startsWith("connector.deny.") -> {
                        val approve = id.startsWith("connector.approve.")
                        return applyConnectorApprovalImpl(envId, id.removePrefix(if (approve) "connector.approve." else "connector.deny."), approve)
                    }
                    id.startsWith(SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX) ->
                        return applyConnectorApprovalImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_ALWAYS_TARGET_PREFIX), true, SettingsApprovalScope.ALWAYS_FOR_TARGET)
                    id.startsWith(SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX) ->
                        return applyConnectorApprovalImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_ALWAYS_BOT_PREFIX), true, SettingsApprovalScope.ALWAYS_FOR_BOT)
                    id.startsWith(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX) -> return applyConnectorSignOutImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_SIGN_OUT_PREFIX))
                    id.startsWith(SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX) ->
                        return applyConnectorGrantRevokeImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX))
                    id.startsWith(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX) -> return applyConnectorToggleImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX))
                    id.startsWith(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX) -> return applyConnectorReconsentOrOAuthImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX))
                    id.startsWith(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX) -> return applyConnectorOAuthLoginImpl(envId, id.removePrefix(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX))
                    id.startsWith(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX) -> {
                        val botId = id.removePrefix(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX)
                        if (envId != null && botId.isNotBlank()) selectConnectorBotImpl(envId, botId)
                        return M4CResult.Success(buildSnapshotImpl())
                    }
                    id.startsWith(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX) ->
                        return applyResetBotSessionImpl(envId, id.removePrefix(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX).ifBlank { resolvedMainBotId(envId) })
                    id.startsWith(SettingsControlIds.PROVIDERS_REFRESH_PREFIX) -> {
                        val targetId = id.removePrefix(SettingsControlIds.PROVIDERS_REFRESH_PREFIX).ifBlank { envId }
                        return rpcOrFail(targetId, "refresh_providers", JSONObject().put("refreshModels", true)) { loadSnapshot() }
                    }
                }
            }
            else -> Unit
        }
        val planned: PlannedHostRpc? = when (mutation) {
            is SettingsMutation.Toggle -> handleToggleMutation(envId, mutation.id, mutation.value)
            is SettingsMutation.Choose -> handleChooseMutation(envId, mutation.id, mutation.index)
            is SettingsMutation.Step -> {
                if (mutation.id == SettingsControlIds.THREAD_INACTIVE_DAYS) return desktopOnlyFailure(desktopOnlyToggleMessageImpl(SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE).orEmpty())
                localPrefsStore.putStep(mutation.id, mutation.value); null
            }
            is SettingsMutation.SubmitText -> { localPrefsStore.putText(mutation.id, mutation.text); null }
            is SettingsMutation.Act -> handleActMutation(envId, mutation.id)
            is SettingsMutation.UpdateBotProfile -> buildUpdateBotProfileCallImpl(envId, mutation)
            is SettingsMutation.SelectBotModel -> {
                val slug = resolveCanonicalModelSlug(envId, mutation.provider, mutation.model)
                PlannedHostRpc("update_bot", JSONObject().put("botId", resolvedMainBotId(envId)).put("defaultModelSelection", JSONObject().put("instanceId", mutation.provider).put("model", slug)))
            }
            is SettingsMutation.AddBackupModel -> {
                val slug = resolveCanonicalModelSlug(envId, mutation.provider, mutation.model)
                buildAddBackupModelCallImpl(envId, mutation.id, slug, mutation.provider)
            }
            is SettingsMutation.RemoveBackupModel -> buildRemoveBackupModelCallImpl(envId, mutation.id)
            is SettingsMutation.RenameProject -> PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("title", mutation.name))
            is SettingsMutation.SetProjectPinned -> PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("pinned", mutation.pinned))
            is SettingsMutation.SetProjectArchived -> PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("archived", mutation.archived))
            is SettingsMutation.RunConfirmed, is SettingsMutation.SetConnectorAccess, is SettingsMutation.CompleteConnectorOAuth, is SettingsMutation.SaveConnectorSecret -> null
        }
        if (planned == null) return if (mutation.isKeptOnThisPhone) M4CResult.Success(buildSnapshotImpl()) else loadSnapshot()
        return rpcOrFail(planned.environmentId ?: envId, planned.method, planned.params) { raw ->
            if (planned.method == "update_settings" && envId != null) {
                planned.params.optJSONObject("notifications")?.let { runCatching { settingsStore.mergeNotificationPreferencesJson(envId, it.toString()) } }
            }
            planned.onSuccess?.invoke(raw)
            loadSnapshot()
        }
    }

    private fun handleToggleMutation(envId: String?, id: String, value: Boolean): PlannedHostRpc? = when {
        id == SettingsControlIds.APPEARANCE_SYNC_COMPUTER -> { saveComputerThemeChoiceImpl(value); null }
        id == SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE || id == SettingsControlIds.NOTIFICATIONS_HIDE_LOCK_SCREEN -> {
            preferencesStore.applyPatchJson(JSONObject().put("notificationPrivacy", if (value) RustNotificationPrivacyMode.SAFE_GENERIC.wire else RustNotificationPrivacyMode.FULL_PREVIEW.wire).toString()); null
        }
        id == SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS -> PlannedHostRpc("update_settings", JSONObject().put("promptSuggestions", value)) { recordConfirmedHostToggle(envId, id, value) }
        id == SettingsControlIds.NOTIFICATIONS_BOT_ALERTS -> PlannedHostRpc("update_settings", JSONObject().put("goatBotAlerts", if (value) "needs_you" else "off")) { recordConfirmedHostToggle(envId, id, value) }
        // One setting on two pages. Each page once saved its own key, so a change writes both.
        id == SettingsControlIds.THREAD_SHOW_GOAT_BOT || id == SettingsControlIds.GOAT_BOT_SHOW_THREADS -> {
            localPrefsStore.putToggle(SettingsControlIds.THREAD_SHOW_GOAT_BOT, value)
            localPrefsStore.putToggle(SettingsControlIds.GOAT_BOT_SHOW_THREADS, value)
            null
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX) -> {
            val botId = id.removePrefix(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX).ifBlank { resolvedMainBotId(envId) }
            PlannedHostRpc("update_bot", JSONObject().put("botId", botId).put("excludeSharedMemory", value)) { cachedBotExcludeSharedMemoryByKey[botCacheKey(envId, botId)] = value }
        }
        else -> planBeta16ServerToggle(envId, id, value) ?: run { localPrefsStore.putToggle(id, value); null }
    }

    private fun handleChooseMutation(envId: String?, id: String, index: Int): PlannedHostRpc? = when (id) {
        SettingsControlIds.APPEARANCE_SCHEME -> {
            SettingsColorScheme.entries.getOrNull(index)?.let { scheme ->
                val wire = when (scheme) { SettingsColorScheme.SYSTEM -> RustThemePreference.SYSTEM.wire; SettingsColorScheme.LIGHT -> RustThemePreference.LIGHT.wire; SettingsColorScheme.DARK -> RustThemePreference.DARK.wire }
                preferencesStore.applyPatchJson(JSONObject().put("theme", wire).toString())
            }
            null
        }
        SettingsControlIds.GOAT_BOT_MODEL_PICKER -> envId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty().getOrNull(index)?.let { picked ->
            PlannedHostRpc("update_bot", JSONObject().put("botId", resolvedMainBotId(envId)).put("defaultModelSelection", JSONObject().put("instanceId", picked.providerInstanceId ?: picked.provider.lowercase(Locale.US)).put("model", picked.id)))
        }
        else -> planBeta16ServerChoose(envId, id, index) ?: run { localPrefsStore.putChoice(id, index); null }
    }

    private suspend fun handleActMutation(envId: String?, id: String): PlannedHostRpc? = when {
        id == SettingsControlIds.APPEARANCE_AGENT_RESET -> PlannedHostRpc("update_appearance", JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault")))
        id == SettingsControlIds.ACCOUNT_REFRESH -> { if (envId != null) refreshAccountAndWebSessions(envId); null }
        id == SettingsControlIds.CONNECTOR_REFRESH -> { if (envId != null) refreshConnectorsImpl(envId); null }
        id == SettingsControlIds.CHANNEL_REFRESH || id == SettingsControlIds.ARCHIVED_REFRESH -> null
        id.startsWith(SettingsControlIds.GOAT_BOT_HOME_PREFIX) -> {
            val targetId = id.removePrefix(SettingsControlIds.GOAT_BOT_HOME_PREFIX)
            PlannedHostRpc("pool_primary_set", JSONObject().put("primary", targetId)) { chosenHomeEnvId = targetId }
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX) -> PlannedHostRpc("restore_bot", JSONObject().put("botId", id.removePrefix(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX)))
        id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX) -> {
            val key = id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX)
            buildAddBackupModelCallImpl(envId, key, key.substringAfter(':', key), key.substringBefore(':', "").ifBlank { "codex" })
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX) -> buildRemoveBackupModelCallImpl(envId, id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX))
        id.startsWith(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX) -> {
            val thread = HostScopedThreadId.parse(id.removePrefix(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX), envId.orEmpty())
            PlannedHostRpc("archive_thread", JSONObject().put("threadId", thread.threadId).put("archived", false), thread.environmentId.ifBlank { null })
        }
        else -> null
    }

    private suspend fun applyConfirmed(envId: String?, confirmation: SettingsConfirmation): M4CResult<SettingsSuiteSnapshot> = when (confirmation) {
        is SettingsConfirmation.SignOut -> postAccountHttp(
            envId, "/api/account/logout", JSONObject(),
            { if (it == 403) "A remote caller cannot log out, unbind, or switch the account on this machine. Sign out directly on GOAT Desktop." else "Could not sign out on this machine." },
        ) { cachedAccountState = cachedAccountState?.copy(signedIn = false); loadSnapshot() } // Only this computer. The phone has its own sign-out, which takes the account's computers along.
        is SettingsConfirmation.UnbindMesh -> postAccountHttp(
            envId, "/api/account/unbind", JSONObject().put("confirm", true),
            { if (it == 403) "A remote caller cannot log out, unbind, or switch the account on this machine. Unbind directly on GOAT Desktop." else "Could not unbind mesh from account." },
        ) { cachedAccountState = cachedAccountState?.copy(signedIn = false, meshBound = false, deletedMeshStillBound = false); loadSnapshot() }
        is SettingsConfirmation.RevokeDevice -> {
            val isPeer = runtime.frames.fleetState.allMachines().any { it.nodeId == confirmation.deviceId }
            // As on Web and iOS a computer is revoked as compromised, which also removes the computers it admitted.
            val body = if (isPeer) JSONObject().put("nodeId", confirmation.deviceId).put("compromised", true) else JSONObject().put("phoneId", confirmation.deviceId)
            postAccountHttp(envId, "/api/account/devices/revoke", body, { "Could not revoke device." }) {
                revokedDeviceIds.add(confirmation.deviceId); loadSnapshot()
            }
        }
        is SettingsConfirmation.ClearEnvironmentCache -> clearCachesImpl(confirmation.environmentId)
        SettingsConfirmation.ClearAllCaches -> clearCachesImpl(null)
        is SettingsConfirmation.ForgetMemory -> forgetMemoryV2Impl(confirmation.environmentId, envId, confirmation.memoryId)
        is SettingsConfirmation.AllowBackupModel -> {
            val slug = resolveCanonicalModelSlug(envId, confirmation.provider, confirmation.model)
            val planned = buildAddBackupModelCallImpl(envId, "${confirmation.provider}:$slug", slug, confirmation.provider, confirmation.fromProvider)
            rpcOrFail(envId, planned.method, planned.params) { raw -> planned.onSuccess?.invoke(raw); loadSnapshot() }
        }
        is SettingsConfirmation.ArchiveBot -> rpcOrFail(envId, "archive_bot", JSONObject().put("botId", confirmation.botId)) { loadSnapshot() }
        is SettingsConfirmation.RemoveProject -> {
            val matching = runtime.frames.allProjects().filter { (_, r) -> r.title == confirmation.projectLabel || r.id == confirmation.projectLabel }
            val targets = if (matching.isEmpty()) listOf(envId to confirmation.projectLabel) else matching.map { (e, r) -> e to r.id }
            var failure: M4CResult.Failure? = null
            for ((projEnvId, projId) in targets) {
                val res = performScopedRpc(projEnvId, "delete_project", JSONObject().put("projectId", projId).put("force", true))
                if (res is CoreValueResult.Failure) { failure = res.toM4c(); break }
            }
            failure ?: loadSnapshot()
        }
        is SettingsConfirmation.PromoteHub -> switchActiveHost(confirmation.machineId).toM4cFailureOrNull() ?: loadSnapshot()
        is SettingsConfirmation.ResetBotMemory -> rpcOrFail(envId, "reset_bot_memory", JSONObject().put("botId", confirmation.botId)) { loadSnapshot() }
        is SettingsConfirmation.RemoveCheckout -> rpcOrFail(confirmation.environmentId.ifBlank { envId }, "delete_project", JSONObject().put("projectId", confirmation.checkoutId).put("force", true)) { loadSnapshot() }
        is SettingsConfirmation.DeleteArchivedThread -> deleteArchivedThread(confirmation.environmentId.ifBlank { envId.orEmpty() }, confirmation.threadId)
    }

    internal fun resolveCanonicalModelSlug(envId: String?, provider: String, rawModel: String): String {
        val trimmed = rawModel.trim()
        if (trimmed.isEmpty()) return trimmed
        val unprefixed = trimmed.removePrefix("$provider:").ifBlank { trimmed }
        val models = envId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty()
        val sameProvider = models.filter {
            val inst = it.providerInstanceId ?: it.provider.lowercase(Locale.US)
            inst.equals(provider, ignoreCase = true) || it.provider.equals(provider, ignoreCase = true)
        }
        sameProvider.firstOrNull { it.id == unprefixed || it.id == trimmed }?.let { return it.id }
        sameProvider.firstOrNull { it.label.equals(trimmed, ignoreCase = true) }?.let { return it.id }
        models.firstOrNull { it.id == unprefixed || it.id == trimmed }?.let { return it.id }
        models.firstOrNull { it.label.equals(trimmed, ignoreCase = true) }?.let { return it.id }
        return unprefixed
    }

    internal val diskIoDispatcher: CoroutineDispatcher
        get() = if (ioDispatcher::class.java.name.contains("StandardTestDispatcher")) ioDispatcher else Dispatchers.IO

    override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId() ?: return M4CResult.Failure(M4CServiceError.Offline("Could not reach your paired computer."))
        val body = JSONObject().put("confirm", true).put("confirmPhrase", phrase.trim()).put("disconnectRelay", true).apply {
            email.trim().takeIf { it.isNotEmpty() }?.let { put("confirmEmail", it) }
        }
        val (status, raw) = performHostHttp(envId, "POST", "/api/account/delete", body)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
        val root = runCatching { JSONObject(raw) }.getOrNull()
        val hostLabel = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name.orEmpty()
        val runningCount = runtime.workspaceFlow.value.threads.count { it.isRunning }
        val prior = cachedAccountState ?: buildSnapshotImpl().account
        val steps = LiveSettingsSuiteParsers.parseDeletionSteps(root?.optJSONArray("steps"))
        if (status == 504 || (status == 409 && root?.optString("error") != "no_account_to_delete")) {
            cachedAccountState = prior.copy(deletionInFlight = true, deletionSteps = steps.ifEmpty { prior.deletionSteps })
            return M4CResult.Success(buildSnapshotImpl())
        }
        val pending = root?.optBoolean("deletionPending", false) == true
        val statusObj = root?.optJSONObject("status")
        if (status !in 200..299 && (!pending || statusObj == null)) {
            if (status in setOf(500, 502, 503) && statusObj == null) {
                performHostHttp(envId, "GET", "/api/account/status")?.takeIf { it.first in 200..299 }?.let { probe ->
                    runCatching { JSONObject(probe.second) }.getOrNull()?.let { probeRoot ->
                        val probed = LiveSettingsSuiteParsers.parseAccountStatus(probeRoot, hostLabel, runningCount)
                        if (probed.deletionPending || (!probed.signedIn && !probed.meshBound)) {
                            cachedAccountState = probed.copy(signedIn = false, deleted = !probed.deletionPending, deletionPending = probed.deletionPending, deletionInFlight = false, deletionSteps = steps.ifEmpty { prior.deletionSteps })
                            accountStatusError = null
                            return M4CResult.Success(buildSnapshotImpl())
                        }
                    }
                }
            }
            if (!pending) return M4CResult.Failure(
                if (status == 503 && root?.has("deletionPending") != true) M4CServiceError.Offline(LiveSettingsSuiteParsers.extractHttpError(raw, "Could not reach your paired computer."))
                else M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(raw, "Could not finish deleting your account. Please try again.")),
            )
        }
        val deleted = root?.optBoolean("deleted", false) == true || root?.optBoolean("completed", false) == true
        cachedAccountState = (statusObj?.let { LiveSettingsSuiteParsers.parseAccountStatus(it, hostLabel, runningCount) } ?: prior).copy(
            signedIn = if (deleted || pending) false else statusObj?.optBoolean("authenticated", false) ?: false,
            deleted = deleted, deletionPending = pending, deletionInFlight = false,
            deletionSteps = steps,
            partialWarnings = LiveSettingsSuiteParsers.parseDeletionSteps(root?.optJSONArray("partialWarnings")),
            statusLoaded = true, statusError = null,
        )
        accountStatusError = null
        return M4CResult.Success(buildSnapshotImpl())
    }

    override suspend fun revokeWebSession(sessionId: String) =
        revokeWebSessionsBody(TemporaryWebSessionAlerts.environmentOf(sessionId) ?: targetEnvironmentId(), JSONObject().put("sessionId", sessionId), "Could not revoke web session.") { it == sessionId }

    override suspend fun revokeAllWebSessions() =
        revokeWebSessionsBody(targetEnvironmentId(), JSONObject().put("all", true), "Could not revoke web sessions.") { true }

    private suspend fun revokeWebSessionsBody(envId: String?, body: JSONObject, errorFallback: String, revoked: (String) -> Boolean) =
        postAccountHttp(envId, "/api/account/web-sessions/revoke", body, { errorFallback }) { raw ->
            val isPendingRevoke = runCatching { JSONObject(raw) }.getOrNull()?.optString("status") == "pending_revoke"
            pendingWebSessionRevokeNotice = isPendingRevoke
            cachedWebSessions = cachedWebSessions.filterNot { revoked(it.sessionId) }
            if (!isPendingRevoke) TemporaryWebSessionAlerts.retire(envId, revoked)
            if (isPendingRevoke) M4CResult.Success(buildSnapshotImpl()) else loadSnapshot()
        }

    override suspend fun setChecklistDismissed(dismissed: Boolean): M4CResult<SettingsSuiteSnapshot> { localPrefsStore.putToggle("onboarding.checklistDismissed", dismissed); return loadSnapshot() }
    override suspend fun resetChecklistProgress(): M4CResult<SettingsSuiteSnapshot> { localPrefsStore.putToggle("onboarding.checklistDismissed", false); return loadSnapshot() }
    override suspend fun reconnectMachine(machineId: String) = reconnectHost(machineId).toM4cFailureOrNull() ?: loadSnapshot()
    override val autoRefreshDecisionsOnToggle: Boolean = true
    override suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> {
        lastIncludeClosedDecisions = includeClosed
        return M4CResult.Success(buildSnapshotImpl())
    }
    override suspend fun resetHostAppearance() = rpcOrFail(null, "update_appearance", JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault"))) { loadSnapshot() }
    override suspend fun requestNotificationPermission(): M4CResult<SettingsSuiteSnapshot> { contextProvider()?.let { runCatching { prepareAlertPermission(it, automatic = false) } }; return loadSnapshot() }

    override suspend fun sendTestNotification(): M4CResult<Unit> {
        val ctx = contextProvider() ?: return M4CResult.Failure(M4CServiceError.ValidationFailed(SettingsNotificationsModel.TEST_FAILED_MESSAGE))
        return if (runCatching { (testNotificationPoster ?: ::postSettingsTest)(ctx) }.getOrDefault(false)) M4CResult.Success(Unit)
        else M4CResult.Failure(M4CServiceError.ValidationFailed(SettingsNotificationsModel.TEST_FAILED_MESSAGE))
    }

    override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
        val prefScope = if (scope == SettingsAgentAlertScope.OWNED_AGENTS_ONLY) RustAgentVisibilityScope.OWNED_AGENTS_ONLY else RustAgentVisibilityScope.ALL_WORKSPACE_AGENTS
        return applyHostNotificationsPatchImpl(envId, JSONObject().put("agentScope", scope.wire)) { _, _ ->
            preferencesStore.applyPatchJson(JSONObject().put("agentVisibility", prefScope.wire).toString())
        }
    }

    override suspend fun loadVoiceModels(environmentId: String): M4CResult<SettingsSuiteSnapshot> {
        val httpRes = performHostHttp(environmentId, "GET", "/api/speech/catalog") ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        val okRes = if (httpRes.first in 200..299) httpRes else performHostHttp(environmentId, "GET", "/api/voice/environment/models")?.takeIf { it.first in 200..299 }
        if (okRes != null) { cachedVoiceByEnv[environmentId] = LiveSettingsSuiteParsers.parseVoiceCatalog(environmentId, okRes.second); return loadSnapshot() }
        return M4CResult.Failure(M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(httpRes.second, "Host voice model management is not supported on this host.")))
    }

    override suspend fun downloadVoiceModel(environmentId: String, modelId: String) =
        mutateVoiceModel(environmentId, "/api/speech/models/download", "/api/voice/environment/models/download", JSONObject().put("modelId", modelId)) { it.copy(models = it.models.map { m -> if (m.id == modelId) m.copy(installed = true) else m }) }
    override suspend fun selectVoiceModel(environmentId: String, modelId: String) =
        mutateVoiceModel(environmentId, "/api/speech/models/select", "/api/voice/environment/configure", JSONObject().put("modelId", modelId)) { it.copy(models = it.models.map { m -> m.copy(selected = m.id == modelId) }) }
    override suspend fun removeVoiceModel(environmentId: String, modelId: String) =
        mutateVoiceModel(environmentId, "/api/speech/models/remove", "/api/voice/environment/models/remove", JSONObject().put("modelId", modelId)) { it.copy(models = it.models.map { m -> if (m.id == modelId) m.copy(installed = false, selected = false) else m }) }

    override suspend fun linkVoiceModels(environmentId: String, path: String): M4CResult<SettingsSuiteSnapshot> {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Provide a model file or folder path."))
        val httpRes = performHostHttp(environmentId, "POST", "/api/voice/environment/models/link", JSONObject().put("path", trimmed)) ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        if (httpRes.first !in 200..299) return M4CResult.Failure(M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(httpRes.second, "Voice model linking is not supported on this host.")))
        return loadVoiceModels(environmentId)
    }

    private suspend fun mutateVoiceModel(environmentId: String, primaryPath: String, fallbackPath: String, body: JSONObject, localTransform: (SettingsVoiceEnvironmentState) -> SettingsVoiceEnvironmentState): M4CResult<SettingsSuiteSnapshot> {
        val primary = performHostHttp(environmentId, "POST", primaryPath, body) ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        val effective = if (primary.first in 200..299) primary else if (primary.first in setOf(404, 405, 501)) performHostHttp(environmentId, "POST", fallbackPath, body) ?: primary else primary
        if (effective.first !in 200..299) return M4CResult.Failure(M4CServiceError.ValidationFailed(LiveSettingsSuiteParsers.extractHttpError(effective.second, "Could not update voice model.")))
        cachedVoiceByEnv[environmentId]?.let { cachedVoiceByEnv[environmentId] = localTransform(it) }
        return loadSnapshot()
    }

    override suspend fun deleteArchivedThread(environmentId: String, threadId: String) =
        rpcOrFail(environmentId.ifBlank { null }, "delete_thread", JSONObject().put("threadId", HostScopedThreadId.parse(threadId, environmentId).threadId)) { loadSnapshot() }

    override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String) = removeMemoryWithUndoV2Impl(environmentId, memoryId)
    override suspend fun undoRemoveMemory(environmentId: String, path: String, content: String) = undoRemoveMemoryV2Impl(environmentId, path, content)
    override suspend fun loadMemoryFiles(environmentId: String) = loadMemoryFilesV2Impl(environmentId)
    override suspend fun readMemoryFile(environmentId: String, path: String) = readMemoryFileV2Impl(environmentId, path)
    override suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?) = writeMemoryFileV2Impl(environmentId, path, content, baseRevision)
    override suspend fun saveMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?, allowShrink: Boolean) = saveMemoryFileV2Impl(environmentId, path, content, baseRevision, allowShrink)
    override suspend fun searchMemory(environmentId: String, query: String) = searchMemoryV2Impl(environmentId, query)
    override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter) = loadMemoryHistoryRunsV2Impl(environmentId, filter)
    override suspend fun revertMemoryHistoryRun(environmentId: String, runId: String) = revertMemoryHistoryRunV2Impl(environmentId, runId)
    override suspend fun updateMemoryConfig(environmentId: String, patch: SettingsMemoryV2ConfigPatch) = updateMemoryConfigV2Impl(environmentId, patch)

    internal fun encodeWorktreeCleanupSettingsPayload(patch: WorktreeCleanupPatch): JSONObject = JSONObject().put(
        "worktreeCleanup",
        JSONObject().apply {
            if (patch.hasWorktreeKeepRecent) put("worktreeKeepRecent", patch.worktreeKeepRecent ?: JSONObject.NULL)
            if (patch.hasWorktreeAfterDays) put("worktreeAfterDays", patch.worktreeAfterDays ?: JSONObject.NULL)
            patch.worktreeOnArchive?.let { put("worktreeOnArchive", it) }
            patch.worktreeSnapshotChanges?.let { put("worktreeSnapshotChanges", it) }
            if (patch.hasWorktreeSnapshotDays) put("worktreeSnapshotDays", patch.worktreeSnapshotDays ?: JSONObject.NULL)
            patch.worktreeCleanupPreview?.let { put("worktreeCleanupPreview", it) }
        },
    )

    override suspend fun loadEnvironmentDetail(environmentId: String) = loadEnvironmentDetailImpl(environmentId)
    override suspend fun setEnvironmentAsHub(environmentId: String) = switchActiveHost(environmentId).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    override suspend fun reconnectEnvironment(environmentId: String) = reconnectHost(environmentId).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean) = setEnvironmentEnabledImpl(environmentId, enabled)
    override suspend fun removeEnvironment(environmentId: String): M4CResult<Unit> = removeHost(environmentId).toM4cFailureOrNull() ?: M4CResult.Success(Unit)
    override suspend fun updateWorktreeCleanup(environmentId: String, patch: WorktreeCleanupPatch) = desktopOnlyFailure("Worktree cleanup settings are managed on GOAT Desktop.")
    override suspend fun respondWorktreeCleanupPreview(environmentId: String, previewId: String, response: String) = desktopOnlyFailure("Responding to a worktree cleanup preview is only available on GOAT Desktop.")
    override suspend fun checkEnvironmentUpdate(environmentId: String) = checkEnvironmentUpdateImpl(environmentId)
    override suspend fun updateEnvironmentServer(environmentId: String, targetVersion: String) = desktopOnlyFailure("Applying a GOAT server update is only available on GOAT Desktop.")
    override suspend fun refreshEnvironmentProviders(environmentId: String) = rpcOrFail(environmentId, "refresh_providers", JSONObject().put("refreshModels", true)) { reloadEnvironmentDetailOrNotFound(environmentId) }
    override suspend fun updateEnvironmentProvider(environmentId: String, driver: String, instanceId: String) = desktopOnlyFailure("Updating provider runtimes is only available on GOAT Desktop.")
    override suspend fun updateEnvironmentConnectionDetails(environmentId: String, label: String, displayUrl: String?) =
        updateHostConnection(environmentId, label, displayUrl.orEmpty()).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    override suspend fun probeEnvironmentDirectConnection(environmentId: String): M4CResult<EnvironmentDetailData> {
        runtime.activeTransportPathByEnv.remove(environmentId)
        return reconnectHost(environmentId).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    }
    override suspend fun addEnvironmentDirectAddress(environmentId: String, address: String) =
        addHostDirectAddress(environmentId, address).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    override suspend fun removeEnvironmentDirectAddress(environmentId: String, address: String) =
        removeHostDirectAddress(environmentId, address).toM4cFailureOrNull() ?: reloadEnvironmentDetailOrNotFound(environmentId)
    override suspend fun loadScheduledTaskEditorData() = loadScheduledTaskEditorDataImpl()
    override suspend fun loadScheduledTaskBranches(environmentId: String, projectId: String, query: String) = loadScheduledTaskBranchesImpl(environmentId, projectId, query)
    override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest) = upsertScheduledTaskImpl(environmentId, input)
    override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean) = rpcOrFail(environmentId, "update_scheduled_task", JSONObject().put("scheduledTaskId", taskId).put("enabled", enabled)) { M4CResult.Success(Unit) }
    override suspend fun runScheduledTaskNow(environmentId: String, taskId: String) = rpcOrFail(environmentId, "run_scheduled_task", JSONObject().put("scheduledTaskId", taskId)) { M4CResult.Success(Unit) }
    override suspend fun deleteScheduledTask(environmentId: String, taskId: String) = rpcOrFail(environmentId, "delete_scheduled_task", JSONObject().put("scheduledTaskId", taskId)) { M4CResult.Success(Unit) }
    override suspend fun updateScheduledTask(environmentId: String, id: String, patch: SettingsTaskPatch) = updateScheduledTaskImpl(environmentId, id, patch)
    override suspend fun rotateScheduledTaskWebhookToken(environmentId: String, taskId: String) = desktopOnlyFailure("Rotating a webhook URL token is only available on GOAT Desktop. Rotate the signing secret from mobile instead.")
    override suspend fun rotateScheduledTaskWebhookSecret(environmentId: String, taskId: String) = rotateScheduledTaskWebhookSecretImpl(environmentId, taskId)
    override suspend fun listWebhookDeliveries(environmentId: String, scheduledTaskId: String, deliveryId: String?) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.WEBHOOKS, { settingsStore.buildListWebhookDeliveries(freshCid(), freshCid(), scheduledTaskId, deliveryId) }, LiveSettingsSuiteParsers::parseWebhookDeliveries)
    override suspend fun replayWebhookDelivery(environmentId: String, scheduledTaskId: String, deliveryId: String) = dispatchValidatedSettingsFrame(environmentId, buildFrame = { settingsStore.buildReplayWebhookDelivery(freshCid(), freshCid(), scheduledTaskId, deliveryId) }, parse = { raw -> runCatching { JSONObject(raw) }.getOrNull()?.optNonBlank("webhookDeliveryId", "deliveryId", "status").orEmpty().ifBlank { deliveryId } })
    override suspend fun testWebhookTask(environmentId: String, scheduledTaskId: String, body: String?) = dispatchValidatedSettingsFrame(environmentId, buildFrame = { settingsStore.buildTestWebhookTask(freshCid(), freshCid(), scheduledTaskId, body) }, parse = { raw -> runCatching { JSONObject(raw) }.getOrNull()?.let { r -> r.optNonBlank("webhookDeliveryId", "deliveryId", "status").ifBlank { r.optJSONObject("scheduledTaskRun")?.optNonBlank("runId").orEmpty() } }.orEmpty().ifBlank { scheduledTaskId } })
    override suspend fun listAppEventCatalog(environmentId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.APP_EVENTS, { settingsStore.buildListAppEventCatalog(freshCid(), freshCid()) }, LiveSettingsSuiteParsers::parseAppEventCatalog)
    override suspend fun listAppEventAttempts(environmentId: String, scheduledTaskId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.APP_EVENTS, { settingsStore.buildListAppEventAttempts(freshCid(), freshCid(), scheduledTaskId) }, LiveSettingsSuiteParsers::parseAppEventAttempts)
    override suspend fun testAppEventTask(environmentId: String, scheduledTaskId: String, text: String?) = dispatchValidatedSettingsFrame(environmentId, buildFrame = { settingsStore.buildTestAppEventTask(freshCid(), freshCid(), scheduledTaskId, text) }, parse = { raw -> LiveSettingsSuiteParsers.parseAppEventAttempt(runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()) })
    override suspend fun listComputerUseApps(environmentId: String, threadId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.COMPUTER_USE, { settingsStore.buildListComputerUseApps(freshCid(), freshCid(), threadId, machineRefFor(environmentId)) }, { LiveSettingsSuiteParsers.parseComputerUseApps(threadId, it) })
    override suspend fun computerUsePermissions(environmentId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.COMPUTER_USE, { settingsStore.buildComputerUsePermissions(freshCid(), freshCid(), machineRefFor(environmentId)) }, LiveSettingsSuiteParsers::parseComputerUsePermissions)
    override suspend fun stopComputerUse(environmentId: String, reason: String?) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.COMPUTER_USE, { settingsStore.buildStopComputerUse(freshCid(), freshCid(), reason, machineRefFor(environmentId)) }, { LiveSettingsSuiteParsers.parseComputerUseControlState(it, true) })
    override suspend fun resumeComputerUse(environmentId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.COMPUTER_USE, { settingsStore.buildResumeComputerUse(freshCid(), freshCid(), machineRefFor(environmentId)) }, { LiveSettingsSuiteParsers.parseComputerUseControlState(it, false) })
    override suspend fun revokeComputerUseApp(environmentId: String, threadId: String, app: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.COMPUTER_USE, { settingsStore.buildRevokeComputerUseApp(freshCid(), freshCid(), threadId, app, machineRefFor(environmentId)) }, { LiveSettingsSuiteParsers.parseComputerUseApps(threadId, it) })
    override suspend fun rescanGlobalSkills(environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.SKILLS, { settingsStore.buildRescanGlobalSkills(freshCid(), freshCid(), threadId, machineRefFor(environmentId), cwd, includeBuiltIn) }, LiveSettingsSuiteParsers::parseGlobalSkills)
    override suspend fun writeBotNotes(environmentId: String, botId: String, text: String, expectedRevision: String?) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.BOT_NOTES, { settingsStore.buildWriteBotNotes(freshCid(), freshCid(), botId, text, expectedRevision) }, LiveSettingsSuiteParsers::parseBotNotesWrite)
    override suspend fun readAppearance(environmentId: String) = dispatchValidatedSettingsFrame(environmentId, RustSettingsSection.APPEARANCE, { settingsStore.buildReadAppearance(freshCid(), freshCid()) }, LiveSettingsSuiteParsers::parseAppearanceResult)
    override suspend fun fetchLiveVoiceByokProviders(environmentId: String) = fetchLiveVoiceByokProvidersImpl(environmentId)
    override suspend fun saveLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider, apiKey: String) = saveLiveVoiceByokProviderKeyImpl(environmentId, provider, apiKey)
    override suspend fun removeLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = removeLiveVoiceByokProviderKeyImpl(environmentId, provider)
    override suspend fun updateLiveVoiceByokSettings(environmentId: String, settings: si.goat.mobile.features.settings.pages.LiveVoiceSettings) = updateLiveVoiceByokSettingsImpl(environmentId, settings)
    override suspend fun fetchLiveVoiceByokProviderVoices(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = fetchLiveVoiceByokProviderVoicesImpl(environmentId, provider)
    override suspend fun loadServerControls(environmentId: String) = loadServerControlsImpl(environmentId)
    override suspend fun loadComputerUseReadiness(environmentId: String) = loadComputerUseReadinessImpl(environmentId)
    override suspend fun updateServerControls(environmentId: String, patch: si.goat.mobile.features.settings.pages.ServerControlsPatch) = updateServerControlsImpl(environmentId, patch)
    override suspend fun loadGlobalAndBuiltInSkills(environmentId: String) = loadGlobalAndBuiltInSkillsImpl(environmentId)
    override fun cachedGlobalAndBuiltInSkills(environmentId: String) = cachedSkillsByEnv[environmentId]
    override suspend fun loadHostModelFavorites(environmentId: String?) = loadHostModelFavoritesImpl(environmentId)
    override suspend fun updateHostModelFavorites(environmentId: String, changes: List<HostModelFavoriteChange>) = updateHostModelFavoritesImpl(environmentId, changes)

    companion object {
        private const val CANONICAL_MAIN_BOT_ID = "goat"
        private val NO_SUCH_ROUTE = setOf(404, 405, 501)
        private const val WEB_SESSIONS_FAILED = "Could not load active web sessions."
        internal const val MAX_BOT_INSTRUCTIONS_CHARS = 16_384
        private val HTTP_STATUS_REGEX = Regex("""HTTP (\d{3})""")
        private val MACHINE_ROUTABLE_RPCS = setOf(
            "update_settings", "update_bot", "archive_bot", "restore_bot", "reset_bot_memory", "list_bots", "clear_session",
            "bot_channel", "slack_channel", "archive_thread", "delete_thread", "refresh_providers", "list_refs",
            "list_computer_use_apps", "resume_computer_use", "stop_computer_use", "revoke_computer_use_app", "computer_use_permissions", "rescan_global_skills",
        )
        internal fun defaultVersionLabel(): String = BuildConfig.VERSION_NAME.trim().ifEmpty { "0.0.0" }.let { n -> if (BuildConfig.VERSION_CODE > 0) "$n (${BuildConfig.VERSION_CODE})" else n }
    }
}
