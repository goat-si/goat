package si.goat.mobile.ui.features.threads

import si.goat.mobile.core.ThreadListActionCall
import si.goat.mobile.core.ThreadListItemMetadata
import si.goat.mobile.core.ThreadListStatus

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

/**
 * Pure port of RN row swipe and long-press menu resolution
 * (`features/threads/threadListV2.ts:130-154`, `thread-list-v2-items.tsx:643-968,1371-1488`,
 * `thread-list-v2-menu-actions.ts:3-46`, `threadForkChoices.ts:82-99`).
 */
object ThreadRowActionResolver {

    /** RN `TRIAGE_MENU_ACTION_IDS` (`thread-list-v2-items.tsx:118`). */
    private fun isTriageAction(action: ThreadRowAction?): Boolean = when (action) {
        ThreadRowAction.Settle,
        ThreadRowAction.Unsettle,
        ThreadRowAction.Unsnooze -> true
        else -> false
    }

    fun resolveSwipe(context: ThreadRowActionContext): ThreadRowSwipeModel {
        val swipe = resolveLocalOrRemoteSwipe(context)
        if (context.isRemote || context.canOperate) return swipe
        // RN `canSwipe` (:965-967): without operate scope only a triage primary keeps the swipe.
        return if (context.triageOnly && isTriageAction(swipe.primary?.action)) swipe else ThreadRowSwipeModel()
    }

    private fun resolveLocalOrRemoteSwipe(ctx: ThreadRowActionContext): ThreadRowSwipeModel {
        val title = ctx.entry.thread.title
        if (ctx.isRemote) {
            if (ctx.canStopRemote) {
                return ThreadRowSwipeModel(
                    primary = ThreadRowSwipeAction(
                        action = ThreadRowAction.Stop,
                        label = "Stop",
                        icon = ThreadRowActionIcon.STOP,
                        destructive = true,
                        accessibilityLabel = "Stop $title",
                    ),
                )
            }
            if (ctx.canMarkRemoteRead) {
                return ThreadRowSwipeModel(
                    primary = ThreadRowSwipeAction(
                        action = ThreadRowAction.MarkRead,
                        label = "Read",
                        icon = ThreadRowActionIcon.CHECK,
                        destructive = false,
                        accessibilityLabel = "Mark $title as read",
                    ),
                )
            }
            return ThreadRowSwipeModel()
        }

        if (ctx.entry.isSnoozed) {
            val wake = if (ThreadListActionCall.UNSNOOZE in ctx.availableCalls) {
                ThreadRowSwipeAction(
                    action = ThreadRowAction.Unsnooze,
                    label = "Wake",
                    icon = ThreadRowActionIcon.CLOCK,
                    destructive = false,
                    accessibilityLabel = "Wake $title now",
                )
            } else {
                null
            }
            return ThreadRowSwipeModel(primary = wake, snoozeMenuEntries = null)
        }

        val primary = when {
            !ctx.settlementSupported -> if (ThreadListActionCall.ARCHIVE in ctx.availableCalls) {
                ThreadRowSwipeAction(
                    action = ThreadRowAction.Archive,
                    label = "Archive",
                    icon = ThreadRowActionIcon.ARCHIVE,
                    destructive = false,
                    accessibilityLabel = "Archive $title",
                )
            } else {
                null
            }
            ctx.canUnsettle -> if (ThreadListActionCall.UNSETTLE in ctx.availableCalls) {
                ThreadRowSwipeAction(
                    action = ThreadRowAction.Unsettle,
                    label = "Un-settle",
                    icon = ThreadRowActionIcon.UNSETTLE,
                    destructive = false,
                    accessibilityLabel = "Un-settle $title",
                )
            } else {
                null
            }
            else -> if (ThreadListActionCall.SETTLE in ctx.availableCalls) {
                ThreadRowSwipeAction(
                    action = ThreadRowAction.Settle,
                    label = "Settle",
                    icon = ThreadRowActionIcon.CHECK,
                    destructive = false,
                    accessibilityLabel = "Settle $title",
                )
            } else {
                null
            }
        }
        return ThreadRowSwipeModel(
            primary = primary,
            snoozeMenuEntries = if (ctx.snoozable) buildSnoozeEntries(ctx) else null,
        )
    }

