package si.goat.mobile.ui.features.threads

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.Unarchive
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.PullRequestBadgeState
import si.goat.mobile.core.ThreadSummary
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun ThreadsFilterHeader(
    state: ThreadsUiState,
    onSearchChange: (String) -> Unit,
    onSelectGrouping: (ThreadGroupingMode) -> Unit,
    onSelectStatus: (ThreadStatusFilter) -> Unit,
    onSelectMachine: (String?) -> Unit,
    onToggleOwnedOnly: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        GoatSearchField(
            query = state.searchQuery,
            placeholder = "Search threads, projects, or snippets",
            onQueryChange = onSearchChange,
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ThreadGroupingMode.entries.forEach { mode ->
                GoatFilterPill(
                    label = mode.label,
                    selected = state.groupingMode == mode,
                    onClick = { onSelectGrouping(mode) },
                )
            }
            GoatFilterPill(
                label = "Owned agents only",
                selected = state.ownedAgentsOnly,
                onClick = onToggleOwnedOnly,
            )
        }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            ThreadStatusFilter.entries.forEach { filter ->
                GoatFilterPill(
                    label = filter.label,
                    selected = state.statusFilter == filter,
                    onClick = { onSelectStatus(filter) },
                )
            }
            if (state.availableMachines.size > 1) {
                GoatFilterPill(
                    label = "All machines",
                    selected = state.selectedMachine == null,
                    onClick = { onSelectMachine(null) },
                )
                state.availableMachines.forEach { machine ->
                    GoatFilterPill(
                        label = machine,
                        selected = state.selectedMachine == machine,
                        onClick = { onSelectMachine(machine) },
                    )
                }
            }
        }
    }
}

@Composable
internal fun ThreadProjectHeader(
    projectName: String,
    count: Int,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 6.dp, bottom = 2.dp, start = 4.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Folder,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = projectName,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = count.toString(),
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundTertiary,
        )
    }
}

@Composable
internal fun ThreadRowCard(
    thread: ThreadSummary,
    onClick: () -> Unit,
    onTogglePin: () -> Unit,
    onSetArchived: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember(thread.id) { mutableStateOf(false) }
    val titleWeight = if (thread.unreadCount > 0 || thread.needsAttention) {
        FontWeight.SemiBold
    } else {
        FontWeight.Medium
    }

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(start = 16.dp, top = 12.dp, bottom = 12.dp, end = 6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (thread.needsAttention || thread.isRunning) {
                    val dotColor = if (thread.needsAttention) colors.attention else colors.foreground
                    val dotLabel = if (thread.needsAttention) "Needs your attention" else "Running"
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(dotColor)
                            .semantics { contentDescription = dotLabel },
                    )
                }
                if (thread.isPinned) {
                    Icon(
                        imageVector = Icons.Outlined.PushPin,
                        contentDescription = "Pinned",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                }
                Text(
                    text = thread.title,
                    style = MaterialTheme.typography.titleMedium.copy(fontWeight = titleWeight),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(
                    text = thread.updatedRelativeLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
                Box {
                    IconButton(
                        onClick = { menuExpanded = true },
                        modifier = Modifier.size(GoatTokens.MinTouchTarget),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.MoreVert,
                            contentDescription = "Thread actions",
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    DropdownMenu(
                        expanded = menuExpanded,
                        onDismissRequest = { menuExpanded = false },
                        containerColor = colors.card,
                    ) {
                        if (!thread.isArchived) {
                            DropdownMenuItem(
                                text = { Text(if (thread.isPinned) "Unpin thread" else "Pin thread") },
                                leadingIcon = {
                                    Icon(
                                        imageVector = Icons.Outlined.PushPin,
                                        contentDescription = null,
                                        modifier = Modifier.size(18.dp),
                                    )
                                },
                                onClick = {
                                    menuExpanded = false
                                    onTogglePin()
                                },
                            )
                        }
                        DropdownMenuItem(
                            text = { Text(if (thread.isArchived) "Unarchive thread" else "Archive thread") },
                            leadingIcon = {
                                Icon(
                                    imageVector = if (thread.isArchived) {
                                        Icons.Outlined.Unarchive
                                    } else {
                                        Icons.Outlined.Archive
                                    },
                                    contentDescription = null,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            onClick = {
                                menuExpanded = false
                                onSetArchived(!thread.isArchived)
                            },
                        )
                    }
                }
            }

            if (thread.lastMessagePreview.isNotBlank()) {
                Text(
                    text = thread.lastMessagePreview,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(end = 10.dp),
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(end = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "${thread.projectName} · ${thread.environmentName}",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )

                val prState = thread.pullRequestState
                val prNumber = thread.pullRequestNumber
                if (prState != null && prNumber != null) {
                    PullRequestStateBadge(state = prState, number = prNumber)
                }

                if (thread.unreadCount > 0) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = colors.groupedCard,
                        modifier = Modifier.semantics {
                            contentDescription = "${thread.unreadCount} unread"
                        },
                    ) {
                        Text(
                            text = thread.unreadCount.toString(),
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foreground,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun LoadMoreThreadsButton(
    isLoading: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = !isLoading,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.secondarySurface,
            contentColor = colors.onSecondarySurface,
        ),
        elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
        modifier = Modifier
            .fillMaxWidth()
            .height(GoatTokens.MinTouchTarget),
    ) {
        Text(
            text = if (isLoading) "Loading more threads..." else "Load older threads",
            color = colors.onSecondarySurface,
        )
    }
}

/**
 * Monochrome PR reference pill on default thread list rows (`PHIL-03` Tactile Monochrome:
 * chromatic PR badges stay on dedicated Pull Requests surfaces, not resting thread list rows).
 */
@Composable
private fun PullRequestStateBadge(
    state: PullRequestBadgeState,
    number: Int,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = colors.groupedCard,
        modifier = Modifier.semantics {
            contentDescription = "Pull request #$number, ${state.name.lowercase()}"
        },
    ) {
        Text(
            text = "#$number",
            style = GoatTokens.TabularNumericStyle,
            color = colors.foregroundMuted,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}
