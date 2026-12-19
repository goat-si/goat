package si.goat.mobile.features.pullrequests.files

import androidx.compose.foundation.background
import si.goat.mobile.features.pullrequests.ui.rememberRetained
import si.goat.mobile.features.pullrequests.ui.retainedKey
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.ui.PullRequestEmptyState
import si.goat.mobile.features.pullrequests.ui.PullRequestMenuButton
import si.goat.mobile.features.pullrequests.ui.PullRequestMenuItem
import si.goat.mobile.features.pullrequests.ui.PullRequestSheetHeader
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * `PullRequestFiles` form sheet (0.6 detent) and the reusable overview changed-files section.
 *
 * Ports Android branch of apps/mobile/src/features/pull-requests/PullRequestFiles.tsx:1-579.
 */
@Composable
fun PullRequestFilesSheet(
    target: PullRequestTarget,
    commit: String?,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    val navigator = LocalGoatNavigator.current
    val holder = rememberRetained(retainedKey("PullRequestFilesStateHolder", coreClient, target, commit)) { retainedScope ->
        PullRequestFilesStateHolder(
            target = target,
            commit = commit,
            coreClient = coreClient,
            scope = retainedScope,
        )
    }
    LaunchedEffect(holder) { holder.load() }
    val state by holder.uiState.collectAsState()

    PullRequestFilesSheetContent(
        state = state,
        canOpenFile = { path -> navigator.canDraw(PullRequestRoutes.file(target, path, commit)) },
        onClose = { navigator.goBack() },
        onToggleHideTestFiles = holder::toggleHideTestFiles,
        onShowAllFiles = holder::showAllFiles,
        onToggleDirectory = holder::toggleDirectory,
        onSelectFile = { path ->
            val route = PullRequestRoutes.file(target, path, commit)
            if (navigator.canDraw(route)) {
                navigator.goBack()
                navigator.navigate(route)
            }
        },
        onLoadMore = holder::loadMore,
        onRetry = holder::retry,
        modifier = modifier,
    )
}

@Composable
internal fun PullRequestFilesSheetContent(
    state: PullRequestFilesUiState,
    canOpenFile: (String) -> Boolean,
    onClose: () -> Unit,
    onToggleHideTestFiles: () -> Unit,
    onShowAllFiles: () -> Unit,
    onToggleDirectory: (String) -> Unit,
    onSelectFile: (String) -> Unit,
    onLoadMore: () -> Unit,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier
            .fillMaxSize()
            .background(colors.card)
            .navigationBarsPadding(),
    ) {
        PullRequestSheetHeader(
            title = "Changed files",
            subtitle = state.subtitle,
            onClose = onClose,
            actions = {
                FileFilterMenuButton(
                    hideTestFiles = state.hideTestFiles,
                    onToggle = onToggleHideTestFiles,
                )
            },
        )
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 20.dp),
        ) {
            item(key = "header") {
                FilesStatusHeader(state = state, onShowAllFiles = onShowAllFiles)
            }
            if (state.isLoading && state.sheetItems.isEmpty() && state.unavailableMessage == null) {
                items(state.loadingRowCount, key = { "skeleton:$it" }) { index ->
                    FileRowSkeleton(index = index)
                }
            } else {
                items(state.sheetItems, key = { it.key }) { item ->
                    when (item) {
                        is PullRequestFileSheetItem.Directory -> DirectoryRow(
                            directory = item.directory,
                            collapsed = item.collapsed,
                            onClick = { onToggleDirectory(item.directory) },
                        )
                        is PullRequestFileSheetItem.FileItem -> PullRequestFileRow(
                            file = item.file,
                            viewed = state.isViewed(item.file.path),
                            directory = null,
                            enabled = canOpenFile(item.file.path),
                            onClick = { onSelectFile(item.file.path) },
                        )
                    }
                }
            }
            item(key = "footer") {
                FilesFooterContent(state = state, onLoadMore = onLoadMore, onRetry = onRetry)
            }
        }
    }
}

/**
 * Reusable overview changed-files section (ports `usePullRequestFilesSection`, PullRequestFiles.tsx:287-395).
 */
