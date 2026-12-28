package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.People
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Everything behind the status pill: a run that ignores Stop, computer use, browser tabs and preview devices ([activity]), the
 * whole goal with its controls, and each agent and background task with its own Stop.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadWorkSheet(
    goal: ThreadGoal?,
    isWorking: Boolean,
    work: ThreadRunningWork,
    pending: ThreadOperationsPending,
    canOperate: Boolean,
    canControlGoal: Boolean,
    onClose: () -> Unit,
    onControlGoal: (GoalControlAction) -> Unit,
    onStopAgent: (SubagentEntry) -> Unit,
    onStopTask: (tasks: List<ThreadBackgroundTask>, endsCommands: Boolean) -> Unit,
    onOpenAgent: ((SubagentEntry) -> (() -> Unit)?),
    onOpenBackground: (() -> Unit)?,
    activity: @Composable () -> Unit = {},
) {
    ModalBottomSheet(
        onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = GoatTheme.colors.screen, shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        ThreadWorkSheetContent(goal, isWorking, work, pending, canOperate, canControlGoal, onClose, onControlGoal, onStopAgent, onStopTask, onOpenAgent, onOpenBackground, activity)
    }
}

@Composable
internal fun ThreadWorkSheetContent(
    goal: ThreadGoal?,
    isWorking: Boolean,
    work: ThreadRunningWork,
    pending: ThreadOperationsPending,
    canOperate: Boolean,
    canControlGoal: Boolean,
    onClose: () -> Unit,
    onControlGoal: (GoalControlAction) -> Unit,
    onStopAgent: (SubagentEntry) -> Unit,
    onStopTask: (tasks: List<ThreadBackgroundTask>, endsCommands: Boolean) -> Unit,
    onOpenAgent: ((SubagentEntry) -> (() -> Unit)?),
    onOpenBackground: (() -> Unit)?,
    activity: @Composable () -> Unit = {},
) {
    val colors = GoatTheme.colors
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 16.dp).navigationBarsPadding(),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(R.string.b26_sheet_title), style = PendingBodyStyle.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            GoatHeaderCircleButton(icon = Icons.Rounded.Close, contentDescription = stringResource(R.string.action_close), onClick = onClose)
        }
        activity()
        if (goal != null) {
            GoalSection(goal, isWorking, isEnabled = canControlGoal && ThreadOperationsController.GOAL !in pending.inFlight, showsActions = canControlGoal, onControlGoal)
        }
        if (work.agents.isNotEmpty()) {
            WorkSection(stringResource(R.string.b26_sheet_agents)) {
                work.agents.forEach { agent ->
                    val name = agent.label.trim().ifEmpty { stringResource(R.string.b26_unnamed_agent) }
                    WorkRow(
                        icon = Icons.Outlined.People, name = name, onOpen = onOpenAgent(agent),
                        isStopping = agent.id in pending.stoppingAgentIds, canStop = canOperate,
                        onStop = if (canStopAgentSheetEntry(agent)) ({ onStopAgent(agent) }) else null,
                        isFinished = !agent.status.isActive,
                    )
                }
            }
        }
        if (work.background.isNotEmpty()) {
            WorkSection(stringResource(R.string.b26_sheet_background)) {
                val children = work.background.filter { it.childThreadKey != null }
                // A command has no stop of its own: the computer ends all commands of the thread together.
                val shared = work.background - children.toSet()
                children.forEach { task ->
                    WorkRow(
                        Icons.Outlined.People, task.label ?: stringResource(R.string.b26_unnamed_agent), onOpenBackground,
                        isStopping = task.id in pending.stoppingTaskIds, canStop = canOperate, onStop = { onStopTask(listOf(task), false) },
                    )
                }
                shared.forEach { task ->
                    val unnamed = if (task.isSubagent) R.string.b26_unnamed_agent else R.string.b26_unnamed_command
                    WorkRow(
                        if (task.isSubagent) Icons.Outlined.People else Icons.Outlined.Terminal, task.label ?: stringResource(unnamed), onOpenBackground,
                        isStopping = task.id in pending.stoppingTaskIds, canStop = canOperate,
                        onStop = if (shared.size == 1) ({ onStopTask(shared, true) }) else null,
                    )
                }
                if (shared.size > 1) {
                    GoatPillButton(
                        stringResource(if (shared.any { it.id in pending.stoppingTaskIds }) R.string.b26_line_stopping else R.string.b26_stop_processes),
                        enabled = canOperate && shared.none { it.id in pending.stoppingTaskIds }, onClick = { onStopTask(shared, true) },
                        modifier = Modifier.testTag("thread_work_stop_commands"),
                    )
                }
            }
        }
    }
}

