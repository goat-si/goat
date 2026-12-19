package si.goat.mobile.ui.features.library

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.AppThemeMode
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.NotificationPrivacyMode

class LibraryViewModel(
    private val coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    private val onRetryCutover: () -> Unit,
    private val isPreviewDemoActive: Boolean = false,
    private val scope: CoroutineScope,
) {
    private data class LocalLibraryState(
        val selectedSection: LibrarySectionId? = null,
        val isPreviewDemoActive: Boolean = false,
        val confirmClearCacheVisible: Boolean = false,
        val feedbackMessage: String? = null,
    )

    private val local = MutableStateFlow(
        LocalLibraryState(isPreviewDemoActive = isPreviewDemoActive),
    )

    val uiState: StateFlow<LibraryUiState> = combine(
        coreClient.workspace,
        coreClient.preferences,
        cutoverStateFlow,
        local,
    ) { workspace, prefs, cutover, localState ->
        LibraryUiState(
            penChannel = coreClient.penChannel,
            connectionState = workspace.connectionState,
            librarySections = workspace.librarySections,
            selectedSection = localState.selectedSection,
            hosts = workspace.hosts,
            preferences = prefs,
            cacheSummary = workspace.cacheSummary,
            cutoverState = cutover,
            isPreviewDemoActive = localState.isPreviewDemoActive,
            confirmClearCacheVisible = localState.confirmClearCacheVisible,
            feedbackMessage = localState.feedbackMessage,
        )
    }.stateIn(
        scope = scope,
        started = SharingStarted.Eagerly,
        initialValue = LibraryUiState(
            penChannel = coreClient.penChannel,
            connectionState = coreClient.workspace.value.connectionState,
            librarySections = coreClient.workspace.value.librarySections,
            hosts = coreClient.workspace.value.hosts,
            preferences = coreClient.preferences.value,
            cacheSummary = coreClient.workspace.value.cacheSummary,
            cutoverState = cutoverStateFlow.value,
            isPreviewDemoActive = isPreviewDemoActive,
        ),
    )

    fun setPreviewDemoActive(active: Boolean) {
        local.update { it.copy(isPreviewDemoActive = active) }
    }

    fun selectSection(sectionId: LibrarySectionId) {
        local.update {
            it.copy(
                selectedSection = if (it.selectedSection == sectionId) null else sectionId,
            )
        }
    }

    fun switchHost(hostId: String) {
        scope.launch {
            handleResult(coreClient.switchActiveHost(hostId), "Active host updated.")
        }
    }

    fun disconnectHost(hostId: String) {
        scope.launch {
            handleResult(coreClient.disconnectHost(hostId), "Host disconnected.")
        }
    }

    fun removeHost(hostId: String) {
        scope.launch {
            handleResult(coreClient.removeHost(hostId), "Host removed from saved machines.")
        }
    }

    fun setThemeMode(mode: AppThemeMode) {
        scope.launch {
            handleResult(coreClient.updateAppTheme(mode))
        }
    }

    fun setDynamicColor(enabled: Boolean) {
        scope.launch {
            handleResult(coreClient.setDynamicColorEnabled(enabled))
        }
    }

    fun setNotificationPrivacy(mode: NotificationPrivacyMode) {
        scope.launch {
            handleResult(coreClient.setNotificationPrivacy(mode))
        }
    }

    fun requestClearVolatileCache() {
        local.update { it.copy(confirmClearCacheVisible = true) }
    }

    fun dismissClearVolatileCache() {
        local.update { it.copy(confirmClearCacheVisible = false) }
    }

    fun confirmClearVolatileCache() {
        scope.launch {
            local.update { it.copy(confirmClearCacheVisible = false) }
            handleResult(
                result = coreClient.clearVolatileCache(),
                successMessage = "Volatile cache cleared. Saved credentials and host metadata preserved.",
            )
        }
    }

    fun retryCutover() {
        onRetryCutover()
    }

    fun dismissFeedback() {
        local.update { it.copy(feedbackMessage = null) }
    }

    private fun handleResult(result: CoreActionResult, successMessage: String? = null) {
        when (result) {
            CoreActionResult.Accepted -> local.update { it.copy(feedbackMessage = successMessage) }
            is CoreActionResult.QueuedOffline -> local.update { it.copy(feedbackMessage = result.message) }
            is CoreActionResult.Unavailable -> local.update { it.copy(feedbackMessage = result.reason) }
            is CoreActionResult.Rejected -> local.update { it.copy(feedbackMessage = result.message) }
        }
    }
}
