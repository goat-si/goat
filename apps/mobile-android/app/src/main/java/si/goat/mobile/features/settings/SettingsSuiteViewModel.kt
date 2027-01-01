package si.goat.mobile.features.settings

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.settings.notifications.InMemoryLockScreenPreviewStore
import si.goat.mobile.features.settings.memory.InMemoryUndoNoticeStore
import si.goat.mobile.features.settings.memory.MemoryReconnectAction
import si.goat.mobile.features.settings.memory.MemoryShrinkRule
import si.goat.mobile.features.settings.memory.MemoryUndoController
import si.goat.mobile.features.settings.memory.MemoryUndoNoticeStore
import si.goat.mobile.features.settings.memory.MemoryUndoRunner
import si.goat.mobile.features.settings.memory.NewMemoryPage
import si.goat.mobile.features.settings.memory.SettingsMemoryPresentation
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Config
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch
import si.goat.mobile.features.settings.memory.SettingsMemoryV2ControlIds
import si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter
import si.goat.mobile.features.settings.memory.SettingsMemoryV2Tab
import si.goat.mobile.features.settings.memory.afterPermanentForget
import si.goat.mobile.features.settings.memory.basedOnTheirs
import si.goat.mobile.features.settings.memory.launchCreateMemoryPageOp
import si.goat.mobile.features.settings.memory.launchSaveMemoryV2DraftOp
import si.goat.mobile.features.settings.memory.withTheirVersion
import si.goat.mobile.features.settings.scheduledtasks.ScheduledListController
import si.goat.mobile.core.i18n.SettingsAppLocaleStore
import si.goat.mobile.features.settings.pages.SettingsAppThemeStore
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsDecisionsModel
import si.goat.mobile.features.settings.notifications.SettingsLockScreenPreviewStore
import si.goat.mobile.features.settings.pages.SettingsMicrophoneModel
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.notifications.SettingsNotificationPrivacyController
import si.goat.mobile.features.settings.notifications.SettingsNotificationsModel
import si.goat.mobile.features.settings.account.account
import si.goat.mobile.core.i18n.appLocaleWriteFor
import si.goat.mobile.features.settings.pages.appThemeWriteFor
import si.goat.mobile.features.settings.pages.notifications
import si.goat.mobile.features.settings.pages.runAppThemeWrite

sealed interface SettingsSuiteLoadState {
    data object Idle : SettingsSuiteLoadState
    data object Loading : SettingsSuiteLoadState
    data class Loaded(val snapshot: SettingsSuiteSnapshot) : SettingsSuiteLoadState
    data class Failed(val message: String) : SettingsSuiteLoadState
}

