package si.goat.mobile.features.notes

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
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FilterListOff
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
 * Notes & Artifacts parity surface with searchable/tagged catalog, markdown draft editor & preview,
 * and `expected_version` optimistic concurrency conflict resolution.
 */
@Composable
fun NotesScreen(
    client: NotesClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val viewModel = remember(client) { NotesViewModel(client = client) }
    NotesScreen(
        viewModel = viewModel,
        onBack = onBack,
        modifier = modifier,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NotesScreen(
    viewModel: NotesViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    var isRefreshing by remember { mutableStateOf(false) }

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is NotesLoadState.Idle) {
            viewModel.load()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        NotesHeaderBar(
            noteCount = state.filteredNotes.size,
            onBack = onBack,
            onCreateNew = { viewModel.openNewNote() },
        )

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.screen)
                .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatSearchField(
                query = state.filter.query,
                placeholder = "Search notes, markdown, or tags",
                onQueryChange = viewModel::setQuery,
            )

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                NoteKindFilterOption.entries.forEach { option ->
                    GoatFilterPill(
                        label = option.displayTitle,
                        selected = state.selectedKindOption == option,
                        onClick = { viewModel.setSelectedKindOption(option) },
                    )
                }

                GoatFilterPill(
                    label = "Pinned",
                    selected = state.filter.pinnedOnly,
                    onClick = { viewModel.setPinnedOnly(!state.filter.pinnedOnly) },
                )

                state.allTags.forEach { tag ->
                    GoatFilterPill(
                        label = "#$tag",
                        selected = state.filter.requiredTags.contains(tag),
                        onClick = { viewModel.toggleTagFilter(tag) },
                    )
                }
            }
        }

        state.bannerMessage?.let { banner ->
            GoatFeedbackBanner(
                message = banner,
                onDismiss = viewModel::dismissBanner,
                modifier = Modifier
                    .padding(horizontal = GoatTokens.HeaderEdgePadding)
                    .padding(bottom = 8.dp),
            )
        }

        when (val loadState = state.loadState) {
            NotesLoadState.Idle,
            NotesLoadState.Loading,
            -> {
                Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Description,
                        headline = "Loading notes",
                        detail = "Syncing notes and artifacts from host.",
                        isLoading = true,
                    )
                }
            }

            is NotesLoadState.Offline -> {
                Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                    GoatStateCard(
                        icon = Icons.Rounded.WifiOff,
                        headline = "Notes offline",
                        detail = loadState.message,
                        primaryLabel = "Reconnect",
                        onPrimaryClick = { scope.launch { viewModel.load() } },
                    )
                }
            }

            is NotesLoadState.Failed -> {
                Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                    GoatStateCard(
                        icon = Icons.Rounded.ErrorOutline,
                        headline = "Could not load notes",
                        detail = loadState.message,
                        primaryLabel = "Retry",
                        onPrimaryClick = { scope.launch { viewModel.load() } },
                    )
                }
            }

            NotesLoadState.Loaded -> {
                val notes = state.filteredNotes
                if (notes.isEmpty()) {
                    Box(modifier = Modifier.padding(GoatTokens.HeaderEdgePadding)) {
                        if (state.hasActiveFilters) {
                            GoatStateCard(
                                icon = Icons.Rounded.FilterListOff,
                                headline = "No matching notes",
                                detail = "Adjust your search query, kind filter, or tag selection.",
                                primaryLabel = "Clear filters",
                                onPrimaryClick = viewModel::clearFilters,
                            )
                        } else {
                            GoatStateCard(
                                icon = Icons.Rounded.Description,
                                headline = "No notes yet",
                                detail = "Create a markdown note or artifact to sync across devices.",
                                primaryLabel = "New note",
                                onPrimaryClick = { viewModel.openNewNote() },
                            )
                        }
                    }
                } else {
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
                            contentPadding = PaddingValues(GoatTokens.HeaderEdgePadding),
                            verticalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            items(
                                items = notes,
                                key = { it.noteId },
                            ) { note ->
                                NoteCatalogRowCard(
                                    note = note,
                                    onSelect = { viewModel.openNote(note) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    val editorState = state.editorState
    if (editorState != null) {
        Dialog(
            onDismissRequest = viewModel::closeEditor,
            properties = DialogProperties(usePlatformDefaultWidth = false),
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = colors.screen,
            ) {
                NoteEditorPaneView(
                    editorState = editorState,
                    activeConflict = state.activeConflict,
                    isResolvingConflict = state.isResolvingConflict,
                    onClose = viewModel::closeEditor,
                    onSave = { scope.launch { viewModel.saveActiveDraft() } },
                    onDelete = { scope.launch { viewModel.deleteNote(editorState.draft.noteId) } },
                    onModeChange = viewModel::setEditorMode,
                    onKindChange = viewModel::setEditorKind,
                    onTitleChange = { viewModel.updateDraft(title = it) },
                    onBodyChange = { viewModel.updateDraft(body = it) },
                    onTagInputChange = viewModel::setTagInput,
                    onAddTag = { viewModel.addDraftTag(editorState.tagInput) },
                    onRemoveTag = viewModel::removeDraftTag,
                    onResolveConflict = { strategy ->
                        scope.launch { viewModel.resolveConflict(strategy) }
                    },
                )
            }
        }
    }
}
