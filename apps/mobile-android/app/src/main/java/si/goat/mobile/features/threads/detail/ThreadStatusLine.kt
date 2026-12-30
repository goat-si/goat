package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.TrackChanges
import androidx.compose.material.icons.rounded.Block
import androidx.compose.material.icons.rounded.Computer
import androidx.compose.material.icons.rounded.Public
import androidx.compose.material.icons.rounded.Smartphone
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.liveview.remotebrowser.automationStopLabel
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadSideChat
import si.goat.mobile.features.threads.ThreadSideChats
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** Above this text size the line may take a second row. */
private const val TWO_ROWS_FROM_FONT_SCALE = 1.5f

/**
 * The thread's one status pill above the queue, and the sheet with everything behind it: the goal, agents, background work,
 * computer use with its emergency stop, browser tabs, preview devices and a run that ignores Stop.
 */
@Composable
internal fun ThreadStatusLineSlot(
    operations: ThreadOperationsController,
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    state: ThreadUiState,
    canOperateThread: Boolean,
    navigator: GoatNavigator,
    /** Computer use, browser tabs and preview devices; null shows only the goal and the work. */
    surfaces: Wave11FThreadSurfaces? = null,
    onForceStop: () -> Unit = {},
    onProblem: (String) -> Unit = {},
) {
    val card by operations.card.collectAsStateWithLifecycle()
    val pending by operations.pending.collectAsStateWithLifecycle()
    val asksToClear by operations.asksToClearGoal.collectAsStateWithLifecycle()
    val background = rememberThreadSurroundings(coreClient, ref, card?.processes.orEmpty(), isThreadBusy(state, card)).background
    val agents = rememberTurnAgents(ref, coreClient)
    val work = remember(ref, agents, background) { ThreadRunningWork.of(ref.environmentId, agents, background) }
    val goal = card?.goal
    val newestMessageId = remember(state.items) { state.items.firstOrNull { it.kind == ThreadMessageKind.USER }?.id.orEmpty() }
    val showsCompleted = goal != null && goal.status == "complete" &&
        remember(ref, goal, newestMessageId) { ThreadCompletedGoals.stillShows("${ref.environmentId}::${ref.threadId}", goal, newestMessageId) }
    val line = ThreadStatusLineState(goal, state.isStreaming, work, showsCompleted)
    val live = surfaces?.let {
        rememberThreadLiveActivity(it, coreClient, coreClient.threadKey(ref.environmentId, ref.threadId), state, onForceStop, onProblem)
    }
    val activity = live?.activity ?: ThreadLiveActivity()
    var isOpen by rememberSaveable(ref.environmentId, ref.threadId) { mutableStateOf(false) }
    val sideChats = rememberSideChats(coreClient, ref)
    var showsSideChats by rememberSaveable(ref.environmentId, ref.threadId) { mutableStateOf(false) }
    val openThread: (String) -> Unit = { id ->
        val target = HostScopedThreadId.parse(id, ref.environmentId)
        navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(target.environmentId, target.threadId))))
    }
    val openSideChat: (ThreadSideChat) -> Unit = {
        (coreClient as? ThreadExtendedActionsClient)?.noteOpenedSideChat(coreClient.threadKey(ref.environmentId, ref.threadId), it.thread.id)
        openThread(it.thread.id)
    }
    val newSideChat = rememberNewSideChat(coreClient, ref, openThread, onProblem)
    val isStopping = pending.isStoppingWork

    if (line.isShown || activity.isShown || sideChats.chats.isNotEmpty()) {
        ThreadStatusLine(
            line = line, isStopping = isStopping, canStop = canOperateThread,
            onOpen = { isOpen = true },
            onStop = {
                when (work.stop) {
                    ThreadLineStop.CHOOSE -> isOpen = true
                    ThreadLineStop.AGENTS -> operations.stopAgents(work.stoppableAgents)
                    ThreadLineStop.BACKGROUND -> operations.stopBackgroundWork(work.background)
                    ThreadLineStop.NONE -> Unit
                }
            },
            activity = activity,
            onEmergencyStop = live?.onEmergencyStop ?: {},
            onForceStop = onForceStop,
            sideChats = sideChats,
            // Opens the single side chat directly when no archived side chats exist; otherwise opens the sheet (`P1-2`).
            onOpenSideChats = {
                if (sideChats.chats.size == 1 && sideChats.archivedChats.isEmpty()) {
                    openSideChat(sideChats.chats.first())
                } else {
                    showsSideChats = true
                }
            },
        )
    }
    if (showsSideChats) {
        val isRemote = si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId(ref.threadId) != null
        val canManageSideChats = canOperateThread && !isRemote
        ThreadSideChatsSheet(
            sideChats = sideChats,
            onOpen = openSideChat,
            onStart = newSideChat.takeIf { canOperateThread },
            onClose = { showsSideChats = false },
            canManage = canManageSideChats,
            onArchive = { chat ->
                actionResultFeedback(coreClient.setThreadArchived(coreClient.threadKey(chat.thread.environmentId, chat.thread.id), archived = true))
            },
            onUnarchive = { chat ->
                actionResultFeedback(coreClient.setThreadArchived(coreClient.threadKey(chat.thread.environmentId, chat.thread.id), archived = false))
            },
            onDelete = (coreClient as? si.goat.mobile.features.threads.ThreadsListActionsClient)?.let { deleter ->
                { chat -> actionResultFeedback(deleter.deleteThread(coreClient.threadKey(chat.thread.environmentId, chat.thread.id))) }
            },
        )
    }
    if (isOpen) {
        ThreadWorkSheet(
            goal = goal, isWorking = state.isStreaming, work = work, pending = pending,
            canOperate = canOperateThread, canControlGoal = canOperateThread && operations.canControl,
            onClose = { isOpen = false },
            onControlGoal = { if (it == GoalControlAction.CLEAR) operations.askToClearGoal() else operations.controlGoal(it) },
            onStopAgent = { operations.stopAgents(listOf(it)) },
            onStopTask = operations::stopBackgroundWork,
            onOpenAgent = threadAgentOpener(navigator, ref) { isOpen = false },
            onOpenBackground = threadBackgroundOpener(navigator, ref) { isOpen = false },
            activity = { if (live != null) ThreadLiveActivitySections(live, canOperateThread, onLeave = { isOpen = false }) },
        )
    }
    if (asksToClear) {
        ClearGoalQuestion(
            objective = goal?.objective.orEmpty(),
            onCancel = operations::keepGoal,
            onClear = { operations.keepGoal(); operations.controlGoal(GoalControlAction.CLEAR) },
        )
    }
}

