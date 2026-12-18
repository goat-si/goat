package si.goat.mobile.ui.features.threads

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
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
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    val viewModel = remember(coreClient, vmScope) {
        ThreadsViewModel(coreClient = coreClient, scope = vmScope)
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    if (state.allThreads.isEmpty()) {
        ThreadsEmptyState(
            connectionState = state.connectionState,
            isLoading = state.isLoading,
            onOpenPairing = onOpenPairing,
            modifier = modifier,
        )
        return
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item(key = "threads-filters", contentType = "filters") {
            ThreadsFilterHeader(
                state = state,
                onSearchChange = viewModel::updateSearchQuery,
                onSelectGrouping = viewModel::setGroupingMode,
                onSelectStatus = viewModel::setStatusFilter,
                onSelectMachine = viewModel::selectMachine,
                onToggleOwnedOnly = viewModel::toggleOwnedAgentsOnly,
            )
        }

        val undo = state.undoArchive
        if (undo != null) {
            item(key = "threads-undo-archive", contentType = "undo-banner") {
                val verb = if (undo.wasArchived) "Archived" else "Restored"
                GoatFeedbackBanner(
                    message = "$verb \"${undo.title}\".",
                    actionLabel = "Undo",
                    onAction = viewModel::undoLastArchiveChange,
                    onDismiss = viewModel::dismissUndoArchive,
                )
            }
        }

        if (state.feedbackMessage != null) {
            item(key = "threads-feedback", contentType = "feedback") {
                GoatFeedbackBanner(
                    message = state.feedbackMessage.orEmpty(),
                    isWarning = true,
                    onDismiss = viewModel::dismissFeedback,
                )
            }
        }

        if (state.flatThreads.isEmpty()) {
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
                    onPrimaryClick = if (state.hasActiveFilters) viewModel::resetFilters else null,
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
                        onTogglePin = { viewModel.togglePin(thread.id) },
                        onSetArchived = { archived -> viewModel.setArchived(thread, archived) },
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
                    onTogglePin = { viewModel.togglePin(thread.id) },
                    onSetArchived = { archived -> viewModel.setArchived(thread, archived) },
                )
            }
        }

        if (state.hasMorePages) {
            item(key = "threads-load-more", contentType = "load-more") {
                LoadMoreThreadsButton(
                    isLoading = state.isLoadingMore,
                    onClick = viewModel::loadMore,
                )
            }
        }
    }
}

@Composable
private fun ThreadsEmptyState(
    connectionState: CoreConnectionState,
    isLoading: Boolean,
    onOpenPairing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val headline = when {
        isLoading -> "Loading threads"
        connectionState is CoreConnectionState.Unbound -> "Threads ready for M1-INT core"
        connectionState is CoreConnectionState.Connected -> "No threads in ${connectionState.environmentName}"
        connectionState is CoreConnectionState.AuthExpired -> "Session expired"
        connectionState is CoreConnectionState.Error -> "Connection interrupted"
        else -> "Connect a host to view threads"
    }
    val body = when {
        isLoading -> "Fetching recent conversations across paired environments."
        connectionState is CoreConnectionState.Unbound -> connectionState.reason
        connectionState is CoreConnectionState.AuthExpired -> connectionState.message
        connectionState is CoreConnectionState.Error -> connectionState.message
        else -> "Pair a desktop machine or sign in to resume recent conversations and queued runs."
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        GoatStateCard(
            icon = Icons.Outlined.Forum,
            headline = headline,
            detail = body,
            primaryLabel = if (isLoading) null else stringResource(R.string.action_pair_machine),
            onPrimaryClick = if (isLoading) null else onOpenPairing,
            isLoading = isLoading,
        )
    }
}
