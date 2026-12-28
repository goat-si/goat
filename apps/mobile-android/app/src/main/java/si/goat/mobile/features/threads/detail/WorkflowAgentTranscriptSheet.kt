package si.goat.mobile.features.threads.detail

import android.content.res.Resources
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustWorkflowAgent
import si.goat.mobile.core.ffi.RustWorkflowAgentState
import si.goat.mobile.core.ffi.RustWorkflowRun
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.usage.UsageFormatting

private sealed interface AgentWork {
    data object Loading : AgentWork
    /** It works, and nothing of it is recorded yet. */
    data object Awaited : AgentWork
    data object None : AgentWork
    data class Ready(val transcript: SubagentTranscript) : AgentWork
    data class Failed(val message: String) : AgentWork
}

/** In start order, so Previous and Next do not jump while states change. */
internal fun workflowSiblings(run: RustWorkflowRun): List<RustWorkflowAgent> = run.listedAgents.sortedBy { it.index }

/** One agent of a workflow: its numbers, what it did, and a way to the agents beside it. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun WorkflowAgentTranscriptSheet(
    run: RustWorkflowRun,
    index: Int,
    live: ThreadLiveWorkActions?,
    fetch: ((itemId: String, runId: String?, onFailed: (String) -> Unit, onLoaded: (JSONObject) -> Unit) -> Unit)?,
    onSelect: (Int) -> Unit,
    onClose: () -> Unit,
    refreshMs: Long = TRANSCRIPT_REFRESH_MS,
) {
    val agents = workflowSiblings(run)
    val place = agents.indexOfFirst { it.index == index }
    val agent = agents.getOrNull(place) ?: return
    val isWorking = run.isActive && agent.state == RustWorkflowAgentState.RUNNING
    var work by remember(index) { mutableStateOf<AgentWork>(AgentWork.Loading) }
    var attempt by remember(index) { mutableIntStateOf(0) }
    // A waiting agent gets its id when it starts, and then there is work to read. While it works, more comes all the time.
    LaunchedEffect(index, agent.agentId, isWorking, attempt) {
        val agentId = agent.agentId ?: return@LaunchedEffect
        var item: WorkflowAgentItem? = null
        while (item == null && live != null) {
            when (val search = live.findAgent(agentId)) {
                is CoreValueResult.Failure -> {
                    if (work !is AgentWork.Ready) work = AgentWork.Failed(search.message)
                    return@LaunchedEffect
                }
                is CoreValueResult.Success -> item = search.value
            }
            if (item != null || !isWorking) break
            work = AgentWork.Awaited
            delay(refreshMs)
        }
        if (item == null || fetch == null) {
            work = AgentWork.None
            return@LaunchedEffect
        }
        do {
            // The read goes on when this effect ends, and its answer is then older than the next one's.
            val answered = CompletableDeferred<AgentWork>()
            fetch(
                item.itemId, item.runId,
                { message -> answered.complete(AgentWork.Failed(message)) },
                { answer -> answered.complete(AgentWork.Ready(SubagentTranscript.of(answer))) },
            )
            val answer = answered.await()
            if (answer is AgentWork.Ready || work !is AgentWork.Ready) work = answer
            delay(refreshMs)
        } while (isWorking)
    }
    GoatModalSheet(onDismissRequest = onClose, title = agent.label, onClose = onClose) {
        WorkflowAgentFacts(agent, run, Modifier.padding(horizontal = 20.dp, vertical = 8.dp))
        if (agents.size > 1) WorkflowAgentSwitcher(agents, run.isActive, place, onSelect)
        val shown = work
        SubagentTranscriptBody(
            transcript = (shown as? AgentWork.Ready)?.transcript ?: SubagentTranscript("", emptyList(), "", isTruncated = false),
            note = when {
                agent.agentId == null -> stringResource(R.string.wf_not_started)
                shown is AgentWork.Loading -> stringResource(R.string.b24f_subagent_loading)
                shown is AgentWork.Awaited -> stringResource(R.string.wf_no_steps_yet)
                shown is AgentWork.Failed -> shown.message
                shown is AgentWork.Ready && shown.transcript.steps.isNotEmpty() -> null
                else -> stringResource(R.string.b24f_subagent_no_steps)
            },
            onRetry = if (shown is AgentWork.Failed) ({ work = AgentWork.Loading; attempt += 1 }) else null,
        )
    }
}

/** "1m 34s" in the words of the language. */
internal fun workflowDuration(resources: Resources, durationMs: Long): String {
    if (durationMs < 1_000) return resources.getString(R.string.wf_milliseconds, durationMs.coerceAtLeast(1).toString())
    // Two digits and more come without a fraction, and 9.96 seconds are 10.
    val tenths = (durationMs + 50) / 100
    if (tenths < 100) return resources.getString(R.string.wf_seconds, "${tenths / 10}.${tenths % 10}")
    val seconds = (durationMs + 500) / 1_000
    return listOfNotNull(
        (seconds / 3_600).takeIf { it > 0 }?.let { resources.getString(R.string.wf_hours, it.toString()) },
        (seconds % 3_600 / 60).takeIf { it > 0 }?.let { resources.getString(R.string.wf_minutes, it.toString()) },
        (seconds % 60).takeIf { it > 0 || seconds % 3_600 >= 60 }?.let { resources.getString(R.string.wf_seconds, it.toString()) },
    ).joinToString(" ")
}

