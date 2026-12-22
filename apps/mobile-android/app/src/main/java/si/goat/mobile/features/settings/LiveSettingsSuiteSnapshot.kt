package si.goat.mobile.features.settings

import android.Manifest
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.PhoneAlertPreferences
import si.goat.mobile.core.rpc.LiveProjectRecord
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTextAppearanceStore
import si.goat.mobile.features.bots.parseBotModelSelectionJson
import si.goat.mobile.features.inbox.DecisionHistoryParser
import si.goat.mobile.features.prs.files.PullRequestFileFilterPreferences
import si.goat.mobile.features.settings.account.PR_ROUTING_CONTROL_PREFIX
import si.goat.mobile.features.settings.bot.channelsHomeComputer
import si.goat.mobile.features.settings.bot.SettingsModelChoice
import si.goat.mobile.features.settings.diagnostics.SettingsThreadStreamDiagnosticsRegistry
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Parsers
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.SettingsKeyboardPrefs
import si.goat.mobile.features.settings.notifications.SettingsPreviewSuppression
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsProjectCheckout
import java.util.Locale

private const val DEFAULT_CODE_FONT_PT = 12

private fun codeFontPtOf(steps: Map<String, Int>): Int =
    (steps[SettingsControlIds.APPEARANCE_CODE_SIZE] ?: DEFAULT_CODE_FONT_PT).coerceIn(GoatTextAppearance.CODE_SIZE_RANGE)

private fun textAppearanceOf(toggles: Map<String, Boolean>, steps: Map<String, Int>) = GoatTextAppearance(
    textSizePt = (steps[SettingsControlIds.APPEARANCE_TEXT_SIZE] ?: GoatTextAppearance.DEFAULT_TEXT_SIZE_PT).coerceIn(GoatTextAppearance.TEXT_SIZE_RANGE),
    codeFontPt = if (toggles[SettingsControlIds.APPEARANCE_CODE_CUSTOM] == true) {
        codeFontPtOf(steps)
    } else {
        null
    },
    codeWordBreak = toggles[SettingsControlIds.APPEARANCE_WORD_BREAK] ?: false,
    renderMath = toggles[SettingsControlIds.APPEARANCE_RENDER_MATH] ?: true,
)

private fun readTextAppearance(prefs: SettingsLocalPrefsStore): GoatTextAppearance {
    val (toggles, _, steps) = prefs.snapshot()
    return textAppearanceOf(toggles, steps).also { DiffWordBreakSetting.apply(it.codeWordBreak) }
}

/** The saved text settings, read for the first themed frame before any settings service has run. */
internal fun readSavedTextAppearance(context: Context): GoatTextAppearance =
    readTextAppearance(SettingsLocalPrefsStore { context })

/**
 * Carries the Word break setting into the pull request diffs. Only a changed setting is applied, so a diff's own
 * wrap button keeps its choice while other settings change.
 */
private object DiffWordBreakSetting {
    private var applied = false

    @Synchronized
    fun apply(wordBreak: Boolean) {
        if (wordBreak == applied) return
        applied = wordBreak
        val diffs = PullRequestFileFilterPreferences.Shared
        if (diffs.codeWordBreak.value != wordBreak) diffs.toggleCodeWordBreak()
    }
}

/** Days without activity before the computer settles a thread. Null turns it off, and a host may leave it out. */
private const val AUTO_SETTLE_DAYS_KEY = "sidebarAutoSettleAfterDays"

