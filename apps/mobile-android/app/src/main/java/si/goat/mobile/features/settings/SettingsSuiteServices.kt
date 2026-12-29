package si.goat.mobile.features.settings

import si.goat.mobile.features.settings.machines.EnvironmentDetailData
import si.goat.mobile.features.settings.memory.MemoryRemovedBackup
import si.goat.mobile.features.settings.memory.MemoryUndoResult
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2FileDraft
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryRun
import si.goat.mobile.features.settings.memory.SettingsMemoryV2SearchHit
import si.goat.mobile.preview.PREVIEW_AREA_MUTATIONS
import si.goat.mobile.features.settings.memory.PreviewMemoryUndoHelpers
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskBranchOption
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskWebhookSecretRotation
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailPreviewStore
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskPreviewStore
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.pages.SettingsVoiceModel
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.features.settings.pages.appearance
import si.goat.mobile.features.settings.account.machines
import si.goat.mobile.features.settings.pages.notifications
import si.goat.mobile.preview.previewApplyAct
import si.goat.mobile.preview.previewApplyChoose
import si.goat.mobile.preview.previewApplyConfirmed
import si.goat.mobile.preview.previewApplyStep
import si.goat.mobile.preview.previewApplyToggle
import si.goat.mobile.preview.previewDeleteArchivedThread
import si.goat.mobile.preview.previewUnknown
import si.goat.mobile.features.settings.pages.selected

interface SettingsSuiteService {
    suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot>
    suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot>
    suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot>

    /** RN ActiveWebSessionsSection.tsx:173 (`revokeActiveWebSession(target, { sessionId })`). */
    suspend fun revokeWebSession(sessionId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("revokeWebSession"))
    /** RN ActiveWebSessionsSection.tsx:195 (`revokeActiveWebSession(target, { all: true })`). */
    suspend fun revokeAllWebSessions(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("revokeAllWebSessions"))
    /** RN MobileSetupChecklistSection.tsx:223 (`updateMobilePreferencesAtom({ onboardingChecklistDismissed })`). */
    suspend fun setChecklistDismissed(dismissed: Boolean): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setChecklistDismissed"))
    /** RN MobileSetupChecklistSection.tsx:227 (`updateMobilePreferencesAtom({ onboardingCheckpointJson: null })`). */
    suspend fun resetChecklistProgress(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("resetChecklistProgress"))
    /** Revokes a standing grant or bot read-only allow strictly on [environmentId], refusing if that machine went offline or changed. */
    suspend fun revokeConnectorGrant(environmentId: String?, grantKey: String): M4CResult<SettingsSuiteSnapshot> =
        apply(SettingsMutation.Act(si.goat.mobile.features.settings.pages.SettingsControlIds.CONNECTOR_GRANT_REVOKE_PREFIX + grantKey))

