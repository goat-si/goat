package si.goat.mobile.core

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.EnvironmentDetailData
import si.goat.mobile.features.settingssuite.EnvironmentProviderInfo
import si.goat.mobile.features.settingssuite.MemoryRemovedBackup
import si.goat.mobile.features.settingssuite.MemoryUndoResult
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
import si.goat.mobile.features.settingssuite.SettingsAccountPlan
import si.goat.mobile.features.settingssuite.SettingsAccountState
import si.goat.mobile.features.settingssuite.SettingsAgentAlertScope
import si.goat.mobile.features.settingssuite.SettingsControlIds
import si.goat.mobile.features.settingssuite.SettingsEnvironment
import si.goat.mobile.features.settingssuite.SettingsEnvironmentKind
import si.goat.mobile.features.settingssuite.SettingsMachine
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsNotificationPermission
import si.goat.mobile.features.settingssuite.SettingsScheduledTask
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsTaskPatch
import si.goat.mobile.features.settingssuite.WorktreeCleanupPatch
import java.util.UUID

/**
 * Live [SettingsSuiteService] backed by canonical GOAT 2 host RPCs (`update_settings`,
 * `client_settings_get`, `client_settings_update`, `update_appearance`, `list_scheduled_tasks`,
 * `create_scheduled_task`, `update_scheduled_task`, `delete_scheduled_task`, `run_scheduled_task`,
 * `set_machine_enabled`, `respond_worktree_cleanup_preview`, `fleet_update_check`,
 * `fleet_update_apply`, `refresh_providers`, `update_provider`, `delete_thread`, `memory_*`, etc.).
 */