/**
 * 48 dp high and 8 dp above what follows. The pill is one button that opens the sheet. At its end: Force stop while a run ignores
 * Stop, the one-tap Emergency stop while the agent uses the computer, and otherwise Stop for the agents and background work.
 */
@Composable
internal fun ThreadStatusLine(
    line: ThreadStatusLineState,
    isStopping: Boolean,
    canStop: Boolean,
    onOpen: () -> Unit,
    onStop: () -> Unit,
    activity: ThreadLiveActivity = ThreadLiveActivity(),
    onEmergencyStop: () -> Unit = {},
    onForceStop: () -> Unit = {},
    sideChats: ThreadSideChats = ThreadSideChats(),
    onOpenSideChats: () -> Unit = {},
) {
    val colors = GoatTheme.colors
    val resources = LocalContext.current.resources
    val texts = remember(line, activity, resources) { threadPillTexts(line, activity, resources) }
    val opens = stringResource(if (activity.isShown) R.string.b40_pill_open else R.string.b26_line_open)
    val computerUse = activity.computerUse
    Surface(
        shape = RoundedCornerShape(GoatRadius.Card), color = colors.card, border = BorderStroke(GoatLayout.BorderWidth, colors.border),
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp).fillMaxWidth().testTag("thread_status_line"),
    ) {
        if (!line.isShown && !activity.isShown) {
            ThreadSideChatsSegment(sideChats, isAlone = true, onOpen = onOpenSideChats, modifier = Modifier.fillMaxWidth())
            return@Surface
        }
        Row(Modifier.heightIn(min = GoatLayout.MinTouchTarget), verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier.weight(1f).heightIn(min = GoatLayout.MinTouchTarget)
                    .clickable(role = Role.Button, onClickLabel = opens, onClick = onOpen)
                    // A shorter form is only for the eye.
                    .semantics(mergeDescendants = true) { contentDescription = texts.first() }
                    .padding(start = 12.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    activity.forceStop != ThreadForceStop.NONE -> ThreadBannerIcon(Icons.Outlined.ErrorOutline, colors.danger)
                    computerUse is ThreadComputerUse.Active -> ThreadBannerIcon(Icons.Rounded.Computer)
                    computerUse == ThreadComputerUse.Stopped -> ThreadBannerIcon(Icons.Rounded.Block)
                    line.isShown -> ThreadBannerIcon(
                        when {
                            line.goal != null -> Icons.Outlined.TrackChanges
                            line.work.activeAgents.isNotEmpty() || line.work.background.any { it.isSubagent } -> Icons.Outlined.People
                            else -> Icons.Outlined.Terminal
                        },
                    )
                    activity.browserTabs.isNotEmpty() -> ThreadBannerIcon(Icons.Rounded.Public)
                    else -> ThreadBannerIcon(Icons.Rounded.Smartphone)
                }
                LineText(texts, Modifier.weight(1f))
            }
            // With the largest text an urgent stop needs the room. The menu still opens the side chat.
            val isUrgent = activity.forceStop != ThreadForceStop.NONE || computerUse is ThreadComputerUse.Active
            val hasRoom = !isUrgent || LocalDensity.current.fontScale < TWO_ROWS_FROM_FONT_SCALE
            if (sideChats.chats.isNotEmpty() && hasRoom) ThreadSideChatsSegment(sideChats, isAlone = false, onOpen = onOpenSideChats)
            if (activity.forceStop != ThreadForceStop.NONE) {
                val forcing = activity.forceStop == ThreadForceStop.STOPPING
                PillAction(
                    label = stringResource(if (forcing) R.string.b40_pill_force_stopping else R.string.b40_pill_force_stop),
                    enabled = canStop && !forcing, danger = true, tag = "thread_status_line_force_stop", onClick = onForceStop,
                )
            }
            if (computerUse is ThreadComputerUse.Active) {
                PillAction(
                    label = automationStopLabel(computerUse.isStopping).resolve(),
                    description = stringResource(R.string.w11f_remote_emergency_stop),
                    enabled = canStop && !computerUse.isStopping, danger = true, showsStopMark = !computerUse.isStopping,
                    tag = "thread_status_line_emergency_stop", onClick = onEmergencyStop,
                )
            } else if (activity.forceStop == ThreadForceStop.NONE && line.work.stop != ThreadLineStop.NONE) {
                PillAction(
                    label = stringResource(if (isStopping) R.string.b26_line_stopping else R.string.b26_line_stop),
                    description = stringResource(line.work.stop.description),
                    enabled = canStop && !isStopping, danger = false, tag = "thread_status_line_stop", onClick = onStop,
                )
            }
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.padding(end = 10.dp).size(16.dp))
        }
    }
}

