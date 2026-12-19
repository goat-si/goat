package si.goat.mobile.ui.features.threads

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetHubClient
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.FleetStatus
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadsFilterStore
import si.goat.mobile.core.ThreadsTerminalSummary
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Creates a shell-scoped [ThreadsViewModel] backed by device preferences for machine and project
 * selection, process-scoped Terminals state, and saveable search state across activity recreation
 * (RN features/home/home-list-options.ts:50-70, features/workspace/threadsTabFilter.ts:9-16).
 */
@Composable
fun rememberThreadsViewModel(
    coreClient: GoatCoreClient,
    scope: CoroutineScope,
): ThreadsViewModel {
    val appContext = LocalContext.current.applicationContext
    var savedSearchOpen by rememberSaveable { mutableStateOf(false) }
    var savedSearchQuery by rememberSaveable { mutableStateOf("") }

    val viewModel = remember(coreClient, scope, appContext) {
        val fleetStore = FleetSelectionStore(
            FleetPreferences(appContext.getSharedPreferences(FleetSelectionStore.PREFS_NAME, Context.MODE_PRIVATE)),
        )
        val filterStore = ThreadsFilterStore(
            FleetPreferences(appContext.getSharedPreferences(ThreadsFilterStore.PREFS_NAME, Context.MODE_PRIVATE)),
        )
        ThreadsViewModel(
            coreClient = coreClient,
            scope = scope,
            fleetSelectionStore = fleetStore,
            filterStore = filterStore,
            tabFilterState = ProcessThreadsTabFilter.state,
            initialSearchOpen = savedSearchOpen,
            initialSearchQuery = savedSearchQuery,
        )
    }

    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(state.isSearchOpen, state.searchQuery) {
        savedSearchOpen = state.isSearchOpen
        savedSearchQuery = state.searchQuery
    }
    return viewModel
}

/**
 * Threads tab body (RN features/home/HomeRouteScreen.tsx:379-450, HomeScreen.tsx:245-272,829-990,
 * features/workspace/ThreadsTerminalsView.tsx).
 *
 * Mounts the RN offline-Hub recovery banner above the filter row, swaps the thread list for
 * [ThreadsTerminalsView] while the Terminals chip is on, and renders RN catalog/filtered empty
 * states with navigator route gating.
 */
