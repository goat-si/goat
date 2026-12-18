package si.goat.mobile.features.memory

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FilterListOff
import androidx.compose.material.icons.rounded.Psychology
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Surface
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Memory v2 browser surface with `Shared` vs `Bot` bucket tabs, scope & kind filters,
 * honest incomplete-scan banner, pending mutation queue strip, edit sheet, and floating Undo Toast.
 */
@Composable
fun MemoryScreen(
    client: MemoryClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val viewModel = remember(client) { MemoryViewModel(client = client) }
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
    val scope = rememberCoroutineScope()
    var isRefreshing by remember { mutableStateOf(false) }

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is MemoryLoadState.Idle) {
            viewModel.load()
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        Column(modifier = Modifier.fillMaxSize()) {
            MemoryHeaderBar(
                entryCount = state.filteredEntries.size,
                onBack = onBack,
                onRefresh = { scope.launch { viewModel.load() } },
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

                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    MemoryScope.entries.forEach { scopeOption ->
                        GoatFilterPill(
                            label = scopeOption.displayTitle,
                            selected = state.searchState.scope == scopeOption,
                            onClick = { viewModel.setScope(scopeOption) },
                        )
                    }

                    GoatFilterPill(
                        label = "All Types",
                        selected = state.searchState.kindFilter == null,
                        onClick = { viewModel.setKindFilter(null) },
                    )

                    MemoryEntryKind.entries.forEach { kind ->
                        GoatFilterPill(
                            label = kind.displayTitle,
                            selected = state.searchState.kindFilter == kind,
                            onClick = { viewModel.setKindFilter(kind) },
                        )
                    }
                }
            }

            when (val loadState = state.loadState) {
                MemoryLoadState.Idle,
                MemoryLoadState.Loading,
                -> {
                    Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Psychology,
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
                            onPrimaryClick = { scope.launch { viewModel.load() } },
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
                            onPrimaryClick = { scope.launch { viewModel.load() } },
                        )
                    }
                }

                MemoryLoadState.Loaded -> {
                    val items = state.filteredEntries
                    PullToRefreshBox(
                        isRefreshing = isRefreshing,
                        onRefresh = {
                            scope.launch {
                                isRefreshing = true
                                try {
                                    viewModel.load()
                                } finally {
                                    isRefreshing = false
                                }
                            }
                        },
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
                                        onRetry = { scope.launch { viewModel.load() } },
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
                                        onFlush = { scope.launch { viewModel.flushPendingMutations() } },
                                        onCancel = { id -> scope.launch { viewModel.cancelMutation(id) } },
                                        onDismissConflict = viewModel::dismissConflictedMutation,
                                    )
                                }
                            }

                            if (items.isEmpty()) {
                                item(key = "memory-empty-state") {
                                    MemoryEmptyStateCard(
                                        state = state,
                                        onRetry = { scope.launch { viewModel.load() } },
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
                                        onDelete = { scope.launch { viewModel.queueDelete(entry) } },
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
                onUndo = { scope.launch { viewModel.undoLastMutation() } },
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
            onDismissRequest = viewModel::cancelEditDraft,
            properties = DialogProperties(usePlatformDefaultWidth = false),
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = colors.screen,
            ) {
                MemoryEditSheetView(
                    draft = draft,
                    onCancel = viewModel::cancelEditDraft,
                    onSubmit = { scope.launch { viewModel.submitActiveEdit() } },
                    onTitleChange = { viewModel.updateEditDraft(title = it) },
                    onContentChange = { viewModel.updateEditDraft(content = it) },
                    onTagsTextChange = { viewModel.updateEditDraft(tagsText = it) },
                )
            }
        }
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
            icon = Icons.Rounded.Psychology,
            headline = state.emptyStateTitle,
            detail = state.emptyStateSubtitle,
        )
    }
}
