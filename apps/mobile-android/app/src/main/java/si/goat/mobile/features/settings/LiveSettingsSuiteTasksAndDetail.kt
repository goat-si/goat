package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.settings.machines.EnvironmentCapabilities
import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.machines.EnvironmentDetailSummary
import si.goat.mobile.features.settings.machines.EnvironmentDirectAddress
import si.goat.mobile.features.settings.machines.EnvironmentDirectConnectionState
import si.goat.mobile.features.settings.machines.EnvironmentDirectMode
import si.goat.mobile.features.settings.machines.EnvironmentProviderInfo
import si.goat.mobile.features.settings.machines.WorktreeCleanupSettings
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskBranchOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEnvironmentCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskProjectOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskThreadMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWebhookSecretRotation
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.scheduledtasks.TEAM_REDACTION
import java.util.Locale
import java.util.TimeZone

internal fun LiveSettingsSuiteService.loadEnvironmentDetailImpl(environmentId: String): M4CResult<EnvironmentDetailData?> {
    val ws = runtime.workspaceFlow.value
    val host = ws.hosts.firstOrNull { it.id == environmentId } ?: return M4CResult.Success(null)
    val connected = host.isOnline || runtime.isConnected(host.id)
    val hostSettings = runtime.frames.hostSettingsFor(environmentId)
    val hostStatus = runtime.frames.fleetState.hostStatus(environmentId)
    val meta = cachedServerMetaByEnv[environmentId]
    val providers = runtime.frames.usageAndCatalog.availableModels(environmentId)
        .groupBy { it.providerInstanceId ?: it.provider }
        .map { (inst, list) -> EnvironmentProviderInfo(inst, list.first().provider.lowercase(Locale.US), list.first().provider, true, true, "available", "ready") }
    val currentHub = ws.hosts.firstOrNull { it.isActive }?.let { hub ->
        val hubEnabled = pairedHostLookup(hub.id)?.isEnabled ?: machineEnabledOverrides[hub.id] ?: true
        EnvironmentDetailSummary(hub.id, hub.name, hub.isOnline || runtime.isConnected(hub.id), hubEnabled)
    }
    val memoryReachable = runtime.frames.phoneCapabilities.value[environmentId]?.supportsHostMemory
        ?: (runtime.frames.hostSupportsCapability(environmentId, "host_memory") || runtime.frames.memoryStatusFor(environmentId) != null || connected)
    val cleanupJson = hostSettings?.optJSONObject("worktreeCleanup") ?: hostSettings?.optJSONObject("storageCleanup")
    val worktreeCleanup = if (cleanupJson != null) {
        WorktreeCleanupSettings(
            worktreeKeepRecent = if (cleanupJson.has("worktreeKeepRecent") && !cleanupJson.isNull("worktreeKeepRecent")) cleanupJson.optInt("worktreeKeepRecent") else null,
            worktreeAfterDays = if (cleanupJson.has("worktreeAfterDays") && !cleanupJson.isNull("worktreeAfterDays")) cleanupJson.optInt("worktreeAfterDays") else 14,
            worktreeOnArchive = cleanupJson.optBoolean("worktreeOnArchive", true),
            worktreeSnapshotChanges = cleanupJson.optBoolean("worktreeSnapshotChanges", true),
            worktreeSnapshotDays = if (cleanupJson.has("worktreeSnapshotDays") && !cleanupJson.isNull("worktreeSnapshotDays")) cleanupJson.optInt("worktreeSnapshotDays") else 30,
            worktreeCleanupPreview = cleanupJson.optBoolean("worktreeCleanupPreview", true),
        )
    } else WorktreeCleanupSettings()
    val persisted = pairedHostLookup(environmentId)
    val manualSet = persisted?.manualDirect?.mapTo(HashSet()) { it.lowercase(Locale.US) }.orEmpty()
    val savedAddresses = persisted?.direct.orEmpty().map { addr ->
        val networkLabel = when {
            addr.contains(".ts.net", ignoreCase = true) -> "MagicDNS"
            addr.startsWith("100.") -> "Tailnet"
            else -> "LAN"
        }
        EnvironmentDirectAddress(
            address = addr,
            networkLabel = networkLabel,
            addedOnPhone = addr.lowercase(Locale.US) in manualSet,
        )
    }
    val displayUrl = persisted?.direct?.firstOrNull()?.takeIf { it.isNotBlank() }
        ?: persisted?.relays?.firstOrNull()?.takeIf { it.isNotBlank() }
        ?: host.endpointSummary.ifBlank { null }
    val directActive = connected && runtime.isObservedDirectPath(environmentId)
    val causeCode = when {
        directActive -> null
        !connected -> "offline"
        savedAddresses.isEmpty() -> "no_direct_addresses"
        else -> "relay_active"
    }
    val directMode = when (hostSettings?.optNullableString("directMode")?.lowercase(Locale.ROOT)) {
        "off" -> EnvironmentDirectMode.OFF
        "tailnet" -> EnvironmentDirectMode.TAILNET
        "lan" -> EnvironmentDirectMode.LAN_AND_TAILNET
        null -> if (
            hostSettings != null &&
            hostSettings.has("lanConnections") &&
            !hostSettings.isNull("lanConnections") &&
            !hostSettings.optBoolean("lanConnections", true)
        ) {
            EnvironmentDirectMode.OFF
        } else {
            EnvironmentDirectMode.LAN_AND_TAILNET
        }
        else -> EnvironmentDirectMode.LAN_AND_TAILNET
    }
    val listenerAddress = hostSettings?.optNullableString("listenerAddress")
    val listenerError = hostSettings?.optNullableString("listenerError")
    val serverVersion = meta?.serverVersion ?: hostSettings?.optNullableString("hostVersion")
        ?: hostStatus?.takeIf { it.contractsVersion > 0 }?.let { "contracts v${it.contractsVersion}" } ?: ""
    return M4CResult.Success(
        EnvironmentDetailData(
            environmentId = host.id, label = persisted?.label?.takeIf { it.isNotBlank() } ?: host.name, displayUrl = displayUrl,
            connected = connected, enabled = persisted?.isEnabled ?: machineEnabledOverrides[host.id] ?: true,
            connectUnavailable = false, machineKind = meta?.platform,
            localEnvironmentCount = ws.hosts.size, currentHub = currentHub,
            // phone_policy.rs:34 allows local fleet_update_check (`orchestration:read`), while
            // worktree_cleanup, update_provider, and fleet_update_apply remain strictly LocalUiOnly.
            canMaintain = connected, canManageProviders = false, canUpdateSettings = false,
            memoryReachable = memoryReachable, serverVersion = serverVersion,
            capabilities = EnvironmentCapabilities(false, "desktop-managed", false, false),
            worktreeCleanup = worktreeCleanup, providers = providers,
            directConnection = EnvironmentDirectConnectionState(
                activePath = if (directActive) "Direct" else "Relay",
                causeCode = causeCode,
                relays = persisted?.relays.orEmpty(),
                directMode = directMode,
                listenerError = listenerError,
                listenerAddress = listenerAddress,
                savedAddresses = savedAddresses,
            ),
        ),
    )
}