@Composable
fun ThreadsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: ThreadsViewModel? = null,
    modifier: Modifier = Modifier,
    onNewTerminal: (() -> Unit)? = null,
    immediateHubBanner: Boolean = false,
) {
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val onSetHub: ((String) -> Unit)? = if (coreClient is FleetHubClient) {
        activeViewModel::setFleetHub
    } else {
        null
    }
    val onManageMachines: (() -> Unit)? = if (navigator.canOpen(GoatRouteName.SettingsEnvironments)) {
        { navigator.openEnvironmentsSettings() }
    } else {
        null
    }

    val hubEnvironments = state.fleetMachines.map { machine ->
        val envState = when {
            state.isOffline -> "offline"
            machine.status == FleetStatus.ONLINE -> "connected"
            machine.status == FleetStatus.CONNECTING ||
                state.connectionState is CoreConnectionState.Connecting ||
                state.connectionState is CoreConnectionState.Reconnecting -> "reconnecting"
            machine.status == FleetStatus.OFFLINE -> "offline"
            else -> "error"
        }
        OfflineHubBannerEnvironment(
            environmentId = machine.id,
            label = machine.label,
            isOnline = machine.status == FleetStatus.ONLINE && !state.isOffline,
            isEnabled = machine.status != FleetStatus.SWITCHED_OFF,
            connectionState = envState,
        )
    }
    val preferredHubId = selectHubEnvironmentId(hubEnvironments, state.fleetHubId)

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        // RN HomeRouteScreen.tsx:379-396 — mounted on Android phones above HomeScreen.
        OfflineHubRecoveryBanner(
            catalogReady = !state.isLoadingConnections,
            environments = hubEnvironments,
            preferredHubId = preferredHubId,
            onSwitchToMachine = activeViewModel::selectMachine,
            onPromoteToHub = onSetHub,
            onManageMachines = onManageMachines,
            activeHubId = state.hubFailoverActiveHubId,
            failedOver = state.hubFailedOver,
            failbackProbeId = state.hubFailbackProbeId,
            immediate = immediateHubBanner,
        )

        ThreadsFilterRow(
            state = state,
            onSelectMachine = activeViewModel::selectMachine,
            onTogglePinMachine = activeViewModel::togglePinMachine,
            onSetFleetHub = onSetHub,
            onToggleTerminals = activeViewModel::toggleTerminals,
            onSelectProject = activeViewModel::selectProject,
            onResetFilters = activeViewModel::resetThreadFilters,
        )

        if (state.terminalsSelected) {
            val resolvedNewTerminal = resolveNewTerminalAction(
                navigator = navigator,
                explicitOnNewTerminal = onNewTerminal,
                defaultEnvironmentId = state.connectedTerminalMachines.firstOrNull()?.id
                    ?: state.selectedMachineId.orEmpty(),
            )
            val resolvedOpenTerminal = resolveOpenTerminalAction(navigator)
            val threadTitles = remember(state.allThreads) {
                state.allThreads.associate { it.id to it.title }
            }
            ThreadsTerminalsView(
                terminals = state.terminalRoster,
                connectedMachines = state.connectedTerminalMachines,
                threadTitles = threadTitles,
                onNewTerminal = resolvedNewTerminal,
                onOpenTerminal = resolvedOpenTerminal,
                modifier = Modifier.weight(1f),
            )
            return
        }

        if (state.allThreads.isEmpty()) {
            ThreadsCatalogEmptyBody(
                catalogInput = state.toCatalogEmptyInput(),
                projectCount = state.availableProjects.size,
                selectedMachineId = state.selectedMachineId,
                feedbackMessage = state.feedbackMessage,
                onDismissFeedback = activeViewModel::dismissFeedback,
                onRetry = activeViewModel::refresh,
                modifier = Modifier.weight(1f),
            )
            return
        }

        if (state.flatThreads.isEmpty()) {
            ThreadsFilteredEmptyBody(
                state = state,
                modifier = Modifier.weight(1f),
            )
            return
        }

        LazyColumn(
            modifier = Modifier
                .weight(1f)
                .fillMaxSize()
                .background(colors.screen),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            val undo = state.undoArchive
            if (undo != null) {
                item(key = "threads-undo-archive", contentType = "undo-banner") {
                    val verb = if (undo.wasArchived) "Archived" else "Restored"
                    GoatFeedbackBanner(
                        message = "$verb \"${undo.title}\".",
                        actionLabel = "Undo",
                        onAction = activeViewModel::undoLastArchiveChange,
                        onDismiss = activeViewModel::dismissUndoArchive,
                    )
                }
            }

            if (state.feedbackMessage != null) {
                item(key = "threads-feedback", contentType = "feedback") {
                    GoatFeedbackBanner(
                        message = state.feedbackMessage.orEmpty(),
                        isWarning = true,
                        onDismiss = activeViewModel::dismissFeedback,
                    )
                }
            }

            items(
                items = state.flatThreads,
                key = { thread -> "thread:${thread.id}" },
                contentType = { "thread-row" },
            ) { thread ->
                ThreadRowCard(
                    thread = thread,
                    onClick = { onOpenThread(thread.id) },
                    onTogglePin = { activeViewModel.togglePin(thread.id) },
                    onSetArchived = { archived -> activeViewModel.setArchived(thread, archived) },
                )
            }

            if (state.hasMorePages) {
                item(key = "threads-load-more", contentType = "load-more") {
                    LoadMoreThreadsButton(
                        isLoading = state.isLoadingMore,
                        onClick = activeViewModel::loadMore,
                    )
                }
            }
        }
    }
}

@Composable
private fun rememberLocalThreadsViewModel(coreClient: GoatCoreClient): ThreadsViewModel {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return rememberThreadsViewModel(coreClient = coreClient, scope = vmScope)
}

/**
 * RN `ThreadsTerminalsView` New terminal action: uses an explicit launcher hook when mounted,
 * otherwise routes through `GoatRoute.ThreadTerminal(..., GoatTerminalTarget.New)` only when the
 * navigator can draw it; hidden when unregistered.
 */
private fun resolveNewTerminalAction(
    navigator: GoatNavigator,
    explicitOnNewTerminal: (() -> Unit)?,
    defaultEnvironmentId: String,
): (() -> Unit)? {
    if (explicitOnNewTerminal != null) return explicitOnNewTerminal
    val route = GoatRoute.ThreadTerminal(
        ref = GoatThreadRef(environmentId = defaultEnvironmentId, threadId = ""),
        terminal = GoatTerminalTarget.New,
    )
    return if (navigator.canDraw(route)) {
        { navigator.navigate(route) }
    } else {
        null
    }
}

/**
 * RN `openTerminalInThread` (`features/terminal/openThreadTerminal.ts:15-43`): pushes
 * `ThreadTerminal` via [GoatNavigator]; returns null (no tap target) when unregistered.
 */
private fun resolveOpenTerminalAction(
    navigator: GoatNavigator,
): ((ThreadsTerminalSummary) -> Unit)? {
    if (!navigator.canOpen(GoatRouteName.ThreadTerminal)) return null
    return { summary ->
        val route = GoatRoute.ThreadTerminal(
            ref = GoatThreadRef(environmentId = summary.environmentId, threadId = summary.threadId),
            terminal = GoatTerminalTarget.Existing(terminalId = summary.sessionId),
        )
        if (navigator.canDraw(route)) {
            navigator.navigate(route)
        }
    }
}

private fun GoatNavigator.openEnvironmentsSettings(): Boolean {
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
