package si.goat.mobile.ui.workspace

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.runtime.Composable
import si.goat.mobile.ui.features.threads.ThreadGroupingMode

internal enum class WorkspaceHeaderActionKind {
    TOGGLE_THREAD_GROUPING,
    MARK_ALL_INBOX_READ,
    NONE,
}

/**
 * Pure per-tab trailing header action mapping (Audit-N1 P0-4).
 *
 * The leading account avatar already opens Account & Connections (Pairing/Hosts), so no tab ever
 * duplicates a Pairing or Settings trigger in the trailing slot.
 */
internal fun resolveWorkspaceHeaderActionKind(
    selectedTab: WorkspaceTab,
    hasUnreadInboxDone: Boolean,
): WorkspaceHeaderActionKind = when (selectedTab) {
    WorkspaceTab.BOTS -> WorkspaceHeaderActionKind.NONE
    WorkspaceTab.THREADS -> WorkspaceHeaderActionKind.TOGGLE_THREAD_GROUPING
    WorkspaceTab.INBOX -> if (hasUnreadInboxDone) {
        WorkspaceHeaderActionKind.MARK_ALL_INBOX_READ
    } else {
        WorkspaceHeaderActionKind.NONE
    }
    WorkspaceTab.LIBRARY -> WorkspaceHeaderActionKind.NONE
}

internal fun buildHeaderTrailingAction(
    selectedTab: WorkspaceTab,
    threadsGroupingMode: ThreadGroupingMode,
    hasUnreadInboxDone: Boolean,
    onToggleThreadsGrouping: () -> Unit,
    onMarkAllInboxRead: () -> Unit,
): (@Composable () -> Unit)? = when (resolveWorkspaceHeaderActionKind(selectedTab, hasUnreadInboxDone)) {
    WorkspaceHeaderActionKind.TOGGLE_THREAD_GROUPING -> {
        {
            val showingProjects = threadsGroupingMode == ThreadGroupingMode.BY_PROJECT
            WorkspaceHeaderIconButton(
                imageVector = if (showingProjects) {
                    Icons.AutoMirrored.Outlined.FormatListBulleted
                } else {
                    Icons.Outlined.Folder
                },
                contentDescription = if (showingProjects) "Switch to flat list" else "Group by project",
                onClick = onToggleThreadsGrouping,
            )
        }
    }
    WorkspaceHeaderActionKind.MARK_ALL_INBOX_READ -> {
        {
            WorkspaceHeaderIconButton(
                imageVector = Icons.Outlined.DoneAll,
                contentDescription = "Mark all read",
                onClick = onMarkAllInboxRead,
            )
        }
    }
    WorkspaceHeaderActionKind.NONE -> null
}
