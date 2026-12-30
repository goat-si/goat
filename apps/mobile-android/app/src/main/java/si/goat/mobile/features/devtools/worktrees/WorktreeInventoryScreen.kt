package si.goat.mobile.features.devtools.worktrees

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.FolderOff
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatLoadingSkeleton
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.components.GoatStateCard
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * GOAT 2 Recessed Precision Worktree Inventory screen (`list_worktrees`, `get_thread_workspace_status`, `remove_worktree`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun WorktreeInventoryScreen(
    viewModel: WorktreeInventoryViewModel,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val config = LocalConfiguration.current
    val locale = remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    }

    LaunchedEffect(viewModel) {
        if (state.inventory == null && !state.isLoading && state.errorMessage == null) {
            viewModel.load()
        }
    }

    state.removalPrompt?.let { prompt ->
        WorktreeRemovalDialog(
            prompt = prompt,
            locale = locale,
            onConfirm = viewModel::confirmRemoval,
            onDismiss = viewModel::dismissRemoval,
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onNavigateBack) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                    contentDescription = WorktreeInventoryStrings.backContentDescription(locale),
                    tint = colors.foreground,
                )
            }
            Text(
                text = WorktreeInventoryStrings.title(locale),
                style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold),
                color = colors.foreground,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            IconButton(onClick = viewModel::load) {
                Icon(Icons.Rounded.Refresh, contentDescription = WorktreeInventoryStrings.refresh(locale), tint = colors.foregroundMuted)
            }
        }
        GoatHairline()

        if (!viewModel.isRelayed) GoatSearchField(
            query = state.query,
            placeholder = stringResource(R.string.b22_worktrees_search),
            onQueryChange = viewModel::setQuery,
            modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp),
        )
        if (!viewModel.isRelayed) FlowRow(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            WorktreeInventoryFilter.entries.forEach { filter ->
                FilterChip(
                    selected = state.filter == filter,
                    onClick = { viewModel.selectFilter(filter) },
                    label = { Text(WorktreeInventoryStrings.filterLabel(filter, locale)) },
                )
            }
        }

        if (state.errorMessage != null && (state.inventory != null || viewModel.isRelayed)) {
            GoatFeedbackBanner(
                message = state.errorMessage.orEmpty(),
                isDanger = true,
                onDismiss = viewModel::dismissError,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
        }

        state.threadWorkspaceStatus?.let { wsStatus ->
            ThreadWorkspaceStatusCard(
                status = wsStatus,
                locale = locale,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
            )
            // Only here can a relayed worktree be removed: its machine does not list the others to this phone.
            if (viewModel.isRelayed) RelayedWorktreeRemoval(state, wsStatus, locale, viewModel::requestOwnRemoval)
        }

        when {
            viewModel.isRelayed -> if (state.isLoadingWorkspaceStatus && state.threadWorkspaceStatus == null) {
                GoatLoadingSkeleton(label = WorktreeInventoryStrings.loading(locale), rowCount = 1)
            }
            state.isLoading && state.inventory == null -> {
                GoatLoadingSkeleton(label = WorktreeInventoryStrings.loading(locale), rowCount = 4)
            }
            state.errorMessage != null && state.inventory == null -> {
                Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                    GoatStateCard(
                        icon = Icons.Rounded.ErrorOutline,
                        headline = WorktreeInventoryStrings.title(locale),
                        detail = state.errorMessage.orEmpty(),
                        primaryLabel = WorktreeInventoryStrings.retry(locale),
                        onPrimaryClick = viewModel::load,
                    )
                }
            }
            state.visibleWorktrees.isEmpty() -> {
                Box(modifier = Modifier.fillMaxSize().padding(16.dp), contentAlignment = Alignment.Center) {
                    GoatStateCard(
                        icon = Icons.Rounded.FolderOff,
                        headline = WorktreeInventoryStrings.emptyTitle(locale),
                        detail = WorktreeInventoryStrings.emptySubtitle(locale),
                        primaryLabel = WorktreeInventoryStrings.refresh(locale),
                        onPrimaryClick = viewModel::load,
                    )
                }
            }
            else -> {
                val snapshots = state.inventory?.snapshots.orEmpty()
                LazyColumn(
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    items(state.visibleWorktrees, key = { "worktree:${it.path}" }) { row ->
                        WorktreeRowCard(
                            row = row,
                            locale = locale,
                            removing = state.removingPath == row.path,
                            canRemove = state.removingPath == null,
                            error = state.removalErrors[row.path],
                            onRemove = { viewModel.requestRemoval(row) },
                        )
                    }
                    if (snapshots.isNotEmpty()) {
                        item(key = "snapshots-header") {
                            Text(
                                text = WorktreeInventoryStrings.snapshotsHeader(snapshots.size, locale),
                                style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(top = 8.dp).semantics { heading() },
                            )
                        }
                        // One thread can have several snapshots of one commit, and a snapshot can come without a commit.
                        itemsIndexed(snapshots, key = { index, it -> "snapshot:$index:${it.snapshot.threadId}:${it.snapshot.snapshotSha}" }) { _, snapRow ->
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                color = colors.card,
                                border = BorderStroke(0.5.dp, colors.border),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                    Text(
                                        text = snapRow.snapshot.branch ?: snapRow.snapshot.worktreePath.substringAfterLast('/'),
                                        style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                                        color = colors.foreground,
                                    )
                                    Text(
                                        text = snapRow.snapshot.reason,
                                        style = MaterialTheme.typography.bodySmall,
                                        color = colors.foregroundMuted,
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

@Composable
private fun WorktreeRemovalDialog(
    prompt: WorktreeRemovalPrompt,
    locale: Locale,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        tonalElevation = 0.dp,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = { Text(WorktreeInventoryStrings.removalTitle(prompt.force, locale)) },
        text = { Text(WorktreeInventoryStrings.removalDescription(prompt.row, prompt.force, locale)) },
        confirmButton = {
            TextButton(onClick = onConfirm) {
                Text(WorktreeInventoryStrings.removalAction(prompt.force, locale), color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text(WorktreeInventoryStrings.cancel(locale), color = colors.foreground) }
        },
    )
}

@Composable
private fun RelayedWorktreeRemoval(state: WorktreeInventoryUiState, status: ThreadWorkspaceStatus, locale: Locale, onRemove: () -> Unit) {
    val colors = GoatTheme.colors
    val path = status.worktreePath ?: return
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        state.removalErrors[path]?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        if (status.state == ThreadWorkspaceState.PRESENT) {
            val removing = state.removingPath != null
            TextButton(
                onClick = onRemove,
                enabled = !removing,
                modifier = Modifier.align(Alignment.End).heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = if (removing) WorktreeInventoryStrings.removing(locale) else WorktreeInventoryStrings.remove(locale),
                    color = if (removing) colors.foregroundMuted else colors.danger,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WorktreeRowCard(
    row: WorktreeInventoryRow,
    locale: Locale,
    removing: Boolean,
    canRemove: Boolean,
    error: String?,
    onRemove: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(14.dp),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = row.branch ?: row.path.substringAfterLast('/'),
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                row.sizeBytes?.let { bytes ->
                    Text(
                        text = WorktreeInventoryStrings.formatBytes(bytes),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Text(
                text = row.path,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (row.main) {
                    WorktreeMetaPill(WorktreeInventoryStrings.mainCheckoutBadge(locale), isWarning = false)
                } else if (row.managed) {
                    WorktreeMetaPill(WorktreeInventoryStrings.managedBadge(locale), isWarning = false)
                } else if (row.manual) {
                    WorktreeMetaPill(stringResource(R.string.b22_worktree_manual), isWarning = false)
                }
                if (row.missing) WorktreeMetaPill(stringResource(R.string.b22_worktree_missing), isWarning = true)
                if (row.busy) WorktreeMetaPill(stringResource(R.string.b22_worktree_busy), isWarning = false)
                if (row.cleanup?.planned == true) {
                    WorktreeMetaPill(WorktreeInventoryStrings.cleanupPlannedBadge(locale), isWarning = true)
                }
                if ((row.dirtyCount ?: 0) > 0) {
                    Text(
                        text = WorktreeInventoryStrings.dirtySummary(row.dirtyCount ?: 0, locale),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.warning,
                    )
                }
                if ((row.aheadCount ?: 0) > 0) {
                    Text(
                        text = WorktreeInventoryStrings.aheadSummary(row.aheadCount ?: 0, locale),
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            error?.let { Text(text = it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
            if (row.removable) {
                val removeLabel = WorktreeInventoryStrings.removeAccessibility(
                    row.branch ?: row.path.substringAfterLast('/'),
                    locale,
                )
                TextButton(
                    onClick = onRemove,
                    enabled = canRemove,
                    modifier = Modifier
                        .align(Alignment.End)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = removeLabel },
                ) {
                    Text(
                        text = if (removing) WorktreeInventoryStrings.removing(locale) else WorktreeInventoryStrings.remove(locale),
                        color = if (canRemove) colors.danger else colors.foregroundMuted,
                    )
                }
            }
        }
    }
}

@Composable
private fun WorktreeMetaPill(text: String, isWarning: Boolean) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = if (isWarning) colors.warningSurface else colors.groupedCard,
        border = BorderStroke(0.5.dp, if (isWarning) colors.warningBorder else colors.border),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.labelMedium,
            color = if (isWarning) colors.warning else colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
        )
    }
}

@Composable
fun ThreadWorkspaceStatusCard(
    status: ThreadWorkspaceStatus,
    locale: Locale? = null,
    modifier: Modifier = Modifier,
) {
    val config = LocalConfiguration.current
    val resolvedLocale = locale ?: remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault() else Locale.getDefault()
    }
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = colors.card,
        border = BorderStroke(0.5.dp, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = WorktreeInventoryStrings.workspaceStatusTitle(resolvedLocale),
                    style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                WorktreeMetaPill(
                    text = WorktreeInventoryStrings.workspaceStateLabel(status.state, resolvedLocale),
                    isWarning = status.state == ThreadWorkspaceState.MISSING || status.state == ThreadWorkspaceState.CLEANED,
                )
            }
            status.branch?.let { branch ->
                Text(text = branch, style = MaterialTheme.typography.bodySmall, color = colors.foreground)
            }
            status.worktreePath?.let { path ->
                Text(
                    text = path,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (status.recreatable == true) {
                Text(
                    text = WorktreeInventoryStrings.recreatableHint(resolvedLocale),
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
