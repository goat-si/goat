package si.goat.mobile.features.settings

import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.i18n.SettingsAppLocaleStore
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.settings.notifications.SettingsLockScreenPreviewStore
import si.goat.mobile.features.settings.pages.SettingsAppTheme
import si.goat.mobile.features.settings.pages.SettingsAppThemeStore

/**
 * Projection of [WorkspaceSnapshot] containing only host-topology & connection fields that affect
 * Settings Hub, Paired Hosts, and Setup Checklist. Unrelated thread/streaming/inbox updates produce
 * an equal signal and never trigger wasted Settings reloads.
 */
internal data class SettingsWorkspaceHostSignal(
    val isUnbound: Boolean,
    val isLoading: Boolean,
    val hosts: List<HostEntry>,
) {
    internal data class HostEntry(
        val id: String,
        val name: String,
        val isOnline: Boolean,
        val isActive: Boolean,
        val endpointSummary: String,
        val authExpired: Boolean,
        val routeKind: ConnectionRouteKind = ConnectionRouteKind.OFFLINE,
    )
}

internal fun workspaceHostSignal(snapshot: WorkspaceSnapshot): SettingsWorkspaceHostSignal =
    SettingsWorkspaceHostSignal(
        isUnbound = snapshot.connectionState is CoreConnectionState.Unbound,
        isLoading = snapshot.isLoading,
        hosts = snapshot.hosts.map { host ->
            SettingsWorkspaceHostSignal.HostEntry(
                id = host.id,
                name = host.name,
                isOnline = host.isOnline,
                isActive = host.isActive,
                endpointSummary = host.endpointSummary,
                authExpired = host.authExpired,
                routeKind = host.routeKind,
            )
        },
    )

/**
 * Owns all reactive sources followed by [SettingsSuiteViewModel]: app theme, app locale, lock-screen
 * preview preference, and live workspace host/pairing transitions. Remote host reloads on workspace
 * changes are gated on active Settings visibility (or recovery from Failed / non-local services) so
 * fleet churn never fires background RPCs while Settings is closed.
 */