internal suspend fun LiveSettingsSuiteService.setEnvironmentEnabledImpl(
    environmentId: String,
    enabled: Boolean,
): M4CResult<EnvironmentDetailData> {
    val result = LiveGoatCoreClientHostConnector.setHostEnabledForRuntime(runtime, environmentId, enabled)
    val persistedMatches = pairedHostLookup(environmentId)?.isEnabled == enabled
    if (result is CoreActionResult.Unavailable && enabled && persistedMatches) {
        // Enablement persisted on disk; synchronous redial failed (e.g. offline or missing key).
        // Sync overrides and reload detail so UI reflects enabled=true, connected=false honestly.
        machineEnabledOverrides[environmentId] = true
        return reloadEnvironmentDetailOrNotFound(environmentId)
    }
    result.toM4cFailureOrNull()?.let { return it }
    machineEnabledOverrides[environmentId] = enabled
    return reloadEnvironmentDetailOrNotFound(environmentId)
}

internal suspend fun LiveSettingsSuiteService.reloadEnvironmentDetailOrNotFound(environmentId: String): M4CResult<EnvironmentDetailData> =
    when (val detail = loadEnvironmentDetailImpl(environmentId)) {
        is M4CResult.Failure -> detail
        is M4CResult.Success -> detail.value?.let { M4CResult.Success(it) } ?: M4CResult.Failure(M4CServiceError.NotFound("Environment"))
    }