internal class LiveSettingsSuiteService(
    private val runtime: LiveGoatCoreClientRuntime,
    private val reconnectHost: suspend (String) -> CoreActionResult,
    private val removeHost: suspend (String) -> CoreActionResult,
    private val switchActiveHost: suspend (String) -> CoreActionResult,
) : SettingsSuiteService {

    private val localPreferencesLock = Any()
    private val localToggles = LinkedHashMap<String, Boolean>()
    private val localChoices = LinkedHashMap<String, Int>()
    private val localSteps = LinkedHashMap<String, Int>()
    private val localTexts = LinkedHashMap<String, String>()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun buildSnapshot(tasks: List<SettingsScheduledTask> = emptyList()): SettingsSuiteSnapshot {
        val ws = runtime.workspaceFlow.value
        val envs = ws.hosts.map { host ->
            SettingsEnvironment(
                id = host.id,
                label = host.name,
                kind = SettingsEnvironmentKind.GOAT2,
                displayUrl = host.endpointSummary.ifBlank { null },
                connected = host.isOnline || runtime.isConnected(host.id),
                mobileRoutineCrud = true,
                settingsWrite = true,
                canOperateRoutines = true,
                canToggleRoutines = true,
            )
        }
        val machines = ws.hosts.map { host ->
            SettingsMachine(
                id = host.id,
                label = host.name,
                isHub = host.isActive,
                online = host.isOnline || runtime.isConnected(host.id),
                displayUrl = host.endpointSummary.ifBlank { null },
                connectionState = if (host.isOnline || runtime.isConnected(host.id)) "connected" else "offline",
            )
        }
        return SettingsSuiteSnapshot(
            environments = envs,
            account = SettingsAccountState(
                signedIn = ws.hosts.isNotEmpty(),
                displayName = ws.activeEnvironmentName ?: "GOAT",
                email = "",
                accountId = runtime.activeEnvironmentId.orEmpty(),
                providerLabel = "Paired Host",
                plan = SettingsAccountPlan.FREE,
                meshBound = ws.hosts.isNotEmpty(),
                machineName = ws.activeEnvironmentName.orEmpty(),
                deletionPending = false,
                activeRunsCount = ws.threads.count { it.isRunning },
            ),
            machines = machines,
            scheduledTasks = tasks,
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
        val envId = runtime.activeEnvironmentId
        val tasks = mutableListOf<SettingsScheduledTask>()
        if (envId != null && runtime.isConnected(envId)) {
            val res = runtime.performCanonicalRpc(envId, "list_scheduled_tasks", JSONObject(), freshCid())
            if (res is CoreValueResult.Success) {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val arr = root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val t = arr.optJSONObject(i) ?: continue
                        tasks.add(
                            SettingsScheduledTask(
                                id = t.optString("id"),
                                title = t.optString("title").ifBlank { t.optString("prompt").take(40) },
                                scheduleLabel = t.optString("scheduleLabel").ifBlank { "Scheduled" },
                                enabled = t.optBoolean("enabled", true),
                            ),
                        )
                    }
                }
            }
        }
        return M4CResult.Success(buildSnapshot(tasks))
    }

    override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
        val envId = runtime.activeEnvironmentId
        val hostCall: Pair<String, JSONObject>? = when (mutation) {
            is SettingsMutation.Toggle -> when (mutation.id) {
                SettingsControlIds.THREAD_RESUME_LIMITS ->
                    "update_settings" to JSONObject().put("autoResumeLimitedThreads", mutation.value)
                SettingsControlIds.THREAD_SNOOZE ->
                    "update_settings" to JSONObject().put("snoozeLimitedThreads", mutation.value)
                SettingsControlIds.THREAD_AUTO_SETTLE_MERGED ->
                    "update_settings" to JSONObject().put("sidebarAutoSettleOnMerge", mutation.value)
                SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS ->
                    "update_settings" to JSONObject().put("promptSuggestions", mutation.value)
                SettingsControlIds.NOTIFICATIONS_BOT_ALERTS ->
                    "update_settings" to JSONObject().put("goatBotAlerts", if (mutation.value) "needs_you" else "off")
                SettingsControlIds.NOTIFICATIONS_NEEDS_YOU ->
                    "update_settings" to JSONObject().put("notifications", JSONObject().put("muteExemptNeedsYou", mutation.value))
                SettingsControlIds.NOTIFICATIONS_ONLY_AWAY ->
                    "update_settings" to JSONObject().put("notifications", JSONObject().put("phoneOnlyWhenAway", mutation.value))
                SettingsControlIds.SERVER_AWAKE ->
                    "update_settings" to JSONObject().put("keepAwakeWhileAgentsWork", mutation.value)
                SettingsControlIds.SERVER_UPDATES ->
                    "update_settings" to JSONObject().put("automaticServerUpdates", mutation.value)
                else -> {
                    synchronized(localPreferencesLock) { localToggles[mutation.id] = mutation.value }
                    null
                }
            }
            is SettingsMutation.Choose -> {
                synchronized(localPreferencesLock) { localChoices[mutation.id] = mutation.index }
                null
            }
            is SettingsMutation.Step -> {
                synchronized(localPreferencesLock) { localSteps[mutation.id] = mutation.value }
                null
            }
            is SettingsMutation.SubmitText -> {
                synchronized(localPreferencesLock) { localTexts[mutation.id] = mutation.text }
                null
            }
            is SettingsMutation.Act -> when (mutation.id) {
                SettingsControlIds.APPEARANCE_AGENT_RESET ->
                    "update_appearance" to JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault"))
                else -> null
            }
            is SettingsMutation.RunConfirmed ->
                "run_storage_cleanup" to JSONObject()
            is SettingsMutation.UpdateBotProfile ->
                "update_bot" to JSONObject().put("botId", "goat-bot").put("name", mutation.name).put("purpose", mutation.purpose)
            is SettingsMutation.SelectBotModel ->
                "update_bot" to JSONObject().put("botId", "goat-bot")
                    .put("defaultModelSelection", JSONObject().put("instanceId", mutation.provider).put("model", mutation.model))
            is SettingsMutation.AddBackupModel ->
                "update_bot" to JSONObject().put("botId", "goat-bot")
                    .put(
                        "approvedFallbacks",
                        JSONArray().put(
                            JSONObject().put(
                                "selection",
                                JSONObject().put("instanceId", mutation.provider).put("model", mutation.model),
                            ),
                        ),
                    )
            is SettingsMutation.RemoveBackupModel ->
                "update_bot" to JSONObject().put("botId", "goat-bot").put("approvedFallbacks", JSONArray())
            is SettingsMutation.SetConnectorAccess ->
                "patch_mcp_server" to JSONObject().put("name", mutation.connectorId).put("enabled", mutation.access.name != "OFF")
            is SettingsMutation.RenameProject ->
                "update_project" to JSONObject().put("projectId", mutation.projectKey).put("title", mutation.name)
            is SettingsMutation.SetProjectPinned ->
                "update_project" to JSONObject().put("projectId", mutation.projectKey).put("pinned", mutation.pinned)
            is SettingsMutation.SetProjectArchived ->
                "update_project" to JSONObject().put("projectId", mutation.projectKey).put("archived", mutation.archived)
        }
        if (hostCall == null) return loadSnapshot()
        val (method, params) = hostCall
        return when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Account deletion requires a signed-in GOAT Cloud session."))

    override suspend fun revokeWebSession(sessionId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Web session revocation requires a signed-in GOAT Cloud session."))

    override suspend fun revokeAllWebSessions(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Web session revocation requires a signed-in GOAT Cloud session."))

    override suspend fun setChecklistDismissed(dismissed: Boolean): M4CResult<SettingsSuiteSnapshot> {
        synchronized(localPreferencesLock) { localToggles["onboarding.checklistDismissed"] = dismissed }
        if (dismissed) {
            val now = LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs())
            val params = JSONObject().put("patch", JSONObject().put("onboardingCompletedAt", now))
            val res = runtime.performCanonicalRpc(runtime.activeEnvironmentId, "client_settings_update", params, freshCid())
            if (res is CoreValueResult.Failure) return res.toM4c()
        }
        return loadSnapshot()
    }

    override suspend fun resetChecklistProgress(): M4CResult<SettingsSuiteSnapshot> {
        synchronized(localPreferencesLock) { localToggles["onboarding.checklistDismissed"] = false }
        val now = LiveGoatCoreClientProjections.formatRfc3339Utc(runtime.clockMs())
        val params = JSONObject().put("patch", JSONObject().put("onboardingStartedAt", now))
        return when (val res = runtime.performCanonicalRpc(runtime.activeEnvironmentId, "client_settings_update", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun reconnectMachine(machineId: String): M4CResult<SettingsSuiteSnapshot> {
        reconnectHost(machineId).toM4cFailureOrNull()?.let { return it }
        return loadSnapshot()
    }

    override suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> = loadSnapshot()

    override suspend fun resetHostAppearance(): M4CResult<SettingsSuiteSnapshot> =
        when (
            val res = runtime.performCanonicalRpc(
                runtime.activeEnvironmentId,
                "update_appearance",
                JSONObject().put("themeAction", JSONObject().put("kind", "resetToDefault")),
                freshCid(),
            )
        ) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }

    override suspend fun requestNotificationPermission(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Success(
            buildSnapshot().let { snap ->
                snap.copy(notifications = snap.notifications.copy(permission = SettingsNotificationPermission.ENABLED))
            },
        )

    override suspend fun sendTestNotification(): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Local test notification dispatch is not attached."))

    override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
        val params = JSONObject().put("notifications", JSONObject().put("agentScope", scope.wire))
        return when (val res = runtime.performCanonicalRpc(runtime.activeEnvironmentId, "update_settings", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun loadVoiceModels(environmentId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Host voice model management is not supported on this host."))

    override suspend fun downloadVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Host voice model management is not supported on this host."))

    override suspend fun selectVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Host voice model management is not supported on this host."))

    override suspend fun removeVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Host voice model management is not supported on this host."))

    override suspend fun linkVoiceModels(environmentId: String, path: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.ValidationFailed("Host voice model management is not supported on this host."))

    override suspend fun deleteArchivedThread(environmentId: String, threadId: String): M4CResult<SettingsSuiteSnapshot> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        return when (val res = runtime.performCanonicalRpc(environmentId, "delete_thread", JSONObject().put("threadId", rawTid), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> loadSnapshot()
        }
    }

    override suspend fun removeMemoryWithUndo(
        environmentId: String,
        memoryId: String,
    ): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> {
        val readRes = runtime.performCanonicalRpc(environmentId, "memory_read_file", JSONObject().put("path", memoryId), freshCid())
        val content = (readRes as? CoreValueResult.Success)?.let {
            runCatching {
                val root = JSONObject(it.value)
                (root.optJSONObject("memoryFile") ?: root).optString("content")
            }.getOrDefault("")
        }.orEmpty()
        return when (val rmRes = runtime.performCanonicalRpc(environmentId, "memory_remove_file", JSONObject().put("path", memoryId), freshCid())) {
            is CoreValueResult.Failure -> rmRes.toM4c()
            is CoreValueResult.Success -> {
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
        return when (val res = runtime.performCanonicalRpc(environmentId, "memory_write_file", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(buildSnapshot() to MemoryUndoResult.RESTORED)
        }
    }

    override suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> {
        val host = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == environmentId }
            ?: return M4CResult.Success(null)
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId)
        val providers = models.groupBy { it.providerInstanceId ?: it.provider }.map { (inst, list) ->
            EnvironmentProviderInfo(
                instanceId = inst,
                driver = list.first().provider.lowercase(),
                displayName = list.first().provider,
                enabled = true,
                installed = true,
            )
        }
        return M4CResult.Success(
            EnvironmentDetailData(
                environmentId = host.id,
                label = host.name,
                displayUrl = host.endpointSummary.ifBlank { null },
                connected = host.isOnline || runtime.isConnected(host.id),
                enabled = true,
                providers = providers,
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

    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): M4CResult<EnvironmentDetailData> {
        val params = JSONObject().put("machine", runtime.machineRefJson(environmentId)).put("enabled", enabled)
        return when (val res = runtime.performCanonicalRpc(environmentId, "set_machine_enabled", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it.copy(enabled = enabled)) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }
    }

    override suspend fun removeEnvironment(environmentId: String): M4CResult<Unit> =
        when (val res = removeHost(environmentId)) {
            CoreActionResult.Accepted -> M4CResult.Success(Unit)
            is CoreActionResult.QueuedOffline -> M4CResult.Success(Unit)
            is CoreActionResult.Unavailable -> M4CResult.Failure(M4CServiceError.Offline(res.reason))
            is CoreActionResult.Rejected -> M4CResult.Failure(M4CServiceError.ValidationFailed(res.message))
        }

    override suspend fun updateWorktreeCleanup(
        environmentId: String,
        patch: WorktreeCleanupPatch,
    ): M4CResult<EnvironmentDetailData> {
        val wc = JSONObject().apply {
            if (patch.hasWorktreeKeepRecent) put("worktreeKeepRecent", patch.worktreeKeepRecent ?: JSONObject.NULL)
            if (patch.hasWorktreeAfterDays) put("worktreeAfterDays", patch.worktreeAfterDays ?: JSONObject.NULL)
            patch.worktreeOnArchive?.let { put("worktreeOnArchive", it) }
            patch.worktreeSnapshotChanges?.let { put("worktreeSnapshotChanges", it) }
            if (patch.hasWorktreeSnapshotDays) put("worktreeSnapshotDays", patch.worktreeSnapshotDays ?: JSONObject.NULL)
            patch.worktreeCleanupPreview?.let { put("worktreeCleanupPreview", it) }
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, "update_settings", JSONObject().put("storageCleanup", wc), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }
    }

    override suspend fun respondWorktreeCleanupPreview(
        environmentId: String,
        previewId: String,
        response: String,
    ): M4CResult<EnvironmentDetailData> {
        val params = JSONObject().put("previewId", previewId).put("response", response)
        return when (val res = runtime.performCanonicalRpc(environmentId, "respond_worktree_cleanup_preview", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }
    }

    override suspend fun checkEnvironmentUpdate(environmentId: String): M4CResult<String?> =
        when (val res = runtime.performCanonicalRpc(environmentId, "fleet_update_check", JSONObject().put("force", true), freshCid())) {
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
                            if (!entry.optBoolean("updateAvailable", false)) continue
                            val avail = if (entry.isNull("availableVersion")) "" else entry.optString("availableVersion", "").trim()
                            if (avail.isEmpty()) continue
                            val entryId = if (entry.isNull("id")) "" else entry.optString("id", "").trim()
                            val nodeId = if (entry.isNull("nodeId")) "" else entry.optString("nodeId", "").trim()
                            if (entry.optBoolean("isLocal", false) || entryId == environmentId || nodeId == environmentId) {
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

    override suspend fun updateEnvironmentServer(
        environmentId: String,
        targetVersion: String,
    ): M4CResult<EnvironmentDetailData> {
        val params = JSONObject().put("serverIds", JSONArray().put(environmentId))
        return when (val res = runtime.performCanonicalRpc(environmentId, "fleet_update_apply", params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }
    }

    override suspend fun refreshEnvironmentProviders(environmentId: String): M4CResult<EnvironmentDetailData> =
        when (val res = runtime.performCanonicalRpc(environmentId, "refresh_providers", JSONObject().put("refreshModels", true), freshCid())) {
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
        when (val res = runtime.performCanonicalRpc(environmentId, "update_provider", JSONObject().put("instanceId", instanceId), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> when (val detail = loadEnvironmentDetail(environmentId)) {
                is M4CResult.Failure -> detail
                is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) }
                    ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
            }
        }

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
                    selection = ScheduledTaskModelSelection(m.providerInstanceId ?: m.provider.lowercase(), m.id),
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
            val res = runtime.performCanonicalRpc(env.environmentId, "list_scheduled_tasks", JSONObject(), freshCid())
            if (res is CoreValueResult.Success) {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val arr = root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks") ?: continue
                for (i in 0 until arr.length()) {
                    arr.optJSONObject(i)?.let { tasks.add(parseScheduledTaskRecord(env.environmentId, it)) }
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
            .firstOrNull { it.id == projectId }?.workspaceRoot?.ifBlank { "." } ?: "."
        val params = JSONObject().put("cwd", cwd).apply { if (query.isNotBlank()) put("query", query) }
        return when (val res = runtime.performCanonicalRpc(environmentId, LiveGitHostCalls.METHOD_LIST_REFS, params, freshCid())) {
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
        val method = if (isUpdate) "update_scheduled_task" else "create_scheduled_task"
        val params = JSONObject().apply {
            if (isUpdate) put("scheduledTaskId", input.id)
            input.title.trim().takeIf { it.isNotEmpty() }?.let { put("title", it.take(200)) }
            put("prompt", input.prompt.trim().ifEmpty { input.title.trim().ifEmpty { "Scheduled task" } })
            put("enabled", input.enabled)
            if (input.projectId.isNotBlank()) put("projectId", input.projectId)
            input.threadId?.takeIf { it.isNotBlank() }?.let { put("boundThreadId", it) }
            normalizeNotificationPolicy(input.notificationPolicy)?.let { put("notificationPolicy", it) }
            put("schedule", encodeSchedule(input.schedule))
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, method, params, freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val obj = root.optJSONObject("scheduledTask") ?: root
                M4CResult.Success(parseScheduledTaskRecord(environmentId, obj, fallback = input))
            }
        }
    }

    override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean): M4CResult<Unit> =
        when (val res = runtime.performCanonicalRpc(environmentId, "update_scheduled_task", JSONObject().put("scheduledTaskId", taskId).put("enabled", enabled), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(Unit)
        }

    override suspend fun runScheduledTaskNow(environmentId: String, taskId: String): M4CResult<Unit> =
        when (val res = runtime.performCanonicalRpc(environmentId, "run_scheduled_task", JSONObject().put("scheduledTaskId", taskId), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> M4CResult.Success(Unit)
        }

    override suspend fun deleteScheduledTask(environmentId: String, taskId: String): M4CResult<Unit> =
        when (val res = runtime.performCanonicalRpc(environmentId, "delete_scheduled_task", JSONObject().put("scheduledTaskId", taskId), freshCid())) {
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
            patch.schedule?.let { put("schedule", encodeSchedule(it)) }
            normalizeNotificationPolicy(patch.notificationPolicy)?.let { put("notificationPolicy", it) }
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, "update_scheduled_task", params, freshCid())) {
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
        when (val res = runtime.performCanonicalRpc(environmentId, "rotate_webhook_token", JSONObject().put("scheduledTaskId", taskId), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                M4CResult.Success(parseScheduledTaskRecord(environmentId, root.optJSONObject("scheduledTask") ?: root))
            }
        }

    override suspend fun rotateScheduledTaskWebhookSecret(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskWebhookSecretRotation> =
        when (val res = runtime.performCanonicalRpc(environmentId, "rotate_webhook_token", JSONObject().put("scheduledTaskId", taskId), freshCid())) {
            is CoreValueResult.Failure -> res.toM4c()
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val obj = root.optJSONObject("scheduledTask") ?: root
                M4CResult.Success(
                    ScheduledTaskWebhookSecretRotation(
                        webhookSecretOnce = obj.optString("webhookSecretOnce").ifBlank { null },
                        secretAlreadyRevealed = obj.optBoolean("secretAlreadyRevealed", false),
                    ),
                )
            }
        }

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
        is ScheduledTaskSchedule.Webhook -> JSONObject().put("type", "webhook")
    }

    private fun parseScheduledTaskRecord(
        environmentId: String,
        obj: JSONObject,
        fallback: ScheduledTaskUpsertRequest? = null,
    ): ScheduledTaskRecord = ScheduledTaskRecord(
        id = obj.optString("id").ifBlank { obj.optString("scheduledTaskId").ifBlank { fallback?.id ?: "task-${UUID.randomUUID()}" } },
        environmentId = environmentId,
        title = obj.optString("title").ifBlank { fallback?.title.orEmpty() },
        prompt = obj.optString("prompt").ifBlank { fallback?.prompt.orEmpty() },
        enabled = obj.optBoolean("enabled", fallback?.enabled ?: true),
        schedule = fallback?.schedule ?: ScheduledTaskSchedule.FixedTime("09:00", listOf(1, 2, 3, 4, 5)),
        projectId = obj.optString("projectId").ifBlank { fallback?.projectId.orEmpty() },
        threadId = obj.optString("boundThreadId").ifBlank { fallback?.threadId },
        webhookUrl = obj.optString("webhookUrl").ifBlank { null },
    )
}
