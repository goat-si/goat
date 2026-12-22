package si.goat.mobile.features.threads.list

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

    /** Moves the thread under [parentThreadId], or to the top level when it is null. */
    data class SetParent(val parentThreadId: String?) : ThreadRowAction
}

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
    val title: String,
    val action: ThreadRowAction?,
    val icon: ThreadRowActionIcon? = null,
    val subtitle: String? = null,
    val destructive: Boolean = false,
    val disabled: Boolean = false,
    val checked: Boolean = false,
    val children: List<ThreadRowMenuEntry> = emptyList(),
)

data class ThreadRowActionContext(
    val entry: ThreadListV2Entry.ThreadRow,
    val metadata: ThreadListItemMetadata?,
    val availableCalls: Set<ThreadListActionCall>,
    val snoozePresets: List<ResolvedSnoozePreset> = emptyList(),
    val workingShelfEnabled: Boolean = true,
    val canMoveUp: Boolean = entry.canMoveUp,
    val canMoveDown: Boolean = entry.canMoveDown,
    val canStartThreadOnBranch: Boolean = false,
    val canSetParent: Boolean = false,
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
    val canMarkRemoteRead: Boolean
        get() = isRemote && canOperate && (entry.isUnread || entry.isWoke) &&
            ThreadListActionCall.MARK_READ in availableCalls
    val canForwardRemote: Boolean
        get() = isRemote && canOperate && metadata?.remoteThreadCommandsSupported == true
}
