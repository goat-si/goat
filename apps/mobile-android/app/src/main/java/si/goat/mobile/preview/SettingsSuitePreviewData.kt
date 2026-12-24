package si.goat.mobile.preview

import si.goat.mobile.features.pairing.pairing.PreviewPairingHost
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsAccountPlan
import si.goat.mobile.features.settings.SettingsAccountState
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.pages.SettingsAppearanceModel
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsDefaultPermissions
import si.goat.mobile.features.settings.SettingsDefaultWorkspace
import si.goat.mobile.features.settings.SettingsDesktopGrace
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsEnvironmentCache
import si.goat.mobile.features.settings.SettingsEnvironmentKind
import si.goat.mobile.features.settings.SettingsFinishedTurnAlerts
import si.goat.mobile.features.settings.SettingsFollowUpBehavior
import si.goat.mobile.features.settings.SettingsHubFailoverState
import si.goat.mobile.features.settings.SettingsHubInputs
import si.goat.mobile.features.settings.SettingsLocale
import si.goat.mobile.features.settings.SettingsMachine
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsNotificationPrefs
import si.goat.mobile.features.settings.SettingsPairedDevice
import si.goat.mobile.features.settings.SettingsProjectGrouping
import si.goat.mobile.features.settings.SettingsResponseStreaming
import si.goat.mobile.features.settings.notifications.SettingsReturnKeyBehavior
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsThemePalette
import si.goat.mobile.features.settings.SettingsToolCallVisibility
import si.goat.mobile.features.settings.SettingsWebSession
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.pages.appearance
import si.goat.mobile.features.settings.pages.applyAppearancePreviewMutation
import si.goat.mobile.features.settings.bot.applyAutomationAndProjectPreviewMutation
import si.goat.mobile.features.settings.notifications.applyNotificationsPreviewMutation
import si.goat.mobile.features.settings.pages.applyProjectAndArchivePreviewMutation
import si.goat.mobile.features.settings.pages.archived
import si.goat.mobile.features.settings.bot.goatBot
import si.goat.mobile.features.settings.pages.grouping
import si.goat.mobile.features.settings.account.handleAccountAreaMutation
import si.goat.mobile.features.settings.pages.keyboard
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.memory.memory
import si.goat.mobile.features.settings.pages.notifications

/**
 * The Preview machines, from the same source as the shell and the pairing pages (PreviewPairingHost and
 * PreviewFixtures), so the demo shows one fleet.
 */
internal val PREVIEW_STUDIO_LABEL: String
    get() = PreviewPairingHost.DEMO_CONNECTIONS.environments.first { it.environmentId == "env-studio" }.label
internal val PREVIEW_BUILDER_LABEL: String
    get() = PreviewFixtures.initialHosts.first { it.id == "host-cc03-ts" }.name

/** Preview mutation handlers and fixture data for PreviewSettingsSuiteService (split for the 600-line cap). */
internal fun previewUnknown(id: String): M4CResult<SettingsSuiteSnapshot> =
    M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown settings control $id."))

internal fun previewOutOfRange(id: String): M4CResult<SettingsSuiteSnapshot> =
    M4CResult.Failure(M4CServiceError.ValidationFailed("Choice $id is outside the available options."))

