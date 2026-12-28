package si.goat.mobile.features.threads.detail

import androidx.annotation.StringRes
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.PauseCircle
import androidx.compose.material.icons.outlined.Pending
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.StopCircle
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustWorkflowAgent
import si.goat.mobile.core.ffi.RustWorkflowAgentState
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.core.ffi.RustWorkflowRunStatus
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** A state as a shape and a word. The color only repeats what they say. */
internal enum class WorkflowMark(val icon: ImageVector, @param:StringRes val label: Int) {
    QUEUED(Icons.Outlined.Schedule, R.string.wf_queued),
    RUNNING(Icons.Outlined.Pending, R.string.wf_running),
    COMPLETED(Icons.Outlined.CheckCircle, R.string.wf_completed),
    FAILED(Icons.Outlined.ErrorOutline, R.string.wf_failed),
    INTERRUPTED(Icons.Outlined.PauseCircle, R.string.wf_interrupted),
    STOPPED(Icons.Outlined.StopCircle, R.string.wf_stopped),
    UNKNOWN(Icons.AutoMirrored.Outlined.HelpOutline, R.string.wf_unknown);

    val ink: Color
        @Composable get() = when (this) {
            FAILED -> GoatTheme.colors.danger
            RUNNING -> GoatTheme.colors.foreground
            else -> GoatTheme.colors.foregroundMuted
        }

    companion object {
        fun of(status: RustWorkflowRunStatus): WorkflowMark = when (status) {
            RustWorkflowRunStatus.QUEUED -> QUEUED
            RustWorkflowRunStatus.RUNNING -> RUNNING
            RustWorkflowRunStatus.COMPLETED -> COMPLETED
            RustWorkflowRunStatus.FAILED -> FAILED
            RustWorkflowRunStatus.INTERRUPTED -> INTERRUPTED
            RustWorkflowRunStatus.CANCELLED -> STOPPED
            RustWorkflowRunStatus.UNKNOWN -> UNKNOWN
        }

        /** Once the run ended nobody works, so an agent last heard of as working or waiting reads as stopped. */
        fun of(state: RustWorkflowAgentState, runIsActive: Boolean): WorkflowMark = when (state) {
            RustWorkflowAgentState.QUEUED -> if (runIsActive) QUEUED else STOPPED
            RustWorkflowAgentState.RUNNING -> if (runIsActive) RUNNING else STOPPED
            RustWorkflowAgentState.COMPLETED -> COMPLETED
            RustWorkflowAgentState.FAILED -> FAILED
            RustWorkflowAgentState.STOPPED -> STOPPED
            RustWorkflowAgentState.UNKNOWN -> UNKNOWN
        }
    }
}

/** One workflow run on a single plane: its state, where it is, and the agents that matter most. */
@Composable
internal fun ThreadWorkflowCardView(
    run: RustWorkflowRun,
    /** Null when nothing can be stopped. */
    stop: ThreadStopState?,
    onOpenAgent: ((RustWorkflowAgent) -> Unit)?,
    showsAllAtFirst: Boolean = false,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    // Without a choice of the person the card follows the run.
    var chosen by rememberSaveable(run.taskId) { mutableStateOf<Boolean?>(null) }
    var showsAll by rememberSaveable(run.taskId) { mutableStateOf(showsAllAtFirst) }
    val isOpen = chosen ?: run.autoOpen
    Column(
        Modifier.fillMaxWidth().padding(bottom = 4.dp).background(colors.card, shape)
            .border(BorderStroke(0.5.dp, colors.border), shape).testTag("workflow_card"),
    ) {
        WorkflowHeader(run, isOpen, stop) { chosen = !isOpen }
        Column(Modifier.padding(start = 12.dp, end = 12.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (run.phases.isNotEmpty()) ThreadWorkflowPhaseStrip(run.phases)
            if (isOpen) WorkflowDetails(run, showsAll, { showsAll = !showsAll }, onOpenAgent) else WorkflowFailures(run)
            stop?.problem?.let { Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = colors.danger) }
        }
    }
}