    fun resolveMenu(context: ThreadRowActionContext): List<ThreadRowMenuEntry> {
        val entries = buildFullMenu(context)
        if (context.isRemote || context.canOperate) return entries
        // RN renders a local row it cannot swipe with no menu (:1432-1448), and a triage row's menu
        // keeps only settle, snooze and their undo (:1476-1479).
        if (resolveSwipe(context).isEmpty || !context.triageOnly) return emptyList()
        return entries.filter { isTriageAction(it.action) || it.id == "snooze" }
    }

    private fun buildFullMenu(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> {
        val copyThread = ThreadRowMenuEntry(
            id = "copy-thread",
            title = "Copy thread",
            action = ThreadRowAction.CopyThread,
            icon = ThreadRowActionIcon.COPY,
        )
        val copyId = ThreadRowMenuEntry(
            id = "copy-thread-id",
            title = "Copy thread ID",
            action = ThreadRowAction.CopyThreadId,
            icon = ThreadRowActionIcon.COPY,
        )
        if (ctx.isRemote) {
            return buildList {
                add(copyThread)
                addAll(buildRemoteMenuEntries(ctx))
                add(copyId)
            }
        }

        val prefix = buildList {
            add(copyThread)
            val branch = ctx.metadata?.branchName?.takeIf { it.isNotBlank() }
            if (branch != null && ctx.canStartThreadOnBranch) {
                add(
                    ThreadRowMenuEntry(
                        id = "new-thread-on-branch",
                        title = "New thread on branch",
                        action = ThreadRowAction.NewThreadOnBranch(branch),
                        icon = ThreadRowActionIcon.BRANCH,
                    ),
                )
            }
            addAll(buildForkEntries(ctx))
            add(copyId)
        }

        val archive = if (ThreadListActionCall.ARCHIVE in ctx.availableCalls) {
            listOf(
                ThreadRowMenuEntry(
                    id = "archive",
                    title = "Archive",
                    action = ThreadRowAction.Archive,
                    icon = ThreadRowActionIcon.ARCHIVE,
                ),
            )
        } else {
            emptyList()
        }
        val delete = if (ThreadListActionCall.DELETE in ctx.availableCalls) {
            listOf(
                ThreadRowMenuEntry(
                    id = "delete",
                    title = "Delete",
                    action = ThreadRowAction.Delete,
                    icon = ThreadRowActionIcon.DELETE,
                    destructive = true,
                ),
            )
        } else {
            emptyList()
        }
        val titles = buildTitleEntries(ctx)
        val autoSettle = buildAutoSettleEntries(ctx)

        return when {
            ctx.entry.isSnoozed -> {
                val wake = if (ThreadListActionCall.UNSNOOZE in ctx.availableCalls) {
                    listOf(
                        ThreadRowMenuEntry(
                            id = "unsnooze",
                            title = "Wake thread",
                            action = ThreadRowAction.Unsnooze,
                            icon = ThreadRowActionIcon.CLOCK,
                        ),
                    )
                } else {
                    emptyList()
                }
                prefix + wake + titles + autoSettle + archive + delete
            }

            !ctx.settlementSupported -> {
                prefix + archive + buildArrangementEntries(ctx, includeMoves = true) + titles + delete
            }

            ctx.canUnsettle -> {
                val unsettle = if (ThreadListActionCall.UNSETTLE in ctx.availableCalls) {
                    listOf(
                        ThreadRowMenuEntry(
                            id = "unsettle",
                            title = "Un-settle",
                            action = ThreadRowAction.Unsettle,
                            icon = ThreadRowActionIcon.UNSETTLE,
                        ),
                    )
                } else {
                    emptyList()
                }
                prefix + unsettle + buildArrangementEntries(ctx, includeMoves = false) + titles + autoSettle + archive + delete
            }

            else -> {
                val settle = if (ThreadListActionCall.SETTLE in ctx.availableCalls) {
                    listOf(
                        ThreadRowMenuEntry(
                            id = "settle",
                            title = "Settle",
                            action = ThreadRowAction.Settle,
                            icon = ThreadRowActionIcon.CHECK,
                        ),
                    )
                } else {
                    emptyList()
                }
                val snooze = if (ctx.snoozable) {
                    listOf(
                        ThreadRowMenuEntry(
                            id = "snooze",
                            title = "Snooze",
                            action = null,
                            icon = ThreadRowActionIcon.CLOCK,
                            children = buildSnoozeEntries(ctx),
                        ),
                    )
                } else {
                    emptyList()
                }
                prefix + settle + snooze + buildArrangementEntries(ctx, includeMoves = true) + titles + autoSettle + archive + delete
            }
        }
    }

    private fun buildSnoozeEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> =
        ctx.snoozePresets.map { preset ->
            ThreadRowMenuEntry(
                id = "snooze:${preset.id}",
                title = preset.label,
                action = ThreadRowAction.Snooze(preset.snoozedUntilEpochMs, preset.whenLabel),
                subtitle = preset.whenLabel,
            )
        } + ThreadRowMenuEntry(
            id = "snooze:custom",
            title = "Custom…",
            action = ThreadRowAction.CustomSnooze,
        )

    private fun buildForkEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> {
        val meta = ctx.metadata ?: return emptyList()
        if (ThreadListActionCall.FORK !in ctx.availableCalls) return emptyList()
        if (!meta.canFork && meta.forkDisabledReason == null) return emptyList()
        val inWorktree = !meta.worktreePath.isNullOrBlank()
        val inPlaceLabel = if (inWorktree) "Fork thread in same worktree" else "Fork thread"
        val inPlace = ThreadRowMenuEntry(
            id = "fork:current",
            title = inPlaceLabel,
            action = ThreadRowAction.ForkCurrent,
            icon = ThreadRowActionIcon.FORK,
            subtitle = meta.forkDisabledReason,
            disabled = !meta.canFork,
        )
        if (!meta.canForkIntoWorktree) return listOf(inPlace)
        return listOf(
            ThreadRowMenuEntry(
                id = "fork",
                title = "Fork thread",
                action = null,
                icon = ThreadRowActionIcon.FORK,
                subtitle = meta.forkDisabledReason,
                disabled = !meta.canFork,
                children = listOf(
                    ThreadRowMenuEntry(
                        id = "fork:current",
                        title = inPlaceLabel,
                        action = ThreadRowAction.ForkCurrent,
                    ),
                    ThreadRowMenuEntry(
                        id = "fork:worktree",
                        title = "Fork thread in new worktree",
                        action = ThreadRowAction.ForkNewWorktree,
                    ),
                ),
            ),
        )
    }

    private fun buildArrangementEntries(
        ctx: ThreadRowActionContext,
        includeMoves: Boolean,
    ): List<ThreadRowMenuEntry> = buildList {
        val meta = ctx.metadata
        val reorderSupported = if (ctx.entry.isPinned || ctx.entry.thread.isPinned) {
            meta?.pinReorderSupported ?: true
        } else {
            !ctx.workingShelfEnabled && (meta?.activeReorderSupported ?: true)
        }
        if (includeMoves && reorderSupported && ThreadListActionCall.MOVE in ctx.availableCalls) {
            add(
                ThreadRowMenuEntry(
                    id = "move-up",
                    title = "Move up",
                    action = ThreadRowAction.MoveUp,
                    icon = ThreadRowActionIcon.MOVE_UP,
                    disabled = !ctx.canMoveUp,
                ),
            )
            add(
                ThreadRowMenuEntry(
                    id = "move-down",
                    title = "Move down",
                    action = ThreadRowAction.MoveDown,
                    icon = ThreadRowActionIcon.MOVE_DOWN,
                    disabled = !ctx.canMoveDown,
                ),
            )
        }
        if ((meta?.pinningSupported ?: true) && ThreadListActionCall.PIN in ctx.availableCalls) {
            if (ctx.entry.thread.isPinned) {
                add(
                    ThreadRowMenuEntry(
                        id = "unpin",
                        title = "Unpin",
                        action = ThreadRowAction.Unpin,
                        icon = ThreadRowActionIcon.UNPIN,
                    ),
                )
            } else {
                add(
                    ThreadRowMenuEntry(
                        id = "pin",
                        title = "Pin",
                        action = ThreadRowAction.Pin,
                        icon = ThreadRowActionIcon.PIN,
                    ),
                )
            }
        }
    }

    private fun buildTitleEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        val meta = ctx.metadata
        if (ThreadListActionCall.RENAME in ctx.availableCalls) {
            add(
                ThreadRowMenuEntry(
                    id = "rename",
                    title = "Rename",
                    action = ThreadRowAction.Rename,
                    icon = ThreadRowActionIcon.RENAME,
                ),
            )
        }
        if (meta?.titleRegenerationSupported == true && ThreadListActionCall.REGENERATE_TITLE in ctx.availableCalls) {
            val busy = meta.isRegeneratingTitle
            add(
                ThreadRowMenuEntry(
                    id = "regenerate-title",
                    title = if (busy) "Regenerating…" else "Regenerate title",
                    action = ThreadRowAction.RegenerateTitle,
                    icon = ThreadRowActionIcon.REGENERATE,
                    disabled = busy,
                ),
            )
        }
        if (meta?.canMarkUnread == true && ThreadListActionCall.MARK_UNREAD in ctx.availableCalls) {
            add(
                ThreadRowMenuEntry(
                    id = "mark-unread",
                    title = "Mark unread",
                    action = ThreadRowAction.MarkUnread,
                    icon = ThreadRowActionIcon.MARK_UNREAD,
                ),
            )
        }
        if (meta?.canTurnIntoProject == true && ThreadListActionCall.TURN_INTO_PROJECT in ctx.availableCalls) {
            add(
                ThreadRowMenuEntry(
                    id = "turn-into-project",
                    title = "Turn into project",
                    action = ThreadRowAction.TurnIntoProject,
                    icon = ThreadRowActionIcon.TURN_INTO_PROJECT,
                    disabled = !meta.canArchive,
                ),
            )
        }
    }

