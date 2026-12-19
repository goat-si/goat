package si.goat.mobile.ui.features.threads

import androidx.compose.ui.platform.LocalFocusManager
import androidx.activity.compose.BackHandler
import si.goat.mobile.ui.workspace.LocalWorkspaceDockClearance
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.R
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme

@Composable
fun ThreadsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: (() -> Unit)?,
    onOpenThread: (String) -> Unit,
    viewModel: ThreadsViewModel? = null,
    modifier: Modifier = Modifier,
) {
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    val pendingDrafts = si.goat.mobile.features.newtask.rememberNewTaskPendingDrafts(coreClient)
    if (state.allThreads.isEmpty() && pendingDrafts.isEmpty()) {
        ThreadsEmptyState(
            connectionState = state.connectionState,
            isLoading = state.isLoading,
            feedbackMessage = state.feedbackMessage,
            onDismissFeedback = activeViewModel::dismissFeedback,
            onOpenPairing = onOpenPairing,
            onRetry = activeViewModel::refresh,
            modifier = modifier,
        )
        return
    }

    // RN Back with Threads search open cancels the search before the return to Bots (ThreadsTabHeader.tsx:62-78);
    // the system closes the keyboard on the first Back. Lane A2's header search replaces this with RN's search mode.
    val focusManager = LocalFocusManager.current
    BackHandler(enabled = state.searchQuery.isNotEmpty()) {
        activeViewModel.updateSearchQuery("")
        focusManager.clearFocus()
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        // RN's list clearance above the floating dock (BotsTabScreen.tsx:784); 16 outside the phone shell.
        contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = maxOf(16.dp, LocalWorkspaceDockClearance.current)),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (state.allThreads.isNotEmpty()) {
            item(key = "threads-filters", contentType = "filters") {
                ThreadsFilterHeader(
                    state = state,
                    onSearchChange = activeViewModel::updateSearchQuery,
                    onSelectGrouping = activeViewModel::setGroupingMode,
                    onSelectStatus = activeViewModel::setStatusFilter,
                    onSelectMachine = activeViewModel::selectMachine,
                    onToggleOwnedOnly = activeViewModel::toggleOwnedAgentsOnly,
                )
            }
        }
        if (pendingDrafts.isNotEmpty()) {
            item(key = "threads-pending-drafts", contentType = "pending-drafts") {
                si.goat.mobile.features.newtask.NewTaskPendingDraftSection(coreClient, pendingDrafts)
            }
        }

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

        if (state.allThreads.isEmpty()) {
            item(key = "threads-empty-card", contentType = "empty") {
                ThreadsEmptyState(
                    feedbackMessage = null,
                    onDismissFeedback = activeViewModel::dismissFeedback,
                    connectionState = state.connectionState,
                    isLoading = state.isLoading,
                    onOpenPairing = onOpenPairing,
                    onRetry = activeViewModel::refresh,
                )
            }
        } else if (state.flatThreads.isEmpty()) {
            item(key = "threads-filtered-empty", contentType = "empty") {
                GoatStateCard(
                    icon = Icons.Outlined.Forum,
                    headline = if (state.statusFilter == ThreadStatusFilter.ARCHIVED) {
                        "No archived threads"
                    } else {
                        "No matching threads"
                    },
                    detail = "Adjust search terms, machine selection, or status filters to see other threads.",
                    primaryLabel = if (state.hasActiveFilters) "Reset filters" else null,
                    onPrimaryClick = if (state.hasActiveFilters) activeViewModel::resetFilters else null,
                )
            }
        } else if (state.groupingMode == ThreadGroupingMode.BY_PROJECT) {
            state.projectGroups.forEach { group ->
                item(key = "project:${group.projectName}", contentType = "project-header") {
                    ThreadProjectHeader(
                        projectName = group.projectName,
                        count = group.threads.size,
                    )
                }
                items(
                    items = group.threads,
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

@Composable
private fun rememberLocalThreadsViewModel(coreClient: GoatCoreClient): ThreadsViewModel {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return remember(coreClient, vmScope) {
        ThreadsViewModel(coreClient = coreClient, scope = vmScope)
    }
}

@Composable
private fun ThreadsEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    feedbackMessage: String?,
    onDismissFeedback: () -> Unit,
    onOpenPairing: (() -> Unit)?,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val presentation = resolveThreadsEmptyPresentation(
        connectionState = connectionState,
        isLoading = isLoading,
    )
    val pairLabel = stringResource(R.string.action_pair_machine)
    // Pairing shows only while its route is registered (the shell passes null until then).
    val showPairing = presentation.showPairing && onOpenPairing != null
    val (primaryLabel, onPrimaryClick, secondaryLabel, onSecondaryClick) = when {
        presentation.showRetry && showPairing && presentation.retryIsPrimary ->
            ThreadsActionSlots("Retry", onRetry, pairLabel, onOpenPairing)
        presentation.showRetry && showPairing ->
            ThreadsActionSlots(pairLabel, onOpenPairing, "Retry", onRetry)
        presentation.showRetry ->
            ThreadsActionSlots("Retry", onRetry, null, null)
        showPairing ->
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
