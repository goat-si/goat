package si.goat.mobile.features.settings

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.FleetPeerMachineRecord
import si.goat.mobile.core.rpc.LiveGoatCoreClientHostConnector
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.settings.machines.DirectDiagnosisInput
import si.goat.mobile.features.settings.machines.DirectPath
import si.goat.mobile.features.settings.machines.EnvironmentCapabilities
import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.machines.EnvironmentDetailSummary
import si.goat.mobile.features.settings.machines.EnvironmentDirectAddress
import si.goat.mobile.features.settings.machines.EnvironmentDirectConnectionState
import si.goat.mobile.features.settings.machines.EnvironmentDirectMode
import si.goat.mobile.features.settings.machines.EnvironmentProviderInfo
import si.goat.mobile.features.settings.machines.EnvironmentUpdateReport
import si.goat.mobile.features.settings.machines.HostLanConnectionsStore
import si.goat.mobile.features.settings.machines.PhoneNetworkProbe
import si.goat.mobile.features.settings.machines.PhonePermission
import si.goat.mobile.features.settings.machines.PhonePermissionStore
import si.goat.mobile.features.settings.machines.WorktreeCleanupSettings
import si.goat.mobile.features.settings.machines.diagnoseDirect
import si.goat.mobile.features.settings.machines.directFailureOf
import si.goat.mobile.features.settings.machines.directModeFromWire
import si.goat.mobile.features.settings.machines.failureText
import si.goat.mobile.features.settings.machines.zeroDirectCause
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

