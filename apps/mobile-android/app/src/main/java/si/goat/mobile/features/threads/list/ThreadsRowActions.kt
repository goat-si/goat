package si.goat.mobile.features.threads.list

import si.goat.mobile.R
import si.goat.mobile.features.threads.ThreadListActionCall

/**
 * Pure port of RN row swipe and long-press menu resolution
 * (`features/threads/threadListV2.ts:130-154`, `thread-list-v2-items.tsx:643-968,1371-1488`,
 * `thread-list-v2-menu-actions.ts:3-46`, `threadForkChoices.ts:82-99`).
 */
internal object ThreadRowActionResolver {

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

    /**
     * A full left swipe commits in one fling, with no second look. One that cannot be taken back (Stop on a running thread)
     * asks first; Settle, Archive, Read and Wake stay one fling because the list offers Undo or they lose nothing.
     */
    fun fullSwipeNeedsConfirmation(action: ThreadRowSwipeAction): Boolean =
        action.destructive || action.action == ThreadRowAction.Stop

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
                ThreadRowSwipeAction(ThreadRowAction.Archive, "Archive", ThreadRowActionIcon.ARCHIVE, false, "Archive $title")
            } else null
            ctx.canUnsettle -> if (ThreadListActionCall.UNSETTLE in ctx.availableCalls) {
                ThreadRowSwipeAction(ThreadRowAction.Unsettle, "Un-settle", ThreadRowActionIcon.UNSETTLE, false, "Un-settle $title")
            } else null
            else -> if (ThreadListActionCall.SETTLE in ctx.availableCalls) {
                ThreadRowSwipeAction(ThreadRowAction.Settle, "Settle", ThreadRowActionIcon.CHECK, false, "Settle $title")
            } else null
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
        val copyThread = ThreadRowMenuEntry("copy-thread", "Copy thread", ThreadRowAction.CopyThread, ThreadRowActionIcon.COPY)
        val copyId = ThreadRowMenuEntry("copy-thread-id", "Copy thread ID", ThreadRowAction.CopyThreadId, ThreadRowActionIcon.COPY)
        if (ctx.isRemote) {
            return buildList {
                add(copyThread)
                addAll(buildRemoteMenuEntries(ctx))
                addAll(buildForkEntries(ctx))
                addAll(buildGroupEntries(ctx))
                add(copyId)
                addAll(buildArchiveEntry(ctx))
                addAll(buildDeleteEntry(ctx))
            }
        }

        val prefix = buildList {
            add(copyThread)
            if (ctx.canStopChild) add(stopEntry())
            val branch = ctx.metadata?.branchName?.takeIf { it.isNotBlank() }
            if (branch != null && ctx.canStartThreadOnBranch) {
                add(ThreadRowMenuEntry("new-thread-on-branch", "New thread on branch", ThreadRowAction.NewThreadOnBranch(branch), ThreadRowActionIcon.BRANCH))
            }
            addAll(buildForkEntries(ctx))
            add(copyId)
        }

        val archive = buildArchiveEntry(ctx)
        val delete = buildDeleteEntry(ctx)
        val titles = buildTitleEntries(ctx) + buildParentEntries(ctx) + buildGroupEntries(ctx)
        val autoSettle = buildAutoSettleEntries(ctx)

        return when {
            ctx.entry.isSnoozed -> {
                val wake = if (ThreadListActionCall.UNSNOOZE in ctx.availableCalls) {
                    listOf(ThreadRowMenuEntry("unsnooze", "Wake thread", ThreadRowAction.Unsnooze, ThreadRowActionIcon.CLOCK))
                } else emptyList()
                prefix + wake + titles + autoSettle + archive + delete
            }
            !ctx.settlementSupported -> {
                prefix + archive + buildArrangementEntries(ctx, includeMoves = true) + titles + delete
            }
            ctx.canUnsettle -> {
                val unsettle = if (ThreadListActionCall.UNSETTLE in ctx.availableCalls) {
                    listOf(ThreadRowMenuEntry("unsettle", "Un-settle", ThreadRowAction.Unsettle, ThreadRowActionIcon.UNSETTLE))
                } else emptyList()
                prefix + unsettle + buildArrangementEntries(ctx, includeMoves = false) + titles + autoSettle + archive + delete
            }
            else -> {
                val settle = if (ThreadListActionCall.SETTLE in ctx.availableCalls) {
                    listOf(ThreadRowMenuEntry("settle", "Settle", ThreadRowAction.Settle, ThreadRowActionIcon.CHECK))
                } else emptyList()
                val snooze = if (ctx.snoozable) {
                    listOf(ThreadRowMenuEntry("snooze", "Snooze", null, ThreadRowActionIcon.CLOCK, children = buildSnoozeEntries(ctx)))
                } else emptyList()
                prefix + settle + snooze + buildArrangementEntries(ctx, includeMoves = true) + titles + autoSettle + archive + delete
            }
        }
    }

    private fun stopEntry() = ThreadRowMenuEntry("stop", "Stop", ThreadRowAction.Stop, ThreadRowActionIcon.STOP, destructive = true)

    private fun buildArchiveEntry(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> =
        if (ctx.canDeleteAndArchive && ThreadListActionCall.ARCHIVE in ctx.availableCalls) {
            listOf(ThreadRowMenuEntry("archive", "Archive", ThreadRowAction.Archive, ThreadRowActionIcon.ARCHIVE))
        } else {
            emptyList()
        }

    private fun buildDeleteEntry(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> =
        if (ctx.canDeleteAndArchive && ThreadListActionCall.DELETE in ctx.availableCalls) {
            listOf(ThreadRowMenuEntry("delete", "Delete", ThreadRowAction.Delete, ThreadRowActionIcon.DELETE, destructive = true))
        } else {
            emptyList()
        }

    private fun buildSnoozeEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> =
        ctx.snoozePresets.map { preset ->
            ThreadRowMenuEntry(
                id = "snooze:${preset.id}",
                title = preset.label,
                action = ThreadRowAction.Snooze(preset.snoozedUntilEpochMs, preset.whenLabel),
                subtitle = preset.whenLabel,
            )
        } + ThreadRowMenuEntry("snooze:custom", "Custom…", ThreadRowAction.CustomSnooze)

    private fun buildForkEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> {
        val meta = ctx.metadata ?: return emptyList()
        if (ThreadListActionCall.FORK !in ctx.availableCalls || ctx.isRemote && !(ctx.canOperate && ctx.remoteSideChatFork)) return emptyList()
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
                    ThreadRowMenuEntry("fork:current", inPlaceLabel, ThreadRowAction.ForkCurrent),
                    ThreadRowMenuEntry("fork:worktree", "Fork thread in new worktree", ThreadRowAction.ForkNewWorktree),
                ),
            ),
        )
    }

    private fun buildArrangementEntries(ctx: ThreadRowActionContext, includeMoves: Boolean): List<ThreadRowMenuEntry> =
        buildList {
            val meta = ctx.metadata
            val reorderSupported = if (ctx.entry.isPinned || ctx.entry.thread.isPinned) {
                meta?.pinReorderSupported ?: true
            } else {
                !ctx.workingShelfEnabled && (meta?.activeReorderSupported ?: true)
            }
            if (includeMoves && reorderSupported && ThreadListActionCall.MOVE in ctx.availableCalls) {
                add(ThreadRowMenuEntry("move-up", "Move up", ThreadRowAction.MoveUp, ThreadRowActionIcon.MOVE_UP, disabled = !ctx.canMoveUp))
                add(ThreadRowMenuEntry("move-down", "Move down", ThreadRowAction.MoveDown, ThreadRowActionIcon.MOVE_DOWN, disabled = !ctx.canMoveDown))
            }
            if ((meta?.pinningSupported ?: true) && ThreadListActionCall.PIN in ctx.availableCalls) {
                add(
                    if (ctx.entry.thread.isPinned) {
                        ThreadRowMenuEntry("unpin", "Unpin", ThreadRowAction.Unpin, ThreadRowActionIcon.UNPIN)
                    } else {
                        ThreadRowMenuEntry("pin", "Pin", ThreadRowAction.Pin, ThreadRowActionIcon.PIN)
                    },
                )
            }
            if (ctx.canArrange && ctx.entry.thread.isPinned) {
                add(
                    ThreadRowMenuEntry(
                        "arrange-pinned", "", ThreadRowAction.ArrangePinned, ThreadRowActionIcon.ARRANGE, titleRes = R.string.b22_list_arrange_title,
                    ),
                )
            }
        }

    /** Web `threadSectionMenuItem` (`sectionMenu.ts:29-43`): the groups to move to, a new one, and the ones to leave. */
    private fun buildGroupEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        val (memberOf, others) = ctx.groups.options.partition { it.isMember }
        val targets = others.map { group ->
            ThreadRowMenuEntry(
                id = "group-add:${group.groupId}",
                title = group.title.orEmpty(),
                action = ThreadRowAction.MoveToGroup(group.environmentId, group.groupId),
                titleRes = R.string.b22_list_untitled_group.takeIf { group.title.isNullOrBlank() },
                titleIsName = true,
            )
        }
        val create = ctx.groups.creationEnvironmentId?.let {
            ThreadRowMenuEntry("group-new", "", ThreadRowAction.NewGroupWithThread(it), titleRes = R.string.b22_list_new_group_with_thread)
        }
        if (targets.isNotEmpty() || create != null) {
            add(
                ThreadRowMenuEntry(
                    "move-to-group", "", null, ThreadRowActionIcon.GROUP,
                    children = targets + listOfNotNull(create), titleRes = R.string.b22_list_move_to_group,
                ),
            )
        }
        memberOf.forEach { group ->
            add(
                ThreadRowMenuEntry(
                    id = "group-remove:${group.groupId}",
                    title = group.title.orEmpty(),
                    action = ThreadRowAction.RemoveFromGroup(group.environmentId, group.groupId),
                    icon = ThreadRowActionIcon.REMOVE_FROM_GROUP,
                    titleRes = if (group.title.isNullOrBlank()) R.string.b22_list_remove_from_untitled_group else R.string.b22_list_remove_from_group,
                ),
            )
        }
    }

    private fun buildTitleEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        val meta = ctx.metadata
        addAll(buildRenameEntries(ctx))
        if (meta?.canMarkUnread == true && ThreadListActionCall.MARK_UNREAD in ctx.availableCalls) {
            add(ThreadRowMenuEntry("mark-unread", "Mark unread", ThreadRowAction.MarkUnread, ThreadRowActionIcon.MARK_UNREAD))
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

    /** Rename and Regenerate title, which a host also forwards to another machine (web `FORWARDED_ACTIONS`, threadMenu.ts:79). */
    private fun buildRenameEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        val meta = ctx.metadata
        if (ThreadListActionCall.RENAME in ctx.availableCalls) {
            add(ThreadRowMenuEntry("rename", "Rename", ThreadRowAction.Rename, ThreadRowActionIcon.RENAME))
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
    }

    /** Web `threadMenu.ts:790-799`: move under another thread, or back to the top level when it has a parent. */
    private fun buildParentEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        if (ctx.canMoveToProject) {
            add(ThreadRowMenuEntry("move-to-project", "Move to project…", ThreadRowAction.ChooseProject, ThreadRowActionIcon.MOVE_TO_PROJECT))
        }
        if (!ctx.canSetParent) return@buildList
        add(ThreadRowMenuEntry("move-under-thread", "Move under thread…", ThreadRowAction.ChooseParent, ThreadRowActionIcon.MOVE_UNDER))
        if (hasDisplayParent(ctx.metadata)) {
            add(ThreadRowMenuEntry("unparent", "Move to top level", ThreadRowAction.SetParent(null), ThreadRowActionIcon.MOVE_TO_TOP))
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
                    ThreadRowMenuEntry("auto-settle:enabled", "Follow settings", ThreadRowAction.SetAutoSettle(true), checked = enabled),
                    ThreadRowMenuEntry("auto-settle:disabled", "Never", ThreadRowAction.SetAutoSettle(false), checked = !enabled),
                ),
            ),
        )
    }

    private fun buildRemoteMenuEntries(ctx: ThreadRowActionContext): List<ThreadRowMenuEntry> = buildList {
        if (ctx.canStopRemote) {
            add(stopEntry())
        }
        if (ctx.canMarkRemoteRead) {
            add(ThreadRowMenuEntry("mark-read", "Mark as read", ThreadRowAction.MarkRead, ThreadRowActionIcon.MARK_READ))
        }
        if (ctx.metadata?.canMarkUnread == true && ThreadListActionCall.MARK_UNREAD in ctx.availableCalls) {
            add(ThreadRowMenuEntry("mark-unread", "Mark unread", ThreadRowAction.MarkUnread, ThreadRowActionIcon.MARK_UNREAD))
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
            add(ThreadRowMenuEntry("snooze", "Snooze", null, ThreadRowActionIcon.CLOCK, children = buildSnoozeEntries(ctx)))
        }
        addAll(buildRenameEntries(ctx))
        addAll(buildParentEntries(ctx))
        addAll(buildAutoSettleEntries(ctx))
    }
}
