package si.goat.mobile.core

import android.Manifest
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.EnvironmentCapabilities
import si.goat.mobile.features.settingssuite.EnvironmentDetailData
import si.goat.mobile.features.settingssuite.EnvironmentDetailSummary
import si.goat.mobile.features.settingssuite.EnvironmentDirectConnectionState
import si.goat.mobile.features.settingssuite.EnvironmentProviderInfo
import si.goat.mobile.features.settingssuite.MemoryRemovedBackup
import si.goat.mobile.features.settingssuite.MemoryUndoResult
import si.goat.mobile.features.settingssuite.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settingssuite.ScheduledTaskBranchOption
import si.goat.mobile.features.settingssuite.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settingssuite.ScheduledTaskEnvironmentCatalog
import si.goat.mobile.features.settingssuite.ScheduledTaskModelOption
import si.goat.mobile.features.settingssuite.ScheduledTaskModelSelection
import si.goat.mobile.features.settingssuite.ScheduledTaskProjectOption
import si.goat.mobile.features.settingssuite.ScheduledTaskRecord
import si.goat.mobile.features.settingssuite.ScheduledTaskSchedule
import si.goat.mobile.features.settingssuite.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settingssuite.ScheduledTaskWebhookSecretRotation
import si.goat.mobile.features.settingssuite.SettingsAboutState
import si.goat.mobile.features.settingssuite.SettingsAccountPlan
import si.goat.mobile.features.settingssuite.SettingsAccountState
import si.goat.mobile.features.settingssuite.SettingsAgentAlertScope
import si.goat.mobile.features.settingssuite.SettingsAppearancePrefs
import si.goat.mobile.features.settingssuite.SettingsArchivedThread
import si.goat.mobile.features.settingssuite.SettingsBackupModel
import si.goat.mobile.features.settingssuite.SettingsBotMember
import si.goat.mobile.features.settingssuite.SettingsChannel
import si.goat.mobile.features.settingssuite.SettingsChannelPlatform
import si.goat.mobile.features.settingssuite.SettingsChannelStatus
import si.goat.mobile.features.settingssuite.SettingsChecklistPrefs
import si.goat.mobile.features.settingssuite.SettingsColorScheme
import si.goat.mobile.features.settingssuite.SettingsConfirmation
import si.goat.mobile.features.settingssuite.SettingsConnector
import si.goat.mobile.features.settingssuite.SettingsConnectorAccess
import si.goat.mobile.features.settingssuite.SettingsConnectorApproval
import si.goat.mobile.features.settingssuite.SettingsConnectorApprovalKind
import si.goat.mobile.features.settingssuite.SettingsConnectorStatus
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsDecisionItem
import si.goat.mobile.features.settingssuite.SettingsDecisionState
import si.goat.mobile.features.settingssuite.SettingsDefaultPermissions
import si.goat.mobile.features.settingssuite.SettingsDefaultWorkspace
import si.goat.mobile.features.settingssuite.SettingsDeletionStep
import si.goat.mobile.features.settingssuite.SettingsDesktopGrace
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentCache
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsFinishedTurnAlerts
import si.goat.mobile.features.settingssuite.SettingsFollowUpBehavior
import si.goat.mobile.features.settingssuite.SettingsGoatBotPrefs
import si.goat.mobile.features.settingssuite.SettingsHubDevice
import si.goat.mobile.features.settingssuite.SettingsHubInputs
import si.goat.mobile.features.settingssuite.SettingsKeyboardPrefs
import si.goat.mobile.features.settingssuite.SettingsMachine
import si.goat.mobile.features.settingssuite.SettingsMemoryItem
import si.goat.mobile.features.settingssuite.SettingsModelChoice
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsNotificationPermission
import si.goat.mobile.features.settingssuite.SettingsNotificationPrefs
import si.goat.mobile.features.settingssuite.SettingsNotificationsModel
import si.goat.mobile.features.settingssuite.SettingsPairedDevice
import si.goat.mobile.features.settingssuite.SettingsProjectCheckout
import si.goat.mobile.features.settingssuite.SettingsProjectGroup
import si.goat.mobile.features.settingssuite.SettingsProjectGrouping
import si.goat.mobile.features.settingssuite.SettingsProviderAccount
import si.goat.mobile.features.settingssuite.SettingsPullRequestRouting
import si.goat.mobile.features.settingssuite.SettingsResponseStreaming
import si.goat.mobile.features.settingssuite.SettingsReturnKeyBehavior
import si.goat.mobile.features.settingssuite.SettingsScheduledTask
import si.goat.mobile.features.settingssuite.SettingsScope
import si.goat.mobile.features.settingssuite.SettingsServerControls
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsTaskPatch
import si.goat.mobile.features.settingssuite.SettingsThemePalette
import si.goat.mobile.features.settingssuite.SettingsThreadBehaviorPrefs
import si.goat.mobile.features.settingssuite.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settingssuite.SettingsToolCallVisibility
import si.goat.mobile.features.settingssuite.SettingsVoiceEnvironmentState
import si.goat.mobile.features.settingssuite.SettingsVoiceModel
import si.goat.mobile.features.settingssuite.SettingsWebSession
import si.goat.mobile.features.settingssuite.WebhookFilterOp
import si.goat.mobile.features.settingssuite.WebhookFilterValue
import si.goat.mobile.features.settingssuite.WebhookSignatureConfig
import si.goat.mobile.features.settingssuite.WorktreeCleanupPatch
import si.goat.mobile.features.settingssuite.WorktreeCleanupSettings
import si.goat.mobile.features.settingssuite.describeScheduledTaskSchedule
import java.io.File
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Runtime bindings attached by [si.goat.mobile.features.settingssuite.SettingsSuiteViewModelHolder]
 * so [LiveSettingsSuiteService] can access the Android [Context], Pen HTTP tunnel ([LiveViewHostRpc]),
 * cloud account calls ([Wave12GCloudCoreCalls]), and active [SettingsScope] without changing
 * [LiveGoatCoreClient]'s constructor wiring.
 */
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
        }
    }

    fun updateScope(scope: SettingsScope) {
        currentScope = scope
    }
}

/**
 * Live [SettingsSuiteService] backed by canonical GOAT 2 host RPCs (`update_settings`,
 * `client_settings_get`, `client_settings_update`, `update_appearance`, `list_scheduled_tasks`,
 * `create_scheduled_task`, `update_scheduled_task`, `delete_scheduled_task`, `run_scheduled_task`,
 * `rotate_scheduled_task_webhook_token`, `update_bot`, `archive_bot`, `restore_bot`,
 * `reset_bot_memory`, `memory_list_files`, `memory_read_file`, `memory_write_file`,
 * `memory_remove_file`, `memory_forget`, `bot_channel`, `delete_project`, `update_project`,
 * `archive_thread`, `delete_thread`, `fleet_update_check`, `refresh_providers`) and Pen-tunneled
 * host HTTP endpoints (`/api/account/...`, `/api/connectors/...`, `/api/speech/...`).
 */