internal fun LiveSettingsSuiteService.loadEnvironmentDetailImpl(environmentId: String): M4CResult<EnvironmentDetailData?> {
    val ws = runtime.workspaceFlow.value
    val effectiveHosts = effectiveWorkspaceHosts(ws)
    val host = effectiveHosts.firstOrNull { it.id == environmentId } ?: return M4CResult.Success(null)
    val connected = host.isOnline || runtime.isConnected(host.id)
    val hostSettings = runtime.frames.hostSettingsFor(environmentId)
    val hostStatus = runtime.frames.fleetState.hostStatus(environmentId)
    val meta = cachedServerMetaByEnv[environmentId]
    val providers = environmentProviders(environmentId)
    val currentHub = effectiveHosts.firstOrNull { it.isActive }?.let { hub ->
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
    val permissions = PhonePermissionStore.current(environmentId)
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
    val direct = directConnectionState(environmentId, connected, host.authExpired, savedAddresses, hostSettings)
    val serverVersion = meta?.serverVersion ?: hostSettings?.optNullableString("hostVersion")
        ?: hostStatus?.takeIf { it.contractsVersion > 0 }?.let { "contracts v${it.contractsVersion}" } ?: ""
    return M4CResult.Success(
        EnvironmentDetailData(
            environmentId = host.id, label = persisted?.label?.takeIf { it.isNotBlank() } ?: host.name, displayUrl = displayUrl,
            connected = connected, enabled = persisted?.isEnabled ?: machineEnabledOverrides[host.id] ?: true,
            machineKind = meta?.platform,
            localEnvironmentCount = effectiveHosts.size, currentHub = currentHub,
            // phone_policy.rs:34 allows local fleet_update_check (`orchestration:read`), while
            // worktree_cleanup, update_provider, and fleet_update_apply remain strictly LocalUiOnly.
            canMaintain = connected, canManageProviders = false, canUpdateSettings = false,
            canRead = permissions == null || PhonePermission.READ in permissions, permissions = permissions,
            memoryReachable = memoryReachable, serverVersion = serverVersion,
            capabilities = EnvironmentCapabilities(false, "desktop-managed", false, false),
            worktreeCleanup = worktreeCleanup, providers = providers,
            directConnection = direct.copy(relays = persisted?.relays.orEmpty()),
            updateReport = lastUpdateReportByEnv[environmentId],
        ),
    )
}

/** Fleet peers reachable only through [hubEnvironmentId] (excluding peers also paired directly or via another hub). */
internal fun LiveSettingsSuiteService.dependentFleetLabelsForHub(hubEnvironmentId: String): List<String> =
    computeDependentFleetLabelsForHub(
        hubEnvironmentId = hubEnvironmentId,
        allPairedHosts = runtime.allHostsProvider(),
        allFleetMachines = runtime.frames.fleetState.allMachines(),
    )

internal fun computeDependentFleetLabelsForHub(
    hubEnvironmentId: String,
    allPairedHosts: List<PersistedPairedHost>,
    allFleetMachines: List<FleetPeerMachineRecord>,
): List<String> {
    val otherPairedIds = allPairedHosts
        .filter { it.environmentId != hubEnvironmentId }
        .flatMapTo(HashSet()) { host -> listOfNotNull(host.environmentId, host.nodeId.takeIf { it.isNotBlank() }) }
    val allFleet = allFleetMachines.filterNot { it.isLocalHub }
    val reachableElsewhere = allFleet
        .filter { it.hubEnvironmentId != hubEnvironmentId }
        .flatMapTo(HashSet()) { rec -> listOfNotNull(rec.nodeId, rec.penNodeId.takeIf { it.isNotBlank() }) }
    val seen = LinkedHashSet<String>()
    val labels = mutableListOf<String>()
    for (peer in allFleet) {
        if (peer.hubEnvironmentId != hubEnvironmentId) continue
        val peerIds = listOfNotNull(peer.nodeId, peer.penNodeId.takeIf { it.isNotBlank() })
        if (peerIds.any { it in otherPairedIds || it in reachableElsewhere }) continue
        if (seen.add(peer.nodeId)) {
            labels.add(peer.name.trim().ifBlank { peer.nodeId })
        }
    }
    return labels
}

/** Real install and sign-in state from the computer's provider list. */
private fun LiveSettingsSuiteService.environmentProviders(environmentId: String): List<EnvironmentProviderInfo> {
    val catalog = runtime.frames.usageAndCatalog
    catalog.providerAccountsStore.entries(environmentId)?.let { reported ->
        return reported.map { entry ->
            EnvironmentProviderInfo(
                instanceId = entry.instanceId,
                driver = entry.driver,
                displayName = entry.displayName,
                enabled = entry.enabled,
                installed = entry.installed,
                version = entry.version,
                status = entry.status,
                authStatus = entry.authStatus.takeIf { entry.probed },
                authSourceInstanceId = entry.authSourceInstanceId?.takeIf { it != entry.instanceId },
                message = entry.message,
            )
        }
    }
    // A machine behind another computer sends its models without a sign-in state.
    return catalog.availableModels(environmentId).groupBy { it.providerInstanceId ?: it.provider }.map { (instanceId, models) ->
        val provider = models.first().provider
        EnvironmentProviderInfo(instanceId, provider.lowercase(Locale.US), provider, status = "unknown")
    }
}

private fun LiveSettingsSuiteService.directConnectionState(
    environmentId: String,
    connected: Boolean,
    refused: Boolean,
    savedAddresses: List<EnvironmentDirectAddress>,
    hostSettings: JSONObject?,
): EnvironmentDirectConnectionState {
    val lan = HostLanConnectionsStore.current(environmentId)?.takeIf { connected }
    val lanSetting = hostSettings?.opt("lanConnections") as? Boolean
    val mode = lan?.effectiveMode ?: directModeFromWire(hostSettings?.optNullableString("directMode"))
        ?: lanSetting?.let { if (it) EnvironmentDirectMode.LAN_AND_TAILNET else EnvironmentDirectMode.OFF }
    val path = when {
        !connected -> null
        runtime.isObservedDirectPath(environmentId) -> DirectPath.DIRECT
        runtime.activeTransportPathByEnv[environmentId] == null -> null
        else -> DirectPath.RELAY
    }
    val attempt = runtime.connectionStateFor(environmentId)
    if (connected) lastDirectFailureByEnv.remove(environmentId) else attempt.failureText()?.let { lastDirectFailureByEnv[environmentId] = it }
    val diagnosis = diagnoseDirect(
        DirectDiagnosisInput(
            deviceOnline = PhoneNetworkProbe.isOnline(contextProvider()),
            connected = connected,
            path = path,
            candidates = savedAddresses.map { it.address },
            phoneTailnet = PhoneNetworkProbe.hasTailnetAddress(),
            hostMode = mode,
            failure = if (connected) null else directFailureOf(attempt, refused, lastDirectFailureByEnv[environmentId]),
        ),
    )
    val cause = zeroDirectCause(path, mode, lan = null)
    return EnvironmentDirectConnectionState(
        activePath = if (path == DirectPath.DIRECT) "Direct" else "Relay",
        causeCode = cause?.code,
        directMode = mode ?: EnvironmentDirectMode.LAN_AND_TAILNET,
        listenerError = hostSettings?.optNullableString("listenerError"),
        listenerAddress = lan?.listenerAddress ?: hostSettings?.optNullableString("listenerAddress"),
        savedAddresses = savedAddresses,
        diagnosis = diagnosis,
        zeroDirectCause = cause,
        modeNotes = lan?.notes().orEmpty(),
        modeReported = mode != null,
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
    lastUpdateReportByEnv.remove(environmentId)
    return rpcOrFail(environmentId, frame.frameType, JSONObject().put("hosts", JSONArray().put("local")).put("force", true)) { raw ->
        runCatching { settingsStore.hydrateSectionJson(environmentId, RustSettingsSection.FLEET_UPDATE, raw) }
        val report = EnvironmentUpdateReport.parse(raw, environmentId)
        lastUpdateReportByEnv[environmentId] = report
        val known = cachedServerMetaByEnv[environmentId]
        cachedServerMetaByEnv[environmentId] = LiveSettingsSuiteService.CachedServerMeta(
            serverVersion = report.currentVersion ?: known?.serverVersion,
            platform = report.platform ?: known?.platform,
            availableVersion = report.availableVersion,
        )
        M4CResult.Success(report.availableVersion)
    }
}

internal const val ONE_CONVERSATION_NEEDS_THREAD =
    "One conversation needs a thread that already exists. Choose a fresh session in one thread, or a new thread for each run."
internal const val TASKS_NOT_LOADED = "Could not load scheduled tasks."

internal suspend fun LiveSettingsSuiteService.loadScheduledTaskEditorDataImpl(): M4CResult<ScheduledTaskEditorCatalog> {
    val envs = runtime.workspaceFlow.value.hosts.filter { it.isOnline || runtime.isConnected(it.id) }.map { host ->
        val access = SettingsHostPermissionStore.current(host.id)
        ScheduledTaskEnvironmentCatalog(
            environmentId = host.id, label = host.name, timeZone = null, goat2Host = true,
            canOperate = access.canOperate, mobileRoutineCrud = access.canEditRoutines, settingsWrite = access.canWriteSettings,
            projects = runtime.frames.projectsForEnvironment(host.id).map { ScheduledTaskProjectOption(it.id, host.id, it.title, it.workspaceRoot) },
            models = runtime.frames.usageAndCatalog.availableModels(host.id).mapIndexed { idx, m ->
                ScheduledTaskModelOption(m.provider, ScheduledTaskModelSelection(m.providerInstanceId ?: m.provider.lowercase(Locale.US), m.id), m.label, idx == 0)
            },
        )
    }
    val tasks = mutableListOf<ScheduledTaskRecord>()
    val errors = LinkedHashMap<String, String>()
    val zones = HashMap<String, String>()
    for (env in envs) {
        when (val res = performScopedRpc(env.environmentId, "list_scheduled_tasks", JSONObject())) {
            is CoreValueResult.Failure -> errors[env.environmentId] = res.message.ifBlank { TASKS_NOT_LOADED }
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                if (root == null) errors[env.environmentId] = TASKS_NOT_LOADED
                root?.optNullableString("timeZone")?.let { zones[env.environmentId] = it }
                (root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks")).mapObjects { obj ->
                    tasks.add(LiveSettingsSuiteParsers.parseScheduledTaskRecord(env.environmentId, obj))
                }
            }
        }
    }
    return M4CResult.Success(ScheduledTaskEditorCatalog(environments = envs.map { env ->
        // The computer keeps the time. The phone's own zone says nothing about it, so an unknown zone stays unknown.
        env.copy(timeZone = zones[env.environmentId] ?: runtime.frames.hostSettingsFor(env.environmentId)?.optNullableString("timeZone"))
    }, tasks = tasks, taskErrors = errors))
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
    // Without a thread to continue the computer would start a new one on every run.
    if (!isUpdate && input.threadMode == ScheduledTaskThreadMode.CONTINUE && input.threadId.isNullOrBlank()) return desktopOnlyFailure(ONE_CONVERSATION_NEEDS_THREAD)
    val trimmedPrompt = input.prompt.trim()
    // The frame is closed (closed_frames.rs): one key it does not know, such as a workspace, and the whole save is refused.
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
        patch.freshSession?.let { put("freshSession", it) }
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