/** The goal's state, its buttons and its numbers come first: the text of a goal can be several screens long. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun GoalSection(goal: ThreadGoal, isWorking: Boolean, isEnabled: Boolean, showsActions: Boolean, onControl: (GoalControlAction) -> Unit) {
    val colors = GoatTheme.colors
    val resources = LocalContext.current.resources
    WorkSection(ThreadGoalCopy.title(resources, goal, isWorking)) {
        if (showsActions) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (goal.canPause) GoatPillButton(stringResource(R.string.b26_goal_pause), enabled = isEnabled, onClick = { onControl(GoalControlAction.PAUSE) })
                if (goal.canResume && !isWorking) GoatPillButton(stringResource(R.string.b26_goal_resume), enabled = isEnabled, onClick = { onControl(GoalControlAction.RESUME) })
                GoatPillButton(stringResource(R.string.b26_goal_clear), enabled = isEnabled, destructive = true, onClick = { onControl(GoalControlAction.CLEAR) })
            }
        }
        val facts = listOfNotNull(
            ThreadGoalCopy.tokens(goal, withBudget = true)?.let { R.string.b26_sheet_tokens to it },
            ThreadGoalCopy.time(resources, goal)?.let { R.string.b26_sheet_time to it },
            goal.checks?.takeIf { it > 0L }?.let { R.string.b26_sheet_checks to it.toString() },
        )
        if (facts.isNotEmpty()) {
            FlowRow(Modifier.padding(vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                facts.forEach { (label, value) ->
                    Row(Modifier.semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(stringResource(label), style = PendingNoteStyle, color = colors.foregroundMuted, modifier = Modifier.alignByBaseline())
                        Text(value, style = PendingNoteStyle, color = colors.foreground, modifier = Modifier.alignByBaseline())
                    }
                }
            }
        }
        if (goal.objective.isNotBlank()) {
            GoatSelectionContainer { Text(goal.objective.trim(), style = PendingBodyStyle, color = colors.foreground, modifier = Modifier.testTag("thread_work_goal_text")) }
        }
    }
}

@Composable
internal fun WorkSection(title: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title, style = PendingNoteStyle.copy(fontWeight = FontWeight.SemiBold), color = GoatTheme.colors.foregroundMuted, modifier = Modifier.semantics { heading() })
        content()
    }
}

@Composable
private fun WorkRow(
    icon: ImageVector, name: String, onOpen: (() -> Unit)?, isStopping: Boolean, canStop: Boolean, onStop: (() -> Unit)?, isFinished: Boolean = false,
) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().heightIn(min = GoatLayout.MinTouchTarget), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).heightIn(min = GoatLayout.MinTouchTarget).then(if (onOpen == null) Modifier else Modifier.clickable(role = Role.Button, onClick = onOpen)),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            ThreadBannerIcon(icon)
            Text(name, style = PendingBodyStyle, color = if (isFinished) colors.foregroundMuted else colors.foreground, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        if (onStop != null) {
            val label = stringResource(R.string.b26_stop_named, name)
            GoatPillButton(
                stringResource(if (isStopping) R.string.b26_line_stopping else R.string.b26_line_stop), enabled = canStop && !isStopping, onClick = onStop,
                modifier = Modifier.semantics { contentDescription = label },
            )
        }
    }
}

/** The agents of the open turn and the ones still at work, as the Agents page lists them. */
@Composable
internal fun rememberTurnAgents(ref: GoatThreadRef, coreClient: GoatCoreClient): List<SubagentEntry> {
    val flow = remember(coreClient, ref) {
        val metadata = (coreClient as? ThreadsListClient)?.threadsListMetadata ?: MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
        combine(coreClient.observeThread(coreClient.threadKey(ref.environmentId, ref.threadId)), coreClient.workspace, metadata) { snapshot, workspace, byId ->
            projectThreadAgentsSheetSections(ref, snapshot, workspace, byId).let { it.turn?.subagents ?: it.allEntries }
        }.distinctUntilChanged()
    }
    return flow.collectAsStateWithLifecycle(initialValue = emptyList()).value
}

/** Opens the thread of an agent, or the Agents page for one the provider runs itself. */
internal fun threadAgentOpener(navigator: GoatNavigator, ref: GoatThreadRef, onLeave: () -> Unit): (SubagentEntry) -> (() -> Unit)? = { agent ->
    val childId = agent.childThreadId?.takeIf { it.isNotBlank() && !agent.isProviderNative && (agent.remoteHost == null || !agent.childEnvironmentId.isNullOrBlank()) }
    when {
        childId != null -> {
            {
                onLeave()
                navigator.navigate(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(agent.childEnvironmentId?.ifBlank { null } ?: ref.environmentId, childId))))
            }
        }
        navigator.canOpen(GoatRouteName.ThreadAgents) -> {
            { onLeave(); navigator.navigate(GoatRoute.ThreadAgents(ref)) }
        }
        else -> null
    }
}

internal fun threadBackgroundOpener(navigator: GoatNavigator, ref: GoatThreadRef, onLeave: () -> Unit): (() -> Unit)? =
    if (navigator.canOpen(GoatRouteName.ThreadBackgroundWork)) ({ onLeave(); navigator.navigate(GoatRoute.ThreadBackgroundWork(ref)) }) else null
