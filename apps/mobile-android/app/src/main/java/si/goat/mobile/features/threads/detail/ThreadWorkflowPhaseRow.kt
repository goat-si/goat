package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustWorkflowPhase
import si.goat.mobile.designsystem.theme.GoatTheme

/** Where the run is: "Phase 2 of 3", the phase's title and how many of its agents are done. */
@Composable
internal fun ThreadWorkflowPhaseRow(phase: RustWorkflowPhase) {
    val colors = GoatTheme.colors
    val place = stringResource(R.string.wf_phase, phase.position, phase.count)
    val spoken = listOf(place, phase.title, stringResource(R.string.wf_agents_done, phase.done, phase.total)).joinToString(", ")
    Row(Modifier.fillMaxWidth().clearAndSetSemantics { contentDescription = spoken }, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(place, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 1, modifier = Modifier.alignByBaseline())
        Text(
            phase.title, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foreground, maxLines = 2, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f).alignByBaseline(),
        )
        Text("${phase.done}/${phase.total}", style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 1, modifier = Modifier.alignByBaseline())
    }
}

/** The share of a phase in the strip. A phase without agents yet still shows as a sliver. */
internal fun phaseWeight(phase: RustWorkflowPhase): Float = phase.total.coerceAtLeast(1).toFloat()

/** One segment for each phase, as wide as its share of the agents. The rows beside it say the same in words. */
@Composable
internal fun ThreadWorkflowPhaseStrip(phases: List<RustWorkflowPhase>) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().height(4.dp).clearAndSetSemantics {}, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        phases.forEach { phase ->
            Row(Modifier.weight(phaseWeight(phase)).fillMaxHeight().clip(CircleShape).background(colors.border)) {
                val rest = phaseWeight(phase) - phase.done - phase.failed
                if (phase.done > 0) Box(Modifier.weight(phase.done.toFloat()).fillMaxHeight().background(colors.foreground))
                if (phase.failed > 0) Box(Modifier.weight(phase.failed.toFloat()).fillMaxHeight().background(colors.danger))
                if (rest > 0f) Box(Modifier.weight(rest))
            }
        }
    }
}