/** A text button at the pill's end, 48 dp at least. [danger] is for what stops something at once. */
@Composable
private fun PillAction(
    label: String,
    enabled: Boolean,
    danger: Boolean,
    tag: String,
    onClick: () -> Unit,
    description: String = label,
    showsStopMark: Boolean = false,
) {
    val colors = GoatTheme.colors
    val tint = when {
        !enabled -> colors.foregroundTertiary
        danger -> colors.danger
        else -> colors.foreground
    }
    Row(
        modifier = Modifier.sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = description }.padding(horizontal = 8.dp).testTag(tag),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
    ) {
        if (showsStopMark) Icon(Icons.Rounded.Stop, contentDescription = null, tint = tint, modifier = Modifier.size(12.dp))
        Text(label, style = PendingNoteStyle.copy(fontWeight = FontWeight.Medium), color = tint, maxLines = 1)
    }
}

/** The longest of [texts] that fits. */
@Composable
private fun LineText(texts: List<String>, modifier: Modifier) {
    val style = GoatTheme.textAppearance.text(PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold))
    val rows = if (LocalDensity.current.fontScale >= TWO_ROWS_FROM_FONT_SCALE) 2 else 1
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(modifier) {
        val shown = remember(texts, style, rows, constraints.maxWidth) {
            texts.firstOrNull { !measurer.measure(it, style, maxLines = rows, constraints = constraints.copy(minWidth = 0, minHeight = 0)).hasVisualOverflow } ?: texts.last()
        }
        Text(shown, style = style, color = GoatTheme.colors.foreground, maxLines = rows, overflow = TextOverflow.Ellipsis, modifier = Modifier.testTag("thread_status_line_text"))
    }
}

@Composable
private fun ClearGoalQuestion(objective: String, onCancel: () -> Unit, onClear: () -> Unit) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onCancel, containerColor = colors.card,
        title = { Text(stringResource(R.string.b26_goal_clear_title), color = colors.foreground) },
        text = {
            Text(
                listOf(objective.trim(), stringResource(R.string.b26_goal_clear_text)).filter(String::isNotEmpty).joinToString("\n\n"),
                color = colors.foregroundMuted, maxLines = 8, overflow = TextOverflow.Ellipsis,
            )
        },
        confirmButton = { TextButton(onClick = onClear, modifier = Modifier.testTag("thread_goal_clear_confirm")) { Text(stringResource(R.string.b26_goal_clear), color = colors.danger) } },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel), color = colors.foreground) } },
    )
}