@Composable
private fun WorkflowHeader(run: RustWorkflowRun, isOpen: Boolean, stop: ThreadStopState?, onToggle: () -> Unit) {
    val colors = GoatTheme.colors
    val mark = WorkflowMark.of(run.status)
    val title = run.name ?: stringResource(R.string.wf_workflow)
    val summary = listOfNotNull(
        stringResource(mark.label),
        if (run.counts.total > 0) stringResource(R.string.wf_agents_done, run.counts.completed, run.counts.total) else null,
        if (run.failureCount > 0) stringResource(R.string.wf_failed_count, run.failureCount) else null,
    ).joinToString(" · ")
    val disclosure = stringResource(if (isOpen) R.string.wf_expanded else R.string.wf_collapsed)
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Row(
            Modifier.weight(1f).heightIn(min = 56.dp).clickable(role = Role.Button, onClick = onToggle)
                .semantics(mergeDescendants = true) { stateDescription = disclosure }
                .padding(start = 12.dp, end = if (stop == null) 12.dp else 4.dp, top = 10.dp, bottom = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(mark.icon, contentDescription = null, tint = mark.ink, modifier = Modifier.size(20.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    title, style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground,
                    maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
                Text(summary, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            ThreadDisclosureChevron(isOpen, pointsRight = false, size = 12.dp, color = colors.foregroundMuted)
        }
        if (stop != null) {
            // It sits beside the disclosure and ends every agent, so it asks first.
            var isAsking by remember { mutableStateOf(false) }
            WorkflowStopButton(title, stop.copy(onStop = { isAsking = true }))
            if (isAsking) {
                val agents = run.counts.total
                GoatConfirmDialog(
                    title = if (agents > 0) stringResource(R.string.wf_stop_all_title, agents) else stringResource(R.string.wf_stop_named, title),
                    message = title, confirmLabel = stringResource(R.string.wf_stop), dismissLabel = stringResource(R.string.action_cancel),
                    onConfirm = { isAsking = false; stop.onStop() }, onDismiss = { isAsking = false },
                )
            }
        }
    }
}

/** A stop the host took keeps the button off until the work is gone from the list. */
@Composable
internal fun WorkflowStopButton(title: String, stop: ThreadStopState) {
    val colors = GoatTheme.colors
    val label = stringResource(R.string.wf_stop_named, title)
    Box(
        Modifier.size(GoatTokens.MinTouchTarget).clickable(enabled = !stop.isStopping, role = Role.Button, onClick = stop.onStop)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.Rounded.Stop, contentDescription = null, tint = if (stop.isStopping) colors.foregroundMuted else colors.foreground, modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun WorkflowDetails(run: RustWorkflowRun, showsAll: Boolean, onToggleAll: () -> Unit, onOpenAgent: ((RustWorkflowAgent) -> Unit)?) {
    val colors = GoatTheme.colors
    if (showsAll) run.phases.forEach { ThreadWorkflowPhaseRow(it) } else run.currentPhase?.let { ThreadWorkflowPhaseRow(it) }
    run.usageLimitResetsAt?.let(::clockTime)?.let { WorkflowNote(stringResource(R.string.wf_limit_resets, it)) }
    run.interruptionReason?.let { WorkflowNote(it) }
    val agents = if (showsAll) run.listedAgents else run.visibleAgents
    if (agents.isNotEmpty()) Column { agents.forEach { WorkflowAgentRow(it, run.isActive, onOpenAgent) } }
    if (run.moreAgents.isNotEmpty()) {
        Box(
            Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = onToggleAll),
            contentAlignment = Alignment.CenterStart,
        ) {
            Text(
                if (showsAll) stringResource(R.string.wf_show_less) else stringResource(R.string.wf_show_more, run.moreAgents.size),
                style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.SemiBold), color = colors.foreground,
            )
        }
    }
    val unlisted = run.hiddenCount - run.moreAgents.size
    if (unlisted > 0 && (showsAll || run.moreAgents.isEmpty())) WorkflowNote(stringResource(R.string.wf_not_listed, unlisted))
}

@Composable
private fun WorkflowNote(text: String) = Text(text, style = ThreadWorkLogMetrics.NoteStyle, color = GoatTheme.colors.foregroundMuted)

@Composable
private fun WorkflowFailures(run: RustWorkflowRun) {
    val colors = GoatTheme.colors
    run.inlineFailures.forEach { failure ->
        Row(Modifier.semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(WorkflowMark.FAILED.icon, stringResource(R.string.wf_failed), tint = colors.danger, modifier = Modifier.size(18.dp))
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(failure.label, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    failure.message ?: stringResource(R.string.wf_no_reason), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted,
                    maxLines = 2, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun WorkflowAgentRow(agent: RustWorkflowAgent, runIsActive: Boolean, onOpen: ((RustWorkflowAgent) -> Unit)?) {
    val colors = GoatTheme.colors
    val mark = WorkflowMark.of(agent.state, runIsActive)
    val opens = stringResource(R.string.b24f_subagent_open)
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .clickable(enabled = onOpen != null, onClickLabel = opens, role = Role.Button) { onOpen?.invoke(agent) }.padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(mark.icon, contentDescription = null, tint = mark.ink, modifier = Modifier.size(18.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(agent.label, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foreground, maxLines = 2, overflow = TextOverflow.Ellipsis)
            (agent.error ?: agent.lastToolSummary ?: agent.lastToolName)?.let {
                Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Text(stringResource(mark.label), style = ThreadWorkLogMetrics.NoteStyle, color = mark.ink, maxLines = 1)
    }
}

private fun clockTime(stamp: String): String? = runCatching {
    DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).format(Instant.parse(stamp).atZone(ZoneId.systemDefault()))
}.getOrNull()