internal fun previewApplyToggle(snapshot: SettingsSuiteSnapshot, id: String, value: Boolean): M4CResult<SettingsSuiteSnapshot> {
    val thread = snapshot.threadBehavior
    val appearance = snapshot.appearance
    val notifications = snapshot.notifications
    val goatBot = snapshot.goatBot
    val server = snapshot.server
    val next = when (id) {
        SettingsControlIds.THREAD_USE_LAST_PROJECT -> snapshot.copy(threadBehavior = thread.copy(useLastProject = value))
        SettingsControlIds.THREAD_SHOW_GOAT_BOT -> snapshot.copy(threadBehavior = thread.copy(showGoatBotThreads = value))
        SettingsControlIds.THREAD_RESUME_LIMITS -> snapshot.copy(threadBehavior = thread.copy(resumeAfterUsageLimits = value))
        SettingsControlIds.THREAD_SNOOZE -> snapshot.copy(threadBehavior = thread.copy(snoozeUntilLimitsReset = value))
        SettingsControlIds.THREAD_AUTO_SETTLE_MERGED -> snapshot.copy(threadBehavior = thread.copy(autoSettleMerged = value))
        SettingsControlIds.THREAD_AUTO_SETTLE_INACTIVE -> snapshot.copy(threadBehavior = thread.copy(autoSettleInactive = value))
        SettingsControlIds.THREAD_WORKING_SECTION -> snapshot.copy(threadBehavior = thread.copy(workingSection = value))
        SettingsControlIds.APPEARANCE_MATERIAL_YOU -> snapshot.copy(appearance = appearance.copy(useMaterialYou = value))
        SettingsControlIds.APPEARANCE_SYNC_COMPUTER -> snapshot.copy(appearance = appearance.copy(syncComputerTheme = value))
        SettingsControlIds.APPEARANCE_RENDER_MATH -> snapshot.copy(appearance = appearance.copy(renderMath = value))
        SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM -> snapshot.copy(appearance = appearance.copy(terminalCustomFont = value))
        SettingsControlIds.APPEARANCE_CODE_CUSTOM -> snapshot.copy(appearance = appearance.copy(codeCustomFont = value))
        SettingsControlIds.APPEARANCE_WORD_BREAK -> snapshot.copy(appearance = appearance.copy(codeWordBreak = value))
        SettingsControlIds.NOTIFICATIONS_BOT_ALERTS -> snapshot.copy(notifications = notifications.copy(botAlertsOnDevice = value))
        SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE,
        "notifications.hideLockScreenContent" -> snapshot.copy(notifications = notifications.copy(lockScreenHideContent = value))
        SettingsControlIds.NOTIFICATIONS_QUIET -> snapshot.copy(notifications = notifications.copy(quietHoursEnabled = value))
        SettingsControlIds.NOTIFICATIONS_NEEDS_YOU -> snapshot.copy(notifications = notifications.copy(needsYouBypassesQuietHours = value))
        SettingsControlIds.NOTIFICATIONS_ONLY_AWAY -> snapshot.copy(notifications = notifications.copy(onlyWhenAway = value))
        SettingsControlIds.KEYBOARD_PROMPT_SUGGESTIONS -> snapshot.copy(keyboard = snapshot.keyboard.copy(promptSuggestions = value))
        SettingsControlIds.GOAT_BOT_SHOW_THREADS -> snapshot.copy(goatBot = goatBot.copy(showGoatBotThreads = value))
        SettingsControlIds.GOAT_BOT_SEPARATE_MEMORY -> snapshot.copy(goatBot = goatBot.copy(keepMemorySeparate = value))
        SettingsControlIds.GOAT_BOT_AUTO_WORKER -> snapshot.copy(goatBot = goatBot.copy(autoWorker = value))
        SettingsControlIds.GOAT_BOT_ASK -> snapshot.copy(goatBot = goatBot.copy(askBeforeSwitching = value))
        SettingsControlIds.SERVER_PULL -> snapshot.copy(server = server.copy(automaticallyPull = value))
        SettingsControlIds.SERVER_CREDITS -> snapshot.copy(server = server.copy(removeAgentCredits = value))
        SettingsControlIds.SERVER_AWAKE -> snapshot.copy(server = server.copy(keepAwake = value))
        SettingsControlIds.SERVER_UPDATES -> snapshot.copy(server = server.copy(automaticServerUpdates = value))
        SettingsControlIds.SERVER_USAGE -> snapshot.copy(server = server.copy(shareUsageData = value))
        else -> return previewUnknown(id)
    }
    return M4CResult.Success(next)
}