internal suspend fun LiveSettingsSuiteService.checkEnvironmentUpdateImpl(environmentId: String): M4CResult<String?> {
    val frame = runCatching {
        settingsStore.buildFleetUpdateCheck(freshCid(), freshCid(), includeRuntimes = null, force = true, hosts = listOf("local"))
    }.getOrElse { return M4CResult.Failure(M4CServiceError.ValidationFailed(it.message ?: "Invalid fleet update check request.")) }
    return rpcOrFail(environmentId, frame.frameType, JSONObject().put("hosts", JSONArray().put("local")).put("force", true)) { raw ->
        runCatching { settingsStore.hydrateSectionJson(environmentId, RustSettingsSection.FLEET_UPDATE, raw) }
        val ver = runCatching {
            val root = JSONObject(raw)
            val payload = root.optJSONObject("fleetUpdateCheck") ?: root
            var candidate: String? = null
            var firstAvailable: String? = null
            payload.optJSONArray("appAndServers").mapObjects { entry ->
                val isMatch = entry.optBoolean("isLocal", false) || entry.optNullableString("id") == environmentId || entry.optNullableString("nodeId") == environmentId
                if (isMatch) {
                    cachedServerMetaByEnv[environmentId] = LiveSettingsSuiteService.CachedServerMeta(
                        serverVersion = entry.optNullableString("currentVersion") ?: cachedServerMetaByEnv[environmentId]?.serverVersion,
                        platform = entry.optNullableString("platform") ?: cachedServerMetaByEnv[environmentId]?.platform,
                        availableVersion = entry.optNullableString("availableVersion"),
                    )
                }
                if (entry.optBoolean("updateAvailable", false)) {
                    entry.optNullableString("availableVersion")?.let { avail ->
                        if (isMatch && candidate == null) candidate = avail
                        if (firstAvailable == null) firstAvailable = avail
                    }
                }
                Unit
            }
            candidate ?: firstAvailable ?: payload.optNullableString("targetVersion")
        }.getOrNull()
        M4CResult.Success(ver)
    }
}

internal suspend fun LiveSettingsSuiteService.loadScheduledTaskEditorDataImpl(): M4CResult<ScheduledTaskEditorCatalog> {
    val envs = runtime.workspaceFlow.value.hosts.filter { it.isOnline || runtime.isConnected(it.id) }.map { host ->
        val hostSettings = runtime.frames.hostSettingsFor(host.id)
        val timeZone = hostSettings?.optNullableString("timeZone") ?: TimeZone.getDefault().id
        ScheduledTaskEnvironmentCatalog(
            environmentId = host.id, label = host.name, timeZone = timeZone, goat2Host = true, mobileRoutineCrud = true, settingsWrite = true,
            projects = runtime.frames.projectsForEnvironment(host.id).map { ScheduledTaskProjectOption(it.id, host.id, it.title, it.workspaceRoot) },
            models = runtime.frames.usageAndCatalog.availableModels(host.id).mapIndexed { idx, m ->
                ScheduledTaskModelOption(m.provider, ScheduledTaskModelSelection(m.providerInstanceId ?: m.provider.lowercase(Locale.US), m.id), m.label, idx == 0)
            },
        )
    }
    val tasks = mutableListOf<ScheduledTaskRecord>()
    for (env in envs) {
        val res = performScopedRpc(env.environmentId, "list_scheduled_tasks", JSONObject())
        if (res is CoreValueResult.Success) {
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            (root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks")).mapObjects { obj ->
                if (!LiveSettingsSuiteParsers.isAppEventSchedule(obj)) tasks.add(LiveSettingsSuiteParsers.parseScheduledTaskRecord(env.environmentId, obj))
            }
        }
    }
    return M4CResult.Success(ScheduledTaskEditorCatalog(environments = envs, tasks = tasks))
}