class SettingsSuiteViewModel(
    private val service: SettingsSuiteService = UnconfiguredSettingsSuiteService(),
    private val memoryUndoStore: MemoryUndoNoticeStore = InMemoryUndoNoticeStore(),
    /** The app's theme preferences; when set, Appearance's theme controls read and write them (N6-302). */
    private val appThemeStore: SettingsAppThemeStore? = null,
    /** The app's per-app locale store; when set, Language reads and writes it (N8-205). */
    private val appLocaleStore: SettingsAppLocaleStore? = null,
    /** This device's lock-screen preview choice, AppPreferences.notificationPrivacy (R13-01). */
    private val lockScreenStore: SettingsLockScreenPreviewStore = InMemoryLockScreenPreviewStore(),
    /** Live workspace snapshot stream for reactive paired-host & connection refreshes without app restart. */
    private val workspaceFlow: StateFlow<si.goat.mobile.core.models.WorkspaceSnapshot>? = null,
) : ViewModel() {
    internal val useDeviceAlertPreferences: Boolean = service !is PreviewSettingsSuiteService
    private val state = MutableStateFlow(
        SettingsSuiteUiState(appLocale = appLocaleStore?.locale?.value, lockScreenPreview = lockScreenStore.current),
    )
    val uiState: StateFlow<SettingsSuiteUiState> = state.asStateFlow()
    internal val scheduledList = ScheduledListController(service, viewModelScope)
    val beta16 = SettingsBeta16Controller(service, viewModelScope) { committed ->
        state.update { current -> current.withVisibleSnapshot { it.copy(server = committed) } }
    }
    val modelFavorites = SettingsModelFavoritesController(service, viewModelScope)
    private var cachedProviderAuthController: si.goat.mobile.features.settings.provideraccounts.ProviderAuthController? = null
    internal fun providerAuthController(): si.goat.mobile.features.settings.provideraccounts.ProviderAuthController? =
        cachedProviderAuthController ?: si.goat.mobile.features.settings.provideraccounts.ProviderAuthClientRegistry.resolve(service)
            ?.let { si.goat.mobile.features.settings.provideraccounts.ProviderAuthController(it, viewModelScope) }
            ?.also { cachedProviderAuthController = it }
    private var loadGeneration = 0
    private var archiveRefreshGeneration = 0
    private var memoryFilesGeneration = 0
    private var memoryEditorGeneration = 0
    private var memorySearchGeneration = 0
    private var memoryHistoryGeneration = 0
    private val pendingMemoryConfigs = PendingMemoryConfigQueue()
    private val writeMutex = Mutex()
    private val notificationPrivacy =
        SettingsNotificationPrivacyController(state, service, lockScreenStore, viewModelScope, writeMutex) { ++loadGeneration }

    private val observers = SettingsSuiteObservers(
        viewModelScope, state, service, workspaceFlow, appThemeStore, appLocaleStore, lockScreenStore,
    ) { load(preserveStatus = true) }

    internal fun setScreenVisible(visible: Boolean) = observers.setScreenVisible(visible)

    internal fun refreshIfLoaded(reloadRemote: Boolean = true) = observers.refreshIfLoaded(reloadRemote)

    fun load(preserveStatus: Boolean = false) {
        val generation = ++loadGeneration
        launchSettingsLoadOp(viewModelScope, state, service, memoryUndoStore, preserveStatus, { generation == loadGeneration }, ::reconcileQueuedMemoryUndo)
    }

    fun setQuery(query: String) = state.update { it.copy(query = query) }

    fun setScope(scope: SettingsScope) {
        LiveSettingsSuiteRuntimeBindings.updateScope(scope)
        state.update { it.copy(scope = scope) }
        if (modelFavorites.state.value.snapshot != null) modelFavorites.load()
    }

    fun updateDeletionForm(form: SettingsDeletionForm) = state.update { it.copy(deletionForm = form) }

    fun setRevealAccountId(revealed: Boolean) = state.update { it.copy(revealAccountId = revealed) }

    fun setShowAnsweredDecisions(show: Boolean) = state.update { it.copy(showAnsweredDecisions = show) }

    fun setArchivedQuery(query: String) = state.update { it.copy(archivedQuery = query) }

    fun setLicenseQuery(query: String) = state.update { it.copy(licenseQuery = query) }

    fun setArchivedNewestFirst(newestFirst: Boolean) = state.update { it.copy(archivedNewestFirst = newestFirst) }

    fun setChannelPlatformFilter(platform: SettingsChannelPlatform?) =
        state.update { it.copy(channelPlatformFilter = platform) }

    fun setArchivedEnvironmentId(environmentId: String?) =
        state.update { it.copy(archivedEnvironmentId = environmentId) }

    /** Pull-to-Refresh for Archived threads (`S2-P1-13`): refreshes snapshot with honest `isRefreshing` state. */
    fun refreshArchivedThreads() = launchRefreshArchivedThreadsOp(
        viewModelScope,
        state,
        service,
        { ++archiveRefreshGeneration },
        { archiveRefreshGeneration },
        { ++loadGeneration },
        { loadGeneration },
        { it.withReconciledScope() },
    )

    fun dismissBanners() = state.update { it.copy(actionErrorMessage = null, statusBannerMessage = null) }

    fun refreshDecisions() = runSnapshotOp(
        call = { service.refreshDecisions(state.value.showAnsweredDecisions) },
        onSuccess = { current, snapshot -> current.copy(loadState = SettingsSuiteLoadState.Loaded(snapshot), actionErrorMessage = null) },
        onFailure = { current, message -> current.copy(actionErrorMessage = message.ifBlank { SettingsDecisionsModel.LOAD_ERROR }) },
    )

    fun resetHostAppearance() = runSnapshotOp(
        call = { service.resetHostAppearance() },
        onSuccess = { current, snapshot -> current.copy(loadState = SettingsSuiteLoadState.Loaded(snapshot), actionErrorMessage = null) },
    )

    fun requestNotificationPermission() = runSnapshotOp(
        call = { service.requestNotificationPermission() },
        onSuccess = { current, snapshot ->
            val denied = snapshot.notifications.permission == SettingsNotificationPermission.DISABLED
            current.copy(
                loadState = SettingsSuiteLoadState.Loaded(snapshot),
                actionErrorMessage = if (denied) SettingsNotificationsModel.PERMISSION_DENIED_MESSAGE else null,
            )
        },
        onFailure = { current, message ->
            current.copy(actionErrorMessage = message.ifBlank { SettingsNotificationsModel.PERMISSION_FAILED_MESSAGE })
        },
    )

    fun sendTestNotification() {
        state.update { it.copy(testNotificationSent = false, activeMutations = it.activeMutations + 1) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (service.sendTestNotification()) {
                        is M4CResult.Success -> state.update {
                            it.copy(
                                testNotificationSent = true,
                                actionErrorMessage = null,
                                statusBannerMessage = SettingsNotificationsModel.TEST_SENT_SUBTITLE,
                            )
                        }
                        is M4CResult.Failure -> state.update {
                            it.copy(
                                testNotificationSent = false,
                                actionErrorMessage = SettingsNotificationsModel.TEST_FAILED_MESSAGE,
                            )
                        }
                    }
                }
            } finally {
                state.update { it.copy(activeMutations = it.activeMutations - 1) }
            }
        }
    }

    fun selectVoiceEnvironment(environmentId: String) = runSnapshotOp(
        before = { it.copy(selectedVoiceEnvironmentId = environmentId, voiceErrorMessage = null, voiceBusy = true) },
        after = { it.copy(voiceBusy = false) },
        call = { service.loadVoiceModels(environmentId) },
        onSuccess = { current, snapshot -> current.copy(loadState = SettingsSuiteLoadState.Loaded(snapshot), voiceErrorMessage = null) },
        onFailure = { current, message -> current.copy(voiceErrorMessage = message.ifBlank { SettingsMicrophoneModel.LOAD_ERROR }) },
    )

    fun activateVoiceModel(environmentId: String, modelId: String, installed: Boolean) = runVoiceMutation(environmentId) {
        if (installed) service.selectVoiceModel(environmentId, modelId) else service.downloadVoiceModel(environmentId, modelId)
    }

    fun removeVoiceModel(environmentId: String, modelId: String) = runVoiceMutation(environmentId) {
        service.removeVoiceModel(environmentId, modelId)
    }

    fun linkVoiceModels(environmentId: String, path: String) {
        val trimmed = path.trim()
        if (trimmed.isEmpty()) return
        runVoiceMutation(environmentId, clearLinkPathOnSuccess = true) { service.linkVoiceModels(environmentId, trimmed) }
    }

    private fun runVoiceMutation(
        environmentId: String,
        clearLinkPathOnSuccess: Boolean = false,
        operation: suspend () -> M4CResult<SettingsSuiteSnapshot>,
    ) {
        val env = state.value.visibleSnapshot?.environments?.firstOrNull { it.id == environmentId }
        if (env != null && !env.connected) {
            state.update { it.copy(voiceErrorMessage = SettingsMicrophoneModel.NOT_CONNECTED_ERROR) }
            return
        }
        runSnapshotOp(
            before = { it.copy(voiceBusy = true, voiceErrorMessage = null) },
            after = { it.copy(voiceBusy = false) },
            call = operation,
            onSuccess = { current, snapshot ->
                current.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    voiceErrorMessage = null,
                    voiceLinkPath = if (clearLinkPathOnSuccess) "" else current.voiceLinkPath,
                )
            },
            onFailure = { current, message -> current.copy(voiceErrorMessage = message.ifBlank { SettingsMicrophoneModel.UPDATE_ERROR }) },
        )
    }

    fun request(confirmation: SettingsConfirmation) = state.update { it.copy(pendingConfirmation = confirmation) }

    fun cancelConfirmation() = state.update { it.copy(pendingConfirmation = null) }

    fun confirm(confirmation: SettingsConfirmation) {
        if (state.value.pendingConfirmation != confirmation) return
        state.update { it.copy(pendingConfirmation = null) }
        if (confirmation is SettingsConfirmation.ForgetMemory && confirmation.permanent) {
            runSnapshotOp(
                call = { service.apply(SettingsMutation.RunConfirmed(confirmation)) },
                onSuccess = { current, snapshot -> current.afterPermanentForget(confirmation, snapshot) },
            )
            return
        }
        if (confirmation is SettingsConfirmation.ForgetMemory) {
            runMemoryUndoOp { start -> MemoryUndoRunner.forgetWithUndoTransform(service, start, confirmation.memoryId, confirmation.environmentId) }
            return
        }
        if (confirmation is SettingsConfirmation.DeleteArchivedThread) {
            runSnapshotOp(call = { service.deleteArchivedThread(confirmation.environmentId, confirmation.threadId) })
            return
        }
        apply(SettingsMutation.RunConfirmed(confirmation))
    }

    fun apply(mutation: SettingsMutation) {
        if (mutation is SettingsMutation.Toggle && (
                mutation.id == SettingsControlIds.NOTIFICATIONS_LOCK_SCREEN_HIDE ||
                    mutation.id == "notifications.hideLockScreenContent"
            )) {
            notificationPrivacy.handle(mutation)
            if (service is PreviewSettingsSuiteService) {
                viewModelScope.launch {
                    when (val result = service.apply(mutation)) {
                        is M4CResult.Success -> state.update { it.copy(loadState = SettingsSuiteLoadState.Loaded(result.value)) }
                        is M4CResult.Failure -> state.update { it.copy(actionErrorMessage = result.error.message) }
                    }
                }
            }
            state.update { current ->
                current.withVisibleSnapshot { it.copy(notifications = it.notifications.copy(lockScreenHideContent = mutation.value)) }
            }
            return
        }
        if (notificationPrivacy.handle(mutation)) return
        val localeStore = appLocaleStore
        val localeWrite = localeStore?.let { appLocaleWriteFor(mutation) }
        if (localeStore != null && localeWrite != null) {
            val error = localeStore.setLocale(localeWrite)
            state.update { it.copy(appLocale = localeStore.locale.value, actionErrorMessage = error) }
            return
        }
        val themeStore = appThemeStore
        val themeWrite = themeStore?.let { appThemeWriteFor(mutation, it.dynamicColorAvailable) }
        if (themeStore != null && themeWrite != null) {
            state.update { it.copy(activeMutations = it.activeMutations + 1, actionErrorMessage = null) }
            viewModelScope.launch {
                try {
                    val error = runAppThemeWrite(themeStore, themeWrite)
                    if (error != null) state.update { it.copy(actionErrorMessage = error) }
                } finally {
                    state.update { it.copy(activeMutations = it.activeMutations - 1) }
                }
            }
            return
        }
        if (mutation is SettingsMutation.Toggle && mutation.id == SettingsControlIds.DECISIONS_SHOW_ANSWERED) {
            setShowAnsweredDecisions(mutation.value)
            if (service.autoRefreshDecisionsOnToggle) refreshDecisions()
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.DECISIONS_SHOW_ANSWERED) {
            setShowAnsweredDecisions(!state.value.showAnsweredDecisions)
            if (service.autoRefreshDecisionsOnToggle) refreshDecisions()
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.DECISIONS_REFRESH) {
            refreshDecisions()
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.APPEARANCE_AGENT_RESET) {
            resetHostAppearance()
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.NOTIFICATIONS_ALLOW) {
            requestNotificationPermission()
            return
        }
        if (mutation is SettingsMutation.Toggle && mutation.id == SettingsControlIds.NOTIFICATIONS_BOT_ALERTS && mutation.value) {
            val loaded = state.value.visibleSnapshot
            if (loaded != null && loaded.notifications.permission != SettingsNotificationPermission.ENABLED) {
                requestNotificationPermission()
                return
            }
        }
        if (mutation is SettingsMutation.Act && mutation.id == SettingsControlIds.NOTIFICATIONS_SEND_TEST) {
            sendTestNotification()
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id.startsWith(SettingsMicrophoneModel.ENV_PREFIX)) {
            selectVoiceEnvironment(mutation.id.removePrefix(SettingsMicrophoneModel.ENV_PREFIX))
            return
        }
        if (mutation is SettingsMutation.Act) {
            SettingsMicrophoneModel.parseScopedModelId(mutation.id, SettingsMicrophoneModel.MODEL_PREFIX)?.let { (envId, modelId) ->
                val snapshot = state.value.visibleSnapshot
                val installed = snapshot?.voiceModelsByEnvironment?.get(envId)?.models?.firstOrNull { it.id == modelId }?.installed == true
                activateVoiceModel(envId, modelId, installed)
                return
            }
            SettingsMicrophoneModel.parseScopedModelId(mutation.id, SettingsMicrophoneModel.REMOVE_PREFIX)?.let { (envId, modelId) ->
                removeVoiceModel(envId, modelId)
                return
            }
        }
        if (mutation is SettingsMutation.SubmitText && mutation.id.startsWith(SettingsMicrophoneModel.LINK_PREFIX)) {
            linkVoiceModels(mutation.id.removePrefix(SettingsMicrophoneModel.LINK_PREFIX), mutation.text)
            return
        }
        if (mutation is SettingsMutation.Choose && mutation.id == SettingsMemoryV2ControlIds.TAB_CHOICE) {
            SettingsMemoryV2Tab.entries.getOrNull(mutation.index)?.let(::selectMemoryV2Tab)
            return
        }
        if (mutation is SettingsMutation.Choose && mutation.id == SettingsMemoryV2ControlIds.HISTORY_FILTER) {
            SettingsMemoryV2HistoryFilter.entries.getOrNull(mutation.index)?.let(::selectMemoryV2HistoryFilter)
            return
        }
        if (mutation is SettingsMutation.Act && mutation.id.startsWith(SettingsMemoryV2ControlIds.SELECT_ENV_PREFIX)) {
            selectMemoryV2Environment(mutation.id.removePrefix(SettingsMemoryV2ControlIds.SELECT_ENV_PREFIX))
            return
        }
        if (mutation is SettingsMutation.Act) {
            when (mutation.id) {
                SettingsMemoryPresentation.UNDO_ACTION_ID -> {
                    val undo = state.value.memoryUndo ?: return
                    if (undo.queued && !undo.failed) cancelQueuedMemoryUndo() else undoMemoryRemove()
                    return
                }
                SettingsMemoryPresentation.UNDO_CANCEL_ID -> { cancelQueuedMemoryUndo(); return }
                SettingsMemoryPresentation.DISMISS_INTERRUPTED_ID -> {
                    state.update { it.copy(interruptedMemoryUndo = null) }
                    return
                }
            }
        }
        if (launchPhoneSettingOp(viewModelScope, state, service, mutation)) return
        val busyAction = when ((mutation as? SettingsMutation.RunConfirmed)?.confirmation) {
            is SettingsConfirmation.SignOut -> SettingsAccountBusyAction.LOGOUT
            is SettingsConfirmation.UnbindMesh -> SettingsAccountBusyAction.UNBIND
            else -> null
        }
        val revokingDevice = ((mutation as? SettingsMutation.RunConfirmed)?.confirmation as? SettingsConfirmation.RevokeDevice)
        val confirmedResetBanner = confirmedBotResetBannerFor(mutation)
        state.update {
            it.copy(
                activeMutations = it.activeMutations + 1,
                actionErrorMessage = null,
                statusBannerMessage = if (confirmedResetBanner != null) null else it.statusBannerMessage,
                accountBusyAction = busyAction ?: it.accountBusyAction,
                revokingDeviceId = revokingDevice?.deviceId ?: it.revokingDeviceId,
            )
        }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.apply(mutation)) {
                        is M4CResult.Success -> {
                            ++loadGeneration
                            state.update {
                                it.copy(
                                    loadState = SettingsSuiteLoadState.Loaded(result.value),
                                    statusBannerMessage = confirmedResetBanner ?: it.statusBannerMessage,
                                    deviceRevokeNotice = if (revokingDevice != null) "Revoked ${revokingDevice.name}." else it.deviceRevokeNotice,
                                ).withReconciledScope()
                            }
                        }
                        is M4CResult.Failure -> state.update { notificationPrivacy.failed(it, mutation, result.error.message) }
                    }
                }
            } finally {
                state.update {
                    it.copy(
                        activeMutations = (it.activeMutations - 1).coerceAtLeast(0),
                        accountBusyAction = if (busyAction != null) null else it.accountBusyAction,
                        revokingDeviceId = if (revokingDevice != null) null else it.revokingDeviceId,
                    )
                }
            }
        }
    }

    fun submitDeletion() {
        val current = state.value
        if (current.isMutating) return
        val snapshot = (current.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
        if (snapshot == null) {
            state.update {
                it.copy(actionErrorMessage = "Could not reach your paired computer.", statusBannerMessage = null)
            }
            return
        }
        val primary = SettingsAccountDeletion.primaryEnvironment(snapshot.environments)
        val allowed = SettingsAccountDeletion.canSubmit(
            snapshot.account,
            current.deletionForm,
            hasPrimaryEnvironment = primary != null,
            hasTarget = primary?.penTarget != null,
            inFlight = false,
        )
        if (!allowed) return
        val form = current.deletionForm
        state.update { it.copy(deletionForm = form.copy(submitting = true), actionErrorMessage = null) }
        state.update { it.copy(activeMutations = it.activeMutations + 1) }
        viewModelScope.launch {
            var needsError = false
            try {
                var polling = false
                writeMutex.withLock {
                    val latest = state.value
                    val latestSnapshot = (latest.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
                    val latestPrimary = latestSnapshot?.let { SettingsAccountDeletion.primaryEnvironment(it.environments) }
                    val valid = latestSnapshot != null && SettingsAccountDeletion.canSubmit(
                        latestSnapshot.account, latest.deletionForm.copy(submitting = false),
                        hasPrimaryEnvironment = latestPrimary != null,
                        hasTarget = latestPrimary?.penTarget != null,
                        inFlight = latest.activeMutations > 1,
                    )
                    if (!valid) return@withLock
                    needsError = true
                    when (val result = service.deleteAccount(latest.deletionForm.email, latest.deletionForm.phrase)) {
                        is M4CResult.Failure -> {
                            val message = if (result.error is M4CServiceError.Offline) {
                                "Could not reach your paired computer."
                            } else {
                                "Could not finish deleting your account. Please try again."
                            }
                            state.update { it.copy(actionErrorMessage = message, statusBannerMessage = null) }
                            needsError = false
                        }
                        is M4CResult.Success -> {
                            ++loadGeneration
                            updateDeletionSnapshot(result.value)
                            polling = result.value.account.deletionInFlight && !result.value.account.deleted
                            needsError = polling
                        }
                    }
                }
                if (polling) {
                    for (attempt in 1..15) {
                        delay(2_000)
                        val generation = loadGeneration
                        val polled = withTimeoutOrNull(10_000) { service.loadSnapshot() }
                        if (polled is M4CResult.Success) {
                            writeMutex.withLock {
                                if (generation == loadGeneration) {
                                    ++loadGeneration
                                    updateDeletionSnapshot(polled.value)
                                    if (!polled.value.account.deletionInFlight || polled.value.account.deleted) {
                                        polling = false
                                        needsError = false
                                    }
                                }
                            }
                            if (!polling) break
                        }
                    }
                }
            } finally {
                state.update { latest -> latest.copy(
                    activeMutations = latest.activeMutations - 1,
                    deletionForm = latest.deletionForm.copy(submitting = false),
                    actionErrorMessage = if (needsError) "Could not finish deleting your account. Please try again." else latest.actionErrorMessage,
                ) }
            }
        }
    }

    private fun updateDeletionSnapshot(snapshot: SettingsSuiteSnapshot) {
        state.update { latest -> applyDeletionSnapshot(latest, snapshot) }
    }

    /** Refreshes account status through the service (RN SettingsAccountRouteScreen.tsx:139-163). */
    fun refreshAccountStatus() = apply(SettingsMutation.Act(SettingsControlIds.ACCOUNT_REFRESH))

    /** Revokes a single active temporary web session (RN ActiveWebSessionsSection.tsx:166-186). */
    fun revokeWebSession(sessionId: String) {
        val current = state.value
        if (current.revokingWebSessionId != null || current.revokingAllWebSessions) return
        runSnapshotOp(
            before = { it.copy(revokingWebSessionId = sessionId, webSessionNotice = null) },
            after = { it.copy(revokingWebSessionId = null) },
            call = { service.revokeWebSession(sessionId) },
            onSuccess = { state, snapshot ->
                state.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    webSessionNotice = if (snapshot.webSessionsPendingRevokeNotice) null else "Temporary web session revoked.",
                )
            },
        )
    }

    /** Revokes all active temporary web sessions (RN ActiveWebSessionsSection.tsx:188-208). */
    fun revokeAllWebSessions() {
        val current = state.value
        if (current.revokingWebSessionId != null || current.revokingAllWebSessions) return
        runSnapshotOp(
            before = { it.copy(revokingAllWebSessions = true, webSessionNotice = null) },
            after = { it.copy(revokingAllWebSessions = false) },
            call = { service.revokeAllWebSessions() },
            onSuccess = { state, snapshot ->
                state.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    webSessionNotice = if (snapshot.webSessionsPendingRevokeNotice) null else "All temporary web sessions revoked.",
                )
            },
        )
    }

    /** Persists Setup checklist collapsed state (RN MobileSetupChecklistSection.tsx:220-224). */
    fun setChecklistDismissed(dismissed: Boolean) = runSnapshotOp(call = { service.setChecklistDismissed(dismissed) })

    /** Resets interrupted onboarding recovery progress (RN MobileSetupChecklistSection.tsx:226-228). */
    fun resetChecklistProgress() = runSnapshotOp(call = { service.resetChecklistProgress() })

    /** Retries connecting to an offline machine/Hub (RN SettingsEnvironmentsRouteScreen.tsx:239). */
    fun reconnectMachine(machineId: String) = runSnapshotOp(call = { service.reconnectMachine(machineId) })

    /**
     * One host call that returns a fresh snapshot, serialized with the other writes and counted in
     * activeMutations. Success invalidates an older in-flight load (its generation) and stores the snapshot.
     */
    private fun runSnapshotOp(
        before: (SettingsSuiteUiState) -> SettingsSuiteUiState = { it },
        after: (SettingsSuiteUiState) -> SettingsSuiteUiState = { it },
        call: suspend () -> M4CResult<SettingsSuiteSnapshot>,
        onSuccess: (SettingsSuiteUiState, SettingsSuiteSnapshot) -> SettingsSuiteUiState =
            { current, snapshot -> current.copy(loadState = SettingsSuiteLoadState.Loaded(snapshot)) },
        onFailure: (SettingsSuiteUiState, String) -> SettingsSuiteUiState =
            { current, message -> current.copy(actionErrorMessage = message) },
        afterSuccess: (() -> Unit)? = null,
    ) = launchSettingsSnapshotOp(viewModelScope, writeMutex, state, { ++loadGeneration }, { it.withReconciledScope() }, before, after, call, onSuccess, onFailure, afterSuccess)

    fun selectMemoryV2Environment(environmentId: String?) {
        ++memoryFilesGeneration
        ++memoryEditorGeneration
        ++memorySearchGeneration
        ++memoryHistoryGeneration
        state.update {
            it.copy(
                memoryV2EnvironmentId = environmentId,
                memoryV2Editor = null,
                memoryV2SearchHits = emptyList(),
                memoryV2Searching = false,
                memoryV2SearchedQuery = null,
                memoryV2HistoryRuns = emptyList(),
                memoryV2HistoryLoading = false,
                memoryV2HistoryLoaded = false,
            )
        }
    }

    fun selectMemoryV2Tab(tab: SettingsMemoryV2Tab) {
        state.update { it.copy(memoryV2Tab = tab) }
    }

    fun selectMemoryV2HistoryFilter(filter: SettingsMemoryV2HistoryFilter) {
        if (filter == state.value.memoryV2HistoryFilter) return
        // An answer that is still on its way belongs to the filter before.
        ++memoryHistoryGeneration
        state.update {
            it.copy(
                memoryV2HistoryFilter = filter, memoryV2HistoryRuns = emptyList(), memoryV2HistoryLoading = false, memoryV2HistoryLoaded = false,
            )
        }
    }

    fun loadMemoryFiles(environmentId: String) {
        val gen = ++memoryFilesGeneration
        viewModelScope.launch {
            when (val res = service.loadMemoryFiles(environmentId)) {
                is M4CResult.Success -> {
                    if (gen != memoryFilesGeneration) return@launch
                    ++loadGeneration
                    state.update { it.copy(loadState = SettingsSuiteLoadState.Loaded(res.value)).withReconciledScope() }
                }
                is M4CResult.Failure -> {
                    if (gen != memoryFilesGeneration) return@launch
                    state.update { it.copy(actionErrorMessage = res.error.message) }
                }
            }
        }
    }

    fun openMemoryV2Editor(environmentId: String, path: String) {
        val gen = ++memoryEditorGeneration
        viewModelScope.launch {
            when (val res = service.readMemoryFile(environmentId, path)) {
                is M4CResult.Success -> {
                    if (gen != memoryEditorGeneration) return@launch
                    state.update { it.copy(memoryV2Editor = res.value, actionErrorMessage = null) }
                }
                is M4CResult.Failure -> {
                    if (gen != memoryEditorGeneration) return@launch
                    state.update { it.copy(actionErrorMessage = res.error.message) }
                }
            }
        }
    }

    fun updateMemoryV2DraftContent(content: String) {
        state.update { current -> current.copy(memoryV2Editor = current.memoryV2Editor?.copy(content = content, error = null)) }
    }

    fun closeMemoryV2Editor() {
        ++memoryEditorGeneration
        state.update { it.copy(memoryV2Editor = null) }
    }

    /** A cut the computer would refuse is asked about first; [allowShrink] is the person's answer. */
    fun saveMemoryV2Draft(allowShrink: Boolean = false) {
        val draft = state.value.memoryV2Editor ?: return
        if (draft.saving || draft.conflict != null) return
        if (!allowShrink && MemoryShrinkRule.needsConfirmation(draft.originalContent, draft.content)) {
            state.update { it.copy(memoryV2Editor = draft.copy(confirmsShrink = true)) }
            return
        }
        val gen = ++memoryEditorGeneration
        launchSaveMemoryV2DraftOp(
            scope = viewModelScope,
            writeMutex = writeMutex,
            state = state,
            service = service,
            draft = draft,
            allowShrink = allowShrink,
            gen = gen,
            currentEditorGen = { memoryEditorGeneration },
            bumpLoadGeneration = { ++loadGeneration },
            reconcile = { it.withReconciledScope() },
        )
    }

    fun dismissMemoryShrink() = state.update { it.copy(memoryV2Editor = it.memoryV2Editor?.copy(confirmsShrink = false)) }

    fun loadTheirMemory() = state.update { it.copy(memoryV2Editor = it.memoryV2Editor?.withTheirVersion()) }

    /** Saves this text over the version the person was just told about. A still newer one conflicts again. */
    fun keepMyMemory() {
        state.update { it.copy(memoryV2Editor = it.memoryV2Editor?.basedOnTheirs()) }
        if (state.value.memoryV2Editor?.canSave == true) saveMemoryV2Draft()
    }

    fun createMemoryPage(environmentId: String, page: NewMemoryPage) {
        if (state.value.memoryV2Editor?.dirty == true) return
        launchCreateMemoryPageOp(
            viewModelScope, writeMutex, state, service, environmentId, page, ++memoryEditorGeneration,
            { memoryEditorGeneration }, { ++loadGeneration }, { it.withReconciledScope() },
        )
    }

    fun searchMemoryV2(environmentId: String, query: String) {
        val clean = query.trim()
        val gen = ++memorySearchGeneration
        if (clean.isEmpty()) {
            state.update { it.copy(memoryV2SearchHits = emptyList(), memoryV2Searching = false, memoryV2SearchedQuery = null) }
            return
        }
        state.update { it.copy(memoryV2Searching = true) }
        viewModelScope.launch {
            when (val res = service.searchMemory(environmentId, clean)) {
                is M4CResult.Success -> {
                    if (gen != memorySearchGeneration) return@launch
                    state.update { it.copy(memoryV2SearchHits = res.value, memoryV2Searching = false, memoryV2SearchedQuery = clean) }
                }
                is M4CResult.Failure -> {
                    if (gen != memorySearchGeneration) return@launch
                    state.update { it.copy(memoryV2Searching = false, memoryV2SearchedQuery = null, actionErrorMessage = res.error.message) }
                }
            }
        }
    }

    fun loadMemoryHistory(environmentId: String, filter: SettingsMemoryV2HistoryFilter) {
        val gen = ++memoryHistoryGeneration
        state.update { it.copy(memoryV2HistoryLoading = true) }
        viewModelScope.launch {
            when (val res = service.loadMemoryHistoryRuns(environmentId, filter)) {
                is M4CResult.Success -> {
                    if (gen != memoryHistoryGeneration) return@launch
                    state.update { it.copy(memoryV2HistoryRuns = res.value, memoryV2HistoryLoading = false, memoryV2HistoryLoaded = true) }
                }
                is M4CResult.Failure -> {
                    if (gen != memoryHistoryGeneration) return@launch
                    state.update { it.copy(memoryV2HistoryLoading = false, memoryV2HistoryLoaded = false, actionErrorMessage = res.error.message) }
                }
            }
        }
    }

    fun revertMemoryHistoryRun(environmentId: String, runId: String) {
        runSnapshotOp(
            call = { service.revertMemoryHistoryRun(environmentId, runId) },
            onSuccess = { current, snapshot ->
                current.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    statusBannerMessage = "Reverted memory run",
                    actionErrorMessage = null,
                )
            },
            afterSuccess = {
                val selectedEnv = state.value.memoryV2EnvironmentId
                if (selectedEnv == null || selectedEnv == environmentId) {
                    loadMemoryHistory(environmentId, state.value.memoryV2HistoryFilter)
                }
            },
        )
    }

    fun updateMemoryV2Config(environmentId: String, patch: SettingsMemoryV2ConfigPatch) =
        launchUpdateMemoryV2ConfigOp(
            viewModelScope, writeMutex, state, service, pendingMemoryConfigs, environmentId, patch, { ++loadGeneration }, { it.withReconciledScope() },
        )

    fun undoMemoryRemove() = runMemoryUndoOp { start -> MemoryUndoRunner.runUndoOrQueueTransform(service, memoryUndoStore, start) }
    fun cancelQueuedMemoryUndo() { memoryUndoStore.clear(); state.update { it.copy(memoryUndo = null) } }
    private fun reconcileQueuedMemoryUndo(snapshot: SettingsSuiteSnapshot) {
        when (MemoryUndoController.reconnectAction(state.value.memoryUndo, snapshot)) {
            MemoryReconnectAction.CANCEL_DEVICE_MISMATCH -> cancelQueuedMemoryUndo()
            MemoryReconnectAction.RUN_RESTORE -> undoMemoryRemove()
            MemoryReconnectAction.NONE -> Unit
        }
    }
    private fun runMemoryUndoOp(op: suspend (SettingsSuiteUiState) -> ((SettingsSuiteUiState) -> SettingsSuiteUiState)) =
        launchSettingsMemoryUndoOp(viewModelScope, writeMutex, state, { ++loadGeneration }, op)

    /** Revokes one standing grant or bot allow strictly on [environmentId]; refuses & refreshes if that machine went offline. */
    suspend fun revokeConnectorGrantResult(grantKey: String, environmentId: String? = null): Boolean {
        state.update { it.copy(activeMutations = it.activeMutations + 1) }
        return try {
            writeMutex.withLock {
                when (val result = service.revokeConnectorGrant(environmentId, grantKey)) {
                    is M4CResult.Success -> {
                        ++loadGeneration
                        state.update { it.copy(loadState = SettingsSuiteLoadState.Loaded(result.value), partial = null).withReconciledScope() }
                        true
                    }
                    is M4CResult.Failure -> {
                        if (result.error is M4CServiceError.Offline) load(preserveStatus = true)
                        false
                    }
                }
            }
        } finally {
            state.update { it.copy(activeMutations = (it.activeMutations - 1).coerceAtLeast(0)) }
        }
    }

    override fun onCleared() { cachedProviderAuthController?.clearAllDrafts(); super.onCleared() }
}