internal suspend fun LiveSettingsSuiteService.buildSnapshotImpl(tasks: List<SettingsScheduledTask> = emptyList()): SettingsSuiteSnapshot {
    val cacheSizes = measureCachesImpl()
    val ws = runtime.workspaceFlow.value
    val targetEnvId = targetEnvironmentId()
    val hostSettings = targetEnvId?.let { runtime.frames.hostSettingsFor(it) }
    mirrorLiveHostModelFavoritesIfPresent(targetEnvId, hostSettings)
    val hostToggles = confirmedHostTogglesFor(targetEnvId, hostSettings)
    val rustPrefs = preferencesStore.snapshot()
    val (toggles, choices, steps) = snapshotLocalPrefs()
    val textAppearance = GoatTextAppearanceStore.publish(contextProvider()) { readTextAppearance(localPrefsStore) }
    SettingsThreadStreamDiagnosticsRegistry.recordWorkspaceThreads(ws.threads)

    val envs = ws.hosts.map { host ->
        val access = SettingsHostPermissionStore.current(host.id)
        val connected = host.isOnline || runtime.isConnected(host.id)
        val memoryReachable = runtime.frames.phoneCapabilities.value[host.id]?.supportsHostMemory
            ?: (runtime.frames.hostSupportsCapability(host.id, "host_memory") || runtime.frames.memoryStatusFor(host.id) != null || connected)
        SettingsEnvironment(
            id = host.id, label = host.name, kind = SettingsEnvironmentKind.GOAT2,
            displayUrl = host.endpointSummary.ifBlank { null }, supportsHome = true,
            memoryReachable = memoryReachable, connected = connected, penTarget = host.id,
            platform = cachedServerMetaByEnv[host.id]?.platform, mobileRoutineCrud = access.canEditRoutines,
            settingsWrite = access.canWriteSettings, canOperateRoutines = access.canOperate,
            canToggleRoutines = access.canOperate, canRunRoutines = access.canOperate,
        )
    }
    val machines = ws.hosts.map { host ->
        val connected = host.isOnline || runtime.isConnected(host.id)
        val enabled = pairedHostLookup(host.id)?.isEnabled ?: machineEnabledOverrides[host.id] ?: true
        val prRouting = choices[PR_ROUTING_CONTROL_PREFIX + host.id]?.let(SettingsPullRequestRouting.entries::getOrNull) ?: SettingsPullRequestRouting.OFF
        SettingsMachine(host.id, host.name, host.isActive, connected, host.endpointSummary.ifBlank { null }, enabled, connectionState = if (connected) "connected" else "offline", pullRequestRouting = prRouting)
    }
    val targetConnected = targetEnvId != null && (runtime.isConnected(targetEnvId) || ws.hosts.any { it.id == targetEnvId && it.isOnline })
    val account = cachedAccountState ?: SettingsAccountState(
        signedIn = false, displayName = ws.activeEnvironmentName ?: "GOAT", email = "", accountId = "",
        providerLabel = "Google", plan = SettingsAccountPlan.FREE, meshBound = false,
        machineName = ws.activeEnvironmentName.orEmpty(), deletionPending = false,
        activeRunsCount = ws.threads.count { it.isRunning }, statusLoaded = ws.hosts.isEmpty(),
        statusLoading = ws.hosts.isNotEmpty() && accountStatusError == null && targetConnected,
        statusError = if (ws.hosts.isNotEmpty()) accountStatusError ?: if (!targetConnected) "Could not reach your paired computer." else null else null,
    )
    val pairedCount = runtime.pairedHostIds().size.coerceAtLeast(ws.hosts.size)
    return SettingsSuiteSnapshot(
        environments = envs,
        hasCloudConfig = account.signedIn || account.meshBound,
        projectGroups = buildProjectGroups(ws),
        hubInputs = SettingsHubInputs(pairedCount, maxOf(pairedCount, runtime.frames.fleetState.allMachines().size, ws.hosts.size)),
        account = account,
        devices = buildDevices(ws),
        machines = machines,
        hubDevices = runtime.frames.fleetState.allMachines().filterNot { it.isLocalHub }.map { SettingsHubDevice(it.nodeId, it.name, it.isOnline) },
        appearance = SettingsAppearancePrefs(
            colorScheme = when (rustPrefs.theme) {
                RustThemePreference.SYSTEM -> SettingsColorScheme.SYSTEM
                RustThemePreference.LIGHT -> SettingsColorScheme.LIGHT
                RustThemePreference.DARK -> SettingsColorScheme.DARK
            },
            palette = choices[SettingsControlIds.APPEARANCE_PALETTE]?.let(SettingsThemePalette.entries::getOrNull) ?: SettingsThemePalette.GOAT,
            useMaterialYou = toggles[SettingsControlIds.APPEARANCE_MATERIAL_YOU] ?: false,
            syncComputerTheme = rustPrefs.syncHostTheme,
            textSizePt = textAppearance.textSizePt,
            renderMath = textAppearance.renderMath,
            terminalCustomFont = toggles[SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM] ?: false,
            // The size slider saves half points; whole points come from the older stepper.
            terminalFontPt = steps[SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF]?.let { it / 2.0 }
                ?: steps[SettingsControlIds.APPEARANCE_TERMINAL_SIZE]?.toDouble()
                ?: 10.5,
            codeCustomFont = toggles[SettingsControlIds.APPEARANCE_CODE_CUSTOM] ?: false,
            codeFontPt = codeFontPtOf(steps),
            codeWordBreak = textAppearance.codeWordBreak,
        ),
        locale = SettingsLocale.entries.firstOrNull { it.code.equals(rustPrefs.locale, ignoreCase = true) } ?: SettingsLocale.SYSTEM,
        keyboard = SettingsKeyboardPrefs(
            returnKey = choices[SettingsControlIds.KEYBOARD_RETURN_KEY]?.let(SettingsReturnKeyBehavior.entries::getOrNull) ?: SettingsReturnKeyBehavior.SEND_MESSAGE,
            promptSuggestions = hostToggles[SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS] ?: hostSettings?.optBoolean("promptSuggestions", true) ?: true,
        ),
        notifications = buildNotificationsPrefs(targetEnvId, hostSettings),
        decisions = syncDecisionsFromWorkspace(ws),
        grouping = choices[SettingsControlIds.GROUPING_MODE]?.let(SettingsProjectGrouping.entries::getOrNull) ?: SettingsProjectGrouping.REPOSITORY,
        threadBehavior = SettingsThreadBehaviorPrefs(
            useLastProject = toggles[SettingsControlIds.THREAD_USE_LAST_PROJECT] ?: true,
            showGoatBotThreads = toggles[SettingsControlIds.THREAD_SHOW_GOAT_BOT] ?: toggles[SettingsControlIds.GOAT_BOT_SHOW_THREADS] ?: false,
            resumeAfterUsageLimits = hostToggles[SettingsControlIds.THREAD_RESUME_LIMITS] ?: hostSettings?.optBoolean("autoResumeLimitedThreads", false) ?: false,
            snoozeUntilLimitsReset = hostToggles[SettingsControlIds.THREAD_SNOOZE] ?: hostSettings?.optBoolean("snoozeLimitedThreads", false) ?: false,
            autoSettleMerged = hostToggles[SettingsControlIds.THREAD_AUTO_SETTLE_MERGED] ?: hostSettings?.optBoolean("sidebarAutoSettleOnMerge", false) ?: false,
            // The computer settles threads. A value this phone once kept for itself never changed anything (G3-03).
            autoSettleInactive = (hostSettings?.opt(AUTO_SETTLE_DAYS_KEY) as? Number)?.let { it.toInt() > 0 } ?: false,
            inactiveDays = (hostSettings?.opt(AUTO_SETTLE_DAYS_KEY) as? Number)?.toInt()?.coerceIn(1, 90) ?: 7,
            autoSettleInactiveReported = hostSettings?.has(AUTO_SETTLE_DAYS_KEY) == true,
            workingSection = toggles[SettingsControlIds.THREAD_WORKING_SECTION] ?: true,
            toolCalls = choices[SettingsControlIds.THREAD_TOOL_CALLS]?.let(SettingsToolCallVisibility.entries::getOrNull) ?: SettingsToolCallVisibility.SHOW_ALL,
        ),
        followUp = choices[SettingsControlIds.FOLLOW_UP_BEHAVIOR]?.let(SettingsFollowUpBehavior.entries::getOrNull) ?: SettingsFollowUpBehavior.STEER,
        archived = buildArchivedThreads(ws),
        memory = cachedMemoryByEnv.values.flatten(),
        memoryConfigByEnvironment = buildMemoryConfigs(ws),
        memoryFactsByEnvironment = memoryCache.facts(),
        goatBot = buildGoatBotPrefs(ws, targetEnvId, hostSettings, toggles, hostToggles),
        channels = channelsHomeComputer()?.let { cachedChannelsByEnv[it.environmentId].orEmpty() } ?: cachedChannelsByEnv.values.flatten(),
        connectors = targetEnvId?.let { cachedConnectorsByEnv[it] } ?: cachedConnectorsByEnv.values.flatten(),
        connectorApprovals = targetEnvId?.let { cachedApprovalsByEnv[it] } ?: cachedApprovalsByEnv.values.flatten(),
        scheduledTasks = tasks,
        providers = buildProviders(ws, targetEnvId),
        server = run {
            val confirmed = targetEnvId?.let { confirmedServerControlsByEnv[it] }
            val fallback = confirmed ?: SettingsServerControls(
                keepAwake = hostToggles[SettingsControlIds.SERVER_AWAKE] ?: hostSettings?.optBoolean("keepAwakeWhileAgentsWork", false) ?: false,
                automaticServerUpdates = hostToggles[SettingsControlIds.SERVER_UPDATES] ?: hostSettings?.optBoolean("automaticServerUpdates", false) ?: false,
                shareUsageData = hostSettings?.optBoolean("shareUsageData", false) ?: false,
            )
            si.goat.mobile.features.settings.pages.ServerControlsWireCodec.decodeFromHostSettings(hostSettings, fallback = fallback)
        },
        caches = cacheRows(ws, cacheSizes),
        about = SettingsAboutState(versionLabel = versionLabelProvider()),
        webSessions = cachedWebSessions,
        webSessionsPendingRevokeNotice = pendingWebSessionRevokeNotice,
        checklist = SettingsChecklistPrefs(dismissed = toggles["onboarding.checklistDismissed"] ?: false),
        voiceModelsByEnvironment = HashMap(cachedVoiceByEnv),
    )
}

