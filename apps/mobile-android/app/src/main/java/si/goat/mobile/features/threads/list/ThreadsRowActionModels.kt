package si.goat.mobile.features.threads.list

import androidx.annotation.StringRes
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/**
 * Row action intents matching RN `thread-list-v2-items.tsx:690-965,1371-1430` and native iOS
 * `ThreadRowAction` (`apps/mobile-ios/Sources/Features/Threads/ThreadRowActions.swift:4-27`).
 */
sealed interface ThreadRowAction {
    data object Settle : ThreadRowAction
    data object Unsettle : ThreadRowAction
    data object Archive : ThreadRowAction
    data object Unsnooze : ThreadRowAction
    data class Snooze(val untilEpochMs: Long, val wakeLabel: String? = null) : ThreadRowAction
    data object CustomSnooze : ThreadRowAction
    data object Stop : ThreadRowAction
    data object MarkRead : ThreadRowAction
    data object Pin : ThreadRowAction
    data object Unpin : ThreadRowAction
    data object MoveUp : ThreadRowAction
    data object MoveDown : ThreadRowAction
    data object Rename : ThreadRowAction
    data object RegenerateTitle : ThreadRowAction
    data object MarkUnread : ThreadRowAction
    data object TurnIntoProject : ThreadRowAction
    data class SetAutoSettle(val enabled: Boolean) : ThreadRowAction
    data object Delete : ThreadRowAction
    data object CopyThread : ThreadRowAction
    data object CopyThreadId : ThreadRowAction
    data class NewThreadOnBranch(val branch: String) : ThreadRowAction
    data object ForkCurrent : ThreadRowAction
    data object ForkNewWorktree : ThreadRowAction

    /** Opens the picker for the thread to move under. */
    data object ChooseParent : ThreadRowAction
    data object ChooseProject : ThreadRowAction

    /** Moves the thread under [parentThreadId], or to the top level when it is null. */
    data class SetParent(val parentThreadId: String?) : ThreadRowAction

    /** Puts the thread in a group kept on [environmentId]. */
    data class MoveToGroup(val environmentId: String, val groupId: String) : ThreadRowAction

    /** Asks for a name and starts a group with the thread on [environmentId]. */
    data class NewGroupWithThread(val environmentId: String) : ThreadRowAction
    data class RemoveFromGroup(val environmentId: String, val groupId: String) : ThreadRowAction

    /** Opens the sheet that orders the pinned threads. */
    data object ArrangePinned : ThreadRowAction
}

/** One group in a row's menu. */
internal data class ThreadRowGroupOption(val environmentId: String, val groupId: String, val title: String?, val isMember: Boolean)

/** What a row can do with groups. Empty while no connected machine keeps groups this phone may change. */
internal data class ThreadRowGroups(
    val options: List<ThreadRowGroupOption> = emptyList(),
    /** The machine a new group with the thread would be kept on. */
    val creationEnvironmentId: String? = null,
)

/** Semantic icon roles mapped to Material Icons in UI composables. */
enum class ThreadRowActionIcon {
    CHECK,
    UNSETTLE,
    ARCHIVE,
    CLOCK,
    STOP,
    MARK_READ,
    MARK_UNREAD,
    PIN,
    UNPIN,
    MOVE_UP,
    MOVE_DOWN,
    RENAME,
    REGENERATE,
    TURN_INTO_PROJECT,
    AUTO_SETTLE,
    DELETE,
    COPY,
    BRANCH,
    FORK,
    MOVE_UNDER,
    MOVE_TO_TOP,
    MOVE_TO_PROJECT,
    GROUP,
    REMOVE_FROM_GROUP,
    ARRANGE,
}

data class ThreadRowSwipeAction(
    val action: ThreadRowAction,
    val label: String,
    val icon: ThreadRowActionIcon,
    val destructive: Boolean,
    val accessibilityLabel: String,
)

/**
 * Left-swipe actions for a thread row (`thread-list-v2-items.tsx:888-968`).
 * Right swipe does nothing; full left swipe commits [primary].
 */
data class ThreadRowSwipeModel(
    val primary: ThreadRowSwipeAction? = null,
    val snoozeMenuEntries: List<ThreadRowMenuEntry>? = null,
) {
    val isEmpty: Boolean
        get() = primary == null && snoozeMenuEntries == null
}