internal fun previewApplyChoose(snapshot: SettingsSuiteSnapshot, id: String, index: Int): M4CResult<SettingsSuiteSnapshot> {
    fun <T> pick(items: List<T>): T? = items.getOrNull(index)
    val next = when (id) {
        SettingsControlIds.APPEARANCE_SCHEME -> {
            val scheme = pick(SettingsColorScheme.entries) ?: return previewOutOfRange(id)
            snapshot.copy(appearance = snapshot.appearance.copy(colorScheme = scheme))
        }
        SettingsControlIds.APPEARANCE_PALETTE -> {
            val palette = pick(SettingsThemePalette.entries) ?: return previewOutOfRange(id)
            snapshot.copy(appearance = snapshot.appearance.copy(palette = palette))
        }
        SettingsControlIds.LANGUAGE_LOCALE -> {
            val locale = pick(SettingsLocale.entries) ?: return previewOutOfRange(id)
            snapshot.copy(locale = locale)
        }
        SettingsControlIds.GROUPING_MODE -> {
            val mode = pick(SettingsProjectGrouping.entries) ?: return previewOutOfRange(id)
            snapshot.copy(grouping = mode)
        }
        SettingsControlIds.FOLLOW_UP_BEHAVIOR -> {
            val behavior = pick(SettingsFollowUpBehavior.entries) ?: return previewOutOfRange(id)
            snapshot.copy(followUp = behavior)
        }
        SettingsControlIds.THREAD_TOOL_CALLS -> {
            val visibility = pick(SettingsToolCallVisibility.entries) ?: return previewOutOfRange(id)
            snapshot.copy(threadBehavior = snapshot.threadBehavior.copy(toolCalls = visibility))
        }
        SettingsControlIds.NOTIFICATIONS_FINISHED -> {
            val mode = pick(SettingsFinishedTurnAlerts.entries) ?: return previewOutOfRange(id)
            snapshot.copy(notifications = snapshot.notifications.copy(finishedTurns = mode))
        }
        SettingsControlIds.NOTIFICATIONS_AGENT_SCOPE -> {
            val scope = pick(SettingsAgentAlertScope.entries) ?: return previewOutOfRange(id)
            snapshot.copy(notifications = snapshot.notifications.copy(agentScope = scope))
        }
        SettingsControlIds.KEYBOARD_RETURN_KEY -> {
            val key = pick(SettingsReturnKeyBehavior.entries) ?: return previewOutOfRange(id)
            snapshot.copy(keyboard = snapshot.keyboard.copy(returnKey = key))
        }
        SettingsControlIds.NOTIFICATIONS_GRACE -> {
            val grace = pick(SettingsDesktopGrace.entries) ?: return previewOutOfRange(id)
            snapshot.copy(notifications = snapshot.notifications.copy(desktopGrace = grace))
        }
        SettingsControlIds.SERVER_WORKSPACE -> {
            val workspace = pick(SettingsDefaultWorkspace.entries) ?: return previewOutOfRange(id)
            snapshot.copy(server = snapshot.server.copy(defaultWorkspace = workspace))
        }
        SettingsControlIds.SERVER_PERMISSIONS -> {
            val permissions = pick(SettingsDefaultPermissions.entries) ?: return previewOutOfRange(id)
            snapshot.copy(server = snapshot.server.copy(defaultPermissions = permissions))
        }
        SettingsControlIds.SERVER_STREAMING -> {
            val streaming = pick(SettingsResponseStreaming.entries) ?: return previewOutOfRange(id)
            snapshot.copy(server = snapshot.server.copy(responseStreaming = streaming))
        }
        else -> return previewUnknown(id)
    }
    return M4CResult.Success(next)
}

internal fun previewApplyStep(snapshot: SettingsSuiteSnapshot, id: String, value: Int): M4CResult<SettingsSuiteSnapshot> {
    fun inRange(range: IntRange) = if (value in range) null else previewOutOfRange(id)
    inRange(
        when (id) {
            SettingsControlIds.APPEARANCE_TEXT_SIZE -> SettingsAppearanceModel.TEXT_SIZE_RANGE
            SettingsControlIds.APPEARANCE_TERMINAL_SIZE -> 6..14
            SettingsControlIds.APPEARANCE_CODE_SIZE -> SettingsAppearanceModel.CODE_SIZE_RANGE
            SettingsControlIds.THREAD_INACTIVE_DAYS -> 1..90
            else -> return previewUnknown(id)
        },
    )?.let { return it }
    val next = when (id) {
        SettingsControlIds.APPEARANCE_TEXT_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(textSizePt = value))
        SettingsControlIds.APPEARANCE_TERMINAL_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(terminalFontPt = value.toDouble()))
        SettingsControlIds.APPEARANCE_CODE_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(codeFontPt = value))
        SettingsControlIds.THREAD_INACTIVE_DAYS -> snapshot.copy(threadBehavior = snapshot.threadBehavior.copy(inactiveDays = value))
        else -> return previewUnknown(id)
    }
    return M4CResult.Success(next)
}

