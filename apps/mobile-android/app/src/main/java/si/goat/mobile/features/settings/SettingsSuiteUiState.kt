package si.goat.mobile.features.settings

import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.features.settings.memory.MemoryInterruptedUndoNotice
import si.goat.mobile.features.settings.memory.MemoryPendingUndo
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.notifications.SettingsAgentScopeError
import si.goat.mobile.features.settings.pages.SettingsAppTheme
import si.goat.mobile.features.settings.notifications.SettingsNotificationsCopy
import si.goat.mobile.features.settings.pages.SettingsPage
import si.goat.mobile.features.settings.pages.SettingsPageUi
import si.goat.mobile.features.settings.pages.SettingsPages
import si.goat.mobile.features.settings.pages.page
import si.goat.mobile.core.i18n.withAppLocale
import si.goat.mobile.features.settings.pages.withAppTheme
data class SettingsSuiteUiState(
    /** The app's theme preferences when the page is bound to them (N6-302); they win over the host snapshot. */
    val appTheme: SettingsAppTheme? = null,
    /** The app's per-app locale when bound to [SettingsAppLocaleStore] (N8-205); it wins over the host snapshot. */
    val appLocale: SettingsLocale? = null,
    val loadState: SettingsSuiteLoadState = SettingsSuiteLoadState.Idle,
    val query: String = "",
    val pendingConfirmation: SettingsConfirmation? = null,
    val deletionForm: SettingsDeletionForm = SettingsDeletionForm(),
    val revealAccountId: Boolean = false,
    val showAnsweredDecisions: Boolean = false,
    val archivedQuery: String = "",
    val archivedNewestFirst: Boolean = true,
    val licenseQuery: String = "",
    val scope: SettingsScope = SettingsScope(),
    val activeMutations: Int = 0,
    val actionErrorMessage: String? = null,
    val statusBannerMessage: String? = null,
    /** Counts completed account deletions; the delete page leaves when it changes (RN goBack after completion). */
    val deletionCompletions: Int = 0,
    val accountBusyAction: SettingsAccountBusyAction? = null,
    val revokingDeviceId: String? = null,
    val revokingWebSessionId: String? = null,
    val revokingAllWebSessions: Boolean = false,
    val webSessionNotice: String? = null,
    val deviceRevokeNotice: String? = null,
    val testNotificationSent: Boolean = false,
    val selectedVoiceEnvironmentId: String? = null,
    val voiceLinkPath: String = "",
    val voiceErrorMessage: String? = null,
    val voiceBusy: Boolean = false,
    val memoryUndo: MemoryPendingUndo? = null,
    val interruptedMemoryUndo: MemoryInterruptedUndoNotice? = null,
    val channelPlatformFilter: SettingsChannelPlatform? = null,
    val archivedEnvironmentId: String? = null,
    /** This device's lock-screen preview choice (AppPreferences.notificationPrivacy, R13-01). */
    val lockScreenPreview: NotificationPrivacyMode = NotificationPrivacyMode.SAFE_GENERIC,
    val agentScopePending: SettingsAgentAlertScope? = null,
    val agentScopeSaving: Boolean = false,
    val agentScopeError: SettingsAgentScopeError? = null,
    /** Why the last Settings > Notifications delivery save was refused (shown in Delivery & quiet hours). */
    val hostDeliveryError: SettingsAgentScopeError? = null,
) {
    val isMutating: Boolean get() = activeMutations > 0

    /**
     * The Settings scope as it applies now: a chosen project that no longer exists drops out, so removing the
     * selected project clears the scope (pass-8 N9-305). The machine selection stays as chosen, like RN, where an
     * empty set means no machine and an offline machine keeps its place (settings-environment-filter.logic.ts:3-18).
     * Every Settings page and lane 12G's Overview and Decision inbox read this one value (SettingsScopeController).
     */
    val effectiveScope: SettingsScope
        get() {
            val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return scope
            val project = scope.selectedProjectKey ?: return scope
            return if (snapshot.projectGroups.any { it.key == project }) scope else scope.copy(selectedProjectKey = null)
        }

    val hubSections: List<SettingsHubSectionRows>
        get() {
            val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return emptyList()
            val visibility = SettingsSurface.resolve(
                snapshot.environments,
                effectiveScope,
                snapshot.hasCloudConfig,
                snapshot.goatConnectEnabled,
                snapshot.legacyPrimarySelection,
            )
            val chosen = effectiveScope
            val projectLabel = if (chosen.selectedProjectKey == null) {
                snapshot.hubInputs.selectedProjectLabel
            } else {
                SettingsScopeFilter.projectTitle(chosen.selectedProjectKey, snapshot.projectGroups)
            }
            val inputs = snapshot.hubInputs.copy(
                languageValue = SettingsLocale.hubValue(appLocale ?: snapshot.locale),
                selectedProjectLabel = projectLabel,
            )
            return SettingsSearch.filter(SettingsHub.build(visibility, inputs), query, snapshot.goatConnectEnabled)
        }

    /** The model of one Settings page, or null before the snapshot loads. */
    fun page(route: SettingsRoute): SettingsPage? = page(route, environmentId = null)

    /**
     * The model of one Settings page for a specific route host (e.g. per-host Memory). [notificationsCopy] is the
     * device's language for the strings Settings > Notifications reads from the catalogs (R12-01).
     */
    fun page(
        route: SettingsRoute,
        environmentId: String?,
        notificationsCopy: SettingsNotificationsCopy = SettingsNotificationsCopy.ENGLISH,
    ): SettingsPage? {
        val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
            ?.withAppTheme(appTheme)
            ?.withAppLocale(appLocale)
            ?: return null
        val ui = if (route == SettingsRoute.MEMORY && environmentId != null) {
            pageUi().copy(memoryEnvironmentId = environmentId, notificationsCopy = notificationsCopy)
        } else {
            pageUi().copy(notificationsCopy = notificationsCopy)
        }
        return SettingsPages.build(route, snapshot, ui)
    }

    fun pageUi(): SettingsPageUi = SettingsPageUi(
        revealAccountId = revealAccountId,
        showAnsweredDecisions = showAnsweredDecisions,
        archivedQuery = archivedQuery,
        archivedNewestFirst = archivedNewestFirst,
        licenseQuery = licenseQuery,
        scope = effectiveScope,
        testNotificationSent = testNotificationSent,
        selectedVoiceEnvironmentId = selectedVoiceEnvironmentId,
        voiceLinkPath = voiceLinkPath,
        voiceErrorMessage = voiceErrorMessage,
        voiceBusy = voiceBusy,
        memoryUndo = memoryUndo,
        interruptedMemoryUndo = interruptedMemoryUndo,
        channelPlatformFilter = channelPlatformFilter,
        archivedEnvironmentId = archivedEnvironmentId,
        lockScreenPreview = lockScreenPreview,
        agentScopePending = agentScopePending,
        agentScopeSaving = agentScopeSaving,
        agentScopeError = agentScopeError,
        hostDeliveryError = hostDeliveryError,
        mutating = isMutating,
    )
}