    private fun buildAutoSettleEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> {
        val meta = ctx.metadata
        if ((meta?.autoSettleOptOutSupported ?: true).not() || ThreadListActionCall.AUTO_SETTLE !in ctx.availableCalls) {
            return emptyList()
        }
        val enabled = meta?.autoSettleDisabled != true
        return listOf(
            ThreadRowMenuEntry(
                id = "auto-settle",
                title = "Auto-settle behavior",
                action = null,
                icon = ThreadRowActionIcon.AUTO_SETTLE,
                children = listOf(
                    ThreadRowMenuEntry(
                        id = "auto-settle:enabled",
                        title = "Follow settings",
                        action = ThreadRowAction.SetAutoSettle(enabled = true),
                        checked = enabled,
                    ),
                    ThreadRowMenuEntry(
                        id = "auto-settle:disabled",
                        title = "Never",
                        action = ThreadRowAction.SetAutoSettle(enabled = false),
                        checked = !enabled,
                    ),
                ),
            ),
        )
    }

    private fun buildRemoteMenuEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        if (ctx.canStopRemote) {
            add(
                ThreadRowMenuEntry(
                    id = "stop",
                    title = "Stop",
                    action = ThreadRowAction.Stop,
                    icon = ThreadRowActionIcon.STOP,
                    destructive = true,
                ),
            )
        }
        if (ctx.canMarkRemoteRead) {
            add(
                ThreadRowMenuEntry(
                    id = "mark-read",
                    title = "Mark as read",
                    action = ThreadRowAction.MarkRead,
                    icon = ThreadRowActionIcon.MARK_READ,
                ),
            )
        }
        if (!ctx.canForwardRemote) return@buildList
        if (ThreadListActionCall.PIN in ctx.availableCalls) {
            add(
                if (ctx.entry.thread.isPinned) {
                    ThreadRowMenuEntry("unpin", "Unpin", ThreadRowAction.Unpin, ThreadRowActionIcon.UNPIN)
                } else {
                    ThreadRowMenuEntry("pin", "Pin", ThreadRowAction.Pin, ThreadRowActionIcon.PIN)
                },
            )
        }
        if (ctx.canUnsettle) {
            if (ThreadListActionCall.UNSETTLE in ctx.availableCalls) {
                add(ThreadRowMenuEntry("unsettle", "Un-settle", ThreadRowAction.Unsettle, ThreadRowActionIcon.UNSETTLE))
            }
        } else if (ThreadListActionCall.SETTLE in ctx.availableCalls) {
            add(ThreadRowMenuEntry("settle", "Settle", ThreadRowAction.Settle, ThreadRowActionIcon.CHECK))
        }
        if (ctx.entry.isSnoozed) {
            if (ThreadListActionCall.UNSNOOZE in ctx.availableCalls) {
                add(ThreadRowMenuEntry("unsnooze", "Wake thread", ThreadRowAction.Unsnooze, ThreadRowActionIcon.CLOCK))
            }
        } else if (ctx.snoozable) {
            add(
                ThreadRowMenuEntry(
                    id = "snooze",
                    title = "Snooze",
                    action = null,
                    icon = ThreadRowActionIcon.CLOCK,
                    children = buildSnoozeEntries(ctx),
                ),
            )
        }
        if (ThreadListActionCall.RENAME in ctx.availableCalls) {
            add(ThreadRowMenuEntry("rename", "Rename", ThreadRowAction.Rename, ThreadRowActionIcon.RENAME))
        }
        addAll(buildAutoSettleEntries(ctx))
    }
}
