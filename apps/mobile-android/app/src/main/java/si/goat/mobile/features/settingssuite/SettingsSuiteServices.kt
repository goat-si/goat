package si.goat.mobile.features.settingssuite

import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface SettingsSuiteService {
    suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot>
    suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot>
    suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot>
}

class UnconfiguredSettingsSuiteService : SettingsSuiteService {
    override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadSnapshot"))

    override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("apply"))

    override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("deleteAccount"))
}

class PreviewSettingsSuiteService(
    initial: SettingsSuiteSnapshot = SettingsSuiteFixtures.snapshot(),
    private val deletionPollsUntilDeleted: Int? = null,
) : SettingsSuiteService {
    private var current = initial
    private var remainingPolls: Int? = null

    override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> {
        val remaining = remainingPolls
        if (remaining != null) {
            if (remaining <= 1) {
                current = current.copy(account = current.account.copy(signedIn = false, meshBound = false, deleted = true, deletionInFlight = false))
                remainingPolls = null
            } else remainingPolls = remaining - 1
        }
        return M4CResult.Success(current)
    }

    override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> {
        val result = when (mutation) {
            is SettingsMutation.Toggle -> applyToggle(current, mutation.id, mutation.value)
            is SettingsMutation.Choose -> applyChoose(current, mutation.id, mutation.index)
            is SettingsMutation.Act -> applyAct(current, mutation.id)
            is SettingsMutation.Step -> applyStep(current, mutation.id, mutation.value)
            is SettingsMutation.RunConfirmed -> applyConfirmed(current, mutation.confirmation)
        }
        if (result is M4CResult.Success) current = result.value
        return result
    }

    override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> {
        val account = current.account
        val expected = account.email.trim()
        val emailOk = account.deletionPending || expected.isEmpty() || email.trim().equals(expected, ignoreCase = true)
        if (phrase != SettingsAccountDeletion.REQUIRED_PHRASE || !emailOk) {
            return M4CResult.Failure(
                M4CServiceError.ValidationFailed("Could not finish deleting your account. Please try again."),
            )
        }
        if (deletionPollsUntilDeleted != null) {
            remainingPolls = deletionPollsUntilDeleted
            current = current.copy(account = account.copy(deletionInFlight = true))
            return M4CResult.Success(current)
        }
        val next = current.copy(
            account = account.copy(signedIn = false, meshBound = false, deleted = true, deletionPending = false),
        )
        current = next
        return M4CResult.Success(next)
    }
}

private fun unknown(id: String): M4CResult<SettingsSuiteSnapshot> =
    M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown settings control $id."))

private fun outOfRange(id: String): M4CResult<SettingsSuiteSnapshot> =
    M4CResult.Failure(M4CServiceError.ValidationFailed("Choice $id is outside the available options."))

private fun applyToggle(snapshot: SettingsSuiteSnapshot, id: String, value: Boolean): M4CResult<SettingsSuiteSnapshot> {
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
        SettingsControlIds.NOTIFICATIONS_QUIET -> snapshot.copy(notifications = notifications.copy(quietHoursEnabled = value))
        SettingsControlIds.NOTIFICATIONS_NEEDS_YOU -> snapshot.copy(notifications = notifications.copy(needsYouBypassesQuietHours = value))
        SettingsControlIds.NOTIFICATIONS_ONLY_AWAY -> snapshot.copy(notifications = notifications.copy(onlyWhenAway = value))
        SettingsControlIds.GOAT_BOT_SHOW_THREADS -> snapshot.copy(goatBot = goatBot.copy(showGoatBotThreads = value))
        SettingsControlIds.GOAT_BOT_SEPARATE_MEMORY -> snapshot.copy(goatBot = goatBot.copy(keepMemorySeparate = value))
        SettingsControlIds.GOAT_BOT_AUTO_WORKER -> snapshot.copy(goatBot = goatBot.copy(autoWorker = value))
        SettingsControlIds.GOAT_BOT_ASK -> snapshot.copy(goatBot = goatBot.copy(askBeforeSwitching = value))
        SettingsControlIds.SERVER_PULL -> snapshot.copy(server = server.copy(automaticallyPull = value))
        SettingsControlIds.SERVER_CREDITS -> snapshot.copy(server = server.copy(removeAgentCredits = value))
        SettingsControlIds.SERVER_AWAKE -> snapshot.copy(server = server.copy(keepAwake = value))
        SettingsControlIds.SERVER_UPDATES -> snapshot.copy(server = server.copy(automaticServerUpdates = value))
        SettingsControlIds.SERVER_USAGE -> snapshot.copy(server = server.copy(shareUsageData = value))
        else -> return unknown(id)
    }
    return M4CResult.Success(next)
}

