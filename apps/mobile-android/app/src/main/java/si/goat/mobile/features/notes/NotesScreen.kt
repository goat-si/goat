package si.goat.mobile.features.notes

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FilterListOff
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Notes & Artifacts parity surface with searchable/tagged catalog, markdown draft editor & preview,
 * unsaved-draft exit guard (`BackHandler`), explicit delete confirmation, and `expected_version`
 * optimistic concurrency conflict resolution.
 */
@Composable
fun NotesScreen(
    client: NotesClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val owner = LocalViewModelStoreOwner.current
    val viewModel = if (owner != null) {
        val providerKey = "m4b_notes_${client::class.java.name}_${System.identityHashCode(client)}"
        remember(owner, client) {
            ViewModelProvider(owner, NotesViewModel.factory(client))[
                providerKey,
                NotesViewModel::class.java,
            ]
        }
    } else {
        remember(client) { NotesViewModel(client = client) }
    }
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

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is NotesLoadState.Idle) {
            viewModel.launchLoad()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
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
                        onPrimaryClick = { viewModel.launchLoad() },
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
                        onPrimaryClick = { viewModel.launchLoad() },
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
                        isRefreshing = state.isRefreshing,
                        onRefresh = { viewModel.launchRefresh() },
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
        val isDeletingEditorNote = !editorState.isNewNote && state.deletingNoteId == editorState.draft.noteId
        val isEditorLocked = editorState.isSaving || state.isResolvingConflict || isDeletingEditorNote
        Dialog(
            onDismissRequest = viewModel::requestCloseEditor,
            properties = DialogProperties(
                usePlatformDefaultWidth = false,
                dismissOnBackPress = false,
                dismissOnClickOutside = false,
            ),
        ) {
            BackHandler(enabled = !isEditorLocked) {
                viewModel.requestCloseEditor()
            }
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = colors.screen,
            ) {
                NoteEditorPaneView(
                    editorState = editorState,
                    activeConflict = state.activeConflict,
                    isResolvingConflict = state.isResolvingConflict,
                    isDeleting = isDeletingEditorNote,
                    onClose = viewModel::requestCloseEditor,
                    onSave = { viewModel.launchSaveActiveDraft() },
                    onDelete = { viewModel.requestDeleteConfirmation(editorState.draft.noteId) },
                    onModeChange = viewModel::setEditorMode,
                    onKindChange = viewModel::setEditorKind,
                    onTitleChange = { viewModel.updateDraft(title = it) },
                    onBodyChange = { viewModel.updateDraft(body = it) },
                    onTagInputChange = viewModel::setTagInput,
                    onAddTag = { viewModel.addDraftTag(editorState.tagInput) },
                    onRemoveTag = viewModel::removeDraftTag,
                    onResolveConflict = { strategy -> viewModel.launchResolveConflict(strategy) },
                )
            }
        }
    }

    if (state.showDiscardDraftDialog) {
        AlertDialog(
            onDismissRequest = viewModel::dismissDiscardDraftDialog,
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            title = {
                Text(
                    text = "Discard unsaved changes?",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = "Your edits to this draft have not been saved yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = viewModel::confirmDiscardAndCloseEditor,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.danger),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Discard")
                }
            },
            dismissButton = {
                TextButton(
                    onClick = viewModel::dismissDiscardDraftDialog,
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Keep editing")
                }
            },
        )
    }

    val pendingDelete = state.pendingDeleteNote
    if (pendingDelete != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelDeleteConfirmation,
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            title = {
                Text(
                    text = "Delete note?",
                    style = MaterialTheme.typography.titleLarge,
                    color = colors.foreground,
                )
            },
            text = {
                Text(
                    text = "Permanently delete \"${pendingDelete.title}\" (v${pendingDelete.version})?",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(
                    onClick = { viewModel.launchConfirmDeleteNote() },
                    colors = ButtonDefaults.textButtonColors(contentColor = colors.danger),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Delete")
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
}
