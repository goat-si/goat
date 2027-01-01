package si.goat.mobile.features.threads.detail

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.adaptive.threadChipReference

/** Icon tokens for Android thread header direct actions (RN `ThreadHeader.tsx:136-185`). */
enum class ThreadHeaderIcon {
    RETURN_TO_CHAT,
    FINISH_SIDE_CHAT,
    FILES,
    TERMINAL,
    GIT,
    MERGE_BACK,
}

/** One direct icon action in the thread header bar. */
data class ThreadHeaderAction(
    val id: String,
    val accessibilityLabel: String,
    val icon: ThreadHeaderIcon,
    val onClick: () -> Unit,
    val selected: Boolean = false,
    val disabled: Boolean = false,
    val loading: Boolean = false,
    val subtitle: String? = null,
    val destructive: Boolean = false,
    val overflowOnly: Boolean = false,
)

/** One row in the "Thread actions" menu (or merged Android overflow menu). */
data class ThreadActionsMenuItem(
    val id: String,
    val title: String,
    val onClick: () -> Unit,
    val subtitle: String? = null,
    val selected: Boolean = false,
    val disabled: Boolean = false,
    val destructive: Boolean = false,
    /** The icon of a direct action that moved into the menu. */
    val icon: ThreadHeaderIcon? = null,
)

/** Width budget inputs ported from RN `components/ui/headerMenu.android.ts:15-28`. */
data class AndroidHeaderActionBudget(
    val widthDp: Float,
    val hasLeading: Boolean = false,
    val leadingSlotCount: Int? = null,
    val trailingSlotCount: Int = 0,
    val fontScale: Float = 1f,
    val slotWidthDp: Int = 48,
    val hasOverflowMenu: Boolean = true,
)

/** Result of splitting header actions into inline buttons and overflow menu items. */
data class AndroidHeaderActionSplit(
    val visibleActions: List<ThreadHeaderAction>,
    val overflowActions: List<ThreadHeaderAction>,
)

/** Result of merging collapsed direct actions ahead of the Thread actions menu items. */
data class MergedAndroidOverflowMenu(
    val title: String?,
    val accessibilityLabel: String,
    val items: List<ThreadActionsMenuItem>,
)

const val ANDROID_HEADER_MIN_TITLE_WIDTH_DP: Float = 92f
const val THREAD_ACTIONS_MENU_TITLE: String = "Thread actions"
const val MORE_ACTIONS_LABEL: String = "More actions"
internal const val OPEN_BROWSER_ITEM_ID: String = "open-browser"

/** Header title per RN `ThreadRouteScreen.tsx:1229` and `useSideChatHeader.ts:100`. */
fun threadHeaderTitle(threadTitle: String, chrome: ThreadChromeSnapshot?): String = when {
    chrome?.sideChat is ThreadSideChatRole.SideChat -> "Side chat"
    chrome?.isDraft == true && threadTitle.isBlank() -> "New thread"
    else -> threadTitle
}

/**
 * Header subtitle precedence per RN `ThreadRouteScreen.tsx:616-623, 1231`:
 * [status] of the connection -> remote management reason -> side chat subtitle -> "{project} · {machine or env}".
 */
fun threadHeaderSubtitle(
    chrome: ThreadChromeSnapshot?,
    fallbackEnvironmentName: String? = null,
    status: String? = null,
): String? {
    if (!status.isNullOrBlank()) return status
    if (chrome == null) {
        return fallbackEnvironmentName?.takeIf { it.isNotBlank() }
    }
    chrome.remoteManagementReason?.takeIf { it.isNotBlank() }?.let { return it }
    (chrome.sideChat as? ThreadSideChatRole.SideChat)?.subtitle
        ?.takeIf { it.isNotBlank() }
        ?.let { return it }
    val machineOrEnv = chrome.machineLabel ?: fallbackEnvironmentName?.takeIf { it.isNotBlank() }
    val parts = listOfNotNull(
        chrome.projectTitle?.takeIf { it.isNotBlank() },
        machineOrEnv,
    )
    return parts.joinToString(" · ").takeIf { it.isNotEmpty() }
}

