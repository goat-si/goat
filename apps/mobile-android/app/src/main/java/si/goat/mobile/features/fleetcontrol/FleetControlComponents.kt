package si.goat.mobile.features.fleetcontrol

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun FleetSummaryMetricsCard(snapshot: FleetControlSnapshot) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(14.dp),
            horizontalArrangement = Arrangement.SpaceEvenly,
        ) {
            FleetMetricColumn("Running", snapshot.runningAgentCount, colors.statusOnline, Modifier.weight(1f))
            FleetMetricColumn("Paused", snapshot.pausedAgentCount, colors.warning, Modifier.weight(1f))
            FleetMetricColumn("Active Schedules", snapshot.activeRoutineCount, colors.foreground, Modifier.weight(1f))
        }
    }
}

@Composable
private fun FleetMetricColumn(
    label: String,
    count: Int,
    tint: Color,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier,
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Text(
            text = count.toString(),
            style = MaterialTheme.typography.titleLarge.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
            color = tint,
        )
        Text(label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
    }
}

@Composable
internal fun FleetAgentCard(
    agent: FleetAgentItem,
    isBusy: Boolean,
    onTogglePause: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusColor = when (agent.status) {
        FleetAgentStatus.RUNNING -> colors.statusOnline
        FleetAgentStatus.PAUSED, FleetAgentStatus.NEEDS_ATTENTION -> colors.warning
        FleetAgentStatus.IDLE, FleetAgentStatus.OFFLINE -> colors.foregroundMuted
    }
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Box(
                    modifier = Modifier
                        .padding(top = 6.dp)
                        .size(9.dp)
                        .clip(CircleShape)
                        .background(statusColor),
                )
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(agent.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        GoatSemanticBadge(
                            label = if (agent.isMyAgent) "Mine" else agent.ownerLabel,
                            containerColor = colors.groupedCard,
                            contentColor = colors.foregroundMuted,
                        )
                    }
                    Text(
                        text = agent.roleSummary,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(agent.status.label, style = MaterialTheme.typography.labelSmall, color = statusColor)
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = "${agent.machineName} · ${agent.modelLabel} · ${agent.activeRunsCount} runs",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                OutlinedButton(
                    onClick = onTogglePause,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (agent.isPaused) "Resume" else "Pause",
                        style = MaterialTheme.typography.labelLarge,
                        color = if (!isBusy) colors.foreground else colors.foreground.copy(alpha = 0.45f),
                    )
                }
            }
        }
    }
}

@Composable
internal fun FleetRoutineCard(
    routine: ScheduledRoutineItem,
    isBusy: Boolean,
    onTogglePause: () -> Unit,
    onTriggerNow: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusColor = when (routine.status) {
        FleetRoutineStatus.ACTIVE -> colors.statusOnline
        FleetRoutineStatus.PAUSED -> colors.warning
        FleetRoutineStatus.FAILED -> colors.danger
    }
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(routine.name, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                Text(routine.status.label, style = MaterialTheme.typography.labelSmall, color = statusColor)
            }
            Text(
                text = "${routine.botName} on ${routine.machineName} · ${routine.cadenceLabel}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
            )
            Text(
                text = "Next: ${routine.nextRunLabel} · Last: ${routine.lastOutcomeLabel}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(
                    onClick = onTogglePause,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = if (routine.isPaused) "Resume" else "Pause",
                        style = MaterialTheme.typography.labelLarge,
                        color = if (!isBusy) colors.foreground else colors.foreground.copy(alpha = 0.45f),
                    )
                }
                Button(
                    onClick = onTriggerNow,
                    enabled = !isBusy && !routine.isPaused,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text("Run Now", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}
