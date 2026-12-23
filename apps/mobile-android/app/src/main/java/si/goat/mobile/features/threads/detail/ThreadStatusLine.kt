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
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.outlined.TrackChanges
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
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatThreadRef

/** Above this text size the line may take a second row. */
private const val TWO_ROWS_FROM_FONT_SCALE = 1.5f

/** The goal and the running work of an open thread: one line above the queue, and a sheet with everything behind it. */
@Composable
internal fun ThreadStatusLineSlot(
    operations: ThreadOperationsController,
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    state: ThreadUiState,
    canOperateThread: Boolean,
    navigator: GoatNavigator,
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
    var isOpen by rememberSaveable(ref.environmentId, ref.threadId) { mutableStateOf(false) }
    val isStopping = pending.isStoppingWork

    if (line.isShown) {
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

/** 48 dp high and 8 dp above what follows. The line is one button, and Stop another one. */
@Composable
internal fun ThreadStatusLine(line: ThreadStatusLineState, isStopping: Boolean, canStop: Boolean, onOpen: () -> Unit, onStop: () -> Unit) {
    val colors = GoatTheme.colors
    val resources = LocalContext.current.resources
    val texts = remember(line, resources) { line.texts(resources) }
    val opens = stringResource(R.string.b26_line_open)
    Surface(
        shape = RoundedCornerShape(GoatRadius.Card), color = colors.card, border = BorderStroke(GoatLayout.BorderWidth, colors.border),
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp).fillMaxWidth().testTag("thread_status_line"),
    ) {
        Row(Modifier.heightIn(min = GoatLayout.MinTouchTarget), verticalAlignment = Alignment.CenterVertically) {
            Row(
                modifier = Modifier.weight(1f).heightIn(min = GoatLayout.MinTouchTarget)
                    .clickable(role = Role.Button, onClickLabel = opens, onClick = onOpen)
                    // A shorter form is only for the eye.
                    .semantics(mergeDescendants = true) { contentDescription = texts.first() }
                    .padding(start = 12.dp),
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                ThreadBannerIcon(
                    when {
                        line.goal != null -> Icons.Outlined.TrackChanges
                        line.work.activeAgents.isNotEmpty() || line.work.background.any { it.isSubagent } -> Icons.Outlined.People
                        else -> Icons.Outlined.Terminal
                    },
                )
                LineText(texts, Modifier.weight(1f))
            }
            val stop = line.work.stop
            if (stop != ThreadLineStop.NONE) {
                val label = stringResource(stop.description)
                Box(
                    modifier = Modifier.sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                        .clickable(enabled = canStop && !isStopping, role = Role.Button, onClick = onStop)
                        .semantics { contentDescription = label }.padding(horizontal = 8.dp).testTag("thread_status_line_stop"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        stringResource(if (isStopping) R.string.b26_line_stopping else R.string.b26_line_stop),
                        style = PendingNoteStyle.copy(fontWeight = FontWeight.Medium),
                        color = if (canStop && !isStopping) colors.foreground else colors.foregroundTertiary, maxLines = 1,
                    )
                }
            }
            Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.padding(end = 10.dp).size(16.dp))
        }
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
