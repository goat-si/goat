package si.goat.mobile.features.devtools.files

import si.goat.mobile.core.models.HostScopedThreadId
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Density
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.designsystem.l10n.filesCopy
import si.goat.mobile.features.devtools.FileEntryKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal class FilesBrowserDestinationStoreHolder : ViewModel() {
    private val stores = mutableMapOf<String, ViewModelStore>()

    fun storeFor(key: String): ViewModelStore = stores.getOrPut(key) { ViewModelStore() }

    fun clear(key: String) {
        stores.remove(key)?.clear()
    }

    override fun onCleared() {
        stores.values.forEach { it.clear() }
        stores.clear()
        super.onCleared()
    }
}

/** Pixels the preview scrolls to bring its [row]th line near the top: rows of [lineHeight] 2dp apart, three kept above. */
private fun Density.previewLineOffset(row: Int, lineHeight: Int): Int = (lineHeight + 2.dp.roundToPx()) * (row - 3).coerceAtLeast(0)

/**
 * Route entry for `GoatRoute.ProjectFiles`, sharing the same RN 1:1 [FilesBrowserScreen] surface
 * with project-scoped title resolution (RN `ThreadFilesRouteScreen.tsx:256-306`).
 */
@Composable
fun ProjectFilesScreen(
    environmentId: String,
    projectId: String,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    cwd: String? = null,
    projectName: String? = null,
    onOpenMarkdownFileLink: ((path: String, line: Int?) -> Unit)? = null,
) {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val resolvedName = projectName?.takeIf { it.isNotBlank() }
        ?: workspace.hosts.firstOrNull { it.id == environmentId }?.name
        ?: projectId
    FilesBrowserScreen(
        threadId = null,
        coreClient = coreClient,
        onNavigateBack = onNavigateBack,
        modifier = modifier,
        environmentId = environmentId,
        projectId = projectId,
        cwd = cwd,
        projectSubtitle = resolvedName,
        scopeKey = "project:$environmentId:$projectId:${cwd.orEmpty()}",
        onOpenMarkdownFileLink = onOpenMarkdownFileLink,
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilesBrowserScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    environmentId: String? = null,
    projectId: String? = null,
    cwd: String? = null,
    machineId: String? = null,
    initialFilePath: String? = null,
    initialLine: Int? = null,
    projectSubtitle: String? = null,
    scopeKey: String? = null,
    onCreateFolder: ((String) -> Unit)? = null,
    /** Opens a workspace file a Markdown preview links to; without it the file replaces the preview. */
    onOpenMarkdownFileLink: ((path: String, line: Int?) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val tr = filesCopy()
    val storeHolder: FilesBrowserDestinationStoreHolder = viewModel()
    val destinationKey = "files:${coreClient::class.java.name}:${scopeKey ?: "${environmentId.orEmpty()}:${threadId.orEmpty()}"}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            FilesBrowserViewModel.factory(
                threadId = threadId,
                coreClient = coreClient,
                environmentId = environmentId,
                projectId = projectId,
                explicitCwd = cwd,
                machineId = machineId,
                initialFilePath = initialFilePath,
                initialLine = initialLine,
            ),
        )[FilesBrowserViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    BackHandler(onBack = dismissDestination)

    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val contentSearch by viewModel.contentSearchState.collectAsStateWithLifecycle()
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val openLink by rememberUpdatedState(onOpenMarkdownFileLink ?: viewModel::openFileAtLine)
    val preview = remember(viewModel, coreClient, environmentId, threadId, state.selectedFilePath) {
        val scoped = threadId?.let(HostScopedThreadId::parse)
        WorkspacePreviewContext(
            host = coreClient,
            environmentId = environmentId?.takeIf { it.isNotBlank() } ?: scoped?.environmentId.orEmpty().ifBlank {
                coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id.orEmpty()
            },
            threadId = scoped?.threadId?.takeIf { it.isNotBlank() },
            path = state.selectedFilePath?.takeUnless(WorkspaceFilePaths::isAbsolute),
            loadAsset = viewModel::loadAsset,
            onOpenMarkdownFileLink = { path, line -> openLink(path, line) },
        )
    }

    var newFolderDialogOpen by remember { mutableStateOf(false) }
    var newFolderName by remember { mutableStateOf("") }
    var newFolderError by remember { mutableStateOf<String?>(null) }

    val resolvedSubtitle = projectSubtitle?.takeIf { it.isNotBlank() }
        ?: workspace.threads.firstOrNull { it.id == threadId }?.projectName?.takeIf { it.isNotBlank() }
        ?: workspace.activeEnvironmentName?.takeIf { it.isNotBlank() }
        ?: workspace.hosts.firstOrNull { it.isActive }?.name

    LaunchedEffect(viewModel) {
        if (state.treeState is FilesBrowserLoadState.Idle) {
            viewModel.load()
        }
    }

    FilesWorkspaceWatchEffect(viewModel, coreClient)

    val effectiveCreateFolder: ((String) -> Unit)? = onCreateFolder ?: if (coreClient is si.goat.mobile.features.liveview.LiveViewHostRpc) {
        { fullPath -> viewModel.createFolder(fullPath) }
    } else {
        null
    }

    val filesContext = LocalContext.current
    remember(filesContext) { FileEditDrafts.attach(filesContext) }
    val editing by viewModel.editor.state.collectAsStateWithLifecycle()
    LaunchedEffect(state.fileRevision) { viewModel.editor.resume(state.fileRevision) }
    editing?.let {
        FileEditorPane(it, viewModel.editor, modifier)
        return
    }
    var goToLineOpen by remember { mutableStateOf(false) }
    if (goToLineOpen) {
        GoToLineDialog(onGo = { line -> goToLineOpen = false; viewModel.showLine(line) }, onDismiss = { goToLineOpen = false })
    }

    val gitStatus = rememberFileGitStatus(coreClient, viewModel::resolveLiveFilesTarget, revision = state.snapshot?.visibleEntries)
    val lineComments = rememberFileLineComments(coreClient, threadId, viewModel::resolveLiveFilesTarget)
    CompositionLocalProvider(LocalFileGitStatus provides gitStatus, LocalFileLineComments provides lineComments) {
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        FilesBrowserHeader(
            subtitle = resolvedSubtitle,
            onBack = dismissDestination,
            onNewFolder = if (effectiveCreateFolder != null) {
                {
                    newFolderName = ""
                    newFolderError = null
                    newFolderDialogOpen = true
                }
            } else {
                null
            },
        )

        if (state.currentDirectoryPath.isNotEmpty() && !state.isSearchActive) {
            FileBreadcrumbBar(
                breadcrumbs = state.breadcrumbs,
                onSelect = { crumb -> viewModel.navigateToDirectory(crumb.path) },
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp),
            )
        }

        if (state.isSearchActive) {
            FilesSearchModeSwitch(
                mode = contentSearch.mode,
                onSelect = viewModel::setSearchMode,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        if (state.actionErrorMessage != null) {
            GoatFeedbackBanner(
                message = tr.message(state.actionErrorMessage.orEmpty()),
                isDanger = true,
                onDismiss = viewModel::dismissError,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
            )
        }

        state.find?.takeIf { !state.isSearchActive }?.let { find ->
            FileFindBar(find, onQuery = viewModel::find, onMove = viewModel::moveFind, onClose = viewModel::closeFind)
        }

        Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
            if (state.isSearchActive && contentSearch.mode == FilesSearchMode.CONTENTS) {
                FilesContentSearchPanel(
                    state = contentSearch,
                    onOpenMatch = { match ->
                        viewModel.updateSearchQuery("")
                        viewModel.openFileAtLine(match.path, match.lineNumber)
                    },
                    onRetry = { viewModel.updateSearchQuery(state.searchQuery) },
                    onClear = { viewModel.updateSearchQuery("") },
                )
            } else if (state.isSearchActive) {
                when {
                    state.isSearching -> Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Search,
                            headline = tr("Searching files"),
                            detail = tr("Querying \"${state.searchQuery}\"."),
                            isLoading = true,
                        )
                    }
                    state.searchResults.isEmpty() -> Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Search,
                            headline = stringResource(R.string.label_no_files),
                            detail = tr("Try a different search."),
                            primaryLabel = stringResource(R.string.fleet_clear),
                            onPrimaryClick = { viewModel.updateSearchQuery("") },
                        )
                    }
                    else -> PullToRefreshBox(
                        isRefreshing = state.isRefreshing,
                        onRefresh = viewModel::refresh,
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        LazyColumn(
                            contentPadding = PaddingValues(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 88.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            items(state.searchResults, key = { "match:${it.kind}:${it.path}" }) { match ->
                                val isDir = match.kind == FileEntryKind.DIRECTORY
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(12.dp))
                                        .clickable {
                                            viewModel.updateSearchQuery("")
                                            if (isDir) {
                                                viewModel.navigateToDirectory(match.path)
                                            } else {
                                                viewModel.openFilePreview(match.path)
                                            }
                                        }
                                        .heightIn(min = GoatTokens.MinTouchTarget)
                                        .padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    if (isDir) {
                                        Icon(
                                            imageVector = Icons.Outlined.Folder,
                                            contentDescription = null,
                                            tint = colors.foregroundMuted,
                                            modifier = Modifier.size(19.dp),
                                        )
                                    } else {
                                        FileEntryTypeGlyph(name = match.name)
                                    }
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = match.name,
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                        Text(
                                            text = match.path,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = colors.foregroundMuted,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                when (val tState = state.treeState) {
                    is FilesBrowserLoadState.Idle, is FilesBrowserLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Folder,
                            headline = tr("Loading workspace tree"),
                            detail = tr("Reading directory listing."),
                            isLoading = true,
                        )
                    }
                    is FilesBrowserLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.Warning,
                            headline = tr("Files unavailable"),
                            detail = tr.message(tState.message),
                            primaryLabel = stringResource(R.string.bot_roster_retry),
                            onPrimaryClick = viewModel::load,
                        )
                    }
                    is FilesBrowserLoadState.Loaded -> {
                        val entries = state.scopedEntries
                        val baseDepth = if (state.currentDirectoryPath.isEmpty()) {
                            0
                        } else {
                            state.currentDirectoryPath.split("/").count { it.isNotEmpty() }
                        }
                        val listState = rememberLazyListState()

                        // Consume one-shot scroll request ONLY on intentional file open or page navigation.
                        LaunchedEffect(state.pendingScrollToPreview) {
                            if (state.pendingScrollToPreview) {
                                listState.animateScrollToItem(0)
                                viewModel.consumeScrollToPreview()
                            }
                        }

                        // A file opened at a line starts with that line in view: the preview is one tall list item.
                        val density = LocalDensity.current
                        val textMeasurer = rememberTextMeasurer()
                        val loadedPreview = (state.previewState as? FilePreviewLoadState.Loaded)?.result
                        LaunchedEffect(loadedPreview, state.highlightedLine) {
                            val firstLine = loadedPreview?.slice?.startLine ?: return@LaunchedEffect
                            val line = state.highlightedLine ?: return@LaunchedEffect
                            val lineHeight = textMeasurer.measure("0", GoatTokens.MonoStyle, softWrap = false).size.height
                            listState.scrollToItem(0, density.previewLineOffset(line - firstLine, lineHeight))
                            // This scroll can cancel the one above before it reports that it ran.
                            viewModel.consumeScrollToPreview()
                        }

                        PullToRefreshBox(
                            isRefreshing = state.isRefreshing,
                            onRefresh = viewModel::refresh,
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            LazyColumn(
                                state = listState,
                                contentPadding = PaddingValues(top = 8.dp, bottom = 88.dp),
                                modifier = Modifier.fillMaxSize(),
                            ) {
                            when (val pState = state.previewState) {
                                is FilePreviewLoadState.Idle -> Unit
                                is FilePreviewLoadState.Loading -> item(key = "preview-loading") {
                                    GoatStateCard(
                                        icon = Icons.Rounded.Description,
                                        headline = tr("Loading file preview"),
                                        detail = state.selectedFilePath.orEmpty(),
                                        isLoading = true,
                                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                                    )
                                }
                                is FilePreviewLoadState.Failed -> item(key = "preview-error") {
                                    GoatStateCard(
                                        icon = Icons.Rounded.Warning,
                                        headline = tr("Preview failed"),
                                        detail = tr.message(pState.message),
                                        primaryLabel = stringResource(R.string.library_rn_1c79d42e902ff431),
                                        onPrimaryClick = viewModel::retryFilePreview,
                                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                                    )
                                }
                                is FilePreviewLoadState.Loaded -> item(key = "preview-panel") {
                                    val result = pState.result
                                    CompositionLocalProvider(LocalWorkspacePreview provides preview) {
                                        FilePreviewPanelCard(
                                            preview = result,
                                            onClose = viewModel::closePreview,
                                            onLoadPrevious = if ((result.slice?.startLine ?: 1) > 1) {
                                                viewModel::loadPreviousPreviewPage
                                            } else {
                                                null
                                            },
                                            onLoadMore = if (result.slice?.hasMore == true) {
                                                viewModel::loadNextPreviewPage
                                            } else {
                                                null
                                            },
                                            highlightedLine = state.highlightedLine,
                                            richMediaState = state.richMediaState,
                                            fileText = state.fileText,
                                            onRetryRichMedia = viewModel::retryFilePreview,
                                            tools = if (state.fileText == null && state.fileRevision == null) null else FilePreviewTools(
                                                onEdit = state.fileRevision?.let { revision -> { viewModel.editor.open(revision) } },
                                                onFind = viewModel::openFind,
                                                onGoToLine = { goToLineOpen = true },
                                                find = state.find,
                                            ),
                                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                                        )
                                    }
                                }
                            }

                            if (entries.isEmpty()) {
                                item(key = "empty-dir") {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(horizontal = 16.dp, vertical = 20.dp),
                                        verticalArrangement = Arrangement.spacedBy(4.dp),
                                    ) {
                                        Text(
                                            text = stringResource(R.string.label_no_files),
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                        )
                                        Text(
                                            text = stringResource(R.string.label_empty_workspace),
                                            style = MaterialTheme.typography.bodyMedium,
                                            color = colors.foregroundMuted,
                                        )
                                    }
                                }
                            } else {
                                itemsIndexed(entries, key = { _, entry -> "entry:${entry.path}" }) { index, entry ->
                                    FileTreeRowCard(
                                        entry = entry,
                                        baseDepth = baseDepth,
                                        selected = state.selectedFilePath == entry.path,
                                        isFirst = index == 0,
                                        isLast = index == entries.lastIndex,
                                        onTap = {
                                            if (entry.kind == FileEntryKind.DIRECTORY) {
                                                viewModel.toggleDirectory(entry)
                                            } else {
                                                viewModel.openFilePreview(entry.path)
                                            }
                                        },
                                        onNavigateIntoDirectory = if (entry.kind == FileEntryKind.DIRECTORY) {
                                            { viewModel.navigateToDirectory(entry.path) }
                                        } else {
                                            null
                                        },
                                    )
                                }
                            }
                            item(key = "files-bottom-spacer") {
                                Spacer(modifier = Modifier.height(8.dp))
                            }
                        }
                        }
                    }
                }
            }

            FilesFloatingBottomSearchBar(
                query = state.searchQuery,
                onQueryChange = viewModel::updateSearchQuery,
                modifier = Modifier.align(Alignment.BottomCenter),
            )
        }
    }
    }

    if (newFolderDialogOpen && effectiveCreateFolder != null) {
        AlertDialog(
            onDismissRequest = { newFolderDialogOpen = false },
            containerColor = colors.card,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            title = {
                Text(
                    text = stringResource(R.string.b33_l7_folder_new),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
            },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedTextField(
                        value = newFolderName,
                        onValueChange = {
                            newFolderName = it
                            newFolderError = null
                        },
                        singleLine = true,
                        placeholder = {
                            Text(stringResource(R.string.b33_l7_folder_name), color = colors.foregroundTertiary)
                        },
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedBorderColor = colors.focus,
                            unfocusedBorderColor = colors.border,
                            focusedTextColor = colors.foreground,
                            unfocusedTextColor = colors.foreground,
                        ),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    if (newFolderError != null) {
                        Text(
                            text = tr.message(newFolderError.orEmpty()),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val trimmed = newFolderName.trim()
                        val nameError = WorkspacePathValidator.validateRelativePath(trimmed, allowEmpty = false)
                        if (nameError != null) {
                            newFolderError = nameError
                            return@TextButton
                        }
                        val fullPath = if (state.currentDirectoryPath.isEmpty()) {
                            trimmed
                        } else {
                            "${state.currentDirectoryPath}/$trimmed"
                        }
                        val validationError = WorkspacePathValidator.validateRelativePath(fullPath, allowEmpty = false)
                        if (validationError != null) {
                            newFolderError = validationError
                        } else {
                            newFolderDialogOpen = false
                            effectiveCreateFolder(fullPath)
                        }
                    },
                ) {
                    Text(stringResource(R.string.bot_roster_create), color = colors.foreground)
                }
            },
            dismissButton = {
                TextButton(onClick = { newFolderDialogOpen = false }) {
                    Text(stringResource(R.string.bot_roster_cancel), color = colors.foregroundMuted)
                }
            },
        )
    }
}