internal class SettingsSuiteObservers(
    private val scope: CoroutineScope,
    private val state: MutableStateFlow<SettingsSuiteUiState>,
    private val service: SettingsSuiteService,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>?,
    themeStore: SettingsAppThemeStore?,
    localeStore: SettingsAppLocaleStore?,
    lockScreenStore: SettingsLockScreenPreviewStore,
    private val onRefresh: () -> Unit,
) {
    private val visibleScreens = AtomicInteger(0)
    private var debouncedRefresh: Job? = null
    private var innerObservedFlow: StateFlow<WorkspaceSnapshot>? = null
    private var innerObserverJob: Job? = null

    init {
        themeStore?.let { store ->
            scope.launch {
                store.preferences.collect { prefs ->
                    state.update { it.copy(appTheme = SettingsAppTheme(prefs, store.dynamicColorAvailable)) }
                }
            }
        }
        localeStore?.let { store ->
            scope.launch { store.locale.collect { locale -> state.update { it.copy(appLocale = locale) } } }
        }
        lockScreenStore.updates?.let { updates ->
            scope.launch { updates.collect { mode -> state.update { it.copy(lockScreenPreview = mode) } } }
        }
        observeWorkspaceHosts()
    }

    fun setScreenVisible(visible: Boolean) {
        if (visible) {
            visibleScreens.incrementAndGet()
        } else {
            visibleScreens.updateAndGet { (it - 1).coerceAtLeast(0) }
        }
    }

    fun refreshIfLoaded(reloadRemote: Boolean) {
        val loadState = state.value.loadState
        if (loadState is SettingsSuiteLoadState.Idle) return
        syncLocalSnapshot()
        if (loadState is SettingsSuiteLoadState.Failed || (reloadRemote && loadState is SettingsSuiteLoadState.Loaded)) {
            onRefresh()
        }
    }

    /**
     * Synchronously updates the currently visible Settings snapshot from the live service's local
     * state (paired hosts, machines, fleet count, OS notification permission, local prefs) without
     * firing any host RPCs, showing a loading spinner, or cancelling an in-flight remote reload.
     */
    internal fun syncLocalSnapshot(): Boolean {
        val source = settingsPartialSource(service) ?: return false
        val current = state.value
        if (current.loadState is SettingsSuiteLoadState.Idle) return false
        val fresh = source.localSnapshot()
        state.update { existing ->
            when (existing.loadState) {
                is SettingsSuiteLoadState.Loaded -> existing.copy(
                    loadState = SettingsSuiteLoadState.Loaded(fresh),
                    partial = existing.partial?.copy(snapshot = fresh),
                ).withReconciledScope()
                SettingsSuiteLoadState.Loading -> if (existing.partial != null) {
                    existing.copy(partial = existing.partial.copy(snapshot = fresh)).withReconciledScope()
                } else {
                    existing
                }
                is SettingsSuiteLoadState.Failed -> existing.copy(
                    loadState = SettingsSuiteLoadState.Loaded(fresh),
                    partial = null,
                    actionErrorMessage = null,
                ).withReconciledScope()
                SettingsSuiteLoadState.Idle -> existing
            }
        }
        return true
    }

    private fun observeWorkspaceHosts() {
        fun handleSignalChange(signal: SettingsWorkspaceHostSignal) {
            val currentLoad = state.value.loadState
            if (currentLoad is SettingsSuiteLoadState.Idle) return
            if (signal.isUnbound && signal.isLoading) return
            val syncedLocally = syncLocalSnapshot()
            val shouldReloadRemote = visibleScreens.get() > 0 ||
                currentLoad is SettingsSuiteLoadState.Failed ||
                !syncedLocally
            if (!shouldReloadRemote) return
            debouncedRefresh?.cancel()
            debouncedRefresh = scope.launch {
                delay(WORKSPACE_REFRESH_DEBOUNCE_MS)
                if (state.value.loadState !is SettingsSuiteLoadState.Idle &&
                    (visibleScreens.get() > 0 || currentLoad is SettingsSuiteLoadState.Failed || !syncedLocally)
                ) {
                    onRefresh()
                }
            }
        }

        fun attachInnerLiveWorkspaceIfAvailable() {
            val liveFlow = settingsPartialSource(service)?.workspaceChanges ?: return
            if (liveFlow === workspaceFlow || liveFlow === innerObservedFlow) return
            innerObserverJob?.cancel()
            innerObservedFlow = liveFlow
            innerObserverJob = scope.launch {
                var initialized = false
                liveFlow.map(::workspaceHostSignal).distinctUntilChanged().collect { signal ->
                    if (!initialized) {
                        initialized = true
                        if (state.value.loadState !is SettingsSuiteLoadState.Idle) {
                            handleSignalChange(signal)
                        }
                        return@collect
                    }
                    handleSignalChange(signal)
                }
            }
        }

        attachInnerLiveWorkspaceIfAvailable()
        if (workspaceFlow != null && service !is SettingsPartialSource) {
            scope.launch {
                AttachedLiveSettings.registrations.collect {
                    attachInnerLiveWorkspaceIfAvailable()
                }
            }
        }
        workspaceFlow?.let { flow ->
            scope.launch {
                var initialized = false
                flow.map(::workspaceHostSignal).distinctUntilChanged().collect { signal ->
                    attachInnerLiveWorkspaceIfAvailable()
                    if (!initialized) {
                        initialized = true
                        return@collect
                    }
                    handleSignalChange(signal)
                }
            }
        }
    }

    private companion object {
        const val WORKSPACE_REFRESH_DEBOUNCE_MS = 150L
    }
}

/**
 * Stores the scope as it applies to the snapshot now. A snapshot without the selected project clears the stored
 * choice, so the project does not come back if it appears again later (review fix-forward after N9-305).
 * The machine selection is kept as chosen, an empty set included.
 */
internal fun SettingsSuiteUiState.withReconciledScope(): SettingsSuiteUiState =
    effectiveScope.let { if (it == scope) this else copy(scope = it) }
