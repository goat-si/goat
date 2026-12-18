package si.goat.mobile.features.diffviewer

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
    val vmScope = remember(coreClient, threadId, initialScope) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) { onDispose { vmScope.cancel() } }
    val viewModel = remember(coreClient, threadId, initialScope, vmScope) {
        DiffViewerViewModel(
            threadId = threadId,
            initialScope = initialScope,
            coreClient = coreClient,
            scope = vmScope,
        )
    }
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
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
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

        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                for (scopeOption in DiffScope.entries) {
                    GoatFilterPill(
                        label = scopeOption.label,
                        selected = state.selectedScope == scopeOption,
                        onClick = { viewModel.selectScope(scopeOption) },
                    )
                }
            }
            GoatSearchField(
                query = state.searchQuery,
                placeholder = "Filter changed files",
                onQueryChange = viewModel::updateSearchQuery,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    for (filter in DiffReviewFilter.entries) {
                        GoatFilterPill(
                            label = filter.label,
                            selected = state.reviewFilter == filter,
                            onClick = { viewModel.selectReviewFilter(filter) },
                        )
                    }
                }
                state.snapshot?.let { snap ->
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("+${snap.totalAdditions}", style = GoatTokens.TabularNumericStyle, color = colors.diffAddForeground)
                        Text("-${snap.totalDeletions}", style = GoatTokens.TabularNumericStyle, color = colors.diffRemoveForeground)
                    }
                }
            }
            if (state.actionBannerMessage != null) {
                Text(
                    text = state.actionBannerMessage.orEmpty(),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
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
                    LazyColumn(
                        contentPadding = PaddingValues(16.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        item(key = "diff-files-header") {
                            Text(
                                text = "Changed files (${snap.reviewedFiles}/${snap.totalFiles} reviewed)",
                                style = MaterialTheme.typography.titleMedium.copy(
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundMuted,
                            )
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
                            items(state.filteredFiles, key = { "file:${it.path}" }) { file ->
                                DiffFileRowCard(
                                    file = file,
                                    selected = state.selectedFilePath == file.path,
                                    onSelect = { viewModel.loadFile(file.path) },
                                    onToggleReviewed = { viewModel.toggleReviewed(file.path) },
                                )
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
                                item(key = "hunks-toolbar") {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    ) {
                                        Text(
                                            text = detail.summary.path,
                                            style = MaterialTheme.typography.titleMedium,
                                            color = colors.foreground,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis,
                                            modifier = Modifier.weight(1f),
                                        )
                                        if (!detail.summary.isBinary && detail.hunks.isNotEmpty()) {
                                            OutlinedButton(
                                                onClick = { viewModel.setAllHunksExpanded(state.areAllHunksCollapsed) },
                                                shape = RoundedCornerShape(12.dp),
                                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                            ) {
                                                Text(if (state.areAllHunksCollapsed) "Expand" else "Collapse", color = colors.foreground)
                                            }
                                            OutlinedButton(
                                                onClick = {
                                                    viewModel.copySelectedFileDiff()?.let { text ->
                                                        clipboard.setText(AnnotatedString(text))
                                                    }
                                                },
                                                shape = RoundedCornerShape(12.dp),
                                                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                            ) {
                                                Text("Copy", color = colors.foreground)
                                            }
                                        }
                                    }
                                }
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
                                            )
                                        }
                                    }
                                    items(detail.hunks, key = { "hunk:${it.id}" }) { hunk ->
                                        DiffHunkCard(
                                            hunk = hunk,
                                            collapsed = hunk.id in state.collapsedHunkIds,
                                            comments = viewModel.commentsFor(hunk),
                                            onToggleCollapse = { viewModel.toggleHunkExpanded(hunk.id) },
                                            onCopyHunk = {
                                                val copied = viewModel.copyHunk(hunk)
                                                clipboard.setText(AnnotatedString(copied))
                                            },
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