/** The numbers of one agent. The card leaves them out. */
@Composable
internal fun WorkflowAgentFacts(agent: RustWorkflowAgent, run: RustWorkflowRun, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val mark = WorkflowMark.of(agent.state, run.isActive)
    val facts = listOfNotNull(
        run.phases.firstOrNull { it.index == agent.phaseIndex }?.let { R.string.wf_fact_phase to it.title },
        agent.model?.let { R.string.wf_fact_model to it },
        agent.tokens?.let { R.string.wf_fact_tokens to UsageFormatting.formatTokens(it) },
        agent.toolCalls?.let { R.string.wf_fact_tool_calls to it.toString() },
        agent.durationMs?.let { R.string.wf_fact_time to workflowDuration(LocalContext.current.resources, it) },
    )
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(mark.icon, contentDescription = null, tint = mark.ink, modifier = Modifier.size(18.dp))
            Text(stringResource(mark.label), style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.SemiBold), color = mark.ink)
        }
        agent.error?.let { Text(it, style = ThreadWorkLogMetrics.LabelStyle, color = colors.foreground) }
        facts.forEach { (name, value) ->
            Row(Modifier.fillMaxWidth().semantics(mergeDescendants = true) {}, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(name), style = ThreadWorkLogMetrics.LabelStyle, color = colors.foregroundMuted, modifier = Modifier.alignByBaseline())
                Text(value, style = ThreadWorkLogMetrics.LabelStyle, color = colors.foreground, textAlign = TextAlign.End, modifier = Modifier.weight(1f).alignByBaseline())
            }
        }
    }
}

/** Previous, the list of all agents, and Next. */
@Composable
internal fun WorkflowAgentSwitcher(agents: List<RustWorkflowAgent>, runIsActive: Boolean, place: Int, onSelect: (Int) -> Unit) {
    val colors = GoatTheme.colors
    var isListOpen by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        SwitcherStep(Icons.AutoMirrored.Rounded.KeyboardArrowLeft, stringResource(R.string.wf_previous), agents.getOrNull(place - 1), onSelect)
        Box(
            Modifier.weight(1f).heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.DropdownList) { isListOpen = true },
            contentAlignment = Alignment.Center,
        ) {
            Text(stringResource(R.string.wf_agent_place, place + 1, agents.size), style = ThreadWorkLogMetrics.LabelStyle, color = colors.foreground)
            DropdownMenu(isListOpen, onDismissRequest = { isListOpen = false }) {
                agents.forEach { agent ->
                    val mark = WorkflowMark.of(agent.state, runIsActive)
                    DropdownMenuItem(
                        text = { Text("${agent.label} · ${stringResource(mark.label)}") },
                        leadingIcon = { Icon(mark.icon, contentDescription = null, tint = mark.ink, modifier = Modifier.size(18.dp)) },
                        onClick = { isListOpen = false; onSelect(agent.index) },
                    )
                }
            }
        }
        SwitcherStep(Icons.AutoMirrored.Rounded.KeyboardArrowRight, stringResource(R.string.wf_next), agents.getOrNull(place + 1), onSelect)
    }
}

@Composable
private fun SwitcherStep(icon: ImageVector, label: String, to: RustWorkflowAgent?, onSelect: (Int) -> Unit) {
    val colors = GoatTheme.colors
    Box(
        Modifier.size(GoatTokens.MinTouchTarget).clickable(enabled = to != null, role = Role.Button) { to?.let { onSelect(it.index) } }
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = if (to != null) colors.foreground else colors.foregroundMuted.copy(alpha = 0.4f), modifier = Modifier.size(24.dp))
    }
}