private fun applyChoose(snapshot: SettingsSuiteSnapshot, id: String, index: Int): M4CResult<SettingsSuiteSnapshot> {
    fun <T> pick(items: List<T>): T? = items.getOrNull(index)
    val next = when (id) {
        SettingsControlIds.APPEARANCE_SCHEME -> {
            val scheme = pick(SettingsColorScheme.entries) ?: return outOfRange(id)
            snapshot.copy(appearance = snapshot.appearance.copy(colorScheme = scheme))
        }
        SettingsControlIds.APPEARANCE_PALETTE -> {
            val palette = pick(SettingsThemePalette.entries) ?: return outOfRange(id)
            snapshot.copy(appearance = snapshot.appearance.copy(palette = palette))
        }
        SettingsControlIds.LANGUAGE_LOCALE -> {
            val locale = pick(SettingsLocale.entries) ?: return outOfRange(id)
            snapshot.copy(locale = locale)
        }
        SettingsControlIds.GROUPING_MODE -> {
            val mode = pick(SettingsProjectGrouping.entries) ?: return outOfRange(id)
            snapshot.copy(grouping = mode)
        }
        SettingsControlIds.FOLLOW_UP_BEHAVIOR -> {
            val behavior = pick(SettingsFollowUpBehavior.entries) ?: return outOfRange(id)
            snapshot.copy(followUp = behavior)
        }
        SettingsControlIds.THREAD_TOOL_CALLS -> {
            val visibility = pick(SettingsToolCallVisibility.entries) ?: return outOfRange(id)
            snapshot.copy(threadBehavior = snapshot.threadBehavior.copy(toolCalls = visibility))
        }
        SettingsControlIds.NOTIFICATIONS_FINISHED -> {
            val mode = pick(SettingsFinishedTurnAlerts.entries) ?: return outOfRange(id)
            snapshot.copy(notifications = snapshot.notifications.copy(finishedTurns = mode))
        }
        SettingsControlIds.NOTIFICATIONS_GRACE -> {
            val grace = pick(SettingsDesktopGrace.entries) ?: return outOfRange(id)
            snapshot.copy(notifications = snapshot.notifications.copy(desktopGrace = grace))
        }
        SettingsControlIds.SERVER_WORKSPACE -> {
            val workspace = pick(SettingsDefaultWorkspace.entries) ?: return outOfRange(id)
            snapshot.copy(server = snapshot.server.copy(defaultWorkspace = workspace))
        }
        SettingsControlIds.SERVER_PERMISSIONS -> {
            val permissions = pick(SettingsDefaultPermissions.entries) ?: return outOfRange(id)
            snapshot.copy(server = snapshot.server.copy(defaultPermissions = permissions))
        }
        SettingsControlIds.SERVER_STREAMING -> {
            val streaming = pick(SettingsResponseStreaming.entries) ?: return outOfRange(id)
            snapshot.copy(server = snapshot.server.copy(responseStreaming = streaming))
        }
        else -> return unknown(id)
    }
    return M4CResult.Success(next)
}

private fun applyStep(snapshot: SettingsSuiteSnapshot, id: String, value: Int): M4CResult<SettingsSuiteSnapshot> {
    fun inRange(range: IntRange) = if (value in range) null else outOfRange(id)
    inRange(
        when (id) {
            SettingsControlIds.APPEARANCE_TEXT_SIZE -> 11..22
            SettingsControlIds.APPEARANCE_TERMINAL_SIZE -> 8..24
            SettingsControlIds.APPEARANCE_CODE_SIZE -> 8..18
            SettingsControlIds.THREAD_INACTIVE_DAYS -> 1..90
            else -> return unknown(id)
        },
    )?.let { return it }
    val next = when (id) {
        SettingsControlIds.APPEARANCE_TEXT_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(textSizePt = value))
        SettingsControlIds.APPEARANCE_TERMINAL_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(terminalFontPt = value.toDouble()))
        SettingsControlIds.APPEARANCE_CODE_SIZE -> snapshot.copy(appearance = snapshot.appearance.copy(codeFontPt = value))
        SettingsControlIds.THREAD_INACTIVE_DAYS -> snapshot.copy(threadBehavior = snapshot.threadBehavior.copy(inactiveDays = value))
        else -> return unknown(id)
    }
    return M4CResult.Success(next)
}

private fun applyAct(snapshot: SettingsSuiteSnapshot, id: String): M4CResult<SettingsSuiteSnapshot> {
    if (id == SettingsControlIds.ACCOUNT_REFRESH) return M4CResult.Success(snapshot)
    if (id == SettingsControlIds.ABOUT_CHECK_UPDATES) {
        return M4CResult.Success(snapshot.copy(about = snapshot.about.copy(updateStatus = "You are up to date.")))
    }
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
    return unknown(id)
}

private fun applyConfirmed(snapshot: SettingsSuiteSnapshot, confirmation: SettingsConfirmation): M4CResult<SettingsSuiteSnapshot> {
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
    }
    return M4CResult.Success(next)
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
        machineName = "Studio Mac",
        deletionPending = false,
        activeRunsCount = 0,
    )

    fun snapshot(): SettingsSuiteSnapshot {
        val studio = SettingsEnvironment(
            id = "env-studio",
            label = "Studio Mac",
            kind = SettingsEnvironmentKind.GOAT2,
            displayUrl = "studio.local",
            connected = true,
            penTarget = "pen-studio",
            memoryReachable = true,
            platform = "macos",
        )
        val build = SettingsEnvironment(
            id = "env-build",
            label = "Build Box",
            kind = SettingsEnvironmentKind.GOAT2,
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
                SettingsMachine("env-studio", "Studio Mac", isHub = true, online = true, displayUrl = "studio.local"),
                SettingsMachine("env-build", "Build Box", isHub = false, online = true),
            ),
            caches = listOf(
                SettingsEnvironmentCache("env-studio", "Studio Mac", 5_242_880),
                SettingsEnvironmentCache("env-build", "Build Box", 2048),
            ),
            hubInputs = SettingsHubInputs(pairedCount = 2, fleetCount = 2),
            memory = listOf(SettingsMemoryItem("mem-1", "Prefers concise diffs", "machine")),
        )
    }
}