@Composable
fun PullRequestFilesSection(
    target: PullRequestTarget,
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    val navigator = LocalGoatNavigator.current
    val holder = rememberRetained(retainedKey("PullRequestFilesStateHolder", coreClient, target)) { retainedScope ->
        PullRequestFilesStateHolder(
            target = target,
            commit = null,
            coreClient = coreClient,
            scope = retainedScope,
            includeBreakdown = true,
        )
    }
    LaunchedEffect(holder) { holder.load() }
    val state by holder.uiState.collectAsState()

    Column(modifier.fillMaxWidth()) {
        if (state.unavailableMessage != null) {
            Text(
                text = state.unavailableMessage!!,
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.padding(vertical = 24.dp),
            )
            return
        }
        if (state.error != null) {
            PullRequestEmptyState(
                title = "Couldn't load this ${state.terminology.singular}",
                detail = state.error,
            )
        }
        if (state.isLoading) {
            Row(
                Modifier.fillMaxWidth().padding(vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "Changed files",
                        style = MaterialTheme.typography.titleMedium,
                        color = GoatTheme.colors.foreground,
                        modifier = Modifier.semantics { heading() },
                    )
                    state.detail?.let { pr ->
                        Text(
                            text = if (pr.changedFiles == 1) "1 file" else "${pr.changedFiles} files",
                            style = MaterialTheme.typography.bodySmall,
                            color = GoatTheme.colors.foregroundMuted,
                        )
                    }
                }
                state.detail?.let { pr ->
                    PullRequestDiffStats(additions = pr.additions, deletions = pr.deletions, compact = true)
                }
            }
            repeat(state.loadingRowCount) { index -> FileRowSkeleton(index = index) }
        } else {
            val files = state.parsed as? PullRequestParsedDiff.Files
            if (files != null) {
                Row(
                    Modifier.fillMaxWidth().padding(vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(
                            text = "Changed files",
                            style = MaterialTheme.typography.titleMedium,
                            color = GoatTheme.colors.foreground,
                            modifier = Modifier.semantics { heading() },
                        )
                        state.summaryDescription?.let { desc ->
                            Text(
                                text = desc,
                                style = MaterialTheme.typography.bodySmall,
                                color = GoatTheme.colors.foregroundMuted,
                            )
                        }
                        state.breakdown?.let { ChangeBreakdownLine(breakdown = it) }
                    }
                    PullRequestDiffStats(additions = files.additions, deletions = files.deletions, compact = true)
                    FileFilterMenuButton(hideTestFiles = state.hideTestFiles, onToggle = holder::toggleHideTestFiles)
                }
            }
            NoVisibleFilesContent(state = state, onShowAllFiles = holder::showAllFiles)
            files?.files?.forEach { file ->
                val route = PullRequestRoutes.file(target, file.path)
                PullRequestFileRow(
                    file = file,
                    viewed = state.isViewed(file.path),
                    directory = fileDirectory(file.path).ifEmpty { null },
                    enabled = navigator.canDraw(route),
                    onClick = { navigator.navigate(route) },
                )
            }
        }
        FilesFooterContent(state = state, onLoadMore = holder::loadMore, onRetry = holder::retry)
    }
}

@Composable
private fun FilesStatusHeader(
    state: PullRequestFilesUiState,
    onShowAllFiles: () -> Unit,
) {
    val colors = GoatTheme.colors
    if (state.unavailableMessage != null) {
        Text(
            text = state.unavailableMessage,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(vertical = 24.dp),
        )
        return
    }
    if (state.error != null && state.parsed !is PullRequestParsedDiff.Files) {
        PullRequestEmptyState(
            title = "Couldn't load this ${state.terminology.singular}",
            detail = state.error,
        )
    }
    val parsed = state.parsed as? PullRequestParsedDiff.Files
    if (parsed != null) {
        Row(
            Modifier.fillMaxWidth().padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            state.summaryDescription?.let { desc ->
                Text(
                    text = desc,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
            }
            PullRequestDiffStats(additions = parsed.additions, deletions = parsed.deletions, compact = true)
        }
    }
    NoVisibleFilesContent(state = state, onShowAllFiles = onShowAllFiles)
}

@Composable
private fun NoVisibleFilesContent(
    state: PullRequestFilesUiState,
    onShowAllFiles: () -> Unit,
) {
    if (state.unavailableMessage != null) return
    val parsed = state.parsed
    if (parsed is PullRequestParsedDiff.Files) {
        if (parsed.files.isEmpty() && state.hiddenTestFileCount > 0) {
            PullRequestEmptyState(
                title = if (state.nextCursor != null) "No non-test files loaded yet" else "Only test files changed",
                detail = "Test files are hidden from this review.",
                actionLabel = "Show test files",
                onAction = onShowAllFiles,
            )
        }
        return
    }
    if (!state.isLoading && state.error == null) {
        Text(
            text = "No text changes available.",
            style = MaterialTheme.typography.bodyMedium,
            color = GoatTheme.colors.foregroundMuted,
            modifier = Modifier.padding(vertical = 24.dp),
        )
    }
}

@Composable
private fun FilesFooterContent(
    state: PullRequestFilesUiState,
    onLoadMore: () -> Unit,
    onRetry: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (state.nextCursor != null) {
            Button(
                onClick = if (state.error != null) onRetry else onLoadMore,
                enabled = !state.isLoadingMore,
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.secondarySurface,
                    contentColor = colors.onSecondarySurface,
                ),
                elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                if (state.isLoadingMore) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(18.dp),
                    )
                } else {
                    Text(
                        text = if (state.error != null) "Retry loading files" else "Load more files",
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
        }
        if (state.viewedError != null) {
            Text(
                text = state.viewedError,
                style = MaterialTheme.typography.bodySmall,
                color = colors.danger,
                modifier = Modifier.padding(vertical = 4.dp),
            )
        }
        val notice = (state.parsed as? PullRequestParsedDiff.Files)?.notice
        if (notice != null) {
            Text(
                text = notice,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(vertical = 12.dp),
            )
        }
    }
}

@Composable
internal fun FileFilterMenuButton(
    hideTestFiles: Boolean,
    onToggle: () -> Unit,
) {
    PullRequestMenuButton(
        contentDescription = "Filter review files",
        icon = Icons.Rounded.FilterList,
        items = listOf(
            PullRequestMenuItem(id = "hide-tests", title = "Hide test files", checked = hideTestFiles),
        ),
        onSelect = { onToggle() },
    )
}
