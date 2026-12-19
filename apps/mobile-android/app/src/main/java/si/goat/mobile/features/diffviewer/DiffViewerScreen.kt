package si.goat.mobile.features.diffviewer

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private const val DIFF_GUTTER_AND_PADDING_DP = 108f

internal class DiffViewerDestinationStoreHolder : ViewModel() {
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
fun DiffViewerScreen(
    threadId: String?,
    coreClient: GoatCoreClient,
    onNavigateBack: () -> Unit,
    initialScope: DiffScope = DiffScope.WORKING_TREE,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val storeHolder: DiffViewerDestinationStoreHolder = viewModel()
    val destinationKey = "diff:${coreClient::class.java.name}:${threadId.orEmpty()}:${initialScope.name}"
    val viewModel = remember(storeHolder, destinationKey) {
        val store = storeHolder.storeFor(destinationKey)
        ViewModelProvider(
            store,
            DiffViewerViewModel.factory(
                threadId = threadId,
                initialScope = initialScope,
                coreClient = coreClient,
            ),
        )[DiffViewerViewModel::class.java]
    }
    viewModel.attachClient(coreClient)

    val dismissDestination: () -> Unit = {
        storeHolder.clear(destinationKey)
        onNavigateBack()
    }

    BackHandler(onBack = dismissDestination)

    val state by viewModel.uiState.collectAsStateWithLifecycle()

    LaunchedEffect(viewModel) {
        if (state.snapshotState is DiffViewerLoadState.Idle) {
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
                text = "Diff Viewer",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
            IconButton(onClick = viewModel::load, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.Refresh, contentDescription = "Refresh diff", tint = colors.foreground)
            }
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        // PHIL-05 + PHIL-06: one primary segmented control + optical spacing + search & fixed-width dropdown.
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            DiffScopeSegmentedBar(
                selectedScope = state.selectedScope,
                onSelectScope = viewModel::selectScope,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                GoatSearchField(
                    query = state.searchQuery,
                    placeholder = "Filter changed files",
                    onQueryChange = viewModel::updateSearchQuery,
                    modifier = Modifier.weight(1f),
                )
                DiffReviewFilterDropdown(
                    selectedFilter = state.reviewFilter,
                    onSelectFilter = viewModel::selectReviewFilter,
                )
            }
            if (state.actionBannerMessage != null) {
                GoatFeedbackBanner(
                    message = state.actionBannerMessage.orEmpty(),
                    onDismiss = viewModel::dismissActionBanner,
                )
            }
        }

        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        when (val snapState = state.snapshotState) {
            is DiffViewerLoadState.Idle, is DiffViewerLoadState.Loading -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Code,
                        headline = "Loading unified diff",
                        detail = "Reading changed files for ${state.selectedScope.label}.",
                        isLoading = true,
                    )
                }
            }
            is DiffViewerLoadState.Failed -> {
                Column(modifier = Modifier.padding(16.dp)) {
                    GoatStateCard(
                        icon = Icons.Rounded.Warning,
                        headline = "Could not load diff",
                        detail = snapState.message,
                        primaryLabel = "Retry",
                        onPrimaryClick = viewModel::load,
                    )
                }
            }
            is DiffViewerLoadState.Loaded -> {
                val snap = snapState.snapshot
                if (snap.files.isEmpty()) {
                    Column(modifier = Modifier.padding(16.dp)) {
                        GoatStateCard(
                            icon = Icons.Rounded.CheckCircle,
                            headline = "Clean working tree",
                            detail = "No changed files in ${state.selectedScope.label}.",
                            primaryLabel = "Refresh",
                            onPrimaryClick = viewModel::load,
                        )
                    }
                } else {
                    val density = LocalDensity.current
                    val textMeasurer = rememberTextMeasurer()

                    BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
                        val viewportWidthDp = (maxWidth.value - 32f).coerceAtLeast(200f)
                        val loadedDetail = (state.fileState as? DiffFileLoadState.Loaded)?.detail
                        val virtualItems = remember(loadedDetail, state.collapsedHunkIds, state.reviewComments) {
                            if (loadedDetail == null) {
                                emptyList()
                            } else {
                                buildDiffVirtualItems(
                                    detail = loadedDetail,
                                    collapsedHunkIds = state.collapsedHunkIds,
                                    commentsForHunk = viewModel::commentsFor,
                                )
                            }
                        }

                        // Precompute per-hunk shared ScrollState and accurately measured uniform bounded row width.
                        val hunkScrollStates = remember(loadedDetail?.summary?.path, loadedDetail?.hunks) {
                            loadedDetail?.hunks?.associate { it.id to ScrollState(0) }.orEmpty()
                        }
                        val hunkRowWidthsDp = remember(loadedDetail?.summary?.path, loadedDetail?.hunks, viewportWidthDp, density) {
                            loadedDetail?.hunks?.associate { hunk ->
                                val candidates = selectDiffMeasurementCandidates(hunk.lines)
                                var maxPx = 0
                                for (candidate in candidates) {
                                    val px = textMeasurer.measure(
                                        text = candidate,
                                        style = GoatTokens.MonoStyle,
                                        maxLines = 1,
                                        softWrap = false,
                                    ).size.width
                                    if (px > maxPx) maxPx = px
                                }
                                val measuredCodeDp = with(density) { maxPx.toDp().value }
                                hunk.id to computeDiffHunkRowWidthDp(
                                    viewportWidthDp = viewportWidthDp,
                                    maxCodeWidthDp = measuredCodeDp,
                                    gutterAndPaddingDp = DIFF_GUTTER_AND_PADDING_DP,
                                )
                            }.orEmpty()
                        }

                        LazyColumn(
                            contentPadding = PaddingValues(16.dp),
                            modifier = Modifier.fillMaxSize(),
                        ) {
                            item(key = "diff-files-header") {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(bottom = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                ) {
                                    Text(
                                        text = "Changed files (${snap.reviewedFiles}/${snap.totalFiles} reviewed)",
                                        style = MaterialTheme.typography.titleMedium.copy(
                                            fontFeatureSettings = GoatTokens.TabularFontFeature,
                                        ),
                                        color = colors.foregroundMuted,
                                    )
                                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                        Text("+${snap.totalAdditions}", style = GoatTokens.TabularNumericStyle, color = colors.diffAddForeground)
                                        Text("-${snap.totalDeletions}", style = GoatTokens.TabularNumericStyle, color = colors.diffRemoveForeground)
                                    }
                                }
                            }
                            if (state.filteredFiles.isEmpty()) {
                                item(key = "diff-empty-filter") {
                                    GoatStateCard(
                                        icon = Icons.Rounded.Code,
                                        headline = "No files match filter",
                                        detail = "Reset search or review filters to show all ${snap.totalFiles} files.",
                                        primaryLabel = "Reset filters",
                                        onPrimaryClick = viewModel::resetFilters,
                                    )
                                }
                            } else {
                                val filtered = state.filteredFiles
                                itemsIndexed(filtered, key = { _, file -> "file:${file.path}" }) { index, file ->
                                    DiffFileRowCard(
                                        file = file,
                                        selected = state.selectedFilePath == file.path,
                                        isFirst = index == 0,
                                        isLast = index == filtered.lastIndex,
                                        onSelect = { viewModel.loadFile(file.path) },
                                        onToggleReviewed = { viewModel.toggleReviewed(file.path) },
                                    )
                                }
                            }

                            item(key = "diff-section-spacer") {
                                Spacer(modifier = Modifier.height(14.dp))
                            }

                            // PHIL-04 invariant toolbar silhouette: stays pinned whenever a file is selected,
                            // dimming controls in place while loading, failed, binary, or empty.
                            val activePath = state.selectedFilePath
                            if (activePath != null) {
                                val hasInteractiveHunks = loadedDetail != null &&
                                    !loadedDetail.summary.isBinary &&
                                    loadedDetail.hunks.isNotEmpty()
                                item(key = "hunks-toolbar") {
                                    Row(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(bottom = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Text(
                                            text = activePath,
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                        OutlinedButton(
                                            onClick = { viewModel.setAllHunksExpanded(state.areAllHunksCollapsed) },
                                            enabled = hasInteractiveHunks,
                                            shape = RoundedCornerShape(12.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(
                                                text = if (state.areAllHunksCollapsed) "Expand" else "Collapse",
                                                color = if (hasInteractiveHunks) colors.foreground else colors.foregroundTertiary,
                                            )
                                        }
                                        OutlinedButton(
                                            onClick = {
                                                viewModel.copySelectedFileDiff()?.let { text ->
                                                    clipboard.setText(AnnotatedString(text))
                                                }
                                            },
                                            enabled = hasInteractiveHunks,
                                            shape = RoundedCornerShape(12.dp),
                                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                        ) {
                                            Text(
                                                text = "Copy",
                                                color = if (hasInteractiveHunks) colors.foreground else colors.foregroundTertiary,
                                            )
                                        }
                                    }
                                }
                            }

                            when (val fState = state.fileState) {
                                is DiffFileLoadState.Idle -> Unit
                                is DiffFileLoadState.Loading -> {
                                    item(key = "hunks-loading") {
                                        GoatStateCard(
                                            icon = Icons.Rounded.Code,
                                            headline = "Loading file hunks",
                                            detail = state.selectedFilePath.orEmpty(),
                                            isLoading = true,
                                        )
                                    }
                                }
                                is DiffFileLoadState.Failed -> {
                                    item(key = "hunks-error") {
                                        GoatStateCard(
                                            icon = Icons.Rounded.Warning,
                                            headline = "Could not load file diff",
                                            detail = fState.message,
                                            primaryLabel = "Retry",
                                            onPrimaryClick = { state.selectedFilePath?.let(viewModel::loadFile) },
                                        )
                                    }
                                }
                                is DiffFileLoadState.Loaded -> {
                                    val detail = fState.detail
                                    if (detail.summary.isBinary) {
                                        item(key = "binary-notice") {
                                            GoatStateCard(
                                                icon = Icons.Rounded.Warning,
                                                headline = "Binary file diff unavailable",
                                                detail = "Binary files cannot be rendered safely as unified text hunks.",
                                            )
                                        }
                                    } else {
                                        if (detail.summary.isTruncated || detail.truncationReason != null) {
                                            item(key = "truncation-banner") {
                                                GoatFeedbackBanner(
                                                    message = detail.truncationReason
                                                        ?: "Diff output was truncated to protect mobile responsiveness.",
                                                    isWarning = true,
                                                    modifier = Modifier.padding(top = 6.dp),
                                                )
                                            }
                                        }
                                        items(
                                            items = virtualItems,
                                            key = { it.stableKey },
                                            contentType = { item ->
                                                when (item) {
                                                    is DiffVirtualItem.HunkHeader -> "diff-hunk-header"
                                                    is DiffVirtualItem.CodeLine -> "diff-code-line"
                                                    is DiffVirtualItem.ReviewComment -> "diff-review-comment"
                                                }
                                            },
                                        ) { item ->
                                            when (item) {
                                                is DiffVirtualItem.HunkHeader -> DiffHunkHeaderRow(
                                                    hunk = item.hunk,
                                                    collapsed = item.collapsed,
                                                    hasBody = item.hasBody,
                                                    onToggleCollapse = { viewModel.toggleHunkExpanded(item.hunk.id) },
                                                    onCopyHunk = {
                                                        val copied = viewModel.copyHunk(item.hunk)
                                                        clipboard.setText(AnnotatedString(copied))
                                                    },
                                                )
                                                is DiffVirtualItem.CodeLine -> DiffCodeLineRow(
                                                    line = item.line,
                                                    renderedText = item.renderedText,
                                                    isContinuationChunk = item.isContinuationChunk,
                                                    sharedRowWidth = (hunkRowWidthsDp[item.hunkId] ?: viewportWidthDp).dp,
                                                    horizontalScrollState = hunkScrollStates[item.hunkId] ?: remember(item.hunkId) { ScrollState(0) },
                                                    isLastInHunk = item.isLastInHunk,
                                                )
                                                is DiffVirtualItem.ReviewComment -> DiffHunkCommentRow(
                                                    comment = item.comment,
                                                    isFirstInGroup = item.isFirstInGroup,
                                                    isLastInHunk = item.isLastInHunk,
                                                )
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