internal class LiveSettingsSuiteService(
    private val runtime: LiveGoatCoreClientRuntime,
    private val reconnectHost: suspend (String) -> CoreActionResult,
    private val removeHost: suspend (String) -> CoreActionResult,
    private val switchActiveHost: suspend (String) -> CoreActionResult,
    private val accountHttpOverride: (suspend (envId: String, method: String, path: String, body: JSONObject?) -> Pair<Int, String>)? = null,
    private val contextProvider: () -> Context? = { LiveSettingsSuiteRuntimeBindings.appContext },
    private val liveViewHttpProvider: () -> LiveViewHostRpc? = { LiveSettingsSuiteRuntimeBindings.liveViewHttp },
    private val cloudCallsProvider: () -> Wave12GCloudCoreCalls? = { LiveSettingsSuiteRuntimeBindings.cloudCalls },
    private val testNotificationPoster: ((Context) -> Boolean)? = null,
    private val browserUrlLauncher: ((String) -> Boolean)? = null,
    private val scopeProvider: () -> SettingsScope = { LiveSettingsSuiteRuntimeBindings.currentScope },
    private val versionLabelProvider: () -> String = { defaultVersionLabel() },
) : SettingsSuiteService {

    private data class FallbackEntry(
        val id: String,
        val model: String,
        val provider: String,
        val fromProvider: String? = null,
        val consentedAt: String? = null,
    )

    private data class CachedServerMeta(
        val serverVersion: String? = null,
        val platform: String? = null,
        val availableVersion: String? = null,
    )

    private val localPreferencesLock = Any()
    private val localToggles = LinkedHashMap<String, Boolean>()
    private val localChoices = LinkedHashMap<String, Int>()
    private val localSteps = LinkedHashMap<String, Int>()
    private val localTexts = LinkedHashMap<String, String>()
    private val clearedCacheEnvs = ConcurrentHashMap.newKeySet<String>()
    private val machineEnabledOverrides = ConcurrentHashMap<String, Boolean>()

    // Per-environment caches hydrated from host frames / RPCs / Pen HTTP
    private val confirmedHostTogglesByEnv = ConcurrentHashMap<String, ConcurrentHashMap<String, Boolean>>()
    private val lastHostSettingsRawByEnv = ConcurrentHashMap<String, String>()
    private val cachedHostNotificationsByEnv = ConcurrentHashMap<String, JSONObject>()
    private val lastHostNotificationsRawByEnv = ConcurrentHashMap<String, String>()
    private val cachedFallbacksByBot = ConcurrentHashMap<String, List<FallbackEntry>>()
    private val cachedBotFastRoutingByKey = ConcurrentHashMap<String, Boolean>()
    private val cachedBotExcludeSharedMemoryByKey = ConcurrentHashMap<String, Boolean>()
    private val cachedBotSessionThreadByKey = ConcurrentHashMap<String, String>()
    private val hydratedBotEnvs = ConcurrentHashMap.newKeySet<String>()
    private val cachedServerMetaByEnv = ConcurrentHashMap<String, CachedServerMeta>()
    private val cachedVoiceByEnv = ConcurrentHashMap<String, SettingsVoiceEnvironmentState>()
    private val knownDecisionsById = ConcurrentHashMap<String, SettingsDecisionItem>()
    private val cachedConnectorsByEnv = ConcurrentHashMap<String, List<SettingsConnector>>()
    private val cachedConnectorSurfaceHashByEnv = ConcurrentHashMap<String, ConcurrentHashMap<String, String>>()
    private val cachedBotConnectorAccessByEnv = ConcurrentHashMap<String, Map<String, Map<String, SettingsConnectorAccess>>>()
    private val selectedConnectorBotIdByEnv = ConcurrentHashMap<String, String>()
    private val cachedConnectorOAuthUrlById = ConcurrentHashMap<String, String>()
    private val cachedApprovalsByEnv = ConcurrentHashMap<String, List<SettingsConnectorApproval>>()
    private val cachedChannelsByEnv = ConcurrentHashMap<String, List<SettingsChannel>>()
    private val cachedMemoryByEnv = ConcurrentHashMap<String, List<SettingsMemoryItem>>()
    private val revokedDeviceIds = ConcurrentHashMap.newKeySet<String>()

    @Volatile private var cachedAccountState: SettingsAccountState? = null
    @Volatile private var accountStatusError: String? = null
    @Volatile private var cachedWebSessions: List<SettingsWebSession> = emptyList()
    @Volatile private var pendingWebSessionRevokeNotice: Boolean = false
    @Volatile private var lastIncludeClosedDecisions: Boolean = false
    @Volatile private var chosenHomeEnvId: String? = null

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun botCacheKey(envId: String?, botId: String): String = "${envId.orEmpty()}:$botId"

    private fun confirmedHostTogglesFor(envId: String?, hostSettings: JSONObject?): Map<String, Boolean> {
        if (envId.isNullOrBlank()) return emptyMap()
        val rawStr = hostSettings?.toString()
        if (rawStr != null) {
            val prev = lastHostSettingsRawByEnv[envId]
            if (prev != null && prev != rawStr) {
                confirmedHostTogglesByEnv.remove(envId)
            }
            lastHostSettingsRawByEnv[envId] = rawStr
        }
        return confirmedHostTogglesByEnv[envId]?.let { HashMap(it) } ?: emptyMap()
    }

    private fun recordConfirmedHostToggle(envId: String?, controlId: String, value: Boolean) {
        if (envId.isNullOrBlank()) return
        runtime.frames.hostSettingsFor(envId)?.toString()?.let { lastHostSettingsRawByEnv[envId] = it }
        confirmedHostTogglesByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }[controlId] = value
    }

    private fun targetEnvironmentId(explicitEnvId: String? = null): String? {
        if (!explicitEnvId.isNullOrBlank()) return explicitEnvId
        val scopeIds = scopeProvider().selectedEnvironmentIds
        if (!scopeIds.isNullOrEmpty()) {
            val wsHosts = runtime.workspaceFlow.value.hosts
            val connectedScoped = scopeIds.firstOrNull { id ->
                runtime.isConnected(id) || wsHosts.any { it.id == id && it.isOnline }
            }
            if (connectedScoped != null) return connectedScoped
            return scopeIds.first()
        }
        return runtime.activeEnvironmentId
            ?: runtime.workspaceFlow.value.hosts.firstOrNull { it.isOnline || runtime.isConnected(it.id) }?.id
            ?: runtime.workspaceFlow.value.hosts.firstOrNull()?.id
    }

    private suspend fun performScopedRpc(
        targetEnvId: String?,
        method: String,
        params: JSONObject,
    ): CoreValueResult<String> {
        val resolvedTarget = targetEnvironmentId(targetEnvId)
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(resolvedTarget)
        val effectiveParams = if (machineRef != null && method in MACHINE_ROUTABLE_RPCS && !params.has("machine")) {
            JSONObject(params.toString()).put("machine", machineRef)
        } else {
            params
        }
        return runtime.performCanonicalRpc(transportEnv, method, effectiveParams, freshCid())
    }

    private suspend fun performHostHttp(
        envId: String,
        method: String,
        path: String,
        body: JSONObject? = null,
    ): Pair<Int, String>? {
        accountHttpOverride?.let { override ->
            return runCatching { override(envId, method, path, body) }.getOrNull()
        }
        val http = liveViewHttpProvider() ?: return null
        val (transportEnv, _) = runtime.resolveTransportAndMachine(envId)
        val res = if (method.equals("GET", ignoreCase = true)) {
            http.performDeviceHttpGet(transportEnv ?: envId, path)
        } else {
            http.performDeviceHttpPost(transportEnv ?: envId, path, body?.toString() ?: "{}")
        }
        return when (res) {
            is CoreValueResult.Success -> 200 to res.value
            is CoreValueResult.Failure -> {
                val code = HTTP_STATUS_REGEX.find(res.message)?.groupValues?.getOrNull(1)?.toIntOrNull()
                    ?: if (res.isUnavailable) 503 else 500
                code to JSONObject().put("error", res.message).toString()
            }
        }
    }

    private fun resolvedMainBotId(envId: String?): String {
        if (!envId.isNullOrBlank()) {
            runtime.frames.botRoster.machines.value[envId]?.profiles?.values
                ?.firstOrNull { it.entry.isMain }?.entry?.id
                ?.takeIf { it.isNotBlank() }?.let { return it }
            runtime.frames.fleetState.hostStatus(envId)?.poolMain?.botId
                ?.takeIf { it.isNotBlank() }?.let { return it }
        }
        val ws = runtime.workspaceFlow.value
        ws.bots.firstOrNull { it.isMain && (envId == null || it.rosterEnvironmentId == envId) }?.id
            ?.takeIf { it.isNotBlank() }?.let { return it }
        ws.bots.firstOrNull { it.isMain }?.id?.takeIf { it.isNotBlank() }?.let { return it }
        return CANONICAL_MAIN_BOT_ID
    }

    private fun currentHostNotificationsJson(envId: String?): JSONObject {
        val hostRaw = envId?.let { runtime.frames.hostSettingsFor(it)?.optJSONObject("notifications") }
        val hostRawStr = hostRaw?.toString()
        val base = if (envId != null) {
            val prevRaw = lastHostNotificationsRawByEnv[envId]
            if (hostRaw != null && hostRawStr != null && hostRawStr != prevRaw) {
                lastHostNotificationsRawByEnv[envId] = hostRawStr
                val normalized = normalizeNotificationsJson(hostRaw)
                cachedHostNotificationsByEnv[envId] = normalized
                normalized
            } else {
                cachedHostNotificationsByEnv[envId]
                    ?: hostRaw?.let { normalizeNotificationsJson(it) }
                    ?: defaultNotificationsJson()
            }
        } else {
            defaultNotificationsJson()
        }
        return JSONObject(base.toString())
    }

    private fun defaultNotificationsJson(): JSONObject = JSONObject()
        .put("agentScope", SettingsAgentAlertScope.ALL_AGENTS.wire)
        .put(
            "quietHours",
            JSONObject()
                .put("enabled", false)
                .put("start", "22:00")
                .put("end", "08:00"),
        )
        .put("turnCompleteMode", "unfocused")
        .put("phoneOnlyWhenAway", true)
        .put("awayAfterSecs", 60)
        .put("heldEscalationSecs", 30)
        .put("muteExemptNeedsYou", true)

    private fun normalizeNotificationsJson(raw: JSONObject): JSONObject {
        val out = JSONObject(raw.toString())
        val defaults = defaultNotificationsJson()
        val scope = raw.optString("agentScope")
        if (scope == "all_agents" || scope == "owned_agents_only") {
            out.put("agentScope", scope)
        } else if (!out.has("agentScope") || out.isNull("agentScope")) {
            out.put("agentScope", defaults.getString("agentScope"))
        }
        val qh = raw.optJSONObject("quietHours")
        val qhOut = if (qh != null) JSONObject(qh.toString()) else JSONObject()
        qhOut.put("enabled", qh?.optBoolean("enabled", false) ?: false)
        qhOut.put("start", qh?.optString("start").orEmpty().ifBlank { "22:00" })
        qhOut.put("end", qh?.optString("end").orEmpty().ifBlank { "08:00" })
        qh?.optString("timezone")?.takeIf { it.isNotBlank() }?.let { qhOut.put("timezone", it) }
        out.put("quietHours", qhOut)
        val turnMode = raw.optString("turnCompleteMode")
        out.put("turnCompleteMode", turnMode.ifBlank { defaults.getString("turnCompleteMode") })
        out.put("phoneOnlyWhenAway", if (raw.has("phoneOnlyWhenAway")) raw.optBoolean("phoneOnlyWhenAway", true) else true)
        val awaySecs = if (raw.has("awayAfterSecs")) raw.optInt("awayAfterSecs", 60) else 60
        out.put("awayAfterSecs", awaySecs.coerceIn(5, 3600))
        val heldSecs = if (raw.has("heldEscalationSecs")) raw.optInt("heldEscalationSecs", 30) else 30
        out.put("heldEscalationSecs", heldSecs.coerceIn(0, 300))
        out.put("muteExemptNeedsYou", if (raw.has("muteExemptNeedsYou")) raw.optBoolean("muteExemptNeedsYou", true) else true)
        return out
    }

    private fun readOsNotificationPermission(): Pair<SettingsNotificationPermission, Boolean> {
        val ctx = contextProvider() ?: return SettingsNotificationPermission.NOT_ASKED to true
        val prefs = runCatching { PhoneAlertPreferences(ctx) }.getOrNull()
        val localEnabled = prefs?.enabled ?: true
        val manager = runCatching { ctx.getSystemService(NotificationManager::class.java) }.getOrNull()
        val osEnabled = manager?.areNotificationsEnabled() == true
        val permGranted = if (Build.VERSION.SDK_INT >= 33) {
            runCatching {
                ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
            }.getOrDefault(osEnabled)
        } else {
            osEnabled
        }
        val permission = when {
            osEnabled && permGranted -> SettingsNotificationPermission.ENABLED
            Build.VERSION.SDK_INT >= 33 && prefs?.prompted != true -> SettingsNotificationPermission.NOT_ASKED
            else -> SettingsNotificationPermission.DISABLED
        }
        return permission to localEnabled
    }

    private fun syncThreadStreamDiagnostics() {
        val threads = runtime.workspaceFlow.value.threads
        for (thread in threads.take(20)) {
            val env = thread.environmentId.ifBlank { "local" }
            val status = when {
                thread.isRunning -> "running"
                thread.isArchived -> "archived"
                else -> "idle"
            }
            val block = "thread=${thread.id} env=$env state=$status unread=${thread.unreadCount} updatedMs=${thread.updatedEpochMs}"
            SettingsThreadStreamDiagnosticsRegistry.record(thread.id, block)
        }
    }

    private fun syncDecisionsFromWorkspace(): List<SettingsDecisionItem> {
        val ws = runtime.workspaceFlow.value
        val hostLabels = ws.hosts.associate { it.id to it.name }
        val activeIds = HashSet<String>(ws.inboxItems.size)
        for (item in ws.inboxItems) {
            activeIds.add(item.id)
            val meta = runtime.frames.inboxResolutionMeta(item.id)
            val parsedEnv = HostScopedThreadId.parse(item.threadId).environmentId.takeIf { it.isNotBlank() }
            val envId = meta?.environmentId?.takeIf { it.isNotBlank() } ?: parsedEnv
            knownDecisionsById[item.id] = SettingsDecisionItem(
                id = item.id,
                title = item.title,
                state = SettingsDecisionState.OPEN,
                roleLabel = meta?.source?.ifBlank { "decision" } ?: "decision",
                answer = null,
                expiresLabel = null,
                context = item.summary.takeIf { it.isNotBlank() },
                environmentId = envId,
                hostLabel = envId?.let { hostLabels[it] } ?: item.environmentName.takeIf { it.isNotBlank() },
                humanRequired = item.requiresAction,
                answeredBy = null,
            )
        }
        for ((id, existing) in knownDecisionsById.entries.toList()) {
            if (existing.state == SettingsDecisionState.OPEN && id !in activeIds) {
                knownDecisionsById[id] = existing.copy(state = SettingsDecisionState.ANSWERED)
            }
        }
        val all = knownDecisionsById.values.toList()
        return if (lastIncludeClosedDecisions) all else all.filter { it.state == SettingsDecisionState.OPEN }
    }

    private fun buildProjectGroups(): List<SettingsProjectGroup> {
        val ws = runtime.workspaceFlow.value
        val hostsById = ws.hosts.associateBy { it.id }
        val all = runtime.frames.allProjects()
        if (all.isEmpty()) return emptyList()
        val grouped = LinkedHashMap<String, MutableList<Pair<String, LiveProjectRecord>>>()
        for ((envId, rec) in all) {
            val key = rec.title.ifBlank { rec.id }
            grouped.getOrPut(key) { mutableListOf() }.add(envId to rec)
        }
        return grouped.map { (key, members) ->
            val first = members.first().second
            val checkouts = members.map { (envId, rec) ->
                val host = hostsById[envId]
                SettingsProjectCheckout(
                    id = rec.id,
                    environmentId = envId,
                    environmentLabel = host?.name ?: envId,
                    workspaceRoot = rec.workspaceRoot.ifBlank { "~/${rec.title}" },
                    displayUrl = host?.endpointSummary?.ifBlank { null },
                    connected = host?.isOnline == true || runtime.isConnected(envId),
                    canRemove = true,
                )
            }
            SettingsProjectGroup(
                key = first.id,
                label = key,
                archived = members.all { it.second.archived },
                pinned = members.any { it.second.pinned },
                canOrganize = true,
                canRemove = true,
                checkouts = checkouts,
            )
        }
    }

    private fun buildArchivedThreads(): List<SettingsArchivedThread> {
        val ws = runtime.workspaceFlow.value
        val hostLabels = ws.hosts.associate { it.id to it.name }
        val localHubIds = runtime.pairedHostIds()
        val metaMap = runtime.frames.threadsListMetadata.value
        return ws.threads.filter { it.isArchived }.map { thread ->
            val envId = thread.environmentId
            val isRemote = envId.isNotBlank() && localHubIds.isNotEmpty() && envId !in localHubIds &&
                runtime.frames.fleetState.relayHubForMachine(envId) != null
            SettingsArchivedThread(
                id = thread.id,
                title = thread.title.ifBlank { "Untitled thread" },
                machine = hostLabels[envId] ?: thread.environmentName.ifBlank { envId },
                archivedAtMillis = thread.updatedEpochMs,
                environmentId = envId,
                projectTitle = thread.projectName,
                branch = metaMap[thread.id]?.originLabel?.takeIf { it.isNotBlank() },
                canOperate = metaMap[thread.id]?.canOperate ?: true,
                isRemoteMachine = isRemote,
            )
        }
    }

    private fun buildProviders(targetEnvId: String?): List<SettingsProviderAccount> {
        val envIds = buildList {
            targetEnvId?.let(::add)
            runtime.workspaceFlow.value.hosts.forEach { if (it.id !in this) add(it.id) }
        }
        val out = LinkedHashMap<String, SettingsProviderAccount>()
        for (envId in envIds) {
            val models = runtime.frames.usageAndCatalog.availableModels(envId)
            for ((inst, list) in models.groupBy { it.providerInstanceId ?: it.provider.lowercase(Locale.US) }) {
                if (inst in out) continue
                val first = list.first()
                out[inst] = SettingsProviderAccount(
                    id = inst,
                    providerName = first.provider,
                    accountLabel = "${list.size} model(s) ready",
                    signedIn = true,
                )
            }
        }
        return out.values.toList()
    }

    private fun buildDevices(ws: WorkspaceSnapshot): List<SettingsPairedDevice> {
        val out = LinkedHashMap<String, SettingsPairedDevice>()
        for (peer in runtime.frames.fleetState.allMachines()) {
            if (peer.isLocalHub) continue
            out[peer.nodeId] = SettingsPairedDevice(
                id = peer.nodeId,
                name = peer.name,
                platformLabel = "desktop",
                isMeshComputer = true,
                isCurrent = false,
                revoked = peer.nodeId in revokedDeviceIds,
                connected = peer.isOnline,
            )
        }
        for (host in ws.hosts) {
            val phoneId = runtime.frames.phoneIdFor(host.id)
            if (!phoneId.isNullOrBlank() && phoneId !in out) {
                out[phoneId] = SettingsPairedDevice(
                    id = phoneId,
                    name = "This phone",
                    platformLabel = "android",
                    isMeshComputer = false,
                    isCurrent = true,
                    revoked = phoneId in revokedDeviceIds,
                    connected = host.isOnline || runtime.isConnected(host.id),
                )
            }
        }
        return out.values.toList()
    }

    private fun buildCaches(ws: WorkspaceSnapshot): List<SettingsEnvironmentCache> {
        val appCacheBytes = runCatching {
            val dir = contextProvider()?.cacheDir
            if (dir != null && dir.isDirectory) directorySizeBytes(dir) else 0L
        }.getOrDefault(0L)
        val perEnvEstimate = if (ws.hosts.isNotEmpty() && appCacheBytes > 0L) {
            (appCacheBytes / ws.hosts.size).coerceAtLeast(1L)
        } else {
            (ws.cacheSummary.cachedThreadsCount.toLong() * 4096L).coerceAtLeast(if (ws.threads.isNotEmpty()) 4096L else 0L)
        }
        return ws.hosts.map { host ->
            val bytes = if (host.id in clearedCacheEnvs) 0L else perEnvEstimate
            SettingsEnvironmentCache(id = host.id, label = host.name, bytes = bytes)
        }
    }

    private fun directorySizeBytes(dir: File): Long {
        var total = 0L
        val stack = ArrayDeque<File>()
        stack.add(dir)
        while (stack.isNotEmpty()) {
            val current = stack.removeFirst()
            val children = current.listFiles() ?: continue
            for (child in children) {
                if (child.isDirectory) stack.add(child) else total += child.length().coerceAtLeast(0L)
            }
        }
        return total
    }

    private fun buildGoatBotPrefs(
        ws: WorkspaceSnapshot,
        targetEnvId: String?,
        hostSettings: JSONObject?,
        toggles: Map<String, Boolean>,
        hostToggles: Map<String, Boolean>,
    ): SettingsGoatBotPrefs {
        val homeEnvId = chosenHomeEnvId
            ?: targetEnvId
            ?: ws.hosts.firstOrNull { it.isOnline || runtime.isConnected(it.id) }?.id
            ?: ws.hosts.firstOrNull()?.id
        val homeEnv = ws.hosts.firstOrNull { it.id == homeEnvId }
        val mainBotId = resolvedMainBotId(homeEnvId)
        val rosterProfiles = homeEnvId?.let { runtime.frames.botRoster.machines.value[it]?.profiles?.values.orEmpty() }.orEmpty()
        val mainProfile = rosterProfiles.firstOrNull { it.entry.isMain } ?: rosterProfiles.firstOrNull { it.entry.id == mainBotId }
        val mainSummary = ws.bots.firstOrNull { it.id == mainBotId } ?: ws.bots.firstOrNull { it.isMain }
        val parsedModel = parseBotModelSelectionJson(mainProfile?.modelJson)
        val models = homeEnvId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty()
        val modelChoices = models.map { m ->
            SettingsModelChoice(
                id = "${m.providerInstanceId ?: m.provider.lowercase(Locale.US)}:${m.id}",
                label = m.label,
                provider = m.providerInstanceId ?: m.provider.lowercase(Locale.US),
            )
        }
        val activeModelId = parsedModel?.modelId ?: mainSummary?.defaultModelId.orEmpty()
        val activeProvider = parsedModel?.instanceId ?: mainSummary?.defaultProviderInstanceId.orEmpty()
        val activeModelLabel = models.firstOrNull { it.id == activeModelId }?.label ?: activeModelId

        val members = buildList {
            val seen = HashSet<String>()
            for (profile in rosterProfiles) {
                if (profile.entry.isMain || profile.entry.id == mainBotId) continue
                if (!seen.add(profile.entry.id)) continue
                add(
                    SettingsBotMember(
                        id = profile.entry.id,
                        name = profile.entry.name,
                        archived = false,
                        purpose = profile.entry.purpose.orEmpty(),
                        excludeSharedMemory = cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, profile.entry.id)]
                            ?: false,
                        canManage = true,
                    ),
                )
            }
            for (bot in ws.bots) {
                if (bot.isMain || bot.id == mainBotId || !seen.add(bot.id)) continue
                add(
                    SettingsBotMember(
                        id = bot.id,
                        name = bot.name,
                        archived = false,
                        purpose = bot.roleSummary,
                        excludeSharedMemory = cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, bot.id)]
                            ?: false,
                        canManage = true,
                    ),
                )
            }
        }
        val backups = cachedFallbacksByBot[botCacheKey(homeEnvId, mainBotId)].orEmpty().map { fb ->
            SettingsBackupModel(
                id = fb.id,
                model = fb.model,
                provider = fb.provider,
                allowed = true,
            )
        }
        return SettingsGoatBotPrefs(
            homeComputer = homeEnv?.name,
            showGoatBotThreads = toggles[SettingsControlIds.GOAT_BOT_SHOW_THREADS]
                ?: toggles[SettingsControlIds.THREAD_SHOW_GOAT_BOT]
                ?: false,
            keepMemorySeparate = cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, mainBotId)]
                ?: toggles[SettingsControlIds.GOAT_BOT_SEPARATE_MEMORY]
                ?: false,
            autoWorker = hostToggles[SettingsControlIds.GOAT_BOT_AUTO_WORKER]
                ?: hostSettings?.optBoolean("autoWorker", false)
                ?: false,
            model = activeModelLabel,
            askBeforeSwitching = toggles[SettingsControlIds.GOAT_BOT_ASK] ?: true,
            backupModels = backups,
            backupLimit = 3,
            members = members,
            mainBotId = mainBotId,
            mainBotName = mainProfile?.entry?.name ?: mainSummary?.name ?: "GOAT Bot",
            mainBotPurpose = mainProfile?.entry?.purpose ?: mainSummary?.roleSummary.orEmpty(),
            homeEnvironmentId = homeEnvId,
            modelProvider = activeProvider,
            modelChoices = modelChoices,
            sessionRouting = cachedBotFastRoutingByKey[botCacheKey(homeEnvId, mainBotId)] ?: true,
            backupModelsSupported = true,
            canEditProfile = true,
            canManageMembers = true,
            canEditModel = true,
        )
    }

    private fun buildNotificationsPrefs(
        targetEnvId: String?,
        hostSettings: JSONObject?,
    ): SettingsNotificationPrefs {
        val (permission, localAlertsEnabled) = readOsNotificationPermission()
        val notifObj = currentHostNotificationsJson(targetEnvId)
        val hasConnectedHost = targetEnvId != null && (runtime.isConnected(targetEnvId) ||
            runtime.workspaceFlow.value.hosts.any { it.id == targetEnvId && it.isOnline })
        val quietObj = notifObj.optJSONObject("quietHours")
        val agentScope = when (notifObj.optString("agentScope")) {
            SettingsAgentAlertScope.OWNED_AGENTS_ONLY.wire -> SettingsAgentAlertScope.OWNED_AGENTS_ONLY
            SettingsAgentAlertScope.ALL_AGENTS.wire -> SettingsAgentAlertScope.ALL_AGENTS
            else -> if (hasConnectedHost) SettingsAgentAlertScope.ALL_AGENTS else null
        }
        val finished = when (notifObj.optString("turnCompleteMode")) {
            "off" -> SettingsFinishedTurnAlerts.OFF
            "unfocused" -> SettingsFinishedTurnAlerts.WHEN_UNFOCUSED
            "long_only" -> SettingsFinishedTurnAlerts.LONG_RUNS
            "always" -> SettingsFinishedTurnAlerts.ALWAYS
            else -> SettingsFinishedTurnAlerts.WHEN_UNFOCUSED
        }
        val graceSecs = notifObj.optInt("heldEscalationSecs", 30)
        val grace = when {
            graceSecs <= 0 -> SettingsDesktopGrace.IMMEDIATE
            graceSecs <= 15 -> SettingsDesktopGrace.SECONDS_15
            graceSecs <= 30 -> SettingsDesktopGrace.SECONDS_30
            else -> SettingsDesktopGrace.SECONDS_60
        }
        val botAlertsFromHost = hostSettings?.optString("goatBotAlerts").orEmpty()
        val confirmedBotAlerts = confirmedHostTogglesFor(targetEnvId, hostSettings)[SettingsControlIds.NOTIFICATIONS_BOT_ALERTS]
        val botAlertsOn = confirmedBotAlerts ?: if (botAlertsFromHost == "off") false else localAlertsEnabled
        return SettingsNotificationPrefs(
            botAlertsOnDevice = botAlertsOn,
            lockScreenHideContent = synchronized(localPreferencesLock) {
                localToggles[SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE] ?: true
            },
            permission = permission,
            quietHoursEnabled = quietObj?.optBoolean("enabled", false) ?: false,
            quietStart = quietObj?.optString("start").orEmpty().ifBlank { "22:00" },
            quietEnd = quietObj?.optString("end").orEmpty().ifBlank { "08:00" },
            needsYouBypassesQuietHours = notifObj.optBoolean("muteExemptNeedsYou", true),
            onlyWhenAway = notifObj.optBoolean("phoneOnlyWhenAway", true),
            finishedTurns = finished,
            desktopGrace = grace,
            agentScope = if (hasConnectedHost) agentScope else null,
            canWriteNotifications = hasConnectedHost,
        )
    }

    private fun buildSnapshot(tasks: List<SettingsScheduledTask> = emptyList()): SettingsSuiteSnapshot {
        val ws = runtime.workspaceFlow.value
        val targetEnvId = targetEnvironmentId()
        val hostSettings = targetEnvId?.let { runtime.frames.hostSettingsFor(it) }
        val hostToggles = confirmedHostTogglesFor(targetEnvId, hostSettings)
        val (toggles, choices, steps) = synchronized(localPreferencesLock) {
            Triple(HashMap(localToggles), HashMap(localChoices), HashMap(localSteps))
        }
        syncThreadStreamDiagnostics()

        val envs = ws.hosts.map { host ->
            val connected = host.isOnline || runtime.isConnected(host.id)
            val phoneCaps = runtime.frames.phoneCapabilities.value[host.id]
            val memoryReachable = phoneCaps?.supportsHostMemory
                ?: (runtime.frames.hostSupportsCapability(host.id, "host_memory") ||
                    runtime.frames.memoryStatusFor(host.id) != null ||
                    connected)
            val meta = cachedServerMetaByEnv[host.id]
            SettingsEnvironment(
                id = host.id,
                label = host.name,
                kind = SettingsEnvironmentKind.GOAT2,
                displayUrl = host.endpointSummary.ifBlank { null },
                supportsHome = true,
                memoryReachable = memoryReachable,
                connected = connected,
                penTarget = host.id,
                platform = meta?.platform,
                mobileRoutineCrud = true,
                settingsWrite = true,
                canOperateRoutines = true,
                canToggleRoutines = true,
                canRunRoutines = true,
            )
        }
        val machines = ws.hosts.map { host ->
            val connected = host.isOnline || runtime.isConnected(host.id)
            val prChoice = choices[PR_ROUTING_CONTROL_PREFIX + host.id]
            val prRouting = prChoice?.let { SettingsPullRequestRouting.entries.getOrNull(it) }
                ?: SettingsPullRequestRouting.OFF
            SettingsMachine(
                id = host.id,
                label = host.name,
                isHub = host.isActive,
                online = connected,
                displayUrl = host.endpointSummary.ifBlank { null },
                enabled = machineEnabledOverrides[host.id] ?: true,
                connectionState = if (connected) "connected" else "offline",
                pullRequestRouting = prRouting,
            )
        }
        val hubDevices = runtime.frames.fleetState.allMachines().filterNot { it.isLocalHub }.map { peer ->
            SettingsHubDevice(id = peer.nodeId, label = peer.name, connected = peer.isOnline)
        }

        val threadBehavior = SettingsThreadBehaviorPrefs(
            useLastProject = toggles[SettingsControlIds.THREAD_USE_LAST_PROJECT] ?: true,
            showGoatBotThreads = toggles[SettingsControlIds.THREAD_SHOW_GOAT_BOT]
                ?: toggles[SettingsControlIds.GOAT_BOT_SHOW_THREADS]
                ?: false,
            resumeAfterUsageLimits = hostToggles[SettingsControlIds.THREAD_RESUME_LIMITS]
                ?: hostSettings?.optBoolean("autoResumeLimitedThreads", false)
                ?: false,
            snoozeUntilLimitsReset = hostToggles[SettingsControlIds.THREAD_SNOOZE]
                ?: hostSettings?.optBoolean("snoozeLimitedThreads", false)
                ?: false,
            autoSettleMerged = hostToggles[SettingsControlIds.THREAD_AUTO_SETTLE_MERGED]
                ?: hostSettings?.optBoolean("sidebarAutoSettleOnMerge", false)
                ?: false,
            autoSettleInactive = toggles[SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE] ?: false,
            inactiveDays = steps[SettingsControlIds.THREAD_INACTIVE_DAYS] ?: 7,
            workingSection = toggles[SettingsControlIds.THREAD_WORKING_SECTION] ?: true,
            toolCalls = choices[SettingsControlIds.THREAD_TOOL_CALLS]
                ?.let { SettingsToolCallVisibility.entries.getOrNull(it) }
                ?: SettingsToolCallVisibility.SHOW_ALL,
        )
        val keyboard = SettingsKeyboardPrefs(
            returnKey = choices[SettingsControlIds.KEYBOARD_RETURN_KEY]
                ?.let { SettingsReturnKeyBehavior.entries.getOrNull(it) }
                ?: SettingsReturnKeyBehavior.SEND_MESSAGE,
            promptSuggestions = hostToggles[SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS]
                ?: hostSettings?.optBoolean("promptSuggestions", true)
                ?: true,
        )
        val followUp = choices[SettingsControlIds.FOLLOW_UP_BEHAVIOR]
            ?.let { SettingsFollowUpBehavior.entries.getOrNull(it) }
            ?: SettingsFollowUpBehavior.STEER
        val grouping = choices[SettingsControlIds.GROUPING_MODE]
            ?.let { SettingsProjectGrouping.entries.getOrNull(it) }
            ?: SettingsProjectGrouping.REPOSITORY
        val server = SettingsServerControls(
            defaultWorkspace = choices[SettingsControlIds.SERVER_WORKSPACE]
                ?.let { SettingsDefaultWorkspace.entries.getOrNull(it) }
                ?: SettingsDefaultWorkspace.INHERIT,
            defaultPermissions = choices[SettingsControlIds.SERVER_PERMISSIONS]
                ?.let { SettingsDefaultPermissions.entries.getOrNull(it) }
                ?: SettingsDefaultPermissions.FULL_ACCESS,
            automaticallyPull = toggles[SettingsControlIds.SERVER_PULL] ?: false,
            removeAgentCredits = toggles[SettingsControlIds.SERVER_CREDITS] ?: false,
            responseStreaming = choices[SettingsControlIds.SERVER_STREAMING]
                ?.let { SettingsResponseStreaming.entries.getOrNull(it) }
                ?: SettingsResponseStreaming.AFTER_THE_TURN,
            keepAwake = hostToggles[SettingsControlIds.SERVER_AWAKE]
                ?: hostSettings?.optBoolean("keepAwakeWhileAgentsWork", false)
                ?: false,
            automaticServerUpdates = hostToggles[SettingsControlIds.SERVER_UPDATES]
                ?: hostSettings?.optBoolean("automaticServerUpdates", false)
                ?: false,
            shareUsageData = toggles[SettingsControlIds.SERVER_USAGE] ?: false,
        )
        val appearance = SettingsAppearancePrefs(
            colorScheme = choices[SettingsControlIds.APPEARANCE_SCHEME]
                ?.let { SettingsColorScheme.entries.getOrNull(it) }
                ?: SettingsColorScheme.SYSTEM,
            palette = choices[SettingsControlIds.APPEARANCE_PALETTE]
                ?.let { SettingsThemePalette.entries.getOrNull(it) }
                ?: SettingsThemePalette.GOAT,
            useMaterialYou = toggles[SettingsControlIds.APPEARANCE_MATERIAL_YOU] ?: false,
            syncComputerTheme = toggles[SettingsControlIds.APPEARANCE_SYNC_COMPUTER] ?: true,
            textSizePt = steps[SettingsControlIds.APPEARANCE_TEXT_SIZE] ?: 16,
            renderMath = toggles[SettingsControlIds.APPEARANCE_RENDER_MATH] ?: true,
            terminalCustomFont = toggles[SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM] ?: false,
            terminalFontPt = steps[SettingsControlIds.APPEARANCE_TERMINAL_SIZE]?.toDouble() ?: 10.5,
            codeCustomFont = toggles[SettingsControlIds.APPEARANCE_CODE_CUSTOM] ?: false,
            codeFontPt = steps[SettingsControlIds.APPEARANCE_CODE_SIZE] ?: 12,
            codeWordBreak = toggles[SettingsControlIds.APPEARANCE_WORD_BREAK] ?: false,
        )

        val hasHosts = ws.hosts.isNotEmpty()
        val targetConnected = targetEnvId != null && (runtime.isConnected(targetEnvId) ||
            ws.hosts.any { it.id == targetEnvId && it.isOnline })
        val account = cachedAccountState ?: SettingsAccountState(
            signedIn = false,
            displayName = ws.activeEnvironmentName ?: "GOAT",
            email = "",
            accountId = "",
            providerLabel = "Google",
            plan = SettingsAccountPlan.FREE,
            meshBound = false,
            machineName = ws.activeEnvironmentName.orEmpty(),
            deletionPending = false,
            activeRunsCount = ws.threads.count { it.isRunning },
            statusLoaded = !hasHosts,
            statusLoading = hasHosts && accountStatusError == null && targetConnected,
            statusError = if (hasHosts) {
                accountStatusError ?: if (!targetConnected) "Could not reach your paired computer." else null
            } else null,
        )

        val allMemory = cachedMemoryByEnv.values.flatten()
        val allChannels = targetEnvId?.let { cachedChannelsByEnv[it] } ?: cachedChannelsByEnv.values.flatten()
        val allConnectors = targetEnvId?.let { cachedConnectorsByEnv[it] } ?: cachedConnectorsByEnv.values.flatten()
        val allApprovals = targetEnvId?.let { cachedApprovalsByEnv[it] } ?: cachedApprovalsByEnv.values.flatten()
        val pairedCount = runtime.pairedHostIds().size.coerceAtLeast(ws.hosts.size)
        val fleetCount = maxOf(pairedCount, runtime.frames.fleetState.allMachines().size, ws.hosts.size)

        return SettingsSuiteSnapshot(
            environments = envs,
            hasCloudConfig = account.signedIn || account.meshBound,
            projectGroups = buildProjectGroups(),
            hubInputs = SettingsHubInputs(pairedCount = pairedCount, fleetCount = fleetCount),
            account = account,
            devices = buildDevices(ws),
            machines = machines,
            hubDevices = hubDevices,
            appearance = appearance,
            keyboard = keyboard,
            notifications = buildNotificationsPrefs(targetEnvId, hostSettings),
            decisions = syncDecisionsFromWorkspace(),
            grouping = grouping,
            threadBehavior = threadBehavior,
            followUp = followUp,
            archived = buildArchivedThreads(),
            memory = allMemory,
            goatBot = buildGoatBotPrefs(ws, targetEnvId, hostSettings, toggles, hostToggles),
            channels = allChannels,
            connectors = allConnectors,
            connectorApprovals = allApprovals,
            scheduledTasks = tasks,
            providers = buildProviders(targetEnvId),
            server = server,
            caches = buildCaches(ws),
            about = SettingsAboutState(versionLabel = versionLabelProvider()),
            webSessions = cachedWebSessions,
            webSessionsPendingRevokeNotice = pendingWebSessionRevokeNotice,
            checklist = SettingsChecklistPrefs(
                dismissed = toggles["onboarding.checklistDismissed"] ?: false,
            ),
            voiceModelsByEnvironment = HashMap(cachedVoiceByEnv),
        )
    }

    private fun CoreValueResult.Failure.toM4c(): M4CResult.Failure =
        M4CResult.Failure(if (isUnavailable) M4CServiceError.Offline(message) else M4CServiceError.ValidationFailed(message))

    private fun CoreActionResult.toM4cFailureOrNull(): M4CResult.Failure? = when (this) {
        CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
        is CoreActionResult.Unavailable -> M4CResult.Failure(M4CServiceError.Offline(reason))
        is CoreActionResult.Rejected -> M4CResult.Failure(M4CServiceError.ValidationFailed(message))
    }

    override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
        val tasks = mutableListOf<SettingsScheduledTask>()
        if (envId != null && runtime.isConnected(envId)) {
            // 1. Scheduled tasks (parsing scheduledTaskId + real schedule)
            val taskRes = performScopedRpc(envId, "list_scheduled_tasks", JSONObject())
            if (taskRes is CoreValueResult.Success) {
                val root = runCatching { JSONObject(taskRes.value) }.getOrNull()
                val arr = root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val t = arr.optJSONObject(i) ?: continue
                        if (isAppEventSchedule(t)) continue
                        val parsed = parseScheduledTaskRecord(envId, t)
                        val label = t.optString("scheduleLabel").ifBlank {
                            describeScheduledTaskSchedule(parsed.schedule)
                        }
                        tasks.add(
                            SettingsScheduledTask(
                                id = parsed.id,
                                title = parsed.title.ifBlank { parsed.prompt.take(40) },
                                scheduleLabel = label,
                                enabled = parsed.enabled,
                            ),
                        )
                    }
                }
            }
            // 2. Memory files
            val memRes = performScopedRpc(envId, "memory_list_files", JSONObject())
            if (memRes is CoreValueResult.Success) {
                val root = runCatching { JSONObject(memRes.value) }.getOrNull()
                val arr = root?.optJSONArray("memoryFiles") ?: root?.optJSONArray("files")
                if (arr != null) {
                    val items = buildList(arr.length()) {
                        for (i in 0 until arr.length()) {
                            val f = arr.optJSONObject(i) ?: continue
                            val path = f.optString("path").ifBlank { continue }
                            val title = f.optString("title").ifBlank { path }
                            val kind = f.optString("kind").ifBlank { "machine" }
                            val imported = f.optString("provenance").contains("import", ignoreCase = true)
                            add(
                                SettingsMemoryItem(
                                    id = path,
                                    text = title,
                                    scope = kind,
                                    environmentId = envId,
                                    path = path,
                                    imported = imported,
                                    deviceId = envId,
                                ),
                            )
                        }
                    }
                    cachedMemoryByEnv[envId] = items
                }
            }
            // 3. Channels
            val chanRes = performScopedRpc(
                envId,
                "bot_channel",
                JSONObject().put("request", JSONObject().put("op", "list_connections")),
            )
            if (chanRes is CoreValueResult.Success) {
                parseChannelsResponse(chanRes.value)?.let { cachedChannelsByEnv[envId] = it }
            }
            // 4. Bot roster details (approvedFallbacks, fastRouting, excludeSharedMemory, sessionThreadId)
            hydrateBotsFromHost(envId)
            // 5. Pen HTTP: Account status, Web sessions, Connectors
            refreshAccountAndWebSessions(envId)
            refreshConnectors(envId)
        }
        return M4CResult.Success(buildSnapshot(tasks))
    }

    private suspend fun hydrateBotsFromHost(envId: String) {
        // phone_policy.rs:177 marks local ListBots (machine: None) as LocalUiOnly; phone.rs:844
        // admits ONLY remote Pool Hub ListBots { machine: Some(_) }. Never dispatch local list_bots.
        val (_, machineRef) = runtime.resolveTransportAndMachine(envId)
        if (machineRef == null) {
            runtime.frames.botRoster.machines.value[envId]?.profiles?.values?.forEach { profile ->
                profile.session.takeIf { it.isNotBlank() }?.let { sid ->
                    cachedBotSessionThreadByKey[botCacheKey(envId, profile.entry.id)] = sid
                }
            }
            hydratedBotEnvs.add(envId)
            return
        }
        val botsRes = performScopedRpc(envId, "list_bots", JSONObject())
        if (botsRes is CoreValueResult.Success) {
            val root = runCatching { JSONObject(botsRes.value) }.getOrNull()
            val arr = root?.optJSONArray("bots")
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val botObj = arr.optJSONObject(i) ?: continue
                    ingestBotObject(envId, botObj)
                }
                hydratedBotEnvs.add(envId)
            }
        }
    }

    private fun ingestBotObject(envId: String?, botObj: JSONObject) {
        val botId = botObj.optString("botId").ifBlank { botObj.optString("id") }.ifBlank { return }
        val key = botCacheKey(envId, botId)
        if (botObj.has("approvedFallbacks")) {
            cachedFallbacksByBot[key] = parseBotFallbackEntries(botObj.optJSONArray("approvedFallbacks"))
        }
        botObj.optJSONObject("fastRouting")?.let { fr ->
            cachedBotFastRoutingByKey[key] = !fr.optBoolean("enabled", false)
        }
        if (botObj.has("excludeSharedMemory")) {
            cachedBotExcludeSharedMemoryByKey[key] = botObj.optBoolean("excludeSharedMemory", false)
        }
        botObj.optString("sessionThreadId").takeIf { it.isNotBlank() }?.let {
            cachedBotSessionThreadByKey[key] = it
        }
    }

    private fun parseBotFallbackEntries(arr: JSONArray?): List<FallbackEntry> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val sel = obj.optJSONObject("selection") ?: continue
                val provider = sel.optString("instanceId").ifBlank { continue }
                val model = sel.optString("model").ifBlank { continue }
                val consent = obj.optJSONObject("consent")
                add(
                    FallbackEntry(
                        id = "$provider:$model",
                        model = model,
                        provider = provider,
                        fromProvider = consent?.optString("fromProvider")?.ifBlank { null },
                        consentedAt = consent?.optString("consentedAt")?.ifBlank { null },
                    ),
                )
            }
        }
    }

    private suspend fun refreshAccountAndWebSessions(envId: String) {
        val statusPair = performHostHttp(envId, "GET", "/api/account/status")
        if (statusPair != null && statusPair.first in 200..299) {
            runCatching { JSONObject(statusPair.second) }.getOrNull()?.let { root ->
                cachedAccountState = parseAccountStatus(root, envId)
                accountStatusError = null
            }
        } else {
            val endpointUnsupported = statusPair == null || statusPair.first in setOf(404, 405, 501)
            val cloudSnap = (cloudCallsProvider()?.refreshCloudAccount() as? CoreValueResult.Success)?.value
            if (cloudSnap != null && (cloudSnap.account != null || endpointUnsupported)) {
                val acc = cloudSnap.account
                val hostLabel = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name.orEmpty()
                cachedAccountState = SettingsAccountState(
                    signedIn = acc != null,
                    displayName = acc?.email?.takeIf { it.isNotBlank() } ?: "GOAT",
                    email = acc?.email.orEmpty(),
                    accountId = acc?.accountId.orEmpty(),
                    providerLabel = "Google",
                    plan = SettingsAccountPlan.FREE,
                    meshBound = acc != null && acc.machines.isNotEmpty(),
                    machineName = hostLabel,
                    deletionPending = false,
                    activeRunsCount = runtime.workspaceFlow.value.threads.count { it.isRunning },
                    statusLoaded = true,
                )
                accountStatusError = null
            } else {
                accountStatusError = statusPair?.let {
                    extractHttpError(it.second, "Could not load account status.")
                } ?: "Could not load account status."
            }
        }

        val sessionsPair = performHostHttp(envId, "GET", "/api/account/web-sessions")
        if (sessionsPair != null && sessionsPair.first in 200..299) {
            runCatching { JSONObject(sessionsPair.second) }.getOrNull()?.let { root ->
                cachedWebSessions = parseWebSessions(root)
                val pendingAll = root.optBoolean("pendingRevokeAll", false)
                val pendingIds = root.optJSONArray("pendingRevocations")
                pendingWebSessionRevokeNotice = pendingAll || (pendingIds != null && pendingIds.length() > 0)
            }
        }
    }

    private suspend fun refreshConnectors(envId: String) {
        val snapPair = performHostHttp(envId, "GET", "/api/connectors/snapshot")
        if (snapPair != null && snapPair.first in 200..299) {
            runCatching { JSONObject(snapPair.second) }.getOrNull()?.let { root ->
                val allBotAccess = fetchAllBotConnectorAccess(envId)
                if (allBotAccess.isNotEmpty()) {
                    cachedBotConnectorAccessByEnv[envId] = allBotAccess
                }
                val activeBotId = selectedConnectorBotIdByEnv[envId] ?: resolvedMainBotId(envId)
                val botAccessMap = cachedBotConnectorAccessByEnv[envId]?.get(activeBotId)
                    ?: cachedBotConnectorAccessByEnv[envId]?.get(resolvedMainBotId(envId))
                    ?: emptyMap()
                val (connectors, approvals, surfaceHashes) = parseConnectorsSnapshot(root, botAccessMap)
                cachedConnectorsByEnv[envId] = connectors
                cachedApprovalsByEnv[envId] = approvals
                val hashMap = cachedConnectorSurfaceHashByEnv.computeIfAbsent(envId) { ConcurrentHashMap() }
                hashMap.clear()
                hashMap.putAll(surfaceHashes)
                return
            }
        }
        val mcpObj = runtime.frames.hostSettingsFor(envId)?.optJSONObject("mcpServers")
        if (mcpObj != null) {
            val list = buildList {
                val keys = mcpObj.keys()
                while (keys.hasNext()) {
                    val name = keys.next()
                    val entry = mcpObj.optJSONObject(name) ?: continue
                    val enabled = entry.optBoolean("enabled", true)
                    val access = parseConnectorAccess(entry.optString("access"), enabled)
                    add(
                        SettingsConnector(
                            id = name,
                            name = entry.optString("displayName").ifBlank { name },
                            status = if (enabled) SettingsConnectorStatus.CONNECTED else SettingsConnectorStatus.DISABLED,
                            access = access,
                            enabled = enabled,
                        ),
                    )
                }
            }
            if (list.isNotEmpty()) cachedConnectorsByEnv[envId] = list
        }
    }

    private suspend fun fetchAllBotConnectorAccess(envId: String): Map<String, Map<String, SettingsConnectorAccess>> {
        val botsPair = performHostHttp(envId, "GET", "/api/connectors/bots") ?: return emptyMap()
        if (botsPair.first !in 200..299) return emptyMap()
        val root = runCatching { JSONObject(botsPair.second) }.getOrNull() ?: return emptyMap()
        val arr = root.optJSONArray("bots") ?: return emptyMap()
        val perBot = LinkedHashMap<String, Map<String, SettingsConnectorAccess>>()
        for (i in 0 until arr.length()) {
            val b = arr.optJSONObject(i) ?: continue
            val id = b.optString("botId").ifBlank { continue }
            val bindings = b.optJSONObject("connectors") ?: continue
            val grants = bindings.optJSONObject("connectors") ?: continue
            val map = LinkedHashMap<String, SettingsConnectorAccess>()
            val keys = grants.keys()
            while (keys.hasNext()) {
                val connId = keys.next()
                val grant = grants.optJSONObject(connId) ?: continue
                val rawAccess = grant.optString("access")
                if (rawAccess.isNotBlank()) {
                    map[connId] = parseConnectorAccess(rawAccess, enabled = rawAccess != "off")
                }
            }
            perBot[id] = map
        }
        return perBot
    }

    private data class PlannedHostRpc(
        val method: String,
        val params: JSONObject,
        val onSuccess: ((String) -> Unit)? = null,
    )

    private fun desktopOnlyFailure(message: String): M4CResult.Failure =
        M4CResult.Failure(M4CServiceError.ValidationFailed(message))

    internal fun lastConnectorOAuthUrl(connectorId: String): String? =
        cachedConnectorOAuthUrlById[connectorId]

    override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
        when (mutation) {
            is SettingsMutation.RunConfirmed -> return applyConfirmed(envId, mutation.confirmation)
            is SettingsMutation.SetConnectorAccess -> return applyConnectorAccess(envId, mutation.connectorId, mutation.access, mutation.botId)
            is SettingsMutation.CompleteConnectorOAuth -> return applyConnectorOAuthComplete(envId, mutation.state, mutation.code)
            is SettingsMutation.SaveConnectorSecret -> return applyConnectorVaultSecret(envId, mutation.connectorId, mutation.slotName, mutation.value)
            is SettingsMutation.Toggle -> {
                desktopOnlyToggleMessage(mutation.id)?.let { return desktopOnlyFailure(it) }
            }
            is SettingsMutation.Choose -> {
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_ACCESS_PREFIX)) {
                    val connectorId = mutation.id.removePrefix(SettingsControlIds.CONNECTOR_ACCESS_PREFIX)
                    val access = SettingsConnectorAccess.entries.getOrNull(mutation.index) ?: return loadSnapshot()
                    return applyConnectorAccess(envId, connectorId, access, null)
                }
            }
            is SettingsMutation.Act -> {
                if (mutation.id.startsWith("connector.approve.") || mutation.id.startsWith("connector.deny.")) {
                    val approve = mutation.id.startsWith("connector.approve.")
                    val approvalId = mutation.id.removePrefix(if (approve) "connector.approve." else "connector.deny.")
                    return applyConnectorApproval(envId, approvalId, approve)
                }
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX)) {
                    val connectorId = mutation.id.removePrefix(SettingsControlIds.CONNECTOR_TOGGLE_PREFIX)
                    return applyConnectorToggle(envId, connectorId)
                }
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX)) {
                    val connectorId = mutation.id.removePrefix(SettingsControlIds.CONNECTOR_RECONSENT_PREFIX)
                    return applyConnectorReconsentOrOAuth(envId, connectorId)
                }
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX)) {
                    val connectorId = mutation.id.removePrefix(SettingsControlIds.CONNECTOR_OAUTH_LOGIN_PREFIX)
                    return applyConnectorOAuthLogin(envId, connectorId)
                }
                if (mutation.id.startsWith(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX)) {
                    val botId = mutation.id.removePrefix(SettingsControlIds.CONNECTOR_BOT_SELECT_PREFIX)
                    if (envId != null && botId.isNotBlank()) {
                        selectedConnectorBotIdByEnv[envId] = botId
                        val accessMap = cachedBotConnectorAccessByEnv[envId]?.get(botId).orEmpty()
                        cachedConnectorsByEnv[envId] = cachedConnectorsByEnv[envId].orEmpty().map { c ->
                            accessMap[c.id]?.let { a -> c.copy(access = a) } ?: c
                        }
                    }
                    return M4CResult.Success(buildSnapshot())
                }
                if (mutation.id.startsWith(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX)) {
                    val botId = mutation.id.removePrefix(SettingsControlIds.GOAT_BOT_RESET_SESSION_PREFIX)
                        .ifBlank { resolvedMainBotId(envId) }
                    return applyResetBotSession(envId, botId)
                }
            }
            else -> Unit
        }
        val planned: PlannedHostRpc? = when (mutation) {
            is SettingsMutation.Toggle -> handleToggleMutation(envId, mutation.id, mutation.value)
            is SettingsMutation.Choose -> handleChooseMutation(envId, mutation.id, mutation.index)
            is SettingsMutation.Step -> {
                synchronized(localPreferencesLock) { localSteps[mutation.id] = mutation.value }
                null
            }
            is SettingsMutation.SubmitText -> {
                synchronized(localPreferencesLock) { localTexts[mutation.id] = mutation.text }
                null
            }
            is SettingsMutation.Act -> handleActMutation(envId, mutation.id)
            is SettingsMutation.UpdateBotProfile -> {
                val botId = resolvedMainBotId(envId)
                PlannedHostRpc(
                    method = "update_bot",
                    params = JSONObject()
                        .put("botId", botId)
                        .put("name", mutation.name)
                        .put("purpose", mutation.purpose),
                )
            }
            is SettingsMutation.SelectBotModel -> {
                val botId = resolvedMainBotId(envId)
                PlannedHostRpc(
                    method = "update_bot",
                    params = JSONObject()
                        .put("botId", botId)
                        .put("defaultModelSelection", JSONObject().put("instanceId", mutation.provider).put("model", mutation.model)),
                )
            }
            is SettingsMutation.AddBackupModel -> buildAddBackupModelCall(envId, mutation.id, mutation.model, mutation.provider)
            is SettingsMutation.RemoveBackupModel -> buildRemoveBackupModelCall(envId, mutation.id)
            is SettingsMutation.RenameProject ->
                PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("title", mutation.name))
            is SettingsMutation.SetProjectPinned ->
                PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("pinned", mutation.pinned))
            is SettingsMutation.SetProjectArchived ->
                PlannedHostRpc("update_project", JSONObject().put("projectId", mutation.projectKey).put("archived", mutation.archived))
            is SettingsMutation.RunConfirmed,
            is SettingsMutation.SetConnectorAccess,
            is SettingsMutation.CompleteConnectorOAuth,
            is SettingsMutation.SaveConnectorSecret,
            -> null
        }
        if (planned == null) return loadSnapshot()
        return when (val res = performScopedRpc(envId, planned.method, planned.params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                if (planned.method == "update_settings" && envId != null) {
                    planned.params.optJSONObject("notifications")?.let {
                        cachedHostNotificationsByEnv[envId] = normalizeNotificationsJson(it)
                    }
                }
                planned.onSuccess?.invoke(res.value)
                loadSnapshot()
            }
        }
    }

    private fun desktopOnlyToggleMessage(id: String): String? = when (id) {
        SettingsControlIds.THREAD_RESUME_LIMITS ->
            "Auto-resuming threads after usage limits is managed on GOAT Desktop."
        SettingsControlIds.THREAD_SNOOZE ->
            "Snoozing limited threads is managed on GOAT Desktop."
        SettingsControlIds.THREAD_AUTO_SETTLE_MERGED ->
            "Auto-settling merged threads is managed on GOAT Desktop."
        SettingsControlIds.SERVER_AWAKE ->
            "Keep awake while agents work is managed on GOAT Desktop."
        SettingsControlIds.SERVER_UPDATES ->
            "Automatic server updates are managed on GOAT Desktop."
        SettingsControlIds.GOAT_BOT_AUTO_WORKER ->
            "Auto-worker settings are managed on GOAT Desktop."
        else -> null
    }

    private fun handleToggleMutation(envId: String?, id: String, value: Boolean): PlannedHostRpc? = when {
        id == SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS ->
            PlannedHostRpc("update_settings", JSONObject().put("promptSuggestions", value)) {
                recordConfirmedHostToggle(envId, id, value)
            }
        id == SettingsControlIds.NOTIFICATIONS_BOT_ALERTS ->
            PlannedHostRpc("update_settings", JSONObject().put("goatBotAlerts", if (value) "needs_you" else "off")) {
                recordConfirmedHostToggle(envId, id, value)
            }
        id == SettingsControlIds.NOTIFICATIONS_QUIET -> {
            val merged = currentHostNotificationsJson(envId)
            val qh = merged.optJSONObject("quietHours") ?: JSONObject().put("start", "22:00").put("end", "08:00")
            qh.put("enabled", value)
            merged.put("quietHours", qh)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        id == SettingsControlIds.NOTIFICATIONS_NEEDS_YOU -> {
            val merged = currentHostNotificationsJson(envId).put("muteExemptNeedsYou", value)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        id == SettingsControlIds.NOTIFICATIONS_ONLY_AWAY -> {
            val merged = currentHostNotificationsJson(envId).put("phoneOnlyWhenAway", value)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        id == SettingsControlIds.GOAT_BOT_SESSION_ROUTING -> {
            val botId = resolvedMainBotId(envId)
            PlannedHostRpc(
                method = "update_bot",
                params = JSONObject()
                    .put("botId", botId)
                    .put("fastRouting", JSONObject().put("enabled", !value)),
            ) {
                cachedBotFastRoutingByKey[botCacheKey(envId, botId)] = value
            }
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX) -> {
            val botId = id.removePrefix(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX).ifBlank { resolvedMainBotId(envId) }
            PlannedHostRpc(
                method = "update_bot",
                params = JSONObject().put("botId", botId).put("excludeSharedMemory", value),
            ) {
                cachedBotExcludeSharedMemoryByKey[botCacheKey(envId, botId)] = value
            }
        }
        else -> {
            synchronized(localPreferencesLock) { localToggles[id] = value }
            null
        }
    }

    private fun handleChooseMutation(envId: String?, id: String, index: Int): PlannedHostRpc? = when (id) {
        SettingsControlIds.NOTIFICATIONS_QUIET_PRESET -> {
            val preset = SettingsNotificationsModel.QUIET_WINDOW_PRESETS.getOrNull(index) ?: return null
            val merged = currentHostNotificationsJson(envId)
            val qh = merged.optJSONObject("quietHours") ?: JSONObject().put("enabled", true)
            qh.put("start", preset.start).put("end", preset.end)
            merged.put("quietHours", qh)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        SettingsControlIds.NOTIFICATIONS_FINISHED -> {
            val mode = SettingsFinishedTurnAlerts.entries.getOrNull(index) ?: return null
            val wire = when (mode) {
                SettingsFinishedTurnAlerts.OFF -> "off"
                SettingsFinishedTurnAlerts.WHEN_UNFOCUSED -> "unfocused"
                SettingsFinishedTurnAlerts.LONG_RUNS -> "long_only"
                SettingsFinishedTurnAlerts.ALWAYS -> "always"
            }
            val merged = currentHostNotificationsJson(envId).put("turnCompleteMode", wire)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        SettingsControlIds.NOTIFICATIONS_GRACE -> {
            val grace = SettingsDesktopGrace.entries.getOrNull(index) ?: return null
            val secs = when (grace) {
                SettingsDesktopGrace.IMMEDIATE -> 0
                SettingsDesktopGrace.SECONDS_15 -> 15
                SettingsDesktopGrace.SECONDS_30 -> 30
                SettingsDesktopGrace.SECONDS_60 -> 60
            }
            val merged = currentHostNotificationsJson(envId).put("heldEscalationSecs", secs)
            PlannedHostRpc("update_settings", JSONObject().put("notifications", merged))
        }
        SettingsControlIds.GOAT_BOT_MODEL_PICKER -> {
            val models = envId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty()
            val picked = models.getOrNull(index) ?: return null
            val botId = resolvedMainBotId(envId)
            PlannedHostRpc(
                method = "update_bot",
                params = JSONObject()
                    .put("botId", botId)
                    .put(
                        "defaultModelSelection",
                        JSONObject()
                            .put("instanceId", picked.providerInstanceId ?: picked.provider.lowercase(Locale.US))
                            .put("model", picked.id),
                    ),
            )
        }
        else -> {
            synchronized(localPreferencesLock) { localChoices[id] = index }
            null
        }
    }

    private suspend fun handleActMutation(envId: String?, id: String): PlannedHostRpc? = when {
        id == SettingsControlIds.APPEARANCE_AGENT_RESET ->
            PlannedHostRpc("update_appearance", JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault")))
        id == SettingsControlIds.ACCOUNT_REFRESH -> {
            if (envId != null) refreshAccountAndWebSessions(envId)
            null
        }
        id == SettingsControlIds.CONNECTOR_REFRESH -> {
            if (envId != null) refreshConnectors(envId)
            null
        }
        id == SettingsControlIds.CHANNEL_REFRESH || id == SettingsControlIds.ARCHIVED_REFRESH -> null
        id.startsWith(SettingsControlIds.GOAT_BOT_HOME_PREFIX) -> {
            val targetId = id.removePrefix(SettingsControlIds.GOAT_BOT_HOME_PREFIX)
            PlannedHostRpc("pool_primary_set", JSONObject().put("primary", targetId)) {
                chosenHomeEnvId = targetId
            }
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX) -> {
            val botId = id.removePrefix(SettingsControlIds.GOAT_BOT_RESTORE_BOT_PREFIX)
            PlannedHostRpc("restore_bot", JSONObject().put("botId", botId))
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX) -> {
            val key = id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_ADD_PREFIX)
            val provider = key.substringBefore(':', "")
            val model = key.substringAfter(':', key)
            buildAddBackupModelCall(envId, key, model, provider.ifBlank { "codex" })
        }
        id.startsWith(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX) -> {
            val key = id.removePrefix(SettingsControlIds.GOAT_BOT_BACKUP_REMOVE_PREFIX)
            buildRemoveBackupModelCall(envId, key)
        }
        id.startsWith(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX) -> {
            val threadId = id.removePrefix(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX)
            val rawTid = HostScopedThreadId.parse(threadId, envId ?: "").threadId
            PlannedHostRpc("archive_thread", JSONObject().put("threadId", rawTid).put("archived", false))
        }
        else -> null
    }

    private suspend fun applyResetBotSession(envId: String?, botId: String): M4CResult<SettingsSuiteSnapshot> {
        var sessionThreadId = resolveBotSessionThreadId(envId, botId)
        if (sessionThreadId.isNullOrBlank() && envId != null) {
            hydrateBotsFromHost(envId)
            sessionThreadId = resolveBotSessionThreadId(envId, botId)
        }
        if (sessionThreadId.isNullOrBlank()) {
            return M4CResult.Failure(M4CServiceError.NotFound("Bot session thread"))
        }
        val rawTid = HostScopedThreadId.parse(sessionThreadId, envId ?: "").threadId
        return when (val res = performScopedRpc(envId, "clear_session", JSONObject().put("threadId", rawTid))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    private fun resolveBotSessionThreadId(envId: String?, botId: String): String? {
        if (!envId.isNullOrBlank()) {
            runtime.frames.botRoster.machines.value[envId]?.profiles?.get(botId)?.session
                ?.takeIf { it.isNotBlank() }?.let { return it }
            cachedBotSessionThreadByKey[botCacheKey(envId, botId)]
                ?.takeIf { it.isNotBlank() }?.let { return it }
        }
        val ws = runtime.workspaceFlow.value
        ws.bots.firstOrNull { it.id == botId && (envId == null || it.rosterEnvironmentId == envId) }
            ?.sessionThreadId?.takeIf { it.isNotBlank() }?.let { return it }
        return ws.bots.firstOrNull { it.id == botId }?.sessionThreadId?.takeIf { it.isNotBlank() }
    }

    private suspend fun applyConnectorApproval(
        envId: String?,
        approvalId: String,
        approve: Boolean,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        var existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
        if (existing == null || existing.approvalHash.isBlank()) {
            refreshConnectors(target)
            existing = cachedApprovalsByEnv[target]?.firstOrNull { it.id == approvalId }
        }
        val approvalHash = existing?.approvalHash.orEmpty()
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/approvals/approve",
            JSONObject()
                .put("approvalId", approvalId)
                .put("approvalHash", approvalHash)
                .put("approve", approve),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not submit connector approval.")),
            )
        }
        cachedApprovalsByEnv[target] = cachedApprovalsByEnv[target].orEmpty().filterNot { it.id == approvalId }
        return loadSnapshot()
    }

    private fun currentBotProvider(envId: String?, botId: String): String {
        val profile = envId?.let { runtime.frames.botRoster.machines.value[it]?.profiles?.get(botId) }
        parseBotModelSelectionJson(profile?.modelJson)?.instanceId?.takeIf { it.isNotBlank() }?.let { return it }
        return runtime.workspaceFlow.value.bots.firstOrNull { it.id == botId }?.defaultProviderInstanceId.orEmpty()
    }

    private suspend fun buildAddBackupModelCall(
        envId: String?,
        id: String,
        model: String,
        provider: String,
        explicitFromProvider: String? = null,
    ): PlannedHostRpc {
        if (envId != null && envId !in hydratedBotEnvs && runtime.isConnected(envId)) {
            hydrateBotsFromHost(envId)
        }
        val botId = resolvedMainBotId(envId)
        val cacheKey = botCacheKey(envId, botId)
        val fromProvider = explicitFromProvider?.takeIf { it.isNotBlank() } ?: currentBotProvider(envId, botId)
        val existing = cachedFallbacksByBot[cacheKey].orEmpty()
        val deduped = existing.filterNot {
            it.id == id || (it.provider.equals(provider, ignoreCase = true) && it.model == model)
        }
        val entry = FallbackEntry(
            id = id.ifBlank { "$provider:$model" },
            model = model,
            provider = provider,
            fromProvider = fromProvider.takeIf { it.isNotBlank() && !it.equals(provider, ignoreCase = true) },
            consentedAt = LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs()),
        )
        val updated = deduped + entry
        return PlannedHostRpc(
            method = "update_bot",
            params = JSONObject()
                .put("botId", botId)
                .put("approvedFallbacks", encodeApprovedFallbacks(updated)),
            onSuccess = { raw -> commitFallbacksAfterUpdate(envId, cacheKey, updated, raw) },
        )
    }

    private suspend fun buildRemoveBackupModelCall(envId: String?, idOrModel: String): PlannedHostRpc {
        if (envId != null && envId !in hydratedBotEnvs && runtime.isConnected(envId)) {
            hydrateBotsFromHost(envId)
        }
        val botId = resolvedMainBotId(envId)
        val cacheKey = botCacheKey(envId, botId)
        val existing = cachedFallbacksByBot[cacheKey].orEmpty()
        val remaining = existing.filterNot { it.id == idOrModel || it.model == idOrModel }
        return PlannedHostRpc(
            method = "update_bot",
            params = JSONObject()
                .put("botId", botId)
                .put("approvedFallbacks", encodeApprovedFallbacks(remaining)),
            onSuccess = { raw -> commitFallbacksAfterUpdate(envId, cacheKey, remaining, raw) },
        )
    }

    private fun commitFallbacksAfterUpdate(
        envId: String?,
        cacheKey: String,
        fallbackExpected: List<FallbackEntry>,
        rawResponse: String,
    ) {
        val root = runCatching { JSONObject(rawResponse) }.getOrNull()
        val botObj = root?.optJSONObject("bot")
        if (botObj != null && botObj.has("approvedFallbacks")) {
            ingestBotObject(envId, botObj)
        } else {
            cachedFallbacksByBot[cacheKey] = fallbackExpected
        }
    }

    private fun encodeApprovedFallbacks(entries: List<FallbackEntry>): JSONArray = JSONArray().apply {
        for (fb in entries) {
            val selection = JSONObject()
                .put("instanceId", fb.provider)
                .put("model", fb.model)
            val obj = JSONObject().put("selection", selection)
            if (!fb.fromProvider.isNullOrBlank()) {
                obj.put(
                    "consent",
                    JSONObject()
                        .put("fromProvider", fb.fromProvider)
                        .put("selection", JSONObject().put("instanceId", fb.provider).put("model", fb.model))
                        .put("consentedAt", fb.consentedAt ?: LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs()))
                        .put("scope", "bot_fallback"),
                )
            }
            put(obj)
        }
    }

    private suspend fun applyConnectorAccess(
        envId: String?,
        connectorId: String,
        access: SettingsConnectorAccess,
        explicitBotId: String? = null,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val wireAccess = when (access) {
            SettingsConnectorAccess.OFF -> "off"
            SettingsConnectorAccess.READ -> "read_only"
            SettingsConnectorAccess.READ_WRITE -> "read_write"
        }
        val botId = explicitBotId?.takeIf { it.isNotBlank() }
            ?: selectedConnectorBotIdByEnv[target]
            ?: resolvedMainBotId(target)
        if (!explicitBotId.isNullOrBlank()) {
            selectedConnectorBotIdByEnv[target] = explicitBotId
        }
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/bot-scope",
            JSONObject()
                .put("botId", botId)
                .put("connectorId", connectorId)
                .put("access", wireAccess),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not update connector access on this host.")),
            )
        }
        val existingByBot = LinkedHashMap(cachedBotConnectorAccessByEnv[target].orEmpty())
        val updatedBotMap = LinkedHashMap(existingByBot[botId].orEmpty()).apply { put(connectorId, access) }
        existingByBot[botId] = updatedBotMap
        cachedBotConnectorAccessByEnv[target] = existingByBot
        cachedConnectorsByEnv[target] = cachedConnectorsByEnv[target].orEmpty().map { c ->
            if (c.id == connectorId) c.copy(access = access) else c
        }
        return loadSnapshot()
    }

    private suspend fun applyConnectorToggle(
        envId: String?,
        connectorId: String,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        var existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        if (existing == null) {
            refreshConnectors(target)
            existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        }
        val nextEnabled = !(existing?.enabled ?: true)
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/update",
            JSONObject()
                .put("connectorId", connectorId)
                .put("enabled", nextEnabled),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not update connector state.")),
            )
        }
        cachedConnectorsByEnv[target] = cachedConnectorsByEnv[target].orEmpty().map { c ->
            if (c.id == connectorId) {
                c.copy(
                    enabled = nextEnabled,
                    status = if (nextEnabled) SettingsConnectorStatus.CONNECTED else SettingsConnectorStatus.DISABLED,
                )
            } else c
        }
        return loadSnapshot()
    }

    private suspend fun applyConnectorReconsentOrOAuth(
        envId: String?,
        connectorId: String,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        var existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        if (existing == null) {
            refreshConnectors(target)
            existing = cachedConnectorsByEnv[target]?.firstOrNull { it.id == connectorId }
        }
        if (existing != null && existing.status != SettingsConnectorStatus.NEEDS_RECONSENT && existing.oauthSupported) {
            return applyConnectorOAuthLogin(target, connectorId)
        }
        var surfaceHash = cachedConnectorSurfaceHashByEnv[target]?.get(connectorId).orEmpty()
        if (surfaceHash.isBlank()) {
            refreshConnectors(target)
            surfaceHash = cachedConnectorSurfaceHashByEnv[target]?.get(connectorId).orEmpty()
        }
        if (surfaceHash.isBlank()) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Connector surface hash is unavailable; refresh connectors and try again."),
            )
        }
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/update",
            JSONObject()
                .put("connectorId", connectorId)
                .put("reconsent", true)
                .put("expectedSurfaceHash", surfaceHash),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not re-consent connector.")),
            )
        }
        return loadSnapshot()
    }

    private suspend fun applyConnectorOAuthLogin(
        envId: String?,
        connectorId: String,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val scheme = BuildConfig.APP_SCHEME.trim().takeIf { it in CONNECTOR_MOBILE_SCHEMES }
        val body = JSONObject()
            .put("server", connectorId)
            .put("returnToMobileApp", scheme != null)
            .apply { if (scheme != null) put("mobileScheme", scheme) }
        val httpRes = performHostHttp(target, "POST", "/api/connectors/oauth/login", body)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            val fallback = if (httpRes.first == 412) {
                "Configure GOAT2_MCP_OAUTH_MOBILE_REDIRECT_URI on your computer or complete OAuth on GOAT Desktop and use the manual callback fallback."
            } else {
                "Could not start connector OAuth sign-in."
            }
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, fallback)),
            )
        }
        val authUrl = runCatching { JSONObject(httpRes.second) }.getOrNull()
            ?.optString("authorizationUrl")
            ?.trim()
            ?.takeIf { it.startsWith("https://") }
            ?: return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Host did not return a valid OAuth sign-in URL."),
            )
        cachedConnectorOAuthUrlById[connectorId] = authUrl
        val launched = launchBrowserUrl(authUrl)
        if (!launched) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed(
                    "Could not open a browser for connector sign-in. Complete OAuth on GOAT Desktop or use the manual callback fallback.",
                ),
            )
        }
        return loadSnapshot()
    }

    private fun launchBrowserUrl(url: String): Boolean {
        browserUrlLauncher?.let { return runCatching { it(url) }.getOrDefault(false) }
        val ctx = contextProvider() ?: return false
        return runCatching {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                .addCategory(Intent.CATEGORY_BROWSABLE)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            ctx.startActivity(intent)
            true
        }.getOrDefault(false)
    }

    private suspend fun applyConnectorOAuthComplete(
        envId: String?,
        state: String,
        code: String,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val trimmedState = state.trim()
        val trimmedCode = code.trim()
        if (trimmedState.isEmpty() || trimmedCode.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("OAuth state and authorization code are required."))
        }
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/oauth/complete",
            JSONObject().put("state", trimmedState).put("code", trimmedCode),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not complete connector OAuth callback.")),
            )
        }
        return loadSnapshot()
    }

    private suspend fun applyConnectorVaultSecret(
        envId: String?,
        connectorId: String,
        slotName: String,
        value: String,
    ): M4CResult<SettingsSuiteSnapshot> {
        val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val trimmedSlot = slotName.trim()
        if (trimmedSlot.isEmpty() || value.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Secret slot name and value are required."))
        }
        val httpRes = performHostHttp(
            target,
            "POST",
            "/api/connectors/vault-secret",
            JSONObject()
                .put("connectorId", connectorId)
                .put("slotName", trimmedSlot)
                .put("value", value),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Connector tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(
                if (httpRes.first == 503) M4CServiceError.Offline(extractHttpError(httpRes.second, "Could not reach connector host."))
                else M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not save connector secret to host vault.")),
            )
        }
        return loadSnapshot()
    }

    private suspend fun applyConfirmed(
        envId: String?,
        confirmation: SettingsConfirmation,
    ): M4CResult<SettingsSuiteSnapshot> {
        return when (confirmation) {
        is SettingsConfirmation.SignOut -> {
            val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
            val httpRes = performHostHttp(target, "POST", "/api/account/logout", JSONObject())
                ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
            if (httpRes.first !in 200..299) {
                val fallback = if (httpRes.first == 403) {
                    "A remote caller cannot log out, unbind, or switch the account on this machine. Sign out directly on GOAT Desktop."
                } else {
                    "Could not sign out on this machine."
                }
                M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, fallback)))
            } else {
                cloudCallsProvider()?.signOutCloudAccount()
                cachedAccountState = cachedAccountState?.copy(signedIn = false)
                loadSnapshot()
            }
        }
        is SettingsConfirmation.UnbindMesh -> {
            val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
            val httpRes = performHostHttp(target, "POST", "/api/account/unbind", JSONObject().put("confirm", true))
            if (httpRes == null) {
                M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
            } else if (httpRes.first !in 200..299) {
                val fallback = if (httpRes.first == 403) {
                    "A remote caller cannot log out, unbind, or switch the account on this machine. Unbind directly on GOAT Desktop."
                } else {
                    "Could not unbind mesh from account."
                }
                M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, fallback)))
            } else {
                cachedAccountState = cachedAccountState?.copy(signedIn = false, meshBound = false, deletedMeshStillBound = false)
                loadSnapshot()
            }
        }
        is SettingsConfirmation.RevokeDevice -> {
            val target = envId ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
            val isPeer = runtime.frames.fleetState.allMachines().any { it.nodeId == confirmation.deviceId }
            val body = JSONObject().apply {
                if (isPeer) put("nodeId", confirmation.deviceId) else put("phoneId", confirmation.deviceId)
            }
            val httpRes = performHostHttp(target, "POST", "/api/account/devices/revoke", body)
            if (httpRes == null) {
                M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
            } else if (httpRes.first !in 200..299) {
                M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not revoke device.")))
            } else {
                revokedDeviceIds.add(confirmation.deviceId)
                loadSnapshot()
            }
        }
        is SettingsConfirmation.ClearEnvironmentCache -> {
            clearedCacheEnvs.add(confirmation.environmentId)
            clearLocalCacheDir(confirmation.environmentId)
            loadSnapshot()
        }
        SettingsConfirmation.ClearAllCaches -> {
            runtime.workspaceFlow.value.hosts.forEach { clearedCacheEnvs.add(it.id) }
            clearLocalCacheDir(null)
            loadSnapshot()
        }
        is SettingsConfirmation.ForgetMemory -> {
            val params = JSONObject().put("path", confirmation.memoryId)
            when (val res = performScopedRpc(envId, "memory_forget", params)) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> loadSnapshot()
            }
        }
        is SettingsConfirmation.AllowBackupModel -> {
            val planned = buildAddBackupModelCall(
                envId = envId,
                id = "${confirmation.provider}:${confirmation.model}",
                model = confirmation.model,
                provider = confirmation.provider,
                explicitFromProvider = confirmation.fromProvider,
            )
            when (val res = performScopedRpc(envId, planned.method, planned.params)) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> {
                    planned.onSuccess?.invoke(res.value)
                    loadSnapshot()
                }
            }
        }
        is SettingsConfirmation.ArchiveBot -> {
            when (val res = performScopedRpc(envId, "archive_bot", JSONObject().put("botId", confirmation.botId))) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> loadSnapshot()
            }
        }
        is SettingsConfirmation.RemoveProject -> {
            val matching = runtime.frames.allProjects().filter { (_, rec) ->
                rec.title == confirmation.projectLabel || rec.id == confirmation.projectLabel
            }
            if (matching.isEmpty()) {
                val res = performScopedRpc(envId, "delete_project", JSONObject().put("projectId", confirmation.projectLabel).put("force", true))
                if (res is CoreValueResult.Failure) return res.toM4c()
            } else {
                for ((projEnvId, rec) in matching) {
                    val res = performScopedRpc(projEnvId, "delete_project", JSONObject().put("projectId", rec.id).put("force", true))
                    if (res is CoreValueResult.Failure) return res.toM4c()
                }
            }
            loadSnapshot()
        }
        is SettingsConfirmation.PromoteHub -> {
            switchActiveHost(confirmation.machineId).toM4cFailureOrNull()?.let { return it }
            loadSnapshot()
        }
        is SettingsConfirmation.ResetBotMemory -> {
            when (val res = performScopedRpc(envId, "reset_bot_memory", JSONObject().put("botId", confirmation.botId))) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> loadSnapshot()
            }
        }
        is SettingsConfirmation.RemoveCheckout -> {
            val params = JSONObject().put("projectId", confirmation.checkoutId).put("force", true)
            when (val res = performScopedRpc(confirmation.environmentId.ifBlank { envId }, "delete_project", params)) {
                is CoreValueResult.Failure -> res.toM4c()
                is CoreValueResult.Success -> loadSnapshot()
            }
        }
        is SettingsConfirmation.DeleteArchivedThread ->
            deleteArchivedThread(confirmation.environmentId.ifBlank { envId.orEmpty() }, confirmation.threadId)
        }
    }

    private fun clearLocalCacheDir(environmentId: String?) {
        val dir = contextProvider()?.cacheDir ?: return
        runCatching {
            if (environmentId.isNullOrBlank()) {
                dir.listFiles()?.forEach { child ->
                    if (child.name.startsWith("goat-") || child.name.startsWith("pen-")) child.deleteRecursively()
                }
            } else {
                dir.listFiles()?.forEach { child ->
                    if (child.name.contains(environmentId)) child.deleteRecursively()
                }
            }
        }
    }

    override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
            ?: return M4CResult.Failure(M4CServiceError.Offline("Could not reach your paired computer."))
        val body = JSONObject()
            .put("confirm", true)
            .put("confirmPhrase", phrase.trim())
            .put("disconnectRelay", true)
            .apply {
                val trimmedEmail = email.trim()
                if (trimmedEmail.isNotEmpty()) put("confirmEmail", trimmedEmail)
            }
        val httpRes = performHostHttp(envId, "POST", "/api/account/delete", body)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
        val (status, raw) = httpRes
        val root = runCatching { JSONObject(raw) }.getOrNull()
        if (status == 409 || status == 504) {
            cachedAccountState = (cachedAccountState ?: buildSnapshot().account).copy(deletionInFlight = true)
            return M4CResult.Success(buildSnapshot())
        }
        if (status !in 200..299 && root?.optBoolean("deletionPending", false) != true) {
            // Production LiveViewHostRpc discards non-2xx JSON bodies; probe GET /api/account/status
            // after 500/502/503 so partial deletionPending ("deleting") or completed deletion still surfaces.
            if (status in setOf(500, 502, 503) && root?.has("deletionPending") != true) {
                val probe = performHostHttp(envId, "GET", "/api/account/status")
                val probeRoot = probe?.takeIf { it.first in 200..299 }
                    ?.let { runCatching { JSONObject(it.second) }.getOrNull() }
                if (probeRoot != null) {
                    val probed = parseAccountStatus(probeRoot, envId)
                    if (probed.deletionPending) {
                        cachedAccountState = probed.copy(
                            signedIn = false,
                            deletionPending = true,
                            deletionInFlight = false,
                        )
                        accountStatusError = null
                        return M4CResult.Success(buildSnapshot())
                    }
                    if (!probed.signedIn && !probed.meshBound) {
                        cachedAccountState = probed.copy(
                            signedIn = false,
                            deleted = true,
                            deletionPending = false,
                            deletionInFlight = false,
                        )
                        accountStatusError = null
                        return M4CResult.Success(buildSnapshot())
                    }
                }
            }
            return M4CResult.Failure(
                if (status == 503) M4CServiceError.Offline(extractHttpError(raw, "Could not reach your paired computer."))
                else M4CServiceError.ValidationFailed(extractHttpError(raw, "Could not finish deleting your account. Please try again.")),
            )
        }
        val deleted = root?.optBoolean("deleted", false) == true || root?.optBoolean("completed", false) == true
        val pending = root?.optBoolean("deletionPending", false) == true
        val steps = parseDeletionSteps(root?.optJSONArray("steps"))
        val warnings = parseDeletionSteps(root?.optJSONArray("partialWarnings"))
        val statusObj = root?.optJSONObject("status")
        val updatedAccount = (statusObj?.let { parseAccountStatus(it, envId) } ?: cachedAccountState ?: buildSnapshot().account).copy(
            signedIn = if (deleted || pending) false else statusObj?.optBoolean("authenticated", false) ?: false,
            deleted = deleted,
            deletionPending = pending,
            deletionInFlight = false,
            deletionSteps = steps,
            partialWarnings = warnings,
            statusLoaded = true,
            statusError = null,
        )
        cachedAccountState = updatedAccount
        accountStatusError = null
        return M4CResult.Success(buildSnapshot())
    }

    override suspend fun revokeWebSession(sessionId: String): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
            ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val httpRes = performHostHttp(
            envId,
            "POST",
            "/api/account/web-sessions/revoke",
            JSONObject().put("sessionId", sessionId),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not revoke web session.")))
        }
        val root = runCatching { JSONObject(httpRes.second) }.getOrNull()
        val isPendingRevoke = root?.optString("status") == "pending_revoke"
        pendingWebSessionRevokeNotice = isPendingRevoke
        cachedWebSessions = cachedWebSessions.filterNot { it.sessionId == sessionId }
        return if (isPendingRevoke) M4CResult.Success(buildSnapshot()) else loadSnapshot()
    }

    override suspend fun revokeAllWebSessions(): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
            ?: return M4CResult.Failure(M4CServiceError.Offline("No paired machine connected."))
        val httpRes = performHostHttp(
            envId,
            "POST",
            "/api/account/web-sessions/revoke",
            JSONObject().put("all", true),
        ) ?: return M4CResult.Failure(M4CServiceError.Offline("Account tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Could not revoke web sessions.")))
        }
        val root = runCatching { JSONObject(httpRes.second) }.getOrNull()
        val isPendingRevoke = root?.optString("status") == "pending_revoke"
        pendingWebSessionRevokeNotice = isPendingRevoke
        cachedWebSessions = emptyList()
        return if (isPendingRevoke) M4CResult.Success(buildSnapshot()) else loadSnapshot()
    }

    override suspend fun setChecklistDismissed(dismissed: Boolean): M4CResult<SettingsSuiteSnapshot> {
        synchronized(localPreferencesLock) { localToggles["onboarding.checklistDismissed"] = dismissed }
        return loadSnapshot()
    }

    override suspend fun resetChecklistProgress(): M4CResult<SettingsSuiteSnapshot> {
        synchronized(localPreferencesLock) { localToggles["onboarding.checklistDismissed"] = false }
        return loadSnapshot()
    }

    override suspend fun reconnectMachine(machineId: String): M4CResult<SettingsSuiteSnapshot> {
        reconnectHost(machineId).toM4cFailureOrNull()?.let { return it }
        return loadSnapshot()
    }

    override suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> {
        lastIncludeClosedDecisions = includeClosed
        return loadSnapshot()
    }

    override suspend fun resetHostAppearance(): M4CResult<SettingsSuiteSnapshot> =
        when (
            val res = performScopedRpc(
                null,
                "update_appearance",
                JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault")),
            )
        ) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }

    override suspend fun requestNotificationPermission(): M4CResult<SettingsSuiteSnapshot> {
        contextProvider()?.let { ctx -> runCatching { prepareAlertPermission(ctx, automatic = false) } }
        return loadSnapshot()
    }

    override suspend fun sendTestNotification(): M4CResult<Unit> {
        val ctx = contextProvider()
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed(SettingsNotificationsModel.TEST_FAILED_MESSAGE))
        val posted = runCatching { (testNotificationPoster ?: ::postSettingsTest)(ctx) }.getOrDefault(false)
        return if (posted) M4CResult.Success(Unit)
        else M4CResult.Failure(M4CServiceError.ValidationFailed(SettingsNotificationsModel.TEST_FAILED_MESSAGE))
    }

    override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
        val envId = targetEnvironmentId()
        val merged = currentHostNotificationsJson(envId).put("agentScope", scope.wire)
        val params = JSONObject().put("notifications", merged)
        return when (val res = performScopedRpc(envId, "update_settings", params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                if (envId != null) cachedHostNotificationsByEnv[envId] = normalizeNotificationsJson(merged)
                loadSnapshot()
            }
        }
    }

    override suspend fun loadVoiceModels(environmentId: String): M4CResult<SettingsSuiteSnapshot> {
        val httpRes = performHostHttp(environmentId, "GET", "/api/speech/catalog")
            ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        if (httpRes.first in 200..299) {
            val state = parseVoiceCatalog(environmentId, httpRes.second)
            cachedVoiceByEnv[environmentId] = state
            return loadSnapshot()
        }
        val legacyRes = performHostHttp(environmentId, "GET", "/api/voice/environment/models")
        if (legacyRes != null && legacyRes.first in 200..299) {
            cachedVoiceByEnv[environmentId] = parseVoiceCatalog(environmentId, legacyRes.second)
            return loadSnapshot()
        }
        return M4CResult.Failure(
            M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Host voice model management is not supported on this host.")),
        )
    }

    override suspend fun downloadVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        mutateVoiceModel(environmentId, "/api/speech/models/download", "/api/voice/environment/models/download", JSONObject().put("modelId", modelId)) {
            it.copy(models = it.models.map { m -> if (m.id == modelId) m.copy(installed = true) else m })
        }

    override suspend fun selectVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        mutateVoiceModel(environmentId, "/api/speech/models/select", "/api/voice/environment/configure", JSONObject().put("modelId", modelId)) {
            it.copy(models = it.models.map { m -> m.copy(selected = m.id == modelId) })
        }

    override suspend fun removeVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        mutateVoiceModel(environmentId, "/api/speech/models/remove", "/api/voice/environment/models/remove", JSONObject().put("modelId", modelId)) {
            it.copy(models = it.models.map { m -> if (m.id == modelId) m.copy(installed = false, selected = false) else m })
        }

    override suspend fun linkVoiceModels(environmentId: String, path: String): M4CResult<SettingsSuiteSnapshot> {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) return M4CResult.Failure(M4CServiceError.ValidationFailed("Provide a model file or folder path."))
        val httpRes = performHostHttp(environmentId, "POST", "/api/voice/environment/models/link", JSONObject().put("path", trimmed))
            ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        if (httpRes.first !in 200..299) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(httpRes.second, "Voice model linking is not supported on this host.")))
        }
        return loadVoiceModels(environmentId)
    }

    private suspend fun mutateVoiceModel(
        environmentId: String,
        primaryPath: String,
        fallbackPath: String,
        body: JSONObject,
        localTransform: (SettingsVoiceEnvironmentState) -> SettingsVoiceEnvironmentState,
    ): M4CResult<SettingsSuiteSnapshot> {
        val primary = performHostHttp(environmentId, "POST", primaryPath, body)
            ?: return M4CResult.Failure(M4CServiceError.Offline("Voice tunnel is unavailable."))
        val effective = if (primary.first in 200..299) primary
        else if (primary.first in setOf(404, 405, 501)) performHostHttp(environmentId, "POST", fallbackPath, body) ?: primary
        else primary
        if (effective.first !in 200..299) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed(extractHttpError(effective.second, "Could not update voice model.")))
        }
        cachedVoiceByEnv[environmentId]?.let { cachedVoiceByEnv[environmentId] = localTransform(it) }
        return loadSnapshot()
    }

    override suspend fun deleteArchivedThread(environmentId: String, threadId: String): M4CResult<SettingsSuiteSnapshot> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        return when (val res = performScopedRpc(environmentId.ifBlank { null }, "delete_thread", JSONObject().put("threadId", rawTid))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun removeMemoryWithUndo(
        environmentId: String,
        memoryId: String,
    ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> {
        val readRes = performScopedRpc(environmentId, "memory_read_file", JSONObject().put("path", memoryId))
        val content = (readRes as? CoreValueResult.Success)?.let {
            runCatching {
                val root = JSONObject(it.value)
                (root.optJSONObject("memoryFile") ?: root).optString("content")
            }.getOrDefault("")
        }.orEmpty()
        return when (val rmRes = performScopedRpc(environmentId, "memory_remove_file", JSONObject().put("path", memoryId))) {
            is CoreValueResult.Failure -> rmRes.toM4c()
            is CoreValueResult.Success -> {
                cachedMemoryByEnv[environmentId] = cachedMemoryByEnv[environmentId].orEmpty().filterNot { it.id == memoryId || it.path == memoryId }
                val hostLabel = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }?.name ?: environmentId
                M4CResult.Success(
                    buildSnapshot() to MemoryRemovedBackup(
                        memoryId = memoryId,
                        environmentId = environmentId,
                        path = memoryId,
                        content = content,
                        deviceId = environmentId,
                        machine = hostLabel,
                    ),
                )
            }
        }
    }

    override suspend fun undoRemoveMemory(
        environmentId: String,
        path: String,
        content: String,
    ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> {
        val params = JSONObject().put("path", path).put("content", content)
        return when (val res = performScopedRpc(environmentId, "memory_write_file", params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(buildSnapshot() to MemoryUndoResult.RESTORED)
        }
    }

    override suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> {
        val ws = runtime.workspaceFlow.value
        val host = ws.hosts.firstOrNull { it.id == environmentId }
            ?: return M4CResult.Success(null)
        val connected = host.isOnline || runtime.isConnected(host.id)
        val hostSettings = runtime.frames.hostSettingsFor(environmentId)
        val hostStatus = runtime.frames.fleetState.hostStatus(environmentId)
        val meta = cachedServerMetaByEnv[environmentId]
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId)
        val providers = models.groupBy { it.providerInstanceId ?: it.provider }.map { (inst, list) ->
            EnvironmentProviderInfo(
                instanceId = inst,
                driver = list.first().provider.lowercase(Locale.US),
                displayName = list.first().provider,
                enabled = true,
                installed = true,
                availability = "available",
                status = "ready",
            )
        }
        val currentHubHost = ws.hosts.firstOrNull { it.isActive }
        val currentHub = currentHubHost?.let { hub ->
            EnvironmentDetailSummary(
                environmentId = hub.id,
                label = hub.name,
                connected = hub.isOnline || runtime.isConnected(hub.id),
                enabled = machineEnabledOverrides[hub.id] ?: true,
            )
        }
        val phoneCaps = runtime.frames.phoneCapabilities.value[environmentId]
        val memoryReachable = phoneCaps?.supportsHostMemory
            ?: (runtime.frames.hostSupportsCapability(environmentId, "host_memory") ||
                runtime.frames.memoryStatusFor(environmentId) != null ||
                connected)
        val cleanupJson = hostSettings?.optJSONObject("worktreeCleanup")
            ?: hostSettings?.optJSONObject("storageCleanup")
        val worktreeCleanup = if (cleanupJson != null) {
            WorktreeCleanupSettings(
                worktreeKeepRecent = if (cleanupJson.has("worktreeKeepRecent") && !cleanupJson.isNull("worktreeKeepRecent")) cleanupJson.optInt("worktreeKeepRecent") else null,
                worktreeAfterDays = if (cleanupJson.has("worktreeAfterDays") && !cleanupJson.isNull("worktreeAfterDays")) cleanupJson.optInt("worktreeAfterDays") else 14,
                worktreeOnArchive = cleanupJson.optBoolean("worktreeOnArchive", true),
                worktreeSnapshotChanges = cleanupJson.optBoolean("worktreeSnapshotChanges", true),
                worktreeSnapshotDays = if (cleanupJson.has("worktreeSnapshotDays") && !cleanupJson.isNull("worktreeSnapshotDays")) cleanupJson.optInt("worktreeSnapshotDays") else 30,
                worktreeCleanupPreview = cleanupJson.optBoolean("worktreeCleanupPreview", true),
            )
        } else {
            WorktreeCleanupSettings()
        }
        val directActive = host.routeKind == ConnectionRouteKind.DIRECT_LAN || host.routeKind == ConnectionRouteKind.TAILSCALE
        val serverVersion = meta?.serverVersion
            ?: hostSettings?.optString("hostVersion")?.takeIf { it.isNotBlank() }
            ?: hostStatus?.takeIf { it.contractsVersion > 0 }?.let { "contracts v${it.contractsVersion}" }
            ?: ""

        return M4CResult.Success(
            EnvironmentDetailData(
                environmentId = host.id,
                label = host.name,
                displayUrl = host.endpointSummary.ifBlank { null },
                connected = connected,
                enabled = machineEnabledOverrides[host.id] ?: true,
                machineKind = meta?.platform,
                localEnvironmentCount = ws.hosts.size,
                currentHub = currentHub,
                canMaintain = false,
                canManageProviders = false,
                canUpdateSettings = false,
                memoryReachable = memoryReachable,
                serverVersion = serverVersion,
                capabilities = EnvironmentCapabilities(
                    storageCleanup = false,
                    serverSelfUpdate = "desktop-managed",
                    desktopAppUpdate = false,
                    serverUpdateThreadContinuation = false,
                ),
                worktreeCleanup = worktreeCleanup,
                providers = providers,
                directConnection = EnvironmentDirectConnectionState(
                    activePath = if (directActive) "Direct" else "Relay",
                    causeCode = if (directActive) null else "relay_active",
                ),
            ),
        )
    }

    override suspend fun setEnvironmentAsHub(environmentId: String): M4CResult<EnvironmentDetailData> {
        switchActiveHost(environmentId).toM4cFailureOrNull()?.let { return it }
        return when (val detail = loadEnvironmentDetail(environmentId)) {
            is M4CResult.Failure -> detail
            is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        }
    }

    override suspend fun reconnectEnvironment(environmentId: String): M4CResult<EnvironmentDetailData> {
        reconnectHost(environmentId).toM4cFailureOrNull()?.let { return it }
        return when (val detail = loadEnvironmentDetail(environmentId)) {
            is M4CResult.Failure -> detail
            is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        }
    }

    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): M4CResult<EnvironmentDetailData> =
        desktopOnlyFailure("Enabling or disabling a machine is only available on GOAT Desktop.")

    override suspend fun removeEnvironment(environmentId: String): M4CResult<Unit> =
        when (val res = removeHost(environmentId)) {
            CoreActionResult.Accepted -> M4CResult.Success(Unit)
            is CoreActionResult.QueuedOffline -> M4CResult.Success(Unit)
            is CoreActionResult.Unavailable -> M4CResult.Failure(M4CServiceError.Offline(res.reason))
            is CoreActionResult.Rejected -> M4CResult.Failure(M4CServiceError.ValidationFailed(res.message))
        }

    internal fun encodeWorktreeCleanupSettingsPayload(patch: WorktreeCleanupPatch): JSONObject {
        val wc = JSONObject().apply {
            if (patch.hasWorktreeKeepRecent) put("worktreeKeepRecent", patch.worktreeKeepRecent ?: JSONObject.NULL)
            if (patch.hasWorktreeAfterDays) put("worktreeAfterDays", patch.worktreeAfterDays ?: JSONObject.NULL)
            patch.worktreeOnArchive?.let { put("worktreeOnArchive", it) }
            patch.worktreeSnapshotChanges?.let { put("worktreeSnapshotChanges", it) }
            if (patch.hasWorktreeSnapshotDays) put("worktreeSnapshotDays", patch.worktreeSnapshotDays ?: JSONObject.NULL)
            patch.worktreeCleanupPreview?.let { put("worktreeCleanupPreview", it) }
        }
        return JSONObject().put("worktreeCleanup", wc)
    }

    override suspend fun updateWorktreeCleanup(
        environmentId: String,
        patch: WorktreeCleanupPatch,
    ): M4CResult<EnvironmentDetailData> =
        desktopOnlyFailure("Worktree cleanup settings are managed on GOAT Desktop.")

    override suspend fun respondWorktreeCleanupPreview(
        environmentId: String,
        previewId: String,
        response: String,
    ): M4CResult<EnvironmentDetailData> =
        desktopOnlyFailure("Responding to a worktree cleanup preview is only available on GOAT Desktop.")

    override suspend fun checkEnvironmentUpdate(environmentId: String): M4CResult<String?> {
        val params = JSONObject()
            .put("hosts", JSONArray().put("local"))
            .put("force", true)
        return when (val res = performScopedRpc(environmentId, "fleet_update_check", params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val ver = runCatching {
                    val root = JSONObject(res.value)
                    val payload = root.optJSONObject("fleetUpdateCheck") ?: root
                    val servers = payload.optJSONArray("appAndServers")
                    var candidate: String? = null
                    if (servers != null) {
                        var firstAvailable: String? = null
                        for (i in 0 until servers.length()) {
                            val entry = servers.optJSONObject(i) ?: continue
                            val entryId = if (entry.isNull("id")) "" else entry.optString("id", "").trim()
                            val nodeId = if (entry.isNull("nodeId")) "" else entry.optString("nodeId", "").trim()
                            val isMatch = entry.optBoolean("isLocal", false) || entryId == environmentId || nodeId == environmentId
                            if (isMatch) {
                                val currentVer = entry.optString("currentVersion").trim().ifBlank { null }
                                val platform = entry.optString("platform").trim().ifBlank { null }
                                val avail = if (entry.isNull("availableVersion")) null else entry.optString("availableVersion", "").trim().ifBlank { null }
                                cachedServerMetaByEnv[environmentId] = CachedServerMeta(
                                    serverVersion = currentVer ?: cachedServerMetaByEnv[environmentId]?.serverVersion,
                                    platform = platform ?: cachedServerMetaByEnv[environmentId]?.platform,
                                    availableVersion = avail,
                                )
                            }
                            if (!entry.optBoolean("updateAvailable", false)) continue
                            val avail = if (entry.isNull("availableVersion")) "" else entry.optString("availableVersion", "").trim()
                            if (avail.isEmpty()) continue
                            if (isMatch) {
                                candidate = avail
                                break
                            }
                            if (firstAvailable == null) firstAvailable = avail
                        }
                        if (candidate == null) candidate = firstAvailable
                    }
                    candidate
                        ?: (if (payload.isNull("targetVersion")) "" else payload.optString("targetVersion", "").trim())
                            .ifBlank { null }
                }.getOrNull()
                M4CResult.Success(ver)
            }
        }
    }

    override suspend fun updateEnvironmentServer(
        environmentId: String,
        targetVersion: String,
    ): M4CResult<EnvironmentDetailData> =
        desktopOnlyFailure("Applying a GOAT server update is only available on GOAT Desktop.")

    override suspend fun refreshEnvironmentProviders(environmentId: String): M4CResult<EnvironmentDetailData> =
        when (val res = performScopedRpc(environmentId, "refresh_providers", JSONObject().put("refreshModels", true))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }

    override suspend fun updateEnvironmentProvider(
        environmentId: String,
        driver: String,
        instanceId: String,
    ): M4CResult<EnvironmentDetailData> =
        desktopOnlyFailure("Updating provider runtimes is only available on GOAT Desktop.")

    // ---- Scheduled Tasks CRUD ----

    override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> {
        val ws = runtime.workspaceFlow.value
        val envs = ws.hosts.filter { it.isOnline || runtime.isConnected(it.id) }.map { host ->
            val projects = runtime.frames.projectsForEnvironment(host.id).map {
                ScheduledTaskProjectOption(it.id, host.id, it.title, it.workspaceRoot)
            }
            val models = runtime.frames.usageAndCatalog.availableModels(host.id).mapIndexed { idx, m ->
                ScheduledTaskModelOption(
                    providerName = m.provider,
                    selection = ScheduledTaskModelSelection(m.providerInstanceId ?: m.provider.lowercase(Locale.US), m.id),
                    label = m.label,
                    isDefault = idx == 0,
                )
            }
            ScheduledTaskEnvironmentCatalog(
                environmentId = host.id,
                label = host.name,
                goat2Host = true,
                mobileRoutineCrud = true,
                settingsWrite = true,
                projects = projects,
                models = models,
            )
        }
        val tasks = mutableListOf<ScheduledTaskRecord>()
        for (env in envs) {
            val res = performScopedRpc(env.environmentId, "list_scheduled_tasks", JSONObject())
            if (res is CoreValueResult.Success) {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val arr = root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks") ?: continue
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    if (isAppEventSchedule(obj)) continue
                    tasks.add(parseScheduledTaskRecord(env.environmentId, obj))
                }
            }
        }
        return M4CResult.Success(ScheduledTaskEditorCatalog(environments = envs, tasks = tasks))
    }

    override suspend fun loadScheduledTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
    ): M4CResult<List<ScheduledTaskBranchOption>> {
        val cwd = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.trim()
            ?.takeIf { isAbsoluteWorkspacePath(it) }
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Project workspace path is unavailable."))
        val params = JSONObject().put("cwd", cwd).apply { if (query.isNotBlank()) put("query", query) }
        return when (val res = performScopedRpc(environmentId, LiveGitHostCalls.METHOD_LIST_REFS, params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("listRefs") ?: root
                val arr = payload.optJSONArray("refs") ?: JSONArray()
                val list = buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val r = arr.optJSONObject(i) ?: continue
                        val name = r.optString("name").ifBlank { continue }
                        add(ScheduledTaskBranchOption(name, r.optBoolean("isDefault", false), r.optBoolean("current", false)))
                    }
                }
                M4CResult.Success(list)
            }
        }
    }

    override suspend fun upsertScheduledTask(
        environmentId: String,
        input: ScheduledTaskUpsertRequest,
    ): M4CResult<ScheduledTaskRecord> {
        val isUpdate = !input.id.isNullOrBlank() && input.requireExisting
        if (!isUpdate && input.schedule is ScheduledTaskSchedule.Webhook) {
            return desktopOnlyFailure("Webhook routines can only be created on GOAT Desktop.")
        }
        val method = if (isUpdate) "update_scheduled_task" else "create_scheduled_task"
        val params = JSONObject().apply {
            if (isUpdate) {
                put("scheduledTaskId", input.id)
            } else {
                if (input.projectId.isNotBlank()) put("projectId", input.projectId)
                input.threadId?.takeIf { it.isNotBlank() }?.let { put("boundThreadId", it) }
            }
            input.title.trim().takeIf { it.isNotEmpty() }?.let { put("title", it.take(200)) }
            put("prompt", input.prompt.trim().ifEmpty { input.title.trim().ifEmpty { "Scheduled task" } })
            put("enabled", input.enabled)
            normalizeNotificationPolicy(input.notificationPolicy)?.let { put("notificationPolicy", it) }
            if (!isUpdate || input.schedule !is ScheduledTaskSchedule.Webhook) {
                put("schedule", encodeSchedule(input.schedule))
            }
        }
        return when (val res = performScopedRpc(environmentId, method, params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val obj = root.optJSONObject("scheduledTask") ?: root
                M4CResult.Success(parseScheduledTaskRecord(environmentId, obj, fallback = input))
            }
        }
    }

    override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean): M4CResult<Unit> =
        when (val res = performScopedRpc(environmentId, "update_scheduled_task", JSONObject().put("scheduledTaskId", taskId).put("enabled", enabled))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(Unit)
        }

    override suspend fun runScheduledTaskNow(environmentId: String, taskId: String): M4CResult<Unit> =
        when (val res = performScopedRpc(environmentId, "run_scheduled_task", JSONObject().put("scheduledTaskId", taskId))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(Unit)
        }

    override suspend fun deleteScheduledTask(environmentId: String, taskId: String): M4CResult<Unit> =
        when (val res = performScopedRpc(environmentId, "delete_scheduled_task", JSONObject().put("scheduledTaskId", taskId))) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(Unit)
        }

    override suspend fun updateScheduledTask(
        environmentId: String,
        id: String,
        patch: SettingsTaskPatch,
    ): M4CResult<ScheduledTaskRecord> {
        val params = JSONObject().put("scheduledTaskId", id).apply {
            patch.title?.trim()?.takeIf { it.isNotEmpty() }?.let { put("title", it.take(200)) }
            patch.prompt?.trim()?.takeIf { it.isNotEmpty() }?.let { put("prompt", it) }
            patch.enabled?.let { put("enabled", it) }
            patch.schedule?.takeIf { it !is ScheduledTaskSchedule.Webhook }?.let { put("schedule", encodeSchedule(it)) }
            normalizeNotificationPolicy(patch.notificationPolicy)?.let { put("notificationPolicy", it) }
        }
        if (patch.schedule is ScheduledTaskSchedule.Webhook && params.length() <= 1) {
            return desktopOnlyFailure("Webhook routine schedules can only be edited on GOAT Desktop.")
        }
        return when (val res = performScopedRpc(environmentId, "update_scheduled_task", params)) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                M4CResult.Success(parseScheduledTaskRecord(environmentId, root.optJSONObject("scheduledTask") ?: root))
            }
        }
    }

    override suspend fun rotateScheduledTaskWebhookToken(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskRecord> =
        desktopOnlyFailure("Rotating a webhook URL token is only available on GOAT Desktop. Rotate the signing secret from mobile instead.")

    override suspend fun rotateScheduledTaskWebhookSecret(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskWebhookSecretRotation> =
        when (
            val res = performScopedRpc(
                environmentId,
                "rotate_scheduled_task_webhook_token",
                JSONObject().put("scheduledTaskId", taskId),
            )
        ) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val rotation = root.optJSONObject("scheduledTaskWebhookRotation")
                    ?: root.optJSONObject("scheduledTask")
                    ?: root
                M4CResult.Success(
                    ScheduledTaskWebhookSecretRotation(
                        webhookSecretOnce = rotation.optString("webhookSecretOnce").ifBlank { null },
                        secretAlreadyRevealed = rotation.optBoolean("secretAlreadyRevealed", false),
                    ),
                )
            }
        }

    // ---- Parsers ----

    private fun isAppEventSchedule(obj: JSONObject): Boolean =
        obj.optJSONObject("schedule")?.optString("type")?.equals("app_event", ignoreCase = true) == true

    private fun isAbsoluteWorkspacePath(path: String): Boolean =
        path.startsWith("/") || (path.length >= 3 && path[0].isLetter() && path[1] == ':' && (path[2] == '\\' || path[2] == '/'))

    private fun normalizeNotificationPolicy(raw: String?): String? = when (raw?.trim()) {
        "all_runs", "failed_runs_only", "important_updates" -> raw.trim()
        else -> null
    }

    private fun encodeSchedule(schedule: ScheduledTaskSchedule): JSONObject = when (schedule) {
        is ScheduledTaskSchedule.FixedTime -> JSONObject().apply {
            put("type", "fixed_time")
            put("timeOfDay", schedule.timeOfDay)
            schedule.weekdays?.takeIf { it.isNotEmpty() }?.let { put("weekdays", JSONArray(it)) }
        }
        is ScheduledTaskSchedule.Interval -> JSONObject()
            .put("type", "interval")
            .put("everyMs", schedule.everyMs.coerceAtLeast(60_000L))
        is ScheduledTaskSchedule.Webhook -> JSONObject().apply {
            put("type", "webhook")
            schedule.signature?.let { sig ->
                val header = sig.header.trim()
                if (header.isNotEmpty()) {
                    val sigObj = JSONObject().put("header", header)
                    sig.encoding.trim().takeIf { it.isNotEmpty() }?.let { sigObj.put("encoding", it) }
                    sig.prefix.takeIf { it.isNotEmpty() }?.let { sigObj.put("prefix", it) }
                    put("signature", sigObj)
                }
            }
            schedule.maxDeliveryAgeMinutes?.let { put("maxDeliveryAgeMinutes", it) }
            val replay = schedule.replayKey?.trim()?.takeIf { it.isNotEmpty() }
            val coalesce = schedule.coalesceKey?.trim()?.takeIf { it.isNotEmpty() }
            val window = schedule.coalesceWindowSeconds
            if (replay != null || coalesce != null || window != null) {
                val dedupeObj = JSONObject()
                replay?.let { dedupeObj.put("replayKey", it) }
                coalesce?.let { dedupeObj.put("coalesceKey", it) }
                window?.let { dedupeObj.put("coalesceWindowSeconds", it) }
                put("dedupe", dedupeObj)
            }
            schedule.filters?.let { filters ->
                val arr = JSONArray()
                for (filter in filters) {
                    val fObj = JSONObject()
                        .put("path", filter.path)
                        .put("op", filter.op.id)
                    when (filter) {
                        is WebhookFilterValue.Exists -> Unit
                        is WebhookFilterValue.Text -> fObj.put("value", filter.value)
                        is WebhookFilterValue.InList -> fObj.put("value", JSONArray(filter.values))
                    }
                    arr.put(fObj)
                }
                put("filters", arr)
            }
        }
    }

    private fun parseSchedule(obj: JSONObject?, fallback: ScheduledTaskSchedule?): ScheduledTaskSchedule {
        if (obj == null) return fallback ?: ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5))
        return when (obj.optString("type").lowercase(Locale.US)) {
            "interval" -> ScheduledTaskSchedule.Interval(
                everyMs = obj.optLong("everyMs", 3_600_000L).coerceAtLeast(60_000L),
            )
            "fixed_time" -> {
                val daysArr = obj.optJSONArray("weekdays")
                val weekdays = if (daysArr != null && daysArr.length() > 0) {
                    buildList<Int>(daysArr.length()) {
                        for (i in 0 until daysArr.length()) add(daysArr.optInt(i))
                    }
                } else null
                ScheduledTaskSchedule.FixedTime(
                    timeOfDay = obj.optString("timeOfDay").ifBlank { "09:00" },
                    weekdays = weekdays,
                )
            }
            "webhook" -> {
                val sigObj = obj.optJSONObject("signature")
                val sig = sigObj?.let {
                    WebhookSignatureConfig(
                        header = it.optString("header"),
                        encoding = it.optString("encoding").ifBlank { "hex" },
                        prefix = it.optString("prefix"),
                    )
                }
                val dedupeObj = obj.optJSONObject("dedupe")
                val filtersArr = obj.optJSONArray("filters")
                val filters = if (filtersArr != null && filtersArr.length() > 0) {
                    buildList<WebhookFilterValue>(filtersArr.length()) {
                        for (i in 0 until filtersArr.length()) {
                            val f = filtersArr.optJSONObject(i) ?: continue
                            val path = f.optString("path").ifBlank { continue }
                            val opStr = f.optString("op")
                            when (opStr) {
                                "exists" -> add(WebhookFilterValue.Exists(path))
                                "in" -> {
                                    val valsArr = f.optJSONArray("value") ?: f.optJSONArray("values")
                                    val vals = if (valsArr != null) {
                                        buildList(valsArr.length()) { for (j in 0 until valsArr.length()) add(valsArr.optString(j)) }
                                    } else emptyList()
                                    add(WebhookFilterValue.InList(path, vals))
                                }
                                "not_equals", "notEquals" -> add(WebhookFilterValue.Text(path, WebhookFilterOp.NOT_EQUALS, f.optString("value")))
                                "starts_with", "startsWith" -> add(WebhookFilterValue.Text(path, WebhookFilterOp.STARTS_WITH, f.optString("value")))
                                else -> add(WebhookFilterValue.Text(path, WebhookFilterOp.EQUALS, f.optString("value")))
                            }
                        }
                    }
                } else null
                ScheduledTaskSchedule.Webhook(
                    signature = sig,
                    maxDeliveryAgeMinutes = if (obj.has("maxDeliveryAgeMinutes") && !obj.isNull("maxDeliveryAgeMinutes")) obj.optInt("maxDeliveryAgeMinutes") else null,
                    replayKey = dedupeObj?.optString("replayKey")?.ifBlank { null },
                    coalesceKey = dedupeObj?.optString("coalesceKey")?.ifBlank { null },
                    coalesceWindowSeconds = dedupeObj?.takeIf { it.has("coalesceWindowSeconds") && !it.isNull("coalesceWindowSeconds") }?.optInt("coalesceWindowSeconds"),
                    filters = filters,
                )
            }
            else -> fallback ?: ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5))
        }
    }

    private fun parseScheduledTaskRecord(
        environmentId: String,
        obj: JSONObject,
        fallback: ScheduledTaskUpsertRequest? = null,
    ): ScheduledTaskRecord = ScheduledTaskRecord(
        id = obj.optString("scheduledTaskId").ifBlank { obj.optString("id").ifBlank { fallback?.id ?: "task-${UUID.randomUUID()}" } },
        environmentId = environmentId,
        title = obj.optString("title").ifBlank { fallback?.title.orEmpty() },
        prompt = obj.optString("prompt").ifBlank { fallback?.prompt.orEmpty() },
        enabled = obj.optBoolean("enabled", fallback?.enabled ?: true),
        schedule = parseSchedule(obj.optJSONObject("schedule"), fallback?.schedule),
        projectId = obj.optString("projectId").ifBlank { fallback?.projectId.orEmpty() },
        threadId = obj.optString("boundThreadId").ifBlank { fallback?.threadId },
        webhookUrl = obj.optString("webhookUrl").ifBlank { null },
    )

    private fun parseAccountStatus(root: JSONObject, envId: String): SettingsAccountState {
        val rawStatus = root.optString("status").lowercase(Locale.US)
        val deletionPending = root.optBoolean("deletionPending", false) || rawStatus == "deleting"
        val acctObj = if (!deletionPending) root.optJSONObject("account") else null
        val earlyObj = root.optJSONObject("earlyAccess")
        val tier = earlyObj?.optString("tier").orEmpty().lowercase(Locale.US)
        val plan = when (tier) {
            "ultra" -> SettingsAccountPlan.ULTRA
            "pro" -> SettingsAccountPlan.PRO
            "waitlist" -> SettingsAccountPlan.WAITLIST
            else -> SettingsAccountPlan.FREE
        }
        val hostLabel = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name.orEmpty()
        val signedIn = !deletionPending && (root.optBoolean("authenticated", acctObj != null) || rawStatus == "signed_in")
        val statusError = if (rawStatus == "error") {
            root.optString("error").ifBlank { root.optString("message").ifBlank { "Could not load account status." } }
        } else null
        return SettingsAccountState(
            signedIn = signedIn,
            displayName = acctObj?.optString("displayName").orEmpty().ifBlank { acctObj?.optString("email").orEmpty().ifBlank { "GOAT" } },
            email = acctObj?.optString("email").orEmpty(),
            accountId = acctObj?.optString("accountId").orEmpty(),
            providerLabel = acctObj?.optString("provider").orEmpty().ifBlank { "Google" },
            plan = plan,
            meshBound = root.optBoolean("meshBound", false),
            machineName = hostLabel,
            deletionPending = deletionPending,
            activeRunsCount = root.optInt("activeRunsCount", runtime.workspaceFlow.value.threads.count { it.isRunning }),
            statusLoaded = rawStatus != "error",
            statusError = statusError,
            pendingDeletionEmail = root.optString("pendingDeletionEmail").ifBlank { null },
            pendingDeletionAccountId = root.optString("pendingDeletionAccountId").ifBlank { null },
            deletionHold = root.optBoolean("deletionHold", false),
            hasEarlyAccess = earlyObj?.optBoolean("relayAllowed", true) ?: true,
        )
    }

    private fun parseWebSessions(root: JSONObject): List<SettingsWebSession> {
        val arr = root.optJSONArray("sessions") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val s = arr.optJSONObject(i) ?: continue
                val sid = s.optString("sessionId").ifBlank { continue }
                add(
                    SettingsWebSession(
                        sessionId = sid,
                        origin = s.optString("origin").ifBlank { "Web" },
                        browserLabel = s.optString("browserLabel").ifBlank { null },
                        ipRegion = s.optString("ipRegion").ifBlank { null },
                        connected = s.optBoolean("connected", true),
                        remainingLabel = if (s.optBoolean("connected", true)) "Active" else "Idle",
                    ),
                )
            }
        }
    }

    private fun parseDeletionSteps(arr: JSONArray?): List<SettingsDeletionStep> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                add(
                    SettingsDeletionStep(
                        step = obj.optString("step"),
                        status = obj.optString("status"),
                        detail = obj.optString("detail").ifBlank { null },
                    ),
                )
            }
        }
    }

    private fun parseChannelsResponse(raw: String): List<SettingsChannel>? {
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val payload = root.optJSONObject("botChannel") ?: root
        val arr = payload.optJSONArray("connections") ?: return null
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val c = arr.optJSONObject(i) ?: continue
                val platform = when (c.optString("platform").lowercase(Locale.US)) {
                    "slack" -> SettingsChannelPlatform.SLACK
                    "discord" -> SettingsChannelPlatform.DISCORD
                    "telegram" -> SettingsChannelPlatform.TELEGRAM
                    else -> continue
                }
                val status = when (c.optString("status").lowercase(Locale.US)) {
                    "connected" -> SettingsChannelStatus.CONNECTED
                    "connecting" -> SettingsChannelStatus.CONNECTING
                    "reconnecting" -> SettingsChannelStatus.RECONNECTING
                    "error" -> SettingsChannelStatus.ERROR
                    else -> SettingsChannelStatus.DISABLED
                }
                add(
                    SettingsChannel(
                        platform = platform,
                        connected = status == SettingsChannelStatus.CONNECTED,
                        workspaceLabel = c.optString("displayName").ifBlank {
                            c.optString("workspaceName").ifBlank {
                                c.optString("botHandle").ifBlank { c.optString("label") }
                            }
                        },
                        connectionId = c.optString("connectionId").ifBlank {
                            c.optString("id").ifBlank { platform.name.lowercase(Locale.US) }
                        },
                        status = status,
                        lastError = c.optString("lastError").ifBlank { null },
                    ),
                )
            }
        }
    }

    private fun parseConnectorAccess(raw: String?, enabled: Boolean): SettingsConnectorAccess = when (raw?.trim()?.lowercase(Locale.US)) {
        "off" -> SettingsConnectorAccess.OFF
        "read", "read_only" -> SettingsConnectorAccess.READ
        "read_write", "readwrite" -> SettingsConnectorAccess.READ_WRITE
        else -> if (enabled) SettingsConnectorAccess.READ else SettingsConnectorAccess.OFF
    }

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null || arr.length() == 0) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val s = arr.optString(i)
                if (s.isNotBlank()) add(s)
            }
        }
    }

    private fun parseConnectorsSnapshot(
        root: JSONObject,
        botAccessByConnectorId: Map<String, SettingsConnectorAccess> = emptyMap(),
    ): Triple<List<SettingsConnector>, List<SettingsConnectorApproval>, Map<String, String>> {
        val connArr = root.optJSONArray("connectors") ?: JSONArray()
        val surfaceHashes = LinkedHashMap<String, String>()
        val connectors = buildList(connArr.length()) {
            for (i in 0 until connArr.length()) {
                val c = connArr.optJSONObject(i) ?: continue
                val id = c.optString("id").ifBlank { c.optString("name").ifBlank { continue } }
                val enabled = c.optBoolean("enabled", true)
                val stateStr = c.optString("onboardingState").ifBlank { c.optString("status") }.lowercase(Locale.US)
                val status = when (stateStr) {
                    "pending_approval" -> SettingsConnectorStatus.PENDING_APPROVAL
                    "needs_auth", "needs_sign_in", "auth_in_progress" -> SettingsConnectorStatus.NEEDS_SIGN_IN
                    "needs_reconsent" -> SettingsConnectorStatus.NEEDS_RECONSENT
                    "connected" -> SettingsConnectorStatus.CONNECTED
                    "active" -> SettingsConnectorStatus.ACTIVE
                    "disabled" -> SettingsConnectorStatus.DISABLED
                    else -> if (enabled) SettingsConnectorStatus.CONNECTED else SettingsConnectorStatus.DISABLED
                }
                c.optString("surfaceHash").trim().takeIf { it.isNotEmpty() }?.let { surfaceHashes[id] = it }
                val spec = c.optJSONObject("spec")
                val oauthSupported = spec?.optBoolean("oauth_supported", false) == true ||
                    spec?.optBoolean("oauthSupported", false) == true ||
                    c.optBoolean("oauthSupported", false)
                val explicitAccess = c.optString("access").takeIf { it.isNotBlank() }
                val resolvedAccess = when {
                    explicitAccess != null -> parseConnectorAccess(explicitAccess, enabled)
                    id in botAccessByConnectorId -> botAccessByConnectorId.getValue(id)
                    else -> parseConnectorAccess(null, enabled)
                }
                add(
                    SettingsConnector(
                        id = id,
                        name = c.optString("displayName").ifBlank { c.optString("name").ifBlank { id } },
                        status = status,
                        access = resolvedAccess,
                        enabled = enabled,
                        healthDetail = c.optString("healthDetail").ifBlank { null },
                        oauthSupported = oauthSupported,
                    ),
                )
            }
        }
        val appArr = root.optJSONArray("pendingApprovals") ?: root.optJSONArray("approvals") ?: JSONArray()
        val approvals = buildList(appArr.length()) {
            for (i in 0 until appArr.length()) {
                val a = appArr.optJSONObject(i) ?: continue
                val id = a.optString("approvalId").ifBlank { a.optString("id").ifBlank { continue } }
                val connectorId = a.optString("connectorId")
                val rawKind = a.optString("kind").lowercase(Locale.US)
                val kind = if (rawKind == "draft_to_send") {
                    SettingsConnectorApprovalKind.DRAFT_TO_SEND
                } else {
                    SettingsConnectorApprovalKind.INSTALL
                }
                val origin = a.optJSONObject("origin")
                val name = a.optString("displayName").ifBlank {
                    a.optString("toolName").ifBlank {
                        a.optString("name").ifBlank { connectorId.ifBlank { id } }
                    }
                }
                val recipientTarget = a.optString("recipientOrTarget").ifBlank { null }
                val allowedDomains = parseStringList(a.optJSONArray("allowedDomains")).ifEmpty {
                    listOfNotNull(recipientTarget)
                }
                val bodyPreview = a.optString("bodyPreview").ifBlank { a.optString("argumentsPreview") }
                add(
                    SettingsConnectorApproval(
                        id = id,
                        name = name,
                        kind = kind,
                        approvalHash = a.optString("approvalHash"),
                        connectorId = connectorId,
                        originBotName = origin?.optString("botName")?.ifBlank { null },
                        originRole = origin?.optString("role")?.ifBlank { null },
                        originThreadId = origin?.optString("threadId")?.ifBlank { null },
                        fromLabel = a.optString("fromLabel"),
                        to = parseStringList(a.optJSONArray("to")),
                        cc = parseStringList(a.optJSONArray("cc")),
                        bcc = parseStringList(a.optJSONArray("bcc")),
                        attachmentNames = parseStringList(a.optJSONArray("attachmentNames")),
                        subject = a.optString("subject").ifBlank { a.optString("reason") },
                        bodyPreview = bodyPreview,
                        serverUrl = a.optString("serverUrl").ifBlank { null },
                        command = a.optString("command").ifBlank { null },
                        allowedDomains = allowedDomains,
                        scopes = parseStringList(a.optJSONArray("scopes")),
                        readToolCount = a.optJSONArray("readTools")?.length() ?: 0,
                        writeToolCount = a.optJSONArray("writeTools")?.length() ?: 0,
                        externalSendToolCount = a.optJSONArray("externalSendTools")?.length() ?: 0,
                    ),
                )
            }
        }
        return Triple(connectors, approvals, surfaceHashes)
    }

    private fun parseVoiceCatalog(environmentId: String, raw: String): SettingsVoiceEnvironmentState {
        val root = runCatching { JSONObject(raw) }.getOrNull()
            ?: return SettingsVoiceEnvironmentState(environmentId = environmentId)
        val arr = root.optJSONArray("models") ?: JSONArray()
        val selectedId = root.optString("selectedModelId").ifBlank { null }
        val models = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val m = arr.optJSONObject(i) ?: continue
                val id = m.optString("id").ifBlank { continue }
                add(
                    SettingsVoiceModel(
                        id = id,
                        name = m.optString("name").ifBlank { id },
                        description = m.optString("description"),
                        sizeBytes = m.optLong("sizeBytes", m.optLong("size", 0L)),
                        installed = m.optBoolean("installed", false),
                        selected = m.optBoolean("selected", id == selectedId),
                        linkedFrom = m.optString("linkedFrom").ifBlank { null },
                    ),
                )
            }
        }
        return SettingsVoiceEnvironmentState(
            environmentId = environmentId,
            models = models,
            supportsModelLinking = root.optBoolean("supportsModelLinking", false),
            canManage = true,
            canReadFiles = true,
        )
    }

    private fun extractHttpError(raw: String, fallback: String): String {
        val obj = runCatching { JSONObject(raw) }.getOrNull()
        val message = obj?.optString("message")?.trim()?.takeIf { it.isNotEmpty() && !isGenericDeviceHttpError(it) }
        if (message != null) return message
        val error = obj?.optString("error")?.trim()?.takeIf { it.isNotEmpty() && !isGenericDeviceHttpError(it) }
        return error ?: fallback
    }

    private fun isGenericDeviceHttpError(msg: String): Boolean =
        msg.startsWith("Device request failed (HTTP ", ignoreCase = true) ||
            msg.contains("does not expose device previews", ignoreCase = true)

    companion object {
        private const val CANONICAL_MAIN_BOT_ID = "goat"
        private val HTTP_STATUS_REGEX = Regex("""HTTP (\d{3})""")
        private val CONNECTOR_MOBILE_SCHEMES = setOf(
            "goat2",
            "goat2-dev",
            "goat2-preview",
            "goat2-native",
            "goat2-native-dev",
        )

        /**
         * Canonical `ClientFrame` methods in `crates/goat2-contracts` that accept an optional
         * `"machine"` routing object. Closed frames (scheduled tasks, project CRUD, appearance,
         * client settings, fleet updates, pool_primary_set) forbid unknown fields and MUST NOT
         * receive an injected `"machine"` property. Strictly `LocalUiOnly` frames (`patch_mcp_server`,
         * `set_machine_enabled`, `update_provider`) are never dispatched from mobile.
         */
        private val MACHINE_ROUTABLE_RPCS = setOf(
            "update_settings",
            "update_bot",
            "archive_bot",
            "restore_bot",
            "reset_bot_memory",
            "list_bots",
            "clear_session",
            "memory_list_files",
            "memory_read_file",
            "memory_write_file",
            "memory_remove_file",
            "memory_forget",
            "bot_channel",
            "slack_channel",
            "archive_thread",
            "delete_thread",
            "refresh_providers",
            "list_refs",
        )

        internal fun defaultVersionLabel(): String {
            val name = BuildConfig.VERSION_NAME.trim().ifEmpty { "0.0.0" }
            val code = BuildConfig.VERSION_CODE
            return if (code > 0) "$name ($code)" else name
        }
    }
}
