package si.goat.mobile.features.fleetcontrol

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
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
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = "Fleet Summary",
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceEvenly,
            ) {
                // PHIL-03: Tactile monochrome for normal metrics; reserve warning hue for non-zero paused count.
                FleetMetricColumn("Running", snapshot.runningAgentCount, colors.foreground, Modifier.weight(1f))
                FleetMetricColumn(
                    label = "Paused",
                    count = snapshot.pausedAgentCount,
                    tint = if (snapshot.pausedAgentCount > 0) colors.warning else colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
                FleetMetricColumn("Active Schedules", snapshot.activeRoutineCount, colors.foreground, Modifier.weight(1f))
            }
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
        modifier = modifier.semantics(mergeDescendants = true) {},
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
    // PHIL-02: Default (Running) is silent — surface only non-running states.
    val exceptionStatusLabel: String? = when (agent.status) {
        FleetAgentStatus.RUNNING -> null
        FleetAgentStatus.PAUSED,
        FleetAgentStatus.NEEDS_ATTENTION,
        FleetAgentStatus.IDLE,
        FleetAgentStatus.OFFLINE,
        -> agent.status.label
    }
    val exceptionStatusColor = when (agent.status) {
        FleetAgentStatus.PAUSED, FleetAgentStatus.NEEDS_ATTENTION -> colors.warning
        FleetAgentStatus.IDLE, FleetAgentStatus.OFFLINE -> colors.foregroundMuted
        FleetAgentStatus.RUNNING -> colors.foregroundMuted
    }
    val ownerTag = if (agent.isMyAgent) "Mine" else agent.ownerLabel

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
                Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(
                        text = agent.name,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = agent.roleSummary,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (exceptionStatusLabel != null) {
                    Text(
                        text = exceptionStatusLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = exceptionStatusColor,
                    )
                }
            }

            Text(
                text = "$ownerTag · ${agent.machineName} · ${agent.modelLabel} · ${agent.activeRunsCount} runs",
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )

            // PHIL-01 & PHIL-04: Borderless full-width tonal control — zero nested borders and
            // 100% invariant silhouette between Pause and Resume at every font scale.
            Button(
                onClick = onTogglePause,
                enabled = !isBusy,
                shape = RoundedCornerShape(12.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = colors.groupedCard,
                    contentColor = colors.foreground,
                    disabledContainerColor = colors.groupedCard,
                    disabledContentColor = colors.foregroundMuted,
                ),
                elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics {
                        contentDescription = if (agent.isPaused) {
                            "Resume ${agent.name}"
                        } else {
                            "Pause ${agent.name}"
                        }
                    },
            ) {
                Text(
                    text = if (agent.isPaused) "Resume" else "Pause",
                    style = MaterialTheme.typography.labelLarge,
                )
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
    // PHIL-02: Default (Active) is silent — surface only Paused or Failed exceptions.
    val exceptionStatusLabel: String? = when (routine.status) {
        FleetRoutineStatus.ACTIVE -> null
        FleetRoutineStatus.PAUSED, FleetRoutineStatus.FAILED -> routine.status.label
    }
    val exceptionStatusColor = when (routine.status) {
        FleetRoutineStatus.PAUSED -> colors.warning
        FleetRoutineStatus.FAILED -> colors.danger
        FleetRoutineStatus.ACTIVE -> colors.foregroundMuted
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
                Text(
                    text = routine.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (exceptionStatusLabel != null) {
                    Text(
                        text = exceptionStatusLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = exceptionStatusColor,
                    )
                }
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
            // PHIL-01 & PHIL-04: Equal-weight borderless action bar preserves silhouette at every font scale.
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Button(
                    onClick = onTogglePause,
                    enabled = !isBusy,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.groupedCard,
                        contentColor = colors.foreground,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics {
                            contentDescription = if (routine.isPaused) {
                                "Resume schedule ${routine.name}"
                            } else {
                                "Pause schedule ${routine.name}"
                            }
                        },
                ) {
                    Text(
                        text = if (routine.isPaused) "Resume" else "Pause",
                        style = MaterialTheme.typography.labelLarge,
                    )
                }
                Button(
                    onClick = onTriggerNow,
                    enabled = !isBusy && !routine.isPaused,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                        disabledContainerColor = colors.groupedCard,
                        disabledContentColor = colors.foregroundMuted,
                    ),
                    elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics {
                            contentDescription = when {
                                isBusy -> "Fleet action in progress"
                                routine.isPaused -> "Run ${routine.name} now unavailable while paused"
                                else -> "Run ${routine.name} now"
                            }
                        },
                ) {
                    Text("Run Now", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}
