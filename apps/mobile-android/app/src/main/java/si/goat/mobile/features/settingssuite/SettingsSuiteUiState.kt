package si.goat.mobile.features.settingssuite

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
) {
    val isMutating: Boolean get() = activeMutations > 0

    /**
     * The Settings scope as it applies now: a chosen project that no longer exists, or a machine that left, drops
     * out, so removing the selected project clears the scope (pass-8 N9-305). Every Settings page and lane 12G's
     * Overview and Decision inbox read this one value (SettingsScopeController).
     */
    val effectiveScope: SettingsScope
        get() {
            val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return scope
            val project = scope.selectedProjectKey?.takeIf { key -> snapshot.projectGroups.any { it.key == key } }
            val environments = scope.selectedEnvironmentIds?.let { ids ->
                ids.filterTo(LinkedHashSet()) { id -> snapshot.environments.any { it.id == id } }.takeIf { it.isNotEmpty() }
            }
            return if (project == scope.selectedProjectKey && environments == scope.selectedEnvironmentIds) scope
            else scope.copy(selectedProjectKey = project, selectedEnvironmentIds = environments)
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

    /** The model of one Settings page for a specific route host (e.g. per-host Memory). */
    fun page(route: SettingsRoute, environmentId: String?): SettingsPage? {
        val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
            ?.withAppTheme(appTheme)
            ?.withAppLocale(appLocale)
            ?: return null
        val ui = if (route == SettingsRoute.MEMORY && environmentId != null) {
            pageUi().copy(memoryEnvironmentId = environmentId)
        } else {
            pageUi()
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
    )
}
