package si.goat.mobile.ui.features.threads

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.R
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetHubClient
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.core.FleetSelectionStore
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadsFilterStore
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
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
 * Threads tab body (RN features/home/HomeScreen.tsx:245-272).
 *
 * The Terminals chip toggle is active here; the Terminals roster and RN empty states land in the
 * next task, so Terminals ON currently keeps the existing thread list visible below the filter row.
 */
@Composable
fun ThreadsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    viewModel: ThreadsViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val onSetHub: ((String) -> Unit)? = if (coreClient is FleetHubClient) {
        activeViewModel::setFleetHub
    } else {
        null
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        ThreadsFilterRow(
            state = state,
            onSelectMachine = activeViewModel::selectMachine,
            onTogglePinMachine = activeViewModel::togglePinMachine,
            onSetFleetHub = onSetHub,
            onToggleTerminals = activeViewModel::toggleTerminals,
            onSelectProject = activeViewModel::selectProject,
            onResetFilters = activeViewModel::resetThreadFilters,
        )

        if (state.allThreads.isEmpty()) {
            ThreadsEmptyState(
                connectionState = state.connectionState,
                isLoading = state.isLoading,
                feedbackMessage = state.feedbackMessage,
                onDismissFeedback = activeViewModel::dismissFeedback,
                onOpenPairing = onOpenPairing,
                onRetry = activeViewModel::refresh,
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
            val connectionBanner = resolveThreadsConnectionBanner(state.connectionState)
            if (connectionBanner != null) {
                item(key = "threads-connection-banner", contentType = "connection-banner") {
                    GoatFeedbackBanner(
                        message = connectionBanner.message,
                        isWarning = connectionBanner.isWarning,
                        isDanger = connectionBanner.isDanger,
                        actionLabel = connectionBanner.actionLabel,
                        onAction = activeViewModel::refresh,
                    )
                }
            }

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

            if (state.flatThreads.isEmpty()) {
                item(key = "threads-filtered-empty", contentType = "empty") {
                    GoatStateCard(
                        icon = Icons.Outlined.Forum,
                        headline = "No matching threads",
                        detail = "Adjust search terms, machine selection, or project filters to see other threads.",
                        primaryLabel = if (state.hasActiveFilters) "Reset filters" else null,
                        onPrimaryClick = if (state.hasActiveFilters) activeViewModel::resetFilters else null,
                    )
                }
            } else {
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

@Composable
private fun ThreadsEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onOpenPairing: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val presentation = resolveThreadsEmptyPresentation(
        connectionState = connectionState,
        isLoading = isLoading,
    )
    val pairLabel = stringResource(R.string.action_pair_machine)
    val canPair = presentation.showPairing && LocalGoatNavigator.current.canOpen(GoatRouteName.SettingsEnvironmentNew)
    val (primaryLabel, onPrimaryClick, secondaryLabel, onSecondaryClick) = when {
        presentation.showRetry && canPair && presentation.retryIsPrimary ->
            ThreadsActionSlots("Retry", onRetry, pairLabel, onOpenPairing)
        presentation.showRetry && canPair ->
            ThreadsActionSlots(pairLabel, onOpenPairing, "Retry", onRetry)
        presentation.showRetry ->
            ThreadsActionSlots("Retry", onRetry, null, null)
        canPair ->
            ThreadsActionSlots(pairLabel, onOpenPairing, null, null)
        else -> ThreadsActionSlots(null, null, null, null)
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            if (feedbackMessage != null) {
                GoatFeedbackBanner(
                    message = feedbackMessage,
                    isWarning = true,
                    onDismiss = onDismissFeedback,
                )
            }
            GoatStateCard(
                icon = if (presentation.isError) Icons.Outlined.ErrorOutline else Icons.Outlined.Forum,
                headline = presentation.headline,
                detail = presentation.detail,
                primaryLabel = primaryLabel,
                onPrimaryClick = onPrimaryClick,
                secondaryLabel = secondaryLabel,
                onSecondaryClick = onSecondaryClick,
                isLoading = presentation.isLoading,
            )
        }
    }
}

private data class ThreadsActionSlots(
    val primaryLabel: String?,
    val onPrimaryClick: (() -> Unit)?,
    val secondaryLabel: String?,
    val onSecondaryClick: (() -> Unit)?,
)
