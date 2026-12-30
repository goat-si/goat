package si.goat.mobile.features.threads.list

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.GoatRoute

/** What every thread row on the screen shares: capabilities, marks and callbacks. */
internal class ThreadsScreenRowScope(
    val state: ThreadsUiState,
    val hostAccess: ThreadHostAccessSnapshot,
    val manualUnread: Map<String, Long>,
    /** The snooze menu of the host that owns a thread, by environment id. */
    val snoozePresetsFor: (String) -> List<ResolvedSnoozePreset>,
    val canStartThreadOnBranch: Boolean,
    /** The live host seam, or null when this client cannot move threads. */
    val hostRpc: LiveViewHostRpc?,
    val groups: ThreadsGroupsMount?,
    val canArrange: Boolean,
    val onOpenThreadByRef: (String, String) -> Unit,
    val onOpenPullRequest: (GoatRoute) -> Unit,
    val onDismissWokeById: ((String) -> Unit)?,
    val onRevealSwipeByKey: (String, Boolean) -> Unit,
    val onMenuExpandedByKey: (String, Boolean) -> Unit,
    val onRowActionForEntry: (ThreadListV2Entry.ThreadRow, ThreadRowAction) -> Unit,
) {
    /** The same rows for a place that opens a thread in its own way. */
    fun opening(onOpenThread: (String, String) -> Unit) = ThreadsScreenRowScope(
        state, hostAccess, manualUnread, snoozePresetsFor, canStartThreadOnBranch, hostRpc, groups, canArrange, onOpenThread, onOpenPullRequest,
        onDismissWokeById, onRevealSwipeByKey, onMenuExpandedByKey, onRowActionForEntry,
    )
}

/** One thread row with its swipe and long-press actions resolved against what its host allows. */
@Composable
internal fun ThreadsScreenRow(
    listEntry: ThreadListV2Entry.ThreadRow,
    scope: ThreadsScreenRowScope,
    liveTickNowMs: Long?,
) {
    val state = scope.state
    val entry = remember(listEntry, scope.manualUnread) { listEntry.withManualUnread(scope.manualUnread) }
    val listMetadata = state.metadataByThreadId[entry.thread.id]
    val metadata = remember(listMetadata, scope.hostAccess, entry.thread.environmentId) {
        listMetadata?.withHostAccess(scope.hostAccess.accessFor(entry.thread.environmentId))
    }
    val access = scope.hostAccess.accessFor(entry.thread.environmentId)
    val remoteDeleteArchive = access?.remoteDeleteArchive == true
    val remoteSideChatFork = access?.remoteSideChatFork == true
    val canMoveToProject = scope.hostRpc != null && ThreadProjectMove.isOffered(entry.thread, metadata, scope.hostAccess)
    val snoozePresets = scope.snoozePresetsFor(entry.thread.environmentId)
    val isMenuOpen = state.rowActions.openMenuRowKey == entry.key
    // Only an open menu lists the groups.
    val rowGroups = remember(isMenuOpen, scope.groups, entry.thread, metadata, scope.hostAccess) {
        if (isMenuOpen) scope.groups?.rowGroups(entry.thread, metadata, scope.hostAccess) ?: ThreadRowGroups() else ThreadRowGroups()
    }
    val actionContext = remember(
        entry,
        metadata,
        state.availableActionCalls,
        snoozePresets,
        state.workingShelfEnabled,
        scope.canStartThreadOnBranch,
        scope.hostRpc,
        scope.canArrange,
        remoteDeleteArchive,
        remoteSideChatFork,
        canMoveToProject,
        rowGroups,
    ) {
        ThreadRowActionContext(
            entry = entry,
            metadata = metadata,
            availableCalls = state.availableActionCalls,
            snoozePresets = snoozePresets,
            workingShelfEnabled = state.workingShelfEnabled,
            canMoveUp = entry.canMoveUp,
            canMoveDown = entry.canMoveDown,
            // A new thread needs the project this one works in.
            canStartThreadOnBranch = scope.canStartThreadOnBranch && !metadata?.projectId.isNullOrBlank(),
            canSetParent = scope.hostRpc != null && canHaveDisplayParent(entry.thread, metadata),
            canMoveToProject = canMoveToProject,
            canArrange = scope.canArrange,
            remoteDeleteArchive = remoteDeleteArchive,
            remoteSideChatFork = remoteSideChatFork,
            groups = rowGroups,
        )
    }
    val swipeModel = remember(actionContext) { ThreadRowActionResolver.resolveSwipe(actionContext) }
    val canOpenMenu = remember(actionContext, swipeModel) { canOpenThreadRowMenu(actionContext, swipeModel) }
    val resolveMenuEntries = remember(actionContext) { { ThreadRowActionResolver.resolveMenu(actionContext) } }
    val onOpenThisThread = remember(entry.thread.environmentId, entry.thread.id, entry.searchMessageId, scope.onOpenThreadByRef) {
        {
            entry.requestMessageJump()
            scope.onOpenThreadByRef(entry.thread.environmentId, entry.thread.id)
        }
    }
    val onDismissThisWoke = remember(entry.thread.id, scope.onDismissWokeById) {
        scope.onDismissWokeById?.let { ack -> { ack(entry.thread.id) } }
    }
    val onSwipeChange = remember(entry.key, scope.onRevealSwipeByKey) {
        { revealed: Boolean -> scope.onRevealSwipeByKey(entry.key, revealed) }
    }
    val onMenuChange = remember(entry.key, scope.onMenuExpandedByKey) {
        { open: Boolean -> scope.onMenuExpandedByKey(entry.key, open) }
    }
    val onThisRowAction = remember(entry, scope.onRowActionForEntry) {
        { action: ThreadRowAction -> scope.onRowActionForEntry(entry, action) }
    }
    ThreadListV2Row(
        entry = entry,
        onOpenThread = onOpenThisThread,
        onOpenPullRequest = scope.onOpenPullRequest,
        onDismissWoke = onDismissThisWoke,
        swipeModel = swipeModel,
        canOpenMenu = canOpenMenu,
        resolveMenuEntries = resolveMenuEntries,
        swipeRevealed = state.rowActions.revealedSwipeRowKey == entry.key,
        onSwipeRevealedChange = onSwipeChange,
        menuExpanded = isMenuOpen,
        onMenuExpandedChange = onMenuChange,
        onRowAction = onThisRowAction,
        liveTickNowMs = liveTickNowMs,
    )
}
