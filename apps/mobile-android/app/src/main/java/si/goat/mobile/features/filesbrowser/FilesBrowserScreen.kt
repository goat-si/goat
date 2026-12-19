package si.goat.mobile.features.filesbrowser

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.FileEntryKind
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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

@Composable
fun FilesBrowserScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val storeHolder: FilesBrowserDestinationStoreHolder = viewModel()
    val destinationKey = "files:${coreClient::class.java.name}:${threadId.orEmpty()}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            FilesBrowserViewModel.factory(threadId = threadId, coreClient = coreClient),
        )[FilesBrowserViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    BackHandler(onBack = dismissDestination)

    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.treeState is FilesBrowserLoadState.Idle) {
            viewModel.load()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = dismissDestination, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                text = "Files",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            IconButton(onClick = viewModel::refresh, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh files", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatSearchField(
                query = state.searchQuery,
                placeholder = "Search workspace files",
                onQueryChange = viewModel::updateSearchQuery,
            )
            FileBreadcrumbBar(
                breadcrumbs = state.breadcrumbs,
                onSelect = { crumb -> viewModel.navigateToDirectory(crumb.path) },
            )
            if (state.actionErrorMessage != null) {
                GoatFeedbackBanner(
                    message = state.actionErrorMessage.orEmpty(),
                    isDanger = true,
                    onDismiss = viewModel::dismissError,
                )
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        if (state.isSearchActive) {
            when {
                state.isSearching -> Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Search,
                        headline = "Searching files",
                        detail = "Querying \"${state.searchQuery}\".",
                        isLoading = true,
                    )
                }
                state.searchResults.isEmpty() -> Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Search,
                        headline = "No matching files",
                        detail = "No workspace files matched \"${state.searchQuery}\".",
                        primaryLabel = "Clear search",
                        onPrimaryClick = { viewModel.updateSearchQuery("") },
                    )
                }
                else -> LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxSize(),
                ) {
                    items(state.searchResults, key = { "match:${it.path}" }) { match ->
                        val isDir = match.kind == FileEntryKind.DIRECTORY
                        Surface(
                            onClick = {
                                viewModel.updateSearchQuery("")
                                if (isDir) {
                                    viewModel.navigateToDirectory(match.path)
                                } else {
                                    viewModel.openFilePreview(match.path)
                                }
                            },
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = GoatTokens.MinTouchTarget)
                                    .padding(12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                Icon(
                                    imageVector = if (isDir) Icons.Rounded.Folder else Icons.Rounded.Description,
                                    contentDescription = null,
                                    tint = if (isDir) colors.foreground else colors.foregroundMuted,
                                )
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(match.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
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
                        headline = "Loading workspace tree",
                        detail = "Reading directory listing.",
                        isLoading = true,
                    )
                }
                is FilesBrowserLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Warning,
                        headline = "Could not load files",
                        detail = tState.message,
                        primaryLabel = "Retry",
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

                    LazyColumn(
                        state = listState,
                        contentPadding = PaddingValues(16.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        when (val pState = state.previewState) {
                            is FilePreviewLoadState.Idle -> Unit
                            is FilePreviewLoadState.Loading -> item(key = "preview-loading") {
                                GoatStateCard(
                                    icon = Icons.Rounded.Description,
                                    headline = "Loading file preview",
                                    detail = state.selectedFilePath.orEmpty(),
                                    isLoading = true,
                                    modifier = Modifier.padding(bottom = 12.dp),
                                )
                            }
                            is FilePreviewLoadState.Failed -> item(key = "preview-error") {
                                GoatStateCard(
                                    icon = Icons.Rounded.Warning,
                                    headline = "Preview failed",
                                    detail = pState.message,
                                    primaryLabel = "Retry",
                                    onPrimaryClick = viewModel::retryFilePreview,
                                    modifier = Modifier.padding(bottom = 12.dp),
                                )
                            }
                            is FilePreviewLoadState.Loaded -> item(key = "preview-panel") {
                                val result = pState.result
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
                                    modifier = Modifier.padding(bottom = 12.dp),
                                )
                            }
                        }

                        if (entries.isEmpty()) {
                            item(key = "empty-dir") {
                                GoatStateCard(
                                    icon = Icons.Rounded.Folder,
                                    headline = "Empty directory",
                                    detail = "No entries found under this folder.",
                                    primaryLabel = "Back to root",
                                    onPrimaryClick = { viewModel.navigateToDirectory("") },
                                )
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
}
