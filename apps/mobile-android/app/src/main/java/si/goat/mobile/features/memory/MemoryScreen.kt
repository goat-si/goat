package si.goat.mobile.features.memory

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FilterListOff
import androidx.compose.material.icons.rounded.Inventory2
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Memory v2 browser surface with `Shared` vs `Bot` bucket tabs, unified monochrome dropdown filters
 * (`PHIL-05`), honest incomplete-scan banner, pending mutation queue strip with delete/flush
 * confirmations, edit sheet, and floating Undo Toast.
 */
@Composable
fun MemoryScreen(
    client: MemoryClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val owner = LocalViewModelStoreOwner.current
    val viewModel = if (owner != null) {
        val providerKey = "m4b_memory_${client::class.java.name}_${System.identityHashCode(client)}"
        remember(owner, client) {
            ViewModelProvider(owner, MemoryViewModel.factory(client))[
                providerKey,
                MemoryViewModel::class.java,
            ]
        }
    } else {
        remember(client) { MemoryViewModel(client = client) }
    }
    MemoryScreen(
        viewModel = viewModel,
        onBack = onBack,
        modifier = modifier,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MemoryScreen(
    viewModel: MemoryViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is MemoryLoadState.Idle) {
            viewModel.launchLoad()
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            MemoryHeaderBar(
                entryCount = state.filteredEntries.size,
                onBack = onBack,
                onRefresh = { viewModel.launchLoad() },
            )

            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(colors.screen)
                    .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                MemoryBucketSegmentedControl(
                    selectedTab = state.selectedBucketTab,
                    knownBotIds = state.knownBotIds,
                    selectedBotId = state.selectedBotId,
                    onSelectTab = viewModel::selectBucketTab,
                    onSelectBot = viewModel::selectBot,
                )

                GoatSearchField(
                    query = state.searchState.query,
                    placeholder = "Search facts, rules, preferences, or tags",
                    onQueryChange = viewModel::setQuery,
                )

                MemoryFilterDropdownBar(
                    selectedTab = state.selectedBucketTab,
                    knownBotIds = state.knownBotIds,
                    selectedBotId = state.selectedBotId,
                    selectedScope = state.searchState.scope,
                    selectedKind = state.searchState.kindFilter,
                    onSelectBot = viewModel::selectBot,
                    onSelectScope = viewModel::setScope,
                    onSelectKind = viewModel::setKindFilter,
                )
            }

            when (val loadState = state.loadState) {
                MemoryLoadState.Idle,
                MemoryLoadState.Loading,
                -> {
                    Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Inventory2,
                            headline = "Loading memory",
                            detail = "Fetching shared and bot-scoped memory entries.",
                            isLoading = true,
                        )
                    }
                }

                is MemoryLoadState.Offline -> {
                    Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                        GoatStateCard(
                            icon = Icons.Rounded.WifiOff,
                            headline = "Memory offline",
                            detail = loadState.message,
                            primaryLabel = "Reconnect",
                            onPrimaryClick = { viewModel.launchLoad() },
                        )
                    }
                }

                is MemoryLoadState.Failed -> {
                    Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                        GoatStateCard(
                            icon = Icons.Rounded.ErrorOutline,
                            headline = "Could not load memory",
                            detail = loadState.message,
                            primaryLabel = "Retry",
                            onPrimaryClick = { viewModel.launchLoad() },
                        )
                    }
                }

                MemoryLoadState.Loaded -> {
                    val items = state.filteredEntries
                    PullToRefreshBox(
                        isRefreshing = state.isRefreshing,
                        onRefresh = { viewModel.launchRefresh() },
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(
                                start = GoatTokens.HeaderEdgePadding,
                                end = GoatTokens.HeaderEdgePadding,
                                top = GoatTokens.HeaderEdgePadding,
                                bottom = if (state.undoToast == null) 16.dp else 92.dp,
                            ),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            if (state.isIncompleteScan) {
                                item(key = "memory-incomplete-banner") {
                                    MemoryIncompleteScanBanner(
                                        message = state.incompleteScanMessage,
                                        onRetry = { viewModel.launchLoad() },
                                    )
                                }
                            }

                            state.actionErrorMessage?.let { error ->
                                item(key = "memory-error-banner") {
                                    GoatFeedbackBanner(
                                        message = error,
                                        isDanger = true,
                                        onDismiss = viewModel::dismissError,
                                    )
                                }
                            }

                            if (state.pendingMutations.isNotEmpty() || state.conflictedMutations.isNotEmpty()) {
                                item(key = "memory-queue-strip") {
                                    MemoryPendingQueueStrip(
                                        pendingMutations = state.pendingMutations,
                                        conflictedMutations = state.conflictedMutations,
                                        isFlushing = state.isFlushingQueue,
                                        onFlush = viewModel::requestFlushConfirmation,
                                        onCancel = { id -> viewModel.launchCancelMutation(id) },
                                        onDismissConflict = viewModel::dismissConflictedMutation,
                                    )
                                }
                            }

                            if (items.isEmpty()) {
                                item(key = "memory-empty-state") {
                                    MemoryEmptyStateCard(
                                        state = state,
                                        onRetry = { viewModel.launchLoad() },
                                        onClearFilters = viewModel::clearFilters,
                                    )
                                }
                            } else {
                                items(
                                    items = items,
                                    key = { it.entryId },
                                ) { entry ->
                                    MemoryEntryCardView(
                                        entry = entry,
                                        pendingMutation = state.pendingMutation(entry.entryId),
                                        onEdit = { viewModel.beginEdit(entry) },
                                        onDelete = { viewModel.requestDeleteConfirmation(entry) },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        state.undoToast?.let { toast ->
            MemoryUndoToastView(
                toast = toast,
                onUndo = { viewModel.launchUndoLastMutation() },
                onDismiss = viewModel::dismissUndoToast,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 12.dp),
            )
        }
    }

    val draft = state.activeEditDraft
    if (draft != null) {
        Dialog(
            onDismissRequest = { if (!draft.isSubmitting) viewModel.cancelEditDraft() },
            properties = DialogProperties(
                usePlatformDefaultWidth = false,
                dismissOnBackPress = !draft.isSubmitting,
                dismissOnClickOutside = !draft.isSubmitting,
            ),
        ) {
            BackHandler(enabled = draft.isSubmitting) {
                // Block back dismissal while edit submission is in flight.
            }
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = colors.screen,
            ) {
                MemoryEditSheetView(
                    draft = draft,
                    onCancel = viewModel::cancelEditDraft,
                    onSubmit = { viewModel.launchSubmitActiveEdit() },
                    onTitleChange = { viewModel.updateEditDraft(title = it) },
                    onContentChange = { viewModel.updateEditDraft(content = it) },
                    onTagsTextChange = { viewModel.updateEditDraft(tagsText = it) },
                )
            }
        }
    }

    val pendingDelete = state.pendingDeleteEntry
    if (pendingDelete != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelDeleteConfirmation,
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            title = {
                Text(
                    text = "Queue memory delete?",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = "Queue deletion of \"${pendingDelete.title}\" (${pendingDelete.bucket.displayTitle} · ${pendingDelete.scope.displayTitle} · ${pendingDelete.revision})? You can still undo it before flushing.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.launchConfirmQueueDelete() },
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.danger),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Queue Delete")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelDeleteConfirmation,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Cancel")
                }
            },
        )
    }

    if (state.showFlushConfirmation) {
        val editCount = state.pendingMutations.count { it.kind is MemoryMutationKind.Edit }
        val deleteCount = state.pendingMutations.count { it.kind is MemoryMutationKind.Delete }
        val detailParts = buildList {
            if (editCount > 0) add("$editCount edit(s)")
            if (deleteCount > 0) add("$deleteCount deletion(s)")
        }.joinToString(" and ")
        AlertDialog(
            onDismissRequest = viewModel::cancelFlushConfirmation,
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            title = {
                Text(
                    text = "Flush pending queue?",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = "Commit $detailParts to the host memory store. Committed deletions cannot be undone.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.launchConfirmFlushPendingMutations() },
                    colors = ButtonDefaults.textButtonColors(
                        contentColor = if (deleteCount > 0) colors.danger else colors.foreground,
                    ),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Flush Queue")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::cancelFlushConfirmation,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Cancel")
                }
            },
        )
    }
}

@Composable
private fun MemoryEmptyStateCard(
    state: MemoryUiState,
    onRetry: () -> Unit,
    onClearFilters: () -> Unit,
) {
    when {
        state.isIncompleteScan -> GoatStateCard(
            icon = Icons.Rounded.Warning,
            headline = state.emptyStateTitle,
            detail = state.emptyStateSubtitle,
            primaryLabel = "Retry scan",
            onPrimaryClick = onRetry,
        )

        state.hasActiveFilters -> GoatStateCard(
            icon = Icons.Rounded.FilterListOff,
            headline = state.emptyStateTitle,
            detail = state.emptyStateSubtitle,
            primaryLabel = "Clear filters",
            onPrimaryClick = onClearFilters,
        )

        else -> GoatStateCard(
            icon = Icons.Rounded.Inventory2,
            headline = state.emptyStateTitle,
            detail = state.emptyStateSubtitle,
        )
    }
}