/** Terminal button label per RN `ThreadGitControls.logic.ts:44-48`. */
fun terminalButtonLabel(liveCount: Int): String =
    if (liveCount > 0) "Open terminal ($liveCount running)" else "Open terminal"

/** Terminal button active state per RN `ThreadGitControls.logic.ts:40-42`. */
fun terminalButtonActive(liveCount: Int): Boolean = liveCount > 0

/** Board menu subtitle per RN `lib/threadBoardEntry.ts:54-64`. */
fun boardMenuSubtitle(entry: ThreadBoardEntrySummary): String? {
    val parts = buildList {
        if (entry.needsYou > 0) {
            add(if (entry.needsYou == 1) "1 needs you" else "${entry.needsYou} need you")
        }
        if (entry.active > 0) {
            add("${entry.active} active")
        }
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

/** Direct icon actions in RN order (`features/threads/ThreadHeader.tsx:136-185`). */
fun threadHeaderActions(
    chrome: ThreadChromeSnapshot?,
    destinations: ThreadChromeDestinations,
    filesInspectorOpen: Boolean = false,
): List<ThreadHeaderAction> = buildList {
    destinations.returnToThread?.let { onReturn ->
        add(
            ThreadHeaderAction(
                id = "return-to-chat",
                accessibilityLabel = "Return to chat",
                icon = ThreadHeaderIcon.RETURN_TO_CHAT,
                onClick = onReturn,
            ),
        )
    }
    if (chrome == null) return@buildList
    val sideRole = chrome.sideChat as? ThreadSideChatRole.SideChat
    if (sideRole != null) {
        if (sideRole.canArchive && destinations.archiveSideChat != null) {
            add(
                ThreadHeaderAction(
                    id = "side-chat-finish",
                    accessibilityLabel = "Finish side chat",
                    icon = ThreadHeaderIcon.FINISH_SIDE_CHAT,
                    onClick = destinations.archiveSideChat,
                ),
            )
        }
        return@buildList
    }
    if (chrome.hasThreadCwd) {
        val filesClick = if (filesInspectorOpen) destinations.closeFiles else destinations.openFiles
        if (filesClick != null) {
            add(
                ThreadHeaderAction(
                    id = "files",
                    accessibilityLabel = if (filesInspectorOpen) "Close files" else "Open files",
                    icon = ThreadHeaderIcon.FILES,
                    selected = filesInspectorOpen,
                    onClick = filesClick,
                ),
            )
        }
    }
    if (chrome.hasWorkspaceRoot && chrome.canOpenTerminal && destinations.openTerminal != null) {
        add(
            ThreadHeaderAction(
                id = "terminal",
                accessibilityLabel = terminalButtonLabel(chrome.liveTerminalCount),
                icon = ThreadHeaderIcon.TERMINAL,
                selected = terminalButtonActive(chrome.liveTerminalCount),
                onClick = { destinations.openTerminal.invoke(null) },
            ),
        )
    }
    if (chrome.localWorkspaceAvailable && destinations.openGitOverview != null) {
        add(
            ThreadHeaderAction(
                id = "git",
                accessibilityLabel = "Open git controls",
                icon = ThreadHeaderIcon.GIT,
                onClick = destinations.openGitOverview,
            ),
        )
    }
    if (chrome.localWorkspaceAvailable && !chrome.mergeTarget.isNullOrBlank() && destinations.mergeBack != null) {
        add(
            ThreadHeaderAction(
                id = "merge-back",
                accessibilityLabel = "Merge back to source",
                icon = ThreadHeaderIcon.MERGE_BACK,
                onClick = destinations.mergeBack,
            ),
        )
    }
}

/** Thread actions menu items in RN order (`features/threads/ThreadHeader.tsx:55-103`). */
fun threadActionsMenuItems(
    chrome: ThreadChromeSnapshot?,
    destinations: ThreadChromeDestinations,
): List<ThreadActionsMenuItem> = buildList {
    val isDraft = chrome?.isDraft == true
    if (!isDraft && chrome?.board != null && destinations.openBoard != null) {
        add(
            ThreadActionsMenuItem(
                id = "board",
                title = "Board",
                subtitle = boardMenuSubtitle(chrome.board),
                onClick = destinations.openBoard,
            ),
        )
    }
    if (!isDraft) {
        destinations.copyThread?.let { copy ->
            add(ThreadActionsMenuItem(id = "copy-thread", title = "Copy thread", onClick = copy))
        }
        destinations.openFind?.let { find ->
            add(ThreadActionsMenuItem(id = "find-in-thread", title = "Find in thread", onClick = find))
        }
        destinations.openHistorySearch?.let { searchHistory ->
            add(
                ThreadActionsMenuItem(
                    id = "search-history",
                    title = "Search history",
                    onClick = { searchHistory("") },
                ),
            )
        }
    }
    if (chrome == null) return@buildList
    if (!isDraft && chrome.isComputerOnline) {
        destinations.openBrowser?.let { open ->
            add(ThreadActionsMenuItem(id = OPEN_BROWSER_ITEM_ID, title = "Open browser", onClick = open))
        }
    }
    if (chrome.hasOneTapTerminal && chrome.canOperateTerminal && destinations.runProjectScript != null) {
        for (script in chrome.projectScripts) {
            add(
                ThreadActionsMenuItem(
                    id = "project-script:${script.id}",
                    title = "Run ${script.label}",
                    onClick = { destinations.runProjectScript.invoke(script.id) },
                ),
            )
        }
    }
    when (val side = chrome.sideChat) {
        is ThreadSideChatRole.MainThread -> {
            if (side.canOpen && destinations.openSideChat != null) {
                add(
                    ThreadActionsMenuItem(
                        id = "side-chat-open",
                        title = "Open side chat",
                        onClick = destinations.openSideChat,
                    ),
                )
                destinations.newSideChat?.let { add(ThreadActionsMenuItem(id = "side-chat-new", title = "New side chat", onClick = it)) }
            }
        }
        is ThreadSideChatRole.SideChat -> {
            if (side.hasParent && destinations.backToMainThread != null) {
                add(
                    ThreadActionsMenuItem(
                        id = "side-chat-back",
                        title = "Back to main thread",
                        onClick = destinations.backToMainThread,
                    ),
                )
            }
            if (side.canArchive && destinations.archiveSideChat != null) {
                add(
                    ThreadActionsMenuItem(
                        id = "side-chat-archive",
                        title = "Archive side chat",
                        onClick = destinations.archiveSideChat,
                    ),
                )
            }
            if (side.canArchive && destinations.deleteSideChat != null) {
                add(
                    ThreadActionsMenuItem(
                        id = "side-chat-delete",
                        title = "Delete side chat",
                        destructive = true,
                        onClick = destinations.deleteSideChat,
                    ),
                )
            }
        }
    }
    if (!isDraft && chrome.remoteManagementReason.isNullOrBlank()) {
        if (chrome.canReadComputerUseHistory && destinations.openComputerUseHistory != null) {
            add(
                ThreadActionsMenuItem(
                    id = "input-history",
                    title = "Computer use history",
                    onClick = destinations.openComputerUseHistory,
                ),
            )
        }
        if (chrome.followAvailable) {
            destinations.followThread?.let { follow ->
                add(
                    ThreadActionsMenuItem(
                        id = "bot-follow",
                        title = ThreadBotFollowCopy.followTitle(),
                        onClick = follow,
                    ),
                )
            }
            destinations.stopFollowing?.let { stop ->
                add(
                    ThreadActionsMenuItem(
                        id = "bot-stop-following",
                        title = ThreadBotFollowCopy.stopTitle(),
                        onClick = stop,
                    ),
                )
            }
        }
        destinations.restoreWorkspace?.let { restore ->
            add(
                ThreadActionsMenuItem(
                    id = "restore-workspace",
                    title = "Restore workspace",
                    onClick = restore,
                ),
            )
        }
        destinations.pauseGoal?.let { pause ->
            add(
                ThreadActionsMenuItem(
                    id = "goal-pause",
                    title = "Pause goal",
                    onClick = pause,
                ),
            )
        }
        destinations.resumeGoal?.let { resume ->
            add(
                ThreadActionsMenuItem(
                    id = "goal-resume",
                    title = "Resume goal",
                    onClick = resume,
                ),
            )
        }
        destinations.clearGoal?.let { clear ->
            add(
                ThreadActionsMenuItem(
                    id = "goal-clear",
                    title = "Clear goal",
                    onClick = clear,
                    destructive = true,
                ),
            )
        }
        destinations.resumeQueue?.let { resume ->
            add(
                ThreadActionsMenuItem(
                    id = "resume-queue",
                    title = "Resume queue",
                    onClick = resume,
                ),
            )
        }
    }
}

/** Direct inline action cap per RN `components/ui/headerMenu.android.ts:83-101`. */
fun resolveAndroidHeaderDirectActionLimit(budget: AndroidHeaderActionBudget): Int {
    val fontScale = budget.fontScale.coerceIn(1f, 1.4f)
    val slotWidth = max(48, budget.slotWidthDp.toFloat().roundToInt())
    val leadingSlots = budget.leadingSlotCount ?: if (budget.hasLeading) 1 else 0
    val chromeWidth = (leadingSlots + budget.trailingSlotCount) * slotWidth
    val effectiveWidth = budget.widthDp / fontScale - chromeWidth
    val tierCap = when {
        budget.widthDp >= 560f && effectiveWidth >= 420f -> 3
        budget.widthDp >= 420f && effectiveWidth >= 280f -> 2
        else -> 1
    }
    val overflowReserve = if (!budget.hasOverflowMenu) slotWidth else 0
    val minTitleWidth = ANDROID_HEADER_MIN_TITLE_WIDTH_DP * fontScale
    val availableForDirect = budget.widthDp - chromeWidth - overflowReserve - minTitleWidth
    val physicalCap = max(0, floor(availableForDirect / slotWidth).toInt())
    return min(tierCap, physicalCap)
}

/** Splits header actions into inline buttons and overflow items (`headerMenu.android.ts:103-152`). */
fun splitAndroidHeaderActions(
    actions: List<ThreadHeaderAction>,
    budget: AndroidHeaderActionBudget,
): AndroidHeaderActionSplit {
    val inline = actions.filterNot { it.overflowOnly }
    val hasOverflowOnly = inline.size < actions.size
    val fontScale = budget.fontScale.coerceIn(1f, 1.4f)
    val slotWidth = max(48, budget.slotWidthDp.toFloat().roundToInt())
    val leadingSlots = budget.leadingSlotCount ?: if (budget.hasLeading) 1 else 0
    val chromeWidth = (leadingSlots + budget.trailingSlotCount) * slotWidth
    val effectiveWidth = budget.widthDp / fontScale - chromeWidth
    val minTitleWidth = ANDROID_HEADER_MIN_TITLE_WIDTH_DP * fontScale
    val createsNewOverflowSlot = !budget.hasOverflowMenu

    val directCount = when {
        inline.isEmpty() -> 0
        inline.size == 1 && !hasOverflowOnly && createsNewOverflowSlot -> 1
        else -> {
            val tierCap = if (actions.size <= 2) {
                if (effectiveWidth < 180f) 1 else inline.size
            } else {
                resolveAndroidHeaderDirectActionLimit(budget)
            }
            val maxCandidate = min(inline.size, tierCap)
            var chosen = 0
            for (candidate in maxCandidate downTo 1) {
                val needsNewOverflow =
                    createsNewOverflowSlot && (candidate < inline.size || hasOverflowOnly)
                val actionSlots = candidate + if (needsNewOverflow) 1 else 0
                if (budget.widthDp - chromeWidth - actionSlots * slotWidth >= minTitleWidth) {
                    chosen = candidate
                    break
                }
            }
            chosen
        }
    }
    val visible = inline.take(directCount)
    val visibleIds = visible.mapTo(HashSet()) { it.id }
    val overflow = actions.filterNot { it.id in visibleIds }
    return AndroidHeaderActionSplit(visibleActions = visible, overflowActions = overflow)
}

/**
 * Merges collapsed header actions ahead of the Thread actions menu items
 * (`components/ui/headerMenu.android.ts:159-254`). Returns `null` when both lists are empty.
 */
fun mergeAndroidHeaderOverflowMenu(
    overflowActions: List<ThreadHeaderAction>,
    menuTitle: String? = THREAD_ACTIONS_MENU_TITLE,
    menuItems: List<ThreadActionsMenuItem> = emptyList(),
    moreLabel: String = MORE_ACTIONS_LABEL,
): MergedAndroidOverflowMenu? {
    if (overflowActions.isEmpty() && menuItems.isEmpty()) return null
    val overflowRows = overflowActions.mapIndexed { index, action ->
        ThreadActionsMenuItem(
            id = "o:$index",
            title = action.accessibilityLabel,
            subtitle = action.subtitle,
            selected = action.selected,
            disabled = action.disabled || action.loading,
            destructive = action.destructive,
            icon = action.icon,
            onClick = action.onClick,
        )
    }
    val menuRows = menuItems
    val hasCallerMenu = menuItems.isNotEmpty()
    return MergedAndroidOverflowMenu(
        title = if (hasCallerMenu) menuTitle else null,
        accessibilityLabel = if (hasCallerMenu) menuTitle ?: moreLabel else moreLabel,
        items = overflowRows + menuRows,
    )
}

/** Canonical composer-context chip text copied by "Copy thread" (`lib/copyThreadReference.ts:8-17`). */
fun threadChipCopyText(ref: GoatThreadRef, title: String): String = threadChipReference(ref, title)

private fun ThreadHeaderIcon.rnPillSortOrder(): Int = when (this) {
    ThreadHeaderIcon.RETURN_TO_CHAT -> 0
    ThreadHeaderIcon.FINISH_SIDE_CHAT -> 1
    ThreadHeaderIcon.TERMINAL -> 2
    ThreadHeaderIcon.FILES -> 3
    ThreadHeaderIcon.GIT -> 4
    ThreadHeaderIcon.MERGE_BACK -> 5
}

/**
 * Orders direct thread header actions for the unified trailing pill matching RN order:
 * `[actions (...), terminal, folder, branch]` (with optional return-to-chat / merge-back).
 */
fun orderThreadHeaderPillActions(actions: List<ThreadHeaderAction>): List<ThreadHeaderAction> =
    actions.sortedBy { it.icon.rnPillSortOrder() }

/** A header shows at most two trailing controls, the `...` menu included (MOB-CRAFT-07). */
private const val HEADER_MAX_TRAILING = 2

/** Splits the actions of the trailing pill. What does not fit the budget or the width goes into the `...` menu. */
fun splitThreadHeaderPillActions(
    actions: List<ThreadHeaderAction>,
    widthDp: Float,
    hasLeading: Boolean,
    hasMenu: Boolean,
    fontScale: Float = 1f,
    pillSlotWidthDp: Int = 40,
): AndroidHeaderActionSplit {
    val ordered = orderThreadHeaderPillActions(actions)
    val inline = ordered.filterNot { it.overflowOnly }
    val hasOverflowOnly = inline.size < ordered.size
    val clampedScale = fontScale.coerceIn(1f, 1.4f)
    val leadingWidth = if (hasLeading) 48f else 0f
    val rowChromePadding = 28f
    val pillHorizontalChrome = 8f
    val minTitleWidth = ANDROID_HEADER_MIN_TITLE_WIDTH_DP * clampedScale
    val labeledFinishExtraDp = if (
        inline.any { it.icon == ThreadHeaderIcon.FINISH_SIDE_CHAT } &&
        ThreadSideChatHeaderBudget.showsLabeledFinish(widthDp, fontScale)
    ) {
        44f
    } else {
        0f
    }
    val availableForPill = max(0f, widthDp - leadingWidth - rowChromePadding - minTitleWidth - pillHorizontalChrome - labeledFinishExtraDp)
    val maxSlots = floor(availableForPill / pillSlotWidthDp).toInt().coerceIn(0, HEADER_MAX_TRAILING)

    val directCount = when {
        inline.isEmpty() -> 0
        !hasMenu && !hasOverflowOnly && inline.size <= maxSlots -> inline.size
        else -> {
            val menuSlots = if (hasMenu || hasOverflowOnly || inline.size > maxSlots) 1 else 0
            min(inline.size, max(0, maxSlots - menuSlots))
        }
    }
    val visible = inline.take(directCount)
    val visibleIds = visible.mapTo(HashSet()) { it.id }
    val overflow = ordered.filterNot { it.id in visibleIds }
    return AndroidHeaderActionSplit(visibleActions = visible, overflowActions = overflow)
}