    /** RN SettingsEnvironmentsRouteScreen.tsx:239 (`onReconnectEnvironment(environmentId)`). */
    suspend fun reconnectMachine(machineId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reconnectMachine"))

    /** True when toggling closed decisions in Decision inbox should immediately query the host. */
    val autoRefreshDecisionsOnToggle: Boolean get() = false

    /** Refresh decision inbox items (RN SettingsDecisionInboxRouteScreen.tsx:131-140, serverEnvironment.decisionItems). */
    suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("refreshDecisions"))
    /** Reset agent theme and layout on host (RN ThemeAppearanceSection.tsx:387, hostAppearanceAction resetToDefault). */
    suspend fun resetHostAppearance(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("resetHostAppearance"))
    /** Request OS notification permission (RN GoatBotLocalNotificationsSettings.tsx:36, requestAgentNotificationPermission). */
    suspend fun requestNotificationPermission(): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("requestNotificationPermission"))
    /** Send local test notification (RN GoatBotLocalNotificationsSettings.tsx:59, sendTestNotification). */
    suspend fun sendTestNotification(): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("sendTestNotification"))
    /**
     * Saves "Alerts from agents" on the GOAT Bot home computer, else the first connected one (RN
     * GoatBotLocalNotificationsSettings.tsx AgentAlertScopeSection): read goat2.notifications.get, send
     * goat2.notifications.update with that fresh copy and only agentScope changed, then read it back. The snapshot
     * carries the read-back value (an older computer drops the key and keeps all_agents), or a null agentScope when
     * it could not be read back. A refused update is a Failure with the computer's message. The delivery controls
     * ([apply]) likewise send the computer's current agentScope, never an older copy (HostNotificationSettingsSection.tsx).
     */
    suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setAgentAlertScope"))
    /** Load environment voice models & speech config (RN VoiceEnvironmentSettings.tsx:224-225). */
    suspend fun loadVoiceModels(environmentId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadVoiceModels"))
    /** Download an environment voice model (RN VoiceEnvironmentSettings.tsx:268, downloadEnvironmentSpeechModelEffect). */
    suspend fun downloadVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("downloadVoiceModel"))
    /** Select an installed environment voice model (RN VoiceEnvironmentSettings.tsx:272, configureEnvironmentSpeechEffect). */
    suspend fun selectVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("selectVoiceModel"))
    /** Remove an installed environment voice model (RN VoiceEnvironmentSettings.tsx:270, removeEnvironmentSpeechModelEffect). */
    suspend fun removeVoiceModel(environmentId: String, modelId: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("removeVoiceModel"))
    /** Link existing local voice model files on an environment (RN VoiceEnvironmentSettings.tsx:266, linkEnvironmentSpeechModelsEffect). */
    suspend fun linkVoiceModels(environmentId: String, path: String): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("linkVoiceModels"))
    /**
     * Permanently or soft-deletes an archived thread on its host environment.
     * RN call site: `apps/mobile/src/features/archive/ArchivedThreadsRouteScreen.tsx:66-67,81` ->
     * `apps/mobile/src/features/home/useThreadListActions.ts:160,219-223,306-312,978-979`
     * (`threadEnvironment.delete({ environmentId, input: { threadId } })`).
     */
    suspend fun deleteArchivedThread(
        environmentId: String,
        threadId: String,
    ): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("deleteArchivedThread"))

    /** Remove a memory item with backup content for undo (RN Goat2Memory.ts:20-24, readFile + removeFile). */
    suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("removeMemoryWithUndo"))
    /** Restore a removed memory file unless a conflicting file now exists (RN Goat2Memory.ts:26-33, writeFile). */
    suspend fun undoRemoveMemory(environmentId: String, path: String, content: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("undoRemoveMemory"))
    suspend fun loadMemoryFiles(environmentId: String): M4CResult<SettingsSuiteSnapshot> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadMemoryFiles"))
    suspend fun readMemoryFile(environmentId: String, path: String): M4CResult<SettingsMemoryV2FileDraft> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("readMemoryFile"))
    suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?): M4CResult<Pair<SettingsSuiteSnapshot, SettingsMemoryV2FileDraft>> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("writeMemoryFile"))
    suspend fun searchMemory(environmentId: String, query: String): M4CResult<List<SettingsMemoryV2SearchHit>> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("searchMemory"))
    suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter): M4CResult<List<SettingsMemoryV2HistoryRun>> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadMemoryHistoryRuns"))
    suspend fun revertMemoryHistoryRun(environmentId: String, runId: String): M4CResult<SettingsSuiteSnapshot> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("revertMemoryHistoryRun"))
    suspend fun updateMemoryConfig(environmentId: String, patch: SettingsMemoryV2ConfigPatch): M4CResult<SettingsSuiteSnapshot> = M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateMemoryConfig"))

    suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadEnvironmentDetail"))

    suspend fun setEnvironmentAsHub(environmentId: String): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setEnvironmentAsHub"))

    suspend fun reconnectEnvironment(environmentId: String): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reconnectEnvironment"))

    suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setEnvironmentEnabled"))

    suspend fun removeEnvironment(environmentId: String): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("removeEnvironment"))

    suspend fun updateWorktreeCleanup(environmentId: String, patch: WorktreeCleanupPatch): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateWorktreeCleanup"))

    suspend fun respondWorktreeCleanupPreview(
        environmentId: String,
        previewId: String,
        response: String,
    ): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("respondWorktreeCleanupPreview"))

    suspend fun checkEnvironmentUpdate(environmentId: String): M4CResult<String?> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("checkEnvironmentUpdate"))

    suspend fun updateEnvironmentServer(environmentId: String, targetVersion: String): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateEnvironmentServer"))

    suspend fun refreshEnvironmentProviders(environmentId: String): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("refreshEnvironmentProviders"))

    suspend fun updateEnvironmentProvider(
        environmentId: String,
        driver: String,
        instanceId: String,
    ): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateEnvironmentProvider"))

    suspend fun updateEnvironmentConnectionDetails(
        environmentId: String,
        label: String,
        displayUrl: String?,
    ): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateEnvironmentConnectionDetails"))

    suspend fun probeEnvironmentDirectConnection(environmentId: String): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("probeEnvironmentDirectConnection"))

    suspend fun addEnvironmentDirectAddress(
        environmentId: String,
        address: String,
    ): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("addEnvironmentDirectAddress"))

    suspend fun removeEnvironmentDirectAddress(
        environmentId: String,
        address: String,
    ): M4CResult<EnvironmentDetailData> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("removeEnvironmentDirectAddress"))

    suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadScheduledTaskEditorData"))

    suspend fun loadScheduledTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
    ): M4CResult<List<ScheduledTaskBranchOption>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadScheduledTaskBranches"))

    suspend fun upsertScheduledTask(
        environmentId: String,
        input: ScheduledTaskUpsertRequest,
    ): M4CResult<ScheduledTaskRecord> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("upsertScheduledTask"))

    suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setScheduledTaskEnabled"))

    suspend fun runScheduledTaskNow(environmentId: String, taskId: String): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("runScheduledTaskNow"))

    suspend fun deleteScheduledTask(environmentId: String, taskId: String): M4CResult<Unit> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("deleteScheduledTask"))

    /** Paired update_scheduled_task carries no unchanged fields. */
    suspend fun updateScheduledTask(environmentId: String, id: String, patch: SettingsTaskPatch): M4CResult<ScheduledTaskRecord> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("updateScheduledTask"))

    suspend fun rotateScheduledTaskWebhookToken(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskRecord> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("rotateScheduledTaskWebhookToken"))

    /**
     * Rotates a signed webhook routine's signing secret on a GOAT 2 host and returns the new secret once (RN
     * serverEnvironment.rotateScheduledTaskWebhookSecret, SettingsScheduledTasksRouteScreen.tsx:1077-1080,1180-1198).
     */
    suspend fun rotateScheduledTaskWebhookSecret(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskWebhookSecretRotation> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("rotateScheduledTaskWebhookSecret"))

    // ---- PAR-12: Secondary Settings RPCs (Webhooks, App Events, Computer Use, Skills, Bot Notes, Appearance) ----

    suspend fun listWebhookDeliveries(
        environmentId: String,
        scheduledTaskId: String,
        deliveryId: String? = null,
    ): M4CResult<List<WebhookDeliveryRecord>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("listWebhookDeliveries"))

    suspend fun replayWebhookDelivery(
        environmentId: String,
        scheduledTaskId: String,
        deliveryId: String,
    ): M4CResult<String> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("replayWebhookDelivery"))

    suspend fun testWebhookTask(
        environmentId: String,
        scheduledTaskId: String,
        body: String? = null,
    ): M4CResult<String> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("testWebhookTask"))

    suspend fun listAppEventCatalog(environmentId: String): M4CResult<List<AppEventCatalogEntry>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("listAppEventCatalog"))

    suspend fun listAppEventAttempts(
        environmentId: String,
        scheduledTaskId: String,
    ): M4CResult<List<AppEventAttemptRecord>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("listAppEventAttempts"))

    suspend fun testAppEventTask(
        environmentId: String,
        scheduledTaskId: String,
        text: String? = null,
    ): M4CResult<AppEventAttemptRecord> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("testAppEventTask"))

    suspend fun listComputerUseApps(
        environmentId: String,
        threadId: String,
    ): M4CResult<ComputerUseAppsResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("listComputerUseApps"))

    suspend fun computerUsePermissions(environmentId: String): M4CResult<ComputerUsePermissionsResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("computerUsePermissions"))

    suspend fun stopComputerUse(
        environmentId: String,
        reason: String? = null,
    ): M4CResult<ComputerUseControlStateResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("stopComputerUse"))

    suspend fun resumeComputerUse(environmentId: String): M4CResult<ComputerUseControlStateResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("resumeComputerUse"))

    suspend fun revokeComputerUseApp(
        environmentId: String,
        threadId: String,
        app: String,
    ): M4CResult<ComputerUseAppsResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("revokeComputerUseApp"))

    suspend fun rescanGlobalSkills(
        environmentId: String,
        threadId: String? = null,
        cwd: String? = null,
        includeBuiltIn: Boolean? = null,
    ): M4CResult<GlobalSkillsInventoryResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("rescanGlobalSkills"))

    suspend fun writeBotNotes(
        environmentId: String,
        botId: String,
        text: String,
        expectedRevision: String? = null,
    ): M4CResult<BotNotesWriteResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("writeBotNotes"))

    suspend fun readAppearance(environmentId: String): M4CResult<AppearanceSettingsResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("readAppearance"))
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
) : SettingsSuiteService, SettingsBeta16Service, SettingsBeta17Service {
    private var current = initial
    private var remainingPolls: Int? = null
    private val envDetailPreview = SettingsEnvironmentDetailPreviewStore({ current }, { current = it })
    internal val scheduledTaskPreview = SettingsScheduledTaskPreviewStore({ current }, { current = it })
    private val beta16Preview = PreviewSettingsBeta16Store()
    private val beta17Preview = PreviewHostModelFavoritesStore()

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
        val result = PREVIEW_AREA_MUTATIONS.firstNotNullOfOrNull { handle -> handle(current, mutation) } ?: when (mutation) {
            is SettingsMutation.Toggle -> previewApplyToggle(current, mutation.id, mutation.value)
            is SettingsMutation.Choose -> previewApplyChoose(current, mutation.id, mutation.index)
            is SettingsMutation.Act -> previewApplyAct(current, mutation.id)
            is SettingsMutation.Step -> previewApplyStep(current, mutation.id, mutation.value)
            is SettingsMutation.RunConfirmed -> previewApplyConfirmed(current, mutation.confirmation)
            is SettingsMutation.SubmitText -> previewUnknown(mutation.id)
            else -> previewUnknown(mutation.toString())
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

    override suspend fun revokeWebSession(sessionId: String): M4CResult<SettingsSuiteSnapshot> {
        if (current.webSessions.none { it.sessionId == sessionId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Web session"))
        }
        val next = current.copy(webSessions = current.webSessions.filter { it.sessionId != sessionId })
        current = next
        return M4CResult.Success(next)
    }

    override suspend fun revokeAllWebSessions(): M4CResult<SettingsSuiteSnapshot> {
        val next = current.copy(webSessions = emptyList())
        current = next
        return M4CResult.Success(next)
    }

    override suspend fun setChecklistDismissed(dismissed: Boolean): M4CResult<SettingsSuiteSnapshot> {
        val next = current.copy(checklist = current.checklist.copy(dismissed = dismissed))
        current = next
        return M4CResult.Success(next)
    }

    override suspend fun resetChecklistProgress(): M4CResult<SettingsSuiteSnapshot> {
        val next = current.copy(
            checklist = current.checklist.copy(
                recoveryAction = SettingsChecklistRecoveryAction.NONE,
                skippedStepIds = emptySet(),
            ),
        )
        current = next
        return M4CResult.Success(next)
    }

    override suspend fun reconnectMachine(machineId: String): M4CResult<SettingsSuiteSnapshot> {
        if (current.machines.none { it.id == machineId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Machine"))
        }
        val next = current.copy(
            machines = current.machines.map {
                if (it.id == machineId) it.copy(online = true, connectionState = "connected") else it
            },
        )
        current = next
        return M4CResult.Success(next)
    }

    override suspend fun refreshDecisions(includeClosed: Boolean): M4CResult<SettingsSuiteSnapshot> =
        M4CResult.Success(current)

    override suspend fun resetHostAppearance(): M4CResult<SettingsSuiteSnapshot> {
        current = current.copy(appearance = current.appearance.copy(hostThemeCustomized = false))
        return M4CResult.Success(current)
    }

    override suspend fun requestNotificationPermission(): M4CResult<SettingsSuiteSnapshot> {
        current = current.copy(
            notifications = current.notifications.copy(
                permission = SettingsNotificationPermission.ENABLED,
                botAlertsOnDevice = true,
            ),
        )
        return M4CResult.Success(current)
    }

    override suspend fun sendTestNotification(): M4CResult<Unit> = M4CResult.Success(Unit)

    override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope): M4CResult<SettingsSuiteSnapshot> {
        current = current.copy(notifications = current.notifications.copy(agentScope = scope))
        return M4CResult.Success(current)
    }

    override suspend fun loadVoiceModels(environmentId: String): M4CResult<SettingsSuiteSnapshot> {
        val env = current.environments.firstOrNull { it.id == environmentId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Environment"))
        if (!env.connected) {
            return M4CResult.Failure(M4CServiceError.Offline(SettingsMicrophoneModel.NOT_CONNECTED_ERROR))
        }
        return M4CResult.Success(current)
    }

    private fun updatePreviewVoiceModel(
        environmentId: String,
        modelId: String,
        requireInstalled: Boolean = false,
        transform: (SettingsVoiceModel) -> SettingsVoiceModel,
    ): M4CResult<SettingsSuiteSnapshot> {
        val voice = current.voiceModelsByEnvironment[environmentId]
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Voice environment"))
        val target = voice.models.firstOrNull { it.id == modelId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Voice model"))
        if (requireInstalled && !target.installed) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Install model before selecting it."))
        }
        val updated = voice.copy(models = voice.models.map(transform), error = null)
        current = current.copy(voiceModelsByEnvironment = current.voiceModelsByEnvironment + (environmentId to updated))
        return M4CResult.Success(current)
    }

    override suspend fun downloadVoiceModel(environmentId: String, modelId: String) =
        updatePreviewVoiceModel(environmentId, modelId) { if (it.id == modelId) it.copy(installed = true) else it }

    override suspend fun selectVoiceModel(environmentId: String, modelId: String) =
        updatePreviewVoiceModel(environmentId, modelId, requireInstalled = true) { it.copy(selected = it.id == modelId) }

    override suspend fun removeVoiceModel(environmentId: String, modelId: String) =
        updatePreviewVoiceModel(environmentId, modelId) {
            if (it.id == modelId) it.copy(installed = false, selected = false, linkedFrom = null) else it
        }

    override suspend fun linkVoiceModels(environmentId: String, path: String): M4CResult<SettingsSuiteSnapshot> {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Provide a model file or folder path."))
        }
        val voice = current.voiceModelsByEnvironment[environmentId]
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Voice environment"))
        val linked = SettingsVoiceModel(
            id = "linked-" + trimmed.hashCode().toUInt().toString(16),
            name = trimmed.substringAfterLast('/').ifBlank { trimmed },
            description = "Linked model",
            sizeBytes = 0L,
            installed = true,
            selected = false,
            linkedFrom = trimmed,
        )
        val updated = voice.copy(models = voice.models + linked, error = null)
        current = current.copy(voiceModelsByEnvironment = current.voiceModelsByEnvironment + (environmentId to updated))
        return M4CResult.Success(current)
    }

    override suspend fun deleteArchivedThread(
        environmentId: String,
        threadId: String,
    ): M4CResult<SettingsSuiteSnapshot> =
        previewDeleteArchivedThread(current, environmentId, threadId).also {
            if (it is M4CResult.Success) current = it.value
        }

    override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> =
        PreviewMemoryUndoHelpers.removeWithUndo(current, environmentId, memoryId).also {
            if (it is M4CResult.Success) current = it.value.first
        }

    override suspend fun undoRemoveMemory(environmentId: String, path: String, content: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> =
        PreviewMemoryUndoHelpers.undoRemove(current, environmentId, path, content).also {
            if (it is M4CResult.Success) current = it.value.first
        }
    override suspend fun loadMemoryFiles(environmentId: String) = M4CResult.Success(current)
    override suspend fun readMemoryFile(environmentId: String, path: String): M4CResult<SettingsMemoryV2FileDraft> {
        val text = current.memory.firstOrNull { it.path == path || it.id == path }?.text.orEmpty()
        return M4CResult.Success(SettingsMemoryV2FileDraft(environmentId, path, text, text, "preview-rev-1"))
    }
    override suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?): M4CResult<Pair<SettingsSuiteSnapshot, SettingsMemoryV2FileDraft>> {
        current = current.copy(memory = current.memory.map { if (it.path == path || it.id == path) it.copy(text = content) else it })
        return M4CResult.Success(current to SettingsMemoryV2FileDraft(environmentId, path, content, content, "preview-rev-2"))
    }
    override suspend fun searchMemory(environmentId: String, query: String) =
        M4CResult.Success(current.memory.filter { it.text.contains(query, true) || it.path.contains(query, true) }.map { SettingsMemoryV2SearchHit(it.path.ifBlank { it.id }, 1, it.text) })
    override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter) = M4CResult.Success(emptyList<SettingsMemoryV2HistoryRun>())
    override suspend fun revertMemoryHistoryRun(environmentId: String, runId: String) = M4CResult.Success(current)
    override suspend fun updateMemoryConfig(environmentId: String, patch: SettingsMemoryV2ConfigPatch): M4CResult<SettingsSuiteSnapshot> {
        val nextCfg = (current.memoryConfigByEnvironment[environmentId] ?: SettingsMemoryV2Config()).applyPatch(patch)
        current = current.copy(memoryConfigByEnvironment = current.memoryConfigByEnvironment + (environmentId to nextCfg))
        return M4CResult.Success(current)
    }
    override suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> =
        envDetailPreview.load(environmentId)

    override suspend fun setEnvironmentAsHub(environmentId: String): M4CResult<EnvironmentDetailData> =
        envDetailPreview.setAsHub(environmentId)

    override suspend fun reconnectEnvironment(environmentId: String): M4CResult<EnvironmentDetailData> =
        envDetailPreview.reconnect(environmentId)

    override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): M4CResult<EnvironmentDetailData> =
        envDetailPreview.setEnabled(environmentId, enabled)

    override suspend fun removeEnvironment(environmentId: String): M4CResult<Unit> =
        envDetailPreview.remove(environmentId)

    override suspend fun updateWorktreeCleanup(environmentId: String, patch: WorktreeCleanupPatch): M4CResult<EnvironmentDetailData> =
        envDetailPreview.updateWorktreeCleanup(environmentId, patch)

    override suspend fun respondWorktreeCleanupPreview(
        environmentId: String,
        previewId: String,
        response: String,
    ): M4CResult<EnvironmentDetailData> = envDetailPreview.respondWorktreeCleanupPreview(environmentId, previewId, response)

    override suspend fun checkEnvironmentUpdate(environmentId: String): M4CResult<String?> =
        envDetailPreview.checkUpdate(environmentId)

    override suspend fun updateEnvironmentServer(environmentId: String, targetVersion: String): M4CResult<EnvironmentDetailData> =
        envDetailPreview.updateServer(environmentId, targetVersion)

    override suspend fun refreshEnvironmentProviders(environmentId: String): M4CResult<EnvironmentDetailData> =
        envDetailPreview.refreshProviders(environmentId)

    override suspend fun updateEnvironmentProvider(
        environmentId: String,
        driver: String,
        instanceId: String,
    ): M4CResult<EnvironmentDetailData> = envDetailPreview.updateProvider(environmentId, driver, instanceId)

    override suspend fun updateEnvironmentConnectionDetails(
        environmentId: String,
        label: String,
        displayUrl: String?,
    ): M4CResult<EnvironmentDetailData> = envDetailPreview.updateConnectionDetails(environmentId, label, displayUrl)

    override suspend fun probeEnvironmentDirectConnection(environmentId: String): M4CResult<EnvironmentDetailData> =
        envDetailPreview.probeDirectConnection(environmentId)

    override suspend fun addEnvironmentDirectAddress(
        environmentId: String,
        address: String,
    ): M4CResult<EnvironmentDetailData> = envDetailPreview.addDirectAddress(environmentId, address)

    override suspend fun removeEnvironmentDirectAddress(
        environmentId: String,
        address: String,
    ): M4CResult<EnvironmentDetailData> = envDetailPreview.removeDirectAddress(environmentId, address)

    override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> =
        scheduledTaskPreview.loadCatalog()

    override suspend fun loadScheduledTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
    ): M4CResult<List<ScheduledTaskBranchOption>> =
        scheduledTaskPreview.loadBranches(environmentId, projectId, query)

    override suspend fun upsertScheduledTask(
        environmentId: String,
        input: ScheduledTaskUpsertRequest,
    ): M4CResult<ScheduledTaskRecord> = scheduledTaskPreview.upsert(environmentId, input)

    override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean): M4CResult<Unit> =
        when (val result = scheduledTaskPreview.patch(environmentId, taskId, SettingsTaskPatch(enabled = enabled))) {
            is M4CResult.Success -> M4CResult.Success(Unit)
            is M4CResult.Failure -> result
        }

    override suspend fun runScheduledTaskNow(environmentId: String, taskId: String): M4CResult<Unit> =
        scheduledTaskPreview.runNow(environmentId, taskId)

    override suspend fun deleteScheduledTask(environmentId: String, taskId: String): M4CResult<Unit> =
        scheduledTaskPreview.delete(environmentId, taskId)

    override suspend fun updateScheduledTask(environmentId: String, id: String, patch: SettingsTaskPatch) =
        scheduledTaskPreview.patch(environmentId, id, patch)

    override suspend fun rotateScheduledTaskWebhookToken(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskRecord> = scheduledTaskPreview.rotateWebhookToken(environmentId, taskId)

    override suspend fun rotateScheduledTaskWebhookSecret(
        environmentId: String,
        taskId: String,
    ): M4CResult<ScheduledTaskWebhookSecretRotation> = scheduledTaskPreview.rotateWebhookSecret(environmentId, taskId)

    private val previewComputerUseApps = mutableMapOf("thread-1" to mutableListOf("Mail", "Notes"))
    private var previewComputerUseStopped = false
    private var previewBotNotesRevision = "rev-1"

    override suspend fun listWebhookDeliveries(environmentId: String, scheduledTaskId: String, deliveryId: String?) = M4CResult.Success(listOf(WebhookDeliveryRecord(deliveryId ?: "whdel-1", "delivered", "2026-12-20T00:00:00Z")))
    override suspend fun replayWebhookDelivery(environmentId: String, scheduledTaskId: String, deliveryId: String) = M4CResult.Success("replayed-$deliveryId")
    override suspend fun testWebhookTask(environmentId: String, scheduledTaskId: String, body: String?) = M4CResult.Success("test-$scheduledTaskId")
    override suspend fun listAppEventCatalog(environmentId: String) = M4CResult.Success(listOf(AppEventCatalogEntry("github.push", "GitHub Push", "Branch push events"), AppEventCatalogEntry("ci.failed", "CI Failed", "Workflow failure events")))
    override suspend fun listAppEventAttempts(environmentId: String, scheduledTaskId: String) = M4CResult.Success(listOf(AppEventAttemptRecord("att-1", true, "matched")))
    override suspend fun testAppEventTask(environmentId: String, scheduledTaskId: String, text: String?) = M4CResult.Success(AppEventAttemptRecord("att-test-1", true, "tested"))
    override suspend fun listComputerUseApps(environmentId: String, threadId: String) = M4CResult.Success(ComputerUseAppsResult(threadId, previewComputerUseApps[threadId].orEmpty().map { ComputerUseAppRecord(it) }))
    override suspend fun computerUsePermissions(environmentId: String) = M4CResult.Success(ComputerUsePermissionsResult("macos", "granted", "granted", "granted", null, 1_765_065_600_000L))
    override suspend fun stopComputerUse(environmentId: String, reason: String?): M4CResult<ComputerUseControlStateResult> { previewComputerUseStopped = true; return M4CResult.Success(ComputerUseControlStateResult(true, reason)) }
    override suspend fun resumeComputerUse(environmentId: String): M4CResult<ComputerUseControlStateResult> { previewComputerUseStopped = false; return M4CResult.Success(ComputerUseControlStateResult(false)) }
    override suspend fun revokeComputerUseApp(environmentId: String, threadId: String, app: String): M4CResult<ComputerUseAppsResult> { val list = previewComputerUseApps.getOrPut(threadId) { mutableListOf() }; list.removeAll { it.equals(app, ignoreCase = true) }; return M4CResult.Success(ComputerUseAppsResult(threadId, list.map { ComputerUseAppRecord(it) })) }
    override suspend fun rescanGlobalSkills(environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?) = M4CResult.Success(GlobalSkillsInventoryResult(listOf(GlobalSkillEntry("goat2", "GOAT 2 development skill", builtIn = true))))
    override suspend fun writeBotNotes(environmentId: String, botId: String, text: String, expectedRevision: String?): M4CResult<BotNotesWriteResult> { previewBotNotesRevision = "rev-${previewBotNotesRevision.hashCode().toUInt().toString(16)}"; return M4CResult.Success(BotNotesWriteResult(previewBotNotesRevision, text.lines().count { it.isNotBlank() }, false)) }
    override suspend fun readAppearance(environmentId: String) = M4CResult.Success(AppearanceSettingsResult(current.appearance.palette.name.lowercase(), current.appearance.colorScheme.name.lowercase(), org.json.JSONObject()))
    override suspend fun fetchLiveVoiceByokProviders(environmentId: String) = M4CResult.Success(beta16Preview.fetchByok(environmentId))
    override suspend fun saveLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider, apiKey: String) = beta16Preview.saveByokKey(environmentId, provider, apiKey)
    override suspend fun removeLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = beta16Preview.removeByokKey(environmentId, provider)
    override suspend fun updateLiveVoiceByokSettings(environmentId: String, settings: si.goat.mobile.features.settings.pages.LiveVoiceSettings) = beta16Preview.updateByokSettings(environmentId, settings)
    override suspend fun fetchLiveVoiceByokProviderVoices(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = M4CResult.Success(beta16Preview.fetchVoices(environmentId, provider))
    override suspend fun loadServerControls(environmentId: String) = M4CResult.Success(beta16Preview.loadServerControls(environmentId, current.server))
    override suspend fun loadComputerUseReadiness(environmentId: String) = M4CResult.Success(si.goat.mobile.features.settings.pages.ServerControlsComputerUseReadiness("Computer Use is ready on this computer.", emergencyStopped = previewComputerUseStopped))
    override suspend fun updateServerControls(environmentId: String, patch: si.goat.mobile.features.settings.pages.ServerControlsPatch): M4CResult<SettingsServerControls> { val next = beta16Preview.updateServerControls(environmentId, current.server, patch); current = current.copy(server = next); return M4CResult.Success(next) }
    override suspend fun loadGlobalAndBuiltInSkills(environmentId: String) = M4CResult.Success(beta16Preview.loadSkills(environmentId))
    override suspend fun loadHostModelFavorites(environmentId: String?) = beta17Preview.load(current, environmentId)
    override suspend fun updateHostModelFavorites(environmentId: String, changes: List<HostModelFavoriteChange>) = beta17Preview.update(environmentId, changes)
}
