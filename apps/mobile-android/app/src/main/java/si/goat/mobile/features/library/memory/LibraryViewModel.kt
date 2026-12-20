package si.goat.mobile.features.library.memory

import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.shareIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.models.WorkspaceSnapshot

class LibraryViewModel(
    private val coreClient: GoatCoreClient,
    private val cutoverStateFlow: StateFlow<CutoverMigrationState>,
    private val onRetryCutover: () -> Unit,
    private val isPreviewDemoActive: Boolean = false,
    private val scope: CoroutineScope,
    internal val computeDispatcher: CoroutineDispatcher = Dispatchers.Default,
    private val sharingStarted: SharingStarted = SharingStarted.WhileSubscribed(
        stopTimeoutMillis = 5_000,
        replayExpirationMillis = 0,
    ),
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
    private val activeCollectors = AtomicInteger(0)
    private val snapshotLock = Any()
    private var lastSnapshotWorkspace: WorkspaceSnapshot? = null
    private var lastSnapshotPrefs: AppPreferences? = null
    private var lastSnapshotCutover: CutoverMigrationState? = null
    private var lastSnapshotLocal: LocalLibraryState? = null
    private var lastSnapshotState: LibraryUiState? = null

    private fun projectUiState(
        workspace: WorkspaceSnapshot,
        prefs: AppPreferences,
        cutover: CutoverMigrationState,
        localState: LocalLibraryState,
    ): LibraryUiState = LibraryUiState(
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

    private fun snapshotNow(): LibraryUiState {
        val workspace = coreClient.workspace.value
        val prefs = coreClient.preferences.value
        val cutover = cutoverStateFlow.value
        val localState = local.value
        synchronized(snapshotLock) {
            val cached = lastSnapshotState
            if (cached != null &&
                lastSnapshotWorkspace === workspace &&
                lastSnapshotPrefs === prefs &&
                lastSnapshotCutover === cutover &&
                lastSnapshotLocal === localState
            ) {
                return cached
            }
            return projectUiState(workspace, prefs, cutover, localState).also {
                lastSnapshotWorkspace = workspace
                lastSnapshotPrefs = prefs
                lastSnapshotCutover = cutover
                lastSnapshotLocal = localState
                lastSnapshotState = it
            }
        }
    }

    private val sharedUiState: SharedFlow<LibraryUiState> = combine(
        coreClient.workspace,
        coreClient.preferences,
        cutoverStateFlow,
        local,
    ) { workspace, prefs, cutover, localState ->
        projectUiState(workspace, prefs, cutover, localState)
    }
        .distinctUntilChanged()
        .flowOn(computeDispatcher)
        .shareIn(
            scope = scope,
            started = sharingStarted,
            replay = 1,
        )

    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    val uiState: StateFlow<LibraryUiState> = object : StateFlow<LibraryUiState> {
        override val replayCache: List<LibraryUiState> get() = listOf(value)
        override val value: LibraryUiState
            get() = if (activeCollectors.get() > 0) {
                sharedUiState.replayCache.firstOrNull() ?: snapshotNow()
            } else {
                snapshotNow()
            }

        override suspend fun collect(collector: FlowCollector<LibraryUiState>): Nothing {
            activeCollectors.incrementAndGet()
            try {
                var hasLast = false
                var lastEmitted: LibraryUiState? = null
                if (sharedUiState.replayCache.isEmpty()) {
                    val initial = snapshotNow()
                    lastEmitted = initial
                    hasLast = true
                    collector.emit(initial)
                }
                sharedUiState.collect { next ->
                    if (!hasLast || next != lastEmitted) {
                        lastEmitted = next
                        hasLast = true
                        collector.emit(next)
                    }
                }
            } finally {
                activeCollectors.decrementAndGet()
            }
        }
    }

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
