package si.goat.mobile.features.settingssuite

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
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

sealed interface SettingsSuiteLoadState {
    data object Idle : SettingsSuiteLoadState
    data object Loading : SettingsSuiteLoadState
    data class Loaded(val snapshot: SettingsSuiteSnapshot) : SettingsSuiteLoadState
    data class Failed(val message: String) : SettingsSuiteLoadState
}

data class SettingsSuiteUiState(
    val loadState: SettingsSuiteLoadState = SettingsSuiteLoadState.Idle,
    val query: String = "",
    val backStack: List<SettingsRoute> = emptyList(),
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
) {
    val isMutating: Boolean get() = activeMutations > 0
    val currentRoute: SettingsRoute? get() = backStack.lastOrNull()

    val hubSections: List<SettingsHubSectionRows>
        get() {
            val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return emptyList()
            val visibility = SettingsSurface.resolve(
                snapshot.environments,
                scope,
                snapshot.hasCloudConfig,
                snapshot.goatConnectEnabled,
                snapshot.legacyPrimarySelection,
            )
            val projectLabel = if (scope.selectedProjectKey == null) {
                snapshot.hubInputs.selectedProjectLabel
            } else {
                SettingsScopeFilter.projectTitle(scope.selectedProjectKey, snapshot.projectGroups)
            }
            val inputs = snapshot.hubInputs.copy(
                languageValue = SettingsLocale.hubValue(snapshot.locale),
                selectedProjectLabel = projectLabel,
            )
            return SettingsSearch.filter(SettingsHub.build(visibility, inputs), query, snapshot.goatConnectEnabled)
        }

    val currentPage: SettingsPage?
        get() {
            val route = currentRoute ?: return null
            if (route == SettingsRoute.ACCOUNT_DELETE) return null
            val snapshot = (loadState as? SettingsSuiteLoadState.Loaded)?.snapshot ?: return null
            return SettingsPages.build(route, snapshot, pageUi())
        }

    fun pageUi(): SettingsPageUi = SettingsPageUi(
        revealAccountId = revealAccountId,
        showAnsweredDecisions = showAnsweredDecisions,
        archivedQuery = archivedQuery,
        archivedNewestFirst = archivedNewestFirst,
        licenseQuery = licenseQuery,
    )
}

class SettingsSuiteViewModel(
    private val service: SettingsSuiteService = UnconfiguredSettingsSuiteService(),
) : ViewModel() {
    private val state = MutableStateFlow(SettingsSuiteUiState())
    val uiState: StateFlow<SettingsSuiteUiState> = state.asStateFlow()
    private var loadGeneration = 0
    private val writeMutex = Mutex()

    fun load(preserveStatus: Boolean = false) {
        val generation = ++loadGeneration
        state.update { current ->
            current.copy(
                loadState = if (current.loadState is SettingsSuiteLoadState.Loaded) current.loadState else SettingsSuiteLoadState.Loading,
                actionErrorMessage = if (preserveStatus) current.actionErrorMessage else null,
                statusBannerMessage = if (preserveStatus) current.statusBannerMessage else null,
            )
        }
        viewModelScope.launch {
            when (val result = service.loadSnapshot()) {
                is M4CResult.Success -> {
                    if (generation != loadGeneration) return@launch
                    state.update { current ->
                        current.copy(
                            loadState = SettingsSuiteLoadState.Loaded(result.value),
                            actionErrorMessage = if (preserveStatus) current.actionErrorMessage else null,
                        )
                    }
                }
                is M4CResult.Failure -> {
                    if (generation != loadGeneration) return@launch
                    state.update { current ->
                        if (current.loadState is SettingsSuiteLoadState.Loaded) {
                            current.copy(actionErrorMessage = result.error.message)
                        } else {
                            current.copy(loadState = SettingsSuiteLoadState.Failed(result.error.message))
                        }
                    }
                }
            }
        }
    }

    fun setQuery(query: String) = state.update { it.copy(query = query) }

    fun open(route: SettingsRoute) = state.update { it.copy(backStack = it.backStack + route) }

    fun back() = state.update { if (it.backStack.isEmpty()) it else it.copy(backStack = it.backStack.dropLast(1)) }

    fun setScope(scope: SettingsScope) = state.update { it.copy(scope = scope) }

    fun updateDeletionForm(form: SettingsDeletionForm) = state.update { it.copy(deletionForm = form) }

    fun setRevealAccountId(revealed: Boolean) = state.update { it.copy(revealAccountId = revealed) }

    fun setShowAnsweredDecisions(show: Boolean) = state.update { it.copy(showAnsweredDecisions = show) }

    fun setArchivedQuery(query: String) = state.update { it.copy(archivedQuery = query) }

    fun setLicenseQuery(query: String) = state.update { it.copy(licenseQuery = query) }

    fun setArchivedNewestFirst(newestFirst: Boolean) = state.update { it.copy(archivedNewestFirst = newestFirst) }

    fun dismissBanners() = state.update { it.copy(actionErrorMessage = null, statusBannerMessage = null) }

    fun request(confirmation: SettingsConfirmation) = state.update { it.copy(pendingConfirmation = confirmation) }

    fun cancelConfirmation() = state.update { it.copy(pendingConfirmation = null) }

    fun confirm(confirmation: SettingsConfirmation) {
        if (state.value.pendingConfirmation != confirmation) return
        state.update { it.copy(pendingConfirmation = null) }
        apply(SettingsMutation.RunConfirmed(confirmation))
    }

    fun apply(mutation: SettingsMutation) {
        if (mutation is SettingsMutation.Toggle && mutation.id == SettingsControlIds.DECISIONS_SHOW_ANSWERED) {
            setShowAnsweredDecisions(mutation.value)
            return
        }
        state.update { it.copy(activeMutations = it.activeMutations + 1) }
        viewModelScope.launch {
            try {
                writeMutex.withLock {
                    when (val result = service.apply(mutation)) {
                        is M4CResult.Success -> {
                            ++loadGeneration
                            state.update { it.copy(loadState = SettingsSuiteLoadState.Loaded(result.value)) }
                        }
                        is M4CResult.Failure -> state.update { it.copy(actionErrorMessage = result.error.message) }
                    }
                }
            } finally {
                state.update { it.copy(activeMutations = it.activeMutations - 1) }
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
        state.update { latest ->
            when {
                snapshot.account.deleted -> latest.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    actionErrorMessage = null,
                    statusBannerMessage = "Account deleted.",
                    deletionForm = SettingsDeletionForm(),
                    backStack = backToAccount(latest.backStack),
                )
                snapshot.account.deletionInFlight -> latest.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    actionErrorMessage = "Account deletion is still finishing. Checking live status…",
                    statusBannerMessage = null,
                )
                else -> latest.copy(
                    loadState = SettingsSuiteLoadState.Loaded(snapshot),
                    actionErrorMessage = "Could not finish deleting your account. Please try again.",
                    statusBannerMessage = null,
                )
            }
        }
    }

    private fun backToAccount(stack: List<SettingsRoute>): List<SettingsRoute> {
        val kept = stack.filter { it != SettingsRoute.ACCOUNT_DELETE }
        val index = kept.lastIndexOf(SettingsRoute.ACCOUNT)
        return if (index >= 0) kept.take(index + 1) else kept + SettingsRoute.ACCOUNT
    }
}
