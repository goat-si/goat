package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Interactive Archived threads screen (RN features/archive/ArchivedThreadsScreen.tsx:54-420).
 * Wires `viewModel.setArchivedQuery`, `viewModel.setArchivedNewestFirst`, environment filter,
 * Android header menu refresh, and per-row Unarchive with TalkBack label `"Unarchive {title}"`.
 */
@Composable
internal fun SettingsArchiveScreen(
    snapshot: SettingsSuiteSnapshot,
    state: SettingsSuiteUiState,
    viewModel: SettingsSuiteViewModel,
) {
    val colors = GoatTheme.colors
    var optionsOpen by remember { mutableStateOf(false) }
    val pageUi = state.pageUi()
    val filtered = SettingsArchiveLogic.filterAndSort(snapshot, pageUi)
    val isFiltered = SettingsArchiveLogic.isFiltered(pageUi)
    val groups = filtered.groupBy { thread ->
        thread.projectTitle.ifBlank { thread.machine.ifBlank { "Archived" } }
    }

    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatSearchField(
                query = state.archivedQuery,
                placeholder = SettingsArchiveLogic.SEARCH_PLACEHOLDER,
                onQueryChange = viewModel::setArchivedQuery,
                modifier = Modifier.weight(1f),
            )
            Box {
                IconButton(onClick = { optionsOpen = true }) {
                    Icon(
                        imageVector = Icons.Outlined.FilterList,
                        contentDescription = SettingsArchiveLogic.OPTIONS_A11Y,
                        tint = if (state.archivedEnvironmentId != null || !state.archivedNewestFirst) {
                            colors.focus
                        } else {
                            colors.foregroundMuted
                        },
                    )
                }
                DropdownMenu(expanded = optionsOpen, onDismissRequest = { optionsOpen = false }) {
                    Text(
                        text = "Environment",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    DropdownMenuItem(
                        text = { Text((if (state.archivedEnvironmentId == null) "\u2713 " else "") + "All environments") },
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
                        text = "Sort by archived date",
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                    DropdownMenuItem(
                        text = { Text((if (state.archivedNewestFirst) "\u2713 " else "") + "Newest first") },
                        onClick = {
                            viewModel.setArchivedNewestFirst(true)
                            optionsOpen = false
                        },
                    )
                    DropdownMenuItem(
                        text = { Text((if (!state.archivedNewestFirst) "\u2713 " else "") + "Oldest first") },
                        onClick = {
                            viewModel.setArchivedNewestFirst(false)
                            optionsOpen = false
                        },
                    )
                    HorizontalDivider(color = colors.divider)
                    DropdownMenuItem(
                        text = { Text("Refresh archived threads") },
                        onClick = {
                            optionsOpen = false
                            viewModel.apply(SettingsMutation.Act(SettingsControlIds.ARCHIVED_REFRESH))
                            viewModel.load(preserveStatus = true)
                        },
                    )
                }
            }
        }

        LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            if (filtered.isEmpty()) {
                item {
                    Column(
                        modifier = Modifier.fillMaxWidth().padding(vertical = 24.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = SettingsArchiveLogic.emptyTitle(isFiltered),
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                        )
                        Text(
                            text = SettingsArchiveLogic.emptyDetail(isFiltered),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                return@LazyColumn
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
                                    ArchivedThreadRowItem(
                                        thread = thread,
                                        busy = state.isMutating,
                                        onUnarchive = {
                                            viewModel.apply(
                                                SettingsMutation.Act(SettingsControlIds.ARCHIVED_UNARCHIVE_PREFIX + thread.id),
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
    }
}

@Composable
private fun ArchivedThreadRowItem(
    thread: SettingsArchivedThread,
    busy: Boolean,
    onUnarchive: () -> Unit,
) {
    val colors = GoatTheme.colors
    val subtitle = listOfNotNull(
        thread.machine.takeIf { it.isNotBlank() },
        thread.branch?.takeIf { it.isNotBlank() },
    ).joinToString(" \u00b7 ")

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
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
                Text(
                    text = "Manage this thread on ${thread.machine.ifBlank { "the remote Mac" }}.",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (thread.canOperate && !thread.isRemoteMachine) {
            AutomationPillButton(
                label = "Unarchive",
                accessibilityLabel = SettingsArchiveLogic.unarchiveAccessibility(thread.title),
                enabled = !busy,
                onClick = onUnarchive,
            )
        }
    }
}
