package si.goat.mobile.features.settings.archive

import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.bot.AutomationPillButton
import si.goat.mobile.features.settings.pages.SettingsArchiveLogic
import si.goat.mobile.features.settings.SettingsArchivedThread
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteUiState
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.pages.selected
import si.goat.mobile.features.settings.pages.threads
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** Swipe actions available on an operable archived thread row (RN ArchivedThreadsScreen.tsx:261-283). */
internal enum class ArchivedThreadSwipeAction { UNARCHIVE, DELETE }

/** Maps a Material 3 [SwipeToDismissBoxValue] to an archived-thread action when the row is operable. */
internal fun archivedThreadSwipeAction(
    value: SwipeToDismissBoxValue,
    canOperate: Boolean,
    isRemoteMachine: Boolean,
    remoteDeleteArchive: Boolean = false,
): ArchivedThreadSwipeAction? = when {
    !canOperate || (isRemoteMachine && !remoteDeleteArchive) -> null
    value == SwipeToDismissBoxValue.StartToEnd -> ArchivedThreadSwipeAction.UNARCHIVE
    value == SwipeToDismissBoxValue.EndToStart -> ArchivedThreadSwipeAction.DELETE
    else -> null
}

/**
 * Interactive Archived threads screen (RN features/archive/ArchivedThreadsScreen.tsx:54-420).
 * Wires `viewModel.setArchivedQuery`, `viewModel.setArchivedNewestFirst`, environment filter,
 * Android header menu refresh, and per-row Unarchive + confirmed Delete (buttons and Material 3
 * `SwipeToDismissBox` swipe actions).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsArchiveScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
    recoveryRpc: LiveViewHostRpc? = LiveSettingsSuiteRuntimeBindings.liveViewHttp,
    recoveryController: DeletedThreadRecoveryController? = null,
) {
    val colors = GoatTheme.colors
    var optionsOpen by remember { mutableStateOf(false) }
    val pageUi = state.pageUi()
    val filtered = SettingsArchiveLogic.filterAndSort(snapshot, pageUi)
    val isFiltered = SettingsArchiveLogic.isFiltered(pageUi)
    val archivedFallbackGroup = stringResource(R.string.threads_archived)
    val groups = filtered.groupBy { thread ->
        thread.projectTitle.ifBlank { thread.machine.ifBlank { archivedFallbackGroup } }
    }
    val recoveryScope = rememberCoroutineScope()
    val targetRecoveryEnv = state.archivedEnvironmentId
        ?: snapshot.environments.firstOrNull { it.connected }?.id
        ?: snapshot.environments.firstOrNull()?.id
    // "All environments" covers every connected computer, since each one keeps its own deleted threads.
    val recoveryMachines = snapshot.environments
        .filter { if (state.archivedEnvironmentId == null) it.connected else it.id == state.archivedEnvironmentId }
        .map { DeletedThreadMachine(it.id, it.label) }
    val activeRecoveryController = recoveryController ?: remember(recoveryRpc, targetRecoveryEnv, recoveryMachines) {
        DeletedThreadRecoveryController(
            rpc = recoveryRpc,
            environmentId = targetRecoveryEnv,
            machines = recoveryMachines,
            scope = recoveryScope,
            onRestored = { _, _ -> viewModel.refreshArchivedThreads() },
        )
    }
    val recoveryState by activeRecoveryController.state.collectAsStateWithLifecycle()
    DisposableEffect(activeRecoveryController, recoveryController) {
        onDispose {
            if (recoveryController == null) activeRecoveryController.cancel()
        }
    }
    LaunchedEffect(activeRecoveryController, targetRecoveryEnv) {
        if (recoveryController == null && recoveryRpc != null) {
            activeRecoveryController.load()
        }
    }

    Column(Modifier.fillMaxSize()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatSearchField(
                query = state.archivedQuery,
                placeholder = stringResource(R.string.settings_suite_search_archived),
                onQueryChange = viewModel::setArchivedQuery,
                modifier = Modifier.weight(1f),
            )
            Box {
                IconButton(onClick = { optionsOpen = true }) {
                    Icon(
                        imageVector = Icons.Outlined.FilterList,
                        contentDescription = stringResource(R.string.settings_archive_options_a11y),
                        tint = if (state.archivedEnvironmentId != null || !state.archivedNewestFirst) {
                            colors.focus
                        } else {
                            colors.foregroundMuted
                        },
                    )
                }
                DropdownMenu(expanded = optionsOpen, onDismissRequest = { optionsOpen = false }) {
                    Text(
                        text = stringResource(R.string.palette_hint_environment),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    val allEnvsLabel = stringResource(R.string.settings_suite_scope_all_envs)
                    DropdownMenuItem(
                        text = { Text((if (state.archivedEnvironmentId == null) "\u2713 " else "") + allEnvsLabel) },
                        onClick = {
                            viewModel.setArchivedEnvironmentId(null)
                            optionsOpen = false
                        },
                    )
                    snapshot.environments.forEach { env ->
                        val selected = state.archivedEnvironmentId == env.id
                        DropdownMenuItem(
                            text = { Text((if (selected) "\u2713 " else "") + env.label) },
                            onClick = {
                                viewModel.setArchivedEnvironmentId(env.id)
                                optionsOpen = false
                            },
                        )
                    }
                    HorizontalDivider(color = colors.divider)
                    Text(
                        text = stringResource(R.string.settings_archive_sort_by_date),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    val newestLabel = stringResource(R.string.settings_suite_newest_first)
                    val oldestLabel = stringResource(R.string.settings_suite_oldest_first)
                    DropdownMenuItem(
                        text = { Text((if (state.archivedNewestFirst) "\u2713 " else "") + newestLabel) },
                        onClick = {
                            viewModel.setArchivedNewestFirst(true)
                            optionsOpen = false
                        },
                    )
                    DropdownMenuItem(
                        text = { Text((if (!state.archivedNewestFirst) "\u2713 " else "") + oldestLabel) },
                        onClick = {
                            viewModel.setArchivedNewestFirst(false)
                            optionsOpen = false
                        },
                    )
                    HorizontalDivider(color = colors.divider)
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.settings_archive_refresh)) },
                        onClick = {
                            optionsOpen = false
                            viewModel.refreshArchivedThreads()
                            activeRecoveryController.load()
                        },
                    )
                }
            }
        }

        PullToRefreshBox(
            isRefreshing = state.isRefreshing,
            onRefresh = {
                viewModel.refreshArchivedThreads()
                activeRecoveryController.load()
            },
            modifier = Modifier.weight(1f).fillMaxWidth(),
        ) {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(16.dp),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                if (filtered.isEmpty()) {
                    item {
                        Column(
                            modifier = Modifier.fillMaxWidth().padding(vertical = 24.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Text(
                                text = stringResource(
                                    if (isFiltered) R.string.settings_archive_no_match_title else R.string.settings_suite_no_archived,
                                ),
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = stringResource(
                                    if (isFiltered) R.string.settings_archive_no_match_detail else R.string.settings_archive_empty_detail,
                                ),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }

                groups.forEach { (groupTitle, threads) ->
                    item(key = "archive-group-$groupTitle") {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(
                                text = groupTitle,
                                style = MaterialTheme.typography.labelLarge,
                                color = colors.foregroundMuted,
                            )
                            Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                                Column(Modifier.fillMaxWidth()) {
                                    threads.forEachIndexed { index, thread ->
                                        if (index > 0) HorizontalDivider(color = colors.divider)
                                        key("${thread.environmentId}:${thread.id}") {
                                            ArchivedThreadRowItem(
                                                thread = thread,
                                                busy = state.isMutating,
                                                onUnarchive = {
                                                    viewModel.apply(
                                                        SettingsMutation.Act(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX + thread.id),
                                                    )
                                                },
                                                onDelete = {
                                                    viewModel.request(
                                                        SettingsArchiveLogic.deleteConfirmation(
                                                            thread,
                                                            // What this computer said about keeping deleted threads for 7 days.
                                                            ThreadHostAccessStore.snapshot.value.accessFor(thread.environmentId)?.softDeleteReceipts,
                                                        ),
                                                    )
                                                },
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if (recoveryRpc != null || recoveryController != null || recoveryState.receipts.isNotEmpty()) {
                    item(key = "recently-deleted-recovery-shelf") {
                        DeletedThreadRecoverySection(
                            state = recoveryState,
                            onRetry = activeRecoveryController::load,
                            onRestore = activeRecoveryController::restore,
                            onPurge = activeRecoveryController::purge,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ArchivedThreadRowItem(
    thread: SettingsArchivedThread,
    busy: Boolean,
    onUnarchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val operable = thread.isOperable
    if (!operable) {
        ArchivedThreadRowContent(thread = thread, busy = busy, operable = false, onUnarchive = onUnarchive, onDelete = onDelete)
        return
    }
    val currentBusy by rememberUpdatedState(busy)
    val currentOnUnarchive by rememberUpdatedState(onUnarchive)
    val currentOnDelete by rememberUpdatedState(onDelete)
    val dismissState = rememberSwipeToDismissBoxState(
        confirmValueChange = { target ->
            if (!currentBusy) {
                when (archivedThreadSwipeAction(target, thread.canOperate, thread.isRemoteMachine, thread.remoteDeleteArchive)) {
                    ArchivedThreadSwipeAction.UNARCHIVE -> currentOnUnarchive()
                    ArchivedThreadSwipeAction.DELETE -> currentOnDelete()
                    null -> Unit
                }
            }
            // Snap back while the host mutation runs or the Delete confirmation dialog is shown.
            false
        },
    )
    SwipeToDismissBox(
        state = dismissState,
        gesturesEnabled = !busy,
        backgroundContent = { ArchivedThreadSwipeBackground(dismissState.dismissDirection) },
    ) {
        ArchivedThreadRowContent(
            thread = thread,
            busy = busy,
            operable = true,
            onUnarchive = onUnarchive,
            onDelete = onDelete,
        )
    }
}

@Composable
private fun ArchivedThreadSwipeBackground(direction: SwipeToDismissBoxValue) {
    val colors = GoatTheme.colors
    val background = when (direction) {
        SwipeToDismissBoxValue.StartToEnd -> colors.groupedCard
        SwipeToDismissBoxValue.EndToStart -> colors.dangerSurface
        SwipeToDismissBoxValue.Settled -> Color.Transparent
    }
    val alignment = when (direction) {
        SwipeToDismissBoxValue.EndToStart -> Alignment.CenterEnd
        else -> Alignment.CenterStart
    }
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(background)
            .padding(horizontal = 20.dp),
        contentAlignment = alignment,
    ) {
        when (direction) {
            SwipeToDismissBoxValue.StartToEnd -> Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.AutoMirrored.Outlined.Undo, contentDescription = null, tint = colors.foreground)
                Text(stringResource(R.string.settings_suite_unarchive), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
            }
            SwipeToDismissBoxValue.EndToStart -> Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(stringResource(R.string.settings_suite_delete), style = MaterialTheme.typography.labelLarge, color = colors.danger)
                Icon(Icons.Outlined.Delete, contentDescription = null, tint = colors.danger)
            }
            SwipeToDismissBoxValue.Settled -> Unit
        }
    }
}

@Composable
private fun ArchivedThreadRowContent(
    thread: SettingsArchivedThread,
    busy: Boolean,
    operable: Boolean,
    onUnarchive: () -> Unit,
    onDelete: () -> Unit,
) {
    val colors = GoatTheme.colors
    val subtitle = listOfNotNull(
        thread.machine.takeIf { it.isNotBlank() },
        thread.branch?.takeIf { it.isNotBlank() },
    ).joinToString(" \u00b7 ")

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card)
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = thread.title,
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle.isNotBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (thread.isRemoteMachine) {
                val remoteLabel = thread.machine.ifBlank { stringResource(R.string.settings_archive_remote_fallback) }
                Text(
                    text = stringResource(R.string.settings_archive_remote_manage, remoteLabel),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (operable) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                AutomationPillButton(
                    label = stringResource(R.string.settings_suite_unarchive),
                    accessibilityLabel = stringResource(R.string.settings_archive_unarchive_a11y, thread.title),
                    enabled = !busy,
                    onClick = onUnarchive,
                )
                AutomationPillButton(
                    label = stringResource(R.string.settings_suite_delete),
                    accessibilityLabel = stringResource(R.string.settings_archive_delete_a11y, thread.title),
                    destructive = true,
                    enabled = !busy,
                    onClick = onDelete,
                )
            }
        }
    }
}