internal fun previewApplyAct(snapshot: SettingsSuiteSnapshot, id: String): M4CResult<SettingsSuiteSnapshot> {
    if (id == SettingsControlIds.ACCOUNT_REFRESH) return M4CResult.Success(snapshot)
    val approvalId = when {
        id.startsWith("connector.approve.") -> id.removePrefix("connector.approve.")
        id.startsWith("connector.deny.") -> id.removePrefix("connector.deny.")
        else -> null
    }
    if (approvalId != null) {
        if (snapshot.connectorApprovals.none { it.id == approvalId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Connector approval"))
        }
        return M4CResult.Success(snapshot.copy(connectorApprovals = snapshot.connectorApprovals.filter { it.id != approvalId }))
    }
    return previewUnknown(id)
}

internal fun previewApplyConfirmed(snapshot: SettingsSuiteSnapshot, confirmation: SettingsConfirmation): M4CResult<SettingsSuiteSnapshot> {
    val next = when (confirmation) {
        is SettingsConfirmation.SignOut -> snapshot.copy(account = snapshot.account.copy(signedIn = false))
        is SettingsConfirmation.UnbindMesh -> snapshot.copy(account = snapshot.account.copy(signedIn = false, meshBound = false))
        is SettingsConfirmation.RevokeDevice -> {
            if (snapshot.devices.none { it.id == confirmation.deviceId }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Paired device"))
            }
            snapshot.copy(devices = snapshot.devices.map { if (it.id == confirmation.deviceId) it.copy(revoked = true) else it })
        }
        is SettingsConfirmation.ClearEnvironmentCache -> {
            if (snapshot.caches.none { it.id == confirmation.environmentId }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Environment cache"))
            }
            snapshot.copy(caches = snapshot.caches.map { if (it.id == confirmation.environmentId) it.copy(bytes = 0) else it })
        }
        SettingsConfirmation.ClearAllCaches -> snapshot.copy(caches = snapshot.caches.map { it.copy(bytes = 0) })
        is SettingsConfirmation.ForgetMemory -> {
            if (snapshot.memory.none { it.id == confirmation.memoryId }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Memory"))
            }
            snapshot.copy(memory = snapshot.memory.filter { it.id != confirmation.memoryId })
        }
        is SettingsConfirmation.AllowBackupModel -> {
            if (snapshot.goatBot.backupModels.none { it.id == confirmation.model }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Backup model"))
            }
            val models = snapshot.goatBot.backupModels.map { if (it.id == confirmation.model) it.copy(allowed = true) else it }
            snapshot.copy(goatBot = snapshot.goatBot.copy(backupModels = models))
        }
        is SettingsConfirmation.ArchiveBot -> {
            if (snapshot.goatBot.members.none { it.id == confirmation.botId }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Bot"))
            }
            val members = snapshot.goatBot.members.map { if (it.id == confirmation.botId) it.copy(archived = true) else it }
            snapshot.copy(goatBot = snapshot.goatBot.copy(members = members))
        }
        is SettingsConfirmation.RemoveProject -> {
            val matches = snapshot.hubInputs.selectedProjectLabel == confirmation.projectLabel ||
                snapshot.projectGroups.any { it.label == confirmation.projectLabel }
            if (!matches) return M4CResult.Failure(M4CServiceError.NotFound("Project"))
            snapshot.copy(hubInputs = snapshot.hubInputs.copy(selectedProjectLabel = null))
        }
        is SettingsConfirmation.PromoteHub -> {
            if (snapshot.machines.none { it.id == confirmation.machineId }) {
                return M4CResult.Failure(M4CServiceError.NotFound("Machine"))
            }
            snapshot.copy(
                machines = snapshot.machines.map { it.copy(isHub = it.id == confirmation.machineId) },
                hubFailover = SettingsHubFailoverState(),
            )
        }
        is SettingsConfirmation.ResetBotMemory -> snapshot
        is SettingsConfirmation.RemoveCheckout -> snapshot
        is SettingsConfirmation.DeleteArchivedThread -> return previewDeleteArchivedThread(
            snapshot,
            confirmation.environmentId,
            confirmation.threadId,
        )
    }
    return M4CResult.Success(next)
}

internal fun previewDeleteArchivedThread(
    snapshot: SettingsSuiteSnapshot,
    environmentId: String,
    threadId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val target = snapshot.archived.firstOrNull {
        it.id == threadId && (environmentId.isBlank() || it.environmentId.isBlank() || it.environmentId == environmentId)
    } ?: return M4CResult.Failure(M4CServiceError.NotFound("Archived thread"))
    return M4CResult.Success(snapshot.copy(archived = snapshot.archived.filterNot { it === target }))
}

object SettingsSuiteFixtures {
    fun account(): SettingsAccountState = SettingsAccountState(
        signedIn = true,
        displayName = "Avery Chen",
        email = "avery@example.com",
        accountId = "acct_avery_chen_001234",
        providerLabel = "Google",
        plan = SettingsAccountPlan.PRO,
        meshBound = true,
        machineName = PREVIEW_STUDIO_LABEL,
        deletionPending = false,
        activeRunsCount = 0,
    )

    fun snapshot(): SettingsSuiteSnapshot {
        val studio = SettingsEnvironment(
            id = "env-studio",
            label = PREVIEW_STUDIO_LABEL,
            kind = SettingsEnvironmentKind.GOAT2,
            mobileRoutineCrud = true, settingsWrite = true, canOperateRoutines = true,
            canToggleRoutines = true, canRunRoutines = true,
            displayUrl = "studio.local",
            connected = true,
            penTarget = "pen-studio",
            memoryReachable = true,
            platform = "macos",
        )
        val build = SettingsEnvironment(
            id = "env-build",
            label = PREVIEW_BUILDER_LABEL,
            kind = SettingsEnvironmentKind.GOAT2,
            mobileRoutineCrud = true, settingsWrite = true, canOperateRoutines = true,
            canToggleRoutines = true, canRunRoutines = true,
            connected = true,
            penTarget = "pen-build",
        )
        return SettingsSuiteSnapshot(
            environments = listOf(studio, build),
            account = account(),
            devices = listOf(
                SettingsPairedDevice(
                    id = "phone-avery",
                    name = "Avery Phone",
                    platformLabel = "android",
                    isMeshComputer = false,
                    isCurrent = false,
                    connected = true,
                ),
            ),
            machines = listOf(
                SettingsMachine("env-studio", PREVIEW_STUDIO_LABEL, isHub = true, online = true, displayUrl = "studio.local"),
                SettingsMachine("env-build", PREVIEW_BUILDER_LABEL, isHub = false, online = true),
            ),
            caches = listOf(
                SettingsEnvironmentCache("env-studio", PREVIEW_STUDIO_LABEL, 5_242_880),
                SettingsEnvironmentCache("env-build", PREVIEW_BUILDER_LABEL, 2048),
            ),
            hubInputs = SettingsHubInputs(pairedCount = 2, fleetCount = 2),
            notifications = SettingsNotificationPrefs(
                agentScope = SettingsAgentAlertScope.ALL_AGENTS,
                canWriteNotifications = true,
            ),
            memory = listOf(SettingsMemoryItem("mem-1", "Prefers concise diffs", "machine", environmentId = "env-studio", path = "USER.md")),
            voiceModelsByEnvironment = SettingsMicrophoneModel.previewVoiceStates(),
            webSessions = listOf(
                SettingsWebSession(
                    sessionId = "web-1",
                    origin = "https://app.goat.si",
                    browserLabel = "Chrome on macOS",
                    ipRegion = "San Francisco, US",
                    connected = true,
                    remainingLabel = "42m left",
                ),
            ),
        )
    }
}

/**
 * Preview handlers that page areas add for the mutations of their own controls, tried before the shared
 * handlers in PreviewSettingsSuiteService.apply. Each returns null for a mutation it does not own. Add one line per area file.
 */
internal val PREVIEW_AREA_MUTATIONS: List<(SettingsSuiteSnapshot, SettingsMutation) -> M4CResult<SettingsSuiteSnapshot>?> = listOf(
    ::handleAccountAreaMutation,
    ::applyAppearancePreviewMutation,
    ::applyNotificationsPreviewMutation,
    ::applyAutomationAndProjectPreviewMutation,
    ::applyProjectAndArchivePreviewMutation,
)