private fun LiveSettingsSuiteService.readOsNotificationPermission(): Pair<SettingsNotificationPermission, Boolean> {
    val ctx = contextProvider() ?: return SettingsNotificationPermission.NOT_ASKED to true
    val prefs = runCatching { PhoneAlertPreferences(ctx) }.getOrNull()
    val localEnabled = prefs?.enabled ?: true
    val osEnabled = runCatching { ctx.getSystemService(NotificationManager::class.java) }.getOrNull()?.areNotificationsEnabled() == true
    val permGranted = if (Build.VERSION.SDK_INT >= 33) {
        runCatching { ctx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED }.getOrDefault(osEnabled)
    } else osEnabled
    val permission = when {
        osEnabled && permGranted -> SettingsNotificationPermission.ENABLED
        Build.VERSION.SDK_INT >= 33 && prefs?.prompted != true -> SettingsNotificationPermission.NOT_ASKED
        else -> SettingsNotificationPermission.DISABLED
    }
    return permission to localEnabled
}

private fun LiveSettingsSuiteService.buildNotificationsPrefs(targetEnvId: String?, hostSettings: JSONObject?): SettingsNotificationPrefs {
    val (permission, localAlertsEnabled) = readOsNotificationPermission()
    val notifObj = currentHostNotificationsJson(targetEnvId)
    val hasConnectedHost = targetEnvId != null && (runtime.isConnected(targetEnvId) || runtime.workspaceFlow.value.hosts.any { it.id == targetEnvId && it.isOnline })
    val quietObj = notifObj.optJSONObject("quietHours")
    val agentScope = when (notifObj.optString("agentScope")) {
        SettingsAgentAlertScope.OWNED_AGENTS_ONLY.wire -> SettingsAgentAlertScope.OWNED_AGENTS_ONLY
        SettingsAgentAlertScope.ALL_AGENTS.wire -> SettingsAgentAlertScope.ALL_AGENTS
        else -> if (hasConnectedHost) SettingsAgentAlertScope.ALL_AGENTS else null
    }
    val finished = when (notifObj.optString("turnCompleteMode")) {
        "off" -> SettingsFinishedTurnAlerts.OFF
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
    val confirmedBotAlerts = confirmedHostTogglesFor(targetEnvId, hostSettings)[SettingsControlIds.NOTIFICATIONS_BOT_ALERTS]
    val botAlertsOn = confirmedBotAlerts ?: if (hostSettings?.optString("goatBotAlerts") == "off") false else localAlertsEnabled
    val hidePreviews = notifObj.optBoolean("hidePreviews", false)
    if (!targetEnvId.isNullOrBlank() && hasConnectedHost) {
        SettingsPreviewSuppression.record(targetEnvId, hidePreviews)
    }
    return SettingsNotificationPrefs(
        botAlertsOnDevice = botAlertsOn,
        lockScreenHideContent = preferencesStore.snapshot().notificationPrivacy != RustNotificationPrivacyMode.FULL_PREVIEW,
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
        hidePreviews = hidePreviews,
    )
}

internal suspend fun LiveSettingsSuiteService.refreshDecisionHistoryFromHosts(includeClosed: Boolean) {
    val ws = runtime.workspaceFlow.value
    val hostLabels = ws.hosts.associate { it.id to it.name }
    val scopedIds = targetDecisionEnvironmentIds()
    val params = DecisionHistoryParser.buildListParams(
        status = if (includeClosed) null else "open",
        limit = 100,
    )
    for (envId in scopedIds) {
        val currentSocketId = runtime.resolveAttachedSocket(envId)?.socketId.orEmpty()
        if (currentSocketId.isNotEmpty() && decisionListUnsupportedSocketByEnv[envId] == currentSocketId) {
            continue
        }
        when (val res = performScopedRpc(envId, DecisionHistoryParser.METHOD_DECISION_LIST, params)) {
            is si.goat.mobile.features.devtools.CoreValueResult.Success -> {
                if (DecisionHistoryParser.hasCanonicalItemsArray(res.value)) {
                    cachedDecisionHistoryByEnv[envId] = DecisionHistoryParser.parseSettingsItems(
                        rawJson = res.value,
                        fallbackEnvironmentId = envId,
                        hostLabelFallback = hostLabels[envId],
                    )
                    hydratedDecisionHistoryEnvs.add(envId)
                }
            }
            is si.goat.mobile.features.devtools.CoreValueResult.Failure -> {
                if (currentSocketId.isNotEmpty() && DecisionHistoryParser.isUnsupportedDecisionListFailure(res)) {
                    decisionListUnsupportedSocketByEnv[envId] = currentSocketId
                }
            }
        }
    }
}

private fun LiveSettingsSuiteService.buildMemoryConfigs(
    ws: WorkspaceSnapshot,
): Map<String, si.goat.mobile.features.settings.memory.SettingsMemoryV2Config> =
    ws.hosts.associate { host ->
        val hostSettings = runtime.frames.hostSettingsFor(host.id)
        val status = runtime.frames.memoryStatusFor(host.id)
        val parsed = SettingsMemoryV2Parsers.parseConfigFromHostSettings(hostSettings, status)
        val confirmedPatch = memoryCache.confirmedPatchFor(host.id, hostSettings)
        host.id to if (confirmedPatch != null) parsed.applyPatch(confirmedPatch) else parsed
    }

private fun LiveSettingsSuiteService.syncDecisionsFromWorkspace(ws: WorkspaceSnapshot): List<SettingsDecisionItem> {
    val hostLabels = ws.hosts.associate { it.id to it.name }
    val merged = LinkedHashMap<String, SettingsDecisionItem>()
    for ((envId, items) in cachedDecisionHistoryByEnv) {
        for (item in items) {
            val resolvedEnv = item.environmentId ?: envId
            merged["$resolvedEnv::${item.id}"] = item
        }
    }
    val activeIds = HashSet<String>(ws.inboxItems.size)
    for (item in ws.inboxItems) {
        activeIds.add(item.id)
        val meta = runtime.frames.inboxResolutionMeta(item.id)
        val envId = meta?.environmentId?.takeIf { it.isNotBlank() } ?: HostScopedThreadId.parse(item.threadId).environmentId.takeIf { it.isNotBlank() }
        val liveOpen = SettingsDecisionItem(
            id = item.id, title = item.title, state = SettingsDecisionState.OPEN,
            roleLabel = meta?.source?.ifBlank { "decision" } ?: "decision",
            context = item.summary.takeIf { it.isNotBlank() }, environmentId = envId,
            hostLabel = envId?.let { hostLabels[it] } ?: item.environmentName.takeIf { it.isNotBlank() },
            humanRequired = item.requiresAction,
        )
        knownDecisionsById[item.id] = liveOpen
        merged["${envId.orEmpty()}::${item.id}"] = liveOpen
    }
    if (hydratedDecisionHistoryEnvs.isEmpty()) {
        for ((id, existing) in knownDecisionsById.entries.toList()) {
            val resolved = if (existing.state == SettingsDecisionState.OPEN && id !in activeIds) {
                existing.copy(state = SettingsDecisionState.ANSWERED).also { knownDecisionsById[id] = it }
            } else {
                existing
            }
            merged.putIfAbsent("${resolved.environmentId.orEmpty()}::$id", resolved)
        }
    }
    return merged.values.let { all ->
        if (lastIncludeClosedDecisions) all.toList() else all.filter { it.state == SettingsDecisionState.OPEN }
    }
}

private fun LiveSettingsSuiteService.buildProjectGroups(ws: WorkspaceSnapshot): List<SettingsProjectGroup> {
    val hostsById = ws.hosts.associateBy { it.id }
    val grouped = LinkedHashMap<String, MutableList<Pair<String, LiveProjectRecord>>>()
    for ((envId, rec) in runtime.frames.allProjects()) grouped.getOrPut(rec.title.ifBlank { rec.id }) { mutableListOf() }.add(envId to rec)
    return grouped.map { (key, members) ->
        SettingsProjectGroup(
            key = members.first().second.id, label = key,
            archived = members.all { it.second.archived }, pinned = members.any { it.second.pinned },
            checkouts = members.map { (envId, rec) ->
                val host = hostsById[envId]
                SettingsProjectCheckout(rec.id, envId, host?.name ?: envId, rec.workspaceRoot.ifBlank { "~/${rec.title}" }, host?.endpointSummary?.ifBlank { null }, host?.isOnline == true || runtime.isConnected(envId), true)
            },
        )
    }
}

private fun LiveSettingsSuiteService.buildArchivedThreads(ws: WorkspaceSnapshot): List<SettingsArchivedThread> {
    val hostLabels = ws.hosts.associate { it.id to it.name }
    val localHubIds = runtime.pairedHostIds()
    val metaMap = runtime.frames.threadsListMetadata.value
    return ws.threads.filter { it.isArchived }.map { t ->
        val envId = t.environmentId
        val isRemote = envId.isNotBlank() && localHubIds.isNotEmpty() && envId !in localHubIds && runtime.frames.fleetState.relayHubForMachine(envId) != null
        SettingsArchivedThread(t.id, t.title.ifBlank { "Untitled thread" }, hostLabels[envId] ?: t.environmentName.ifBlank { envId }, t.updatedEpochMs, envId, t.projectName, metaMap[t.id]?.originLabel?.takeIf { it.isNotBlank() }, metaMap[t.id]?.canOperate ?: true, isRemote)
    }
}

private fun LiveSettingsSuiteService.buildProviders(ws: WorkspaceSnapshot, targetEnvId: String?): List<SettingsProviderAccount> {
    val envIds = buildList { targetEnvId?.let(::add); ws.hosts.forEach { if (it.id !in this) add(it.id) } }
    val out = LinkedHashMap<String, SettingsProviderAccount>()
    for (envId in envIds) {
        for ((inst, list) in runtime.frames.usageAndCatalog.availableModels(envId).groupBy { it.providerInstanceId ?: it.provider.lowercase(Locale.US) }) {
            out.putIfAbsent(
                "$envId:$inst",
                SettingsProviderAccount(inst, list.first().provider, "${list.size} model(s) ready", true, environmentId = envId),
            )
        }
    }
    return out.values.toList()
}

private fun LiveSettingsSuiteService.buildDevices(ws: WorkspaceSnapshot): List<SettingsPairedDevice> {
    val out = LinkedHashMap<String, SettingsPairedDevice>()
    for (peer in runtime.frames.fleetState.allMachines()) {
        if (!peer.isLocalHub) out[peer.nodeId] = SettingsPairedDevice(peer.nodeId, peer.name, "desktop", true, false, peer.nodeId in revokedDeviceIds, peer.isOnline)
    }
    for (host in ws.hosts) {
        val phoneId = runtime.frames.phoneIdFor(host.id)?.takeIf { it.isNotBlank() } ?: continue
        out.putIfAbsent(phoneId, SettingsPairedDevice(phoneId, "This phone", "android", false, true, phoneId in revokedDeviceIds, host.isOnline || runtime.isConnected(host.id)))
    }
    return out.values.toList()
}

private fun LiveSettingsSuiteService.buildGoatBotPrefs(
    ws: WorkspaceSnapshot,
    targetEnvId: String?,
    hostSettings: JSONObject?,
    toggles: Map<String, Boolean>,
    hostToggles: Map<String, Boolean>,
): SettingsGoatBotPrefs {
    val homeEnvId = chosenHomeEnvId ?: targetEnvId ?: ws.hosts.firstOrNull { it.isOnline || runtime.isConnected(it.id) }?.id ?: ws.hosts.firstOrNull()?.id
    val mainBotId = resolvedMainBotId(homeEnvId)
    val rosterProfiles = homeEnvId?.let { runtime.frames.botRoster.machines.value[it]?.profiles?.values.orEmpty() }.orEmpty()
    val mainProfile = rosterProfiles.firstOrNull { it.entry.isMain } ?: rosterProfiles.firstOrNull { it.entry.id == mainBotId }
    val mainSummary = ws.bots.firstOrNull { it.id == mainBotId } ?: ws.bots.firstOrNull { it.isMain }
    val parsedModel = parseBotModelSelectionJson(mainProfile?.modelJson)
    val models = homeEnvId?.let { runtime.frames.usageAndCatalog.availableModels(it) }.orEmpty()
    val activeModelId = parsedModel?.modelId ?: mainSummary?.defaultModelId.orEmpty()
    val seen = HashSet<String>()
    val members = buildList {
        for (p in rosterProfiles) if (!p.entry.isMain && p.entry.id != mainBotId && seen.add(p.entry.id)) {
            add(SettingsBotMember(p.entry.id, p.entry.name, false, p.entry.purpose.orEmpty(), cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, p.entry.id)] ?: false, true))
        }
        for (b in ws.bots) if (!b.isMain && b.id != mainBotId && seen.add(b.id)) {
            add(SettingsBotMember(b.id, b.name, false, b.roleSummary, cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, b.id)] ?: false, true))
        }
    }
    return SettingsGoatBotPrefs(
        homeComputer = ws.hosts.firstOrNull { it.id == homeEnvId }?.name,
        showGoatBotThreads = toggles[SettingsControlIds.GOAT_BOT_SHOW_THREADS] ?: toggles[SettingsControlIds.THREAD_SHOW_GOAT_BOT] ?: false,
        keepMemorySeparate = cachedBotExcludeSharedMemoryByKey[botCacheKey(homeEnvId, mainBotId)] ?: toggles[SettingsControlIds.GOAT_BOT_SEPARATE_MEMORY] ?: false,
        autoWorker = hostToggles[SettingsControlIds.GOAT_BOT_AUTO_WORKER] ?: hostSettings?.optBoolean("autoWorker", false) ?: false,
        model = models.firstOrNull { it.id == activeModelId }?.label ?: activeModelId,
        askBeforeSwitching = toggles[SettingsControlIds.GOAT_BOT_ASK] ?: true,
        backupModels = cachedFallbacksByBot[botCacheKey(homeEnvId, mainBotId)].orEmpty().map { SettingsBackupModel(it.id, it.model, it.provider, true) },
        backupLimit = 3, members = members, mainBotId = mainBotId,
        mainBotName = mainProfile?.entry?.name ?: mainSummary?.name ?: "GOAT Bot",
        mainBotPurpose = mainProfile?.entry?.purpose ?: mainSummary?.roleSummary.orEmpty(),
        mainBotInstructions = cachedBotInstructionsByKey[botCacheKey(homeEnvId, mainBotId)].orEmpty(),
        homeEnvironmentId = homeEnvId,
        channelsHome = channelsHomeComputer(),
        modelProvider = parsedModel?.instanceId ?: mainSummary?.defaultProviderInstanceId.orEmpty(),
        modelChoices = models.map {
            val providerId = it.providerInstanceId ?: it.provider.lowercase(Locale.US)
            SettingsModelChoice(id = "$providerId:${it.id}", label = it.label, provider = providerId, modelSlug = it.id)
        },
        sessionRouting = cachedBotFastRoutingByKey[botCacheKey(homeEnvId, mainBotId)] ?: true,
    )
}