internal suspend fun LiveSettingsSuiteService.loadScheduledTaskBranchesImpl(environmentId: String, projectId: String, query: String): M4CResult<List<ScheduledTaskBranchOption>> {
    val cwd = runtime.frames.projectsForEnvironment(environmentId).firstOrNull { it.id == projectId }?.workspaceRoot?.trim()
        ?.takeIf(LiveSettingsSuiteParsers::isAbsoluteWorkspacePath)
        ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Project workspace path is unavailable."))
    val params = JSONObject().put("cwd", cwd).apply { if (query.isNotBlank()) put("query", query) }
    return rpcOrFail(environmentId, LiveGitHostCalls.METHOD_LIST_REFS, params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val refs = (root.optJSONObject("listRefs") ?: root).optJSONArray("refs").mapObjects { r ->
            val name = r.optString("name").ifBlank { return@mapObjects null }
            ScheduledTaskBranchOption(name, r.optBoolean("isDefault", false), r.optBoolean("current", false))
        }
        M4CResult.Success(refs)
    }
}

internal suspend fun LiveSettingsSuiteService.upsertScheduledTaskImpl(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> {
    val isUpdate = !input.id.isNullOrBlank() && input.requireExisting
    if (!isUpdate && input.schedule is ScheduledTaskSchedule.Webhook) return desktopOnlyFailure("Webhook routines can only be created on GOAT Desktop.")
    val trimmedPrompt = input.prompt.trim()
    val params = JSONObject().apply {
        if (isUpdate) put("scheduledTaskId", input.id)
        else {
            if (input.projectId.isNotBlank()) put("projectId", input.projectId)
            input.threadId?.takeIf { it.isNotBlank() }?.let { put("boundThreadId", it) }
        }
        input.title.trim().takeIf { it.isNotEmpty() }?.let { put("title", it.take(200)) }
        if (!isUpdate) {
            put("prompt", trimmedPrompt.ifEmpty { input.title.trim().ifEmpty { "Scheduled task" } })
        } else if (trimmedPrompt.isNotEmpty() && trimmedPrompt != TEAM_REDACTION) {
            put("prompt", trimmedPrompt)
        }
        put("enabled", input.enabled)
        LiveSettingsSuiteParsers.normalizeNotificationPolicy(input.notificationPolicy)?.let { put("notificationPolicy", it) }
        when (input.threadMode) {
            ScheduledTaskThreadMode.FRESH_SESSION -> put("freshSession", true)
            ScheduledTaskThreadMode.CONTINUE -> put("freshSession", false)
            ScheduledTaskThreadMode.NEW_THREAD, null -> Unit
        }
        if (!isUpdate || input.schedule !is ScheduledTaskSchedule.Webhook) put("schedule", LiveSettingsSuiteParsers.encodeSchedule(input.schedule))
    }
    return rpcOrFail(environmentId, if (isUpdate) "update_scheduled_task" else "create_scheduled_task", params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        M4CResult.Success(LiveSettingsSuiteParsers.parseScheduledTaskRecord(environmentId, root.optJSONObject("scheduledTask") ?: root, input))
    }
}

internal suspend fun LiveSettingsSuiteService.updateScheduledTaskImpl(environmentId: String, id: String, patch: SettingsTaskPatch): M4CResult<ScheduledTaskRecord> {
    val params = JSONObject().put("scheduledTaskId", id).apply {
        patch.title?.trim()?.takeIf { it.isNotEmpty() }?.let { put("title", it.take(200)) }
        patch.prompt?.trim()?.takeIf { it.isNotEmpty() && it != TEAM_REDACTION }?.let { put("prompt", it) }
        patch.enabled?.let { put("enabled", it) }
        patch.schedule?.takeIf { it !is ScheduledTaskSchedule.Webhook }?.let { put("schedule", LiveSettingsSuiteParsers.encodeSchedule(it)) }
        LiveSettingsSuiteParsers.normalizeNotificationPolicy(patch.notificationPolicy)?.let { put("notificationPolicy", it) }
    }
    if (patch.schedule is ScheduledTaskSchedule.Webhook && params.length() <= 1) {
        return desktopOnlyFailure("Webhook routine schedules can only be edited on GOAT Desktop.")
    }
    return rpcOrFail(environmentId, "update_scheduled_task", params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        M4CResult.Success(LiveSettingsSuiteParsers.parseScheduledTaskRecord(environmentId, root.optJSONObject("scheduledTask") ?: root))
    }
}

internal fun LiveSettingsSuiteService.mergeRefreshedAccountStatusImpl(
    root: JSONObject,
    hostLabel: String,
    runningCount: Int,
): SettingsAccountState {
    val parsed = LiveSettingsSuiteParsers.parseAccountStatus(root, hostLabel, runningCount)
    val prev = cachedAccountState
    val steps = LiveSettingsSuiteParsers.parseDeletionSteps(root.optJSONArray("steps"))
        .ifEmpty { LiveSettingsSuiteParsers.parseDeletionSteps(root.optJSONArray("deletionSteps")) }
        .ifEmpty { if (parsed.deletionPending) prev?.deletionSteps.orEmpty() else emptyList() }
    val warnings = LiveSettingsSuiteParsers.parseDeletionSteps(root.optJSONArray("partialWarnings"))
        .ifEmpty { if (parsed.deleted || parsed.deletionPending) prev?.partialWarnings.orEmpty() else emptyList() }
    val inFlight = root.optBoolean("deletionInFlight", false) || root.optBoolean("inFlight", false)
    return parsed.copy(
        deletionInFlight = inFlight,
        deletionSteps = steps,
        partialWarnings = warnings,
    )
}

internal suspend fun LiveSettingsSuiteService.rotateScheduledTaskWebhookSecretImpl(environmentId: String, taskId: String): M4CResult<ScheduledTaskWebhookSecretRotation> {
    runCatching { settingsStore.buildRotateWebhookToken(freshCid(), freshCid(), taskId) }
        .onFailure { return M4CResult.Failure(M4CServiceError.ValidationFailed(it.message ?: "Invalid scheduled task ID.")) }
    return rpcOrFail(environmentId, "rotate_scheduled_task_webhook_token", JSONObject().put("scheduledTaskId", taskId)) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val rotation = root.optJSONObject("scheduledTaskWebhookRotation") ?: root.optJSONObject("scheduledTask") ?: root
        M4CResult.Success(ScheduledTaskWebhookSecretRotation(rotation.optNullableString("webhookSecretOnce"), rotation.optBoolean("secretAlreadyRevealed", false)))
    }
}

internal fun LiveSettingsSuiteService.machineRefFor(environmentId: String): RustSettingsMachineRef? {
    val (_, machineJson) = runtime.resolveTransportAndMachine(environmentId)
    val nodeId = machineJson?.optNullableString("nodeId") ?: return null
    return RustSettingsMachineRef(nodeId, machineJson.optNullableString("name") ?: nodeId)
}

internal suspend fun <T> LiveSettingsSuiteService.dispatchValidatedSettingsFrame(
    environmentId: String,
    hydrateSection: RustSettingsSection? = null,
    buildFrame: () -> RustSettingsFrameEnvelope,
    parse: (String) -> T,
): M4CResult<T> {
    val frame = runCatching(buildFrame).getOrElse {
        return M4CResult.Failure(M4CServiceError.ValidationFailed(it.message ?: "Invalid settings frame arguments."))
    }
    val params = JSONObject(frame.frameJson).apply { remove("type"); remove("reqId"); remove("clientRequestId") }
    return rpcOrFail(environmentId, frame.frameType, params) { raw ->
        if (hydrateSection != null) runCatching { settingsStore.hydrateSectionJson(environmentId, hydrateSection, raw) }
        M4CResult.Success(parse(raw))
    }
}
