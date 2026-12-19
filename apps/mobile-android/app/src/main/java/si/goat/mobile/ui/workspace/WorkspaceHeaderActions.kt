package si.goat.mobile.ui.workspace

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.runtime.Composable
import si.goat.mobile.ui.features.threads.ThreadsTabHeaderTrailing

internal fun buildHeaderTrailingAction(
    selectedTab: WorkspaceTab,
    threadsSearchOpen: Boolean,
    hasUnreadInboxDone: Boolean,
    onOpenThreadsSearch: () -> Unit,
    onCancelThreadsSearch: () -> Unit,
    onMarkAllInboxRead: () -> Unit,
): (@Composable () -> Unit)? = when (resolveWorkspaceHeaderActionKind(selectedTab, hasUnreadInboxDone)) {
    WorkspaceHeaderActionKind.SEARCH_THREADS -> {

        {
            ThreadsTabHeaderTrailing(
                isSearchOpen = threadsSearchOpen,
                onOpenSearch = onOpenThreadsSearch,
                onCancelSearch = onCancelThreadsSearch,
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