/** Long-press menu row; non-empty [children] renders a submenu (Snooze, Auto-settle, Fork). */
data class ThreadRowMenuEntry(
    val id: String,
    /** Shown as it is, unless [titleRes] names a translated text; it then fills that text's placeholder. */
    val title: String,
    val action: ThreadRowAction?,
    val icon: ThreadRowActionIcon? = null,
    val subtitle: String? = null,
    val destructive: Boolean = false,
    val disabled: Boolean = false,
    val checked: Boolean = false,
    val children: List<ThreadRowMenuEntry> = emptyList(),
    @param:StringRes val titleRes: Int? = null,
    /** [title] is a name a person chose, so it is never translated. */
    val titleIsName: Boolean = false,
)

internal data class ThreadRowActionContext(
    val entry: ThreadListV2Entry.ThreadRow,
    val metadata: ThreadListItemMetadata?,
    val availableCalls: Set<ThreadListActionCall>,
    val snoozePresets: List<ResolvedSnoozePreset> = emptyList(),
    val workingShelfEnabled: Boolean = true,
    val canMoveUp: Boolean = entry.canMoveUp,
    val canMoveDown: Boolean = entry.canMoveDown,
    val canStartThreadOnBranch: Boolean = false,
    val canSetParent: Boolean = false,
    /** The computer of the thread moves threads between projects for this phone. */
    val canMoveToProject: Boolean = false,
    val canArrange: Boolean = false,
    /** The paired host forwards archive and delete to the machine that owns the thread. */
    val remoteDeleteArchive: Boolean = false,
    /** The paired host forwards a fork to the machine that owns the thread. */
    val remoteSideChatFork: Boolean = false,
    val groups: ThreadRowGroups = ThreadRowGroups(),
) {
    val isRemote: Boolean get() = metadata?.isRemoteMachine == true
    val canOperate: Boolean get() = metadata?.canOperate ?: true
    val triageOnly: Boolean get() = !canOperate && metadata?.operateScopePending == true
    val settlementSupported: Boolean get() = metadata?.settlementSupported ?: true
    val snoozeSupported: Boolean get() = metadata?.snoozeSupported ?: true
    val canUnsettle: Boolean
        get() = entry.variant == ThreadListV2RowVariant.SLIM ||
            (settlementSupported && (entry.isSettled || metadata?.isSettled == true))
    val snoozable: Boolean
        get() = snoozeSupported &&
            (metadata?.canSnooze ?: true) &&
            ThreadListActionCall.SNOOZE in availableCalls
    val runtimeActive: Boolean
        get() = entry.thread.isRunning ||
            entry.status == ThreadListStatus.WORKING ||
            entry.status == ThreadListStatus.WAITING ||
            entry.status == ThreadListStatus.APPROVAL ||
            entry.status == ThreadListStatus.INPUT ||
            entry.status == ThreadListStatus.REQUEST
    val canStopRemote: Boolean
        get() = isRemote && canOperate && runtimeActive && ThreadListActionCall.STOP in availableCalls
    /**
     * A thread that another one started, with a turn of its own to stop (web `canStopTaskChild`, ThreadSidebarList.tsx:467).
     * The row shows its children's state too, so the thread's own status decides.
     */
    val canStopChild: Boolean
        get() = !isRemote && canOperate && ThreadListActionCall.STOP in availableCalls &&
            (entry.depth > 0 || hasDisplayParent(metadata)) &&
            when (metadata?.status) {
                ThreadListStatus.WORKING, ThreadListStatus.APPROVAL, ThreadListStatus.INPUT, ThreadListStatus.REQUEST -> true
                // Waiting with a turn of its own is a held one. Without, it only waits for its subagents.
                else -> entry.thread.isRunning
            }
    val canMarkRemoteRead: Boolean
        get() = isRemote && canOperate && (entry.isUnread || entry.isWoke) &&
            ThreadListActionCall.MARK_READ in availableCalls
    val canForwardRemote: Boolean
        get() = isRemote && canOperate && metadata?.remoteThreadCommandsSupported == true
    val canDeleteAndArchive: Boolean
        get() = if (isRemote) canOperate && remoteDeleteArchive else true
}
